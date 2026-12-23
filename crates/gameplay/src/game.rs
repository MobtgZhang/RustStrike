use std::collections::BTreeMap;

use glam::{Vec2, Vec3};
use ruststrike_core::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Arena, BodyPose, Bounds, Spawn, simulate_motion};

pub const DEFAULT_SEED: u64 = 0x3987_4e6d_2370_0001;
const VIEW_DISTANCE: f32 = 90.0;
const INITIAL_CREDITS: u16 = 3;
const MAX_CREDITS: u16 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchRules {
    pub warmup_ticks: u64,
    pub round_ticks: u64,
    pub between_ticks: u64,
    pub score_limit: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relay_control: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requisition: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cooperative: bool,
}

impl Default for MatchRules {
    fn default() -> Self {
        Self {
            warmup_ticks: 120,
            round_ticks: 5400,
            between_ticks: 240,
            score_limit: 5,
            relay_control: false,
            requisition: false,
            cooperative: false,
        }
    }
}

impl MatchRules {
    pub fn validate_arena(self, arena: &Arena) -> anyhow::Result<()> {
        anyhow::ensure!(
            !(self.relay_control || self.cooperative)
                || arena
                    .operation()
                    .is_some_and(|operation| operation.mode == crate::OperationMode::Relays),
            "relay control requires an arena with two operation relay sites"
        );
        anyhow::ensure!(self.is_valid(), "invalid match rule limits");
        anyhow::ensure!(
            !self.cooperative || arena.team_spawns(Team::Aqua).count() >= 2,
            "cooperative calibration requires at least two Aqua starts"
        );
        Ok(())
    }

    pub fn is_valid(self) -> bool {
        (1..=3600).contains(&self.warmup_ticks)
            && (60..=72000).contains(&self.round_ticks)
            && (1..=3600).contains(&self.between_ticks)
            && (1..=30).contains(&self.score_limit)
            && !(self.cooperative && (self.relay_control || self.requisition))
    }
}

struct WeaponSpec {
    capacity: u8,
    reserve: u8,
    damage: u8,
    cooldown: Tick,
    spread: f32,
    kick: f32,
}

fn spec(weapon: Weapon) -> WeaponSpec {
    match weapon {
        Weapon::Pulse => WeaponSpec {
            capacity: 18,
            reserve: 54,
            damage: 34,
            cooldown: 7,
            spread: 0.005,
            kick: 0.004,
        },
        Weapon::Arc => WeaponSpec {
            capacity: 8,
            reserve: 32,
            damage: 55,
            cooldown: 13,
            spread: 0.002,
            kick: 0.009,
        },
    }
}

fn slot(weapon: Weapon) -> usize {
    match weapon {
        Weapon::Pulse => 0,
        Weapon::Arc => 1,
    }
}

fn loadout(weapon: Weapon) -> Loadout {
    let config = spec(weapon);
    Loadout {
        weapon,
        magazine: config.capacity,
        reserve: config.reserve,
        reload_at: None,
    }
}

#[derive(Debug, Clone, Serialize)]
struct Player {
    id: PlayerId,
    team: Team,
    spawn_index: usize,
    motion: Motion,
    health: u8,
    active: Weapon,
    arsenal: [Loadout; 2],
    next_shot: Tick,
    recoil: f32,
    phase: f32,
    hurt_at: Option<Tick>,
    target: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    requisition: Option<Requisition>,
}

impl Player {
    fn reset_requisition(&mut self) {
        if let Some(account) = &mut self.requisition {
            *account = Requisition {
                credits: INITIAL_CREDITS,
                kit: None,
                barrier: 0,
                round_award: 0,
            };
        }
    }

    fn purchase(&mut self, selection: Weapon) {
        let Some(account) = &mut self.requisition else {
            return;
        };
        let kit = match selection {
            Weapon::Pulse => Kit::Barrier,
            Weapon::Arc => Kit::Arc,
        };
        if account.kit.is_some() || account.credits < kit.cost() {
            return;
        }
        account.credits -= kit.cost();
        account.kit = Some(kit);
        match kit {
            Kit::Barrier => account.barrier = 30,
            Kit::Arc => self.active = Weapon::Arc,
        }
    }

    fn reset(&mut self, spawn: Spawn) {
        self.motion = Motion {
            position: spawn.position,
            velocity: Vec3::ZERO,
            yaw: spawn.yaw,
            pitch: 0.0,
            grounded: spawn.position.y == 0.0,
            crouching: false,
            jump_held: false,
        };
        self.health = 100;
        self.active = Weapon::Pulse;
        self.arsenal = [loadout(Weapon::Pulse), loadout(Weapon::Arc)];
        self.next_shot = 0;
        self.recoil = 0.0;
        self.phase = 0.;
        self.hurt_at = None;
        if let Some(account) = &mut self.requisition {
            account.kit = None;
            account.barrier = 0;
            account.round_award = 0;
        }
    }

    fn state(&self) -> PlayerState {
        PlayerState {
            id: self.id,
            team: self.team,
            motion: self.motion,
            health: self.health,
            loadout: self.arsenal[slot(self.active)],
            target: self.target,
        }
    }

    fn visible(&self, tick: Tick) -> VisiblePlayer {
        let loadout = self.arsenal[slot(self.active)];
        VisiblePlayer {
            id: self.id,
            team: self.team,
            position: self.motion.position,
            yaw: self.motion.yaw,
            pitch: self.motion.pitch,
            velocity: self.motion.velocity,
            grounded: self.motion.grounded,
            crouching: self.motion.crouching,
            target: self.target,
            phase: self.phase,
            weapon: self.active,
            reload: loadout.reload_at.map_or(0., |at| {
                1. - at.saturating_sub(tick) as f32 / self.active.reload_ticks() as f32
            }),
            kick: (self.recoil / spec(self.active).kick).min(1.),
            flinch: self
                .hurt_at
                .map_or(0., |at| (1. - tick.saturating_sub(at) as f32 / 9.).max(0.)),
        }
    }

    fn bounds(&self) -> Bounds {
        Bounds {
            min: self.motion.position - Vec3::new(PLAYER_RADIUS, 0.0, PLAYER_RADIUS),
            max: self.motion.position
                + Vec3::new(PLAYER_RADIUS, self.motion.height(), PLAYER_RADIUS),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct State {
    players: BTreeMap<PlayerId, Player>,
    next_id: PlayerId,
    tick: Tick,
    round: RoundState,
    rng: u64,
    history: std::collections::VecDeque<(Tick, Vec<VisiblePlayer>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay: Option<RelayObjective>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    relay_detached: std::collections::BTreeSet<PlayerId>,
}

#[derive(Debug, Clone)]
pub struct Game {
    arena: Arena,
    rules: MatchRules,
    state: State,
}

impl Game {
    pub fn new(arena: Arena) -> Self {
        Self::with_rules(arena, MatchRules::default(), DEFAULT_SEED)
            .expect("default rules are valid")
    }

    pub fn with_rules(arena: Arena, rules: MatchRules, seed: u64) -> anyhow::Result<Self> {
        rules.validate_arena(&arena)?;
        Ok(Self {
            arena,
            rules,
            state: State {
                players: BTreeMap::new(),
                next_id: 1,
                tick: 0,
                round: RoundState {
                    number: 0,
                    phase: RoundPhase::Waiting,
                    ends_at: 0,
                    scores: [0, 0],
                    winner: None,
                },
                rng: seed,
                history: Default::default(),
                relay: (rules.relay_control || rules.cooperative)
                    .then(|| relay_state(0, rules.cooperative)),
                relay_detached: Default::default(),
            },
        })
    }

    pub fn arena(&self) -> &Arena {
        &self.arena
    }
    pub fn rules(&self) -> MatchRules {
        self.rules
    }
    pub fn current_tick(&self) -> Tick {
        self.state.tick
    }
    pub fn player_count(&self) -> usize {
        self.state.players.len()
    }
    pub fn players(&self) -> impl Iterator<Item = PlayerState> + '_ {
        self.state.players.values().map(Player::state)
    }

    pub fn digest(&self) -> anyhow::Result<String> {
        Ok(format!("{:x}", Sha256::digest(self.checkpoint()?)))
    }

    pub fn checkpoint(&self) -> anyhow::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            RULES_VERSION,
            self.arena.fingerprint(),
            self.rules,
            &self.state,
        ))?)
    }

    pub fn join(&mut self) -> Option<PlayerId> {
        self.add_player(false, self.rules.cooperative.then_some(Team::Aqua))
    }

    pub fn join_target(&mut self) -> Option<PlayerId> {
        if self.rules.cooperative {
            return None;
        }
        self.add_player(true, Some(Team::Amber))
    }

    pub(crate) fn join_skirmish_bot(&mut self) -> Option<PlayerId> {
        self.add_player(false, Some(Team::Amber))
    }

    fn add_player(&mut self, target: bool, assigned: Option<Team>) -> Option<PlayerId> {
        let players = &mut self.state.players;
        let occupied = |team| {
            players
                .values()
                .filter(move |player| player.team == team)
                .count()
        };
        let mut teams = Team::ALL;
        teams.sort_by_key(|team| occupied(*team));
        let (team, spawn_index) = teams
            .into_iter()
            .filter(|team| assigned.is_none_or(|assigned| *team == assigned))
            .find_map(|team| {
                (0..self.arena.team_spawns(team).count())
                    .find(|index| {
                        !players
                            .values()
                            .any(|player| player.team == team && player.spawn_index == *index)
                    })
                    .map(|index| (team, index))
            })?;
        let spawn = spawn(&self.arena, team, spawn_index, target);
        let id = self.state.next_id;
        self.state.next_id = id.checked_add(1)?;
        let mut player = Player {
            id,
            team,
            spawn_index,
            motion: Motion {
                position: spawn.position,
                velocity: Vec3::ZERO,
                yaw: spawn.yaw,
                pitch: 0.0,
                grounded: false,
                crouching: false,
                jump_held: false,
            },
            health: 0,
            active: Weapon::Pulse,
            arsenal: [loadout(Weapon::Pulse), loadout(Weapon::Arc)],
            next_shot: 0,
            recoil: 0.0,
            phase: 0.,
            hurt_at: None,
            target,
            requisition: (self.rules.requisition && !target).then_some(Requisition {
                credits: INITIAL_CREDITS,
                kit: None,
                barrier: 0,
                round_award: 0,
            }),
        };
        player.reset(spawn);
        if self.state.round.phase == RoundPhase::Live {
            player.health = 0;
        }
        players.insert(id, player);
        Some(id)
    }

    pub fn leave(&mut self, id: PlayerId) {
        self.state.players.remove(&id);
        self.state.relay_detached.remove(&id);
    }

    pub fn set_relay_presence(&mut self, id: PlayerId, present: bool) -> bool {
        if self.state.relay.is_none() || !self.state.players.contains_key(&id) {
            return false;
        }
        if present {
            self.state.relay_detached.remove(&id)
        } else {
            self.state.relay_detached.insert(id)
        }
    }

    pub fn round(&self) -> RoundState {
        self.state.round
    }

    pub fn relay(&self) -> Option<RelayObjective> {
        self.state.relay
    }

    pub fn observe(&self, id: PlayerId) -> Option<Observation> {
        let local = self.state.players.get(&id)?.state();
        let eye = local.motion.eye();
        let forward = look(local.motion.yaw, local.motion.pitch);
        let visible = self
            .state
            .players
            .values()
            .filter(|player| {
                player.id != id
                    && player.health > 0
                    && local.alive()
                    && self.can_see(eye, forward, player)
            })
            .map(|player| player.visible(self.state.tick))
            .collect();
        Some(Observation {
            tick: self.state.tick,
            local,
            visible,
            round: self.state.round,
            relay: self.state.relay,
            requisition: self.state.players.get(&id)?.requisition,
            roster: self
                .state
                .players
                .values()
                .filter(|player| !player.target)
                .map(|player| ruststrike_core::RosterEntry {
                    id: player.id,
                    team: player.team,
                })
                .collect(),
        })
    }

    fn can_see(&self, eye: Vec3, forward: Vec3, player: &Player) -> bool {
        BodyPose::new(&self.arena, player.visible(self.state.tick))
            .samples()
            .into_iter()
            .any(|point| {
                let difference = point - eye;
                let distance = difference.length();
                distance < 1e-4
                    || (difference.dot(forward) > 0.0
                        && distance <= VIEW_DISTANCE
                        && self.arena.cast(eye, difference / distance, distance) >= distance - 1e-4)
            })
    }

    pub(crate) fn pose(&self, id: PlayerId) -> BodyPose {
        BodyPose::new(
            &self.arena,
            self.state.players[&id].visible(self.state.tick),
        )
    }

    pub fn event_for(&self, id: PlayerId, event: &GameEvent) -> Option<GameEvent> {
        if event.visible_to(id) {
            return Some(event.clone());
        }
        let EventKind::Shot { origin, .. } = event.kind else {
            return None;
        };
        let listener = self.state.players.get(&id)?;
        if listener.health == 0 && listener.hurt_at != Some(event.tick) {
            return None;
        }
        let eye = listener.motion.eye();
        let delta = origin - eye;
        let distance = delta.length();
        let muffled = self.arena.cast(eye, delta.normalize_or_zero(), distance) < distance - 0.01;
        if distance > if muffled { 32. } else { 58. } {
            return None;
        }
        let gain = if muffled { 0.31 } else { 0.76 };
        Some(GameEvent {
            tick: event.tick,
            kind: EventKind::Gunshot {
                sector: (delta.x.atan2(-delta.z) * 8. / std::f32::consts::PI).round() as i8,
                elevation: (delta.y / distance.max(1.) * 4.).round().clamp(-1., 1.) as i8,
                volume: (gain * 100. / (1. + distance / 12.)).round() as u8,
            },
        })
    }

    pub fn tick(&mut self, inputs: &BTreeMap<PlayerId, PlayerInput>) -> Vec<GameEvent> {
        self.simulate_tick(inputs, true, None)
    }

    pub(crate) fn start_skirmish(&mut self) {
        self.state.round.phase = RoundPhase::Live;
        self.state.round.number = 1;
    }

    pub(crate) fn tick_skirmish(
        &mut self,
        inputs: &BTreeMap<PlayerId, PlayerInput>,
        protected: Option<PlayerId>,
    ) -> Vec<GameEvent> {
        let events = self.simulate_tick(inputs, false, protected);
        for event in &events {
            if let EventKind::Eliminated { attacker, .. } = event.kind {
                let score =
                    &mut self.state.round.scores[self.state.players[&attacker].team.index()];
                *score = score.saturating_add(1);
            }
        }
        events
    }

    pub(crate) fn relocate(&mut self, id: PlayerId, position: Vec3, yaw: f32) -> bool {
        if !self.spawn_clear(id, position) {
            return false;
        }
        let Some(player) = self.state.players.get_mut(&id) else {
            return false;
        };
        player.reset(Spawn {
            position,
            yaw,
            team: player.team,
        });
        true
    }

    pub(crate) fn spawn_clear(&self, id: PlayerId, position: Vec3) -> bool {
        self.arena.standing_clear(position)
            && self.state.players.values().all(|player| {
                let offset = (player.motion.position - position).abs();
                player.id == id
                    || player.health == 0
                    || offset.x.max(offset.z) >= PLAYER_RADIUS * 2.0
                    || offset.y >= STAND_HEIGHT
            })
    }

    fn simulate_tick(
        &mut self,
        inputs: &BTreeMap<PlayerId, PlayerInput>,
        match_rounds: bool,
        protected: Option<PlayerId>,
    ) -> Vec<GameEvent> {
        self.state.tick += 1;
        let now = self.state.tick;
        let was_live = self.state.round.phase == RoundPhase::Live;
        let mut events = Vec::new();
        if match_rounds {
            self.advance_round(&mut events);
        }
        if self.state.round.phase != RoundPhase::Live {
            self.state.history.clear();
        }
        if self.rules.requisition && self.state.round.phase == RoundPhase::Warmup {
            for (id, input) in inputs {
                if let Some(weapon) = input.validated().and_then(|input| input.select)
                    && let Some(player) = self.state.players.get_mut(id)
                {
                    player.purchase(weapon);
                }
            }
        }
        if matches!(
            self.state.round.phase,
            RoundPhase::Waiting | RoundPhase::Live
        ) {
            let combat = self.state.round.phase == RoundPhase::Live;
            let mut hits = Vec::new();
            // Freeze both the muzzle and the target poses before anyone moves.
            let current: Vec<_> = self
                .state
                .players
                .values()
                .filter(|p| p.health > 0)
                .map(|p| p.visible(now - 1))
                .collect();
            if combat && match_rounds && was_live {
                self.state.history.push_back((now - 1, current.clone()));
                if self.state.history.len() > 8 {
                    self.state.history.pop_front();
                }
            }
            let mut occupants: BTreeMap<_, _> = self
                .state
                .players
                .values()
                .filter(|player| player.health > 0)
                .map(|player| (player.id, player.bounds()))
                .collect();
            for player in self
                .state
                .players
                .values_mut()
                .filter(|player| player.health > 0 && !player.target)
            {
                let input = inputs
                    .get(&player.id)
                    .and_then(|input| input.validated())
                    .unwrap_or(PlayerInput {
                        yaw: player.motion.yaw,
                        pitch: player.motion.pitch,
                        ..PlayerInput::default()
                    });
                let previous = player.motion;
                if combat {
                    let mut rng = self.state.rng;
                    if let Some(direction) =
                        update_weapon(player, input, now, &mut rng, &mut events)
                    {
                        let rewind = input.view_tick.and_then(|tick| {
                            self.state
                                .history
                                .iter()
                                .find(|(t, _)| *t == tick && tick < now - 1)
                        });
                        let origin = previous.eye();
                        let trace =
                            trace_shot(&self.arena, player, direction, &current, rewind, now - 1);
                        // Do not consume ammunition, cooldown or random state on a held bot shot.
                        if match_rounds
                            || player.team != Team::Amber
                            || trace.surface != Impact::Friendly
                        {
                            self.state.rng = rng;
                            let config = spec(player.active);
                            player.arsenal[slot(player.active)].magazine -= 1;
                            player.next_shot = now + config.cooldown;
                            player.recoil = (player.recoil + config.kick).min(0.09);
                            events.push(GameEvent {
                                tick: now,
                                kind: EventKind::Shot {
                                    player: player.id,
                                    impact: origin + direction * trace.distance,
                                    origin,
                                    aim: look(input.yaw, input.pitch),
                                    direction,
                                    surface: trace.surface,
                                    sample_tick: trace.sample_tick,
                                },
                            });
                            if let Some((victim, critical)) =
                                trace.enemy.filter(|(id, _)| protected != Some(*id))
                            {
                                let bearing = ((-direction.x).atan2(direction.z) * 8.
                                    / std::f32::consts::PI)
                                    .round() as i8;
                                hits.push((player.id, victim, config.damage, critical, bearing));
                            }
                        }
                    }
                }
                simulate_motion(&self.arena, &mut player.motion, input);
                let bounds = player.bounds();
                if occupants.iter().any(|(id, bounds_other)| {
                    *id != player.id
                        && bounds.min.cmplt(bounds_other.max).all()
                        && bounds.max.cmpgt(bounds_other.min).all()
                }) {
                    player.motion.position = previous.position;
                    player.motion.velocity = Vec3::ZERO;
                    player.motion.grounded = previous.grounded;
                }
                occupants.insert(player.id, player.bounds());
                if player.motion.grounded {
                    let distance = (player.motion.position - previous.position)
                        .with_y(0.)
                        .length();
                    player.phase = (player.phase + distance * std::f32::consts::TAU / 2.25)
                        % std::f32::consts::TAU;
                }
            }
            for (attacker, victim, damage, critical, bearing) in hits {
                if let Some(player) = self
                    .state
                    .players
                    .get_mut(&victim)
                    .filter(|player| player.health > 0)
                {
                    let mut damage = if critical {
                        damage.saturating_mul(2)
                    } else {
                        damage
                    };
                    if let Some(account) = &mut player.requisition {
                        let absorbed = account.barrier.min(damage / 2);
                        account.barrier -= absorbed;
                        damage -= absorbed;
                    }
                    let amount = player.health.min(damage);
                    player.health -= amount;
                    player.hurt_at = Some(now);
                    events.push(GameEvent {
                        tick: now,
                        kind: EventKind::Damage {
                            attacker,
                            victim,
                            amount,
                            critical,
                            bearing,
                        },
                    });
                    if player.health == 0 {
                        events.push(GameEvent {
                            tick: now,
                            kind: EventKind::Eliminated { attacker, victim },
                        });
                    }
                }
            }
            if combat && match_rounds {
                self.advance_relay(inputs);
                self.resolve_round(&mut events);
            }
        }
        events
    }

    fn advance_round(&mut self, events: &mut Vec<GameEvent>) {
        let round = self.state.round;
        let teams = Team::ALL.map(|team| {
            self.state
                .players
                .values()
                .any(|player| player.team == team)
        });
        let ready = if self.rules.cooperative {
            self.state
                .players
                .keys()
                .filter(|id| !self.state.relay_detached.contains(id))
                .take(2)
                .count()
                == 2
        } else {
            !teams.contains(&false)
        };
        if !ready && (round.phase != RoundPhase::Waiting || round.number > 0) {
            self.state.round = RoundState {
                number: 0,
                scores: [0, 0],
                ..round
            };
            self.reset_relay();
            self.reset_requisitions();
            self.reset_players();
            self.change_round(RoundPhase::Waiting, 0, None, events);
        } else if ready {
            match round.phase {
                RoundPhase::Waiting | RoundPhase::Between if self.state.tick >= round.ends_at => {
                    self.state.round.number = round.number.saturating_add(1);
                    self.reset_relay();
                    self.reset_players();
                    self.change_round(RoundPhase::Warmup, self.rules.warmup_ticks, None, events);
                }
                RoundPhase::Warmup if self.state.tick >= round.ends_at => {
                    self.change_round(RoundPhase::Live, self.rules.round_ticks, None, events);
                }
                RoundPhase::Finished if self.state.tick >= round.ends_at => {
                    self.state.round.number = 1;
                    self.state.round.scores = [0, 0];
                    self.reset_relay();
                    self.reset_requisitions();
                    self.reset_players();
                    self.change_round(RoundPhase::Warmup, self.rules.warmup_ticks, None, events);
                }
                _ => {}
            }
        }
    }

    fn reset_players(&mut self) {
        for player in self.state.players.values_mut() {
            player.reset(spawn(
                &self.arena,
                player.team,
                player.spawn_index,
                player.target,
            ));
        }
    }

    fn reset_requisitions(&mut self) {
        for player in self.state.players.values_mut() {
            player.reset_requisition();
        }
    }

    fn resolve_round(&mut self, events: &mut Vec<GameEvent>) {
        let alive = Team::ALL.map(|team| {
            self.state
                .players
                .values()
                .filter(|player| player.team == team && player.health != 0)
                .count()
        });
        let expired = self.state.tick >= self.state.round.ends_at;
        let winner = if let Some(relay) = self.state.relay {
            if relay.captured == [true; 2] {
                Some(relay.uplink)
            } else if relay.cooperative {
                if expired {
                    Some(Team::Amber)
                } else {
                    return;
                }
            } else if alive == [0; 2] {
                None
            } else if alive[relay.uplink.index()] == 0 || expired {
                Some(Team::ALL[1 - relay.uplink.index()])
            } else if alive[1 - relay.uplink.index()] == 0 {
                Some(relay.uplink)
            } else {
                return;
            }
        } else {
            if !alive.contains(&0) && !expired {
                return;
            }
            match alive[0].cmp(&alive[1]) {
                std::cmp::Ordering::Equal => None,
                std::cmp::Ordering::Greater => Some(Team::Aqua),
                std::cmp::Ordering::Less => Some(Team::Amber),
            }
        };
        if let Some(team) = winner {
            self.state.round.scores[team.index()] += 1;
        }
        for player in self.state.players.values_mut() {
            if let Some(account) = &mut player.requisition {
                let reward = if winner == Some(player.team) { 3 } else { 2 };
                account.round_award = reward.min(MAX_CREDITS - account.credits);
                account.credits += account.round_award;
            }
        }
        let finished = self
            .state
            .round
            .scores
            .into_iter()
            .any(|score| score >= self.rules.score_limit);
        self.change_round(
            if finished {
                RoundPhase::Finished
            } else {
                RoundPhase::Between
            },
            if finished {
                self.rules.between_ticks * 2
            } else {
                self.rules.between_ticks
            },
            winner,
            events,
        );
        if let Some(relay) = &mut self.state.relay {
            relay.contested = [false; 2];
        }
    }

    fn reset_relay(&mut self) {
        if self.state.relay.is_some() {
            self.state.relay = Some(relay_state(self.state.round.number, self.rules.cooperative));
        }
    }

    fn advance_relay(&mut self, inputs: &BTreeMap<PlayerId, PlayerInput>) {
        let Some(relay) = &mut self.state.relay else {
            return;
        };
        let operation = self.arena.operation().expect("validated relay sites");
        if relay.cooperative {
            let occupied = operation.relays.each_ref().map(|site| {
                self.state.players.values().any(|player| {
                    !self.state.relay_detached.contains(&player.id)
                        && site.contains(&self.arena, player.state())
                        && inputs
                            .get(&player.id)
                            .and_then(|input| input.validated())
                            .is_some_and(|input| input.interact)
                })
            });
            if occupied == [true; 2] {
                for (progress, site) in relay.progress.iter_mut().zip(&operation.relays) {
                    *progress = (*progress + 1).min(site.hold_ticks());
                }
                if relay.progress == operation.relays.each_ref().map(|site| site.hold_ticks()) {
                    relay.captured = [true; 2];
                }
            } else {
                relay.progress = [0; 2];
            }
            return;
        }
        for (index, site) in operation.relays.iter().enumerate() {
            if relay.captured[index] {
                continue;
            }
            let mut active = false;
            let mut blocked = false;
            for player in
                self.state.players.values().filter(|player| {
                    !player.target && !self.state.relay_detached.contains(&player.id)
                })
            {
                if !site.contains(&self.arena, player.state()) {
                    continue;
                }
                if player.team == relay.uplink {
                    active |= inputs
                        .get(&player.id)
                        .and_then(|input| input.validated())
                        .is_some_and(|input| input.interact);
                } else {
                    blocked = true;
                }
            }
            relay.contested[index] = active && blocked;
            if active && !blocked {
                relay.progress[index] += 1;
                relay.captured[index] = relay.progress[index] == site.hold_ticks();
            } else if !active {
                relay.progress[index] = 0;
            }
        }
    }

    fn change_round(
        &mut self,
        phase: RoundPhase,
        duration: Tick,
        winner: Option<Team>,
        events: &mut Vec<GameEvent>,
    ) {
        self.state.round.phase = phase;
        self.state.round.ends_at = if phase == RoundPhase::Waiting {
            0
        } else {
            self.state.tick + duration
        };
        self.state.round.winner = winner;
        events.push(GameEvent {
            tick: self.state.tick,
            kind: EventKind::RoundChanged(self.state.round),
        });
    }
}

fn relay_state(round: u16, cooperative: bool) -> RelayObjective {
    RelayObjective {
        version: ruststrike_core::RELAY_OBJECTIVE_VERSION,
        uplink: if cooperative || round == 0 || round % 2 == 1 {
            Team::Aqua
        } else {
            Team::Amber
        },
        captured: [false; 2],
        progress: [0; 2],
        contested: [false; 2],
        cooperative,
    }
}

fn spawn(arena: &Arena, team: Team, index: usize, target: bool) -> Spawn {
    let mut spawn = arena
        .team_spawns(team)
        .nth(index)
        .expect("assigned spawn slot exists");
    if target && index == 0 {
        spawn.position = arena.training_target().unwrap_or(spawn.position);
    }
    spawn
}

struct ShotTrace {
    distance: f32,
    surface: Impact,
    enemy: Option<(PlayerId, bool)>,
    sample_tick: Tick,
}

fn trace_shot(
    arena: &Arena,
    player: &Player,
    direction: Vec3,
    current: &[VisiblePlayer],
    rewind: Option<&(Tick, Vec<VisiblePlayer>)>,
    current_tick: Tick,
) -> ShotTrace {
    let origin = player.motion.eye();
    let mut distance = arena.cast(origin, direction, 120.);
    let mut hit = None;
    for target in current.iter().filter(|p| p.id != player.id) {
        let pose = BodyPose::new(arena, *target);
        // A live ally can always intercept. No historical hits on enemies now fully behind cover.
        let old = rewind.and_then(|(tick, poses)| {
            if target.team == player.team
                || !pose.samples().iter().any(|&p| {
                    let delta = p - origin;
                    arena.cast(origin, delta.normalize_or_zero(), delta.length())
                        >= delta.length() - 0.001
                })
            {
                return None;
            }
            poses
                .iter()
                .find(|p| p.id == target.id)
                .map(|&p| (*tick, BodyPose::new(arena, p)))
        });
        let (tick, body) = old.unwrap_or((current_tick, pose));
        if let Some((at, critical)) = body.hit(origin, direction, distance) {
            distance = at;
            hit = Some((target.id, target.team, critical, tick));
        }
    }
    let (surface, enemy, sample_tick) = match hit {
        Some((_, team, _, tick)) if team == player.team => (Impact::Friendly, None, tick),
        Some((id, _, critical, tick)) => (Impact::Body, Some((id, critical)), tick),
        None => (
            if distance >= 120. {
                Impact::Miss
            } else {
                arena.impact(origin, direction, distance)
            },
            None,
            rewind.map_or(current_tick, |(tick, _)| *tick),
        ),
    };
    ShotTrace {
        distance,
        surface,
        enemy,
        sample_tick,
    }
}

const RECOIL_DECAY: f32 = 0.0012;

pub fn recoil_seconds(weapon: Weapon) -> f32 {
    spec(weapon).kick / (RECOIL_DECAY * TICK_HZ as f32)
}

pub fn weapon_spread(weapon: Weapon, motion: Motion) -> f32 {
    let speed = Vec2::new(motion.velocity.x, motion.velocity.z).length();
    spec(weapon).spread * (1.0 + speed * 0.25 + if motion.grounded { 0.0 } else { 2.0 })
}

fn update_weapon(
    player: &mut Player,
    input: PlayerInput,
    tick: Tick,
    rng: &mut u64,
    events: &mut Vec<GameEvent>,
) -> Option<Vec3> {
    if let Some(weapon) = input.select.filter(|weapon| {
        *weapon != player.active
            && (*weapon == Weapon::Pulse
                || player
                    .requisition
                    .is_none_or(|account| account.kit == Some(Kit::Arc)))
    }) {
        player.arsenal[slot(player.active)].reload_at = None;
        player.active = weapon;
        player.next_shot = player.next_shot.max(tick + 14);
    }
    let weapon = &mut player.arsenal[slot(player.active)];
    let config = spec(player.active);
    if weapon.reload_at.is_some_and(|until| until <= tick) {
        let refill = (config.capacity - weapon.magazine).min(weapon.reserve);
        weapon.magazine += refill;
        weapon.reserve -= refill;
        weapon.reload_at = None;
    }
    player.recoil = (player.recoil - RECOIL_DECAY).max(0.0);
    if weapon.reload_at.is_some() {
        return None;
    }
    if (input.reload || (input.fire && weapon.magazine == 0))
        && weapon.magazine < config.capacity
        && weapon.reserve > 0
    {
        weapon.reload_at = Some(tick + player.active.reload_ticks());
        events.push(GameEvent {
            tick,
            kind: EventKind::Reload { player: player.id },
        });
        return None;
    }
    if !input.fire || tick < player.next_shot || weapon.magazine == 0 {
        return None;
    }
    let spread = weapon_spread(player.active, player.motion);
    let direction = look(
        input.yaw + spread * rand_signed(rng),
        (input.pitch + player.recoil + spread * rand_signed(rng))
            .clamp(-PlayerInput::MAX_PITCH, PlayerInput::MAX_PITCH),
    );
    Some(direction)
}

fn rand_signed(seed: &mut u64) -> f32 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    ((*seed >> 40) as f32 / 8_388_608.0) - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requisition_rejects_invalid_purchases_and_caps_awards_until_match_reset()
    -> anyhow::Result<()> {
        let mut game = Game::with_rules(
            Arena::breakwater_terminal(),
            MatchRules {
                warmup_ticks: 2,
                between_ticks: 1,
                round_ticks: 60,
                score_limit: 4,
                relay_control: true,
                requisition: true,
                ..MatchRules::default()
            },
            DEFAULT_SEED,
        )?;
        let aqua = game.join().unwrap();
        let amber = game.join().unwrap();
        let select = |weapon| PlayerInput {
            select: Some(weapon),
            ..PlayerInput::default()
        };
        let purchase = |id, weapon| BTreeMap::from([(id, select(weapon))]);
        let account = |game: &Game, id| game.observe(id).unwrap().requisition.unwrap();

        game.tick(&BTreeMap::from([(
            aqua,
            PlayerInput {
                yaw: f32::NAN,
                ..select(Weapon::Arc)
            },
        )]));
        assert_eq!(account(&game, aqua).credits, INITIAL_CREDITS);
        game.tick(&purchase(aqua, Weapon::Pulse));
        assert_eq!(account(&game, aqua).kit, Some(Kit::Barrier));
        assert_eq!(account(&game, aqua).barrier, 30);
        game.tick(&purchase(aqua, Weapon::Arc));
        assert_eq!(game.round().phase, RoundPhase::Live);
        assert_eq!(
            game.observe(aqua).unwrap().local.loadout.weapon,
            Weapon::Pulse
        );
        assert_eq!(account(&game, aqua).credits, 1);

        while game.round().phase == RoundPhase::Live {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(game.round().winner, Some(Team::Amber));
        assert_eq!(account(&game, aqua).round_award, 2);
        assert_eq!(account(&game, amber).round_award, 3);
        game.tick(&purchase(aqua, Weapon::Arc));
        assert_eq!(account(&game, aqua).credits, 0);
        assert_eq!(account(&game, aqua).kit, Some(Kit::Arc));
        assert_eq!(
            game.observe(aqua).unwrap().local.loadout.weapon,
            Weapon::Arc
        );
        game.tick(&purchase(aqua, Weapon::Pulse));
        assert_eq!(account(&game, aqua).kit, Some(Kit::Arc));

        while game.round().number < 3 {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(account(&game, aqua).credits, 3);
        assert_eq!(account(&game, aqua).kit, None);
        assert_eq!(account(&game, amber).credits, 8);
        while game.round().phase != RoundPhase::Between {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(account(&game, amber).credits, MAX_CREDITS);
        assert_eq!(account(&game, amber).round_award, 1);
        while game.round().phase != RoundPhase::Finished {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(account(&game, amber).round_award, 0);
        while game.round().phase == RoundPhase::Finished {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(game.round().scores, [0; 2]);
        assert_eq!(account(&game, aqua).credits, INITIAL_CREDITS);
        assert_eq!(account(&game, amber).credits, INITIAL_CREDITS);
        Ok(())
    }

    #[test]
    fn cooperative_round_restarts_when_a_partner_rejoins() -> anyhow::Result<()> {
        let arena = Arena::breakwater_terminal();
        let sites = arena.operation().unwrap().relays.clone();
        let mut game = Game::with_rules(
            arena,
            MatchRules {
                cooperative: true,
                warmup_ticks: 1,
                ..MatchRules::default()
            },
            DEFAULT_SEED,
        )?;
        let first = game.join().unwrap();
        game.tick(&BTreeMap::new());
        assert_eq!(game.round().phase, RoundPhase::Waiting);
        let partner = game.join().unwrap();
        game.tick(&BTreeMap::new());
        game.tick(&BTreeMap::new());
        assert!(game.relocate(first, sites[0].position, 0.0));
        assert!(game.relocate(partner, sites[1].position, 0.0));
        let interact = PlayerInput {
            interact: true,
            ..PlayerInput::default()
        };
        game.tick(&BTreeMap::from([(first, interact), (partner, interact)]));
        assert_eq!(game.relay().unwrap().progress, [1; 2]);
        assert!(game.set_relay_presence(partner, false));
        game.tick(&BTreeMap::from([(first, interact), (partner, interact)]));
        assert_eq!(game.round().phase, RoundPhase::Waiting);
        assert_eq!(game.relay().unwrap().progress, [0; 2]);
        assert!(game.set_relay_presence(partner, true));
        game.tick(&BTreeMap::new());
        assert_eq!(game.round().phase, RoundPhase::Warmup);
        assert_eq!(game.round().number, 1);
        Ok(())
    }

    #[test]
    fn relay_contest_release_capture_expiry_and_roles() -> anyhow::Result<()> {
        let arena = Arena::breakwater_terminal();
        let sites = arena.operation().unwrap().relays.clone();
        let mut game = Game::with_rules(
            arena,
            MatchRules {
                warmup_ticks: 1,
                between_ticks: 1,
                round_ticks: 600,
                score_limit: 2,
                relay_control: true,
                requisition: false,
                cooperative: false,
            },
            DEFAULT_SEED,
        )?;
        let aqua = game.join().unwrap();
        let amber = game.join().unwrap();
        let hold = BTreeMap::from([(
            aqua,
            PlayerInput {
                interact: true,
                ..PlayerInput::default()
            },
        )]);
        game.tick(&BTreeMap::new());
        game.tick(&BTreeMap::new());
        assert!(game.relocate(aqua, sites[0].position, 0.0));
        game.tick(&hold);
        assert_eq!(game.relay().unwrap().progress, [1, 0]);
        assert!(game.relocate(amber, sites[0].position + Vec3::X, 0.0));
        game.tick(&hold);
        assert_eq!(game.relay().unwrap().contested, [true, false]);
        assert_eq!(game.relay().unwrap().progress, [1, 0]);
        assert!(game.set_relay_presence(amber, false));
        game.tick(&hold);
        assert_eq!(game.relay().unwrap().progress, [2, 0]);
        game.tick(&BTreeMap::new());
        assert_eq!(game.relay().unwrap().progress, [0; 2]);
        for _ in 0..sites[0].hold_ticks() {
            game.tick(&hold);
        }
        assert!(game.relocate(aqua, sites[1].position, 0.0));
        while game.current_tick() + sites[1].hold_ticks() < game.round().ends_at {
            game.tick(&BTreeMap::new());
        }
        for _ in 0..sites[1].hold_ticks() {
            game.tick(&hold);
        }
        assert_eq!(game.relay().unwrap().captured, [true; 2]);
        assert_eq!(game.round().scores, [1, 0]);
        assert_eq!(game.round().winner, Some(Team::Aqua));
        assert!(game.set_relay_presence(amber, true));
        game.tick(&BTreeMap::new());
        assert_eq!(game.relay().unwrap(), relay_state(2, false));
        game.tick(&BTreeMap::new());
        while game.round().phase == RoundPhase::Live {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(game.round().phase, RoundPhase::Finished);
        assert_eq!(game.round().scores, [2, 0]);
        Ok(())
    }

    #[test]
    fn pose_matches_shoulder_and_rejects_empty_head_corners() {
        let mut game = Game::new(crate::test_lane(0.));
        game.join().unwrap();
        let id = game.join().unwrap();
        let pose = game.pose(id);
        let hit = |x, y| {
            pose.hit(pose.player.position + Vec3::new(x, y, -7.), Vec3::Z, 10.)
                .map(|(_, critical)| critical)
        };
        assert_eq!(hit(0.325, 1.34), Some(false));
        assert_eq!(hit(0.25, 1.64), None);
        assert_eq!(hit(0., 1.64), Some(true));
        for yaw in [0., std::f32::consts::FRAC_PI_2, std::f32::consts::PI] {
            let mut moving = pose.player;
            moving.yaw = yaw;
            moving.crouching = true;
            moving.grounded = true;
            moving.velocity = Vec3::X * 6.;
            moving.phase = 1.1;
            let crouched = BodyPose::new(game.arena(), moving);
            let head = crouched.samples()[1];
            assert_eq!(
                crouched
                    .hit(head - Vec3::Z * 5., Vec3::Z, 8.)
                    .map(|(_, c)| c),
                Some(true)
            );
            assert!(
                crouched
                    .hit(head.with_y(1.64) - Vec3::Z * 5., Vec3::Z, 8.)
                    .is_none()
            );
        }
    }

    #[test]
    fn bounded_rewind_respects_cover_and_live_round() {
        let mut game = Game::with_rules(
            crate::test_lane(0.),
            MatchRules {
                warmup_ticks: 1,
                ..Default::default()
            },
            4,
        )
        .unwrap();
        let target = game.join().unwrap();
        let shooter = game.join().unwrap();
        for _ in 0..3 {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(game.state.history.front().unwrap().0, 2);
        game.state
            .players
            .get_mut(&target)
            .unwrap()
            .motion
            .position
            .x = 2.;
        for _ in 0..6 {
            game.tick(&BTreeMap::new());
        }
        let fire = |game: &mut Game, tick| {
            game.tick(&BTreeMap::from([(
                shooter,
                PlayerInput {
                    fire: true,
                    view_tick: Some(tick),
                    ..Default::default()
                },
            )]))
            .into_iter()
            .any(|e| matches!(e.kind,EventKind::Damage{victim,..} if victim==target))
        };
        assert!(fire(&mut game.clone(), 2));
        assert!(!fire(&mut game.clone(), 1));
        assert!(!fire(&mut game.clone(), 11));
        game.arena = crate::test_lane(2.);
        game.state
            .players
            .get_mut(&target)
            .unwrap()
            .motion
            .position
            .x = 0.;
        let mut old = game.pose(target).player;
        old.position.x = 6.;
        let player = &game.state.players[&shooter];
        let ray = (old.position + Vec3::Y * 1.2 - player.motion.eye()).normalize();
        let current = [game.pose(target).player];
        let trace = trace_shot(
            game.arena(),
            player,
            ray,
            &current,
            Some(&(5, vec![old])),
            9,
        );
        assert!(trace.enemy.is_none());
    }

    #[test]
    fn moving_targets_and_spread_use_the_pre_move_sample() {
        let mut game = Game::new(crate::test_lane(0.));
        let target = game.join().unwrap();
        let shooter = game.join().unwrap();
        game.start_skirmish();
        let motion = &mut game.state.players.get_mut(&target).unwrap().motion;
        motion.position.z = -22.;
        motion.velocity.x = 6.8;
        motion.grounded = true;
        let eye = game.state.players[&shooter].motion.eye();
        let input = PlayerInput {
            pitch: ((1.24 - eye.y) / 30.).atan(),
            fire: true,
            strafe: 1.,
            ..Default::default()
        };
        let moving = PlayerInput {
            strafe: 1.,
            ..Default::default()
        };
        for seed in 1..=1000 {
            let mut trial = game.clone();
            trial.state.rng = seed;
            let events = trial.tick(&BTreeMap::from([(shooter, input), (target, moving)]));
            assert!(events.iter().any(|e| matches!(e.kind,EventKind::Shot{surface:Impact::Body,origin,sample_tick:0,..} if origin==eye)), "seed={seed}");
            assert!(trial.state.players[&target].motion.position.x > 0.10);
        }
    }

    #[test]
    fn sound_is_anonymous_attenuated_and_range_limited() {
        let mut game = Game::new(crate::test_lane(0.));
        let listener = game.join().unwrap();
        let shooter = game.join().unwrap();
        game.start_skirmish();
        let shot = game
            .tick(&BTreeMap::from([(
                shooter,
                PlayerInput {
                    fire: true,
                    ..Default::default()
                },
            )]))
            .remove(0);
        assert_eq!(game.event_for(shooter, &shot), Some(shot.clone()));
        let sound = |g: &Game| match g.event_for(listener, &shot).unwrap().kind {
            EventKind::Gunshot {
                sector,
                elevation,
                volume,
            } => {
                assert_eq!(sector.abs(), 8);
                assert_eq!(elevation, 0);
                volume
            }
            _ => panic!("exposed private shot"),
        };
        let loud = sound(&game);
        game.arena = crate::test_lane(2.);
        assert!(sound(&game) < loud);
        game.state
            .players
            .get_mut(&listener)
            .unwrap()
            .motion
            .position
            .z = -30.;
        assert!(game.event_for(listener, &shot).is_none());
    }

    #[test]
    fn training_shot_is_authoritative_throttled_and_ends_round() {
        let mut game = Game::with_rules(
            Arena::bundled(),
            MatchRules {
                warmup_ticks: 1,
                ..MatchRules::default()
            },
            DEFAULT_SEED,
        )
        .unwrap();
        let local = game.join().unwrap();
        let target = game.join_target().unwrap();
        let fire = BTreeMap::from([(
            local,
            PlayerInput {
                fire: true,
                ..PlayerInput::default()
            },
        )]);
        game.tick(&fire);
        let events = game.tick(&fire);
        assert!(events.iter().any(
            |event| matches!(event.kind, EventKind::Damage { victim, .. } if victim == target)
        ));
        assert_eq!(game.observe(local).unwrap().local.loadout.magazine, 17);
        for _ in 0..6 {
            assert!(game.tick(&fire).is_empty());
        }
        let events = game.tick(&fire);
        assert!(events.iter().any(
            |event| matches!(event.kind, EventKind::Eliminated { victim, .. } if victim == target)
        ));
        assert_eq!(game.observe(local).unwrap().round.scores, [1, 0]);
    }

    #[test]
    fn public_view_hides_remote_spawn_behind_relay() {
        let mut game = Game::new(Arena::bundled());
        let local = game.join().unwrap();
        game.join().unwrap();
        assert!(game.observe(local).unwrap().visible.is_empty());
        assert_eq!(game.players().count(), 2);
    }

    #[test]
    fn invalid_axes_are_ignored_and_reload_refills_from_reserve() {
        let mut game = Game::new(Arena::bundled());
        let local = game.join().unwrap();
        game.join().unwrap();
        for _ in 0..121 {
            game.tick(&BTreeMap::new());
        }
        let initial = game.observe(local).unwrap().local.motion.position;
        game.tick(&BTreeMap::from([(
            local,
            PlayerInput {
                forward: -9.0,
                fire: true,
                ..PlayerInput::default()
            },
        )]));
        assert_eq!(game.observe(local).unwrap().local.motion.position, initial);
        assert_eq!(game.observe(local).unwrap().local.loadout.magazine, 18);
        game.tick(&BTreeMap::from([(
            local,
            PlayerInput {
                fire: true,
                ..PlayerInput::default()
            },
        )]));
        game.tick(&BTreeMap::from([(
            local,
            PlayerInput {
                reload: true,
                ..PlayerInput::default()
            },
        )]));
        for _ in 0..75 {
            game.tick(&BTreeMap::new());
        }
        assert_eq!(
            game.observe(local).unwrap().local.loadout,
            Loadout {
                weapon: Weapon::Pulse,
                magazine: 18,
                reserve: 53,
                reload_at: None
            }
        );
    }
}
