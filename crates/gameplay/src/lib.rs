#![forbid(unsafe_code)]

mod arena;
mod game;
mod movement;

mod navigation;
mod operation;
mod pose;
mod skirmish;

pub use arena::{
    Arena, Bounds, Material, Pipe, Ramp, RampDirection, Sign, SignFacing, Solid, Spawn,
};
pub use game::{DEFAULT_SEED, Game, MatchRules, recoil_seconds, weapon_spread};
pub use movement::simulate_motion;
pub use operation::{ObjectiveSite, Operation, OperationMode, OperationStatus, OperationView};
pub use pose::{BodyPose, HitZone};
pub use ruststrike_core::*;
pub use skirmish::{BotStats, Difficulty, Skirmish};

#[cfg(test)]
fn test_lane(wall_height: f32) -> Arena {
    let source = r#"
version = 1
name = "Sightline"
bounds = { min = [-32.0, 0.0, -32.0], max = [32.0, 8.0, 32.0] }
spawns = [
    {position=[0.0,0.0,-8.0], team="Aqua", yaw=3.14},
    {position=[0.0,0.0,8.0], team="Amber", yaw=0.0}
]
"#;
    let solids = if wall_height > 0. {
        format!(
            r#"solids = [{{ bounds = {{min=[-3.0,0.0,-7.0],max=[3.0,{wall_height:.3},-6.0]}}, material="concrete" }}]"#
        )
    } else {
        String::new()
    };
    Arena::parse(&format!("{source}{solids}")).unwrap()
}
