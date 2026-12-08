use std::collections::{BTreeMap, VecDeque};
use std::f32::consts::{PI, TAU};

use glam::Vec3;

use crate::{
    Arena, EventKind, Game, GameEvent, MatchRules, Observation, OperationStatus, OperationView,
    PlayerId, PlayerInput, PlayerState, TICK_HZ, Team, Tick, Weapon, look, navigation::Navigation,
    operation::OperationState,
};

const RESPAWN_DELAY: Tick = TICK_HZ as Tick * 3;
const SPAWN_PROTECTION: Tick = TICK_HZ as Tick * 5 / 2;
const REINFORCEMENT_GAP: f32 = 18.0;
const BOT_SIGHT_RANGE: f32 = 44.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Difficulty {
    Cadet,
    #[default]
    Standard,
    Veteran,
}

impl Difficulty {
    pub const ALL: [Self; 3] = [Self::Cadet, Self::Standard, Self::Veteran];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cadet => "Cadet",
            Self::Standard => "Standard",
            Self::Veteran => "Veteran",
        }
    }

    fn reaction_ticks(self) -> Tick {
        match self {
            Self::Cadet => 45,
            Self::Standard => 26,
            Self::Veteran => 15,
        }
    }
}

pub struct Skirmish {
    game: Game,
    local: PlayerId,
    home: crate::Spawn,
    local_respawn: Option<Tick>,
    protected_until: Tick,
    bots: Vec<Bot>,
    nav: Navigation,
    spawns: Vec<Vec3>,
    rng: u64,
    operation: Option<OperationState>,
    seed: u64,
    difficulty: Difficulty,
}

struct Bot {
    id: PlayerId,
    respawn: Option<Tick>,
    last_spawn: Option<Vec3>,
    deploy_at: Tick,
    engagement: Option<Engagement>,
    replan_at: Tick,
    route: VecDeque<Vec3>,
    last_seen: Option<(Vec3, Tick)>,
    last_progress: Option<Vec3>,
    patrol: Option<Patrol>,
    objective: Option<Vec3>,
    difficulty: Difficulty,
}

struct Engagement {
    next_shot: Tick,
    remaining: u8,
}

struct Patrol {
    checkpoints: Vec<usize>,
    next: usize,
}

impl Skirmish {
    pub fn new(arena: Arena, count: usize, seed: u64) -> anyhow::Result<Self> {
        Self::build(arena, count, seed, false)
    }

    pub fn with_operation(arena: Arena, count: usize, seed: u64) -> anyhow::Result<Self> {
        Self::build(arena, count, seed, true)
    }

    fn build(
        arena: Arena,
        count: usize,
        seed: u64,
        enable_operation: bool,
    ) -> anyhow::Result<Self> {
        let capacity = arena.team_spawns(Team::Amber).count();
        anyhow::ensure!(
            (1..=capacity).contains(&count),
            "this arena supports 1 to {capacity} bots"
        );
        let home = arena
            .team_spawns(Team::Aqua)
            .next()
            .expect("validated spawn");
        let nav = Navigation::new(&arena, home.position)?;
        let operation = if enable_operation {
            let briefing = arena
                .operation()
                .ok_or_else(|| anyhow::anyhow!("arena has no operation"))?;
            for site in briefing.sites() {
                anyhow::ensure!(
                    nav.nearest(&arena, site.position).is_some(),
                    "unreachable operation site {}",
                    site.label
                );
            }
            Some(OperationState::default())
        } else {
            None
        };
        let routes: Vec<Vec<usize>> = arena
            .patrol_routes()
            .iter()
            .map(|route| {
                route
                    .iter()
                    .map(|&point| {
                        nav.nearest(&arena, point)
                            .ok_or_else(|| anyhow::anyhow!("unreachable patrol checkpoint {point}"))
                    })
                    .collect::<anyhow::Result<_>>()
            })
            .collect::<anyhow::Result<_>>()?;
        let mut rng = seed;
        let mut opening: Vec<_> = arena
            .team_spawns(Team::Amber)
            .filter(|spawn| nav.nearest(&arena, spawn.position).is_some())
            .collect();
        for index in (1..opening.len()).rev() {
            opening.swap(index, pick(&mut rng, index + 1));
        }
        opening.sort_by_key(|spawn| {
            let exposed = spawn_exposed(&arena, home.position + Vec3::Y * 1.55, spawn.position);
            let close = spawn.position.distance(home.position) < REINFORCEMENT_GAP;
            (exposed, close)
        });
        anyhow::ensure!(opening.len() >= count, "not enough connected Amber starts");
        let mut spawns = Vec::new();
        for point in arena
            .skirmish_spawns()
            .iter()
            .copied()
            .chain(arena.team_spawns(Team::Amber).map(|spawn| spawn.position))
        {
            if !spawns.contains(&point) && nav.nearest(&arena, point).is_some() {
                spawns.push(point);
            }
        }

        let mut game = Game::with_rules(arena, MatchRules::default(), seed)?;
        let local = game.join().expect("validated Aqua spawn");
        game.start_skirmish();
        let mut bots = Vec::with_capacity(count);
        let route_offset = if routes.is_empty() {
            0
        } else {
            pick(&mut rng, routes.len())
        };
        for (index, spawn) in opening.into_iter().take(count).enumerate() {
            let id = game.join_skirmish_bot().expect("validated Amber spawn");
            let patrol = (!routes.is_empty()).then(|| Patrol {
                checkpoints: routes[(index + route_offset) % routes.len()].clone(),
                next: 0,
            });
            anyhow::ensure!(
                game.relocate(id, spawn.position, spawn.yaw),
                "blocked Amber start"
            );
            let bot = Bot {
                id,
                patrol,
                respawn: None,
                last_spawn: Some(spawn.position),
                deploy_at: 16 + index as Tick * 10 + pick(&mut rng, 18) as Tick,
                engagement: None,
                replan_at: 0,
                route: VecDeque::new(),
                last_seen: None,
                last_progress: None,
                objective: None,
                difficulty: Difficulty::default(),
            };
            bots.push(bot);
        }
        Ok(Self {
            game,
            local,
            home,
            local_respawn: None,
            protected_until: SPAWN_PROTECTION,
            bots,
            nav,
            spawns,
            rng,
            operation,
            seed,
            difficulty: Difficulty::default(),
        })
    }

    pub fn with_difficulty(mut self, difficulty: Difficulty) -> Self {
        self.difficulty = difficulty;
        for bot in &mut self.bots {
            bot.difficulty = difficulty;
        }
        self
    }

    pub fn operation(&self) -> Option<OperationView<'_>> {
        let state = self.operation.as_ref()?;
        let briefing = self.game.arena().operation().expect("operation enabled");
        Some(state.view(briefing, self.game.current_tick()))
    }

    pub fn restart_operation(&mut self) -> anyhow::Result<bool> {
        if self.operation.is_none() {
            return Ok(false);
        }
        *self = Self::with_operation(self.game.arena().clone(), self.bots.len(), self.seed)?
            .with_difficulty(self.difficulty);
        Ok(true)
    }

    pub fn observe(&self) -> Observation {
        self.game
            .observe(self.local)
            .expect("local skirmish player")
    }

    pub fn spawn_protection(&self) -> Tick {
        if self.local_respawn.is_none() {
            self.protected_until
                .saturating_sub(self.game.current_tick())
        } else {
            0
        }
    }

    pub fn tick(&mut self, input: PlayerInput) -> Vec<GameEvent> {
        self.tick_with_interaction(input, false)
    }

    pub fn tick_with_interaction(&mut self, input: PlayerInput, interact: bool) -> Vec<GameEvent> {
        if self
            .operation
            .as_ref()
            .is_some_and(|state| state.status != OperationStatus::Active)
        {
            return Vec::new();
        }
        let aim = self.respawn();
        let input = aim.map_or(input, |yaw| PlayerInput {
            yaw,
            ..PlayerInput::default()
        });
        let now = self.game.current_tick();
        if input.fire && input.validated().is_some() {
            self.protected_until = now;
        }
        let protected = (self.spawn_protection() > 0).then_some(self.local);
        let mut inputs = BTreeMap::from([(self.local, input)]);
        let local = self
            .game
            .players()
            .find(|player| player.id == self.local)
            .expect("local player");
        let arena = self.game.arena();
        let operation = self
            .operation
            .as_ref()
            .and_then(|state| arena.operation().map(|briefing| state.view(briefing, now)));
        for (index, bot) in self.bots.iter_mut().enumerate() {
            if bot.respawn.is_some() || now < bot.deploy_at {
                continue;
            }
            let actor = self
                .game
                .players()
                .find(|player| player.id == bot.id)
                .expect("bot player");
            let objective = operation
                .filter(|_| now >= 8 * Tick::from(TICK_HZ) && index < 2)
                .and_then(|view| {
                    let candidates = view.briefing.sites().enumerate().filter(|(site, _)| {
                        view.briefing.site_available(*site, view.active_relays)
                    });
                    candidates
                        .clone()
                        .nth(index)
                        .or_else(|| candidates.clone().next())
                        .map(|(_, site)| site.position)
                });
            if objective != bot.objective {
                bot.objective = objective;
                bot.route.clear();
                bot.replan_at = now;
            }
            let mut input = bot.input(
                &self.nav,
                self.game.arena(),
                actor,
                local,
                now,
                &mut self.rng,
            );
            if protected.is_some() {
                input.fire = false;
                bot.engagement = None;
            }
            inputs.insert(bot.id, input);
        }
        let events = self.game.tick_skirmish(&inputs, protected);
        for event in &events {
            match event.kind {
                EventKind::Shot { player, .. } => {
                    if let Some(bot) = self.bots.iter_mut().find(|bot| bot.id == player) {
                        bot.after_shot(event.tick, &mut self.rng);
                    }
                }
                EventKind::Eliminated { victim, .. } => {
                    let at = event.tick + RESPAWN_DELAY;
                    if victim == self.local {
                        self.local_respawn = Some(at);
                    } else if let Some(bot) = self.bots.iter_mut().find(|bot| bot.id == victim) {
                        bot.respawn = Some(at);
                    }
                }
                _ => {}
            }
        }
        if let Some(operation) = &mut self.operation {
            let player = self
                .game
                .players()
                .find(|player| player.id == self.local)
                .expect("local player");
            let hurt = events.iter().any(|event| matches!(event.kind, EventKind::Damage { victim, .. } if victim == self.local));
            operation.advance(
                self.game.arena(),
                self.game.current_tick(),
                player,
                interact,
                hurt,
                self.game.players(),
            );
        }
        events
    }

    fn respawn(&mut self) -> Option<f32> {
        let now = self.game.current_tick();
        let mut local_aim = None;
        if self.local_respawn.is_some_and(|at| now >= at) {
            let arena = self.game.arena();
            let threats: Vec<_> = self
                .game
                .players()
                .filter(|player| player.team == Team::Amber && player.alive())
                .collect();
            let rank = |point: Vec3| {
                let mut exposure = 0;
                let mut nearest = f32::INFINITY;
                for threat in &threats {
                    let distance = threat.motion.position.distance(point);
                    nearest = nearest.min(distance);
                    if distance < 10.0
                        || (distance <= BOT_SIGHT_RANGE
                            && spawn_exposed(arena, threat.motion.eye(), point))
                    {
                        exposure += 1;
                    }
                }
                (exposure, -(nearest.min(30.0) * 10.0) as i32)
            };
            let home = arena
                .team_spawns(Team::Aqua)
                .filter(|spawn| self.game.spawn_clear(self.local, spawn.position))
                .min_by_key(|spawn| rank(spawn.position));
            let alternate = || {
                self.nav
                    .positions()
                    .filter(|&point| point.distance(self.home.position) < 14.0)
                    .filter(|&point| self.game.spawn_clear(self.local, point))
                    .min_by_key(|&point| rank(point))
                    .map(|position| crate::Spawn {
                        position,
                        ..self.home
                    })
            };
            let safe = if home.is_some_and(|spawn| rank(spawn.position).0 == 0) {
                home
            } else {
                home.into_iter()
                    .chain(alternate())
                    .min_by_key(|spawn| rank(spawn.position))
            };
            if let Some(spawn) =
                safe.filter(|spawn| self.game.relocate(self.local, spawn.position, spawn.yaw))
            {
                local_aim = Some(spawn.yaw);
                self.local_respawn = None;
                self.protected_until = now + SPAWN_PROTECTION;
            }
        }
        for bot in self
            .bots
            .iter_mut()
            .filter(|bot| bot.respawn.is_some_and(|at| now >= at))
        {
            let local = self
                .game
                .players()
                .find(|player| player.id == self.local)
                .expect("local player");
            let clear = |point: Vec3| {
                let observer = if local.alive() {
                    local.motion.position
                } else {
                    self.home.position
                };
                let eye = if local.alive() {
                    local.motion.eye()
                } else {
                    observer + Vec3::Y * 1.55
                };
                point.distance(observer) >= REINFORCEMENT_GAP
                    && !spawn_exposed(self.game.arena(), eye, point)
                    && self.game.spawn_clear(bot.id, point)
            };
            let candidates: Vec<_> = self
                .spawns
                .iter()
                .copied()
                .filter(|&point| clear(point))
                .collect();
            let alternatives: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|point| Some(*point) != bot.last_spawn)
                .collect();
            let pool = if alternatives.is_empty() {
                &candidates
            } else {
                &alternatives
            };
            let position = (!pool.is_empty()).then(|| pool[pick(&mut self.rng, pool.len())]);
            if let Some(position) = position {
                let toward = self.home.position - position;
                if self.game.relocate(bot.id, position, heading(toward)) {
                    bot.respawn = None;
                    bot.last_spawn = Some(position);
                    bot.deploy_at = now + 35 + pick(&mut self.rng, 25) as Tick;
                    bot.engagement = None;
                    bot.replan_at = now;
                    bot.route.clear();
                    bot.last_seen = None;
                    bot.last_progress = None;
                    if let Some(patrol) = &mut bot.patrol {
                        patrol.next = patrol
                            .checkpoints
                            .iter()
                            .enumerate()
                            .min_by(|(_, left), (_, right)| {
                                self.nav
                                    .point(**left)
                                    .distance_squared(position)
                                    .total_cmp(&self.nav.point(**right).distance_squared(position))
                            })
                            .expect("validated patrol")
                            .0;
                    }
                }
            } else {
                bot.respawn = Some(now + TICK_HZ as Tick / 2);
            }
        }
        local_aim
    }
}

impl Bot {
    fn after_shot(&mut self, now: Tick, rng: &mut u64) {
        if let Some(engagement) = &mut self.engagement {
            engagement.remaining -= 1;
            engagement.next_shot = if engagement.remaining == 0 {
                engagement.remaining = 2 + pick(rng, 2) as u8;
                now + 35 + pick(rng, 25) as Tick
            } else {
                now + 10 + pick(rng, 6) as Tick
            };
        }
    }

    fn input(
        &mut self,
        nav: &Navigation,
        arena: &Arena,
        actor: PlayerState,
        target: PlayerState,
        now: Tick,
        rng: &mut u64,
    ) -> PlayerInput {
        let position = actor.motion.position;
        let center = target.motion.position + Vec3::Y * target.motion.height() * 0.70;
        let offset = center - actor.motion.eye();
        let range = offset.length();
        let tracking = self.engagement.is_some();
        let sight = target.alive()
            && (0.01..BOT_SIGHT_RANGE).contains(&range)
            && (tracking || range < 3.0 || offset.dot(look(actor.motion.yaw, 0.0)) >= range * 0.17)
            && can_see(arena, actor.motion.eye(), center);
        if sight {
            self.engagement.get_or_insert_with(|| Engagement {
                next_shot: now + self.difficulty.reaction_ticks() + pick(rng, 21) as Tick,
                remaining: 2 + pick(rng, 2) as u8,
            });
            self.last_seen = Some((target.motion.position, now + 4 * TICK_HZ as Tick));
        } else {
            self.engagement = None;
        }
        let travel = if sight && range < 20.0 {
            self.replan_at = now;
            self.route.clear();
            self.last_progress = None;
            let across = Vec3::Y.cross(offset).normalize_or_zero();
            let sign = if (now / 93 + self.id as Tick) & 1 == 0 {
                1.0
            } else {
                -1.0
            };
            let side = across * sign;
            if Navigation::can_strafe(arena, position, side * 1.25) {
                side * 0.6
            } else if Navigation::can_strafe(arena, position, -side * 1.25) {
                -side * 0.6
            } else {
                Vec3::ZERO
            }
        } else {
            if now >= self.replan_at {
                self.replan_at = now + 35 + pick(rng, 13) as Tick;
                if self
                    .last_progress
                    .is_some_and(|prior| prior.distance_squared(position) < 0.09)
                {
                    self.route.clear();
                }
                self.last_progress = Some(position);
                let destination = self
                    .last_seen
                    .filter(|&(_, expires)| now < expires)
                    .and_then(|(point, _)| nav.nearest(arena, point));
                if let Some(destination) = destination {
                    self.route = nav.path(arena, position, destination);
                } else if let Some(objective) = self.objective {
                    self.route.clear();
                    if position.distance(objective) > 0.8
                        && let Some(destination) = nav.nearest(arena, objective)
                    {
                        self.route = nav.path(arena, position, destination);
                        if self
                            .route
                            .back()
                            .is_none_or(|point| point.distance(objective) < 1.0)
                        {
                            self.route.push_back(objective);
                        }
                    }
                } else if self.route.is_empty() {
                    let destination = if let Some(patrol) = &mut self.patrol {
                        let destination = patrol.checkpoints[patrol.next];
                        if position.distance(nav.point(destination)) < 2.0 {
                            patrol.next = (patrol.next + 1) % patrol.checkpoints.len();
                        }
                        patrol.checkpoints[patrol.next]
                    } else {
                        nav.reachable[pick(rng, nav.reachable.len())]
                    };
                    self.route = nav.path(arena, position, destination);
                }
            }
            while self
                .route
                .front()
                .is_some_and(|point| point.distance(position) < 0.34)
            {
                self.route.pop_front();
            }
            self.route.front().map_or(Vec3::ZERO, |point| {
                ((*point - position).with_y(0.0) * 1.8).clamp_length_max(0.92)
            })
        };

        let sway = ((now % 120) as f32 * TAU / 120.0 + self.id as f32).sin()
            * match self.difficulty {
                Difficulty::Cadet => 2.0,
                Difficulty::Standard => 1.0,
                Difficulty::Veteran => 0.55,
            };
        let desired_yaw = if sight {
            heading(offset) + sway * 0.035
        } else if travel.length_squared() > 0.001 {
            heading(travel)
        } else {
            actor.motion.yaw
        };
        let desired_pitch = if sight {
            (offset.y / range).asin() + sway * 0.014
        } else {
            0.0
        };
        let turn = wrap_angle(desired_yaw - actor.motion.yaw);
        let tilt = desired_pitch - actor.motion.pitch;
        let yaw = wrap_angle(actor.motion.yaw + turn.clamp(-0.075, 0.075));
        let pitch = (actor.motion.pitch + tilt.clamp(-0.045, 0.045))
            .clamp(-PlayerInput::MAX_PITCH, PlayerInput::MAX_PITCH);
        PlayerInput {
            yaw,
            pitch,
            forward: travel.dot(look(yaw, 0.0)).clamp(-1.0, 1.0),
            strafe: travel
                .dot(Vec3::new(yaw.cos(), 0.0, yaw.sin()))
                .clamp(-1.0, 1.0),
            fire: sight
                && self
                    .engagement
                    .as_ref()
                    .is_some_and(|engagement| now >= engagement.next_shot)
                && turn.abs() < 0.095
                && tilt.abs() < 0.08,
            reload: actor.loadout.magazine == 0 || (!sight && actor.loadout.magazine <= 5),
            select: (actor.loadout.weapon == Weapon::Pulse
                && actor.loadout.magazine == 0
                && actor.loadout.reserve == 0)
                .then_some(Weapon::Arc),
            ..PlayerInput::default()
        }
    }
}

fn spawn_exposed(arena: &Arena, eye: Vec3, feet: Vec3) -> bool {
    [0.45, 1.05, 1.65]
        .into_iter()
        .any(|height| can_see(arena, eye, feet + Vec3::Y * height))
}

fn can_see(arena: &Arena, origin: Vec3, target: Vec3) -> bool {
    let offset = target - origin;
    let distance = offset.length();
    distance <= 0.001 || arena.cast(origin, offset / distance, distance) >= distance - 0.001
}

fn heading(direction: Vec3) -> f32 {
    direction.x.atan2(-direction.z)
}

fn wrap_angle(angle: f32) -> f32 {
    (angle + PI).rem_euclid(TAU) - PI
}

fn pick(seed: &mut u64, count: usize) -> usize {
    *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut value = *seed;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((value ^ (value >> 31)) % count as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot_positions(session: &Skirmish) -> Vec<Vec3> {
        session
            .game
            .players()
            .filter(|player| player.team == Team::Amber)
            .map(|player| player.motion.position)
            .collect()
    }

    fn quiet_operation() -> Skirmish {
        let mut session = Skirmish::with_operation(Arena::breakwater_terminal(), 1, 4).unwrap();
        session.bots[0].deploy_at = Tick::MAX;
        session
    }

    fn walk_to(session: &mut Skirmish, target: Vec3) {
        let arena = session.game.arena();
        let motion = session.observe().local.motion;
        let destination = session.nav.nearest(arena, target).unwrap();
        let mut route = session.nav.path(arena, motion.position, destination);
        assert!(!route.is_empty());
        route.push_back(target);
        for waypoint in route {
            let mut arrived = false;
            for _ in 0..TICK_HZ * 4 {
                let position = session.observe().local.motion.position;
                let offset = waypoint - position;
                if offset.with_y(0.0).length() < 0.18 && offset.y.abs() < 0.4 {
                    arrived = true;
                    break;
                }
                session.tick(PlayerInput {
                    forward: 1.0,
                    yaw: heading(offset),
                    walk: true,
                    ..PlayerInput::default()
                });
            }
            assert!(
                arrived,
                "stuck on {waypoint} approaching {target} from {}",
                session.observe().local.motion.position
            );
        }
    }

    #[test]
    fn operation_walkthrough_extracts_in_either_relay_order() {
        for order in [[0, 1], [1, 0]] {
            let mut session = quiet_operation();
            let briefing = session.operation().unwrap().briefing.clone();
            for index in order {
                let site = &briefing.relays[index];
                walk_to(&mut session, site.position);
                for _ in 0..Tick::from(TICK_HZ) * Tick::from(site.hold_seconds) - 1 {
                    session.tick_with_interaction(PlayerInput::default(), true);
                }
                assert!(!session.operation().unwrap().active_relays[index]);
                session.tick_with_interaction(PlayerInput::default(), true);
                assert!(session.operation().unwrap().active_relays[index]);
            }
            walk_to(&mut session, briefing.extraction.position);
            for _ in 0..Tick::from(TICK_HZ) * Tick::from(briefing.extraction.hold_seconds) {
                session.tick_with_interaction(PlayerInput::default(), true);
            }
            assert_eq!(
                session.operation().unwrap().status,
                OperationStatus::Extracted
            );
            let tick = session.observe().tick;
            session.tick(PlayerInput::default());
            assert_eq!(session.observe().tick, tick);
        }
    }

    #[test]
    fn furnace_retrieval_uses_either_route_and_requires_a_living_carrier() {
        for route in [0, 1] {
            let mut session = Skirmish::with_operation(Arena::furnace_quay(), 1, 4)
                .unwrap()
                .with_difficulty(Difficulty::Cadet);
            session.bots[0].deploy_at = Tick::MAX;
            let briefing = session.operation().unwrap().briefing.clone();
            let site = &briefing.relays[route];
            if route == 0 {
                walk_to(&mut session, site.position);
            } else {
                assert!(session.game.relocate(session.local, site.position, 0.0));
            }
            for _ in 0..site.hold_ticks() {
                session.tick_with_interaction(PlayerInput::default(), true);
            }
            let view = session.operation().unwrap();
            assert!(view.active_relays[route]);
            assert!(!view.active_relays[1 - route]);
            assert!(!briefing.site_available(1 - route, view.active_relays));
            if route == 0 {
                walk_to(&mut session, briefing.extraction.position);
                for _ in 0..briefing.extraction.hold_ticks() {
                    session.tick_with_interaction(PlayerInput::default(), true);
                }
                assert_eq!(
                    session.operation().unwrap().status,
                    OperationStatus::Extracted
                );
            } else {
                let player = session.observe().local;
                session.operation.as_mut().unwrap().advance(
                    session.game.arena(),
                    session.game.current_tick(),
                    PlayerState {
                        health: 0,
                        ..player
                    },
                    false,
                    true,
                    std::iter::empty(),
                );
                assert_eq!(session.operation().unwrap().active_relays, [false; 2]);
            }
            assert!(session.restart_operation().unwrap());
            assert_eq!(session.difficulty, Difficulty::Cadet);
        }
    }

    #[test]
    fn furnace_guards_contest_sampling_and_reassign_to_extraction() {
        let mut session = Skirmish::with_operation(Arena::furnace_quay(), 2, 4).unwrap();
        let briefing = session.operation().unwrap().briefing.clone();
        for bot in &mut session.bots {
            bot.deploy_at = Tick::MAX;
        }
        let site = &briefing.relays[0];
        assert!(session.game.relocate(session.local, site.position, 0.0));
        for _ in 0..(8 * TICK_HZ) {
            session.tick(PlayerInput::default());
        }
        let guard = session.bots[0].id;
        assert!(session.game.relocate(guard, site.position + Vec3::X, 0.0));
        session.bots[0].deploy_at = 0;
        session.tick_with_interaction(PlayerInput::default(), true);
        assert_eq!(session.bots[0].objective, Some(site.position));
        assert!(session.operation().unwrap().contested);
        assert_eq!(session.operation().unwrap().progress, 0.0);

        assert!(
            session
                .game
                .relocate(guard, briefing.relays[1].position, 0.0)
        );
        for _ in 0..site.hold_ticks() {
            session.tick_with_interaction(PlayerInput::default(), true);
            session
                .game
                .relocate(guard, briefing.relays[1].position, 0.0);
        }
        assert_eq!(session.operation().unwrap().active_relays, [true, false]);
        session.tick(PlayerInput::default());
        assert_eq!(
            session.bots[0].objective,
            Some(briefing.extraction.position)
        );
    }

    #[test]
    fn operation_requires_a_continuous_hold_on_the_correct_floor() {
        let mut session = quiet_operation();
        let briefing = session.operation().unwrap().briefing.clone();
        let relay = &briefing.relays[1];
        for point in [briefing.extraction.position, relay.position.with_y(0.0)] {
            assert!(session.game.relocate(session.local, point, 0.0));
            session.tick_with_interaction(PlayerInput::default(), true);
            assert_eq!(session.operation().unwrap().nearby_site, None);
        }
        assert!(session.game.relocate(session.local, relay.position, 0.0));
        session.tick_with_interaction(PlayerInput::default(), true);
        assert!(session.operation().unwrap().progress > 0.0);
        session.tick(PlayerInput::default());
        assert_eq!(session.operation().unwrap().progress, 0.0);
        session.tick_with_interaction(PlayerInput::default(), true);
        assert!(session.operation().unwrap().progress > 0.0);
        assert!(
            session
                .game
                .relocate(session.local, relay.position.with_z(-6.0), 0.0)
        );
        session.tick_with_interaction(PlayerInput::default(), true);
        assert_eq!(session.operation().unwrap().progress, 0.0);
    }

    #[test]
    fn operation_retains_relays_after_damage_and_death_until_timeout_or_restart() {
        let mut session = quiet_operation();
        let initial_bots = bot_positions(&session);
        let briefing = session.operation().unwrap().briefing.clone();
        let first = &briefing.relays[0];
        let second = &briefing.relays[1];
        assert!(session.game.relocate(session.local, first.position, 0.0));
        for _ in 0..Tick::from(TICK_HZ) * Tick::from(first.hold_seconds) {
            session.tick_with_interaction(PlayerInput::default(), true);
        }
        assert!(session.game.relocate(session.local, second.position, 0.0));
        session.tick_with_interaction(PlayerInput::default(), true);
        assert!(session.operation().unwrap().progress > 0.0);
        let shooter = second.position - Vec3::Z * 3.0;
        assert!(session.game.relocate(session.bots[0].id, shooter, PI));
        session.bots[0].deploy_at = 0;
        let mut hit = false;
        for _ in 0..TICK_HZ * 12 {
            let events = session.tick_with_interaction(PlayerInput::default(), true);
            if events.iter().any(|event| matches!(event.kind, EventKind::Damage { victim, .. } if victim == session.local)) {
                hit = true;
                assert_eq!(session.operation().unwrap().progress, 0.0);
            }
            if !session.observe().local.alive() {
                break;
            }
        }
        assert!(hit && !session.observe().local.alive());
        session.bots[0].deploy_at = Tick::MAX;
        let time_before_respawn = session.operation().unwrap().ticks_left;
        for _ in 0..=RESPAWN_DELAY {
            session.tick(PlayerInput::default());
        }
        assert!(session.observe().local.alive());
        assert_eq!(session.operation().unwrap().active_relays, [true, false]);
        assert!(session.operation().unwrap().ticks_left < time_before_respawn);
        for _ in 0..session.operation().unwrap().ticks_left {
            session.tick(PlayerInput::default());
        }
        assert_eq!(
            session.operation().unwrap().status,
            OperationStatus::TimedOut
        );
        assert!(session.restart_operation().unwrap());
        assert_eq!(session.observe().tick, 0);
        assert_eq!(bot_positions(&session), initial_bots);
        assert_eq!(session.operation().unwrap().active_relays, [false; 2]);
        assert_eq!(session.operation().unwrap().status, OperationStatus::Active);
    }

    #[test]
    fn breakwater_cross_links_offer_level_appropriate_approaches() {
        let session = quiet_operation();
        let arena = session.game.arena();
        let mission = arena.operation().unwrap();
        for points in [
            vec![
                Vec3::new(-45.8, 0.0, -8.0),
                Vec3::new(-40.0, 0.0, -8.0),
                Vec3::new(-40.0, 0.0, 8.0),
                Vec3::new(-45.8, 0.0, 8.0),
            ],
            vec![
                mission.relays[0].position,
                Vec3::new(-23.0, 0.0, 4.5),
                Vec3::new(-7.0, 0.0, 4.5),
            ],
            vec![
                Vec3::new(9.0, 0.0, 0.0),
                Vec3::new(23.5, 4.2, 0.0),
                Vec3::new(26.0, 4.2, 1.4),
                Vec3::new(30.8, 4.2, 1.4),
                mission.relays[1].position,
            ],
            vec![Vec3::new(24.4, 0.0, 5.0), Vec3::new(24.4, 0.0, -6.0)],
            vec![
                Vec3::new(4.0, 0.0, -25.0),
                mission.extraction.position,
                Vec3::new(5.5, 0.0, -36.5),
                Vec3::new(-8.0, 0.0, -36.5),
            ],
        ] {
            for segment in points.windows(2) {
                assert!(
                    Navigation::clear(arena, segment[0], segment[1]),
                    "blocked cross-link {} to {}",
                    segment[0],
                    segment[1]
                );
            }
        }
    }

    #[test]
    fn authored_spawn_routes_are_connected_without_crossing_cover() {
        let arena = Arena::furnace_quay();
        let home = arena.team_spawns(Team::Aqua).next().unwrap().position;
        let nav = Navigation::new(&arena, home).unwrap();
        let rear = arena.team_spawns(Team::Amber).next().unwrap().position;
        assert!(!Navigation::clear(&arena, home, rear));
        let route = nav.path(&arena, home, nav.nearest(&arena, rear).unwrap());
        assert!(route.len() > 20);
        let mut previous = home;
        for &point in &route {
            assert!(Navigation::clear(&arena, previous, point));
            previous = point;
        }
        for &spawn in arena.skirmish_spawns() {
            assert!(
                nav.nearest(&arena, spawn).is_some(),
                "unreachable spawn {spawn}"
            );
        }
    }

    #[test]
    fn navigation_keeps_the_underpass_separate_and_routes_up_both_ramps() {
        let arena = Arena::furnace_quay();
        let home = arena.team_spawns(Team::Aqua).next().unwrap().position;
        let nav = Navigation::new(&arena, home).unwrap();
        let below = Vec3::new(12.5, 0.0, 0.0);
        let above = below.with_y(3.1);
        assert!(!Navigation::clear(&arena, below, above));
        let deck = nav.nearest(&arena, above).unwrap();
        assert!(nav.point(deck).y > 3.0);
        for approach in [-1.0, 1.0].map(|side| Vec3::new(12.5, 0.0, side * 12.0)) {
            let route = nav.path(&arena, approach, deck);
            assert_eq!(route.back().copied(), Some(nav.point(deck)));
            assert!(route.iter().any(|point| (0.3..2.8).contains(&point.y)));
        }
    }

    #[test]
    fn bundled_maps_spawn_full_bot_rosters_without_overlaps() {
        let switchyard =
            Arena::parse(include_str!("../../../assets/maps/switchyard.toml")).unwrap();
        for arena in [
            Arena::bundled(),
            Arena::furnace_quay(),
            Arena::breakwater_terminal(),
            switchyard,
        ] {
            let count = arena.team_spawns(Team::Amber).count();
            let session = Skirmish::new(arena, count, 12).unwrap();
            let home = session.observe().local.motion.position;
            let positions = bot_positions(&session);
            assert_eq!(positions.len(), count);
            for (index, &position) in positions.iter().enumerate() {
                assert!(home.distance(position) >= 5.0);
                assert!(session.game.arena().standing_clear(position));
                assert!(!positions[..index].contains(&position));
            }
        }
    }

    #[test]
    fn breakwater_routes_reach_both_ends_and_keep_separate_middle_lanes() {
        let arena = Arena::breakwater_terminal();
        let home = arena.team_spawns(Team::Aqua).next().unwrap().position;
        let nav = Navigation::new(&arena, home).unwrap();
        for &spawn in arena.skirmish_spawns() {
            assert!(
                nav.nearest(&arena, spawn).is_some(),
                "unreachable insertion {spawn}"
            );
        }
        for (lane, checkpoints) in arena.patrol_routes().iter().enumerate() {
            assert!(checkpoints.first().unwrap().z < -30.0 && checkpoints.last().unwrap().z > 45.0);
            let mut traversed = Vec::new();
            for pair in checkpoints.windows(2) {
                let destination = nav.nearest(&arena, pair[1]).unwrap();
                let route = nav.path(&arena, pair[0], destination);
                assert_eq!(route.back(), Some(&nav.point(destination)));
                traversed.extend(route);
            }
            let middle: Vec<_> = traversed
                .iter()
                .filter(|point| point.z.abs() <= 10.0)
                .collect();
            assert!(!middle.is_empty());
            assert!(
                middle.iter().all(|point| match lane {
                    0 => point.x < -23.0 && point.y == 0.0,
                    1 => point.x.abs() < 13.0 && point.y == 0.0,
                    2 => point.x > 24.0,
                    _ => unreachable!(),
                }),
                "route {lane} leaves its lane near mid-map"
            );
            if lane == 2 {
                assert!(middle.iter().any(|point| point.y > 4.0));
            }
        }
    }

    #[test]
    fn breakwater_opening_gives_time_to_move_and_bots_still_find_an_idle_player() {
        for seed in [1, 4, 8, 16, 42, 99] {
            let mut session = Skirmish::new(Arena::breakwater_terminal(), 4, seed).unwrap();
            let local = session.observe().local;
            for point in bot_positions(&session) {
                assert!(point.distance(local.motion.position) > 95.0);
                assert!(!spawn_exposed(
                    session.game.arena(),
                    local.motion.eye(),
                    point
                ));
            }
            let idle = PlayerInput {
                yaw: local.motion.yaw,
                ..PlayerInput::default()
            };
            let first_damage = (0..(TICK_HZ * 45))
                .find_map(|_| {
                    session
                        .tick(idle)
                        .into_iter()
                        .find_map(|event| match event.kind {
                            EventKind::Damage { victim, .. } if victim == session.local => {
                                Some(event.tick)
                            }
                            _ => None,
                        })
                })
                .unwrap_or_else(|| {
                    panic!(
                        "seed {seed} never found the idle player: {:?}",
                        bot_positions(&session)
                    )
                });
            println!(
                "Breakwater seed {seed}: first damage at {:.2}s",
                first_damage as f32 / TICK_HZ as f32
            );
            assert!(
                first_damage >= Tick::from(TICK_HZ) * 10,
                "seed {seed} rushed the opening"
            );
        }
    }

    #[test]
    fn local_respawn_avoids_a_spawn_camper_and_restores_protection() {
        let mut session = Skirmish::new(Arena::breakwater_terminal(), 1, 4).unwrap();
        let bot = session.bots[0].id;
        let camper = Vec3::new(0.0, 0.0, 45.0);
        assert!(session.game.relocate(bot, camper, PI));
        session.protected_until = 0;
        let mut eliminated = None;
        for _ in 0..(TICK_HZ * 12) {
            session.tick(PlayerInput::default());
            if !session.observe().local.alive() {
                eliminated = Some(session.game.current_tick());
                break;
            }
        }
        let eliminated = eliminated.expect("bot eliminates the unprotected player");
        assert!(session.game.relocate(bot, camper, PI));
        session.bots[0].deploy_at = Tick::MAX;
        for _ in 0..RESPAWN_DELAY {
            session.tick(PlayerInput::default());
            assert!(!session.observe().local.alive());
        }
        assert_eq!(session.game.current_tick(), eliminated + RESPAWN_DELAY);
        session.tick(PlayerInput::default());
        let local = session.observe().local;
        assert_eq!(local.health, 100);
        assert!(local.motion.position.distance(camper) > 10.0);
        assert_eq!(session.spawn_protection(), SPAWN_PROTECTION - 1);

        let nearby = [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z]
            .into_iter()
            .map(|direction| local.motion.position + direction * 2.0)
            .find(|&point| {
                session.game.spawn_clear(bot, point)
                    && can_see(
                        session.game.arena(),
                        point + Vec3::Y * 1.55,
                        local.motion.eye(),
                    )
            })
            .expect("visible position next to respawn");
        assert!(
            session
                .game
                .relocate(bot, nearby, heading(local.motion.position - nearby))
        );
        session.bots[0].deploy_at = 0;
        while session.spawn_protection() > 0 {
            session.tick(PlayerInput::default());
            assert_eq!(session.observe().local.health, 100);
        }
        assert!((0..(TICK_HZ * 5)).any(|_| {
            session.tick(PlayerInput::default());
            session.observe().local.health < 100
        }));
    }

    #[test]
    fn seed_reproduces_bots_and_they_move_and_fire() {
        let arena = Arena::furnace_quay();
        let mut session = Skirmish::new(arena.clone(), 2, 4).unwrap();
        let mut twin = Skirmish::new(arena.clone(), 2, 4).unwrap();
        let initial = bot_positions(&session);
        assert_eq!(initial, bot_positions(&twin));
        assert_ne!(initial, bot_positions(&Skirmish::new(arena, 2, 8).unwrap()));
        let mut fired = false;
        let mut moved = false;
        for _ in 0..600 {
            let events = session.tick(PlayerInput::default());
            assert_eq!(events, twin.tick(PlayerInput::default()));
            fired |= events
                .iter()
                .any(|event| matches!(event.kind, EventKind::Shot { .. }));
            moved |= bot_positions(&session)
                .iter()
                .zip(&initial)
                .any(|(position, original)| position.distance(*original) > 2.0);
        }
        assert!(moved && fired, "moved: {moved}, fired: {fired}");
        assert_eq!(session.game.digest().unwrap(), twin.game.digest().unwrap());
    }

    #[test]
    fn elimination_delays_respawn_and_moves_bot_to_a_new_clear_spawn() {
        let mut session = Skirmish::new(Arena::furnace_quay(), 1, 4).unwrap();
        let bot = session.bots[0].id;
        let spawn = Vec3::new(0.0, 0.0, 10.5);
        assert!(session.game.relocate(bot, spawn, PI));
        session.bots[0].last_spawn = Some(spawn);
        session.bots[0].deploy_at = Tick::MAX;
        let mut eliminated = None;
        for _ in 0..60 {
            let target = session
                .game
                .players()
                .find(|player| player.id == bot)
                .unwrap();
            let offset =
                target.motion.position + Vec3::Y * 1.38 - session.observe().local.motion.eye();
            for event in session.tick(PlayerInput {
                yaw: heading(offset),
                pitch: (offset.y / offset.length()).asin(),
                fire: true,
                ..PlayerInput::default()
            }) {
                if event.kind
                    == (EventKind::Eliminated {
                        attacker: session.local,
                        victim: bot,
                    })
                {
                    eliminated = Some(event.tick);
                }
            }
            if eliminated.is_some() {
                break;
            }
        }
        let eliminated = eliminated.expect("the player eliminates the bot with normal shots");
        for _ in 0..RESPAWN_DELAY {
            session.tick(PlayerInput::default());
            assert!(
                !session
                    .game
                    .players()
                    .find(|player| player.id == bot)
                    .unwrap()
                    .alive()
            );
        }
        assert_eq!(session.game.current_tick(), eliminated + RESPAWN_DELAY);
        session.tick(PlayerInput::default());
        let actor = session
            .game
            .players()
            .find(|player| player.id == bot)
            .unwrap();
        assert!(actor.alive());
        assert_ne!(session.bots[0].last_spawn, Some(spawn));
        assert!(session.game.spawn_clear(bot, actor.motion.position));
        let local = session.observe().local;
        assert!(actor.motion.position.distance(local.motion.position) >= REINFORCEMENT_GAP);
        assert!(!spawn_exposed(
            session.game.arena(),
            local.motion.eye(),
            actor.motion.position
        ));
        assert_eq!(session.observe().round.scores, [1, 0]);
    }
}
