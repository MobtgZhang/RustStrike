use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ruststrike_core::{PlayerId, PlayerInput, TICK_HZ, Team, Tick};
use ruststrike_gameplay::{Arena, DEFAULT_SEED, Game, MatchRules};
use serde::Serialize;

use crate::ReplayRecorder;

use super::wire::{
    BATCH_LIMIT, CLIENT_FRAME_LIMIT, ClientMessage, EVENT_LIMIT, POLL_INTERVAL, SERVER_FRAME_LIMIT,
    ServerMessage, Transport,
};
use super::{
    Capabilities, DEFAULT_LISTEN, NetError, PROTOCOL_VERSION, PlayerToken, RejectReason,
    RejoinToken, ServerMode, SessionInfo, Snapshot,
};

const MAX_CONNECTIONS: usize = 32;
const ACCEPT_BATCH: usize = 4;
const TICK_INTERVAL: Duration = Duration::from_nanos(1_000_000_000_u64.div_ceil(TICK_HZ as u64));
const CONTROL_HOLD_TICKS: Tick = TICK_HZ as Tick / 4;
const DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub listen: SocketAddr,
    pub mode: ServerMode,
    /// Required in private mode. Keep the credential in local configuration.
    pub player_token: Option<PlayerToken>,
    pub rules: MatchRules,
    pub seed: u64,
    pub handshake_timeout: Duration,
    pub idle_timeout: Duration,
    pub rejoin_window: Duration,
}

impl ServerConfig {
    /// Validates server settings without creating a listening socket.
    pub fn validate(&self) -> Result<()> {
        ensure!(self.rules.is_valid(), "invalid match rule limits");
        match self.mode {
            ServerMode::Public => ensure!(
                self.player_token.is_none(),
                "player token requires private mode"
            ),
            ServerMode::Private => ensure!(
                self.player_token.is_some(),
                "private mode requires a player token"
            ),
        }
        for (name, duration) in [
            ("handshake timeout", self.handshake_timeout),
            ("idle timeout", self.idle_timeout),
            ("rejoin window", self.rejoin_window),
        ] {
            ensure!(
                (Duration::from_millis(10)..=Duration::from_secs(60)).contains(&duration),
                "{name} must be between 10 ms and 60 s"
            );
        }
        Ok(())
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN,
            mode: ServerMode::Public,
            player_token: None,
            rules: MatchRules::default(),
            seed: DEFAULT_SEED,
            handshake_timeout: Duration::from_secs(3),
            idle_timeout: Duration::from_secs(5),
            rejoin_window: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ServerMetrics {
    pub ticks: u64,
    pub tick_overruns: u64,
    pub schedule_resets: u64,
    pub max_tick_duration: Duration,
    pub max_tick_lateness: Duration,
    pub connections_accepted: u64,
    pub connections_rejected: u64,
    pub connections_at_capacity: u64,
    pub connection_timeouts: u64,
    pub players_joined: u64,
    pub players_rejoined: u64,
    pub sessions_expired: u64,
    pub discovery_requests: u64,
    pub protocol_errors: u64,
    pub inputs_accepted: u64,
    pub inputs_superseded: u64,
    pub inputs_stale: u64,
    pub snapshots_generated: u64,
    pub snapshots_superseded: u64,
    pub event_backlog_disconnects: u64,
    pub frames_read: u64,
    pub frames_written: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub max_snapshot_bytes: usize,
    pub players: BTreeMap<PlayerId, PlayerTraffic>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct PlayerTraffic {
    pub bytes_read: u64,
    pub bytes_written: u64,
}

/// A headless simulation with one owner for the game and bounded nonblocking
/// I/O. The game ticks even when no players are connected.
pub struct DedicatedServer {
    listener: TcpListener,
    config: ServerConfig,
    capabilities: Capabilities,
    game: Game,
    recorder: Option<ReplayRecorder>,
    sessions: BTreeMap<PlayerId, Session>,
    peers: VecDeque<Peer>,
    metrics: ServerMetrics,
}

impl DedicatedServer {
    pub fn bind(config: ServerConfig, arena: Arena) -> Result<Self> {
        config.validate()?;
        let capabilities = Capabilities {
            protocol_version: PROTOCOL_VERSION,
            map_fingerprint: arena.fingerprint(),
            tick_hz: TICK_HZ,
            mode: config.mode,
            rules: config.rules,
            supported_roles: vec!["player".into()],
            max_players: Team::ALL
                .into_iter()
                .map(|team| arena.team_spawns(team).count())
                .sum(),
            max_connections: MAX_CONNECTIONS,
            max_client_frame_bytes: CLIENT_FRAME_LIMIT,
            max_server_frame_bytes: SERVER_FRAME_LIMIT,
            idle_timeout_ms: config.idle_timeout.as_millis() as u64,
            rejoin_window_ms: config.rejoin_window.as_millis() as u64,
        };
        let game = Game::with_rules(arena, config.rules, config.seed)?;
        let listener = TcpListener::bind(config.listen)
            .with_context(|| format!("bind RustStrike server to {}", config.listen))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            config,
            capabilities,
            game,
            recorder: None,
            sessions: BTreeMap::new(),
            peers: VecDeque::with_capacity(MAX_CONNECTIONS),
            metrics: ServerMetrics::default(),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Attaches a fresh recorder created for the same arena, rules, and seed as this server.
    pub fn with_recorder(mut self, recorder: ReplayRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Runs at the gameplay tick rate until stopped or the tick budget is
    /// exhausted, then gives pending snapshots a short period to flush.
    pub fn run(self, shutdown: &AtomicBool, tick_limit: Option<Tick>) -> Result<ServerMetrics> {
        self.run_with_metrics(shutdown, tick_limit, |_| {})
    }

    /// Reports a local metrics sample every five seconds. Keep the callback
    /// brief to avoid delaying simulation ticks.
    pub fn run_with_metrics(
        mut self,
        shutdown: &AtomicBool,
        tick_limit: Option<Tick>,
        mut report: impl FnMut(&ServerMetrics),
    ) -> Result<ServerMetrics> {
        let result = self.run_loop(shutdown, tick_limit, &mut report);
        if result.is_ok() {
            self.drain();
        }
        let finished = self.recorder.take().map(ReplayRecorder::finish).transpose();
        result?;
        finished.context("finish server replay")?;
        Ok(self.metrics)
    }

    fn run_loop(
        &mut self,
        shutdown: &AtomicBool,
        tick_limit: Option<Tick>,
        report: &mut impl FnMut(&ServerMetrics),
    ) -> Result<()> {
        let mut deadline = Instant::now() + TICK_INTERVAL;
        let report_interval = Duration::from_secs(5);
        let mut next_report = Instant::now() + report_interval;
        while !shutdown.load(Ordering::Relaxed)
            && tick_limit.is_none_or(|limit| self.metrics.ticks < limit)
        {
            let now = Instant::now();
            if now >= deadline {
                self.metrics.max_tick_lateness = self.metrics.max_tick_lateness.max(now - deadline);
                self.tick()?;
                let elapsed = now.elapsed();
                self.metrics.max_tick_duration = self.metrics.max_tick_duration.max(elapsed);
                self.metrics.tick_overruns += u64::from(elapsed > TICK_INTERVAL);
                deadline += TICK_INTERVAL;
                if Instant::now().saturating_duration_since(deadline) >= TICK_INTERVAL * 4 {
                    self.metrics.schedule_resets += 1;
                    deadline = Instant::now() + TICK_INTERVAL;
                }
                continue;
            }

            self.expire_sessions(now)?;
            self.accept(now)?;
            self.poll_peers(deadline.min(now + POLL_INTERVAL))?;
            if now >= next_report {
                report(&self.metrics);
                next_report = now + report_interval;
            }
            thread::sleep(
                deadline
                    .min(now + POLL_INTERVAL)
                    .saturating_duration_since(Instant::now()),
            );
        }
        Ok(())
    }

    fn accept(&mut self, now: Instant) -> Result<()> {
        for _ in 0..ACCEPT_BATCH {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) => match error.kind() {
                    io::ErrorKind::WouldBlock => break,
                    io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted => continue,
                    _ => return Err(error).context("accept player connection"),
                },
            };
            self.metrics.connections_accepted += 1;
            if self.peers.len() == MAX_CONNECTIONS {
                self.metrics.connections_at_capacity += 1;
                continue;
            }
            match Peer::new(stream, now) {
                Ok(peer) => self.peers.push_back(peer),
                Err(_) => self.metrics.connections_rejected += 1,
            }
        }
        Ok(())
    }

    fn poll_peers(&mut self, until: Instant) -> Result<()> {
        for _ in 0..self.peers.len() {
            let now = Instant::now();
            if now >= until {
                break;
            }
            let Some(mut peer) = self.peers.pop_front() else {
                break;
            };
            let keep = self.poll_peer(&mut peer, now)?;
            self.collect_traffic(&mut peer);
            if keep {
                self.peers.push_back(peer);
            } else if let PeerState::Playing(id) = peer.state {
                if let Some(session) = self.sessions.get_mut(&id) {
                    session.detach(now);
                }
            }
        }
        Ok(())
    }

    fn poll_peer(&mut self, peer: &mut Peer, now: Instant) -> Result<bool> {
        let timeout = match peer.state {
            PeerState::Handshake | PeerState::Closing => self.config.handshake_timeout,
            PeerState::Playing(_) => self.config.idle_timeout,
        };
        if now.duration_since(peer.last_receive) >= timeout
            || peer
                .transport
                .output_started
                .is_some_and(|start| now.duration_since(start) >= timeout)
        {
            self.metrics.connection_timeouts += 1;
            return Ok(false);
        }
        if peer.event_overflow {
            self.metrics.event_backlog_disconnects += 1;
            return Ok(false);
        }

        for _ in 0..BATCH_LIMIT {
            if peer.state == PeerState::Closing {
                break;
            }
            let envelope = match peer.transport.receive::<ClientMessage>() {
                Ok(Some(envelope)) => envelope,
                Ok(None) => break,
                Err(error) => {
                    self.note_transport_error(&error);
                    return Ok(false);
                }
            };
            if envelope.version != PROTOCOL_VERSION {
                if peer.state == PeerState::Handshake {
                    self.reject(peer, RejectReason::UnsupportedVersion);
                    break;
                }
                self.metrics.protocol_errors += 1;
                return Ok(false);
            }
            if !self.handle(peer, envelope.message)? {
                return Ok(false);
            }
            peer.last_receive = now;
        }

        if let Err(error) = peer.flush(now) {
            self.note_transport_error(&error);
            return Ok(false);
        }
        Ok(peer.state != PeerState::Closing || peer.has_output())
    }

    fn handle(&mut self, peer: &mut Peer, message: ClientMessage) -> Result<bool> {
        match (peer.state, message) {
            (PeerState::Handshake, ClientMessage::Discover) => {
                self.metrics.discovery_requests += 1;
                peer.close_with(ServerMessage::Capabilities(self.capabilities.clone()));
            }
            (
                PeerState::Handshake,
                ClientMessage::Hello {
                    role,
                    map_fingerprint,
                    rejoin_token,
                    player_token,
                },
            ) => {
                self.join(
                    peer,
                    &role,
                    &map_fingerprint,
                    rejoin_token,
                    player_token.as_ref(),
                )?;
            }
            (PeerState::Handshake, _) => self.reject(peer, RejectReason::ExpectedHandshake),
            (PeerState::Playing(_), ClientMessage::Keepalive) => {}
            (PeerState::Playing(id), ClientMessage::Input { sequence, input }) => {
                let Some(input) = input.validated() else {
                    self.metrics.protocol_errors += 1;
                    return Ok(false);
                };
                let Some(session) = self.sessions.get_mut(&id) else {
                    return Ok(false);
                };
                match session.offer_input(sequence, input) {
                    InputStatus::Stale => self.metrics.inputs_stale += 1,
                    InputStatus::Accepted => self.metrics.inputs_accepted += 1,
                    InputStatus::Superseded => {
                        self.metrics.inputs_accepted += 1;
                        self.metrics.inputs_superseded += 1;
                    }
                }
            }
            _ => {
                self.metrics.protocol_errors += 1;
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn join(
        &mut self,
        peer: &mut Peer,
        role: &str,
        map_fingerprint: &str,
        token: Option<RejoinToken>,
        player_token: Option<&PlayerToken>,
    ) -> Result<()> {
        if role != "player" {
            self.reject(peer, RejectReason::UnauthorizedRole);
            return Ok(());
        }
        if let Some(required) = &self.config.player_token {
            if !player_token.is_some_and(|supplied| required.matches(supplied)) {
                self.reject(peer, RejectReason::InvalidPlayerToken);
                return Ok(());
            }
        }
        if map_fingerprint != self.capabilities.map_fingerprint {
            self.reject(peer, RejectReason::MapMismatch);
            return Ok(());
        }
        let (id, session) = if let Some(token) = token {
            let Some((&id, session)) = self
                .sessions
                .iter_mut()
                .find(|(_, session)| session.token.matches(&token))
            else {
                self.reject(peer, RejectReason::InvalidRejoinToken);
                return Ok(());
            };
            if session.detached_at.take().is_none() {
                self.reject(peer, RejectReason::SessionActive);
                return Ok(());
            }
            self.metrics.players_rejoined += 1;
            (id, session)
        } else {
            let Some(id) = self.game.join() else {
                self.reject(peer, RejectReason::ServerFull);
                return Ok(());
            };
            if let Some(recorder) = &mut self.recorder {
                recorder.record_join(id)?;
            }
            self.metrics.players_joined += 1;
            (id, self.sessions.entry(id).or_insert_with(Session::new))
        };
        peer.state = PeerState::Playing(id);
        peer.response = Some(ServerMessage::Welcome(SessionInfo {
            player_id: id,
            rejoin_token: session.token.clone(),
            capabilities: self.capabilities.clone(),
            ack_sequence: session.ack_sequence,
        }));
        Ok(())
    }

    fn reject(&mut self, peer: &mut Peer, reason: RejectReason) {
        self.metrics.connections_rejected += 1;
        peer.close_with(ServerMessage::Rejected { reason });
    }

    fn expire_sessions(&mut self, now: Instant) -> Result<()> {
        let expired: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(&id, session)| {
                session
                    .detached_at
                    .filter(|&start| now.duration_since(start) >= self.config.rejoin_window)
                    .map(|_| id)
            })
            .collect();
        for id in expired {
            self.sessions.remove(&id);
            self.metrics.players.remove(&id);
            self.game.leave(id);
            if let Some(recorder) = &mut self.recorder {
                recorder.record_leave(id)?;
            }
            self.metrics.sessions_expired += 1;
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<()> {
        let tick = self.game.current_tick() + 1;
        let inputs = self
            .sessions
            .iter_mut()
            .filter_map(|(&id, session)| session.input_for_tick(tick).map(|input| (id, input)))
            .collect();
        let events = self.game.tick(&inputs);
        if let Some(recorder) = &mut self.recorder {
            recorder.record_tick(&inputs, &events, &self.game)?;
        }
        self.metrics.ticks += 1;

        for peer in &mut self.peers {
            let PeerState::Playing(id) = peer.state else {
                continue;
            };
            if peer.event_overflow {
                continue;
            }
            let Some(session) = self.sessions.get(&id) else {
                continue;
            };
            let Some(observation) = self.game.observe(id) else {
                continue;
            };
            let mut pending = match peer.snapshot.take() {
                Some(snapshot) => {
                    self.metrics.snapshots_superseded += 1;
                    snapshot.events
                }
                None => Vec::new(),
            };
            for event in events.iter().filter(|event| event.visible_to(id)) {
                if pending.len() == EVENT_LIMIT {
                    peer.event_overflow = true;
                    break;
                }
                pending.push(event.clone());
            }
            if !peer.event_overflow {
                self.metrics.snapshots_generated += 1;
                peer.snapshot = Some(Snapshot {
                    observation,
                    ack_sequence: session.ack_sequence,
                    events: pending,
                });
            }
        }
        Ok(())
    }

    fn note_transport_error(&mut self, error: &NetError) {
        if matches!(error, NetError::Protocol(_)) {
            self.metrics.protocol_errors += 1;
        }
    }

    fn collect_traffic(&mut self, peer: &mut Peer) {
        let traffic = std::mem::take(&mut peer.transport.traffic);
        self.metrics.frames_written += traffic.frames_written;
        self.metrics.frames_read += traffic.frames_read;
        self.metrics.bytes_written += traffic.bytes_written;
        self.metrics.bytes_read += traffic.bytes_read;
        self.metrics.max_snapshot_bytes = self
            .metrics
            .max_snapshot_bytes
            .max(traffic.max_snapshot_bytes);
        if let PeerState::Playing(id) = peer.state {
            let player = self.metrics.players.entry(id).or_default();
            player.bytes_read += traffic.bytes_read;
            player.bytes_written += traffic.bytes_written;
        }
    }

    fn drain(&mut self) {
        let deadline = Instant::now() + DRAIN_TIMEOUT;
        while !self.peers.is_empty() && Instant::now() < deadline {
            for _ in 0..self.peers.len() {
                let Some(mut peer) = self.peers.pop_front() else {
                    break;
                };
                let result = peer.flush(Instant::now());
                self.collect_traffic(&mut peer);
                match result {
                    Ok(()) if peer.has_output() => self.peers.push_back(peer),
                    Err(error) => self.note_transport_error(&error),
                    Ok(()) => {}
                }
            }
            if !self.peers.is_empty() {
                thread::sleep(POLL_INTERVAL);
            }
        }
        self.peers.clear();
    }
}

struct Session {
    token: RejoinToken,
    detached_at: Option<Instant>,
    ack_sequence: u64,
    pending_input: Option<(u64, PlayerInput)>,
    last_input: Option<(Tick, PlayerInput)>,
}

enum InputStatus {
    Stale,
    Accepted,
    Superseded,
}

impl Session {
    fn new() -> Self {
        Self {
            token: RejoinToken::generate(),
            detached_at: None,
            ack_sequence: 0,
            pending_input: None,
            last_input: None,
        }
    }

    fn detach(&mut self, now: Instant) {
        self.detached_at = Some(now);
        self.pending_input = None;
        self.last_input = None;
    }

    fn offer_input(&mut self, sequence: u64, mut input: PlayerInput) -> InputStatus {
        if sequence <= self.ack_sequence {
            return InputStatus::Stale;
        }
        let replaced = if let Some((pending_sequence, pending)) = self.pending_input {
            if sequence <= pending_sequence {
                return InputStatus::Stale;
            }
            input.jump |= pending.jump;
            input.reload |= pending.reload;
            input.select = input.select.or(pending.select);
            true
        } else {
            false
        };
        self.pending_input = Some((sequence, input));
        if replaced {
            InputStatus::Superseded
        } else {
            InputStatus::Accepted
        }
    }

    fn input_for_tick(&mut self, tick: Tick) -> Option<PlayerInput> {
        if let Some((sequence, input)) = self.pending_input.take() {
            self.ack_sequence = sequence;
            self.last_input = Some((
                tick,
                PlayerInput {
                    reload: false,
                    select: None,
                    ..input
                },
            ));
            return Some(input);
        }
        let (sample_tick, input) = self.last_input?;
        (tick - sample_tick <= CONTROL_HOLD_TICKS).then_some(input)
    }
}

#[derive(PartialEq, Eq, Copy, Clone)]
enum PeerState {
    Handshake,
    Playing(PlayerId),
    Closing,
}

struct Peer {
    transport: Transport,
    state: PeerState,
    last_receive: Instant,
    response: Option<ServerMessage>,
    snapshot: Option<Snapshot>,
    event_overflow: bool,
}

impl Peer {
    fn new(stream: TcpStream, now: Instant) -> io::Result<Self> {
        Ok(Self {
            transport: Transport::new(stream, CLIENT_FRAME_LIMIT, SERVER_FRAME_LIMIT)?,
            state: PeerState::Handshake,
            last_receive: now,
            response: None,
            snapshot: None,
            event_overflow: false,
        })
    }

    fn close_with(&mut self, response: ServerMessage) {
        self.state = PeerState::Closing;
        self.response = Some(response);
    }

    fn has_output(&self) -> bool {
        self.response.is_some()
            || self.snapshot.is_some()
            || self.transport.output_started.is_some()
    }

    fn flush(&mut self, now: Instant) -> Result<(), NetError> {
        if self.transport.output_started.is_none() {
            if let Some(message) = self
                .response
                .take()
                .or_else(|| self.snapshot.take().map(ServerMessage::Snapshot))
            {
                let is_snapshot = matches!(message, ServerMessage::Snapshot(_));
                self.transport.queue(message, now)?;
                if is_snapshot {
                    self.transport.traffic.max_snapshot_bytes = self
                        .transport
                        .traffic
                        .max_snapshot_bytes
                        .max(self.transport.queued_payload_bytes());
                }
            }
        }
        self.transport.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authoritative_game_starts_with_the_configured_rules_and_seed() {
        let arena = Arena::bundled();
        let config = ServerConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            rules: MatchRules {
                score_limit: 2,
                ..MatchRules::default()
            },
            seed: 42,
            ..ServerConfig::default()
        };
        let expected = Game::with_rules(arena.clone(), config.rules, config.seed).unwrap();
        let default_seed_game =
            Game::with_rules(arena.clone(), config.rules, DEFAULT_SEED).unwrap();
        let server = DedicatedServer::bind(config, arena).unwrap();

        assert_eq!(server.game.digest().unwrap(), expected.digest().unwrap());
        assert_ne!(
            server.game.digest().unwrap(),
            default_seed_game.digest().unwrap()
        );
        assert_eq!(server.game.rules(), expected.rules());
    }
}
