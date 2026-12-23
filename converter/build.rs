use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let template = "../blender_moco/after_effects.py";
    println!("cargo:rerun-if-changed={template}");
    let py = fs::read_to_string(template).unwrap();
    let script = py
        .split_once("SCRIPT = r\"\"\"")
        .unwrap()
        .1
        .split_once("\"\"\"")
        .unwrap()
        .0;
    assert_eq!(script.matches("/*SHOTS*/").count(), 1);
    fs::write(out.join("camera.jsx"), script).unwrap();

    // The icon, manifest and classic dialog are Windows resources and need the
    // SDK resource compiler, which only runs on a Windows host.
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" || !cfg!(windows) {
        return;
    }
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join("Windows Kits/10");
    let version = fs::read_dir(sdk.join("bin"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("x64/rc.exe").exists())
        .map(|e| e.file_name())
        .max()
        .expect("Install Windows SDK with rc.exe");
    let include = sdk.join("Include").join(&version);
    let res = out.join("converter.res");
    for f in ["converter.rc", "converter.manifest", "../build/app.ico"] {
        println!("cargo:rerun-if-changed={f}");
    }
    let status = Command::new(sdk.join("bin").join(version).join("x64/rc.exe"))
        .args(["/nologo", "/c65001", "/I"])
        .arg(include.join("um"))
        .arg("/I")
        .arg(include.join("shared"))
        .arg("/fo")
        .arg(&res)
        .arg("converter.rc")
        .status()
        .unwrap();
    assert!(status.success());
    println!("cargo:rustc-link-arg-bin=moco-converter={}", res.display());
}
