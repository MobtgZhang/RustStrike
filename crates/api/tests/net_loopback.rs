use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use ruststrike_api::model::{EventKind, PlayerInput, RoundPhase, TICK_HZ};
use ruststrike_api::net::{
    DedicatedServer, NetError, OnlineClient, PROTOCOL_VERSION, PlayerToken, RejectReason,
    ServerConfig, ServerMode, SessionInfo, Snapshot, discover,
};
use ruststrike_api::testing::TestServer;
use ruststrike_api::{Replay, ReplayRecorder};
use ruststrike_gameplay::{Arena, MatchRules};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(6);

fn open_arena() -> Arena {
    Arena::parse(
        r#"
version = 1
name = "Loopback"
bounds = { min = [-16.0, 0.0, -16.0], max = [16.0, 6.0, 16.0] }

[[spawns]]
position = [0.0, 0.0, 8.0]
yaw = 0.0
team = "Aqua"

[[spawns]]
position = [0.0, 0.0, -8.0]
yaw = 3.14
team = "Amber"
"#,
    )
    .unwrap()
}

fn wait_snapshot(client: &OnlineClient, mut condition: impl FnMut(&Snapshot) -> bool) -> Snapshot {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        if let Some(snapshot) = client.poll().unwrap() {
            if condition(&snapshot) {
                return snapshot;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    panic!("expected a matching snapshot");
}

#[test]
fn dedicated_server_ticks_without_players_and_honors_tick_limit() {
    let config = ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        ..ServerConfig::default()
    };
    let server = DedicatedServer::bind(config, Arena::bundled()).unwrap();
    let start = Instant::now();
    let metrics = server.run(&AtomicBool::new(false), Some(6)).unwrap();
    assert_eq!(metrics.ticks, 6);
    assert_eq!(metrics.connections_accepted, 0);
    assert!(start.elapsed() >= Duration::from_millis(95));
}

#[test]
fn sdk_peers_get_scoped_snapshots_and_events_and_resume_their_input_stream() {
    let arena = open_arena();
    let fingerprint = arena.fingerprint();
    let records = tempfile::tempdir().unwrap();
    let path = records.path().join("match.jsonl");
    let config = ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        idle_timeout: Duration::from_millis(500),
        rules: MatchRules {
            warmup_ticks: 12,
            round_ticks: 300,
            ..MatchRules::default()
        },
        seed: 42,
        ..ServerConfig::default()
    };
    let (rules, seed) = (config.rules, config.seed);
    let recorder = ReplayRecorder::create_with_rules(&path, &arena, rules, seed).unwrap();
    let server = TestServer::from_server(
        DedicatedServer::bind(config, arena.clone())
            .unwrap()
            .with_recorder(recorder),
    )
    .unwrap();
    let capabilities = discover(server.local_addr()).unwrap();
    assert_eq!(capabilities.protocol_version, PROTOCOL_VERSION);
    assert_eq!(capabilities.tick_hz, TICK_HZ);
    assert_eq!(capabilities.map_fingerprint, fingerprint);
    assert_eq!(capabilities.supported_roles, ["player"]);
    assert_eq!(capabilities.max_players, 2);
    assert_eq!(capabilities.mode, ServerMode::Public);
    assert_eq!(capabilities.rules, rules);

    let mut first = OnlineClient::connect(server.local_addr(), &fingerprint).unwrap();
    let second = OnlineClient::connect(server.local_addr(), &fingerprint).unwrap();
    let first_id = first.session().player_id;
    let second_id = second.session().player_id;
    assert_ne!(first_id, second_id);
    let first_view = wait_snapshot(&first, |snapshot| {
        snapshot
            .observation
            .visible
            .iter()
            .any(|player| player.id == second_id)
    });
    assert_eq!(first_view.observation.local.id, first_id);
    assert_eq!(first_view.observation.visible.len(), 1);
    let other = serde_json::to_value(first_view.observation.visible[0]).unwrap();
    assert!(other.get("loadout").is_none());
    assert!(other.get("health").is_none());

    let live = wait_snapshot(&second, |snapshot| {
        snapshot.observation.round.phase == RoundPhase::Live
    });
    assert_eq!(live.observation.local.id, second_id);
    assert_eq!(live.observation.visible[0].id, first_id);
    assert!(
        live.events
            .iter()
            .any(|event| matches!(event.kind, EventKind::RoundChanged(round)
        if round.phase == RoundPhase::Live && round.ends_at == event.tick + rules.round_ticks))
    );

    let sequence = first
        .send_input(PlayerInput {
            yaw: std::f32::consts::FRAC_PI_2,
            fire: true,
            ..PlayerInput::default()
        })
        .unwrap();
    let own_shot = wait_snapshot(&first, |snapshot| {
        snapshot.ack_sequence == sequence
            && snapshot.events.iter().any(
                |event| matches!(event.kind, EventKind::Shot { player, .. } if player == first_id),
            )
    });
    let other_view = wait_snapshot(&second, |snapshot| {
        snapshot.observation.tick >= own_shot.observation.tick
    });
    assert!(
        other_view
            .events
            .iter()
            .all(|event| !matches!(event.kind, EventKind::Shot { .. }))
    );
    assert_eq!(other_view.ack_sequence, 0);

    let token = first.rejoin_token();
    assert!(matches!(
        OnlineClient::rejoin(server.local_addr(), &fingerprint, token.clone()),
        Err(NetError::Rejected(RejectReason::SessionActive))
    ));
    drop(first);
    let deadline = Instant::now() + WAIT;
    let mut resumed = loop {
        match OnlineClient::rejoin(server.local_addr(), &fingerprint, token.clone()) {
            Ok(client) => break client,
            Err(NetError::Rejected(RejectReason::SessionActive)) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("rejoin failed: {error}"),
        }
    };
    assert_eq!(resumed.session().player_id, first_id);
    assert_eq!(resumed.session().ack_sequence, sequence);
    let resumed_sequence = resumed.send_input(PlayerInput::default()).unwrap();
    assert_eq!(resumed_sequence, sequence + 1);
    wait_snapshot(&resumed, |snapshot| {
        snapshot.ack_sequence == resumed_sequence
    });

    let metrics = server.finish().unwrap();
    assert_eq!(metrics.players_joined, 2);
    assert_eq!(metrics.players_rejoined, 1);
    assert_eq!(metrics.discovery_requests, 1);
    assert_eq!(metrics.inputs_accepted, 2);
    assert_eq!(metrics.connection_timeouts, 0);
    assert!(metrics.snapshots_generated > 0);
    assert!(metrics.bytes_read > 0 && metrics.bytes_written > 0);
    assert!(metrics.max_snapshot_bytes > 0);
    assert_eq!(metrics.players.len(), 2);
    assert!(
        metrics
            .players
            .values()
            .all(|peer| peer.bytes_read > 0 && peer.bytes_written > 0)
    );

    let replay_text = std::fs::read_to_string(&path).unwrap();
    let header: Value = serde_json::from_str(replay_text.lines().next().unwrap()).unwrap();
    assert_eq!(header["seed"], seed);
    assert_eq!(header["rules"], serde_json::to_value(rules).unwrap());
    let mut replay = Replay::open(&path, arena).unwrap();
    assert_eq!(replay.end(), metrics.ticks);
    replay.seek(own_shot.observation.tick).unwrap();
    assert_eq!(replay.observe(first_id).unwrap(), own_shot.observation);
}

#[test]
fn private_server_requires_the_player_token_for_join_and_rejoin() {
    let arena = open_arena();
    let fingerprint = arena.fingerprint();
    let player_token = PlayerToken::new("correct-token-for-test").unwrap();
    let wrong_token = PlayerToken::new("invalid-token-for-test").unwrap();
    let config = ServerConfig {
        mode: ServerMode::Private,
        player_token: Some(player_token.clone()),
        ..ServerConfig::default()
    };
    let server = TestServer::start(arena, config).unwrap();

    let mut discovery = raw_socket(server.local_addr());
    send(
        &mut discovery,
        &json!({"version": PROTOCOL_VERSION, "type": "discover"}),
    );
    let capabilities = read(&mut discovery).unwrap();
    assert_eq!(capabilities["mode"], "private");
    assert!(capabilities.get("player_token").is_none());
    assert_eq!(
        discover(server.local_addr()).unwrap().mode,
        ServerMode::Private
    );
    for result in [
        OnlineClient::connect(server.local_addr(), &fingerprint),
        OnlineClient::connect_private(server.local_addr(), &fingerprint, &wrong_token),
    ] {
        assert!(matches!(
            result,
            Err(NetError::Rejected(RejectReason::InvalidPlayerToken))
        ));
    }

    let mut admin = raw_socket(server.local_addr());
    let mut admin_hello = hello(PROTOCOL_VERSION, "admin", &fingerprint);
    admin_hello["player_token"] = serde_json::to_value(&player_token).unwrap();
    send(&mut admin, &admin_hello);
    assert_eq!(read(&mut admin).unwrap()["reason"], "unauthorized_role");

    let player =
        OnlineClient::connect_private(server.local_addr(), &fingerprint, &player_token).unwrap();
    let id = player.session().player_id;
    let rejoin_token = player.rejoin_token();
    drop(player);
    for result in [
        OnlineClient::rejoin(server.local_addr(), &fingerprint, rejoin_token.clone()),
        OnlineClient::rejoin_private(
            server.local_addr(),
            &fingerprint,
            rejoin_token.clone(),
            &wrong_token,
        ),
    ] {
        assert!(matches!(
            result,
            Err(NetError::Rejected(RejectReason::InvalidPlayerToken))
        ));
    }
    let deadline = Instant::now() + WAIT;
    loop {
        match OnlineClient::rejoin_private(
            server.local_addr(),
            &fingerprint,
            rejoin_token.clone(),
            &player_token,
        ) {
            Ok(resumed) => {
                assert_eq!(resumed.session().player_id, id);
                break;
            }
            Err(NetError::Rejected(RejectReason::SessionActive)) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("private rejoin failed: {error}"),
        }
    }
    let metrics = server.finish().unwrap();
    assert_eq!(metrics.players_joined, 1);
    assert_eq!(metrics.players_rejoined, 1);
    assert_eq!(metrics.connections_rejected, 5);
}

#[test]
fn bundled_arena_occludes_both_spawn_observations() {
    let arena = Arena::bundled();
    let fingerprint = arena.fingerprint();
    let server = TestServer::start(arena, ServerConfig::default()).unwrap();
    let first = OnlineClient::connect(server.local_addr(), &fingerprint).unwrap();
    let second = OnlineClient::connect(server.local_addr(), &fingerprint).unwrap();
    for client in [&first, &second] {
        let snapshot = wait_snapshot(client, |snapshot| {
            snapshot.observation.round.phase == RoundPhase::Warmup
        });
        assert!(snapshot.observation.visible.is_empty());
    }
}

#[test]
fn rejects_incompatible_handshakes_and_non_player_roles() {
    let arena = Arena::bundled();
    let fingerprint = arena.fingerprint();
    let server = TestServer::start(arena, ServerConfig::default()).unwrap();
    for (version, role, reason) in [
        (PROTOCOL_VERSION + 1, "player", "unsupported_version"),
        (PROTOCOL_VERSION, "admin", "unauthorized_role"),
        (PROTOCOL_VERSION, "spectator", "unauthorized_role"),
    ] {
        let mut socket = raw_socket(server.local_addr());
        send(&mut socket, &hello(version, role, &fingerprint));
        assert_eq!(
            read(&mut socket).unwrap(),
            json!({"version": PROTOCOL_VERSION, "type": "rejected", "reason": reason})
        );
    }
    assert!(matches!(
        OnlineClient::connect(server.local_addr(), "other-map"),
        Err(NetError::Rejected(RejectReason::MapMismatch))
    ));
    assert!(OnlineClient::connect(server.local_addr(), &fingerprint).is_ok());
    let metrics = server.finish().unwrap();
    assert_eq!(metrics.connections_rejected, 4);
    assert_eq!(metrics.players_joined, 1);
}

#[test]
fn times_out_silent_connections_and_releases_expired_sessions() {
    let arena = open_arena();
    let fingerprint = arena.fingerprint();
    let config = ServerConfig {
        handshake_timeout: Duration::from_millis(150),
        idle_timeout: Duration::from_millis(200),
        rejoin_window: Duration::from_millis(300),
        ..ServerConfig::default()
    };
    let rejoin_window = config.rejoin_window;
    let server = TestServer::start(arena, config).unwrap();
    let mut silent = raw_socket(server.local_addr());
    assert_eq!(
        read(&mut silent).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );

    let mut idle = raw_socket(server.local_addr());
    send(&mut idle, &hello(PROTOCOL_VERSION, "player", &fingerprint));
    let welcome = read(&mut idle).unwrap();
    assert_eq!(welcome["type"], "welcome");
    let session: SessionInfo = serde_json::from_value(welcome).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        assert!(
            Instant::now() < deadline,
            "idle connection did not time out"
        );
        match read(&mut idle) {
            Ok(message) => assert_eq!(message["type"], "snapshot"),
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
                break;
            }
        }
    }
    thread::sleep(rejoin_window + Duration::from_millis(40));
    assert!(matches!(
        OnlineClient::rejoin(server.local_addr(), &fingerprint, session.rejoin_token),
        Err(NetError::Rejected(RejectReason::InvalidRejoinToken))
    ));
    let replacement = OnlineClient::connect(server.local_addr(), &fingerprint).unwrap();
    assert_ne!(replacement.session().player_id, session.player_id);

    let metrics = server.finish().unwrap();
    assert_eq!(metrics.connection_timeouts, 2);
    assert_eq!(metrics.sessions_expired, 1);
}

fn raw_socket(addr: SocketAddr) -> TcpStream {
    let socket = TcpStream::connect_timeout(&addr, WAIT).unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    socket.set_write_timeout(Some(WAIT)).unwrap();
    socket
}

fn hello(version: u16, role: &str, fingerprint: &str) -> Value {
    json!({"version": version, "type": "hello", "role": role, "map_fingerprint": fingerprint})
}

fn send(socket: &mut TcpStream, value: &Value) {
    let payload = serde_json::to_vec(value).unwrap();
    socket
        .write_all(&u32::try_from(payload.len()).unwrap().to_be_bytes())
        .unwrap();
    socket.write_all(&payload).unwrap();
}

fn read(socket: &mut TcpStream) -> io::Result<Value> {
    let mut header = [0; 4];
    socket.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    assert!((1..=256 * 1024).contains(&length));
    let mut payload = vec![0; length];
    socket.read_exact(&mut payload)?;
    Ok(serde_json::from_slice(&payload)?)
}
