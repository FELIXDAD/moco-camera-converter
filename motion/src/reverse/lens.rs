use super::{Capture, Profile, Review, SUB};
use crate::Scene;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

const NAMES: [&str; 3] = ["对焦", "光圈", "变焦"];

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Motor {
    pub axis: usize,
    pub source: String,
    pub curve: Vec<[f64; 2]>,
    pub min: f64,
    pub max: f64,
    pub margin: f64,
    pub start: f64,
    pub end: f64,
    pub velocity: f64,
    pub acceleration: f64,
    pub jerk: f64,
    pub interpolation_error: f64,
}

pub(super) fn validate(channels: &[Option<Motor>; 3]) -> Result<(), String> {
    let mut occupied = std::collections::HashSet::new();
    for m in channels.iter().flatten() {
        let range = m.min + m.margin..=m.max - m.margin;
        if !(2..=6).contains(&m.axis)
            || !occupied.insert(m.axis)
            || !matches!(
                m.source.as_str(),
                "native" | "motor" | "external" | "reference"
            )
            || m.min.abs() > 1e6
            || m.max.abs() > 1e6
            || !range.contains(&m.start)
            || !range.contains(&m.end)
            || [
                m.margin,
                m.velocity,
                m.acceleration,
                m.jerk,
                m.interpolation_error,
            ]
            .iter()
            .any(|x| !x.is_finite() || *x <= 0.)
        {
            return Err("FIZ 映射重复或缺少电机范围、余量、起止值及动态约束".into());
        }
        if m.source == "native" {
            let curve = &m.curve;
            if curve.len() < 2
                || curve.iter().any(|[x, y]| {
                    !x.is_finite() || *x <= 0. || !y.is_finite() || *y < m.min || *y > m.max
                })
                || curve.windows(2).any(|w| {
                    w[0][0] >= w[1][0] || (w[1][1] - w[0][1]) * (curve[1][1] - curve[0][1]) <= 0.
                })
            {
                return Err("原生镜头值需要实测的单调标定表，禁止超出电机行程".into());
            }
        } else if !m.curve.is_empty() {
            return Err("原始电机轨道不能再次套用光学标定表".into());
        }
    }
    Ok(())
}

fn map(m: &Motor, x: f64) -> Option<f64> {
    let w = m.curve.windows(2).find(|p| p[0][0] <= x && x <= p[1][0])?;
    Some(w[0][1] + (w[1][1] - w[0][1]) * ((x - w[0][0]) / (w[1][0] - w[0][0])))
}

pub(super) fn check(
    r: &mut Review,
    c: &Capture,
    reference: Option<&Scene>,
    p: Option<&Profile>,
) -> Result<(), String> {
    if c.lens.len() != c.frames.len() || c.lens.iter().flatten().flatten().any(|x| !x.is_finite()) {
        return Err("镜头采样缺失或数值无效".into());
    }
    if c.lens
        .iter()
        .any(|v| (3..12).any(|i| v[i].is_some() != c.lens[0][i].is_some()))
    {
        return Err("FIZ、外轴或数字输出轨道中途缺失".into());
    }
    let n = (c.lens.len() - 1) / SUB + 1;
    r.motors = vec![[0.; 5]; n];
    for j in 0..6 {
        let mapped = p.is_some_and(|p| p.fiz.iter().flatten().any(|m| m.axis == j + 2));
        let nonzero = c
            .lens
            .iter()
            .position(|v| v[6 + j].is_some_and(|x| x != 0.))
            .or_else(|| {
                reference?
                    .samples
                    .iter()
                    .position(|s| s.extra.is_some_and(|a| a[j] != 0.))
                    .map(|i| i * SUB)
            });
        if !mapped && let Some(i) = nonzero {
            let name = if j == 5 {
                "数字输出".into()
            } else {
                format!("E{}", j + 2)
            };
            r.issue(
                &format!("aux{j}"),
                i,
                format!("{name} 非零且用途未确认，禁止清零或重放"),
            );
        }
    }
    for (j, label) in NAMES.iter().enumerate() {
        let native = c.lens.iter().any(|v| v[j] != c.lens[0][j]);
        let custom = c.lens.iter().any(|v| v[3 + j].is_some_and(|x| x != 0.));
        let Some(m) = p.and_then(|p| p.fiz[j].as_ref()) else {
            if native || custom {
                r.issue(
                    &format!("lens{j}"),
                    0,
                    format!("检测到{label}轨道，需要指定 FIZ 通道和标定"),
                );
            }
            continue;
        };
        if native && m.source != "native" {
            r.issue(
                &format!("lens{j}"),
                0,
                format!("{label}有原生动画，不能静默改用其他轨道"),
            );
        }
        let axis = m.axis - 2;
        let scale = if axis < 2 { 1000. } else { 100. };
        let round = |x: f64| (x * scale).round() / scale;
        let mut dense = Vec::new();
        for (i, v) in c.lens.iter().enumerate() {
            let x = match m.source.as_str() {
                "native" => v[j].and_then(|x| map(m, x)),
                "motor" => v[j + 3],
                "external" => v[6 + axis],
                "reference" => reference.and_then(|s| {
                    let k = i / SUB;
                    let a = s.samples[k].extra?[axis];
                    let b = s.samples[(k + 1).min(n - 1)].extra?[axis];
                    Some(a + (b - a) * (i % SUB) as f64 / SUB as f64)
                }),
                _ => None,
            }
            .ok_or_else(|| {
                format!(
                    "源帧 {:.2}：{label}通道缺失或超出标定范围",
                    c.first as f64 + i as f64 / SUB as f64
                )
            })?;
            if !x.is_finite() || x.abs() > 1e6 {
                return Err(format!("{label}电机值无效"));
            }
            if i % SUB == 0 {
                // Match the observed column precision. Check the rounded values again.
                r.motors[i / SUB][axis] = round(x);
            }
            dense.push(x);
        }
        let values: Vec<_> = r.motors.iter().map(|a| a[axis]).collect();
        if n < 6
            || dense[..=2 * SUB].iter().any(|&x| round(x) != m.start)
            || dense[(n - 3) * SUB..].iter().any(|&x| round(x) != m.end)
        {
            r.issue(
                &format!("motor_start{j}"),
                0,
                format!("{label}首尾各需 3 帧静止并匹配指定电机值（含帧间采样）"),
            );
        }
        let mut peaks = [0_f64; 3];
        let exact: Vec<_> = dense.iter().step_by(SUB).copied().collect();
        for (path, step) in [(&dense, 1), (&exact, SUB), (&values, SUB)] {
            let hz = 25. * SUB as f64 / step as f64;
            let (mut prev, mut old_v, mut old_a) = (path[0], 0., 0.);
            for i in 0..path.len() + 2 {
                let index = i.min(path.len() - 1);
                let x = path[index];
                if !(m.min + m.margin..=m.max - m.margin).contains(&x) {
                    r.issue(
                        &format!("motor{j}"),
                        index * step,
                        format!("{label} E{} 超出电机软限位：{x}", m.axis),
                    );
                }
                if step == 1 {
                    let k = index / SUB;
                    let line = values[k]
                        + (values[(k + 1).min(n - 1)] - values[k]) * (index % SUB) as f64
                            / SUB as f64;
                    if (line - x).abs() > m.interpolation_error {
                        r.issue(
                            &format!("motor_error{j}"),
                            index,
                            format!("{label}帧间误差过大"),
                        );
                    }
                }
                let v = (x - prev) * hz;
                let a = (v - old_v) * hz;
                let jerk = (a - old_a) * hz;
                for (k, y) in [v, a, jerk].into_iter().enumerate() {
                    if step == 1 && k > 0 {
                        break;
                    }
                    peaks[k] = peaks[k].max(y.abs());
                    let max = [m.velocity, m.acceleration, m.jerk][k];
                    if y.abs() > max {
                        r.issue(
                            &format!("motor_rate{j}{k}"),
                            index * step,
                            format!(
                                "{label} E{} {} {:.6} 超过 {max}",
                                m.axis,
                                ["速度", "加速度", "加加速度"][k],
                                y.abs()
                            ),
                        );
                    }
                }
                prev = x;
                old_v = v;
                old_a = a;
            }
        }
        writeln!(
            r.lens_summary,
            "{label} → E{}，来源 {}，速度 / 加速度 / 加加速度峰值：{peaks:.6?}",
            m.axis, m.source
        )
        .unwrap();
    }
    Ok(())
}
