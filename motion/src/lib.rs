//! File-to-JSON preview converter. No network or motion output.
mod camera;
pub mod pro;
pub mod reverse;
mod ump;

use pro::{Axes, forward};
use serde::Serialize;
use std::{env, fs, io};

const FPS: f64 = 25.;
const MAX_SAMPLES: usize = 100_000;
pub const PRO_MIN: pro::Axes = [-185., -175., -120., -180., -125., -350., 0.];
pub const PRO_MAX: pro::Axes = [185., 60., 170., 180., 125., 350., 2588.];

#[derive(Serialize)]
pub struct Sample {
    pub frame: u32,
    pub axes: Axes,
    pub xyz_m: [f64; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<[f64; 6]>, // E2..E6 and digital output, unmodified
}

#[derive(Default, Serialize)]
pub struct Scene {
    pub title: String,
    pub samples: Vec<Sample>,
    pub keys: Vec<(u32, String)>,
    pub fiz: Vec<(u32, [f64; 3])>,
    pub warnings: Vec<String>,
    pub max_key_error_mm: f64,
}

impl Scene {
    fn push(&mut self, frame: u32, axes: Axes, extra: Option<[f64; 6]>) -> Result<(), String> {
        if axes.iter().any(|x| !x.is_finite() || x.abs() > 1e6) {
            return Err(format!("第 {frame} 帧包含无效轴值"));
        }
        let xyz_m = forward(axes).p.to_array();
        self.samples.push(Sample {
            frame,
            axes,
            xyz_m,
            extra,
        });
        Ok(())
    }

    fn diagnostics(&mut self) {
        // Historical log ranges are advisory, never used for clamping.
        let (min, max) = (PRO_MIN, PRO_MAX);
        for (i, name) in ["A1", "A2", "A3", "A4", "A5", "A6", "E1"]
            .iter()
            .enumerate()
        {
            if let Some(s) = self
                .samples
                .iter()
                .find(|s| !(min[i]..=max[i]).contains(&s.axes[i]))
            {
                self.warnings.push(format!(
                    "{name} 第 {} 帧超出历史参考范围 {}…{}，保留原值",
                    s.frame, min[i], max[i]
                ));
            }
        }
    }
}

fn emily_header(header: &str, require_all: bool) -> Result<(), String> {
    let mut fields = header.lines().map(str::trim).filter(|s| !s.is_empty());
    if fields.next() != Some("[HEADER]") {
        return Err("缺少 EMILY 文件头".into());
    }
    let mut seen = std::collections::HashSet::new();
    for field in fields {
        let (key, value) = field.split_once('=').ok_or("EMILY 文件头格式无效")?;
        let key = key.trim();
        let value = value.trim();
        if !seen.insert(key)
            || !match key {
                "NUM_EXT_JOINTS" => value == "6",
                "GEAR_NOMINAL_VEL" => value.parse::<f64>() == Ok(1.),
                "DIG_OUT" => value.split_whitespace().eq(["1", "2", "3", "4"]),
                _ => false,
            }
        {
            return Err(format!("EMILY 文件头 {key} 重复或配置不受支持"));
        }
    }
    if !seen.contains("NUM_EXT_JOINTS") || (require_all && seen.len() != 3) {
        return Err("EMILY 文件头缺少外轴数量、倍率或数字输出配置".into());
    }
    Ok(())
}

fn emily(text: &str, reference: bool) -> Result<Scene, String> {
    let mut scene = Scene {
        title: "EMILY".into(),
        ..Default::default()
    };
    let (header, body) = text.split_once("[RECORDS]").ok_or("缺少 [RECORDS]")?;
    let (records, tail) = body.split_once("[END]").ok_or("缺少 [END]")?;
    emily_header(header, reference)?;
    if !tail.trim().is_empty() {
        return Err("EMILY 文件尾包含额外内容".into());
    }
    for (idx, line) in records.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        if idx >= MAX_SAMPLES {
            return Err("轨迹过长".into());
        }
        let mut columns = line.split_whitespace();
        let mut row = [0.; 14];
        for v in &mut row {
            *v = columns
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("EMILY 记录 {} 缺列或数值无效", idx + 1))?;
        }
        if columns.next().is_some() || (row[0] - idx as f64 / FPS).abs() > 1e-6 {
            return Err(format!(
                "记录 {} 不符合从 0 秒开始的 25 Hz、14 列格式",
                idx + 1
            ));
        }
        scene.push(
            idx as u32,
            row[1..8].try_into().unwrap(),
            Some(row[8..14].try_into().unwrap()),
        )?;
    }
    if scene.samples.is_empty() {
        return Err("EMILY 无记录".into());
    }
    scene.keys = vec![
        (0, "IN".into()),
        (scene.samples.len() as u32 - 1, "OUT".into()),
    ];
    Ok(scene)
}

pub fn parse_motion(data: &str) -> Result<(&'static str, Vec<Scene>), String> {
    let text = data.trim_start_matches('\u{feff}').trim_start();
    let (source, mut scenes) = if text.starts_with('{') {
        ("UMP", ump::parse(text)?)
    } else {
        ("EMILY", vec![emily(text, false)?])
    };
    for scene in &mut scenes {
        scene.diagnostics();
    }
    Ok((source, scenes))
}

pub fn run() -> Result<(), String> {
    let path = env::args_os().nth(1).ok_or("请指定 .ump 或 .emily 文件")?;
    if path == "--camera" {
        let mut take = camera::read(io::stdin().lock())?;
        take.scene.diagnostics();
        return write_project("BLENDER", vec![take.scene], take.fps, take.fps_base);
    }
    let data = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let (source, scenes) = parse_motion(&data)?;
    write_project(source, scenes, FPS as u32, 1.)
}

fn write_project(source: &str, scenes: Vec<Scene>, fps: u32, fps_base: f64) -> Result<(), String> {
    serde_json::to_writer(
        io::stdout().lock(),
        &serde_json::json!({
            "version": 1, "source": source, "fps": fps, "fps_base": fps_base, "scenes": scenes
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    const FILE: &str =
        "[HEADER]\nNUM_EXT_JOINTS=6\n[RECORDS]\n0 1 2 3 4 5 -290 2800 -0.04 0 0 0 0 3\n[END]";

    #[test]
    fn preserve_all_fields_and_report_outliers() {
        let mut s = emily(FILE, false).unwrap();
        s.diagnostics();
        assert_eq!(s.samples[0].axes[5..], [-290., 2800.]);
        assert_eq!(s.samples[0].extra.unwrap(), [-0.04, 0., 0., 0., 0., 3.]);
        assert_eq!(s.warnings.len(), 1);
    }

    #[test]
    fn reject_truncation_bad_time_and_nan() {
        for bad in [
            FILE.replace("[END]", ""),
            FILE.replace("0 1 ", "0.04 1 "),
            FILE.replace("2800", "NaN"),
        ] {
            assert!(emily(&bad, false).is_err());
        }
    }

    #[test]
    fn reference_requires_known_gear_and_outputs() {
        let full = FILE.replace(
            "[RECORDS]",
            "GEAR_NOMINAL_VEL = 1.00\nDIG_OUT = 1 2 3 4\n[RECORDS]",
        );
        assert!(emily(&full, true).is_ok());
        assert!(emily(FILE, true).is_err());
        for bad in [
            full.replace("1.00", "0.10"),
            full.replace("1 2 3 4\n", "4 3 2 1\n"),
            full.replace("[RECORDS]", "NUM_EXT_JOINTS=6\n[RECORDS]"),
        ] {
            assert!(emily(&bad, true).is_err());
        }
    }
}
