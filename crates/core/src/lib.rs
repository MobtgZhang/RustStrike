#![forbid(unsafe_code)]

use glam::Vec3;
use serde::{Deserialize, Serialize};

pub type PlayerId = u32;
pub type Tick = u64;
pub const TICK_HZ: u32 = 60;
pub const TICK_SECONDS: f32 = 1.0 / TICK_HZ as f32;
pub const RULES_VERSION: u16 = 2;
pub const PLAYER_RADIUS: f32 = 0.31;
pub const STAND_HEIGHT: f32 = 1.78;
pub const CROUCH_HEIGHT: f32 = 1.12;

#[derive(Debug, thiserror::Error)]
pub enum GameError {
    #[error("unknown player {0}")]
    UnknownPlayer(PlayerId),
    #[error("input is outside the supported range")]
    InvalidInput,
    #[error("the arena has no free slot")]
    ArenaFull,
    #[error("snapshot arena does not match the simulation")]
    SnapshotMismatch,
    #[error("step count exceeds 600 ticks")]
    StepLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Team {
    Aqua,
    Amber,
}

impl Team {
    pub const ALL: [Self; 2] = [Self::Aqua, Self::Amber];

    pub fn index(self) -> usize {
        match self {
            Self::Aqua => 0,
            Self::Amber => 1,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Weapon {
    #[default]
    Pulse,
    Arc,
}

impl Weapon {
    pub const fn reload_ticks(self) -> Tick {
        match self {
            Self::Pulse => 75,
            Self::Arc => 60,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kit {
    Barrier,
    Arc,
}

impl Kit {
    pub const fn cost(self) -> u16 {
        match self {
            Self::Barrier => 2,
            Self::Arc => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requisition {
    pub credits: u16,
    pub kit: Option<Kit>,
    pub barrier: u8,
    pub round_award: u16,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerInput {
    pub forward: f32,
    pub strafe: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub jump: bool,
    pub crouch: bool,
    pub walk: bool,
    pub fire: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_tick: Option<Tick>,
    pub reload: bool,
    pub select: Option<Weapon>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interact: bool,
}

impl PlayerInput {
    pub const MAX_PITCH: f32 = 1.54;

    pub fn validated(mut self) -> Option<Self> {
        if !(-1.0..=1.0).contains(&self.forward)
            || !(-1.0..=1.0).contains(&self.strafe)
            || !(-Self::MAX_PITCH..=Self::MAX_PITCH).contains(&self.pitch)
            || !self.yaw.is_finite()
        {
            return None;
        }
        if !(-std::f32::consts::PI..=std::f32::consts::PI).contains(&self.yaw) {
            self.yaw = self.yaw.rem_euclid(std::f32::consts::TAU);
            if self.yaw > std::f32::consts::PI {
                self.yaw -= std::f32::consts::TAU;
            }
        }
        Some(self)
    }
}

pub fn look(yaw: f32, pitch: f32) -> Vec3 {
    let (yaw_sin, yaw_cos) = yaw.sin_cos();
    let (pitch_sin, pitch_cos) = pitch.sin_cos();
    Vec3::new(yaw_sin * pitch_cos, pitch_sin, -yaw_cos * pitch_cos)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub grounded: bool,
    pub crouching: bool,
    pub jump_held: bool,
}

impl Motion {
    pub fn height(self) -> f32 {
        if self.crouching {
            CROUCH_HEIGHT
        } else {
            STAND_HEIGHT
        }
    }

    pub fn eye(self) -> Vec3 {
        self.position + Vec3::Y * (self.height() - 0.14)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loadout {
    pub weapon: Weapon,
    pub magazine: u8,
    pub reserve: u8,
    pub reload_at: Option<Tick>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlayerState {
    pub id: PlayerId,
    pub team: Team,
    pub motion: Motion,
    pub health: u8,
    pub loadout: Loadout,
    pub target: bool,
}

impl PlayerState {
    pub fn alive(self) -> bool {
        self.health > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoundPhase {
    Waiting,
    Warmup,
    Live,
    Between,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundState {
    pub number: u16,
    pub phase: RoundPhase,
    pub ends_at: Tick,
    pub scores: [u8; 2],
    pub winner: Option<Team>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub tick: Tick,
    pub local: PlayerState,
    pub visible: Vec<VisiblePlayer>,
    pub round: RoundState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<RelayObjective>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requisition: Option<Requisition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roster: Vec<RosterEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub id: PlayerId,
    pub team: Team,
}

pub const RELAY_OBJECTIVE_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayObjective {
    pub version: u16,
    pub uplink: Team,
    pub captured: [bool; 2],
    pub progress: [Tick; 2],
    pub contested: [bool; 2],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cooperative: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VisiblePlayer {
    pub id: PlayerId,
    pub team: Team,
    pub position: Vec3,
    pub yaw: f32,
    pub crouching: bool,
    pub target: bool,
    pub pitch: f32,
    pub velocity: Vec3,
    pub grounded: bool,
    pub phase: f32,
    pub weapon: Weapon,
    pub reload: f32,
    pub kick: f32,
    pub flinch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Impact {
    Body,
    Friendly,
    Metal,
    Wood,
    Stone,
    Miss,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameEvent {
    pub tick: Tick,
    pub kind: EventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EventKind {
    RoundChanged(RoundState),
    Shot {
        player: PlayerId,
        impact: Vec3,
        surface: Impact,
        origin: Vec3,
        aim: Vec3,
        direction: Vec3,
        sample_tick: Tick,
    },
    // Receiver-specific, quantized sound. Never contains an emitter ID or position.
    Gunshot {
        sector: i8,
        elevation: i8,
        volume: u8,
    },
    Reload {
        player: PlayerId,
    },
    Damage {
        attacker: PlayerId,
        victim: PlayerId,
        amount: u8,
        critical: bool,
        bearing: i8,
    },
    Eliminated {
        attacker: PlayerId,
        victim: PlayerId,
    },
}

impl GameEvent {
    pub fn visible_to(&self, player: PlayerId) -> bool {
        match self.kind {
            EventKind::RoundChanged(_) => true,
            EventKind::Gunshot { .. } => false,
            EventKind::Shot { player: owner, .. } | EventKind::Reload { player: owner } => {
                owner == player
            }
            EventKind::Damage {
                attacker, victim, ..
            }
            | EventKind::Eliminated { attacker, victim } => attacker == player || victim == player,
        }
    }
}
