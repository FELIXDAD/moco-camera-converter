//! Offline PRO geometry, metres. Origin at the rail zero on the A0 mounting plane.
use glam::{DQuat as Q, DVec3 as V};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy)]
pub struct Pose {
    pub p: V,
    pub q: Q,
}

// A1-A6 in degrees, E1 in millimetres. Includes the example projects' camera
// (-54, 0, 115, 180, 0, 180) and the 185 mm flange offset.
pub type Axes = [f64; 7];
const TOOL: V = V::new(0.300, 0., 0.054);

/// Signed distances to the three singular sets of this spherical-wrist model.
/// A1: radial projection of the wrist centre, A3: bend including link offset,
/// A5: wrist bend. A sign change means a branch transition.
pub fn singularity(axes: Axes) -> [f64; 3] {
    let b = axes[1].to_radians();
    let bc = b + axes[2].to_radians();
    let radial = 175. + 1290. * b.cos() + 1035. * bc.cos() + 50. * bc.sin();
    let bend = axes[2] - 0.05_f64.atan2(1.035).to_degrees();
    let clearance = |angle: f64| angle.to_radians().sin().asin().to_degrees();
    [radial, clearance(bend), clearance(axes[4])]
}

pub fn forward(axes: Axes) -> Pose {
    let [a, b, c, d, e, f, _] = axes.map(f64::to_radians);
    let base = Q::from_rotation_z(-a);
    let shoulder = base * Q::from_rotation_y(b);
    let elbow = shoulder * Q::from_rotation_y(c);
    let wrist = elbow * Q::from_rotation_x(-d) * Q::from_rotation_y(e) * Q::from_rotation_x(-f);
    Pose {
        p: V::new(0., axes[6] * 0.001, 0.575)
            + base * V::new(0.175, 0., 0.)
            + shoulder * V::new(1.29, 0., 0.)
            + elbow * V::new(1.035, 0., 0.05)
            + wrist * TOOL,
        q: wrist * Q::from_rotation_y(-FRAC_PI_2),
    }
}

// Solve both shoulder sides, elbow branches and wrist flips. Unwrap each
// candidate around the previous sample so that A6 can travel beyond 180°.
pub fn inverse(pose: Pose, rail: f64, previous: Axes) -> Result<Axes, String> {
    let wrist = pose.q * Q::from_rotation_y(FRAC_PI_2);
    let center = pose.p - wrist * TOOL - V::new(0., rail * 0.001, 0.575);
    let radius = center.x.hypot(center.y);
    let lower = 1.035_f64.hypot(0.05);
    let mut best = None;
    let mut cost = f64::INFINITY;
    for side in [1., -1.] {
        let a = -(center.y * side).atan2(center.x * side);
        let x = radius * side - 0.175;
        let z = -center.z;
        let cos = (x * x + z * z - 1.29_f64.powi(2) - lower * lower) / (2. * 1.29 * lower);
        if cos.abs() > 1. + 1e-9 {
            continue;
        }
        let bend = cos.clamp(-1., 1.).acos();
        for angle in [bend, -bend] {
            let b = z.atan2(x) - (lower * angle.sin()).atan2(1.29 + lower * angle.cos());
            let c = angle + 0.05_f64.atan2(1.035);
            let relative = Q::from_rotation_y(-b - c) * Q::from_rotation_z(a) * wrist;
            let col = relative * V::X;
            let row = relative.conjugate() * V::X;
            let e = col.y.hypot(col.z).atan2(col.x);
            if e.sin().abs() < 1e-9 {
                continue;
            }
            let d = -col.y.atan2(-col.z);
            let f = -row.y.atan2(row.z);
            for raw in [[a, b, c, d, e, f], [a, b, c, d + PI, -e, f + PI]] {
                let mut candidate = previous;
                let mut score = 0.;
                for i in 0..6 {
                    let delta = (raw[i] - previous[i].to_radians() + PI).rem_euclid(TAU) - PI;
                    candidate[i] += delta.to_degrees();
                    score += delta * delta;
                }
                if score < cost {
                    candidate[6] = rail;
                    best = Some(candidate);
                    cost = score;
                }
            }
        }
    }
    best.ok_or_else(|| "目标不可达或腕部奇异，无法预演".into())
}

pub struct Arc {
    center: V,
    normal: V,
    angle: f64,
    via: Pose,
    fraction: f64,
}

impl Arc {
    pub fn new(start: Pose, via: Pose, end: Pose) -> Result<Self, String> {
        let x = via.p - start.p;
        let y = end.p - start.p;
        let n = x.cross(y);
        if n.length() < 1e-10 {
            return Err("圆弧的三点重合或共线".into());
        }
        let center = start.p
            + (x.length_squared() * y.cross(n) + y.length_squared() * n.cross(x))
                / (2. * n.length_squared());
        let normal = n.normalize();
        let u = start.p - center;
        let sweep = |v: V| normal.dot(u.cross(v)).atan2(u.dot(v)).rem_euclid(TAU);
        let angle = sweep(end.p - center);
        let fraction = sweep(via.p - center) / angle;
        if !(0. < fraction && fraction < 1.) {
            return Err("圆弧辅助点无效".into());
        }
        Ok(Self {
            center,
            normal,
            angle,
            via,
            fraction,
        })
    }

    pub fn at(&self, start: Pose, end: Pose, t: f64) -> Pose {
        let rotation = Q::from_axis_angle(self.normal, self.angle * t);
        let f = self.fraction;
        Pose {
            p: self.center + rotation * (start.p - self.center),
            q: if t <= f {
                start.q.slerp(self.via.q, t / f)
            } else {
                self.via.q.slerp(end.q, (t - f) / (1. - f))
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_zero() {
        let pose = forward([0., -90., 90., 0., 0., 0., 1000.]);
        assert!(pose.p.distance(V::new(1.51, 1., 1.969)) < 1e-12);
    }

    #[test]
    fn solve_both_wrist_branches_and_preserve_turns() {
        for bend in [-70., 80.] {
            let axes = [48., -54., 89., -75., bend, -285., 1234.];
            let mut seed = axes;
            seed[0] += 3.;
            let solution = inverse(forward(axes), axes[6], seed).unwrap();
            assert!(axes.iter().zip(solution).all(|(a, b)| (a - b).abs() < 1e-8));
        }
    }

    #[test]
    fn major_arc_visits_via() {
        let at = |p| Pose { p, q: Q::IDENTITY };
        let (start, via, end) = (at(V::X), at(-V::X), at(-V::Y));
        let arc = Arc::new(start, via, end).unwrap();
        assert!(arc.at(start, end, 2. / 3.).p.distance(via.p) < 1e-10);
        assert!(Arc::new(start, start, end).is_err());
    }
}
