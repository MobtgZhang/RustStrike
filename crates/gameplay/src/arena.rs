use std::{fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use ruststrike_core::{PLAYER_RADIUS, STAND_HEIGHT, Team};

const MAX_MAP_BYTES: u64 = 256 * 1024;
pub const BUNDLED_MAP: &str = include_str!("../../../assets/maps/relay-9.toml");
const FURNACE_QUAY: &str = include_str!("../../../assets/maps/furnace-quay.toml");
const FURNACE_RETRIEVAL: &str = include_str!("../../../assets/missions/furnace-retrieval.toml");
const BREAKWATER_TERMINAL: &str = include_str!("../../../assets/maps/breakwater-terminal.toml");

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Bounds {
    pub fn ray(self, origin: Vec3, direction: Vec3, range: f32) -> Option<f32> {
        let mut enter = 0.0_f32;
        let mut exit = range;
        for (start, delta, min, max) in itertools(origin, direction, self) {
            if delta.abs() < 1e-6 {
                if start < min || start > max {
                    return None;
                }
                continue;
            }
            let near = (min - start) / delta;
            let far = (max - start) / delta;
            enter = enter.max(near.min(far));
            exit = exit.min(near.max(far));
            if enter > exit {
                return None;
            }
        }
        Some(enter)
    }

    fn valid(self) -> bool {
        self.min.is_finite() && self.max.is_finite() && (self.max - self.min).min_element() > 0.05
    }

    pub(crate) fn contains_footprint(self, position: Vec3, radius: f32) -> bool {
        position.x + radius > self.min.x
            && position.x - radius < self.max.x
            && position.z + radius > self.min.z
            && position.z - radius < self.max.z
    }
}

fn itertools(origin: Vec3, direction: Vec3, bounds: Bounds) -> [(f32, f32, f32, f32); 3] {
    [
        (origin.x, direction.x, bounds.min.x, bounds.max.x),
        (origin.y, direction.y, bounds.min.y, bounds.max.y),
        (origin.z, direction.z, bounds.min.z, bounds.max.z),
    ]
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Material {
    Concrete,
    Slate,
    Copper,
    Aqua,
    Amber,
    Ceramic,
    Grate,
    Lamp,
    Brick,
    Timber,
    Steel,
    Asphalt,
}

impl Material {
    pub fn color(self) -> [f32; 3] {
        match self {
            Self::Concrete => [0.29, 0.35, 0.38],
            Self::Slate => [0.15, 0.23, 0.27],
            Self::Copper => [0.54, 0.30, 0.18],
            Self::Aqua => [0.045, 0.54, 0.53],
            Self::Amber => [0.86, 0.45, 0.12],
            Self::Ceramic => [0.57, 0.66, 0.67],
            Self::Grate => [0.20, 0.24, 0.25],
            Self::Lamp => [0.99, 0.81, 0.47],
            Self::Brick => [0.51, 0.31, 0.23],
            Self::Timber => [0.53, 0.39, 0.24],
            Self::Steel => [0.34, 0.42, 0.45],
            Self::Asphalt => [0.21, 0.22, 0.20],
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Solid {
    pub bounds: Bounds,
    pub material: Material,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RampDirection {
    PosX,
    NegX,
    PosZ,
    NegZ,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ramp {
    pub bounds: Bounds,
    pub rises: RampDirection,
    pub material: Material,
}

impl Ramp {
    pub fn height_at(self, point: Vec3) -> f32 {
        let min = self.bounds.min;
        let max = self.bounds.max;
        let fraction = match self.rises {
            RampDirection::PosX => (point.x - min.x) / (max.x - min.x),
            RampDirection::NegX => (max.x - point.x) / (max.x - min.x),
            RampDirection::PosZ => (point.z - min.z) / (max.z - min.z),
            RampDirection::NegZ => (max.z - point.z) / (max.z - min.z),
        };
        min.y + (max.y - min.y) * fraction.clamp(0.0, 1.0)
    }

    fn ray(self, origin: Vec3, direction: Vec3, range: f32) -> Option<f32> {
        let enter = self.bounds.ray(origin, direction, range)?;
        let start = origin + direction * enter;
        let distance = start.y - self.height_at(start);
        if distance <= 1e-4 {
            return Some(enter);
        }
        let gradient =
            (self.bounds.max - self.bounds.min).recip() * (self.bounds.max.y - self.bounds.min.y);
        let rise = match self.rises {
            RampDirection::PosX => direction.x * gradient.x,
            RampDirection::NegX => -direction.x * gradient.x,
            RampDirection::PosZ => direction.z * gradient.z,
            RampDirection::NegZ => -direction.z * gradient.z,
        };
        if direction.y >= rise {
            return None;
        }
        let time = enter + distance / (rise - direction.y);
        let point = origin + direction * time;
        (time <= range
            && point.cmpge(self.bounds.min - Vec3::splat(1e-4)).all()
            && point.cmple(self.bounds.max + Vec3::splat(1e-4)).all())
        .then_some(time)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spawn {
    pub position: Vec3,
    pub yaw: f32,
    pub team: Team,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignFacing {
    PosX,
    NegX,
    PosZ,
    NegZ,
    Up,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sign {
    pub center: Vec3,
    pub facing: SignFacing,
    pub text: String,
    pub scale: f32,
    pub material: Material,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pipe {
    pub start: Vec3,
    pub end: Vec3,
    pub radius: f32,
    pub material: Material,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arena {
    version: u16,
    name: String,
    bounds: Bounds,
    #[serde(default)]
    solids: Vec<Solid>,
    #[serde(default)]
    ramps: Vec<Ramp>,
    spawns: Vec<Spawn>,
    #[serde(default)]
    training_target: Option<Vec3>,
    #[serde(default)]
    skirmish_spawns: Vec<Vec3>,
    #[serde(default)]
    patrol_routes: Vec<Vec<Vec3>>,
    #[serde(default)]
    operation: Option<crate::Operation>,
    #[serde(default)]
    signs: Vec<Sign>,
    #[serde(default)]
    pipes: Vec<Pipe>,
    #[serde(default)]
    floor_material: Option<Material>,
    #[serde(skip)]
    checksum: String,
}

impl Arena {
    pub fn bundled() -> Self {
        Self::parse(BUNDLED_MAP).expect("bundled arena must pass validation")
    }

    pub fn furnace_quay() -> Self {
        Self::parse(FURNACE_QUAY).expect("Furnace Quay must pass validation")
    }

    pub fn breakwater_terminal() -> Self {
        Self::parse(BREAKWATER_TERMINAL).expect("Breakwater Terminal must pass validation")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut source = String::new();
        File::open(path)
            .with_context(|| format!("open arena {}", path.display()))?
            .take(MAX_MAP_BYTES + 1)
            .read_to_string(&mut source)
            .with_context(|| format!("read arena {}", path.display()))?;
        Self::parse(&source).with_context(|| format!("parse arena {}", path.display()))
    }

    pub fn parse(source: &str) -> Result<Self> {
        ensure!(
            source.len() as u64 <= MAX_MAP_BYTES,
            "arena exceeds 256 KiB"
        );
        let mut arena: Self = toml::from_str(source)?;
        if source == FURNACE_QUAY {
            arena.operation = Some(toml::from_str(FURNACE_RETRIEVAL)?);
        }
        ensure!(
            arena.version == 1,
            "unsupported arena version {}",
            arena.version
        );
        ensure!(
            !arena.name.trim().is_empty() && arena.name.len() <= 64,
            "invalid arena name"
        );
        ensure!(
            arena.bounds.valid()
                && arena.bounds.min.y == 0.0
                && arena.bounds.max.y >= 3.0
                && (arena.bounds.max - arena.bounds.min).min_element() >= 3.0
                && arena.bounds.min.abs().max_element() <= 512.0
                && arena.bounds.max.abs().max_element() <= 512.0,
            "invalid arena bounds"
        );
        ensure!(
            arena.solids.len() <= 2048 && arena.ramps.len() <= 256,
            "too many arena primitives"
        );
        for bounds in arena
            .solids
            .iter()
            .map(|solid| solid.bounds)
            .chain(arena.ramps.iter().map(|ramp| ramp.bounds))
        {
            ensure!(
                bounds.valid()
                    && bounds.min.cmpge(arena.bounds.min).all()
                    && bounds.max.cmple(arena.bounds.max).all(),
                "invalid primitive bounds {bounds:?}"
            );
        }
        for ramp in &arena.ramps {
            let extent = ramp.bounds.max - ramp.bounds.min;
            let runway = match ramp.rises {
                RampDirection::PosX | RampDirection::NegX => extent.x,
                RampDirection::PosZ | RampDirection::NegZ => extent.z,
            };
            ensure!(extent.y <= runway, "ramp grade exceeds 45 degrees");
        }
        for team in Team::ALL {
            let count = arena.team_spawns(team).count();
            ensure!((1..=8).contains(&count), "each team needs 1 to 8 spawns");
        }
        for (index, spawn) in arena.spawns.iter().enumerate() {
            let point = spawn.position;
            let margin = Vec3::new(PLAYER_RADIUS, 0.0, PLAYER_RADIUS);
            ensure!(
                spawn.yaw.is_finite()
                    && spawn.yaw.abs() <= std::f32::consts::PI
                    && point.is_finite()
                    && (point - margin).cmpge(arena.bounds.min).all()
                    && (point + margin + Vec3::Y * STAND_HEIGHT)
                        .cmple(arena.bounds.max)
                        .all()
                    && !arena.overlaps(point, STAND_HEIGHT),
                "invalid or obstructed spawn {index}"
            );
            for other in &arena.spawns[..index] {
                let offset = (other.position - point).abs();
                ensure!(
                    offset.x.max(offset.z) >= PLAYER_RADIUS * 2.0 || offset.y >= STAND_HEIGHT,
                    "overlapping spawn {index}"
                );
            }
        }
        if let Some(position) = arena.training_target {
            ensure!(arena.standing_clear(position), "invalid training target");
        }
        ensure!(
            arena.skirmish_spawns.len() <= 32,
            "too many skirmish spawns"
        );
        for (index, &position) in arena.skirmish_spawns.iter().enumerate() {
            ensure!(
                arena.standing_clear(position)
                    && (position.y
                        - crate::movement::support(&arena, position, position.y + 0.001))
                    .abs()
                        < 0.001
                    && arena.skirmish_spawns[..index]
                        .iter()
                        .all(|other| { other.distance(position) > PLAYER_RADIUS * 2.0 }),
                "invalid skirmish spawn {index}"
            );
        }
        ensure!(arena.patrol_routes.len() <= 8, "too many patrol routes");
        for (index, route) in arena.patrol_routes.iter().enumerate() {
            ensure!(
                (2..=16).contains(&route.len()),
                "invalid patrol route {index}"
            );
            for &point in route {
                ensure!(
                    arena.standing_clear(point)
                        && (point.y - crate::movement::support(&arena, point, point.y + 0.001))
                            .abs()
                            < 0.001,
                    "invalid patrol checkpoint {point} on route {index}"
                );
            }
        }
        if let Some(operation) = &arena.operation {
            operation.validate(&arena)?;
        }
        ensure!(arena.signs.len() <= 48, "too many arena signs");
        for (index, sign) in arena.signs.iter().enumerate() {
            ensure!(
                sign.center.is_finite()
                    && sign.center.cmpge(arena.bounds.min).all()
                    && sign.center.cmple(arena.bounds.max).all()
                    && (0.012..=0.24).contains(&sign.scale)
                    && (1..=24).contains(&sign.text.len())
                    && !sign.text.trim().is_empty()
                    && sign.text.bytes().all(|byte| byte.is_ascii_uppercase()
                        || byte.is_ascii_digit()
                        || b" -/>+".contains(&byte)),
                "invalid arena sign {index}"
            );
        }
        ensure!(arena.pipes.len() <= 64, "too many arena pipes");
        for (index, pipe) in arena.pipes.iter().enumerate() {
            let margin = Vec3::splat(pipe.radius * 1.25);
            ensure!(
                (0.045..=0.65).contains(&pipe.radius)
                    && pipe.start.distance(pipe.end) >= pipe.radius * 3.0
                    && [pipe.start, pipe.end].into_iter().all(|end| end.is_finite()
                        && (end - margin).cmpge(arena.bounds.min).all()
                        && (end + margin).cmple(arena.bounds.max).all()),
                "invalid arena pipe {index}"
            );
        }
        arena.checksum = format!("{:x}", Sha256::digest(source.as_bytes()));
        Ok(arena)
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }
    pub fn solids(&self) -> &[Solid] {
        &self.solids
    }
    pub fn ramps(&self) -> &[Ramp] {
        &self.ramps
    }
    pub fn signs(&self) -> &[Sign] {
        &self.signs
    }
    pub fn pipes(&self) -> &[Pipe] {
        &self.pipes
    }
    pub fn operation(&self) -> Option<&crate::Operation> {
        self.operation.as_ref()
    }
    pub fn floor_material(&self) -> Material {
        self.floor_material.unwrap_or(Material::Concrete)
    }
    pub fn fingerprint(&self) -> String {
        self.checksum.clone()
    }
    pub(crate) fn training_target(&self) -> Option<Vec3> {
        self.training_target
    }
    pub(crate) fn skirmish_spawns(&self) -> &[Vec3] {
        &self.skirmish_spawns
    }
    pub(crate) fn patrol_routes(&self) -> &[Vec<Vec3>] {
        &self.patrol_routes
    }

    pub(crate) fn standing_clear(&self, position: Vec3) -> bool {
        let margin = Vec3::new(PLAYER_RADIUS, 0.0, PLAYER_RADIUS);
        position.is_finite()
            && (position - margin).cmpge(self.bounds.min).all()
            && (position + margin + Vec3::Y * STAND_HEIGHT)
                .cmple(self.bounds.max)
                .all()
            && !self.overlaps(position, STAND_HEIGHT)
    }
    pub fn team_spawns(&self, team: Team) -> impl Iterator<Item = Spawn> + '_ {
        self.spawns
            .iter()
            .copied()
            .filter(move |spawn| spawn.team == team)
    }

    pub(crate) fn overlaps(&self, point: Vec3, height: f32) -> bool {
        const EPSILON: f32 = 1e-4;
        let within = |bounds: Bounds, surface: f32| {
            point.y + height > bounds.min.y + EPSILON
                && point.y < surface - EPSILON
                && bounds.contains_footprint(point, PLAYER_RADIUS)
        };
        self.solids
            .iter()
            .any(|solid| within(solid.bounds, solid.bounds.max.y))
            || self
                .ramps
                .iter()
                .any(|ramp| within(ramp.bounds, ramp.height_at(point)))
    }

    pub(crate) fn surfaces(&self, point: Vec3) -> impl Iterator<Item = (f32, f32)> + '_ {
        self.solids
            .iter()
            .filter(move |solid| solid.bounds.contains_footprint(point, PLAYER_RADIUS))
            .map(|solid| (solid.bounds.min.y, solid.bounds.max.y))
            .chain(
                self.ramps
                    .iter()
                    .filter(move |ramp| ramp.bounds.contains_footprint(point, PLAYER_RADIUS))
                    .map(move |ramp| (ramp.bounds.min.y, ramp.height_at(point))),
            )
    }

    pub(crate) fn impact(&self, origin: Vec3, direction: Vec3, distance: f32) -> crate::Impact {
        let limit = distance + 0.001;
        let material = self
            .solids
            .iter()
            .find(|s| s.bounds.ray(origin, direction, limit).is_some())
            .map(|s| s.material)
            .or_else(|| {
                self.ramps
                    .iter()
                    .find(|r| r.ray(origin, direction, limit).is_some())
                    .map(|r| r.material)
            })
            .unwrap_or(if (origin.y + direction.y * distance).abs() < 0.01 {
                self.floor_material()
            } else {
                Material::Concrete
            });
        match material {
            Material::Timber => crate::Impact::Wood,
            Material::Steel
            | Material::Grate
            | Material::Copper
            | Material::Amber
            | Material::Aqua => crate::Impact::Metal,
            _ => crate::Impact::Stone,
        }
    }

    pub fn cast(&self, origin: Vec3, direction: Vec3, limit: f32) -> f32 {
        let from_bounds = |start: f32, delta: f32, min: f32, max: f32| {
            if delta > 1e-6 {
                (max - start) / delta
            } else if delta < -1e-6 {
                (min - start) / delta
            } else {
                limit
            }
        };
        let mut closest = itertools(origin, direction, self.bounds)
            .into_iter()
            .map(|(start, delta, min, max)| from_bounds(start, delta, min, max))
            .fold(limit, f32::min)
            .max(0.0);
        for solid in &self.solids {
            if let Some(distance) = solid.bounds.ray(origin, direction, closest) {
                closest = distance;
            }
        }
        for ramp in &self.ramps {
            if let Some(distance) = ramp.ray(origin, direction, closest) {
                closest = distance;
            }
        }
        closest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_version_and_checksum() {
        let arena = Arena::bundled();
        assert_eq!(arena.fingerprint().len(), 64);
        let changed = Arena::parse(&format!("{BUNDLED_MAP}\n# changed")).unwrap();
        assert_ne!(arena.fingerprint(), changed.fingerprint());
        assert!(Arena::parse(&BUNDLED_MAP.replacen("version = 1", "version = 6", 1)).is_err());
    }

    #[test]
    fn furnace_visual_resources_and_elevated_spawns_are_validated() {
        let arena = Arena::furnace_quay();
        assert!(arena.signs().len() >= 10 && arena.pipes().len() >= 10);
        assert!(arena.skirmish_spawns().iter().any(|spawn| spawn.y > 2.0));
        for invalid in [
            FURNACE_QUAY.replacen("[12.5, 3.1, 0.0]", "[12.5, 5.0, 0.0]", 1),
            FURNACE_QUAY.replacen("text = \"FURNACE 03\"", "text = \"INVALID?\"", 1),
            FURNACE_QUAY.replacen("radius = 0.19", "radius = 0.0", 1),
        ] {
            assert!(Arena::parse(&invalid).is_err());
        }
    }

    #[test]
    fn operation_rejects_unsupported_and_overlapping_sites() {
        for invalid in [
            BREAKWATER_TERMINAL.replace("time_limit_seconds = 300", "time_limit_seconds = 0"),
            BREAKWATER_TERMINAL
                .replace("position = [31.0, 4.2, 0.0]", "position = [31.0, 5.2, 0.0]"),
            BREAKWATER_TERMINAL.replace(
                "position = [31.0, 4.2, 0.0]",
                "position = [-35.0, 0.0, 3.8]",
            ),
        ] {
            assert!(Arena::parse(&invalid).is_err());
        }
        assert!(Arena::bundled().operation().is_none());
    }

    #[test]
    fn casts_against_ramp_surface_and_passes_through_air_above_it() {
        let ramp = Ramp {
            bounds: Bounds {
                min: Vec3::ZERO,
                max: Vec3::new(4.0, 2.0, 2.0),
            },
            rises: RampDirection::PosX,
            material: Material::Slate,
        };
        assert_eq!(ramp.ray(Vec3::new(2.0, 3.0, 1.0), -Vec3::Y, 4.0), Some(2.0));
        assert_eq!(ramp.ray(Vec3::new(-1.0, 1.9, 1.0), Vec3::X, 3.0), None);
    }
}
