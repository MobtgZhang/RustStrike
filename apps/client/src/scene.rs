use std::time::{Duration, Instant};

use font8x8::{BASIC_FONTS, UnicodeFonts};
use glam::Vec3;
use ruststrike_core::{Motion, Observation, RoundPhase, TICK_HZ, Team, Tick, Weapon};
use ruststrike_gameplay::{
    Arena, Bounds, Material, OperationStatus, OperationView, Pipe, Ramp, Sign, SignFacing,
};
use winit::dpi::PhysicalSize;

use crate::{avatar::Operators, session::VisiblePose, vulkan::Vertex};

type Color = [f32; 4];
const INK: Color = [0.015, 0.029, 0.033, 0.92];
const LIGHT: Color = [0.84, 0.91, 0.88, 1.0];
const MUTED: Color = [0.36, 0.52, 0.51, 1.0];
const AQUA: Color = [0.15, 0.79, 0.68, 1.0];
const AMBER: Color = [1.0, 0.54, 0.22, 1.0];
const EDGE: Color = [0.22, 0.38, 0.37, 0.9];

pub struct Scene {
    mesh: Vec<Vertex>,
    fixed: usize,
    operators: Operators,
}

impl Scene {
    pub fn new(arena: &Arena, operators: Operators) -> Self {
        let bounds = arena.bounds();
        let span = bounds.max - bounds.min;
        let mut mesh = Vec::new();
        sky(&mut mesh, bounds);
        floor(&mut mesh, arena);
        for surface in arena.solids() {
            material_faces(&mut mesh, corners(surface.bounds), surface.material);
            detail(&mut mesh, surface.bounds, surface.material);
        }
        for ramp in arena.ramps() {
            wedge(&mut mesh, *ramp);
        }
        for sign in arena.signs() {
            sign_mesh(&mut mesh, sign);
        }
        for pipe in arena.pipes() {
            pipe_mesh(&mut mesh, *pipe);
        }
        for (index, team) in Team::ALL.into_iter().enumerate() {
            let color = [AQUA, AMBER][index];
            for spawn in arena.team_spawns(team) {
                let point = spawn.position;
                if point.y != 0.0 {
                    continue;
                }
                stripe(
                    &mut mesh,
                    point.x - 0.65,
                    point.z - 0.55,
                    1.3,
                    0.045,
                    0.013,
                    color,
                );
                stripe(
                    &mut mesh,
                    point.x - 0.65,
                    point.z + 0.55,
                    1.3,
                    0.045,
                    0.013,
                    color,
                );
            }
        }
        for offset in [-0.56, 0.56] {
            let center = (bounds.min + bounds.max) * 0.5;
            let from = span.z * 0.08;
            let to = span.z * 0.42;
            stripe(
                &mut mesh,
                center.x + offset,
                center.z + from,
                0.055,
                to - from,
                0.018,
                [0.32, 0.53, 0.48, 1.0],
            );
            stripe(
                &mut mesh,
                center.x + offset,
                center.z - to,
                0.055,
                to - from,
                0.018,
                [0.58, 0.36, 0.18, 1.0],
            );
        }
        let fixed = mesh.len();
        Self {
            mesh,
            fixed,
            operators,
        }
    }

    pub fn update(
        &mut self,
        players: &[VisiblePose],
        eye: Vec3,
        operation: Option<OperationView<'_>>,
    ) {
        self.mesh.truncate(self.fixed);
        if let Some(operation) = operation {
            objective_markers(&mut self.mesh, operation);
        }
        for pose in players {
            crate::avatar::draw(&mut self.mesh, &self.operators, pose, eye);
        }
    }

    pub fn vertices(&self) -> &[Vertex] {
        &self.mesh
    }
}

fn objective_markers(mesh: &mut Vec<Vertex>, operation: OperationView<'_>) {
    for (index, site) in operation.briefing.sites().enumerate() {
        let color = match operation.active_relays.get(index) {
            Some(true) => AQUA,
            Some(false) => AMBER,
            None if operation.active_relays == [true; 2] => AQUA,
            None => MUTED,
        };
        let center = site.position + Vec3::Y * 0.027;
        let segments = 24;
        for segment in 0..segments {
            let edge = |index: usize, radius: f32| {
                let angle = std::f32::consts::TAU * index as f32 / segments as f32;
                let (sin, cos) = angle.sin_cos();
                center + Vec3::new(cos * radius, 0.0, sin * radius)
            };
            quad(
                mesh,
                [
                    edge(segment, site.radius - 0.13),
                    edge(segment + 1, site.radius - 0.13),
                    edge(segment + 1, site.radius),
                    edge(segment, site.radius),
                ],
                color,
            );
        }
    }
}

pub fn overview(arena: &Arena) -> Motion {
    let bounds = arena.bounds();
    let center = (bounds.max + bounds.min) * 0.5;
    Motion {
        position: Vec3::new(
            center.x,
            bounds.max.y * 0.58,
            bounds.max.z - (bounds.max.z - bounds.min.z) * 0.12,
        ),
        velocity: Vec3::ZERO,
        yaw: 0.0,
        pitch: -0.30,
        grounded: false,
        crouching: false,
        jump_held: false,
    }
}

fn floor(mesh: &mut Vec<Vertex>, arena: &Arena) {
    let bounds = arena.bounds();
    let material = arena.floor_material();
    let across = (bounds.max.x - bounds.min.x).ceil().clamp(1.0, 64.0) as usize;
    let down = (bounds.max.z - bounds.min.z).ceil().clamp(1.0, 64.0) as usize;
    let width = (bounds.max.x - bounds.min.x) / across as f32;
    let depth = (bounds.max.z - bounds.min.z) / down as f32;
    let lights = [
        Vec3::new(-0.53, 0.80, 0.42).normalize(),
        Vec3::new(-0.64, 0.75, 0.35).normalize(),
    ];
    let mut grid = Vec::with_capacity((across + 1) * (down + 1));
    for row in 0..=down {
        for column in 0..=across {
            let point = Vec3::new(
                bounds.min.x + column as f32 * width,
                0.0,
                bounds.min.z + row as f32 * depth,
            );
            let sample = point.clamp(
                bounds.min + Vec3::new(0.015, 0.015, 0.015),
                bounds.max - Vec3::splat(0.015),
            );
            let light = lights
                .iter()
                .map(|&direction| {
                    let hit = arena.cast(sample, direction, 17.0);
                    let end = sample + direction * hit;
                    let boundary = end.x <= bounds.min.x + 0.002
                        || end.x >= bounds.max.x - 0.002
                        || end.z <= bounds.min.z + 0.002
                        || end.z >= bounds.max.z - 0.002
                        || end.y >= bounds.max.y - 0.002;
                    if boundary || hit >= 16.99 { 1.0 } else { 0.64 }
                })
                .sum::<f32>()
                * 0.5;
            grid.push(Vertex {
                position: point.to_array(),
                color: shade(material.color(), light),
                surface: surface(material),
            });
        }
    }
    for row in 0..down {
        for column in 0..across {
            let top = row * (across + 1) + column;
            let bottom = top + across + 1;
            mesh.extend(
                [top, top + 1, bottom + 1, top, bottom + 1, bottom].map(|index| grid[index]),
            );
        }
    }
}

pub(super) fn shade(base: [f32; 3], amount: f32) -> Color {
    [base[0] * amount, base[1] * amount, base[2] * amount, 1.0]
}

pub(super) fn quad(mesh: &mut Vec<Vertex>, points: [Vec3; 4], color: Color) {
    surface_quad(mesh, points, color, 0);
}

fn surface_quad(mesh: &mut Vec<Vertex>, points: [Vec3; 4], color: Color, surface: u32) {
    mesh.extend([0, 1, 2, 0, 2, 3].map(|index| Vertex {
        position: points[index].to_array(),
        color,
        surface,
    }));
}

fn stripe(
    mesh: &mut Vec<Vertex>,
    left: f32,
    near: f32,
    width: f32,
    depth: f32,
    height: f32,
    color: Color,
) {
    quad(
        mesh,
        [
            Vec3::new(left, height, near),
            Vec3::new(left + width, height, near),
            Vec3::new(left + width, height, near + depth),
            Vec3::new(left, height, near + depth),
        ],
        color,
    );
}

pub(super) fn corners(bounds: Bounds) -> [Vec3; 8] {
    let min = bounds.min;
    let max = bounds.max;
    [
        min,
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(min.x, min.y, max.z),
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        max,
        Vec3::new(min.x, max.y, max.z),
    ]
}

const BOX_FACES: [([usize; 4], f32); 6] = [
    ([0, 1, 5, 4], 0.66),
    ([1, 2, 6, 5], 0.83),
    ([2, 3, 7, 6], 0.96),
    ([3, 0, 4, 7], 0.74),
    ([4, 5, 6, 7], 1.10),
    ([0, 3, 2, 1], 0.58),
];

pub(super) fn faceted(mesh: &mut Vec<Vertex>, points: [Vec3; 8], base: [f32; 3]) {
    for (face, light) in BOX_FACES {
        quad(mesh, face.map(|index| points[index]), shade(base, light));
    }
}

fn surface(material: Material) -> u32 {
    match material {
        Material::Concrete => 1,
        Material::Brick => 2,
        Material::Aqua | Material::Amber | Material::Copper | Material::Steel => 3,
        Material::Timber => 4,
        Material::Ceramic => 5,
        Material::Slate | Material::Grate => 6,
        Material::Lamp => 7,
        Material::Asphalt => 8,
    }
}

fn material_faces(mesh: &mut Vec<Vertex>, points: [Vec3; 8], material: Material) {
    for (face, light) in BOX_FACES {
        let light = if matches!(material, Material::Lamp) {
            1.0
        } else {
            light
        };
        surface_quad(
            mesh,
            face.map(|index| points[index]),
            shade(material.color(), light),
            surface(material),
        );
    }
}

fn sky(mesh: &mut Vec<Vertex>, bounds: Bounds) {
    let center = (bounds.max + bounds.min) * 0.5;
    let extent =
        ((bounds.max.x - bounds.min.x).max(bounds.max.z - bounds.min.z) * 0.61 + 12.0).max(32.0);
    let points = corners(Bounds {
        min: Vec3::new(center.x - extent, -2.0, center.z - extent),
        max: Vec3::new(center.x + extent, bounds.max.y + extent, center.z + extent),
    });
    for (face, _) in BOX_FACES {
        surface_quad(
            mesh,
            face.map(|index| points[index]),
            [0.0, 0.0, 0.0, extent],
            9,
        );
    }
}

fn sign_mesh(mesh: &mut Vec<Vertex>, sign: &Sign) {
    let (normal, up) = match sign.facing {
        SignFacing::PosX => (Vec3::X, Vec3::Y),
        SignFacing::NegX => (Vec3::NEG_X, Vec3::Y),
        SignFacing::PosZ => (Vec3::Z, Vec3::Y),
        SignFacing::NegZ => (Vec3::NEG_Z, Vec3::Y),
        SignFacing::Up => (Vec3::Y, Vec3::NEG_Z),
    };
    let right = up.cross(normal);
    let start = -(sign.text.len() as f32 * 8.0 - 1.0) * 0.5;
    let origin = sign.center + normal * 0.008;
    let color = shade(sign.material.color(), 1.3);
    if !matches!(sign.facing, SignFacing::Up) {
        let width = (2.0 - start) * sign.scale;
        let height = 5.5 * sign.scale;
        let center = origin - normal * 0.004;
        quad(
            mesh,
            [
                center - right * width - up * height,
                center + right * width - up * height,
                center + right * width + up * height,
                center - right * width + up * height,
            ],
            [0.052, 0.065, 0.070, 1.0],
        );
    }
    for (index, glyph) in sign.text.chars().enumerate() {
        let Some(bitmap) = BASIC_FONTS.get(glyph) else {
            continue;
        };
        for (row, bits) in bitmap.into_iter().enumerate() {
            for column in 0..8 {
                if bits & (1 << column) == 0 {
                    continue;
                }
                let base = origin
                    + (right * (start + (index * 8 + column) as f32) + up * (3.0 - row as f32))
                        * sign.scale;
                let horizontal = right * sign.scale;
                let vertical = up * sign.scale;
                quad(
                    mesh,
                    [
                        base,
                        base + horizontal,
                        base + horizontal + vertical,
                        base + vertical,
                    ],
                    color,
                );
            }
        }
    }
}

fn pipe_mesh(mesh: &mut Vec<Vertex>, pipe: Pipe) {
    let delta = pipe.end - pipe.start;
    let axis = delta.normalize();
    let reference = if axis.y.abs() > 0.85 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let tangent = axis.cross(reference).normalize();
    let binormal = tangent.cross(axis);
    let sun = Vec3::new(-0.53, 0.80, 0.42).normalize();
    let rim = |index| {
        let (sine, cosine) = (std::f32::consts::TAU * index as f32 / 12.0).sin_cos();
        tangent * cosine + binormal * sine
    };
    let mut ring = |distance: [f32; 2], radii: [f32; 2], tint: [f32; 3]| {
        let centers = distance.map(|offset| pipe.start + axis * offset);
        for index in 0..12 {
            let directions = [rim(index), rim(index + 1)];
            let light = 0.52
                + 0.51
                    * (directions[0] + directions[1])
                        .normalize()
                        .dot(sun)
                        .max(0.0);
            quad(
                mesh,
                [
                    centers[0] + directions[0] * radii[0],
                    centers[0] + directions[1] * radii[0],
                    centers[1] + directions[1] * radii[1],
                    centers[1] + directions[0] * radii[1],
                ],
                shade(tint, light),
            );
        }
    };
    let length = delta.length();
    let radius = pipe.radius;
    let material = pipe.material.color();
    ring([0.0, length], [radius; 2], material);
    let joints = (length / 1.7).floor().clamp(1.0, 9.0) as u32;
    for joint in 0..=joints {
        let center = radius * 0.4 + (length - radius * 0.8) * joint as f32 / joints as f32;
        let width = radius * 0.36;
        let outer = radius * 1.23;
        ring(
            [center - width, center - width * 0.64],
            [radius, outer],
            material,
        );
        ring(
            [center - width * 0.64, center + width * 0.64],
            [outer; 2],
            Material::Steel.color(),
        );
        ring(
            [center + width * 0.64, center + width],
            [outer, radius],
            material,
        );
    }
    ring([0.0; 2], [0.0, radius], material);
    ring([length; 2], [radius, 0.0], material);
}

fn wedge(mesh: &mut Vec<Vertex>, ramp: Ramp) {
    let mut points = corners(ramp.bounds);
    for point in &mut points[4..] {
        point.y = ramp.height_at(*point);
    }
    material_faces(mesh, points, ramp.material);
    let min = ramp.bounds.min;
    let max = ramp.bounds.max;
    for row in 1..12 {
        let fraction = row as f32 / 12.0;
        let near = min.z + (max.z - min.z) * fraction;
        let far = near + 0.025;
        let mut line = [
            Vec3::new(min.x + 0.04, 0.0, near),
            Vec3::new(max.x - 0.04, 0.0, near),
            Vec3::new(max.x - 0.04, 0.0, far),
            Vec3::new(min.x + 0.04, 0.0, far),
        ];
        for point in &mut line {
            point.y = ramp.height_at(*point) + 0.005;
        }
        quad(mesh, line, shade(ramp.material.color(), 0.65));
    }
}

fn detail(mesh: &mut Vec<Vertex>, bounds: Bounds, material: Material) {
    let min = bounds.min;
    let max = bounds.max;
    let height = max.y - min.y;
    let length = max.x - min.x;
    let depth = max.z - min.z;
    if matches!(material, Material::Grate | Material::Lamp) {
        panel_details(mesh, bounds, material);
        return;
    }
    if height < 0.65 || length < 0.75 || depth < 0.52 {
        return;
    }
    let color = shade(material.color(), 0.43);
    for fraction in [0.12, 0.78] {
        let lower = min.y + height * fraction;
        let upper = lower + (height * 0.038).min(0.08);
        let band = corners(Bounds {
            min: Vec3::new(min.x - 0.002, lower, min.z - 0.002),
            max: Vec3::new(max.x + 0.002, upper, max.z + 0.002),
        });
        for indices in [[0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]] {
            quad(mesh, indices.map(|index| band[index]), color);
        }
    }
    if matches!(material, Material::Copper | Material::Slate) {
        let count = (length / 0.75).clamp(2.0, 16.0) as usize;
        for section in 1..count {
            let left = min.x + length * section as f32 / count as f32;
            for z in [min.z - 0.004, max.z + 0.004] {
                let lower = min.y + height * 0.17;
                let upper = min.y + height * 0.75;
                quad(
                    mesh,
                    [
                        Vec3::new(left, lower, z),
                        Vec3::new(left + 0.055, lower, z),
                        Vec3::new(left + 0.055, upper, z),
                        Vec3::new(left, upper, z),
                    ],
                    color,
                );
            }
        }
    }
}

fn panel_details(mesh: &mut Vec<Vertex>, bounds: Bounds, material: Material) {
    let span = bounds.max - bounds.min;
    for side in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
        let horizontal = Vec3::Y.cross(side);
        let width = span.dot(horizontal.abs());
        if width < 0.14 {
            continue;
        }
        let center = (bounds.min + bounds.max) * 0.5 + side * (span.dot(side.abs()) * 0.5 + 0.003);
        let panel = |mesh: &mut Vec<Vertex>, center: Vec3, width: f32, height: f32, color| {
            let across = horizontal * width * 0.5;
            let up = Vec3::Y * height * 0.5;
            quad(
                mesh,
                [
                    center - across - up,
                    center + across - up,
                    center + across + up,
                    center - across + up,
                ],
                color,
            );
        };
        if matches!(material, Material::Lamp) {
            panel(
                mesh,
                center,
                width * 0.96,
                span.y * 0.65,
                [1.0, 0.93, 0.71, 1.0],
            );
            continue;
        }
        panel(
            mesh,
            center,
            width * 0.94,
            span.y * 0.88,
            [0.059, 0.074, 0.078, 1.0],
        );
        let slats = (span.y / 0.15).clamp(2.0, 20.0) as usize;
        for slat in 0..slats {
            let shift = ((slat as f32 + 0.5) / slats as f32 - 0.5) * span.y * 0.86;
            panel(
                mesh,
                center + Vec3::Y * shift + side * 0.002,
                width * 0.94,
                span.y * 0.44 / slats as f32,
                [0.29, 0.34, 0.35, 1.0],
            );
        }
        for brace in 1..(width / 1.2).clamp(1.0, 32.0) as usize {
            let shift = brace as f32 * 1.2 - width / 2.0;
            panel(
                mesh,
                center + horizontal * shift + side * 0.005,
                0.065,
                span.y * 0.9,
                [0.35, 0.39, 0.39, 1.0],
            );
        }
    }
}

#[derive(Default)]
pub struct Hud {
    mesh: Vec<Vertex>,
    hit: Option<Instant>,
    hurt: Option<Instant>,
}

pub struct HudFrame<'info> {
    pub size: PhysicalSize<u32>,
    pub arena: &'info str,
    pub observation: Option<&'info Observation>,
    pub locked: bool,
    pub status: &'info str,
    pub spawn_protection: Tick,
    pub operation: Option<OperationView<'info>>,
    pub interact_key: &'info str,
    pub replay: Option<(Tick, Tick, bool)>,
    pub diagnostics: bool,
    pub frame_ms: f32,
    pub online: Option<(f32, u64)>,
    pub now: Instant,
}

impl Hud {
    pub fn vertices(&self) -> &[Vertex] {
        &self.mesh
    }
    pub fn hit(&mut self) {
        self.hit = Some(Instant::now());
    }
    pub fn hurt(&mut self) {
        self.hurt = Some(Instant::now());
    }

    pub fn update(&mut self, frame: HudFrame<'_>) {
        self.mesh.clear();
        let scale = (frame.size.height as f32 / 800.0).clamp(0.62, 2.25);
        let width = frame.size.width as f32 / scale;
        let height = frame.size.height as f32 / scale;
        let mid = width / 2.0;
        let lower = height - 76.0;
        let mut paint = Paint {
            mesh: &mut self.mesh,
            width,
            height,
        };
        let active = |time: Option<Instant>, ms| {
            time.is_some_and(|time| {
                frame.now.saturating_duration_since(time) < Duration::from_millis(ms)
            })
        };

        if active(self.hurt, 140) {
            paint.rect([0.0, 0.0, width, 9.0], [0.84, 0.14, 0.07, 0.57]);
            paint.rect([0.0, height - 9.0, width, 9.0], [0.84, 0.14, 0.07, 0.57]);
        }
        if let Some(observation) = frame.observation {
            let player = observation.local;
            let team = if player.team == Team::Aqua {
                AQUA
            } else {
                AMBER
            };
            paint.panel([24.0, lower, 151.0, 52.0], team);
            paint.text(37.0, lower + 9.0, "VITAL", 1.0, MUTED);
            paint.text(
                37.0,
                lower + 24.0,
                &format!("{:03}", player.health),
                2.05,
                LIGHT,
            );
            paint.rect([95.0, lower + 32.0, 62.0, 4.0], EDGE);
            paint.rect(
                [
                    95.0,
                    lower + 32.0,
                    62.0 * f32::from(player.health) / 100.0,
                    4.0,
                ],
                team,
            );
            paint.panel([width - 175.0, lower, 151.0, 52.0], team);
            let weapon = match player.loadout.weapon {
                Weapon::Pulse => "PULSE",
                Weapon::Arc => "ARC",
            };
            let condition = if player.loadout.reload_at.is_some() {
                "RELOADING"
            } else {
                weapon
            };
            paint.text(width - 160.0, lower + 9.0, condition, 1.0, MUTED);
            paint.text(
                width - 160.0,
                lower + 24.0,
                &format!("{:02}", player.loadout.magazine),
                2.05,
                LIGHT,
            );
            paint.text(
                width - 110.0,
                lower + 29.0,
                &format!("/ {:02}", player.loadout.reserve),
                1.25,
                MUTED,
            );

            let round = observation.round;
            let remain = round
                .ends_at
                .saturating_sub(observation.tick)
                .div_ceil(TICK_HZ as u64);
            let skirmish = frame.status == "SKIRMISH" || frame.operation.is_some();
            let clock = if let Some(operation) = frame.operation {
                let remain = operation.ticks_left.div_ceil(Tick::from(TICK_HZ));
                format!("{:02}:{:02}", remain / 60, remain % 60)
            } else if skirmish {
                "FRAGS".into()
            } else if round.phase == RoundPhase::Waiting {
                "--:--".into()
            } else {
                format!("{:02}:{:02}", remain / 60, remain % 60)
            };
            paint.panel([mid - 102.0, 22.0, 204.0, 47.0], EDGE);
            paint.text(
                mid - 85.0,
                33.0,
                &format!("{:02}", round.scores[0]),
                2.0,
                AQUA,
            );
            paint.text(
                mid + 55.0,
                33.0,
                &format!("{:02}", round.scores[1]),
                2.0,
                AMBER,
            );
            paint.center(32.0, &clock, 1.6, LIGHT);
            let mode = if skirmish {
                frame.status.into()
            } else {
                format!("ROUND {:02}", round.number)
            };
            paint.center(51.0, &mode, 0.88, MUTED);
            let phase = match round.phase {
                RoundPhase::Waiting if frame.status == "LIVE LINK" => Some("WAITING FOR OPPONENT"),
                RoundPhase::Warmup if frame.locked || frame.replay.is_some() => {
                    Some("ROUND STARTING")
                }
                RoundPhase::Live if !player.alive() && skirmish => Some("RESPAWNING"),
                RoundPhase::Live if !player.alive() => Some("ELIMINATED"),
                RoundPhase::Live if frame.locked && frame.spawn_protection > 0 => {
                    Some("SPAWN PROTECTED")
                }
                RoundPhase::Between => Some(winner(round.winner, false)),
                RoundPhase::Finished => Some(winner(round.winner, true)),
                _ => None,
            };
            if let Some(phase) = phase {
                paint.panel([mid - 138.0, 82.0, 276.0, 26.0], team);
                paint.center(91.0, phase, 1.1, LIGHT);
            }
            if let Some(operation) = frame.operation {
                paint_operation(&mut paint, operation, player.motion, frame.interact_key);
            }
            if player.alive() && (frame.locked || frame.replay.is_some()) {
                let center = height / 2.0;
                let color = if active(self.hit, 150) { AMBER } else { LIGHT };
                let span = if active(self.hit, 150) { 9.0 } else { 6.0 };
                paint.rect([mid - 1.0, center - 1.0, 2.0, 2.0], color);
                for sign in [-1.0, 1.0] {
                    let horizontal = if sign < 0.0 { -7.0 - span } else { 7.0 };
                    paint.rect([mid + horizontal, center - 0.75, span, 1.5], color);
                    paint.rect([mid - 0.75, center + horizontal, 1.5, span], color);
                }
            }
        }
        paint.text(25.0, 26.0, &frame.arena.to_ascii_uppercase(), 1.75, LIGHT);
        paint.text(25.0, 47.0, frame.status, 1.0, AQUA);
        if !frame.locked && frame.replay.is_none() {
            let y = height * 0.46;
            let box_width = 388.0_f32.min(width - 32.0);
            paint.panel([mid - box_width / 2.0, y, box_width, 108.0], AQUA);
            paint.center(y + 16.0, "RUSTSTRIKE", 3.1, LIGHT);
            paint.center(y + 55.0, "CLICK TO CAPTURE MOUSE", 1.28, AQUA);
            paint.center(y + 80.0, "ESC RELEASES THE CURSOR", 1.0, MUTED);
        }
        if let Some((tick, end, paused)) = frame.replay {
            let y = height - 129.0;
            let box_width = 360.0_f32.min(width - 32.0);
            let left = mid - box_width / 2.0;
            paint.panel([left, y, box_width, 46.0], AQUA);
            paint.center(
                y + 9.0,
                if paused {
                    "PAUSED  |  SPACE TO PLAY"
                } else if tick >= end {
                    "REPLAY COMPLETE  |  LEFT TO SEEK"
                } else {
                    "SPACE PAUSE  |  ARROWS SEEK"
                },
                1.0,
                LIGHT,
            );
            paint.rect([left + 16.0, y + 29.0, box_width - 32.0, 4.0], EDGE);
            paint.rect(
                [
                    left + 16.0,
                    y + 29.0,
                    (box_width - 32.0) * tick as f32 / end.max(1) as f32,
                    4.0,
                ],
                AQUA,
            );
        }
        if frame.diagnostics {
            let x = width - 225.0;
            paint.panel([x, 23.0, 201.0, 77.0], AQUA);
            paint.text(
                x + 12.0,
                36.0,
                &format!("FRAME {:05.1} MS", frame.frame_ms),
                1.08,
                LIGHT,
            );
            paint.text(
                x + 12.0,
                54.0,
                &format!("TICK {}", frame.observation.map_or(0, |state| state.tick)),
                1.08,
                MUTED,
            );
            if let Some((latency, skips)) = frame.online {
                paint.text(
                    x + 12.0,
                    72.0,
                    &format!("ACK {:.0} MS  Q {}", latency, skips),
                    1.0,
                    AQUA,
                );
            }
        }
    }
}

fn paint_operation(
    paint: &mut Paint<'_>,
    operation: OperationView<'_>,
    motion: Motion,
    bind: &str,
) {
    let width = paint.width.min(420.0);
    let left = (paint.width - width) * 0.5;
    let accent = if operation.status == OperationStatus::TimedOut {
        AMBER
    } else {
        AQUA
    };
    paint.panel([left, 114.0, width, 62.0], accent);
    let status = match operation.status {
        OperationStatus::Active => None,
        OperationStatus::Extracted => Some("EXTRACTION COMPLETE"),
        OperationStatus::TimedOut => Some("OPERATION FAILED - TIME EXPIRED"),
    };
    if let Some(status) = status {
        paint.center(126.0, status, 1.25, accent);
        paint.center(149.0, "F5 RESTART OPERATION", 1.06, LIGHT);
        return;
    }

    let [first, second] = operation.active_relays;
    let checklist = format!(
        "A {}    B {}    EVAC {}",
        if first { "ONLINE" } else { "OFFLINE" },
        if second { "ONLINE" } else { "OFFLINE" },
        if first && second { "OPEN" } else { "LOCKED" },
    );
    paint.center(124.0, &checklist, 1.05, LIGHT);
    if let Some(index) = operation.nearby_site {
        let site = operation.briefing.sites().nth(index).expect("valid site");
        let action = if index == 2 { "EXTRACT" } else { "ACTIVATE" };
        paint.center(
            142.0,
            &format!("HOLD {bind} TO {action} - {}S", site.hold_seconds),
            1.08,
            AQUA,
        );
        paint.rect([left + 21.0, 161.0, width - 42.0, 4.0], EDGE);
        paint.rect(
            [left + 21.0, 161.0, (width - 42.0) * operation.progress, 4.0],
            AQUA,
        );
        return;
    }

    let site = match [first, second] {
        [true, true] => &operation.briefing.extraction,
        [false, true] => &operation.briefing.relays[0],
        [true, false] => &operation.briefing.relays[1],
        [false, false] => operation
            .briefing
            .relays
            .iter()
            .min_by(|a, b| {
                a.position
                    .distance_squared(motion.position)
                    .total_cmp(&b.position.distance_squared(motion.position))
            })
            .expect("two relays"),
    };
    let offset = site.position - motion.position;
    let bearing = offset.x.atan2(-offset.z) - motion.yaw;
    let sector = (bearing / std::f32::consts::FRAC_PI_4).round() as i32;
    let direction = [
        "AHEAD",
        "FRONT RIGHT",
        "RIGHT",
        "BACK RIGHT",
        "BEHIND",
        "BACK LEFT",
        "LEFT",
        "FRONT LEFT",
    ];
    let vertical = if offset.y > 1.5 {
        " / ABOVE"
    } else if offset.y < -1.5 {
        " / BELOW"
    } else {
        ""
    };
    paint.center(
        141.0,
        &format!("{}  {:.0} M", site.label, offset.length()),
        1.08,
        AQUA,
    );
    paint.center(
        158.0,
        &format!("{}{vertical}", direction[sector.rem_euclid(8) as usize]),
        0.94,
        MUTED,
    );
}

fn winner(team: Option<Team>, finished: bool) -> &'static str {
    match (team, finished) {
        (Some(Team::Aqua), true) => "AQUA WINS MATCH",
        (Some(Team::Amber), true) => "AMBER WINS MATCH",
        (Some(Team::Aqua), false) => "AQUA WINS ROUND",
        (Some(Team::Amber), false) => "AMBER WINS ROUND",
        (None, _) => "DRAW",
    }
}

struct Paint<'mesh> {
    mesh: &'mesh mut Vec<Vertex>,
    width: f32,
    height: f32,
}

impl Paint<'_> {
    fn point(&self, x: f32, y: f32) -> Vec3 {
        Vec3::new(2.0 * x / self.width - 1.0, 1.0 - 2.0 * y / self.height, 0.0)
    }

    fn rect(&mut self, rect: [f32; 4], color: Color) {
        let [x, y, width, height] = rect;
        let points = [
            self.point(x, y),
            self.point(x + width, y),
            self.point(x + width, y + height),
            self.point(x, y + height),
        ];
        quad(self.mesh, points, color);
    }

    fn panel(&mut self, rect: [f32; 4], accent: Color) {
        let [x, y, width, height] = rect;
        self.rect(rect, INK);
        self.rect([x, y, width, 1.0], EDGE);
        self.rect([x, y, 25.0, 2.0], accent);
        self.rect([x + width - 14.0, y + height - 1.0, 14.0, 1.0], accent);
    }

    fn text(&mut self, x: f32, y: f32, text: &str, scale: f32, color: Color) {
        for (index, letter) in text.chars().take(64).enumerate() {
            let Some(bitmap) = BASIC_FONTS.get(letter).or_else(|| BASIC_FONTS.get('?')) else {
                continue;
            };
            for (row, bits) in bitmap.into_iter().enumerate() {
                for pixel in 0..8 {
                    if bits & (1 << pixel) != 0 {
                        self.rect(
                            [
                                x + (index * 8 + pixel) as f32 * scale,
                                y + row as f32 * scale,
                                scale,
                                scale,
                            ],
                            color,
                        );
                    }
                }
            }
        }
    }

    fn center(&mut self, y: f32, text: &str, scale: f32, color: Color) {
        self.text(
            (self.width - text.chars().count() as f32 * 8.0 * scale) * 0.5,
            y,
            text,
            scale,
            color,
        );
    }
}
