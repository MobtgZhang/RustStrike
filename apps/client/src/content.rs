use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec3};
use ruststrike_gameplay::{Arena, Bounds};
use serde::Deserialize;

use crate::{scene, vulkan::Vertex};

const BUNDLED: &str = include_str!("../../../assets/art/landmarks.toml");
const MAX_BYTES: usize = 128 * 1024;
const MAX_VERTICES: usize = 80_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    version: u16,
    provenance: Provenance,
    materials: BTreeMap<String, Finish>,
    models: BTreeMap<String, Model>,
    arenas: BTreeMap<String, Vec<Placement>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    credit: String,
    license: String,
    origin: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    tint: [u8; 3],
    #[serde(default)]
    pixels: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    parts: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    center: Vec3,
    size: Vec3,
    material: String,
    #[serde(default)]
    swing_degrees: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    model: String,
    pub label: String,
    pub position: Vec3,
    pub view_offset: Vec3,
    #[serde(default)]
    yaw_degrees: f32,
    #[serde(default = "unit_scale")]
    scale: f32,
}

fn unit_scale() -> f32 {
    1.0
}

impl Catalog {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Self::parse(BUNDLED).context("bundled landmark catalog");
        };
        let mut source = String::new();
        File::open(path)
            .with_context(|| format!("open content {}", path.display()))?
            .take(MAX_BYTES as u64 + 1)
            .read_to_string(&mut source)
            .with_context(|| format!("read content {}", path.display()))?;
        Self::parse(&source).with_context(|| format!("validate content {}", path.display()))
    }

    fn parse(source: &str) -> Result<Self> {
        ensure!(source.len() <= MAX_BYTES, "catalog exceeds 128 KiB");
        let catalog: Self = toml::from_str(source)?;
        ensure!(
            catalog.version == 1,
            "unsupported content version {}",
            catalog.version
        );
        for field in [
            &catalog.provenance.credit,
            &catalog.provenance.license,
            &catalog.provenance.origin,
        ] {
            ensure!(
                !field.trim().is_empty() && field.len() <= 240,
                "missing or oversized provenance field"
            );
        }
        ensure!(
            catalog.materials.len() <= 64
                && catalog.models.len() <= 64
                && catalog.arenas.len() <= 32,
            "catalog entry limit exceeded"
        );
        for (id, material) in &catalog.materials {
            ensure!(valid_id(id), "invalid material identity {id}");
            let width = material.pixels.first().map_or(0, String::len);
            ensure!(
                material.pixels.is_empty()
                    || ((1..=16).contains(&width)
                        && material.pixels.len() <= 16
                        && material.pixels.iter().all(|row| row.len() == width
                            && row.bytes().all(|pixel| pixel.is_ascii_digit()))),
                "invalid grayscale pixel texture for material {id}"
            );
        }
        for (id, model) in &catalog.models {
            ensure!(
                valid_id(id) && (1..=48).contains(&model.parts.len()),
                "invalid model {id}"
            );
            for (index, part) in model.parts.iter().enumerate() {
                ensure!(
                    catalog.materials.contains_key(&part.material)
                        && part.center.is_finite()
                        && part.center.abs().max_element() <= 12.0
                        && part.size.is_finite()
                        && part.size.min_element() >= 0.015
                        && part.size.max_element() <= 16.0
                        && part.swing_degrees.is_finite()
                        && part.swing_degrees.abs() <= 90.0,
                    "invalid part {index} in model {id}"
                );
            }
        }
        for (fingerprint, placements) in &catalog.arenas {
            ensure!(
                fingerprint.len() == 64
                    && fingerprint
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
                "invalid arena fingerprint {fingerprint}"
            );
            ensure!(
                placements.len() <= 64,
                "too many landmarks for {fingerprint}"
            );
            let mut budget = 0;
            for placement in placements {
                let model = catalog
                    .models
                    .get(&placement.model)
                    .with_context(|| format!("unknown model {}", placement.model))?;
                ensure!(
                    placement.position.is_finite()
                        && placement.view_offset.is_finite()
                        && (1.0..=45.0).contains(&placement.view_offset.length())
                        && placement.view_offset.with_y(0.0).length() >= 0.1
                        && placement.yaw_degrees.is_finite()
                        && placement.yaw_degrees.abs() <= 360.0
                        && (0.25..=4.0).contains(&placement.scale)
                        && (1..=36).contains(&placement.label.len())
                        && placement
                            .label
                            .bytes()
                            .all(|byte| byte.is_ascii_graphic() || byte == b' '),
                    "invalid landmark {}",
                    placement.label
                );
                for part in &model.parts {
                    let pixels = &catalog.materials[&part.material].pixels;
                    budget += 36 + pixels.iter().map(String::len).sum::<usize>() * 6;
                }
                ensure!(
                    budget <= MAX_VERTICES,
                    "landmark vertex budget exceeded for {fingerprint}"
                );
            }
        }
        Ok(catalog)
    }

    pub fn placements(&self, arena: &Arena) -> Result<&[Placement]> {
        let Some(placements) = self.arenas.get(&arena.fingerprint()) else {
            return Ok(&[]);
        };
        let bounds = arena.bounds();
        for placement in placements {
            let rotation = Quat::from_rotation_y(placement.yaw_degrees.to_radians());
            for part in &self.models[&placement.model].parts {
                let center = placement.position + rotation * (part.center * placement.scale);
                let half = part.size * (0.5 * placement.scale);
                let extent = if part.swing_degrees == 0.0 {
                    (rotation * Vec3::X).abs() * half.x
                        + Vec3::Y * half.y
                        + (rotation * Vec3::Z).abs() * half.z
                } else {
                    Vec3::new(half.x.hypot(half.z), half.y, half.x.hypot(half.z))
                };
                ensure!(
                    (center - extent)
                        .cmpge(bounds.min - Vec3::splat(0.001))
                        .all()
                        && (center + extent)
                            .cmple(bounds.max + Vec3::splat(0.001))
                            .all(),
                    "landmark {} exceeds {} bounds",
                    placement.label,
                    arena.name()
                );
            }
        }
        Ok(placements)
    }

    pub fn append(
        &self,
        mesh: &mut Vec<Vertex>,
        placements: &[Placement],
        animated: bool,
        phase: f32,
    ) {
        for placement in placements {
            let rotation = Quat::from_rotation_y(placement.yaw_degrees.to_radians());
            for part in &self.models[&placement.model].parts {
                if (part.swing_degrees != 0.0) != animated {
                    continue;
                }
                let local_rotation =
                    Quat::from_rotation_y(phase.sin() * part.swing_degrees.to_radians());
                let half = part.size * 0.5;
                let points = scene::corners(Bounds {
                    min: -half,
                    max: half,
                })
                .map(|point| {
                    placement.position
                        + rotation * ((part.center + local_rotation * point) * placement.scale)
                });
                let material = &self.materials[&part.material];
                let tint = material.tint.map(|channel| f32::from(channel) / 255.0);
                scene::faceted(mesh, points, tint);
                if !material.pixels.is_empty() {
                    let front = [7, 6, 2, 3]
                        .map(|index| points[index] + rotation * local_rotation * Vec3::Z * 0.002);
                    textured_face(mesh, front, material, tint);
                }
            }
        }
    }
}

fn textured_face(mesh: &mut Vec<Vertex>, face: [Vec3; 4], material: &Finish, tint: [f32; 3]) {
    let rows = material.pixels.len() as f32;
    let columns = material.pixels[0].len() as f32;
    let point = |column: usize, row: usize| {
        face[0]
            + (face[1] - face[0]) * (column as f32 / columns)
            + (face[3] - face[0]) * (row as f32 / rows)
    };
    for (row, line) in material.pixels.iter().enumerate() {
        for (column, pixel) in line.bytes().enumerate() {
            let brightness = 0.18 + f32::from(pixel - b'0') * 0.09;
            scene::quad(
                mesh,
                [
                    point(column, row),
                    point(column + 1, row),
                    point(column + 1, row + 1),
                    point(column, row + 1),
                ],
                scene::shade(tint, brightness),
            );
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_landmarks_build_on_two_arenas_and_animation_moves() -> Result<()> {
        let catalog = Catalog::load(None)?;
        for (arena, count) in [
            (Arena::breakwater_terminal(), 5),
            (Arena::furnace_quay(), 3),
        ] {
            let placements = catalog.placements(&arena)?;
            assert_eq!(placements.len(), count);
            let mut fixed = Vec::new();
            catalog.append(&mut fixed, placements, false, 0.0);
            assert!(fixed.len() > count * 36);
            let mut first = Vec::new();
            let mut second = Vec::new();
            catalog.append(&mut first, placements, true, 0.0);
            catalog.append(&mut second, placements, true, 1.0);
            assert_eq!(first.len(), second.len());
            assert!(
                first
                    .iter()
                    .zip(second)
                    .any(|(before, after)| before.position != after.position)
            );
        }
        assert!(catalog.placements(&Arena::bundled())?.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_bad_versions_references_and_texture_rows() {
        for source in [
            BUNDLED.replacen("version = 1", "version = 2", 1),
            BUNDLED.replacen("material = \"cobalt\"", "material = \"unknown\"", 1),
            BUNDLED.replacen("01999910", "01X99910", 1),
        ] {
            assert!(Catalog::parse(&source).is_err());
        }
    }
}
