use super::{Scene, pro::*};
use glam::{DMat3, DQuat, DVec3 as V};
use serde::Deserialize;
use std::io::Read;

#[derive(Deserialize)]
struct CameraFrame {
    xyz_m: [f64; 3],
    wxyz: [f64; 4],
    e1_mm: f64,
}

#[derive(Deserialize)]
struct Input {
    first: u32,
    fps: u32,
    fps_base: f64,
    seed: Axes,
    frames: Vec<CameraFrame>,
}

pub struct Take {
    pub fps: u32,
    pub fps_base: f64,
    pub scene: Scene,
}

pub fn read(reader: impl Read) -> Result<Take, String> {
    let input: Input = serde_json::from_reader(reader).map_err(|e| e.to_string())?;
    if !(1..=5000).contains(&input.frames.len())
        || input.first > 1_048_574
        || input.fps == 0
        || input.fps_base <= 0.
    {
        return Err("相机范围或帧率无效".into());
    }
    let mut scene = Scene {
        title: "相机预演".into(),
        ..Default::default()
    };
    let mut last = input.seed;
    // Camera local right/up/backward in the project tool frame.
    let basis = DQuat::from_mat3(&DMat3::from_cols(-V::Y, V::Z, -V::X));
    for (i, sample) in input.frames.iter().enumerate() {
        let frame = input.first + i as u32;
        let [w, x, y, z] = sample.wxyz;
        let q = DQuat::from_xyzw(x, y, z, w);
        if (q.length() - 1.).abs() > 1e-4 {
            return Err(format!("第 {frame} 帧相机旋转无效"));
        }
        let pose = Pose {
            p: sample.xyz_m.into(),
            q: q.normalize() * basis.conjugate(),
        };
        let solution =
            inverse(pose, sample.e1_mm, last).map_err(|e| format!("第 {frame} 帧：{e}"))?;
        let check = forward(solution);
        if check.p.distance(pose.p) > 1e-6
            || check.q.angle_between(pose.q) > 1e-5
            || (i > 0 && (0..6).any(|j| (solution[j] - last[j]).abs() > 90.))
        {
            return Err(format!("第 {frame} 帧逆解不连续或回代失败"));
        }
        scene.push(frame, solution, None)?;
        last = solution;
    }
    scene.keys.push((input.first, "IN".into()));
    scene
        .keys
        .push((scene.samples.last().unwrap().frame, "OUT".into()));
    Ok(Take {
        fps: input.fps,
        fps_base: input.fps_base,
        scene,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn unreachable_frame_is_reported() {
        let data = br#"{"first":12,"fps":24,"fps_base":1.001,"seed":[0,0,0,0,0,0,0],
             "frames":[{"xyz_m":[10,0,0],"wxyz":[1,0,0,0],"e1_mm":0}]}"#;
        assert!(super::read(&data[..]).err().unwrap().contains("12"));
    }
}
