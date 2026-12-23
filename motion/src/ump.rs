use super::{MAX_SAMPLES, Scene, pro::*};
use glam::{DQuat as Q, DVec3 as V};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Project {
    robotic_model: String,
    scenes: Vec<Shot>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Shot {
    title: String,
    robotic_model: String,
    camera_pos: Tool,
    key_points: Vec<Key>,
    #[serde(rename = "FIZKeyPoints", default)]
    fiz: Vec<LensKey>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tool {
    x: f64,
    y: f64,
    z: f64,
    a: f64,
    b: f64,
    c: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Key {
    frame_no: u32,
    #[serde(rename = "pathType")]
    path: u8,
    axis: Joint,
    pos: Target,
    aux: Option<Target>,
    aux_axis: Option<Joint>,
    start_frame_percent: f64,
    end_frame_percent: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Joint {
    a1: f64,
    a2: f64,
    a3: f64,
    a4: f64,
    a5: f64,
    a6: f64,
    e1: f64,
}

impl Joint {
    fn axes(&self) -> Axes {
        [
            self.a1, self.a2, self.a3, self.a4, self.a5, self.a6, self.e1,
        ]
    }
}

#[derive(Deserialize)]
struct Target {
    p: Point,
    q: Rotation,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Point {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Rotation {
    x: f64,
    y: f64,
    z: f64,
    w: f64,
}

impl Target {
    fn check(&self, joint: &Joint, scene: &mut Scene) -> Result<Pose, String> {
        let reference = forward(joint.axes());
        let p = V::new(self.p.x, self.p.y, self.p.z) * 0.001;
        let q = Q::from_xyzw(self.q.x, self.q.y, self.q.z, self.q.w);
        let error = p.distance(reference.p) * 1000.;
        if !error.is_finite()
            || error > 0.1
            || !q.is_finite()
            || (q.length() - 1.).abs() > 1e-4
            || q.normalize().angle_between(reference.q) > 0.001
        {
            return Err(format!("工程位姿与 PRO 模型不匹配，位置差 {error:.3} mm"));
        }
        scene.max_key_error_mm = scene.max_key_error_mm.max(error);
        Ok(Pose {
            p,
            q: q.normalize(),
        })
    }
}

#[derive(Deserialize)]
struct LensKey {
    #[serde(rename = "FrameNo")]
    frame: u32,
    #[serde(rename = "FIZValue")]
    value: Lens,
}

#[derive(Deserialize)]
struct Lens {
    #[serde(rename = "Focus")]
    focus: f64,
    #[serde(rename = "IRIS")]
    iris: f64,
    #[serde(rename = "Zoom")]
    zoom: f64,
}

// Preview only: integrate a trapezoidal velocity profile. UMP does not
// contain the vendor's per-tick solution or continuous-corner blending.
fn progress(t: f64, accel: f64, decel: f64) -> f64 {
    let area = 1. - 0.5 * (accel + decel);
    if t < accel {
        t * t / (2. * accel * area)
    } else if t > 1. - decel {
        1. - (1. - t).powi(2) / (2. * decel * area)
    } else {
        (t - accel * 0.5) / area
    }
}

fn preview(shot: Shot) -> Result<Scene, String> {
    let tool = shot.camera_pos;
    if shot.robotic_model != "Pro"
        || [tool.x, tool.y, tool.z, tool.a, tool.b, tool.c] != [-54., 0., 115., 180., 0., 180.]
    {
        return Err("机型或相机标定与当前 PRO 预演配置不一致".into());
    }
    let mut scene = Scene {
        title: shot.title,
        ..Default::default()
    };
    for f in shot.fiz {
        if f.frame > 1_048_574 {
            return Err("FIZ 帧号超出 Blender 范围".into());
        }
        scene
            .fiz
            .push((f.frame, [f.value.focus, f.value.iris, f.value.zoom]));
    }
    let keys = shot.key_points;
    let first = keys.first().ok_or("缺少机械臂关键帧")?;
    scene.fiz.sort_by_key(|k| k.0);
    if scene.fiz.windows(2).any(|w| w[0].0 == w[1].0)
        || scene.fiz.iter().any(|(frame, values)| {
            !(first.frame_no..=keys.last().unwrap().frame_no).contains(frame)
                || values.iter().any(|x| !x.is_finite() || x.abs() > 1e6)
        })
    {
        return Err("FIZ 有重复帧、超出运镜时段或数值无效，请核对原工程".into());
    }
    let mut start = first.pos.check(&first.axis, &mut scene)?;
    let mut last = first.axis.axes();
    scene.push(first.frame_no, last, None)?;
    scene.keys.push((first.frame_no, "IN".into()));
    for pair in keys.windows(2) {
        let (prev, key) = (&pair[0], &pair[1]);
        let end = key.pos.check(&key.axis, &mut scene)?;
        let frames = key.frame_no - prev.frame_no;
        let accel = key.start_frame_percent;
        let decel = key.end_frame_percent;
        if accel < 0. || decel < 0. || accel + decel > 1.000001 {
            return Err("加减速区间无效".into());
        }
        let arc = match key.path {
            0 => None,
            1 => {
                let via = key
                    .aux
                    .as_ref()
                    .ok_or("缺少圆弧辅助点")?
                    .check(key.aux_axis.as_ref().ok_or("缺少辅助轴角")?, &mut scene)?;
                Some(Arc::new(start, via, end)?)
            }
            other => return Err(format!("尚未支持路径类型 {other}")),
        };
        for i in 1..=frames {
            let frame = prev.frame_no + i;
            let t = progress(i as f64 / frames as f64, accel, decel);
            let pose = match &arc {
                Some(curve) => curve.at(start, end, t),
                None => Pose {
                    p: start.p.lerp(end.p, t),
                    q: start.q.slerp(end.q, t),
                },
            };
            let rail = prev.axis.e1 + t * (key.axis.e1 - prev.axis.e1);
            let axes = if i == frames {
                key.axis.axes()
            } else {
                inverse(pose, rail, last).map_err(|e| format!("第 {frame} 帧：{e}"))?
            };
            let check = forward(axes);
            if check.p.distance(pose.p) > 0.0001
                || check.q.angle_between(pose.q) > 0.001
                || (0..6).any(|j| (axes[j] - last[j]).abs() > 90.)
            {
                return Err(format!("第 {frame} 帧逆解不连续或回代失败"));
            }
            scene.push(frame, axes, None)?;
            last = axes;
        }
        let kind = if arc.is_some() { "ARC" } else { "LIN" };
        scene.keys.push((key.frame_no, kind.into()));
        start = end;
    }
    Ok(scene)
}

pub(super) fn parse(text: &str) -> Result<Vec<Scene>, String> {
    let project: Project =
        serde_json::from_str(text).map_err(|e| format!("UMP 内容无法读取：{e}"))?;
    if project.robotic_model != "Pro" || project.scenes.is_empty() || project.scenes.len() > 100 {
        return Err("仅支持含 1–100 个场景的 PRO 工程".into());
    }
    let mut remaining = MAX_SAMPLES;
    project
        .scenes
        .into_iter()
        .map(|s| {
            let title = s.title.clone();
            let keys = &s.key_points;
            if keys.windows(2).any(|k| k[0].frame_no >= k[1].frame_no)
                || keys.last().is_some_and(|k| k.frame_no > 1_048_574)
            {
                return Err(format!("{title} 帧号无效或不递增"));
            }
            if let (Some(a), Some(b)) = (keys.first(), keys.last()) {
                remaining = remaining
                    .checked_sub((b.frame_no - a.frame_no) as usize + 1)
                    .ok_or("工程采样量过大")?;
            }
            preview(s).map_err(|e| format!("{title}：{e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_respects_both_endpoints() {
        for (a, b) in [(0., 0.), (0.5, 0.5), (0.5, 0.01)] {
            assert_eq!(progress(0., a, b), 0.);
            assert_eq!(progress(1., a, b), 1.);
            let samples: Vec<_> = (0..=100).map(|i| progress(i as f64 / 100., a, b)).collect();
            assert!(samples.windows(2).all(|p| p[1] > p[0]));
        }
    }
}
