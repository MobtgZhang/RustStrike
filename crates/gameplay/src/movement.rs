use glam::{Vec2, Vec3};
use ruststrike_core::{Motion, PLAYER_RADIUS, PlayerInput, STAND_HEIGHT, TICK_SECONDS};

use crate::Arena;

pub(crate) const STEP: f32 = 0.28;
const EPSILON: f32 = 1e-4;

pub fn simulate_motion(arena: &Arena, motion: &mut Motion, input: PlayerInput) {
    let Some(input) = input.validated() else {
        return;
    };
    motion.yaw = input.yaw;
    motion.pitch = input.pitch;
    motion.crouching = input.crouch || arena.overlaps(motion.position, STAND_HEIGHT);
    let height = motion.height();
    let (yaw_sin, yaw_cos) = motion.yaw.sin_cos();
    let facing = Vec2::new(yaw_sin, -yaw_cos);
    let right = Vec2::new(yaw_cos, yaw_sin);
    let axes = Vec2::new(input.forward, input.strafe).clamp_length_max(1.0);
    let direction = (facing * axes.x + right * axes.y).normalize_or_zero();
    let speed = if motion.crouching {
        2.0
    } else if input.walk {
        3.2
    } else {
        6.8
    };
    let mut horizontal = Vec2::new(motion.velocity.x, motion.velocity.z);
    if motion.grounded {
        let current = horizontal.length();
        if current > EPSILON {
            horizontal *= (current - current.max(1.5) * 8.0 * TICK_SECONDS).max(0.0) / current;
        }
    }
    let remaining = speed * axes.length() - horizontal.dot(direction);
    let accel = if motion.grounded { 75.0 } else { 20.0 };
    horizontal += direction * remaining.clamp(0.0, accel * TICK_SECONDS);
    horizontal = horizontal.clamp_length_max(8.5);

    if motion.grounded && input.jump && !motion.jump_held {
        motion.velocity.y = 6.0;
        motion.grounded = false;
    }
    motion.jump_held = input.jump;

    let (possible_x, hit_x) = traverse(arena, *motion, Vec3::X * horizontal.x * TICK_SECONDS);
    motion.position = possible_x;
    let (possible_z, hit_z) = traverse(arena, *motion, Vec3::Z * horizontal.y * TICK_SECONDS);
    motion.position = possible_z;
    motion.velocity.x = if hit_x { 0.0 } else { horizontal.x };
    motion.velocity.z = if hit_z { 0.0 } else { horizontal.y };

    let old_y = motion.position.y;
    motion.velocity.y -= 17.0 * TICK_SECONDS;
    let new_y = old_y + motion.velocity.y * TICK_SECONDS;
    if motion.velocity.y <= 0.0 {
        let floor = support(arena, motion.position, old_y + EPSILON);
        let snap = if motion.grounded { STEP } else { EPSILON };
        motion.grounded = new_y <= floor + snap;
        motion.position.y = if motion.grounded { floor } else { new_y };
        if motion.grounded {
            motion.velocity.y = 0.0;
        }
    } else {
        let ceiling = arena
            .surfaces(motion.position)
            .map(|(base, _)| base)
            .filter(|base| *base >= old_y + height - EPSILON)
            .fold(arena.bounds().max.y, f32::min);
        motion.position.y = new_y.min(ceiling - height);
        if new_y >= ceiling - height {
            motion.velocity.y = 0.0;
        }
    }
}

pub(crate) fn support(arena: &Arena, point: Vec3, top: f32) -> f32 {
    arena
        .surfaces(point)
        .map(|(_, surface)| surface)
        .filter(|surface| *surface <= top)
        .fold(0.0, f32::max)
}

fn traverse(arena: &Arena, motion: Motion, delta: Vec3) -> (Vec3, bool) {
    if delta == Vec3::ZERO {
        return (motion.position, false);
    }
    let mut target = motion.position + delta;
    let bounds = arena.bounds();
    target.x = target
        .x
        .clamp(bounds.min.x + PLAYER_RADIUS, bounds.max.x - PLAYER_RADIUS);
    target.z = target
        .z
        .clamp(bounds.min.z + PLAYER_RADIUS, bounds.max.z - PLAYER_RADIUS);
    if motion.grounded {
        target.y = target.y.max(support(arena, target, target.y + STEP));
    }
    if arena.overlaps(target, motion.height()) || target.y + motion.height() > bounds.max.y {
        (motion.position, true)
    } else {
        (target, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Team;

    fn motion_at(position: Vec3) -> Motion {
        Motion {
            position,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            grounded: true,
            crouching: false,
            jump_held: false,
        }
    }

    #[test]
    fn jumps_lands_and_does_not_repeat_until_released() {
        let arena = Arena::bundled();
        let mut motion = motion_at(arena.team_spawns(Team::Aqua).next().unwrap().position);
        let input = PlayerInput {
            jump: true,
            ..PlayerInput::default()
        };
        simulate_motion(&arena, &mut motion, input);
        assert!(!motion.grounded && motion.position.y > 0.05);
        for _ in 0..90 {
            simulate_motion(&arena, &mut motion, input);
        }
        assert!(motion.grounded);
        assert_eq!(motion.position.y, 0.0);
    }

    #[test]
    fn moves_up_ramp_and_stops_at_solid() {
        let arena = Arena::bundled();
        let mut motion = motion_at(Vec3::new(-13.5, 0.0, 7.5));
        let input = PlayerInput {
            forward: 1.0,
            ..PlayerInput::default()
        };
        for _ in 0..39 {
            simulate_motion(&arena, &mut motion, input);
        }
        assert!(motion.position.y > 0.8 && motion.grounded, "{motion:?}");

        let mut motion = motion_at(Vec3::new(0.0, 0.0, 4.0));
        for _ in 0..120 {
            simulate_motion(&arena, &mut motion, input);
        }
        assert!(
            motion.position.z > 2.31 && motion.position.z < 2.45,
            "{motion:?}"
        );
    }
}
