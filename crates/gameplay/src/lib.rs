#![forbid(unsafe_code)]

mod arena;
mod game;
mod movement;
mod navigation;
mod operation;
mod skirmish;

pub use arena::{
    Arena, Bounds, Material, Pipe, Ramp, RampDirection, Sign, SignFacing, Solid, Spawn,
};
pub use game::{DEFAULT_SEED, Game, MatchRules};
pub use movement::simulate_motion;
pub use operation::{ObjectiveSite, Operation, OperationMode, OperationStatus, OperationView};
pub use ruststrike_core::*;
pub use skirmish::{Difficulty, Skirmish};
