//! Shared mesh anchors and oriented damage volumes. Movement keeps its own hull.
use crate::{Arena, CROUCH_HEIGHT, STAND_HEIGHT, VisiblePlayer};
use glam::{Quat, Vec3, vec3};

#[derive(Clone, Copy)]
pub struct HitZone {
    pub center: Vec3,
    pub radii: Vec3,
    pub rotation: Quat,
    pub critical: bool,
}

impl HitZone {
    pub fn ray(self, origin: Vec3, direction: Vec3) -> Option<f32> {
        let inverse = self.rotation.conjugate();
        let p = (inverse * (origin - self.center)) / self.radii;
        let d = (inverse * direction) / self.radii;
        // Closest approach avoids subtracting two large squared ranges at long distance.
        let t = -p.dot(d) / d.length_squared();
        let chord = 1.0 - (p + d * t).length_squared();
        if chord < 0.0 {
            return None;
        }
        let half = (chord / d.length_squared()).sqrt();
        (t + half >= 0.0).then_some((t - half).max(0.0))
    }
}

#[derive(Clone, Copy)]
pub struct BodyPose {
    pub player: VisiblePlayer,
    pub rotation: Quat,
    stride: Vec3,
    lift: f32,
    pub lean: f32,
    feet: [f32; 2],
}

impl BodyPose {
    pub fn new(arena: &Arena, player: VisiblePlayer) -> Self {
        let rotation = Quat::from_rotation_y(-player.yaw);
        let velocity = rotation.conjugate() * player.velocity.with_y(0.);
        let effort = (velocity.length() / 4.).min(1.) * f32::from(player.grounded);
        let mut pose = Self {
            player,
            rotation,
            stride: velocity.normalize_or_zero() * player.phase.sin() * effort * 0.24,
            lift: player.phase.cos() * effort * 0.105,
            lean: effort * 0.10 - player.flinch * 0.06,
            feet: [0.; 2],
        };
        if player.grounded {
            for side in [-1., 1.] {
                let foot = pose.transform(pose.leg(side)[2]).with_y(player.position.y);
                let drop = arena.cast(foot + Vec3::Y * 0.29, -Vec3::Y, 0.65);
                if (0.02..0.64).contains(&drop) {
                    pose.feet[usize::from(side > 0.)] =
                        (0.29 - drop) * if player.crouching { 2.77 } else { 1. };
                }
            }
        }
        pose
    }

    pub fn transform(&self, mut point: Vec3) -> Vec3 {
        point.z -= self.lean * (point.y - 0.87).max(0.);
        if self.player.crouching {
            let waist = 0.86;
            point.y = if point.y < waist {
                point.y * 0.31 / waist
            } else {
                0.31 + (point.y - waist) * (CROUCH_HEIGHT - 0.31) / (STAND_HEIGHT - waist)
            };
            point.z -= 0.09 * (point.y / CROUCH_HEIGHT);
        }
        self.player.position + self.rotation * point
    }

    pub fn weapon_point(&self, p: Vec3) -> Vec3 {
        let pivot = vec3(0., 1.28, -0.10);
        let reload = (self.player.reload * std::f32::consts::PI).sin();
        pivot
            + Quat::from_rotation_x(self.player.pitch + self.player.kick * 0.12 - reload * 0.6)
                * (p - pivot)
            + Vec3::Z * self.player.kick * 0.045
    }

    pub fn arm(&self, side: f32) -> [Vec3; 3] {
        [
            vec3(side * 0.242, 1.34, -0.004),
            vec3(
                side * 0.257,
                1.126 + self.player.pitch.sin() * 0.1,
                -0.153 - side * self.stride.z * 0.2,
            ),
            self.weapon_point(vec3(side * 0.095 + 0.06, 1.214, -0.345 - side * 0.07)),
        ]
    }

    pub fn leg(&self, side: f32) -> [Vec3; 3] {
        // Limit hip adduction during a lateral shuffle so the feet never cross.
        let step = self.stride.with_x(self.stride.x.max(-0.065)) * side;
        let rise = self.feet[usize::from(side > 0.)] + (side * self.lift).max(0.);
        [
            vec3(side * 0.114, 0.906, 0.012),
            vec3(
                side * 0.124,
                0.466 + rise * 0.45,
                if self.player.crouching { -0.20 } else { -0.032 },
            ) + step * 0.45,
            vec3(side * 0.131, 0.103 + rise, 0.) + step,
        ]
    }

    pub fn zones(&self) -> [HitZone; 15] {
        let zone = |center: Vec3, mut radii: Vec3, critical| {
            if self.player.crouching {
                radii.y *= 0.88;
            }
            HitZone {
                center: self.transform(center),
                radii,
                rotation: self.rotation,
                critical,
            }
        };
        let limb = |a, b, r| {
            let a = self.transform(a);
            let b = self.transform(b);
            HitZone {
                center: (a + b) * 0.5,
                radii: vec3(r, a.distance(b) * 0.5 + r * 0.6, r),
                rotation: Quat::from_rotation_arc(Vec3::Y, (b - a).normalize()),
                critical: false,
            }
        };
        let side = |s| {
            let [shoulder, elbow, hand] = self.arm(s);
            let [hip, knee, foot] = self.leg(s);
            [
                zone(shoulder, vec3(0.096, 0.095, 0.09), false),
                limb(shoulder, elbow, 0.076),
                limb(elbow, hand, 0.059),
                limb(hip, knee, 0.101),
                limb(knee, foot, 0.073),
                zone(
                    foot - vec3(0., 0.025, 0.045),
                    vec3(0.079, 0.075, 0.125),
                    false,
                ),
            ]
        };
        let [a, b, c, d, e, f] = side(-1.);
        let [g, h, i, j, k, l] = side(1.);
        [
            zone(vec3(0., 1.615, -0.015), vec3(0.144, 0.167, 0.166), true),
            zone(vec3(0., 1.205, 0.), vec3(0.242, 0.32, 0.224), false),
            zone(vec3(0., 0.936, 0.015), vec3(0.218, 0.182, 0.161), false),
            a,
            b,
            c,
            d,
            e,
            f,
            g,
            h,
            i,
            j,
            k,
            l,
        ]
    }

    pub fn samples(&self) -> [Vec3; 7] {
        [
            vec3(0., 1.24, 0.),
            vec3(0., 1.64, 0.),
            self.arm(-1.)[0],
            self.arm(1.)[0],
            vec3(0., 0.93, 0.),
            self.leg(-1.)[1],
            self.leg(1.)[1],
        ]
        .map(|p| self.transform(p))
    }

    pub fn hit(&self, origin: Vec3, direction: Vec3, limit: f32) -> Option<(f32, bool)> {
        self.zones()
            .into_iter()
            .filter_map(|zone| {
                zone.ray(origin, direction)
                    .filter(|&at| at < limit)
                    .map(|at| (at, zone.critical))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
}
