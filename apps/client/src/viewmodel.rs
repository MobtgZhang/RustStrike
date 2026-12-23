use std::time::Instant;

use glam::{Quat, Vec3, vec3};
use ruststrike_core::{Observation, Team, Weapon};

use crate::{
    scene::{quad, shade},
    vulkan::Vertex,
};

#[derive(Default)]
pub(super) struct Viewmodel {
    mesh: Vec<Vertex>,
    fired_at: Option<Instant>,
}

impl Viewmodel {
    pub(super) fn vertices(&self) -> &[Vertex] {
        &self.mesh
    }

    pub(super) fn fire(&mut self, now: Instant) {
        self.fired_at = Some(now);
    }

    pub(super) fn update(&mut self, observation: Option<&Observation>, now: Instant) {
        self.mesh.clear();
        let Some(state) = observation.filter(|state| state.local.alive()) else {
            return;
        };
        let player = state.local;
        let weapon = player.loadout.weapon;
        let speed = (player.motion.velocity.with_y(0.0).length() / 6.0).clamp(0.0, 1.0);
        let phase = (state.tick % 60) as f32 * std::f32::consts::TAU / 30.0;
        let shot_age = self.fired_at.map_or(1.0, |fired| {
            now.saturating_duration_since(fired).as_secs_f32()
        });
        let kick = (1.0 - shot_age / ruststrike_gameplay::recoil_seconds(weapon)).max(0.0);
        let (reload, magazine_drop) = player.loadout.reload_at.map_or((0.0, 0.0), |finish| {
            let duration = weapon.reload_ticks();
            let remaining = finish.saturating_sub(state.tick).min(duration);
            reload_pose((duration - remaining) as f32 / duration as f32)
        });
        let origin = vec3(
            0.26 + phase.sin() * 0.019 * speed + reload * 0.065,
            -0.24 + phase.cos() * 0.019 * speed - reload * 0.12,
            -0.34 + kick * 0.075,
        );
        let rotation = Quat::from_rotation_y(0.12 - reload * 0.1)
            * Quat::from_rotation_x(kick * 0.12 - reload * 0.37)
            * Quat::from_rotation_z(reload * -0.44);
        let transform = |point| origin + rotation * point;
        let mut part = |center, size, tint| bevel(&mut self.mesh, transform, center, size, tint);
        let (cloth, cuff) = match player.team {
            Team::Aqua => ([0.17, 0.28, 0.29], [0.18, 0.54, 0.55]),
            Team::Amber => ([0.35, 0.25, 0.16], [0.60, 0.35, 0.14]),
        };
        let glove = [0.11, 0.12, 0.11];
        let gunmetal = [0.11, 0.15, 0.16];
        let edge = [0.22, 0.27, 0.27];
        let dark = [0.075, 0.089, 0.092];
        let muzzle = match weapon {
            Weapon::Pulse => {
                part(vec3(0.104, -0.176, 0.025), vec3(0.15, 0.15, 0.40), cloth);
                part(vec3(0.104, -0.174, -0.113), vec3(0.152, 0.15, 0.034), cuff);
                let support_shift = vec3(0.0, -magazine_drop * 0.110, magazine_drop * 0.116);
                part(
                    vec3(-0.094, -0.184, -0.177) + support_shift * 0.5,
                    vec3(0.128, 0.105, 0.45),
                    cloth,
                );
                part(
                    vec3(-0.075, -0.115, -0.44) + support_shift,
                    vec3(0.10, 0.078, 0.155),
                    glove,
                );
                part(vec3(0.057, -0.10, -0.12), vec3(0.115, 0.088, 0.135), glove);
                part(vec3(0.0, -0.02, -0.205), vec3(0.10, 0.113, 0.355), gunmetal);
                part(vec3(0.0, 0.04, -0.241), vec3(0.082, 0.025, 0.32), dark);
                let magazine = vec3(0.0, -0.13 - magazine_drop * 0.15, -0.286);
                part(magazine, vec3(0.08, 0.12, 0.146), dark);
                part(magazine - Vec3::Y * 0.056, vec3(0.088, 0.020, 0.153), edge);
                part(vec3(0.048, 0.003, -0.164), vec3(0.014, 0.035, 0.11), dark);
                part(vec3(0.054, 0.002, -0.148), vec3(0.012, 0.015, 0.037), edge);
                part(
                    vec3(0.0, 0.062, -0.091),
                    vec3(0.053, 0.037, 0.074),
                    gunmetal,
                );
                for side in [-1.0, 1.0] {
                    part(
                        vec3(side * 0.021, 0.086, -0.075),
                        vec3(0.015, 0.032, 0.028),
                        edge,
                    );
                }
                part(vec3(0.0, -0.008, -0.49), vec3(0.102, 0.088, 0.225), dark);
                for rib in 0..7 {
                    part(
                        vec3(0.0, 0.042, -0.321 - rib as f32 * 0.038),
                        vec3(0.076, 0.023, 0.012),
                        edge,
                    );
                }
                part(vec3(0.0, 0.0, -0.628), vec3(0.034, 0.034, 0.13), gunmetal);
                part(vec3(0.0, 0.0, -0.702), vec3(0.061, 0.052, 0.074), edge);
                part(
                    vec3(0.0, 0.064, -0.568),
                    vec3(0.028, 0.047, 0.028),
                    gunmetal,
                );
                -0.742
            }
            Weapon::Arc => {
                part(vec3(0.082, -0.163, 0.03), vec3(0.134, 0.137, 0.36), cloth);
                part(vec3(0.082, -0.16, -0.087), vec3(0.136, 0.137, 0.026), cuff);
                let support_shift = vec3(0.0, -magazine_drop * 0.087, magazine_drop * 0.024);
                part(
                    vec3(-0.053, -0.183, -0.09) + support_shift * 0.5,
                    vec3(0.106, 0.10, 0.28),
                    cloth,
                );
                part(
                    vec3(0.022, -0.093, -0.166),
                    vec3(0.116, 0.106, 0.122),
                    glove,
                );
                part(
                    vec3(-0.054, -0.134, -0.216) + support_shift,
                    vec3(0.083, 0.076, 0.113),
                    glove,
                );
                part(vec3(0.0, -0.055, -0.19), vec3(0.059, 0.153, 0.084), dark);
                let magazine = vec3(0.0, -0.119 - magazine_drop * 0.095, -0.19);
                part(magazine, vec3(0.049, 0.091, 0.064), edge);
                part(magazine - Vec3::Y * 0.042, vec3(0.061, 0.018, 0.079), cuff);
                part(vec3(0.0, -0.017, -0.304), vec3(0.065, 0.054, 0.225), dark);
                part(
                    vec3(0.0, 0.026, -0.329),
                    vec3(0.075, 0.054, 0.269),
                    gunmetal,
                );
                for rib in 0..5 {
                    part(
                        vec3(0.0, 0.052, -0.21 - rib as f32 * 0.015),
                        vec3(0.076, 0.008, 0.007),
                        edge,
                    );
                }
                part(vec3(0.0, 0.058, -0.436), vec3(0.016, 0.022, 0.022), edge);
                -0.466
            }
        };
        for vertex in &mut self.mesh {
            if vertex.color[0] < 0.28 {
                vertex.surface = 11;
            }
        }
        if shot_age < 0.045 {
            let center = vec3(0.0, 0.0, muzzle - 0.046);
            for (wide, tall, color) in [
                (0.071, 0.085, [1.0, 0.48, 0.12, 1.0]),
                (0.038, 0.047, [1.0, 0.87, 0.52, 1.0]),
            ] {
                let depth = if wide > 0.04 { 0.0 } else { 0.004 };
                let spread = [
                    vec3(-wide, 0.0, depth),
                    vec3(0.0, tall, depth),
                    vec3(wide, 0.0, depth),
                    vec3(0.0, -tall * 0.64, depth),
                ];
                crate::scene::surface_quad(
                    &mut self.mesh,
                    spread.map(|point| transform(center + point)),
                    color,
                    7,
                );
            }
        }
    }
}

fn reload_pose(progress: f32) -> (f32, f32) {
    let smooth = |start: f32, end: f32| {
        let value = ((progress - start) / (end - start)).clamp(0.0, 1.0);
        value * value * (3.0 - 2.0 * value)
    };
    (
        smooth(0.0, 0.24) * (1.0 - smooth(0.72, 1.0)),
        smooth(0.19, 0.43) * (1.0 - smooth(0.53, 0.76)),
    )
}

fn bevel(
    mesh: &mut Vec<Vertex>,
    transform: impl Fn(Vec3) -> Vec3,
    center: Vec3,
    size: Vec3,
    tint: [f32; 3],
) {
    let half = size * 0.5;
    let inset = half.x.min(half.y) * 0.43;
    let outline = [
        (-half.x + inset, -half.y),
        (half.x - inset, -half.y),
        (half.x, -half.y + inset),
        (half.x, half.y - inset),
        (half.x - inset, half.y),
        (-half.x + inset, half.y),
        (-half.x, half.y - inset),
        (-half.x, -half.y + inset),
    ];
    let near = outline.map(|(right, up)| transform(center + vec3(right, up, half.z)));
    let far = outline.map(|(right, up)| transform(center + vec3(right, up, -half.z)));
    for (index, light) in [0.58, 0.68, 0.74, 0.92, 1.10, 1.25, 0.96, 0.69]
        .into_iter()
        .enumerate()
    {
        let next = (index + 1) % outline.len();
        quad(
            mesh,
            [near[index], near[next], far[next], far[index]],
            shade(tint, light),
        );
    }
    for face in [[0, 1, 2, 3], [4, 5, 6, 7], [0, 3, 4, 7]] {
        quad(mesh, face.map(|index| near[index]), shade(tint, 0.80));
        quad(mesh, face.map(|index| far[index]), shade(tint, 0.66));
    }
}

#[cfg(test)]
mod tests {
    use super::reload_pose;

    #[test]
    fn reload_lowers_equipment_before_removing_and_reseating_magazine() {
        assert_eq!(reload_pose(0.0), (0.0, 0.0));
        let (pose, magazine) = reload_pose(0.16);
        assert!((0.0..1.0).contains(&pose) && pose > 0.0);
        assert_eq!(magazine, 0.0);
        assert_eq!(reload_pose(0.5), (1.0, 1.0));
        let (pose, magazine) = reload_pose(0.82);
        assert!(pose > 0.0 && pose < 1.0);
        assert_eq!(magazine, 0.0);
        assert_eq!(reload_pose(1.0), (0.0, 0.0));
    }
}
