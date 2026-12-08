use std::collections::BTreeMap;

use glam::{Vec2, Vec3};
use ruststrike_core::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Arena, Bounds, Spawn, simulate_motion};

pub const DEFAULT_SEED: u64 = 0x3987_4e6d_2370_0001;
const VIEW_DISTANCE: f32 = 90.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchRules {
    pub warmup_ticks: u64,
    pub round_ticks: u64,
    pub between_ticks: u64,
    pub score_limit: u8,
}

impl Default for MatchRules {
    fn default() -> Self {
        Self {
            warmup_ticks: 120,
            round_ticks: 5400,
            between_ticks: 240,
            score_limit: 5,
        }
    }
}

impl MatchRules {
    pub fn is_valid(self) -> bool {
        (1..=3600).contains(&self.warmup_ticks)
            && (60..=72000).contains(&self.round_ticks)
            && (1..=3600).contains(&self.between_ticks)
            && (1..=30).contains(&self.score_limit)
    }
}

struct WeaponSpec {
    capacity: u8,
    reserve: u8,
    damage: u8,
    cooldown: Tick,
    reload_time: Tick,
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
            reload_time: 75,
            spread: 0.005,
            kick: 0.004,
        },
        Weapon::Arc => WeaponSpec {
            capacity: 8,
            reserve: 32,
            damage: 55,
            cooldown: 13,
            reload_time: 60,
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
    target: bool,
}

impl Player {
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
        anyhow::ensure!(rules.is_valid(), "invalid match rule limits");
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
        self.add_player(false, None)
    }

    pub fn join_target(&mut self) -> Option<PlayerId> {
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
            target,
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
            .map(|player| VisiblePlayer {
                id: player.id,
                team: player.team,
                position: player.motion.position,
                yaw: player.motion.yaw,
                crouching: player.motion.crouching,
                target: player.target,
            })
            .collect();
        Some(Observation {
            tick: self.state.tick,
            local,
            visible,
            round: self.state.round,
        })
    }

    fn can_see(&self, eye: Vec3, forward: Vec3, player: &Player) -> bool {
        let body = player.bounds();
        let center = (body.min + body.max) * 0.5;
        [
            center,
            player.motion.eye(),
            center + Vec3::X * 0.24,
            center - Vec3::X * 0.24,
            center + Vec3::Z * 0.24,
            center - Vec3::Z * 0.24,
        ]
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
        let mut events = Vec::new();
        if match_rounds {
            self.advance_round(&mut events);
        }
        if matches!(
            self.state.round.phase,
            RoundPhase::Waiting | RoundPhase::Live
        ) {
            let combat = self.state.round.phase == RoundPhase::Live;
            let mut shots = Vec::new();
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
                if combat {
                    if let Some(direction) =
                        update_weapon(player, input, now, &mut self.state.rng, &mut events)
                    {
                        shots.push((
                            player.id,
                            player.team,
                            player.motion.eye(),
                            direction,
                            spec(player.active).damage,
                        ));
                    }
                }
            }
            let mut hits = Vec::new();
            for (shooter, team, origin, direction, damage) in shots {
                let mut distance = self.arena.cast(origin, direction, 120.0);
                let mut hit = None;
                for target in self
                    .state
                    .players
                    .values()
                    .filter(|target| target.id != shooter && target.health > 0)
                {
                    if let Some(at) = target.bounds().ray(origin, direction, distance) {
                        if at < distance {
                            distance = at;
                            let elevation = origin.y + direction.y * at - target.motion.position.y;
                            hit = Some((
                                target.id,
                                target.team,
                                elevation >= target.motion.height() - 0.27,
                            ));
                        }
                    }
                }
                events.push(GameEvent {
                    tick: now,
                    kind: EventKind::Shot {
                        player: shooter,
                        impact: origin + direction * distance,
                    },
                });
                if let Some((victim, victim_team, critical)) = hit {
                    if team != victim_team && protected != Some(victim) {
                        hits.push((shooter, victim, damage, critical));
                    }
                }
            }
            for (attacker, victim, damage, critical) in hits {
                if let Some(player) = self
                    .state
                    .players
                    .get_mut(&victim)
                    .filter(|player| player.health > 0)
                {
                    let amount = player.health.min(if critical {
                        damage.saturating_mul(2)
                    } else {
                        damage
                    });
                    player.health -= amount;
                    events.push(GameEvent {
                        tick: now,
                        kind: EventKind::Damage {
                            attacker,
                            victim,
                            amount,
                            critical,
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
        if teams.contains(&false) && (round.phase != RoundPhase::Waiting || round.number > 0) {
            self.state.round = RoundState {
                number: 0,
                scores: [0, 0],
                ..round
            };
            self.reset_players();
            self.change_round(RoundPhase::Waiting, 0, None, events);
        } else if !teams.contains(&false) {
            match round.phase {
                RoundPhase::Waiting | RoundPhase::Between if self.state.tick >= round.ends_at => {
                    self.state.round.number = round.number.saturating_add(1);
                    self.reset_players();
                    self.change_round(RoundPhase::Warmup, self.rules.warmup_ticks, None, events);
                }
                RoundPhase::Warmup if self.state.tick >= round.ends_at => {
                    self.change_round(RoundPhase::Live, self.rules.round_ticks, None, events);
                }
                RoundPhase::Finished if self.state.tick >= round.ends_at => {
                    self.state.round.number = 1;
                    self.state.round.scores = [0, 0];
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

    fn resolve_round(&mut self, events: &mut Vec<GameEvent>) {
        let alive = Team::ALL.map(|team| {
            self.state
                .players
                .values()
                .filter(|player| player.team == team && player.health != 0)
                .count()
        });
        if !alive.contains(&0) && self.state.tick < self.state.round.ends_at {
            return;
        }
        let winner = match alive[0].cmp(&alive[1]) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(Team::Aqua),
            std::cmp::Ordering::Less => Some(Team::Amber),
        };
        if let Some(team) = winner {
            self.state.round.scores[team.index()] += 1;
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

fn update_weapon(
    player: &mut Player,
    input: PlayerInput,
    tick: Tick,
    rng: &mut u64,
    events: &mut Vec<GameEvent>,
) -> Option<Vec3> {
    if let Some(weapon) = input.select.filter(|weapon| *weapon != player.active) {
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
    player.recoil = (player.recoil - 0.0012).max(0.0);
    if weapon.reload_at.is_some() {
        return None;
    }
    if (input.reload || (input.fire && weapon.magazine == 0))
        && weapon.magazine < config.capacity
        && weapon.reserve > 0
    {
        weapon.reload_at = Some(tick + config.reload_time);
        events.push(GameEvent {
            tick,
            kind: EventKind::Reload { player: player.id },
        });
        return None;
    }
    if !input.fire || tick < player.next_shot || weapon.magazine == 0 {
        return None;
    }
    weapon.magazine -= 1;
    player.next_shot = tick + config.cooldown;
    let speed = Vec2::new(player.motion.velocity.x, player.motion.velocity.z).length();
    let spread =
        config.spread * (1.0 + speed * 0.25 + if player.motion.grounded { 0.0 } else { 2.0 });
    let direction = look(
        player.motion.yaw + spread * rand_signed(rng),
        (player.motion.pitch + player.recoil + spread * rand_signed(rng))
            .clamp(-PlayerInput::MAX_PITCH, PlayerInput::MAX_PITCH),
    );
    player.recoil = (player.recoil + config.kick).min(0.09);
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
