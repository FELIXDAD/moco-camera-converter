use crate::export::{Event, Options, publish, run_host};
use crate::host;
use moco_preview::{
    parse_motion,
    reverse::{Capture, Profile, Review, analyze},
};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Default)]
pub struct Settings {
    pub enabled: bool,
    pub reference: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub shot: String,
    pub rail: String,
    pub write: bool,
}

/// What one review ended with, for display. `state` is one of:
/// `aborted` (could not read or solve; the report says why), `blocked` (export
/// forbidden), `eligible` (checks passed; an independent review of this hash may
/// be requested), `approved` (a matching record exists; nothing written yet).
#[derive(Clone, Debug, Default, Serialize)]
pub struct Outcome {
    pub state: &'static str,
    pub name: String,
    pub frames: usize,
    pub rail_source: String,
    pub abort: Option<String>,
    pub problems: Vec<String>,
    pub figures: serde_json::Value,
    pub sha256: Option<String>,
    pub has_profile: bool,
    pub report: Option<String>,
    pub preview: Option<String>,
}

pub fn is_project(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("blend") || s.eq_ignore_ascii_case("aep"))
}

impl Settings {
    pub fn validate(&self, files: &[PathBuf]) -> Result<(), String> {
        if files.len() != 1 || !is_project(&files[0]) {
            return Err("反向预检每次请选择一个 .blend 或 .aep 工程".into());
        }
        if !self.shot.is_empty() && !self.shot.parse::<u32>().is_ok_and(|n| n > 0) {
            return Err("镜头序号从 1 开始，多镜头留空可查看列表".into());
        }
        if !self.rail.is_empty() && !self.rail.parse::<f64>().is_ok_and(|x| x.is_finite()) {
            return Err("固定 E1 必须为毫米数值".into());
        }
        Ok(())
    }
}

pub(crate) fn text(path: &Path) -> Result<String, String> {
    if !path.is_file() || path.metadata().map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
        return Err(format!("找不到文件或文件超过 32 MiB：{}", path.display()));
    }
    fs::read_to_string(path)
        .map(|s| s.trim_start_matches('\u{feff}').to_owned())
        .map_err(|e| e.to_string())
}

fn capture(o: &Options, sensor: f64) -> Result<Capture, String> {
    let path = std::path::absolute(&o.files[0]).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err("找不到相机工程".into());
    }
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (program, args, script, name): (&Path, &[&str], &str, &str) =
        if path.extension().unwrap().eq_ignore_ascii_case("blend") {
            (
                o.blender
                    .as_deref()
                    .ok_or(format!("请选择 {}", host::BLENDER))?,
                &[
                    "--background",
                    "--factory-startup",
                    "--offline-mode",
                    "--disable-autoexec",
                    "--python-exit-code",
                    "1",
                    "--python",
                ],
                include_str!("../scripts/read_blend.py"),
                "read.py",
            )
        } else {
            if !host::AE_DIRECT {
                return Err(host::AE_UNAVAILABLE.into());
            }
            (
                o.ae.as_deref().ok_or(format!("请选择 {}", host::AE))?,
                &["-m", "-noui", "-r"],
                include_str!("../scripts/read_ae.jsx"),
                "read.jsx",
            )
        };
    let shot = o.reverse.shot.parse::<u32>().unwrap_or(0);
    let source = script
        .replace("SHOT_INDEX", &shot.to_string())
        .replace("SENSOR_WIDTH", &sensor.to_string())
        .replace(
            "INPUT_PATH",
            &json!(path.to_str().ok_or("工程路径无法编码")?).to_string(),
        );
    let file = tmp.path().join(name);
    let output = tmp.path().join("take.json");
    fs::write(&file, source).map_err(|e| e.to_string())?;
    let status = run_host(program, args, &file, &output);
    if let Ok(e) = text(&tmp.path().join("error.txt")) {
        return Err(e);
    }
    status.map_err(|e| format!("读取相机失败，请确认工程可信、软件可用且允许脚本读写。{e}"))?;
    serde_json::from_str(&text(&output)?).map_err(|e| format!("无效的相机数据：{e}"))
}

fn encode(r: &Review) -> Result<String, String> {
    if r.blocked() || r.rows.len() < 6 || r.motors.len() != r.rows.len() {
        return Err("预检未通过".into());
    }
    let mut data = String::from(
        "[HEADER]\r\n\tGEAR_NOMINAL_VEL = 1.00\r\n\tNUM_EXT_JOINTS = 6\r\n\tDIG_OUT = 1 2 3 4\r\n[RECORDS]\r\n",
    );
    for (i, (a, m)) in r.rows.iter().zip(&r.motors).enumerate() {
        write!(data, "{:.3}", i as f64 / 25.).unwrap();
        for x in a {
            write!(data, "\t{x:.4}").unwrap();
        }
        write!(
            data,
            "\t{:.3}\t{:.3}\t{:.2}\t{:.2}\t{:.2}\t0\r\n",
            m[0], m[1], m[2], m[3], m[4]
        )
        .unwrap();
    }
    data.push_str("[END]\r\n");
    let (_, s) = parse_motion(&data)?;
    if s[0].samples.len() != r.rows.len()
        || s[0].samples.iter().enumerate().any(|(i, s)| {
            let m = r.motors[i];
            s.axes != r.rows[i] || s.extra != Some([m[0], m[1], m[2], m[3], m[4], 0.])
        })
    {
        return Err("写出精度与已检查的轴值不一致".into());
    }
    Ok(data)
}

fn project_hash(input: &Path) -> Result<[u8; 32], String> {
    let mut hasher = Sha256::new();
    let mut file = fs::File::open(input).map_err(|e| e.to_string())?;
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    Ok(hasher.finalize().into())
}

fn fingerprint(profile: &Profile, data: &str, source: [u8; 32], shot: &str) -> String {
    let mut settings = profile.clone();
    settings.approval = None;
    let mut digest = Sha256::new();
    digest.update(env!("CARGO_PKG_VERSION"));
    digest.update(source);
    digest.update(shot.as_bytes());
    digest.update(serde_json::to_vec(&settings).unwrap());
    digest.update(b"\n");
    digest.update(data.as_bytes());
    format!("{:x}", digest.finalize())
}

fn approved(p: &Profile, hash: &str) -> bool {
    p.approval.as_ref().is_some_and(|a| {
        !a.reviewer.trim().is_empty()
            && !a.collision_review_id.trim().is_empty()
            && a.sha256 == hash
    })
}

pub(crate) const WARNING: &str = "离线预检 · 未连接控制器。未验证现场碰撞、自碰撞、制动距离、实际起始轴位、负载惯量和控制器插补。不得凭此报告直接上机。";

pub fn run(o: &Options, events: &mut impl FnMut(Event)) -> Result<(), String> {
    let line = |text: String| Event::Line { text };
    let settings = &o.reverse;
    settings.validate(&o.files)?;
    let input = &o.files[0];
    let folder = o
        .output
        .as_deref()
        .or(input.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let stem = format!(
        "{}.{}",
        input.file_stem().unwrap().to_string_lossy(),
        input.extension().unwrap().to_string_lossy()
    );
    let save = |ext: &str, data: &str| {
        publish(folder, &stem, ext, data.as_bytes()).map(|p| p.display().to_string())
    };
    let report = |s: &str| {
        save(
            "check.txt",
            &format!("\u{feff}{WARNING}\n{s}\n").replace('\n', "\r\n"),
        )
    };
    events(line(WARNING.into()));
    let task = || -> Result<_, String> {
        let p: Option<Profile> = settings
            .profile
            .as_deref()
            .map(|path| {
                serde_json::from_str(&text(path)?).map_err(|e| format!("现场参数文件无效：{e}"))
            })
            .transpose()?;
        if let Some(p) = &p {
            p.validate()?;
        }
        let reference = settings.reference.as_deref().map(text).transpose()?;
        let source = project_hash(input)?;
        let c = capture(o, p.as_ref().map_or(36., |p| p.ae_sensor_mm))?;
        if project_hash(input)? != source {
            return Err("相机工程在采样时发生了变化，请重新预检".into());
        }
        let r = analyze(
            &c,
            reference.as_deref(),
            settings.rail.parse().ok(),
            p.as_ref(),
        )?;
        Ok((p, c, r, source))
    };
    let (profile, c, r, source) = match task() {
        Ok(t) => t,
        Err(e) => {
            let path = report(&format!("中止：{e}"))?;
            events(line(format!("报告：{path}")));
            events(Event::Review(Box::new(Outcome {
                state: "aborted",
                abort: Some(e.clone()),
                has_profile: settings.profile.is_some(),
                report: Some(path),
                ..Default::default()
            })));
            return Err(e);
        }
    };
    let mut summary = format!(
        "镜头：{}，25 fps，100 Hz 几何及速度检查。\n{}",
        c.name,
        r.report()
    );
    let mut release = None;
    let mut hash = None;
    let mut state = "blocked";
    if let Some(p) = &profile
        && !r.blocked()
    {
        let data = encode(&r)?;
        let key = fingerprint(p, &data, source, &settings.shot);
        writeln!(summary, "设备与轨迹核对码 SHA-256：{key}").unwrap();
        if approved(p, &key) {
            writeln!(
                summary,
                "复核记录匹配。核对码仅检测内容变化，无法验证人员身份和复核真实性。"
            )
            .unwrap();
            release = Some(data);
            state = "approved";
        } else {
            state = "eligible";
            writeln!(
                summary,
                "缺少匹配本次轨迹和设备参数的独立碰撞复核记录，禁止导出。"
            )
            .unwrap();
        }
        hash = Some(key);
    }
    let preview = json!({"kind":"offline-review-only","name":c.name,"first":c.first,"hz":25,
        "axes_deg_mm":r.rows,"E2_E6_candidate":if r.blocked(){None}else{Some(&r.motors)},
        "lens_samples_100hz":c.lens,"problems":r.problems().collect::<Vec<_>>(),
        "review_sha256":&hash,"profile":&profile,"notice":WARNING});
    let json_path = save("preview.json", &preview.to_string())?;
    events(line(format!(
        "{} · {} 帧，{}",
        c.name,
        r.rows.len(),
        r.rail_source
    )));
    for issue in r.problems() {
        events(line(format!("阻止导出 · {issue}")));
    }
    events(line(format!("预演数据：{json_path}")));
    let report_path = report(&summary)?;
    events(line(format!("报告：{report_path}")));
    events(Event::Review(Box::new(Outcome {
        state,
        name: c.name.clone(),
        frames: r.rows.len(),
        rail_source: r.rail_source.clone(),
        abort: None,
        problems: r.problems().map(str::to_owned).collect(),
        figures: r.figures(),
        sha256: hash,
        has_profile: profile.is_some(),
        report: Some(report_path),
        preview: Some(json_path),
    })));
    if settings.write {
        let data = release.ok_or("存在预检问题或缺少匹配的现场复核记录。请查看报告")?;
        events(Event::Emily {
            path: save("emily", &data)?,
        });
    } else {
        events(line("仅生成预检结果，未写出 EMILY。".into()));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn writer_reparses_all_channels_and_refuses_blocked_reviews() {
    let mut review = Review::default();
    assert!(encode(&review).is_err());
    review.rows = vec![[0., -45., 90., 0., 45., 0., 1000.]; 6];
    review.motors = vec![[0.123, 0.234, 1.23, 4.56, 7.89]; 6];
    let text = encode(&review).unwrap();
    assert!(
        text.contains("0.200\t0.0000") && text.contains("\t0.123\t0.234\t1.23\t4.56\t7.89\t0\r\n")
    );
    review.motors[3][4] = 1.234;
    assert!(encode(&review).is_err());
}
