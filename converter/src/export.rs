use crate::host;
use glam::{DMat3, DQuat, DVec3, EulerRot};
use moco_preview::{Scene, parse_motion, pro::forward};
use serde::Serialize;
use serde_json::{Value, json};
use std::f64::consts::{FRAC_PI_2, PI};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use std::{fs, thread};

#[cfg(feature = "model")]
const MODEL: &[u8] = include_bytes!("../../build/pro.blend");
pub const HAS_MODEL: bool = cfg!(feature = "model");

/// Progress of a batch. The command line prints `line()`; the window also uses
/// the fields to show a result per file.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Invalid {
        text: String,
    },
    File {
        index: usize,
        total: usize,
        name: String,
    },
    Hint {
        shot: String,
        text: String,
    },
    Parsed {
        shots: usize,
        frames: usize,
    },
    Working {
        text: String,
    },
    Written {
        path: String,
    },
    Incomplete {
        reasons: Vec<String>,
    },
    Finished {
        total: usize,
        failed: usize,
    },
    /// A line of the reverse review, kept verbatim.
    Line {
        text: String,
    },
    Review(Box<crate::reverse::Outcome>),
    Emily {
        path: String,
    },
    Refused {
        reason: String,
    },
}

impl Event {
    pub fn line(&self) -> Option<String> {
        Some(match self {
            Self::Invalid { text } | Self::Working { text } | Self::Line { text } => text.clone(),
            Self::File { index, total, name } => format!("[{index}/{total}]  {name}"),
            Self::Hint { shot, text } => format!("提示 · {shot}：{text}"),
            Self::Parsed { shots, frames } => format!("{shots} 个镜头，共 {frames} 帧"),
            Self::Written { path } => format!("已生成  {path}"),
            Self::Incomplete { reasons } => format!("未完成 · {}", reasons.join("\r\n")),
            Self::Finished { total, failed: 0 } => format!("转换完成，已处理 {total} 个文件。"),
            Self::Finished { failed, .. } => {
                format!("{failed} 个文件未全部完成，已生成的文件仍可使用。")
            }
            Self::Emily { path } => format!("已生成离线轨迹：{path}"),
            Self::Refused { reason } => format!("未导出 EMILY · {reason}"),
            Self::Review(_) => return None,
        })
    }
}

#[derive(Clone)]
pub struct Options {
    pub reverse: crate::reverse::Settings,
    pub files: Vec<PathBuf>,
    pub output: Option<PathBuf>,
    pub blender: Option<PathBuf>,
    pub ae: Option<PathBuf>,
    pub formats: [bool; 4], // JSX, Python, BLEND, AEP
    pub rig: bool,
    pub width: u32,
    pub height: u32,
    pub lens: f64,
    pub sensor: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            reverse: Default::default(),
            files: vec![],
            output: None,
            blender: None,
            ae: None,
            formats: [true, false, false, false],
            rig: HAS_MODEL,
            width: 1920,
            height: 1080,
            lens: 35.,
            sensor: 36.,
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<(), String> {
        if self.files.is_empty() {
            return Err("请先选择 .emily 或 .ump 文件".into());
        }
        if self.reverse.enabled {
            return self.reverse.validate(&self.files);
        }
        if !self.formats.contains(&true) {
            return Err("请至少选择一种格式".into());
        }
        if !(4..=30000).contains(&self.width) || !(4..=30000).contains(&self.height) {
            return Err("画幅宽高需在 4–30000 像素之间".into());
        }
        let zoom = self.width as f64 * self.lens / self.sensor;
        if !(1.0..=5000.).contains(&self.lens)
            || !(1.0..=200.).contains(&self.sensor)
            || !(1.0..=1_000_000.).contains(&zoom)
        {
            return Err("请检查焦距与传感器宽度，当前值超出相机范围".into());
        }
        Ok(())
    }
}

// Restrict data inserted into scripts to serialized literals, never source text.
fn ascii(value: &Value) -> String {
    let s = value.to_string();
    let mut result = String::with_capacity(s.len());
    for code in s.encode_utf16() {
        if code < 128 {
            result.push(code as u8 as char);
        } else {
            write!(result, "\\u{code:04x}").unwrap();
        }
    }
    result
}

fn poses(scene: &Scene) -> impl Iterator<Item = (DVec3, DQuat)> + '_ {
    let basis = DQuat::from_mat3(&DMat3::from_cols(-DVec3::Y, DVec3::Z, -DVec3::X));
    let mut previous = DQuat::IDENTITY;
    scene.samples.iter().map(move |sample| {
        let pose = forward(sample.axes);
        let mut q = pose.q * basis;
        if previous.dot(q) < 0. {
            q = -q;
        }
        previous = q;
        (pose.p, q)
    })
}

fn markers(scene: &Scene) -> Vec<(u32, String)> {
    let mut keys = scene.keys.clone();
    keys.extend(scene.fiz.iter().map(|(f, _)| (*f, "FIZ".into())));
    keys
}

// Preserve rail, original multi-turn seed, explicit UMP FIZ and unknown EMILY
// channels as data. No assumed mapping between physical units and motor axes.
fn context(scene: &Scene) -> Vec<Vec<Option<f64>>> {
    let keys = &scene.fiz;
    scene
        .samples
        .iter()
        .map(|s| {
            let mut row = s.axes.map(Some).to_vec();
            if keys.is_empty() {
                row.extend([None; 3]);
            } else {
                let n = keys.partition_point(|k| k.0 <= s.frame);
                let (a, b) = (keys[n.saturating_sub(1)], keys[n.min(keys.len() - 1)]);
                let t = if a.0 == b.0 {
                    0.
                } else {
                    (s.frame - a.0) as f64 / (b.0 - a.0) as f64
                };
                for j in 0..3 {
                    row.push(Some(a.1[j] + (b.1[j] - a.1[j]) * t));
                }
            }
            row.extend(s.extra.map_or([None; 6], |v| v.map(Some)));
            row
        })
        .collect()
}

fn jsx(opt: &Options, scenes: &[Scene]) -> String {
    let zoom = opt.width as f64 * opt.lens / opt.sensor;
    let world = DQuat::from_rotation_x(FRAC_PI_2);
    let local = DQuat::from_rotation_x(PI);
    let mut shots = vec![];
    for s in scenes {
        let first = s.samples[0].frame;
        let last = s.samples.last().unwrap().frame;
        let mut previous = DVec3::ZERO;
        let mut samples = Vec::with_capacity(s.samples.len());
        for (p, q) in poses(s) {
            let (x, y, z) = (world * q * local).to_euler(EulerRot::XYZ);
            let unwrap = |angle: DVec3| {
                let delta = (angle - previous) / (2. * PI);
                angle - delta.round() * (2. * PI)
            };
            let a = unwrap(DVec3::new(x, y, z));
            let b = unwrap(DVec3::new(x + PI, PI - y, z + PI));
            previous = if a.distance_squared(previous) <= b.distance_squared(previous) {
                a
            } else {
                b
            };
            let d = previous * (180. / PI);
            let row = [
                opt.width as f64 / 2. + p.x * 1000.,
                opt.height as f64 / 2. - p.z * 1000.,
                p.y * 1000.,
                d.x,
                d.y,
                d.z,
                zoom,
            ];
            samples.push(row.map(|v| (v * 1e7).round() / 1e7));
        }
        let marks: Vec<_> = markers(s)
            .into_iter()
            .filter(|(n, _)| (first..=last).contains(n))
            .map(|(n, name)| (n - first, name))
            .collect();
        // Emit the track layout explicitly; ExtendScript can mis-evaluate
        // nested conditional expressions on mixed null/numeric arrays.
        let layout = if s.samples[0].extra.is_some() {
            "external"
        } else if s.fiz.is_empty() {
            "rail"
        } else {
            "FIZ"
        };
        let mut shot = ascii(
            &json!({"name":s.title,"width":opt.width,"height":opt.height,
            "fps":25, "first":first,"ppm":1000,"markers":marks,"context":context(s),"layout":layout}),
        );
        // Wrap only numeric rows. A title may itself contain "],[".
        shot.pop();
        shot.push_str(",\"samples\":");
        shot.push_str(
            &serde_json::to_string(&samples)
                .unwrap()
                .replace("],[", "],\n["),
        );
        shot.push('}');
        shots.push(shot);
    }
    include_str!(concat!(env!("OUT_DIR"), "/camera.jsx")).replace("/*SHOTS*/", &shots.join(",\n"))
}

fn camera_script(opt: &Options, scenes: &[Scene]) -> String {
    let shots: Vec<_> = scenes.iter().map(|s| {
        let samples: Vec<_> = poses(s).map(|(p,q)| [p.x,p.y,p.z,q.w,q.x,q.y,q.z]).collect();
        json!({"name":s.title,"first":s.samples[0].frame,"samples":samples,"markers":markers(s),"context":context(s)})
    }).collect();
    let data = json!({"width":opt.width,"height":opt.height,"lens":opt.lens,"sensor":opt.sensor,"shots":shots});
    // Let JSON decode surrogate pairs inside Blender, not Python's string parser.
    include_str!("../scripts/camera.py")
        .replace("CAMERA_JSON", &Value::String(ascii(&data)).to_string())
}

pub(crate) fn run_host(
    path: &Path,
    args: &[&str],
    script: &Path,
    output: &Path,
) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("找不到指定的程序：{}", path.display()));
    }
    let mut child = host::background(&std::path::absolute(path).map_err(|e| e.to_string())?)
        .args(args)
        .arg(script)
        .current_dir(script.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动失败：{e}"))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if status.success() && output.metadata().is_ok_and(|m| m.len() > 128) {
                return Ok(());
            }
            return Err(format!(
                "没有生成工程，请确认软件能正常启动并支持脚本（{status}）"
            ));
        }
        if start.elapsed() > Duration::from_secs(300) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("等待后台软件超过 5 分钟，请检查授权或启动弹窗".into());
        }
        thread::sleep(Duration::from_millis(150));
    }
}

fn blend(opt: &Options, source: &str, scenes: &[Scene], dir: &Path) -> Result<PathBuf, String> {
    let host = opt
        .blender
        .as_deref()
        .ok_or(format!("请选择 {}，或导出 .py 脚本", host::BLENDER))?;
    let file = dir.join("camera.py");
    let result = dir.join("camera.blend");
    let script = if opt.rig {
        #[cfg(feature = "model")]
        fs::write(dir.join("pro.blend"), MODEL).map_err(|e| e.to_string())?;
        if !HAS_MODEL {
            return Err("当前版本不含机械臂模型".into());
        }
        let data = json!({"scenes":scenes, "source":source, "width":opt.width, "height":opt.height,
            "lens":opt.lens, "sensor":opt.sensor});
        fs::write(dir.join("rig.json"), data.to_string()).map_err(|e| e.to_string())?;
        concat!(
            include_str!("../../blender_moco/rig.py"),
            "\n",
            include_str!("../scripts/rig_entry.py")
        )
        .to_owned()
    } else {
        camera_script(opt, scenes)
    };
    fs::write(
        &file,
        format!("{script}\n{}", include_str!("../scripts/save.py")),
    )
    .map_err(|e| e.to_string())?;
    run_host(
        host,
        &[
            "--background",
            "--factory-startup",
            "--offline-mode",
            "--disable-autoexec",
            "--python-exit-code",
            "1",
            "--python",
        ],
        &file,
        &result,
    )?;
    Ok(result)
}

fn aep(opt: &Options, script: &str, dir: &Path) -> Result<PathBuf, String> {
    if !host::AE_DIRECT {
        return Err(host::AE_UNAVAILABLE.into());
    }
    let host = opt
        .ae
        .as_deref()
        .ok_or(format!("请选择 {}，或导出 .jsx 脚本", host::AE))?;
    let file = dir.join("camera.jsx");
    let result = dir.join("camera.aep");
    fs::write(
        &file,
        include_str!("../scripts/save_ae.jsx").replace("/*CAMERA*/", script),
    )
    .map_err(|e| e.to_string())?;
    run_host(host, &["-m", "-noui", "-r"], &file, &result)?;
    let mut signature = [0; 12];
    fs::File::open(&result)
        .and_then(|mut f| f.read_exact(&mut signature))
        .map_err(|e| e.to_string())?;
    if !signature.starts_with(b"RIFX") || !signature.ends_with(b"Egg!") {
        return Err("AE 工程文件头无效".into());
    }
    Ok(result)
}

pub(crate) fn publish(
    folder: &Path,
    stem: &str,
    extension: &str,
    source: impl Read,
) -> Result<PathBuf, String> {
    let mut temp = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
    std::io::copy(&mut std::io::BufReader::new(source), &mut temp).map_err(|e| e.to_string())?;
    temp.flush().map_err(|e| e.to_string())?;
    for i in 1..=9999 {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" ({i})")
        };
        let path = folder.join(format!("{stem}{suffix}.{extension}"));
        match temp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
            Err(e) => return Err(e.error.to_string()),
        }
    }
    Err("同名文件过多，请选择其他输出目录".into())
}

fn convert(opt: &Options, path: &Path, log: &mut impl FnMut(Event)) -> Result<(), Vec<String>> {
    let fail = |e: String| vec![e];
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "emily" | "ump") {
        return Err(fail("仅支持 .emily 和 .ump 文件".into()));
    }
    let folder = opt
        .output
        .as_deref()
        .or(path.parent())
        .map(|p| {
            if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            }
        })
        .ok_or_else(|| fail("无法确定输出位置".into()))?;
    let stem = path.file_stem().unwrap().to_string_lossy();
    let mut text = String::new();
    const LIMIT: u64 = 32 * 1024 * 1024;
    fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_string(&mut text))
        .map_err(|e| fail(e.to_string()))?;
    if text.len() as u64 > LIMIT {
        return Err(fail("单文件最大 32 MB".into()));
    }
    let (source, mut scenes) = parse_motion(&text).map_err(fail)?;
    if !source.eq_ignore_ascii_case(&ext) {
        return Err(fail("文件内容与扩展名不符".into()));
    }
    fs::create_dir_all(folder)
        .map_err(|e| fail(format!("无法创建输出目录 {}：{e}", folder.display())))?;
    for (i, s) in scenes.iter_mut().enumerate() {
        let name: String = s
            .title
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        s.title = format!("{:02}  {name}", i + 1);
        for warning in &s.warnings {
            log(Event::Hint {
                shot: s.title.clone(),
                text: warning.clone(),
            });
        }
    }
    log(Event::Parsed {
        shots: scenes.len(),
        frames: scenes.iter().map(|s| s.samples.len()).sum(),
    });
    let [want_jsx, want_py, want_blend, want_aep] = opt.formats;
    let script = if want_jsx || want_aep {
        jsx(opt, &scenes)
    } else {
        String::new()
    };
    let mut failures = vec![];
    let mut report =
        |label: &str, result: Result<PathBuf, String>, log: &mut dyn FnMut(Event)| match result {
            Ok(dest) => log(Event::Written {
                path: dest.display().to_string(),
            }),
            Err(msg) => failures.push(format!("{label}：{msg}")),
        };
    if want_jsx {
        report("JSX", publish(folder, &stem, "jsx", script.as_bytes()), log);
    }
    if want_py {
        report(
            "PY",
            publish(folder, &stem, "py", camera_script(opt, &scenes).as_bytes()),
            log,
        );
    }
    if want_blend || want_aep {
        let temp = tempfile::tempdir().map_err(|e| fail(e.to_string()))?;
        let stage = |ext, result: Result<PathBuf, String>| {
            let f = fs::File::open(result?).map_err(|e| e.to_string())?;
            publish(folder, &stem, ext, f)
        };
        if want_blend {
            log(Event::Working {
                text: if opt.rig {
                    "正在生成 Blender 工程（含机械臂预演）…"
                } else {
                    "正在生成 Blender 摄像机工程…"
                }
                .into(),
            });
            report(
                "BLEND",
                stage("blend", blend(opt, source, &scenes, temp.path())),
                log,
            );
        }
        if want_aep {
            log(Event::Working {
                text: "正在生成 After Effects 工程…".into(),
            });
            report("AEP", stage("aep", aep(opt, &script, temp.path())), log);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

pub fn batch(opt: Options, mut log: impl FnMut(Event)) -> bool {
    if let Err(text) = opt.validate() {
        log(Event::Invalid { text });
        return false;
    }
    if opt.reverse.enabled {
        return match crate::reverse::run(&opt, &mut log) {
            Ok(()) => true,
            Err(reason) => {
                log(Event::Refused { reason });
                false
            }
        };
    }
    let total = opt.files.len();
    let mut failed = 0;
    for (i, path) in opt.files.iter().enumerate() {
        log(Event::File {
            index: i + 1,
            total,
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
        });
        if let Err(reasons) = convert(&opt, path, &mut log) {
            failed += 1;
            log(Event::Incomplete { reasons });
        }
    }
    log(Event::Finished { total, failed });
    failed == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "[HEADER]\nNUM_EXT_JOINTS=6\n[RECORDS]\n0 1 2 3 4 5 6 100 0 0 0 0 0 0\n0.04 2 3 4 5 6 7 110 0 0 0 0 0 0\n[END]";

    #[test]
    fn scripts_round_trip_names_and_samples() {
        let (_, mut scenes) = parse_motion(SAMPLE).unwrap();
        let title = "镜头🎥],[\"\\\u{2028}/*SHOTS*/";
        scenes[0].title = title.to_owned();
        let opt = Options {
            width: 1080,
            height: 1920,
            lens: 50.,
            ..Options::default()
        };
        let ae = jsx(&opt, &scenes);
        assert!(ae.is_ascii());
        let row = ae
            .split_once("})([")
            .unwrap()
            .1
            .rsplit_once("]);")
            .unwrap()
            .0;
        let shot: Value = serde_json::from_str(row).unwrap();
        assert_eq!(shot["name"], title);
        assert_eq!(shot["layout"], "external");
        assert_eq!(shot["samples"][0][6], 1500.);
        assert_eq!(shot["samples"].as_array().unwrap().len(), 2);
        let py = camera_script(&opt, &scenes);
        assert!(py.is_ascii());
        let literal = py
            .split_once("data = json.loads(")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let data: String = serde_json::from_str(literal).unwrap();
        let value: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(value["shots"][0]["name"], title);
        assert_eq!(value["shots"][0]["samples"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn batch_continues_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("测试.EMILY");
        let dest = root.path().join("new").join("camera");
        fs::write(&src, SAMPLE).unwrap();
        let opt = Options {
            files: vec![root.path().join("missing.ump"), src.clone(), src.clone()],
            formats: [true, true, true, true],
            output: Some(dest.clone()),
            ..Options::default()
        };
        let mut messages = vec![];
        assert!(!batch(opt, |e| messages.extend(e.line())));
        assert!(messages[0].starts_with("[1/3]  missing.ump"));
        assert!(messages[1].starts_with("未完成 · "));
        let blender = format!("BLEND：请选择 {}，或导出 .py 脚本", host::BLENDER);
        assert!(messages.iter().any(|s| s.contains(&blender)));
        let ae = if host::AE_DIRECT {
            format!("AEP：请选择 {}，或导出 .jsx 脚本", host::AE)
        } else {
            format!("AEP：{}", host::AE_UNAVAILABLE)
        };
        assert!(messages.iter().any(|s| s.contains(&ae)));
        assert_eq!(
            messages.last().unwrap(),
            "3 个文件未全部完成，已生成的文件仍可使用。"
        );
        for ext in ["jsx", "py"] {
            let one = fs::read(dest.join(format!("测试.{ext}"))).unwrap();
            assert_eq!(one, fs::read(dest.join(format!("测试 (2).{ext}"))).unwrap());
        }
        assert_eq!(fs::read_to_string(src).unwrap(), SAMPLE);
        assert_eq!(fs::read_dir(dest).unwrap().count(), 4);
    }

    #[test]
    fn rejects_invalid_camera_parameters() {
        let mut opt = Options {
            files: vec!["test.ump".into()],
            ..Options::default()
        };
        assert!(opt.validate().is_ok());
        opt.lens = f64::NAN;
        assert!(opt.validate().is_err());
        opt.lens = 35.;
        opt.sensor = 0.;
        assert!(opt.validate().is_err());
        opt.sensor = 36.;
        opt.width = 0;
        assert!(opt.validate().is_err());
    }
}
