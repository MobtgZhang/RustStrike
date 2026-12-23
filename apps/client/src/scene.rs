use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use font8x8::{BASIC_FONTS, UnicodeFonts};
use glam::Vec3;
use ruststrike_core::{
    Impact, Kit, Motion, Observation, RELAY_OBJECTIVE_VERSION, RelayObjective, RoundPhase, TICK_HZ,
    Team, Tick, Weapon,
};
use ruststrike_gameplay::{
    Arena, Bounds, Material, ObjectiveSite, Operation, OperationMode, OperationStatus,
    OperationView, Pipe, Ramp, Sign, SignFacing,
};
use winit::dpi::{PhysicalPosition, PhysicalSize};

use crate::{
    avatar::Operators,
    content::{Catalog, Placement},
    interface_font,
    vulkan::Vertex,
};

type Color = [f32; 4];
const INK: Color = [0.014, 0.022, 0.037, 0.94];
const LIGHT: Color = [0.89, 0.93, 0.98, 1.0];
const MUTED: Color = [0.51, 0.63, 0.74, 1.0];
const AQUA: Color = [0.22, 0.91, 0.82, 1.0];
const AMBER: Color = [1.0, 0.54, 0.22, 1.0];
const EDGE: Color = [0.15, 0.24, 0.35, 0.92];

pub struct Scene {
    impacts: std::collections::VecDeque<(Instant, Vec3, Impact)>,
    fixed: Rc<[Vertex]>,
    dynamic: Vec<Vertex>,
    operators: Operators,
}

impl Scene {
    pub fn new(
        arena: &Arena,
        operators: Operators,
        catalog: &Catalog,
        landmarks: &[Placement],
        detailed: bool,
    ) -> Self {
        let bounds = arena.bounds();
        let span = bounds.max - bounds.min;
        let mut mesh = Vec::new();
        sky(&mut mesh, bounds);
        floor(&mut mesh, arena);
        // Cap the one-time visibility bake on dense user-authored maps.
        let mut budget = if detailed { 18000 } else { 0 };
        for surface in arena.solids() {
            material_faces(
                &mut mesh,
                corners(surface.bounds),
                surface.material,
                arena,
                &mut budget,
            );
            if detailed {
                detail(&mut mesh, surface.bounds, surface.material);
                if matches!(surface.material, Material::Steel) {
                    doorway(&mut mesh, arena, surface.bounds);
                }
            }
        }
        for ramp in arena.ramps() {
            wedge(&mut mesh, *ramp, arena, &mut budget);
        }
        for sign in arena.signs() {
            sign_mesh(&mut mesh, arena, sign);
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
        catalog.append(&mut mesh, landmarks, false, 0.0);
        if !detailed {
            for vertex in &mut mesh {
                vertex.surface = if vertex.surface == 9 { 10 } else { 0 };
            }
        }
        Self {
            impacts: Default::default(),
            fixed: mesh.into(),
            dynamic: Vec::new(),
            operators,
        }
    }

    pub fn update(
        &mut self,
        arena: &Arena,
        players: &[ruststrike_core::VisiblePlayer],
        debug: bool,
        now: Instant,
        eye: Vec3,
        operation: Option<OperationView<'_>>,
    ) {
        self.dynamic.clear();
        if let Some(operation) = operation {
            objective_markers(&mut self.dynamic, operation);
        }
        for &player in players {
            let pose = ruststrike_gameplay::BodyPose::new(arena, player);
            let sunlit = sees_sky(arena, pose.samples()[1], SUN.normalize());
            contact_shadow(&mut self.dynamic, arena, &pose, sunlit);
            let start = self.dynamic.len();
            crate::avatar::draw(&mut self.dynamic, &self.operators, &pose, eye);
            if !sunlit {
                for vertex in &mut self.dynamic[start..] {
                    vertex.color[3] = 0.24;
                }
            }
            if debug {
                draw_zones(&mut self.dynamic, &pose, eye);
            }
        }
        self.impacts
            .retain(|(at, _, _)| now.saturating_duration_since(*at).as_secs_f32() < 3.);
        for &(at, point, surface) in &self.impacts {
            let age = now.saturating_duration_since(at).as_secs_f32();
            let view = (eye - point).normalize_or_zero();
            let across = Vec3::Y.cross(view).normalize_or_zero();
            let up = view.cross(across);
            let tint = match surface {
                Impact::Metal => [1., 0.72, 0.23, 1.],
                Impact::Wood => [0.96, 0.61, 0.27, 1.],
                _ => [0.82, 0.82, 0.74, 1.],
            };
            let size = 0.037 + 0.09 * (1. - age * 8.).max(0.);
            surface_quad(
                &mut self.dynamic,
                [across, up, -across, -up].map(|v| point + view * 0.018 + v * size),
                if age < 0.10 {
                    tint
                } else {
                    [0.045, 0.036, 0.029, 1.]
                },
                7,
            );
        }
    }

    pub fn impact(&mut self, now: Instant, point: Vec3, surface: Impact) {
        if matches!(surface, Impact::Metal | Impact::Wood | Impact::Stone) {
            if self.impacts.len() >= 32 {
                self.impacts.pop_front();
            }
            self.impacts.push_back((now, point, surface));
        }
    }
    pub fn vertices(&self) -> (&Rc<[Vertex]>, &[Vertex]) {
        (&self.fixed, &self.dynamic)
    }

    pub fn animate(&mut self, catalog: &Catalog, landmarks: &[Placement], phase: f32) {
        catalog.append(&mut self.dynamic, landmarks, true, phase * 2.0);
    }

    pub fn relay_markers(&mut self, relay: RelayObjective, briefing: &Operation) {
        for (index, site) in briefing.relays.iter().enumerate() {
            let color = if relay.captured[index] {
                AQUA
            } else if relay.contested[index] {
                AMBER
            } else {
                LIGHT
            };
            site_ring(&mut self.dynamic, site, color);
        }
    }
}

fn contact_shadow(
    mesh: &mut Vec<Vertex>,
    arena: &Arena,
    pose: &ruststrike_gameplay::BodyPose,
    sunlit: bool,
) {
    let feet = pose.player.position;
    let project = |p: Vec3| {
        let start = p + Vec3::Y * 0.34;
        let drop = arena.cast(start, -Vec3::Y, 0.8);
        (0.01..0.79)
            .contains(&drop)
            .then_some(start - Vec3::Y * (drop - 0.012))
    };
    let mut patch = |center: Vec3, radius: f32, opacity: f32| {
        let Some(c) = project(center) else {
            return;
        };
        for i in 0..12 {
            let edge = |j: f32| {
                let (s, t) = (j * std::f32::consts::TAU / 12.).sin_cos();
                project(center + Vec3::new(s, 0., t * 0.78) * radius)
            };
            if let (Some(a), Some(b)) = (edge(i as f32), edge((i + 1) as f32)) {
                for (p, alpha) in [(c, opacity), (a, 0.), (b, 0.)] {
                    mesh.push(Vertex {
                        position: p.to_array(),
                        color: [0.014, 0.021, 0.037, alpha],
                        surface: 12,
                    });
                }
            }
        }
    };
    let head = pose.samples()[1];
    let sun = SUN;
    if sunlit {
        let offset = -sun.with_y(0.) / sun.y * (head.y - feet.y);
        for (fraction, radius) in [(0.28, 0.48), (0.65, 0.52), (0.85, 0.40), (1., 0.25)] {
            patch(feet + offset * fraction, radius, 0.47);
        }
    }
    patch(feet, 0.54, 0.43);
    for side in [-1., 1.] {
        let ankle = pose.transform(pose.leg(side)[2]);
        patch(ankle.with_y(feet.y), 0.32, 0.74);
    }
}

fn draw_zones(mesh: &mut Vec<Vertex>, pose: &ruststrike_gameplay::BodyPose, eye: Vec3) {
    for zone in pose.zones() {
        let local = zone.rotation.conjugate() * (eye - zone.center) / zone.radii;
        let (a, b) = local.normalize_or_zero().any_orthonormal_pair();
        for n in 0..24 {
            let vertex = |i: usize, r: f32| {
                let (s, c) = (i as f32 * std::f32::consts::TAU / 24.).sin_cos();
                zone.center
                    + zone.rotation * ((a * s + b * c) * zone.radii * r)
                    + (eye - zone.center).normalize_or_zero() * 0.24
            };
            surface_quad(
                mesh,
                [
                    vertex(n, 1.),
                    vertex(n + 1, 1.),
                    vertex(n + 1, 1.06),
                    vertex(n, 1.06),
                ],
                if zone.critical { AMBER } else { AQUA },
                7,
            );
        }
    }
}

fn objective_markers(mesh: &mut Vec<Vertex>, operation: OperationView<'_>) {
    for (index, site) in operation.briefing.sites().enumerate() {
        let color = match operation.active_relays.get(index) {
            Some(true) => AQUA,
            _ if operation
                .briefing
                .site_available(index, operation.active_relays) =>
            {
                AMBER
            }
            _ => MUTED,
        };
        site_ring(mesh, site, color);
    }
}

fn site_ring(mesh: &mut Vec<Vertex>, site: &ObjectiveSite, color: Color) {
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

const SUN: Vec3 = Vec3::new(-0.53, 0.80, 0.42);

fn sees_sky(arena: &Arena, origin: Vec3, direction: Vec3) -> bool {
    let bounds = arena.bounds();
    let reach = (bounds.max.y - origin.y) / direction.y;
    let end = origin + direction * arena.cast(origin, direction, reach);
    end.y >= bounds.max.y - 0.002 || end.x <= bounds.min.x + 0.002 || end.z >= bounds.max.z - 0.002
}

fn floor(mesh: &mut Vec<Vertex>, arena: &Arena) {
    let bounds = arena.bounds();
    let span = bounds.max - bounds.min;
    let shape = [span.x, span.z].map(|d| d.ceil().clamp(1., 80.) as usize);
    let points = corners(bounds);
    let floor = [0, 1, 2, 3].map(|i| points[i]);
    bake_face(mesh, arena, floor, Vec3::Y, arena.floor_material(), shape);
}

// Encode sunlight in the otherwise unused alpha channel of opaque geometry.
// Ray tests are done once per shared grid point, never in the frame loop.
fn bake_face(
    mesh: &mut Vec<Vertex>,
    arena: &Arena,
    face: [Vec3; 4],
    normal: Vec3,
    material: Material,
    [across, down]: [usize; 2],
) {
    let bounds = arena.bounds();
    let lights = [SUN.normalize(), Vec3::new(-0.60, 0.78, 0.37).normalize()];
    let mut grid = Vec::with_capacity((across + 1) * (down + 1));
    for row in 0..=down {
        for column in 0..=across {
            let u = column as f32 / across as f32;
            let v = row as f32 / down as f32;
            let point = face[0].lerp(face[1], u).lerp(face[3].lerp(face[2], u), v);
            let sample = (point + normal * 0.015).clamp(
                bounds.min + Vec3::splat(0.015),
                bounds.max - Vec3::splat(0.015),
            );
            let sunlight = lights
                .iter()
                .filter(|&&dir| normal.dot(dir) > 0. && sees_sky(arena, sample, dir))
                .count() as f32
                * 0.5;
            let clearance = arena.cast(sample, normal, 1.);
            let mut color = shade(
                material.color(),
                (0.80 + 0.20 * clearance) * (0.85 + 0.15 * sunlight),
            );
            color[3] = sunlight;
            grid.push(Vertex {
                position: point.to_array(),
                color,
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

pub(super) fn surface_quad(mesh: &mut Vec<Vertex>, points: [Vec3; 4], color: Color, surface: u32) {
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

const BOX_FACES: [[usize; 4]; 6] = [
    [0, 1, 5, 4],
    [1, 2, 6, 5],
    [2, 3, 7, 6],
    [3, 0, 4, 7],
    [4, 5, 6, 7],
    [0, 3, 2, 1],
];

pub(super) fn faceted(mesh: &mut Vec<Vertex>, points: [Vec3; 8], base: [f32; 3]) {
    for face in BOX_FACES {
        quad(mesh, face.map(|index| points[index]), shade(base, 1.));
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

fn material_faces(
    mesh: &mut Vec<Vertex>,
    points: [Vec3; 8],
    material: Material,
    arena: &Arena,
    budget: &mut usize,
) {
    for indices in BOX_FACES {
        let face = indices.map(|i| points[i]);
        let [a, b, c, d] = face;
        let normal = (d - b).cross(c - a).normalize_or_zero();
        let shape = [
            a.distance(b).max(c.distance(d)),
            a.distance(d).max(b.distance(c)),
        ]
        .map(|d| (d / 1.4).ceil().clamp(1., 48.) as usize);
        let cost = (shape[0] + 1) * (shape[1] + 1);
        if cost <= *budget && normal != Vec3::ZERO && !matches!(material, Material::Lamp) {
            *budget -= cost;
            bake_face(mesh, arena, face, normal, material, shape);
        } else {
            surface_quad(mesh, face, shade(material.color(), 1.), surface(material));
        }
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
    for face in BOX_FACES {
        surface_quad(
            mesh,
            face.map(|index| points[index]),
            [0.0, 0.0, 0.0, extent],
            9,
        );
    }
}

fn sign_mesh(mesh: &mut Vec<Vertex>, arena: &Arena, sign: &Sign) {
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
        // A backboard must be flush with solid cover. Unbacked lettering stays open.
        let width = (2.0 - start) * sign.scale;
        let height = 5.5 * sign.scale;
        let center = origin - normal * 0.004;
        let corners = [
            center - right * width - up * height,
            center + right * width - up * height,
            center + right * width + up * height,
            center - right * width + up * height,
        ];
        if corners
            .into_iter()
            .chain([center])
            .all(|p| arena.cast(p, -normal, 0.12) < 0.12)
        {
            quad(mesh, corners, [0.052, 0.065, 0.070, 1.0]);
        }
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
    let rim = |index| {
        let (sine, cosine) = (std::f32::consts::TAU * index as f32 / 12.0).sin_cos();
        tangent * cosine + binormal * sine
    };
    let mut ring = |distance: [f32; 2], radii: [f32; 2], tint: [f32; 3]| {
        let centers = distance.map(|offset| pipe.start + axis * offset);
        for index in 0..12 {
            let directions = [rim(index), rim(index + 1)];
            surface_quad(
                mesh,
                [
                    centers[0] + directions[0] * radii[0],
                    centers[0] + directions[1] * radii[0],
                    centers[1] + directions[1] * radii[1],
                    centers[1] + directions[0] * radii[1],
                ],
                shade(tint, 1.),
                11,
            );
        }
    };
    let length = delta.length();
    // Non-solid service lines at eye level must never read as full-height cover.
    let radius = pipe.radius.min(if pipe.start.y.min(pipe.end.y) < 2.0 {
        0.065
    } else {
        0.14
    });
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

fn wedge(mesh: &mut Vec<Vertex>, ramp: Ramp, arena: &Arena, budget: &mut usize) {
    let mut points = corners(ramp.bounds);
    for point in &mut points[4..] {
        point.y = ramp.height_at(*point);
    }
    material_faces(mesh, points, ramp.material, arena, budget);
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

// Locate steel lintels supported by two jambs. All trim stays on the solid
// side of the opening, including the safety scale at 25 cm intervals.
fn doorway(mesh: &mut Vec<Vertex>, arena: &Arena, lintel: Bounds) {
    let (lo, hi) = (lintel.min, lintel.max);
    if !(2.0..=4.5).contains(&lo.y) || hi.x - lo.x < 2. || hi.z - lo.z > 2. || hi.y - lo.y < 0.25 {
        return;
    }
    for (z, normal) in [(lo.z, -1.), (hi.z, 1.)] {
        let jambs = [(lo.x, -1.), (hi.x, 1.)];
        if !jambs.iter().all(|&(x, s)| {
            arena.solids().iter().any(|solid| {
                let b = solid.bounds;
                b.min.y < 0.01
                    && b.max.y >= lo.y
                    && b.min.x <= x + s * 0.26
                    && b.max.x >= x + s * 0.26
                    && (if normal > 0. { b.max.z } else { b.min.z } - z).abs() < 0.001
            })
        }) {
            continue;
        }
        let plate = |mesh: &mut Vec<Vertex>, x: f32, y: f32, w: f32, h: f32, d: f32, tint| {
            let center = Vec3::new(x, y, z + normal * d);
            let u = Vec3::X * w * 0.5;
            let v = Vec3::Y * h * 0.5;
            surface_quad(
                mesh,
                [
                    center - u - v,
                    center + u - v,
                    center + u + v,
                    center - u + v,
                ],
                shade(tint, 1.),
                11,
            );
        };
        let steel = [0.13, 0.18, 0.21];
        let edge = [0.54, 0.56, 0.51];
        let amber = [0.98, 0.53, 0.09];
        plate(
            mesh,
            (lo.x + hi.x) * 0.5,
            lo.y + 0.08,
            hi.x - lo.x + 0.52,
            0.16,
            0.013,
            steel,
        );
        plate(
            mesh,
            (lo.x + hi.x) * 0.5,
            lo.y + 0.03,
            hi.x - lo.x,
            0.023,
            0.017,
            edge,
        );
        for (x, s) in jambs {
            let point = |u, y, d| Vec3::new(x + u * s, y, z + normal * d);
            plate(mesh, x + s * 0.13, lo.y * 0.5, 0.26, lo.y, 0.03, steel);
            for (u, du) in [(0.03, -0.03), (0.23, 0.03)] {
                surface_quad(
                    mesh,
                    [
                        point(u, 0., 0.031),
                        point(u + du, 0., 0.),
                        point(u + du, lo.y, 0.),
                        point(u, lo.y, 0.031),
                    ],
                    shade(edge, 0.8),
                    11,
                );
            }
            for k in 1..(lo.y * 4.) as usize {
                let y = k as f32 * 0.25;
                let w = if k % 4 == 0 { 0.155 } else { 0.08 };
                plate(
                    mesh,
                    x + s * (0.04 + w * 0.5),
                    y,
                    w,
                    0.045,
                    0.034,
                    if k <= 6 { amber } else { edge },
                );
                plate(mesh, x + s * 0.215, y + 0.06, 0.026, 0.026, 0.035, edge);
            }
        }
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
    critical: bool,
    hurt: Option<Instant>,
    bearing: i8,
    sound: Option<(Instant, i8, i8)>,
    shot: Option<(Instant, Impact)>,
    operation_panel: bool,
}

pub struct HudFrame<'info> {
    pub size: PhysicalSize<u32>,
    pub arena: &'info str,
    pub observation: Option<&'info Observation>,
    pub locked: bool,
    pub status: &'info str,
    pub spawn_protection: Tick,
    pub operation: Option<OperationView<'info>>,
    pub briefing: Option<&'info Operation>,
    pub interact_key: &'info str,
    pub kit_keys: [&'info str; 2],
    pub scope_keys: [&'info str; 2],
    pub scope: Option<u8>,
    pub fov: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub replay: Option<(Tick, Tick, bool)>,
    pub diagnostics: bool,
    pub frame_ms: f32,
    pub online: Option<(f32, u64)>,
    pub now: Instant,
    pub interface_scale: f32,
    pub high_contrast: bool,
}

pub struct MenuLayout {
    scale: f32,
    width: f32,
    height: f32,
    left: f32,
    top: f32,
    rows: usize,
    column_height: usize,
}

impl MenuLayout {
    const PANEL_WIDTH: f32 = 684.0;
    const PANEL_HEIGHT: f32 = 498.0;

    pub fn new(
        size: PhysicalSize<u32>,
        rows: usize,
        column_height: usize,
        interface_scale: f32,
    ) -> Self {
        let pixel_width = size.width.max(1) as f32;
        let pixel_height = size.height.max(1) as f32;
        let fit = (pixel_width / (Self::PANEL_WIDTH + 30.0))
            .min(pixel_height / (Self::PANEL_HEIGHT + 22.0));
        let scale = (pixel_height / 700.0 * interface_scale).clamp(fit * 0.83, fit);
        let width = pixel_width / scale;
        let height = pixel_height / scale;
        Self {
            scale,
            width,
            height,
            left: (width - Self::PANEL_WIDTH) * 0.5,
            top: (height - Self::PANEL_HEIGHT) * 0.5,
            rows,
            column_height,
        }
    }

    fn row(&self, index: usize) -> [f32; 4] {
        let mut left = self.left + 20.0;
        let mut width = Self::PANEL_WIDTH - 40.0;
        let step = (321.0 / (self.rows - self.column_height) as f32).min(38.0);
        let slot = if self.column_height > 0 && index < self.column_height * 2 {
            width = (width - 10.0) * 0.5;
            left += (index / self.column_height) as f32 * (width + 10.0);
            index % self.column_height
        } else {
            index - self.column_height
        };
        [
            left,
            self.top + 91.0 + slot as f32 * step,
            width,
            step - 4.0,
        ]
    }

    pub fn pick(
        &self,
        point: PhysicalPosition<f64>,
        menu: &crate::menu::Menu,
    ) -> Option<(usize, i32)> {
        let x = point.x as f32 / self.scale;
        let y = point.y as f32 / self.scale;
        (0..self.rows).find_map(|index| {
            let [left, top, width, height] = self.row(index);
            if x < left || x >= left + width || y < top || y >= top + height {
                return None;
            }
            let direction = if menu.adjustable(index) && x >= left + width - 72.0 {
                if x < left + width - 36.0 { -1 } else { 1 }
            } else {
                0
            };
            Some((index, direction))
        })
    }
}

impl Hud {
    pub fn preview(&mut self, size: PhysicalSize<u32>, label: &str, index: usize, count: usize) {
        self.mesh.clear();
        let width = size.width as f32;
        let height = size.height as f32;
        let mut paint = Paint {
            mesh: &mut self.mesh,
            width,
            height,
            high_contrast: true,
        };
        paint.panel([14.0, 14.0, width.min(520.0) - 28.0, 67.0], AQUA);
        paint.text(
            27.0,
            28.0,
            &format!("{} / {count}  {label}", index + 1),
            1.25,
            LIGHT,
        );
        paint.text(27.0, 55.0, "LEFT / RIGHT Camera    ESC Exit", 1.0, MUTED);
    }

    pub fn menu(
        &mut self,
        size: PhysicalSize<u32>,
        menu: &crate::menu::Menu,
        config: &crate::Config,
        status: &str,
        arena: &str,
        observation: Option<&Observation>,
    ) {
        self.mesh.clear();
        let layout = MenuLayout::new(
            size,
            menu.row_count(),
            menu.control_columns(),
            config.interface_scale,
        );
        let MenuLayout {
            width,
            height,
            left,
            top,
            ..
        } = layout;
        let mut paint = Paint {
            mesh: &mut self.mesh,
            width,
            height,
            high_contrast: config.high_contrast,
        };
        paint.rect([0.0, 0.0, width, height], [0.01, 0.017, 0.033, 0.73]);
        paint.rect(
            [
                left + 6.0,
                top + 9.0,
                MenuLayout::PANEL_WIDTH,
                MenuLayout::PANEL_HEIGHT,
            ],
            [0.002, 0.006, 0.011, 0.52],
        );
        paint.panel(
            [left, top, MenuLayout::PANEL_WIDTH, MenuLayout::PANEL_HEIGHT],
            AQUA,
        );
        paint.rect(
            [left + 20.0, top + 78.0, MenuLayout::PANEL_WIDTH - 40.0, 1.0],
            EDGE,
        );
        paint.interface_text(left + 25.0, top + 53.0, menu.heading(), 43.0, LIGHT);
        let observation = menu.result.as_ref().map(|(state, _)| state).or(observation);
        let summary = if menu.shows_session() {
            observation.map_or_else(
                || format!("{arena}  /  {status}"),
                |state| {
                    let team = match state.local.team {
                        Team::Aqua => "Aqua",
                        Team::Amber => "Amber",
                    };
                    format!(
                        "{team}  /  Round {}  /  {} - {}",
                        state.round.number, state.round.scores[0], state.round.scores[1]
                    )
                },
            )
        } else if menu.control_columns() > 0 {
            "Keyboard and mouse".into()
        } else {
            arena.into()
        };
        paint.interface_text(left + 25.0, top + 70.0, &summary, 16.0, MUTED);
        let rows = menu.rows(config);
        for (index, label) in rows.iter().enumerate() {
            let [row_x, row_y, row_width, row_height] = layout.row(index);
            let selected = index == menu.selected;
            paint.rect(
                [row_x, row_y, row_width, row_height],
                if selected {
                    [0.064, 0.19, 0.25, 1.0]
                } else if config.high_contrast {
                    [0.035, 0.047, 0.063, 1.0]
                } else {
                    [0.027, 0.044, 0.067, 0.86]
                },
            );
            if selected {
                paint.rect([row_x, row_y, 3.0, row_height], AQUA);
            }
            let baseline = row_y + row_height * 0.5 + 5.0;
            let text_color = if selected { AQUA } else { LIGHT };
            if let Some((action, key)) = label.split_once('\t') {
                paint.interface_text(row_x + 12.0, baseline, action, 20.0, text_color);
                let key_width = interface_font::width(key, 17.0) + 18.0;
                let key_x = row_x + row_width - key_width - 8.0;
                paint.rect(
                    [key_x, row_y + (row_height - 20.0) * 0.5, key_width, 20.0],
                    INK,
                );
                paint.interface_text(key_x + 9.0, baseline - 0.5, key, 17.0, text_color);
            } else if let Some((label, value)) = label.split_once("  < ")
                && menu.adjustable(index)
            {
                let value = value.strip_suffix(" >").unwrap_or(value);
                let right = row_x + row_width;
                paint.interface_text(row_x + 12.0, baseline, label, 20.0, text_color);
                paint.interface_text(
                    right - 86.0 - interface_font::width(value, 20.0),
                    baseline,
                    value,
                    20.0,
                    LIGHT,
                );
                for (offset, glyph) in [(72.0, "<"), (36.0, ">")] {
                    paint.rect([right - offset, row_y, 1.0, row_height], EDGE);
                    paint.interface_text(right - offset + 13.0, baseline, glyph, 19.0, AQUA);
                }
            } else {
                let label = interface_font::fit(label, 20.0, row_width - 24.0);
                paint.interface_text(row_x + 12.0, baseline, &label, 20.0, text_color);
            }
        }
        if menu.shows_session()
            && let Some(state) = observation
        {
            paint.interface_text(
                left + 25.0,
                top + 305.0,
                &format!("Local player #{}", state.local.id),
                18.0,
                LIGHT,
            );
            for (index, label) in ["AQUA", "AMBER"].into_iter().enumerate() {
                let roster = state
                    .roster
                    .iter()
                    .filter(|entry| entry.team.index() == index)
                    .map(|entry| format!("#{}", entry.id))
                    .collect::<Vec<_>>()
                    .join(" ");
                paint.interface_text(
                    left + 25.0,
                    top + 330.0 + index as f32 * 25.0,
                    &format!("{label}  {roster}"),
                    17.0,
                    [AQUA, AMBER][index],
                );
            }
            if let Some(title) = menu.result.as_ref().map(|(_, title)| *title).or_else(|| {
                matches!(
                    state.round.phase,
                    RoundPhase::Finished | RoundPhase::Between
                )
                .then(|| round_result(state, state.round.phase == RoundPhase::Finished))
            }) {
                paint.interface_text(left + 25.0, top + 385.0, title, 18.0, LIGHT);
            }
            if let Some(account) = state.requisition {
                paint.interface_text(
                    left + 25.0,
                    top + 405.0,
                    &format!(
                        "{} CREDITS   ROUND AWARD +{}",
                        account.credits, account.round_award
                    ),
                    16.0,
                    LIGHT,
                );
            }
        }
        for (index, line) in menu
            .message
            .chars()
            .take(128)
            .collect::<Vec<_>>()
            .chunks(64)
            .enumerate()
        {
            paint.interface_text(
                left + 25.0,
                top + 436.0 + index as f32 * 17.0,
                &line.iter().collect::<String>(),
                16.0,
                AMBER,
            );
        }
        paint.rect(
            [
                left + 20.0,
                top + 463.0,
                MenuLayout::PANEL_WIDTH - 40.0,
                1.0,
            ],
            EDGE,
        );
        paint.interface_text(left + 25.0, top + 484.0, menu.footer(), 16.0, MUTED);
    }

    pub fn vertices(&self) -> &[Vertex] {
        &self.mesh
    }
    pub fn hit(&mut self, now: Instant, critical: bool) {
        self.hit = Some(now);
        self.critical = critical;
    }
    pub fn hurt(&mut self, now: Instant, bearing: i8) {
        self.hurt = Some(now);
        self.bearing = bearing;
    }
    pub fn sound(&mut self, now: Instant, sector: i8, elevation: i8) {
        self.sound = Some((now, sector, elevation));
    }
    pub fn shot(&mut self, now: Instant, surface: Impact) {
        self.shot = Some((now, surface));
        self.hit = None;
    }

    pub fn update(&mut self, frame: HudFrame<'_>) {
        self.mesh.clear();
        self.operation_panel = false;
        let scale = (frame.size.height as f32 / 800.0).clamp(0.5, 2.25) * frame.interface_scale;
        let width = frame.size.width as f32 / scale;
        let height = frame.size.height as f32 / scale;
        let mid = width / 2.0;
        let lower = height - 76.0;
        let mut paint = Paint {
            mesh: &mut self.mesh,
            width,
            height,
            high_contrast: frame.high_contrast,
        };
        let active = |time: Option<Instant>, ms| {
            time.is_some_and(|time| {
                frame.now.saturating_duration_since(time) < Duration::from_millis(ms)
            })
        };

        if frame.scope.is_some() {
            paint.scope_mask();
        }

        if frame.locked || frame.replay.is_some() {
            let mut cue = |sector: i8, elevation: i8, r: f32, color: Color| {
                let angle = sector as f32 * std::f32::consts::PI / 8. - frame.yaw;
                for i in -5..=5 {
                    let a = angle + i as f32 * 0.034;
                    paint.rect(
                        [
                            mid + a.sin() * r - 2.,
                            height * 0.5 - a.cos() * r - 2.,
                            4.,
                            4.,
                        ],
                        color,
                    );
                }
                if elevation != 0 {
                    paint.text(
                        mid + angle.sin() * (r + 17.) - 4.,
                        height * 0.5 - angle.cos() * (r + 17.) - 4.,
                        if elevation > 0 { "^" } else { "v" },
                        1.,
                        color,
                    );
                }
            };
            if let Some((at, sector, up)) = self.sound
                && active(Some(at), 260)
            {
                cue(sector, up, 114., [1., 0.81, 0.46, 0.78]);
            }
            if active(self.hurt, 450) {
                cue(self.bearing, 0, 86., [1., 0.15, 0.07, 1.]);
            }
        }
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
                RoundPhase::Between => Some(round_result(observation, false)),
                RoundPhase::Finished => Some(round_result(observation, true)),
                _ => None,
            };
            if let Some(phase) = phase {
                paint.panel([mid - 138.0, 82.0, 276.0, 26.0], team);
                paint.center(91.0, phase, 1.1, LIGHT);
            }
            if let Some(operation) = frame.operation {
                let before = paint.mesh.len();
                paint_operation(&mut paint, operation, player.motion, frame.interact_key);
                self.operation_panel = paint.mesh.len() > before;
            }
            if let Some((relay, briefing)) = observation
                .relay
                .filter(|relay| relay.version == RELAY_OBJECTIVE_VERSION)
                .zip(frame.briefing)
            {
                let instruction = if relay.cooperative {
                    format!("CALIBRATE / HOLD {} AT BOTH RELAYS", frame.interact_key)
                } else if player.team == relay.uplink {
                    format!("UPLINK / HOLD {} AT RELAYS", frame.interact_key)
                } else {
                    "DEFEND BOTH RELAYS".into()
                };
                paint.panel([mid - 151.0, 112.0, 302.0, 73.0], team);
                paint.center(121.0, &instruction, 1.0, LIGHT);
                for (index, site) in briefing.relays.iter().enumerate() {
                    let state = if relay.captured[index] {
                        "CAPTURED".into()
                    } else if relay.contested[index] {
                        "CONTESTED".into()
                    } else {
                        format!(
                            "{}%",
                            relay.progress[index].min(site.hold_ticks()) * 100 / site.hold_ticks()
                        )
                    };
                    paint.center(
                        141.0 + index as f32 * 17.0,
                        &format!("{}  {state}", site.label),
                        1.0,
                        LIGHT,
                    );
                }
            }
            if let Some(requisition) = observation.requisition {
                let line = match requisition.kit {
                    Some(Kit::Barrier) => format!("BARRIER {}", requisition.barrier),
                    Some(Kit::Arc) => "ARC KIT".into(),
                    None => "PULSE KIT".into(),
                };
                paint.text(96.0, lower + 8.0, &line, 0.8, MUTED);
                paint.text(
                    96.0,
                    lower + 22.0,
                    &format!("{} CR", requisition.credits),
                    1.1,
                    LIGHT,
                );
                let banner = if round.phase == RoundPhase::Warmup && requisition.kit.is_none() {
                    let [pulse, arc] = frame.kit_keys;
                    Some(format!(
                        "{pulse} BARRIER {} CR    {arc} ARC {} CR",
                        Kit::Barrier.cost(),
                        Kit::Arc.cost()
                    ))
                } else if matches!(round.phase, RoundPhase::Between | RoundPhase::Finished) {
                    Some(format!("ROUND AWARD +{} CR", requisition.round_award))
                } else {
                    None
                };
                if let Some(banner) = banner {
                    let wide = (banner.chars().count() as f32 * 7.36 + 32.0).max(308.0);
                    paint.panel([mid - wide * 0.5, 195.0, wide, 25.0], team);
                    paint.center(204.0, &banner, 0.92, LIGHT);
                }
            }
            if player.alive() && (frame.locked || frame.replay.is_some()) {
                let center = height / 2.0;
                let color = if active(self.hit, 150) {
                    if self.critical {
                        [1., 0.21, 0.10, 1.]
                    } else {
                        AMBER
                    }
                } else {
                    LIGHT
                };
                let spread =
                    ruststrike_gameplay::weapon_spread(player.loadout.weapon, player.motion);
                let vertical = height * 0.5 * spread.tan() / (frame.fov * 0.5).tan();
                let horizontal = vertical * frame.pitch.cos();
                let gap = 3. + vertical;
                let side_gap = 3. + horizontal;
                if let Some((at, impact)) = self.shot
                    && active(Some(at), 205)
                {
                    let (label, tint) = if active(self.hit, 205) {
                        if self.critical {
                            ("CRIT", [1., 0.28, 0.1, 1.])
                        } else {
                            ("HIT", AMBER)
                        }
                    } else {
                        match impact {
                            Impact::Friendly => ("ALLY", AQUA),
                            Impact::Body => ("BLOCKED", MUTED),
                            Impact::Miss => ("MISS", MUTED),
                            Impact::Stone => ("STONE", LIGHT),
                            Impact::Metal => ("METAL", LIGHT),
                            Impact::Wood => ("WOOD", LIGHT),
                        }
                    };
                    paint.center(center + gap + 34., label, 1., tint);
                }
                let span = if frame.scope.is_some() {
                    21.0
                } else if active(self.hit, 150) {
                    9.0
                } else {
                    6.0
                };
                for (offset, thickness, tint) in
                    [(1.0, 3.5, [0.0, 0.0, 0.0, 0.92]), (0.0, 1.5, color)]
                {
                    let half = thickness * 0.5;
                    paint.rect([mid - half, center - half, thickness, thickness], tint);
                    for (start, y_start) in [(-side_gap - span, -gap - span), (side_gap, gap)] {
                        paint.rect(
                            [
                                mid + start - offset,
                                center - half,
                                span + 2.0 * offset,
                                thickness,
                            ],
                            tint,
                        );
                        paint.rect(
                            [
                                mid - half,
                                center + y_start - offset,
                                thickness,
                                span + 2.0 * offset,
                            ],
                            tint,
                        );
                    }
                }
                if let Some(zoom) = frame.scope {
                    let label_y = center + paint.scope_radius() * 0.56;
                    paint.rect([mid - 24.0, label_y, 48.0, 26.0], INK);
                    let label = format!("{zoom}×");
                    let left = mid - interface_font::width(&label, 21.0) * 0.5;
                    paint.interface_text(left, label_y + 18.0, &label, 21.0, AQUA);
                }
            }
        }
        paint.text(25.0, 26.0, &frame.arena.to_ascii_uppercase(), 1.75, LIGHT);
        paint.text(25.0, 47.0, frame.status, 1.0, AQUA);
        if !frame.locked && frame.replay.is_none() {
            let y = height * 0.46;
            let box_width = 388.0_f32.min(width - 32.0);
            paint.panel([mid - box_width / 2.0, y, box_width, 108.0], AQUA);
            let [aim, cycle] = frame.scope_keys;
            paint.center(y + 17.0, "Click to capture mouse", 2.05, LIGHT);
            paint.center(
                y + 53.0,
                &format!("Hold {aim} to aim  /  {cycle} switches zoom"),
                1.2,
                AQUA,
            );
            paint.center(y + 80.0, "Esc opens the session menu", 1.1, MUTED);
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

    pub fn has_operation_panel(&self) -> bool {
        self.operation_panel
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
    let extraction_open = operation.briefing.extraction_open(operation.active_relays);
    let checklist = match operation.briefing.mode {
        OperationMode::Retrieval if extraction_open => {
            "SAMPLE SECURED - RETURN TO QUAY GATE".into()
        }
        OperationMode::Retrieval => "RETRIEVE ONE SAMPLE - STAY ALIVE".into(),
        OperationMode::Relays => format!(
            "A {}    B {}    EVAC {}",
            if first { "ONLINE" } else { "OFFLINE" },
            if second { "ONLINE" } else { "OFFLINE" },
            if extraction_open { "OPEN" } else { "LOCKED" },
        ),
    };
    paint.center(124.0, &checklist, 1.05, LIGHT);
    if let Some(index) = operation.nearby_site {
        let site = operation.briefing.sites().nth(index).expect("valid site");
        let action = if index == 2 {
            "EXTRACT"
        } else if operation.briefing.mode == OperationMode::Retrieval {
            "RETRIEVE"
        } else {
            "ACTIVATE"
        };
        let hint = if operation.contested {
            "CONTESTED - CLEAR THE SITE".into()
        } else {
            format!("HOLD {bind} TO {action} - {}S", site.hold_seconds)
        };
        paint.center(142.0, &hint, 1.08, AQUA);
        paint.rect([left + 21.0, 161.0, width - 42.0, 4.0], EDGE);
        paint.rect(
            [left + 21.0, 161.0, (width - 42.0) * operation.progress, 4.0],
            AQUA,
        );
        return;
    }

    let site = match [first, second] {
        _ if extraction_open => &operation.briefing.extraction,
        [false, true] => &operation.briefing.relays[0],
        [true, false] => &operation.briefing.relays[1],
        _ => operation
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

pub(super) fn round_result(state: &Observation, finished: bool) -> &'static str {
    let team = state.round.winner;
    if state.relay.is_some_and(|relay| relay.cooperative) {
        return if team == Some(Team::Aqua) {
            "CALIBRATION COMPLETE"
        } else {
            "CALIBRATION EXPIRED"
        };
    }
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
    high_contrast: bool,
}

impl Paint<'_> {
    fn interface_text(&mut self, left: f32, baseline: f32, text: &str, size: f32, color: Color) {
        let color = if self.high_contrast && color == MUTED {
            LIGHT
        } else {
            color
        };
        interface_font::draw(text, left, baseline, size, |rect, alpha| {
            self.rect(rect, [color[0], color[1], color[2], color[3] * alpha]);
        });
    }

    fn scope_radius(&self) -> f32 {
        self.width.min(self.height) * 0.42
    }

    fn scope_mask(&mut self) {
        let half_width = self.width * 0.5;
        let half_height = self.height * 0.5;
        let radius = self.scope_radius();
        let corner = half_height.atan2(half_width);
        let corners = [
            corner,
            std::f32::consts::PI - corner,
            std::f32::consts::PI + corner,
            std::f32::consts::TAU - corner,
            std::f32::consts::TAU + corner,
        ];
        for pair in corners.windows(2) {
            for segment in 0..16 {
                let ray = |step: i32| {
                    let angle = pair[0] + (pair[1] - pair[0]) * step as f32 / 16.0;
                    let (vertical, horizontal) = angle.sin_cos();
                    let border = (half_width / horizontal.abs()).min(half_height / vertical.abs());
                    [radius - 2.0, radius, border].map(|distance| {
                        self.point(
                            half_width + horizontal * distance,
                            half_height + vertical * distance,
                        )
                    })
                };
                let [inner, rim, outer] = ray(segment);
                let [next_inner, next_rim, next_outer] = ray(segment + 1);
                quad(
                    self.mesh,
                    [rim, outer, next_outer, next_rim],
                    [0.008, 0.014, 0.025, 0.91],
                );
                quad(
                    self.mesh,
                    [inner, rim, next_rim, next_inner],
                    [0.10, 0.24, 0.31, 0.9],
                );
            }
        }
    }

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
        self.rect(
            rect,
            if self.high_contrast {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                INK
            },
        );
        self.rect([x, y, width, 1.0], EDGE);
        self.rect([x, y, 25.0, 2.0], accent);
        self.rect([x + width - 14.0, y + height - 1.0, 14.0, 1.0], accent);
    }

    fn text(&mut self, x: f32, y: f32, text: &str, scale: f32, color: Color) {
        let size = 13.0 * scale;
        let text = interface_font::fit(text, size, self.width - x - 12.0);
        self.interface_text(x, y + 8.0 * scale, &text, size, color);
    }

    fn center(&mut self, y: f32, text: &str, scale: f32, color: Color) {
        let size = 13.0 * scale;
        let text = interface_font::fit(text, size, self.width - 24.0);
        let left = (self.width - interface_font::width(&text, size)) * 0.5;
        self.interface_text(left, y + scale * 8.0, &text, size, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warehouse_trim_preserves_opening_and_backboards_need_cover() {
        let arena = Arena::breakwater_terminal();
        let mut trim = Vec::new();
        for solid in arena
            .solids()
            .iter()
            .filter(|s| matches!(s.material, Material::Steel))
        {
            doorway(&mut trim, &arena, solid.bounds);
        }
        assert!(!trim.is_empty());
        for triangle in trim.chunks_exact(3) {
            let p = triangle
                .iter()
                .map(|v| Vec3::from_array(v.position))
                .sum::<Vec3>()
                / 3.;
            // Look both ways to include either side of each doorway.
            assert!(
                [Vec3::Z, -Vec3::Z]
                    .iter()
                    .any(|d| arena.cast(p + *d * 0.05, -*d, 0.10) < 0.10),
                "unsupported trim {p}"
            );
        }
        let mut sign = arena
            .signs()
            .iter()
            .find(|s| s.text.contains("BONDED"))
            .unwrap()
            .clone();
        let mut fixed = Vec::new();
        sign_mesh(&mut fixed, &arena, &sign);
        sign.center = Vec3::new(-35., 1.5, 17.);
        let mut open = Vec::new();
        sign_mesh(&mut open, &arena, &sign);
        assert_eq!(fixed.len(), open.len() + 6);
        assert!(arena.cast(sign.center + Vec3::Z, -Vec3::Z, 2.) >= 2.);
        assert!(!sees_sky(&arena, Vec3::new(-35., 1.6, 0.), SUN.normalize()));
        assert!(sees_sky(&arena, Vec3::new(0., 1.6, 52.), SUN.normalize()));
    }
}
