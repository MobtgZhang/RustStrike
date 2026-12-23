use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ruststrike_core::{
    PlayerId, PlayerInput, RelayObjective, RoundPhase, RoundState, TICK_HZ, Team, Tick,
};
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
const TICK_BUCKET_MICROS: u64 = 100;
const TICK_BUCKET_COUNT: usize = 200;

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
    pub map_fingerprint: String,
    pub ticks: u64,
    pub tick_overruns: u64,
    pub schedule_resets: u64,
    pub max_tick_duration: Duration,
    pub tick_work_p50: Duration,
    pub tick_work_p95: Duration,
    pub tick_work_p99: Duration,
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
    pub round: Option<RoundState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<RelayObjective>,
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
    tick_work: [u64; TICK_BUCKET_COUNT],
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
            max_players: capacity(&arena, config.rules),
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
            metrics: ServerMetrics {
                map_fingerprint: capabilities.map_fingerprint.clone(),
                ..ServerMetrics::default()
            },
            tick_work: [0; TICK_BUCKET_COUNT],
            capabilities,
            game,
            recorder: None,
            sessions: BTreeMap::new(),
            peers: VecDeque::with_capacity(MAX_CONNECTIONS),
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
        report: impl FnMut(&ServerMetrics),
    ) -> Result<ServerMetrics> {
        self.run_map(shutdown, tick_limit, false, report)
            .map(|(metrics, _)| metrics)
    }

    /// Runs one arena and optionally returns when a match has a winner. Finishes the current recording.
    pub fn run_map(
        &mut self,
        shutdown: &AtomicBool,
        tick_limit: Option<Tick>,
        stop_at_match_end: bool,
        mut report: impl FnMut(&ServerMetrics),
    ) -> Result<(ServerMetrics, bool)> {
        let result = self.run_loop(shutdown, tick_limit, stop_at_match_end, &mut report);
        if result.is_ok() {
            self.drain();
        }
        let finished = self.recorder.take().map(ReplayRecorder::finish).transpose();
        let match_completed = result?;
        finished.context("finish server replay")?;
        self.update_tick_percentiles();
        Ok((self.metrics.clone(), match_completed))
    }

    /// Replaces the completed arena on the existing listener. Clients join a new session.
    pub fn rotate_to(&mut self, arena: Arena) -> Result<()> {
        ensure!(
            self.game.round().phase == RoundPhase::Finished && self.recorder.is_none(),
            "finish the map and its recording before rotating"
        );
        let game = Game::with_rules(arena, self.config.rules, self.config.seed)?;
        self.capabilities.map_fingerprint = game.arena().fingerprint();
        self.capabilities.max_players = capacity(game.arena(), self.config.rules);
        self.peers.clear();
        self.sessions.clear();
        self.metrics = ServerMetrics {
            map_fingerprint: self.capabilities.map_fingerprint.clone(),
            ..ServerMetrics::default()
        };
        self.tick_work.fill(0);
        self.game = game;
        Ok(())
    }

    fn update_tick_percentiles(&mut self) {
        let sample_count = self.metrics.ticks;
        let upper_bound = |percentile: u128| {
            if sample_count == 0 {
                return Duration::ZERO;
            }
            let rank = (u128::from(sample_count) * percentile).div_ceil(100);
            let mut cumulative = 0;
            for (bucket, count) in self.tick_work[..TICK_BUCKET_COUNT - 1].iter().enumerate() {
                cumulative += u128::from(*count);
                if cumulative >= rank {
                    return Duration::from_micros((bucket as u64 + 1) * TICK_BUCKET_MICROS)
                        .min(self.metrics.max_tick_duration);
                }
            }
            self.metrics.max_tick_duration
        };
        self.metrics.tick_work_p50 = upper_bound(50);
        self.metrics.tick_work_p95 = upper_bound(95);
        self.metrics.tick_work_p99 = upper_bound(99);
    }

    fn run_loop(
        &mut self,
        shutdown: &AtomicBool,
        tick_limit: Option<Tick>,
        stop_at_match_end: bool,
        report: &mut impl FnMut(&ServerMetrics),
    ) -> Result<bool> {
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
                let bucket = (elapsed.as_micros() / u128::from(TICK_BUCKET_MICROS))
                    .min((TICK_BUCKET_COUNT - 1) as u128) as usize;
                self.tick_work[bucket] += 1;
                self.metrics.max_tick_duration = self.metrics.max_tick_duration.max(elapsed);
                self.metrics.tick_overruns += u64::from(elapsed > TICK_INTERVAL);
                if stop_at_match_end && self.game.round().phase == RoundPhase::Finished {
                    return Ok(true);
                }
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
                self.update_tick_percentiles();
                report(&self.metrics);
                next_report = now + report_interval;
            }
            thread::sleep(
                deadline
                    .min(now + POLL_INTERVAL)
                    .saturating_duration_since(Instant::now()),
            );
        }
        Ok(false)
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
                    if self.game.set_relay_presence(id, false)
                        && let Some(recorder) = &self.recorder
                    {
                        recorder.record_relay_presence(id, false)?;
                    }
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
            if self.game.set_relay_presence(id, true)
                && let Some(recorder) = &self.recorder
            {
                recorder.record_relay_presence(id, true)?;
            }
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
        self.metrics.round = Some(self.game.round());
        self.metrics.relay = self.game.relay();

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
            for event in events
                .iter()
                .filter_map(|event| self.game.event_for(id, event))
            {
                if pending.len() == EVENT_LIMIT {
                    peer.event_overflow = true;
                    break;
                }
                pending.push(event);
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

fn capacity(arena: &Arena, rules: MatchRules) -> usize {
    if rules.cooperative {
        return arena.team_spawns(Team::Aqua).count();
    }
    Team::ALL
        .into_iter()
        .map(|team| arena.team_spawns(team).count())
        .sum()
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
            if pending.fire && !input.fire {
                input.fire = true;
                input.view_tick = pending.view_tick;
                input.yaw = pending.yaw;
                input.pitch = pending.pitch;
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
                    fire: false,
                    view_tick: None,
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
    fn coalesced_tap_keeps_aim_and_fires_only_once() {
        let mut s = Session::new();
        let tap = PlayerInput {
            fire: true,
            yaw: 0.7,
            pitch: 0.4,
            view_tick: Some(5),
            ..Default::default()
        };
        s.offer_input(1, tap);
        s.offer_input(
            2,
            PlayerInput {
                forward: 1.,
                ..Default::default()
            },
        );
        assert_eq!(
            s.input_for_tick(8),
            Some(PlayerInput { forward: 1., ..tap })
        );
        let held = s.input_for_tick(9).unwrap();
        assert!(!held.fire && held.view_tick.is_none() && held.forward == 1.);
    }

    #[test]
    fn rotation_updates_capacity_and_fingerprint_on_the_same_listener() -> Result<()> {
        let config = ServerConfig {
            listen: "127.0.0.1:0".parse()?,
            rules: MatchRules {
                relay_control: true,
                warmup_ticks: 1,
                round_ticks: 60,
                score_limit: 1,
                ..MatchRules::default()
            },
            ..ServerConfig::default()
        };
        let mut server = DedicatedServer::bind(config, Arena::breakwater_terminal())?;
        let address = server.local_addr()?;
        let original = server.capabilities().map_fingerprint.clone();
        assert!(server.rotate_to(Arena::breakwater_terminal()).is_err());
        server.game.join().unwrap();
        server.game.join().unwrap();
        let (metrics, completed) =
            server.run_map(&AtomicBool::new(false), Some(65), true, |_| {})?;
        assert!(completed);
        assert_eq!(metrics.ticks, 62);
        assert!(Duration::ZERO < metrics.tick_work_p50);
        assert!(metrics.tick_work_p50 <= metrics.tick_work_p95);
        assert!(metrics.tick_work_p95 <= metrics.tick_work_p99);
        assert!(metrics.tick_work_p99 <= metrics.max_tick_duration);
        let map = include_str!("../../../../assets/maps/breakwater-terminal.toml").replacen(
            "Breakwater Terminal",
            "Breakwater Rotation",
            1,
        );
        server.rotate_to(Arena::parse(&map)?)?;
        assert_eq!(server.local_addr()?, address);
        assert_ne!(server.capabilities().map_fingerprint, original);
        assert_eq!(server.capabilities().max_players, 16);
        assert_eq!(server.game.round().scores, [0; 2]);
        assert_eq!(server.game.player_count(), 0);
        assert_eq!(server.metrics.tick_work_p99, Duration::ZERO);
        assert_eq!(server.tick_work.iter().sum::<u64>(), 0);
        Ok(())
    }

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
