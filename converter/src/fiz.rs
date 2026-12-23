//! Focus, iris and zoom settings of a site profile. Reads what a profile holds,
//! checks an edited block with the rules of the review, and saves a new copy.
//! Nothing here supplies a value: every channel starts off and stays off until
//! the user fills it in.
use crate::{export::publish, reverse::text};
use moco_preview::reverse::{Motor, Profile, validate_fiz};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const NAMES: [&str; 3] = ["对焦", "光圈", "变焦"];
const TEMPLATE: &str = include_str!("../profile.template.json");

fn raw(path: &Path) -> Result<Value, String> {
    let value: Value =
        serde_json::from_str(&text(path)?).map_err(|e| format!("现场参数文件无效：{e}"))?;
    if value["schema"] != "moco-pro-review-v1" || !value["fiz"].is_array() {
        return Err("不是 moco-pro-review-v1 现场参数文件".into());
    }
    Ok(value)
}

/// What the window shows about a chosen profile. `error` is why a review using
/// it would stop.
pub fn info(path: &Path) -> Value {
    let mut out = json!({"path": path.display().to_string(), "error": null,
        "fiz": [null, null, null], "approval": null});
    let value = match raw(path) {
        Ok(v) => v,
        Err(e) => {
            out["error"] = e.into();
            return out;
        }
    };
    for key in [
        "machine_id",
        "controller_id",
        "calibration_id",
        "payload_kg",
        "fiz",
        "approval",
    ] {
        out[key] = value[key].clone();
    }
    out["error"] = match serde_json::from_value::<Profile>(value) {
        Ok(p) => p.validate().err().into(),
        Err(e) => format!("现场参数文件不完整：{e}").into(),
    };
    out
}

/// Names the first problem of an edited block, or accepts it.
pub fn check(fiz: &Value) -> Result<(), String> {
    let list = fiz
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or("FIZ 需要对焦、光圈、变焦三项")?;
    let mut used: Vec<(i64, &str)> = vec![];
    for (item, name) in list.iter().zip(NAMES) {
        if item.is_null() {
            continue;
        }
        let axis = item["axis"].as_i64().filter(|a| (2..=6).contains(a));
        let Some(axis) = axis else {
            return Err(format!("{name}：请选择现场确认的外轴 E2–E6"));
        };
        if let Some((_, other)) = used.iter().find(|(a, _)| *a == axis) {
            return Err(format!(
                "{other}与{name}都指定了 E{axis}，一个外轴只能连接一台电机"
            ));
        }
        used.push((axis, name));
        let source = item["source"].as_str().unwrap_or_default();
        if !matches!(source, "native" | "motor" | "external" | "reference") {
            return Err(format!("{name}：请选择数值来源"));
        }
        let motor: Motor = serde_json::from_value(item.clone())
            .map_err(|_| format!("{name}：软限位、余量、首尾值和动态上限都需要填写数值"))?;
        let mut one = [None, None, None];
        one[0] = Some(motor);
        validate_fiz(&one).map_err(|e| format!("{name}：{e}"))?;
    }
    let channels: [Option<Motor>; 3] =
        serde_json::from_value(fiz.clone()).map_err(|e| e.to_string())?;
    validate_fiz(&channels)
}

/// The block of an existing profile, or of the empty template.
pub fn load(base: Option<&Path>) -> Result<Value, String> {
    Ok(match base {
        Some(path) => raw(path)?["fiz"].clone(),
        None => json!([null, null, null]),
    })
}

/// Writes a new profile next to `base` (or into `folder` from the empty
/// template). The source file is never changed and no existing file is
/// replaced. A review record belongs to the old content, so it is not copied.
pub fn save(base: Option<&Path>, folder: Option<&Path>, fiz: &Value) -> Result<PathBuf, String> {
    check(fiz)?;
    let (mut value, folder, stem) = match base {
        Some(path) => (
            raw(path)?,
            path.parent().filter(|p| !p.as_os_str().is_empty()),
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        ),
        None => (
            serde_json::from_str(TEMPLATE).unwrap(),
            folder,
            "profile".into(),
        ),
    };
    value["fiz"] = fiz.clone();
    value["approval"] = Value::Null;
    let stem = stem.strip_suffix(".fiz").unwrap_or(&stem);
    let data = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())? + "\n";
    publish(
        folder.ok_or("请选择保存位置")?,
        &format!("{stem}.fiz"),
        "json",
        data.as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn motor(axis: u32, source: &str) -> Value {
        json!({"axis": axis, "source": source, "curve": [], "min": 0, "max": 10, "margin": 0.5,
            "start": 5, "end": 5, "velocity": 2, "acceleration": 100, "jerk": 5000,
            "interpolation_error": 0.01})
    }

    #[test]
    fn channels_stay_off_until_complete_and_distinct() {
        assert!(check(&json!([null, null, null])).is_ok());
        assert!(check(&json!([null, null])).is_err());
        assert!(check(&json!([motor(4, "external"), null, motor(5, "motor")])).is_ok());
        let e = check(&json!([motor(4, "external"), null, motor(4, "motor")])).unwrap_err();
        assert!(e.contains("对焦与变焦都指定了 E4"), "{e}");
        assert!(check(&json!([motor(7, "motor"), null, null])).is_err());
        assert!(check(&json!([motor(2, "guess"), null, null])).is_err());
        // A native optical track needs a measured curve; a raw track must not have one.
        let e = check(&json!([null, motor(3, "native"), null])).unwrap_err();
        assert!(e.contains("光圈") && e.contains("标定表"), "{e}");
        let mut m = motor(3, "native");
        m["curve"] = json!([[1.0, 2.0], [4.0, 8.0]]);
        assert!(check(&json!([null, m.clone(), null])).is_ok());
        m["source"] = "motor".into();
        assert!(check(&json!([null, m.clone(), null])).is_err());
        m["curve"] = json!([]);
        m.as_object_mut().unwrap().remove("jerk");
        assert!(
            check(&json!([null, m, null]))
                .unwrap_err()
                .contains("动态上限")
        );
    }

    #[test]
    fn saving_keeps_the_source_and_drops_the_old_review() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("site.json");
        let mut value: Value = serde_json::from_str(TEMPLATE).unwrap();
        value["machine_id"] = "TEST-ONLY".into();
        value["approval"] = json!({"reviewer": "x", "collision_review_id": "y", "sha256": "z"});
        let original = value.to_string();
        fs::write(&base, &original).unwrap();
        let fiz = json!([motor(4, "external"), null, null]);
        assert!(save(Some(&base), None, &json!([motor(9, "motor"), null, null])).is_err());
        let first = save(Some(&base), None, &fiz).unwrap();
        let second = save(Some(&first), None, &fiz).unwrap();
        assert_eq!(first, dir.path().join("site.fiz.json"));
        assert_eq!(second, dir.path().join("site.fiz (2).json"));
        assert_eq!(fs::read_to_string(&base).unwrap(), original);
        let saved: Value = serde_json::from_str(&fs::read_to_string(&first).unwrap()).unwrap();
        assert_eq!(saved["fiz"], fiz);
        assert_eq!(saved["machine_id"], "TEST-ONLY");
        assert!(saved["approval"].is_null());
        assert_eq!(load(Some(&first)).unwrap(), fiz);
        // The template alone is not a usable profile, and says so.
        let blank = save(None, Some(dir.path()), &fiz).unwrap();
        assert_eq!(blank, dir.path().join("profile.fiz.json"));
        let shown = info(&blank);
        assert!(shown["error"].as_str().unwrap().contains("不完整"));
        assert_eq!(shown["fiz"], fiz);
        assert!(info(&dir.path().join("none.json"))["error"].is_string());
    }
}
