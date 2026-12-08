use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use ruststrike_api::{
    Replay,
    net::{NetError, OnlineClient, PlayerToken, RejoinToken},
};
use ruststrike_core::{
    GameEvent, Motion, Observation, PlayerId, PlayerInput, RoundPhase, TICK_HZ, Tick, VisiblePlayer,
};
use ruststrike_gameplay::{Arena, Game, OperationView, Skirmish, simulate_motion};

pub enum SessionKind {
    Training,
    Skirmish {
        count: usize,
        seed: u64,
        operation: bool,
    },
    Online(SocketAddr, Option<PlayerToken>),
    Replay(PathBuf),
}

pub struct Update {
    pub reset_aim: Option<Motion>,
    pub events: Vec<GameEvent>,
}

pub struct VisiblePose {
    pub player: VisiblePlayer,
    pub stride: f32,
    pub lift: f32,
    pub lean: f32,
}

impl Update {
    fn empty() -> Self {
        Self {
            reset_aim: None,
            events: Vec::new(),
        }
    }
}

pub struct Session {
    source: Source,
    latest: Option<Observation>,
    previous: Option<(Tick, Vec<VisiblePlayer>)>,
    last_snapshot: Instant,
    motion: Option<Motion>,
}

enum Source {
    Training {
        game: Box<Game>,
        local: PlayerId,
    },
    Skirmish(Box<Skirmish>),
    Online(Box<Online>),
    Replay {
        data: Box<Replay>,
        local: Option<PlayerId>,
        paused: bool,
    },
}

struct Online {
    connection: Option<OnlineClient>,
    endpoint: SocketAddr,
    player_token: Option<PlayerToken>,
    reconnect: Option<mpsc::Receiver<Result<OnlineClient, NetError>>>,
    pending: VecDeque<(u64, PlayerInput, Instant)>,
    ack_ms: f32,
    skips: u64,
    status: &'static str,
}

impl Session {
    pub fn new(arena: &Arena, kind: SessionKind) -> Result<Self> {
        let (source, latest) = match kind {
            SessionKind::Training => {
                let mut game = Box::new(Game::new(arena.clone()));
                let local = game.join().context("training player spawn unavailable")?;
                game.join_target()
                    .context("training target spawn unavailable")?;
                let latest = game.observe(local);
                (Source::Training { game, local }, latest)
            }
            SessionKind::Skirmish {
                count,
                seed,
                operation,
            } => {
                let game = Box::new(if operation {
                    Skirmish::with_operation(arena.clone(), count, seed)?
                } else {
                    Skirmish::new(arena.clone(), count, seed)?
                });
                let latest = game.observe();
                (Source::Skirmish(game), Some(latest))
            }
            SessionKind::Online(endpoint, player_token) => {
                let fingerprint = arena.fingerprint();
                let connection = match &player_token {
                    Some(token) => OnlineClient::connect_private(endpoint, fingerprint, token),
                    None => OnlineClient::connect(endpoint, fingerprint),
                }
                .context("join server")?;
                log::info!(
                    "joined {endpoint} as player {}",
                    connection.session().player_id
                );
                (
                    Source::Online(Box::new(Online {
                        connection: Some(connection),
                        endpoint,
                        player_token,
                        reconnect: None,
                        pending: VecDeque::new(),
                        ack_ms: 0.0,
                        skips: 0,
                        status: "LINKING",
                    })),
                    None,
                )
            }
            SessionKind::Replay(path) => {
                let data = Box::new(Replay::open(&path, arena.clone())?);
                (
                    Source::Replay {
                        data,
                        local: None,
                        paused: false,
                    },
                    None,
                )
            }
        };
        let motion = latest.as_ref().map(|observation| observation.local.motion);
        Ok(Self {
            source,
            latest,
            previous: None,
            last_snapshot: Instant::now(),
            motion,
        })
    }

    pub fn tick(
        &mut self,
        arena: &Arena,
        input: PlayerInput,
        interact: bool,
        now: Instant,
    ) -> Result<Update> {
        let mut update = Update::empty();
        let mut snapshot = None;
        let mut predict = false;
        match &mut self.source {
            Source::Training { game, local } => {
                update.events = game.tick(&BTreeMap::from([(*local, input)]));
                snapshot = game.observe(*local);
            }
            Source::Skirmish(game) => {
                update.events = game.tick_with_interaction(input, interact);
                snapshot = Some(game.observe());
            }
            Source::Online(online) => {
                if let Some(receiver) = &online.reconnect {
                    match receiver.try_recv() {
                        Ok(Ok(connection)) => {
                            online.reconnect = None;
                            online.connection = Some(connection);
                            online.status = "LINKING";
                            online.pending.clear();
                            self.latest = None;
                            self.previous = None;
                            self.motion = None;
                        }
                        Ok(Err(error)) => {
                            log::warn!("reconnect failed: {error}");
                            online.reconnect = None;
                            online.status = "DISCONNECTED";
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            online.reconnect = None;
                            online.status = "DISCONNECTED";
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                if let Some(connection) = &mut online.connection {
                    let mut problem = None;
                    match connection.poll() {
                        Ok(Some(incoming)) => {
                            online.status = "LIVE LINK";
                            let ack = incoming.ack_sequence;
                            if let Some((_, _, sent)) = online
                                .pending
                                .iter()
                                .find(|(sequence, _, _)| *sequence == ack)
                            {
                                let latency =
                                    now.saturating_duration_since(*sent).as_secs_f32() * 1000.0;
                                online.ack_ms = if online.ack_ms == 0.0 {
                                    latency
                                } else {
                                    0.9 * online.ack_ms + 0.1 * latency
                                };
                            }
                            online.pending.retain(|(sequence, _, _)| *sequence > ack);
                            update.events = incoming.events;
                            snapshot = Some(incoming.observation);
                        }
                        Ok(None) => {}
                        Err(error) => problem = Some(error),
                    }
                    let reset = snapshot
                        .as_ref()
                        .is_some_and(|next| need_reset(self.latest.as_ref(), next));
                    if problem.is_none() && (snapshot.is_some() || self.latest.is_some()) {
                        let input = if reset {
                            let motion = snapshot
                                .as_ref()
                                .context("missing reset snapshot")?
                                .local
                                .motion;
                            online.pending.clear();
                            PlayerInput {
                                yaw: motion.yaw,
                                pitch: motion.pitch,
                                ..PlayerInput::default()
                            }
                        } else {
                            input
                        };
                        match connection.send_input(input) {
                            Ok(sequence) => {
                                if online.pending.len() == 120 {
                                    online.pending.pop_front();
                                    online.skips += 1;
                                }
                                online.pending.push_back((sequence, input, now));
                                predict = true;
                            }
                            Err(NetError::InputQueueFull) => online.skips += 1,
                            Err(error) => problem = Some(error),
                        }
                    }
                    if let Some(error) = problem {
                        log::warn!("network link lost: {error}");
                        let token = connection.rejoin_token();
                        online.connection = None;
                        online.pending.clear();
                        online.status = "RECONNECTING";
                        self.previous = None;
                        online.reconnect = Some(reconnect(
                            online.endpoint,
                            arena.fingerprint(),
                            token,
                            online.player_token.clone(),
                        )?);
                    }
                }
            }
            Source::Replay {
                data,
                local,
                paused,
            } => {
                if !*paused && data.tick() < data.end() {
                    update.events = data.step()?;
                }
                if local.is_none_or(|player| data.observe(player).is_none()) {
                    *local = data
                        .players()
                        .find(|state| !state.target)
                        .map(|state| state.id);
                }
                snapshot = local.and_then(|player| data.observe(player));
            }
        }

        if let Some(next) = snapshot {
            let reset = need_reset(self.latest.as_ref(), &next);
            if reset {
                update.reset_aim = Some(next.local.motion);
            }
            if let Some(previous) = self.latest.replace(next) {
                self.previous = Some((previous.tick, previous.visible));
            }
            self.last_snapshot = now;
            self.motion = self.latest.as_ref().map(|next| next.local.motion);
            if let (Source::Online(online), Some(next), Some(motion)) =
                (&self.source, &self.latest, &mut self.motion)
            {
                if can_move(next) {
                    for (_, input, _) in &online.pending {
                        simulate_motion(arena, motion, *input);
                    }
                }
            }
        } else if predict {
            if let (Some(next), Some(motion)) = (&self.latest, &mut self.motion) {
                if can_move(next) {
                    simulate_motion(arena, motion, input);
                }
            }
        }
        Ok(update)
    }

    pub fn is_replay(&self) -> bool {
        matches!(self.source, Source::Replay { .. })
    }
    pub fn observation(&self) -> Option<&Observation> {
        self.latest.as_ref()
    }
    pub fn motion(&self) -> Option<Motion> {
        self.motion
    }

    pub fn visible(&self, now: Instant) -> Vec<VisiblePose> {
        let Some(latest) = &self.latest else {
            return Vec::new();
        };
        if let Source::Online(online) = &self.source {
            if online.connection.is_none() {
                return Vec::new();
            }
        }
        let mut poses: Vec<_> = latest
            .visible
            .iter()
            .map(|&player| VisiblePose {
                player,
                stride: 0.0,
                lift: 0.0,
                lean: 0.0,
            })
            .collect();
        if let Some((previous_tick, previous)) = &self.previous {
            let interval = latest.tick.saturating_sub(*previous_tick);
            if interval > 0 && interval <= 15 {
                let alpha = (now
                    .saturating_duration_since(self.last_snapshot)
                    .as_secs_f32()
                    * TICK_HZ as f32
                    / interval as f32)
                    .clamp(0.0, 1.0);
                let tick = (previous_tick % (TICK_HZ as Tick * 5)) as f32 + alpha * interval as f32;
                let phase = tick * std::f32::consts::TAU * 2.0 / TICK_HZ as f32;
                for pose in &mut poses {
                    let player = &mut pose.player;
                    if let Some(last) = previous.iter().find(|last| last.id == player.id) {
                        let displacement = player.position - last.position;
                        if displacement.length_squared() < 8.0 {
                            let speed = displacement.with_y(0.0).length() * TICK_HZ as f32
                                / interval as f32;
                            let effort = (speed / 4.0).clamp(0.0, 1.0);
                            let phase = phase + player.id as f32 * 0.81;
                            pose.stride = phase.sin() * effort * 0.23;
                            pose.lift = phase.cos() * effort * 0.105;
                            pose.lean = effort * 0.12;
                            player.position = last.position.lerp(player.position, alpha);
                            let turn = (player.yaw - last.yaw + std::f32::consts::PI)
                                .rem_euclid(std::f32::consts::TAU)
                                - std::f32::consts::PI;
                            player.yaw = last.yaw + turn * alpha;
                        }
                    }
                }
            }
        }
        poses
    }

    pub fn status(&self) -> &'static str {
        match &self.source {
            Source::Training { .. } => "TRAINING",
            Source::Skirmish(game) if game.operation().is_some() => "OPERATION",
            Source::Skirmish(_) => "SKIRMISH",
            Source::Replay { .. } => "REPLAY",
            Source::Online(online) => online.status,
        }
    }

    pub fn is_skirmish(&self) -> bool {
        matches!(self.source, Source::Skirmish(_))
    }

    pub fn operation(&self) -> Option<OperationView<'_>> {
        match &self.source {
            Source::Skirmish(game) => game.operation(),
            _ => None,
        }
    }

    pub fn restart_operation(&mut self, now: Instant) -> Result<Option<Motion>> {
        if let Source::Skirmish(game) = &mut self.source
            && game.restart_operation()?
        {
            let state = game.observe();
            self.motion = Some(state.local.motion);
            self.latest = Some(state);
            self.previous = None;
            self.last_snapshot = now;
            return Ok(self.motion);
        }
        Ok(None)
    }

    pub fn spawn_protection(&self) -> Tick {
        match &self.source {
            Source::Skirmish(skirmish) => skirmish.spawn_protection(),
            _ => 0,
        }
    }

    pub fn network_info(&self) -> Option<(f32, u64)> {
        if let Source::Online(online) = &self.source {
            Some((online.ack_ms, online.skips))
        } else {
            None
        }
    }

    pub fn replay_info(&self) -> Option<(Tick, Tick, bool)> {
        if let Source::Replay { data, paused, .. } = &self.source {
            Some((data.tick(), data.end(), *paused))
        } else {
            None
        }
    }

    pub fn pause_replay(&mut self) {
        if let Source::Replay { paused, .. } = &mut self.source {
            *paused = !*paused;
        }
    }

    pub fn seek_replay(&mut self, delta: i64) -> Result<()> {
        if let Source::Replay { data, .. } = &mut self.source {
            data.seek(data.tick().saturating_add_signed(delta).min(data.end()))?;
            self.latest = None;
            self.previous = None;
        }
        Ok(())
    }
}

fn can_move(observation: &Observation) -> bool {
    observation.local.alive()
        && matches!(
            observation.round.phase,
            RoundPhase::Waiting | RoundPhase::Live
        )
}

fn need_reset(old: Option<&Observation>, next: &Observation) -> bool {
    old.is_none_or(|old| {
        old.local.id != next.local.id
            || (!old.local.alive() && next.local.alive())
            || (old.round.phase != next.round.phase
                && matches!(next.round.phase, RoundPhase::Warmup | RoundPhase::Waiting))
            || (old
                .local
                .motion
                .position
                .distance_squared(next.local.motion.position)
                > 36.0
                && next.round.phase != RoundPhase::Live)
    })
}

fn reconnect(
    endpoint: SocketAddr,
    map: String,
    token: RejoinToken,
    player_token: Option<PlayerToken>,
) -> Result<mpsc::Receiver<Result<OnlineClient, NetError>>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("ruststrike-rejoin".into())
        .spawn(move || {
            let mut last = Err(NetError::Disconnected("reconnect did not run".into()));
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(500));
                last = match &player_token {
                    Some(credential) => OnlineClient::rejoin_private(
                        endpoint,
                        map.clone(),
                        token.clone(),
                        credential,
                    ),
                    None => OnlineClient::rejoin(endpoint, map.clone(), token.clone()),
                };
                if last.is_ok() {
                    break;
                }
            }
            let _ = sender.send(last);
        })?;
    Ok(receiver)
}
