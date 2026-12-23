//! Offline review of a single 25 fps camera take. No controller or I/O interface.
use crate::{PRO_MAX, PRO_MIN, emily, pro::*};
use glam::{DMat3, DQuat, DVec3 as V};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt::Write};
mod lens;
pub use lens::Motor;

/// Checks a FIZ block alone with the rules a complete profile applies to it.
pub fn validate_fiz(channels: &[Option<Motor>; 3]) -> Result<(), String> {
    lens::validate(channels)
}

const SUB: usize = 4;
const LABELS: [&str; 9] = ["A1", "A2", "A3", "A4", "A5", "A6", "E1", "TCP", "姿态"];
const SINGULAR: [&str; 3] = ["A1 肩部 (mm)", "A3 肘部 (°)", "A5 腕部 (°)"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub name: String,
    pub first: u32,
    pub fps: f64,
    pub seed: Option<Axes>,
    // Object distance in m, f-stop, focal length in mm, raw Focus/Iris/Zoom,
    // E2..E6 and digital. A missing channel is not a zero command.
    pub lens: Vec<[Option<f64>; 12]>,
    // Camera centre (m), world right/up/back, E1 (mm) when a rig exists.
    pub frames: Vec<[f64; 13]>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub reviewer: String,
    pub collision_review_id: String,
    pub sha256: String,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema: String,
    pub machine_id: String,
    pub controller_id: String,
    pub calibration_id: String,
    pub payload_kg: f64,
    pub mount_mm_deg: [f64; 6],
    pub coordinates: String,
    pub aux_mode: String,
    pub ae_sensor_mm: f64,
    pub fiz: [Option<Motor>; 3],
    pub sample_hz: u32,
    pub gear_nominal_vel: f64,
    pub start: Axes,
    pub end: Axes,
    pub min: Axes,
    pub max: Axes,
    pub margin: Axes,
    pub singular_clearance: [f64; 3],
    // A1..A6 in degrees, E1 and TCP in mm, orientation in degrees.
    pub velocity: [f64; 9],
    pub acceleration: [f64; 9],
    pub jerk: [f64; 9],
    pub max_chord_error_mm_deg: [f64; 2],
    pub approval: Option<Approval>,
}

impl Profile {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != "moco-pro-review-v1"
            || self.sample_hz != 25
            || self.gear_nominal_vel != 1.
            || self.mount_mm_deg != [-54., 0., 115., 180., 0., 180.]
            || self.coordinates != "PRO_A0_E1_PLUS_Y_AE_1000"
            || self.aux_mode != "UNMAPPED_AND_DO_CONFIRMED_INACTIVE_ZERO"
            || !(1.0..=200.).contains(&self.ae_sensor_mm)
            || !(0. < self.payload_kg && self.payload_kg <= 50.)
            || [&self.machine_id, &self.controller_id, &self.calibration_id]
                .iter()
                .any(|s| s.trim().is_empty())
        {
            return Err(
                "需要匹配 PRO、标定、负载、25 Hz 和已确认停用的未映射外轴 / 数字输出配置".into(),
            );
        }
        for i in 0..7 {
            let lo = self.min[i] + self.margin[i];
            let hi = self.max[i] - self.margin[i];
            if !(self.min[i] >= PRO_MIN[i]
                && self.max[i] <= PRO_MAX[i]
                && self.margin[i] > 0.
                && lo < hi
                && (lo..=hi).contains(&self.start[i])
                && (lo..=hi).contains(&self.end[i]))
            {
                return Err(format!(
                    "{} 的软限位、余量或首尾值无效；配置不能放宽 PRO 历史范围",
                    LABELS[i]
                ));
            }
        }
        if self
            .velocity
            .iter()
            .chain(&self.acceleration)
            .chain(&self.jerk)
            .chain(&self.singular_clearance)
            .chain(&self.max_chord_error_mm_deg)
            .any(|x| !x.is_finite() || *x <= 0.)
        {
            return Err("速度、加速度、加加速度、奇异点余量和轨迹误差限值必须完整且为正".into());
        }
        lens::validate(&self.fiz)
    }
}

#[derive(Default)]
pub struct Review {
    pub rows: Vec<Axes>,
    pub motors: Vec<[f64; 5]>,
    lens_summary: String,
    issues: BTreeMap<String, String>,
    peaks: [[(f64, usize); 9]; 3],
    closest: [(f64, usize); 3],
    chord: [f64; 2],
    pub rail_source: String,
    first: u32,
}

fn camera(row: &[f64; 13]) -> Result<Pose, String> {
    if !row.iter().all(|x| x.is_finite()) {
        return Err("相机含非有限数值".into());
    }
    let mat = DMat3::from_cols(
        V::from_slice(&row[3..6]),
        V::from_slice(&row[6..9]),
        V::from_slice(&row[9..12]),
    );
    if !(mat.transpose() * mat).abs_diff_eq(DMat3::IDENTITY, 1e-5) || mat.determinant() <= 0. {
        return Err("相机不是正交刚体变换，请检查缩放、镜像和剪切".into());
    }
    let basis = DMat3::from_cols(-V::Y, V::Z, -V::X);
    Ok(Pose {
        p: V::from_slice(&row[..3]),
        q: DQuat::from_mat3(&(mat * basis.transpose())).normalize(),
    })
}

fn interpolate(a: Axes, b: Axes, t: f64) -> Axes {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn difference(a: Pose, b: Pose) -> [f64; 2] {
    [
        a.p.distance(b.p) * 1000.,
        a.q.angle_between(b.q).to_degrees(),
    ]
}

impl Review {
    fn issue(&mut self, key: &str, i: usize, description: impl Into<String>) {
        self.issues.entry(key.into()).or_insert_with(|| {
            format!(
                "源帧 {:.2}：{}",
                self.first as f64 + i as f64 / SUB as f64,
                description.into()
            )
        });
    }
    pub fn blocked(&self) -> bool {
        !self.issues.is_empty()
    }
    pub fn problems(&self) -> impl Iterator<Item = &str> {
        self.issues.values().map(String::as_str)
    }
    /// The figures of `report` as data, for display only. Frames are source frames.
    pub fn figures(&self) -> serde_json::Value {
        let frame = |i: usize| self.first as f64 + i as f64 / SUB as f64;
        let peaks: Vec<_> = LABELS
            .iter()
            .enumerate()
            .map(|(j, name)| {
                let values: Vec<_> = self.peaks.iter().map(|p| (p[j].0, frame(p[j].1))).collect();
                let unit = if j == 6 || j == 7 { "mm" } else { "°" };
                serde_json::json!({"axis": name, "unit": unit, "values": values})
            })
            .collect();
        let singular: Vec<_> = SINGULAR
            .iter()
            .zip(self.closest)
            .map(|(name, (v, i))| serde_json::json!({"name": name, "value": v, "frame": frame(i)}))
            .collect();
        serde_json::json!({"solved": !self.rows.is_empty(), "peaks": peaks, "singular": singular,
            "chord_mm_deg": self.chord, "lens": self.lens_summary})
    }
    pub fn report(&self) -> String {
        let mut out = format!(
            "地轨来源：{}；已求解 {} 个整帧。\n",
            self.rail_source,
            self.rows.len()
        );
        for msg in self.problems() {
            writeln!(out, "阻止导出 · {msg}").unwrap();
        }
        if self.rows.is_empty() {
            return out;
        }
        out.push_str("\n峰值（括号内为源帧；角度 °、长度 mm、时间 s）。\n");
        out.push_str("轴 / 速度 / 加速度 / 加加速度\n");
        for (j, name) in LABELS.iter().enumerate() {
            write!(out, "{name}").unwrap();
            for peaks in self.peaks {
                let (v, i) = peaks[j];
                write!(
                    out,
                    "  /  {v:.5} ({:.2})",
                    self.first as f64 + i as f64 / SUB as f64
                )
                .unwrap();
            }
            out.push('\n');
        }
        for (name, (v, i)) in SINGULAR.iter().zip(self.closest) {
            writeln!(
                out,
                "{name} 最小采样距离 {v:.6}，源帧 {:.2}",
                self.first as f64 + i as f64 / SUB as f64
            )
            .unwrap();
        }
        writeln!(
            out,
            "相机与整帧轴值线性插值的最大采样差：{:.6} mm / {:.6}°",
            self.chord[0], self.chord[1]
        )
        .unwrap();
        out.push_str(&self.lens_summary);
        out
    }
    fn geometry(&mut self, i: usize, a: Axes, prev: Option<Axes>, p: Option<&Profile>) {
        for j in 0..7 {
            let (lo, hi) = p.map_or((PRO_MIN[j], PRO_MAX[j]), |p| {
                (p.min[j] + p.margin[j], p.max[j] - p.margin[j])
            });
            if !(lo..=hi).contains(&a[j]) {
                self.issue(
                    &format!("limit{j}"),
                    i,
                    format!("{} 限位：{:.6} 超出 [{lo}, {hi}]", LABELS[j], a[j]),
                );
            }
            if j < 6 && prev.is_some_and(|b| (a[j] - b[j]).abs() >= 90.) {
                self.issue(
                    &format!("jump{j}"),
                    i,
                    format!("{} 轴角突跳或逆解换支", LABELS[j]),
                );
            }
        }
        // Without a site limit, flag only numerical singularities and branch flips.
        // An unconfigured analysis can never release a path.
        let thresholds = p.map_or([1e-5; 3], |p| p.singular_clearance);
        let distances = singularity(a);
        let previous = prev.map(singularity);
        for j in 0..3 {
            let d = distances[j];
            if d.abs() < self.closest[j].0 {
                self.closest[j] = (d.abs(), i);
            }
            if d.abs() <= thresholds[j] || previous.is_some_and(|b| b[j] * d <= 0.) {
                self.issue(
                    &format!("singular{j}"),
                    i,
                    format!(
                        "{} 奇异区或换支，距离 {:.6}，阈值 {}",
                        SINGULAR[j],
                        d.abs(),
                        thresholds[j]
                    ),
                );
            }
        }
        // Bound the unsampled radial change on the straight joint segment using
        // |d cos|, |d sin| <= |d theta| and the distance to the nearer endpoint.
        if let Some(b) = prev {
            let db = (b[1] - a[1]).to_radians();
            let dbc = db + (b[2] - a[2]).to_radians();
            let bound = (1290. * db.abs() + 1035_f64.hypot(50.) * dbc.abs()) * 0.5;
            if distances[0].abs().min(singularity(b)[0].abs()) <= thresholds[0] + bound {
                self.issue("shoulder_span", i, "A1 肩部帧间奇异余量不足");
            }
        }
    }

    fn dynamics(&mut self, path: &[Axes], step: usize, p: Option<&Profile>) {
        // Channel 0..6: signed axis derivatives. Two 3-vectors for TCP position
        // and spatial angular velocity avoid Euler wrap and scalar-speed errors.
        let hz = 25. * SUB as f64 / step as f64;
        let mut last = path[0];
        let mut pose = forward(last);
        let mut old_v = [0.; 13];
        let mut old_a = [0.; 13];
        for n in 1..path.len() + 2 {
            let index = n.min(path.len() - 1);
            let a = path[index];
            let next = forward(a);
            let delta = (next.p - pose.p) * 1000.;
            let mut dq = next.q * pose.q.conjugate();
            if dq.w < 0. {
                dq = -dq;
            }
            let r = dq.normalize().to_scaled_axis() * (180. / std::f64::consts::PI);
            let mut v = [0.; 13];
            for j in 0..7 {
                v[j] = (a[j] - last[j]) * hz;
            }
            v[7..10].copy_from_slice(&(delta * hz).to_array());
            v[10..].copy_from_slice(&(r * hz).to_array());
            let acc = std::array::from_fn(|j| (v[j] - old_v[j]) * hz);
            let jerk = std::array::from_fn(|j| (acc[j] - old_a[j]) * hz);
            // The executable samples are 25 Hz. Extra evaluations screen speed
            // and geometry; discontinuous DCC tangents are not controller motion.
            for (k, values) in [v, acc, jerk].iter().enumerate() {
                if step == 1 && k > 0 {
                    break;
                }
                for j in 0..9 {
                    let x = if j < 7 {
                        values[j].abs()
                    } else {
                        V::from_slice(&values[7 + 3 * (j - 7)..]).length()
                    };
                    if x > self.peaks[k][j].0 {
                        self.peaks[k][j] = (x, index * step);
                    }
                    if let Some(p) = p {
                        let limit = [&p.velocity, &p.acceleration, &p.jerk][k][j];
                        if !x.is_finite() || x > limit {
                            self.issue(
                                &format!("dynamic{j}{k}"),
                                index * step,
                                format!(
                                    "{} {} {:.6} 超过 {}",
                                    LABELS[j],
                                    ["速度", "加速度", "加加速度"][k],
                                    x,
                                    limit
                                ),
                            );
                        }
                    }
                }
            }
            old_a = acc;
            old_v = v;
            last = a;
            pose = next;
        }
    }
}

pub fn analyze(
    c: &Capture,
    reference: Option<&str>,
    fixed: Option<f64>,
    profile: Option<&Profile>,
) -> Result<Review, String> {
    let n = c.frames.len();
    if !(1..=19997).contains(&n)
        || !(n - 1).is_multiple_of(SUB)
        || c.first > 1_048_574
        || !c.fps.is_finite()
        || (c.fps - 25.).abs() > 1e-6
    {
        return Err("只支持 25 fps、最多 5000 帧的单镜头；不自动改变时间".into());
    }
    if let Some(p) = profile {
        p.validate()?;
    }
    let mut review = Review {
        first: c.first,
        closest: [(f64::INFINITY, 0); 3],
        ..Default::default()
    };
    if profile.is_none() {
        review.issue(
            "profile",
            0,
            "缺少现场设备参数，速率仅统计峰值，限位仅按历史范围筛查",
        );
    }
    if fixed.is_some() && (reference.is_some() || c.seed.is_some()) {
        return Err("固定 E1 与参考轨迹或场景机械臂冲突".into());
    }
    let count = (n - 1) / SUB + 1;
    let reference = reference
        .map(|s| emily(s.trim_start_matches('\u{feff}'), true))
        .transpose()?;
    let mut last = if let Some(r) = &reference {
        if r.samples.len() != count {
            return Err("参考 EMILY 帧数必须与相机完全一致".into());
        }
        review.rail_source = "参考 EMILY".into();
        r.samples[0].axes
    } else if let Some(seed) = c.seed {
        review.rail_source = "工程内的 E1".into();
        seed
    } else {
        let e = fixed.ok_or(
            "相机无法确定 E1 和关节分支。请选择同镜头的参考 EMILY，或填写固定 E1 (mm) 进行预检",
        )?;
        review.rail_source = format!("固定 E1 = {e} mm");
        profile.map_or([0., -45., 90., 0., 45., 0., e], |p| p.start)
    };
    lens::check(&mut review, c, reference.as_ref(), profile)?;
    if last.iter().any(|x| !x.is_finite() || x.abs() > 1e6) {
        return Err("起始姿态无效".into());
    }
    if let Some(p) = profile {
        last = p.start;
    }
    let mut dense = Vec::with_capacity(n);
    let mut targets = Vec::with_capacity(n);
    for (i, row) in c.frames.iter().enumerate() {
        let j = i / SUB;
        let t = (i % SUB) as f64 / SUB as f64;
        let rail = if let Some(r) = &reference {
            let y = r.samples[j].axes[6];
            let e = y + t * (r.samples[(j + 1).min(count - 1)].axes[6] - y);
            if c.seed.is_some() && i % SUB == 0 && (row[12] - e).abs() > 0.001 {
                review.issue("rail_conflict", i, "工程地轨与参考 E1 不一致");
            }
            e
        } else if c.seed.is_some() {
            row[12]
        } else {
            fixed.unwrap_or(last[6])
        };
        if !rail.is_finite() || rail.abs() > 1e6 {
            return Err("E1 数值无效".into());
        }
        let frame = c.first as f64 + i as f64 / SUB as f64;
        let pose = camera(row).map_err(|e| format!("源帧 {frame:.2}：{e}"))?;
        let axes = inverse(pose, rail, last).map_err(|e| format!("源帧 {frame:.2}：{e}"))?;
        let [mm, deg] = difference(pose, forward(axes));
        if !axes.iter().all(|x| x.is_finite()) || !(mm < 0.001 && deg < 0.0006) {
            return Err(format!("源帧 {frame:.2} 逆解回代失败"));
        }
        review.geometry(i, axes, dense.last().copied(), profile);
        if i % SUB == 0 {
            let rounded = axes.map(|a| (a * 10000.).round() / 10000.);
            review.geometry(i, rounded, review.rows.last().copied(), profile);
            review.rows.push(rounded);
        }
        dense.push(axes);
        targets.push(pose);
        last = axes;
    }
    let rows = std::mem::take(&mut review.rows);
    if count < 6 {
        review.issue("rest", 0, "首尾静止检查至少需要 6 帧");
    } else {
        for (j, side) in [(0, "起点"), (count - 3, "终点")] {
            if rows[j] != rows[j + 1]
                || rows[j] != rows[j + 2]
                || dense[j * SUB..=(j + 2) * SUB]
                    .iter()
                    .any(|a| a.map(|x| (x * 10000.).round() / 10000.) != rows[j])
            {
                review.issue(
                    side,
                    j * SUB,
                    format!("{side}需连续 3 帧静止（含 E1 和帧间采样）"),
                );
            }
        }
    }
    if let Some(p) = profile {
        for (i, required) in [(0, p.start), (count - 1, p.end)] {
            for j in 0..7 {
                if rows[i][j] != required[j] {
                    review.issue(
                        &format!("endpoint{i}{j}"),
                        i * SUB,
                        format!(
                            "{} 首尾值与指定轴位不符：{} / {}",
                            LABELS[j], rows[i][j], required[j]
                        ),
                    );
                }
            }
        }
    }
    let mut linear = Vec::with_capacity(n);
    for (i, pose) in targets.iter().enumerate() {
        let j = i / SUB;
        let a = interpolate(
            rows[j],
            rows[(j + 1).min(count - 1)],
            (i % SUB) as f64 / SUB as f64,
        );
        linear.push(a);
        let err = difference(*pose, forward(a));
        for (k, d) in err.iter().enumerate() {
            review.chord[k] = review.chord[k].max(*d);
            if !d.is_finite() || profile.is_some_and(|p| *d > p.max_chord_error_mm_deg[k]) {
                review.issue(
                    "chord",
                    i,
                    format!("整帧表示误差过大：{:.6} mm / {:.6}°", err[0], err[1]),
                );
            }
        }
    }
    review.dynamics(&dense, 1, profile);
    // Even linear interpolation of joints can produce a curved TCP path.
    review.dynamics(&linear, 1, profile);
    review.dynamics(
        &dense.iter().step_by(SUB).copied().collect::<Vec<_>>(),
        SUB,
        profile,
    );
    review.dynamics(&rows, SUB, profile);
    review.rows = rows;
    Ok(review)
}

#[cfg(test)]
mod tests {
    use super::*;
    const HOME: Axes = [0., -45., 90., 0., 45., 0., 1000.];

    fn frame(a: Axes) -> [f64; 13] {
        let pose = forward(a);
        let basis = DMat3::from_quat(pose.q) * DMat3::from_cols(-V::Y, V::Z, -V::X);
        let mut row = [0.; 13];
        row[..3].copy_from_slice(&pose.p.to_array());
        row[3..12].copy_from_slice(&basis.to_cols_array());
        row[12] = a[6];
        row
    }
    fn take() -> Capture {
        Capture {
            name: "synthetic".into(),
            first: 10,
            fps: 25.,
            seed: Some(HOME),
            frames: vec![frame(HOME); 41],
            lens: vec![[None; 12]; 41],
        }
    }
    // Synthetic test constraints, unrelated to a real robot or lens.
    fn limits() -> Profile {
        Profile {
            schema: "moco-pro-review-v1".into(),
            machine_id: "test".into(),
            controller_id: "test".into(),
            calibration_id: "test".into(),
            payload_kg: 1.,
            mount_mm_deg: [-54., 0., 115., 180., 0., 180.],
            coordinates: "PRO_A0_E1_PLUS_Y_AE_1000".into(),
            aux_mode: "UNMAPPED_AND_DO_CONFIRMED_INACTIVE_ZERO".into(),
            ae_sensor_mm: 36.,
            fiz: [None, None, None],
            sample_hz: 25,
            gear_nominal_vel: 1.,
            start: HOME,
            end: HOME,
            min: PRO_MIN,
            max: PRO_MAX,
            margin: [1.; 7],
            singular_clearance: [1.; 3],
            velocity: [1.; 9],
            acceleration: [2.; 9],
            jerk: [3.; 9],
            max_chord_error_mm_deg: [0.1; 2],
            approval: None,
        }
    }
    #[test]
    fn never_release_without_settings_or_complete_data() {
        let mut c = take();
        assert!(analyze(&c, None, None, None).unwrap().blocked());
        let mut p = limits();
        assert!(!analyze(&c, None, None, Some(&p)).unwrap().blocked());
        p.max[6] = 3000.;
        assert!(p.validate().is_err());
        p = limits();
        p.velocity[1] = 0.;
        assert!(p.validate().is_err());
        c.lens.pop();
        assert!(analyze(&c, None, None, None).is_err());
        c = take();
        c.frames[5][4] = f64::NAN;
        assert!(analyze(&c, None, None, None).is_err());
        c = take();
        c.fps = 24.;
        assert!(analyze(&c, None, None, None).is_err());
    }
    #[test]
    fn singular_zones_and_crossings() {
        let mut r = Review::default();
        let mut a = HOME;
        a[4] = 0.1;
        r.geometry(1, a, None, Some(&limits()));
        a[2] = 0.05_f64.atan2(1.035).to_degrees();
        r.geometry(2, a, None, Some(&limits()));
        a = HOME;
        let mut b = HOME;
        b[1] = -140.;
        r.geometry(3, b, Some(a), Some(&limits()));
        for j in 0..3 {
            assert!(
                r.issues.contains_key(&format!("singular{j}")),
                "{:?}",
                r.issues
            );
        }
        let mut r = Review::default();
        b = HOME;
        b[4] = -45.;
        r.geometry(5, b, Some(a), Some(&limits()));
        assert!(r.issues.contains_key("singular2"));
    }
    #[test]
    fn reject_transient_limits_and_nonzero_stop() {
        let mut c = take();
        let mut a = HOME;
        a[6] = 2600.;
        c.frames[17] = frame(a);
        let r = analyze(&c, None, None, Some(&limits())).unwrap();
        assert!(r.issues.contains_key("limit6") && r.issues.contains_key("chord"));
        assert!(r.issues.contains_key("dynamic60") && r.issues.contains_key("dynamic70"));
        a = HOME;
        a[0] += 0.5;
        c.frames[40] = frame(a);
        let r = analyze(&c, None, None, Some(&limits())).unwrap();
        for name in [
            "终点",
            "dynamic00",
            "dynamic01",
            "dynamic02",
            "dynamic82",
            "endpoint100",
        ] {
            assert!(r.issues.contains_key(name), "{name}: {:?}", r.issues);
        }
    }
    #[test]
    fn three_lens_tracks_calibration_and_rate_checks() {
        let mut c = take();
        for v in &mut c.lens {
            v[..3].copy_from_slice(&[Some(2.), Some(4.), Some(6.)]);
        }
        let mut p = limits();
        p.fiz = std::array::from_fn(|i| {
            let x = (i + 1) as f64 * 2.;
            Some(Motor {
                axis: i + 4,
                source: "native".into(),
                curve: vec![[1., 9.], [9., 1.]],
                min: 0.,
                max: 10.,
                margin: 0.1,
                start: 10. - x,
                end: 10. - x,
                velocity: 1.,
                acceleration: 2.,
                jerk: 3.,
                interpolation_error: 0.01,
            })
        });
        let r = analyze(&c, None, None, Some(&p)).unwrap();
        assert!(!r.blocked(), "{}", r.report());
        assert_eq!(r.motors[0], [0., 0., 8., 6., 4.]);
        c.lens[16][2] = Some(7.);
        let r = analyze(&c, None, None, Some(&p)).unwrap();
        assert!(r.issues.contains_key("motor_rate22"));
        assert!(analyze(&c, None, None, Some(&limits())).unwrap().blocked());
        c.lens[16][2] = Some(10.);
        assert!(analyze(&c, None, None, Some(&p)).is_err());
        p.fiz[0].as_mut().unwrap().axis = 5;
        assert!(p.validate().is_err());
    }
    #[test]
    fn never_consume_unknown_output() {
        let mut c = take();
        for v in &mut c.lens {
            v[11] = Some(0.);
            v[6] = Some(0.);
        }
        c.lens[17][11] = Some(1.);
        c.lens[0][6] = Some(-0.04);
        let r = analyze(&c, None, None, Some(&limits())).unwrap();
        assert!(r.issues.contains_key("aux5") && r.issues.contains_key("aux0"));
        c.lens[2][6] = None;
        assert!(analyze(&c, None, None, Some(&limits())).is_err());
    }
    #[test]
    fn require_explicit_rail_and_exact_endpoints() {
        let mut c = take();
        c.seed = None;
        let mut p = limits();
        assert!(analyze(&c, None, None, Some(&p)).is_err());
        assert!(!analyze(&c, None, Some(1000.), Some(&p)).unwrap().blocked());
        p.end[6] += 0.00001;
        assert!(analyze(&c, None, Some(1000.), Some(&p)).unwrap().blocked());
    }
    #[test]
    fn motor_rest_includes_subframes() {
        let mut c = take();
        let mut p = limits();
        p.fiz[0] = Some(Motor {
            axis: 3,
            source: "motor".into(),
            curve: vec![],
            min: 0.,
            max: 10.,
            margin: 0.1,
            start: 1.,
            end: 1.,
            velocity: 1.,
            acceleration: 1.,
            jerk: 1.,
            interpolation_error: 0.01,
        });
        for v in &mut c.lens {
            v[3] = Some(1.);
        }
        assert!(!analyze(&c, None, None, Some(&p)).unwrap().blocked());
        c.lens[39][3] = Some(1.001);
        let r = analyze(&c, None, None, Some(&p)).unwrap();
        assert!(r.issues.contains_key("motor_start0"));
    }
}
