use std::{f32::consts::TAU, fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use glam::{Vec3, vec3};
use ruststrike_core::{CROUCH_HEIGHT, STAND_HEIGHT, Team, VisiblePlayer};
use ruststrike_gameplay::{BodyPose, Bounds};
use serde::Deserialize;

use crate::{
    scene::{corners, faceted, quad, shade},
    vulkan::Vertex,
};

const BOOT: [f32; 3] = [0.075, 0.098, 0.102];
const STRAP: [f32; 3] = [0.14, 0.17, 0.17];
const METAL: [f32; 3] = [0.36, 0.41, 0.41];
const BUNDLED: &str = include_str!("../../../assets/operators.toml");
const MAX_BYTES: u64 = 32 * 1024;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Headgear {
    Visor,
    Respirator,
    Comms,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Palette {
    headgear: Headgear,
    cloth: [f32; 3],
    plate: [f32; 3],
    helmet: [f32; 3],
    signal: [f32; 3],
    skin: [f32; 3],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Operators {
    version: u16,
    aqua: Vec<Palette>,
    amber: Vec<Palette>,
}

impl Operators {
    pub(super) fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Self::parse(BUNDLED);
        };
        let mut source = String::new();
        File::open(path)
            .with_context(|| format!("open operators {}", path.display()))?
            .take(MAX_BYTES + 1)
            .read_to_string(&mut source)
            .with_context(|| format!("read operators {}", path.display()))?;
        Self::parse(&source).with_context(|| format!("parse operators {}", path.display()))
    }

    fn parse(source: &str) -> Result<Self> {
        ensure!(source.len() as u64 <= MAX_BYTES, "operators exceed 32 KiB");
        let operators: Self = toml::from_str(source)?;
        ensure!(
            operators.version == 1,
            "unsupported operator resource version"
        );
        for team in [&operators.aqua, &operators.amber] {
            ensure!(
                (1..=8).contains(&team.len()),
                "each team needs 1 to 8 operator variants"
            );
            for palette in team {
                ensure!(
                    [
                        palette.cloth,
                        palette.plate,
                        palette.helmet,
                        palette.signal,
                        palette.skin
                    ]
                    .into_iter()
                    .flatten()
                    .all(|component| (0.0..=1.0).contains(&component)),
                    "operator RGB channels must be finite and in 0..=1"
                );
            }
        }
        Ok(operators)
    }

    fn palette(&self, player: VisiblePlayer) -> &Palette {
        let variants = match player.team {
            Team::Aqua => &self.aqua,
            Team::Amber => &self.amber,
        };
        let index = player
            .id
            .saturating_sub(if player.team == Team::Amber { 2 } else { 1 });
        &variants[index as usize % variants.len()]
    }
}

pub(super) fn draw(mesh: &mut Vec<Vertex>, operators: &Operators, pose: &BodyPose, eye: Vec3) {
    let player = pose.player;

    let palette = operators.palette(player);
    let mut rig = Rig {
        mesh,
        pose: *pose,
        weapon: false,
    };
    rig.ellipsoid(
        vec3(0.0, 0.92, 0.026),
        vec3(0.21, 0.16, 0.137),
        palette.cloth,
    );
    rig.ellipsoid(
        vec3(0.0, 1.19, 0.0),
        vec3(0.236, 0.29, 0.153),
        palette.cloth,
    );
    rig.ellipsoid(
        vec3(0.0, 1.20, -0.125),
        vec3(0.209, 0.219, 0.089),
        palette.plate,
    );
    rig.ellipsoid(
        vec3(0.0, 1.22, 0.15),
        vec3(0.161, 0.232, 0.08),
        palette.plate,
    );
    rig.piece(vec3(0.0, 0.947, 0.006), vec3(0.410, 0.060, 0.28), STRAP);
    rig.piece(vec3(0.0, 0.949, -0.144), vec3(0.081, 0.046, 0.023), METAL);
    for lower in [1.16, 1.225, 1.29] {
        rig.piece(vec3(0.0, lower, -0.208), vec3(0.275, 0.022, 0.023), STRAP);
    }
    rig.piece(vec3(0.0, 1.333, -0.196), vec3(0.134, 0.055, 0.033), BOOT);
    for index in [-1.0, 0.0, 1.0] {
        rig.piece(
            vec3(0.038 * index, 1.337, -0.215),
            vec3(0.024, 0.015, 0.012),
            palette.signal,
        );
    }
    rig.piece(vec3(-0.12, 1.348, 0.212), vec3(0.095, 0.14, 0.072), STRAP);
    rig.segment(
        vec3(-0.146, 1.4, 0.244),
        vec3(-0.165, 1.64, 0.265),
        0.013,
        0.007,
        BOOT,
    );
    for side in [-1.0, 1.0] {
        rig.piece(
            vec3(side * 0.115, 1.382, -0.09),
            vec3(0.060, 0.075, 0.179),
            STRAP,
        );
        rig.piece(
            vec3(side * 0.087, 1.132, -0.201),
            vec3(0.128, 0.12, 0.069),
            STRAP,
        );
        rig.piece(
            vec3(side * 0.087, 1.18, -0.208),
            vec3(0.131, 0.021, 0.075),
            METAL,
        );
        rig.piece(
            vec3(side * 0.145, 1.27, 0.178),
            vec3(0.046, 0.29, 0.105),
            STRAP,
        );
        rig.piece(
            vec3(side * 0.206, 0.921, -0.015),
            vec3(0.062, 0.128, 0.127),
            palette.plate,
        );

        let [shoulder, elbow, wrist] = pose.arm(side);
        rig.segment(shoulder, elbow, 0.076, 0.057, palette.cloth);
        rig.ellipsoid(shoulder, vec3(0.093, 0.094, 0.084), palette.plate);
        rig.ellipsoid(
            shoulder + vec3(side * 0.065, 0.016, 0.0),
            vec3(0.033, 0.041, 0.066),
            palette.signal,
        );
        rig.segment(elbow, wrist, 0.061, 0.042, palette.cloth);
        rig.ellipsoid(wrist, vec3(0.053, 0.049, 0.066), BOOT);
        rig.piece(
            wrist + vec3(side * 0.023, 0.019, -0.035),
            vec3(0.036, 0.028, 0.039),
            STRAP,
        );

        let [hip, knee, ankle] = pose.leg(side);
        rig.segment(hip, knee, 0.104, 0.073, palette.cloth);
        rig.piece(
            hip.lerp(knee, 0.42) + Vec3::X * side * 0.054,
            vec3(0.096, 0.145, 0.111),
            palette.plate,
        );
        rig.segment(knee, ankle, 0.071, 0.059, palette.cloth);
        rig.ellipsoid(
            knee - Vec3::Z * 0.05,
            vec3(0.077, 0.081, 0.040),
            palette.plate,
        );
        rig.ellipsoid(
            ankle + vec3(0.0, -0.025, -0.045),
            vec3(0.079, 0.075, 0.125),
            BOOT,
        );
        rig.piece(
            ankle + vec3(0.0, -0.08, -0.056),
            vec3(0.143, 0.035, 0.216),
            STRAP,
        );
        for lace in [0.0, 0.036, 0.072] {
            rig.piece(
                ankle + vec3(0.0, 0.029 - lace * 0.33, -0.016 - lace),
                vec3(0.087, 0.012, 0.012),
                METAL,
            );
        }
    }

    rig.ellipsoid(vec3(0.0, 1.428, 0.009), vec3(0.084, 0.075, 0.077), STRAP);
    rig.ellipsoid(
        vec3(0.0, 1.583, 0.007),
        vec3(0.117, 0.143, 0.119),
        palette.skin,
    );
    rig.ellipsoid(
        vec3(0.0, 1.661, 0.009),
        vec3(0.14, 0.121, 0.145),
        palette.helmet,
    );
    rig.ellipsoid(vec3(0.0, 1.65, -0.046), vec3(0.143, 0.028, 0.141), STRAP);
    for side in [-1.0, 1.0] {
        rig.piece(
            vec3(side * 0.12, 1.552, 0.036),
            vec3(0.05, 0.103, 0.095),
            BOOT,
        );
    }
    match palette.headgear {
        Headgear::Visor => {
            rig.ellipsoid(vec3(0.0, 1.613, -0.112), vec3(0.125, 0.083, 0.073), BOOT);
            rig.ellipsoid(
                vec3(0.0, 1.626, -0.158),
                vec3(0.104, 0.038, 0.032),
                palette.signal,
            );
            rig.piece(vec3(-0.127, 1.569, 0.0), vec3(0.05, 0.099, 0.10), METAL);
        }
        Headgear::Respirator => {
            rig.ellipsoid(vec3(0.0, 1.528, -0.113), vec3(0.100, 0.068, 0.075), STRAP);
            for side in [-1.0, 1.0] {
                rig.ellipsoid(
                    vec3(side * 0.058, 1.625, -0.126),
                    vec3(0.058, 0.041, 0.040),
                    BOOT,
                );
                rig.ellipsoid(
                    vec3(side * 0.058, 1.627, -0.151),
                    vec3(0.042, 0.027, 0.022),
                    palette.signal,
                );
                rig.ellipsoid(
                    vec3(side * 0.076, 1.534, -0.145),
                    vec3(0.039, 0.044, 0.046),
                    METAL,
                );
            }
        }
        Headgear::Comms => {
            let brows = palette.skin.map(|component| component * 0.45);
            rig.ellipsoid(
                vec3(0.0, 1.558, -0.103),
                vec3(0.025, 0.040, 0.036),
                palette.skin,
            );
            rig.piece(vec3(0.0, 1.503, -0.101), vec3(0.055, 0.012, 0.016), brows);
            for side in [-1.0, 1.0] {
                rig.piece(
                    vec3(side * 0.046, 1.601, -0.107),
                    vec3(0.055, 0.015, 0.019),
                    brows,
                );
                rig.piece(
                    vec3(side * 0.046, 1.58, -0.114),
                    vec3(0.039, 0.015, 0.016),
                    [0.83, 0.82, 0.72],
                );
                rig.piece(
                    vec3(side * 0.044, 1.58, -0.123),
                    vec3(0.017, 0.015, 0.010),
                    BOOT,
                );
            }
            rig.segment(
                vec3(0.129, 1.55, -0.021),
                vec3(0.058, 1.509, -0.141),
                0.016,
                0.012,
                STRAP,
            );
            rig.ellipsoid(vec3(0.055, 1.508, -0.147), vec3(0.024, 0.016, 0.019), METAL);
        }
    }

    if !player.target {
        rig.weapon = true;
        let length = if player.weapon == ruststrike_core::Weapon::Pulse {
            0.44
        } else {
            0.24
        };
        rig.piece(
            vec3(0.136, 1.258, -0.14 - length * 0.5),
            vec3(0.080, 0.064, length),
            BOOT,
        );
        rig.piece(
            vec3(0.136, 1.26, -0.193 - length),
            vec3(0.056, 0.045, 0.106),
            METAL,
        );
        let drop = (player.reload * std::f32::consts::PI).sin() * 0.145;
        rig.piece(
            vec3(0.136, 1.214 - drop, -0.31),
            vec3(0.069, 0.092, 0.082),
            STRAP,
        );
        rig.piece(
            vec3(0.136, 1.297, -0.30),
            vec3(0.048, 0.014, 0.11),
            palette.signal,
        );
        if player.kick > 0.38 {
            let tip = rig.transform(vec3(0.136, 1.26, -0.32 - length));
            let up = Vec3::Y * 0.105;
            let side = Vec3::Y.cross(eye - tip).normalize_or_zero() * 0.095;
            for (scale, color) in [(1., [1., 0.38, 0.035, 1.]), (0.54, [1., 0.98, 0.67, 1.])] {
                crate::scene::surface_quad(
                    mesh,
                    [up, side, -up, -side].map(|v| tip + v * scale),
                    color,
                    7,
                );
            }
        }
    } else {
        let height = if player.crouching {
            CROUCH_HEIGHT
        } else {
            STAND_HEIGHT
        };
        let across = Vec3::Y.cross((eye - player.position).with_y(0.0).normalize_or_zero()) * 0.10;
        let center = player.position + Vec3::Y * (height + 0.23);
        let up = Vec3::Y * 0.09;
        quad(
            mesh,
            [center + up, center + across, center - up, center - across],
            shade(palette.signal, 1.0),
        );
    }
}

struct Rig<'mesh> {
    mesh: &'mesh mut Vec<Vertex>,
    pose: BodyPose,
    weapon: bool,
}

impl Rig<'_> {
    fn transform(&self, point: Vec3) -> Vec3 {
        self.pose.transform(if self.weapon {
            self.pose.weapon_point(point)
        } else {
            point
        })
    }

    fn piece(&mut self, center: Vec3, size: Vec3, color: [f32; 3]) {
        let points = corners(Bounds {
            min: center - size * 0.5,
            max: center + size * 0.5,
        })
        .map(|point| self.transform(point));
        faceted(self.mesh, points, color);
    }

    fn ellipsoid(&mut self, center: Vec3, radii: Vec3, color: [f32; 3]) {
        let levels = [
            (-1.0, 0.0),
            (-0.64, 0.77),
            (0.0, 1.0),
            (0.64, 0.77),
            (1.0, 0.0),
        ];
        for band in levels.windows(2) {
            self.band(
                [
                    center + Vec3::Y * radii.y * band[0].0,
                    center + Vec3::Y * radii.y * band[1].0,
                ],
                Vec3::X * radii.x,
                Vec3::Z * radii.z,
                [band[0].1, band[1].1],
                color,
            );
        }
    }

    fn segment(
        &mut self,
        start: Vec3,
        end: Vec3,
        start_width: f32,
        end_width: f32,
        color: [f32; 3],
    ) {
        let axis = (end - start).normalize();
        let reference = if axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::Y };
        let across = axis.cross(reference).normalize();
        self.band(
            [start, end],
            across,
            across.cross(axis),
            [start_width, end_width],
            color,
        );
    }

    fn band(
        &mut self,
        centers: [Vec3; 2],
        across: Vec3,
        depth: Vec3,
        widths: [f32; 2],
        color: [f32; 3],
    ) {
        const SIDES: usize = 8;
        let rim = |ring: usize, index: usize| {
            let angle = TAU * ((index % SIDES) as f32 + 0.5) / SIDES as f32;
            let (sine, cosine) = angle.sin_cos();
            centers[ring] + (across * cosine + depth * sine) * widths[ring]
        };
        for index in 0..SIDES {
            let points = [
                rim(0, index),
                rim(0, index + 1),
                rim(1, index + 1),
                rim(1, index),
            ];
            let points = points.map(|point| self.transform(point));
            crate::scene::surface_quad(
                self.mesh,
                points,
                shade(color, 1.),
                if color == METAL || color == BOOT {
                    11
                } else {
                    0
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_mesh_and_damage_zones_agree_on_shoulder_and_head_rays() {
        let arena = ruststrike_gameplay::Arena::bundled();
        let mut game = ruststrike_gameplay::Game::new(arena.clone());
        let observer = game.join().unwrap();
        game.join_target().unwrap();
        let mut player = game.observe(observer).unwrap().visible[0];
        player.target = false;
        player.position = Vec3::ZERO;
        player.yaw = 0.;
        let pose = BodyPose::new(&arena, player);
        let mut mesh = Vec::new();
        draw(
            &mut mesh,
            &Operators::load(None).unwrap(),
            &pose,
            -Vec3::Z * 7.,
        );
        for (x, y, expected) in [
            (0.325, 1.34, Some(false)),
            (0.25, 1.64, None),
            (0., 1.64, Some(true)),
        ] {
            // A +Z ray intersects a triangle if its XY projection contains (x,y).
            let xy = glam::vec2(x, y);
            let covered = mesh.chunks_exact(3).any(|tri| {
                let [a, b, c] = [0, 1, 2].map(|i| Vec3::from_array(tri[i].position).truncate());
                let area = (b - a).perp_dot(c - a);
                area.abs() > 1e-9
                    && [(a, b), (b, c), (c, a)]
                        .iter()
                        .all(|&(p, q)| (q - p).perp_dot(xy - p) * area >= 0.)
            });
            assert_eq!(covered, expected.is_some(), "{x},{y}");
            assert_eq!(
                pose.hit(vec3(x, y, -7.), Vec3::Z, 10.)
                    .map(|(_, critical)| critical),
                expected
            );
        }
    }

    #[test]
    fn authored_variants_draw_different_meshes_and_reject_invalid_colors() {
        let operators = Operators::load(None).unwrap();
        let mesh = |id| {
            let mut vertices = Vec::new();
            draw(
                &mut vertices,
                &operators,
                &BodyPose::new(
                    &ruststrike_gameplay::Arena::bundled(),
                    VisiblePlayer {
                        id,
                        team: Team::Amber,
                        position: Vec3::ZERO,
                        yaw: 0.0,
                        crouching: false,
                        target: false,
                        pitch: 0.,
                        velocity: Vec3::X,
                        grounded: true,
                        phase: 0.,
                        weapon: Default::default(),
                        reload: 0.,
                        kick: 0.,
                        flinch: 0.,
                    },
                ),
                Vec3::Z,
            );
            assert!(
                vertices
                    .iter()
                    .all(|vertex| Vec3::from_array(vertex.position).is_finite())
            );
            vertices
        };
        let first = mesh(2);
        let second = mesh(3);
        assert!(first.len() > 1000 && second.len() > 1000);
        assert_ne!(first.len(), second.len());
        assert!(Operators::parse(&BUNDLED.replacen("0.20", "1.20", 1)).is_err());
    }
}
