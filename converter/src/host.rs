//! Everything that differs between Windows and macOS: where Blender and After
//! Effects live, how a background host is started, and the file manager.
use crate::export::Options;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

/// File name a user is asked to point at.
pub const BLENDER: &str = if cfg!(windows) {
    "blender.exe"
} else {
    "Blender"
};
pub const AE: &str = if cfg!(windows) {
    "AfterFX.com"
} else {
    "After Effects"
};

/// Direct `.aep` reading and writing sends a script that closes the project and
/// quits. Windows starts a separate `AfterFX.com -m` process for it. macOS has
/// no equivalent switch: a second launch is handed to the instance the user is
/// working in. Until that can be isolated, macOS only writes `.jsx`.
pub const AE_DIRECT: bool = cfg!(windows);
pub const AE_UNAVAILABLE: &str = "macOS 版暂不直接读写 .aep：无法保证脚本只在独立的 After Effects 实例中运行，\
可能关闭正在使用的工程。请导出 .jsx，在 AE 中用“文件 → 脚本 → 运行脚本文件”导入";

fn installed(folder: &Path, prefix: &str, name: &str) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path().join(name))
        .filter(|p| p.is_file())
        .max()
}

#[cfg(windows)]
fn steam_blender() -> Option<PathBuf> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Registry::*;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 365670");
    let mut buf = [0u16; 2048];
    for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
        let mut size = size_of_val(&buf) as u32;
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                wide("InstallLocation").as_ptr(),
                RRF_RT_REG_SZ | view,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if result == 0 && size > 2 {
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..size as usize / 2 - 1]))
                .join("blender.exe");
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(windows)]
fn hosts() -> (Option<PathBuf>, Option<PathBuf>) {
    let root =
        PathBuf::from(env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()));
    (
        installed(&root.join("Blender Foundation"), "Blender ", "blender.exe")
            .or_else(steam_blender),
        installed(
            &root.join("Adobe"),
            "Adobe After Effects ",
            r"Support Files\AfterFX.com",
        ),
    )
}

#[cfg(not(windows))]
fn hosts() -> (Option<PathBuf>, Option<PathBuf>) {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let blender = [
        PathBuf::from("/Applications"),
        home.join("Applications"),
        home.join("Library/Application Support/Steam/steamapps/common/Blender"),
    ]
    .iter()
    .find_map(|folder| installed(folder, "Blender", "Contents/MacOS/Blender"));
    (blender, None)
}

pub fn discover() -> Options {
    let (blender, ae) = hosts();
    Options {
        formats: [true, false, blender.is_some(), false],
        blender,
        ae,
        ..Default::default()
    }
}

/// Turns what a file dialog returned into the executable to start.
pub fn resolve(path: PathBuf, blender: bool) -> Result<PathBuf, String> {
    let name = if blender { BLENDER } else { AE };
    let path = if cfg!(windows) {
        if !blender
            && path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("AfterFX.exe"))
        {
            path.with_extension("com")
        } else {
            path
        }
    } else if path.extension().is_some_and(|e| e == "app") {
        path.join("Contents/MacOS").join(name)
    } else {
        path
    };
    if path.is_file()
        && path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    {
        Ok(path)
    } else if cfg!(windows) {
        Err(format!("请指定已安装的 {name}"))
    } else {
        Err(format!("请指定已安装的 {name}.app"))
    }
}

/// A background process with no console window and no inherited input.
pub fn background(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    command
}

/// Shows a produced file, or a folder, in Explorer or Finder. Never runs it.
pub fn reveal(path: &Path) {
    let Ok(path) = std::path::absolute(path) else {
        return;
    };
    let mut command = if cfg!(windows) {
        let mut c = Command::new("explorer.exe");
        if path.is_file() {
            c.arg("/select,");
        }
        c
    } else {
        let mut c = Command::new("/usr/bin/open");
        if path.is_file() {
            c.arg("-R");
        }
        c.arg("--");
        c
    };
    if path.exists() {
        let _ = command.arg(path).spawn();
    }
}

#[cfg(test)]
#[test]
fn host_paths_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    assert!(resolve(dir.path().join("missing"), true).is_err());
    let folder = if cfg!(windows) {
        dir.path().to_owned()
    } else {
        dir.path().join("Blender.app/Contents/MacOS")
    };
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(BLENDER), "").unwrap();
    let picked = if cfg!(windows) {
        folder.join(BLENDER)
    } else {
        dir.path().join("Blender.app")
    };
    assert_eq!(resolve(picked.clone(), true).unwrap(), folder.join(BLENDER));
    assert!(resolve(picked, false).is_err());
}
