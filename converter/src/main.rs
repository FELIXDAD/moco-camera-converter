#![windows_subsystem = "windows"]

mod app;
mod export;
mod fiz;
#[cfg(windows)]
mod gui;
mod host;
mod reverse;

use std::{env, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    let mut options = host::discover();
    if args
        .peek()
        .is_some_and(|s| s == "--convert" || s == "--reverse")
    {
        options.reverse.enabled = args.next().unwrap() == "--reverse";
        options.formats = [false; 4];
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some(
                    flag @ ("--out" | "--blender" | "--ae" | "--profile" | "--reference" | "--shot"
                    | "--rail"),
                ) => {
                    let Some(path) = args
                        .next()
                        .filter(|p| !p.is_empty() && !p.to_string_lossy().starts_with("--"))
                    else {
                        eprintln!("{flag} 后需要指定路径");
                        return ExitCode::FAILURE;
                    };
                    let value = Some(PathBuf::from(&path));
                    match flag {
                        "--out" => options.output = value,
                        "--blender" => options.blender = value,
                        "--ae" => options.ae = value,
                        "--reference" if options.reverse.enabled => {
                            options.reverse.reference = value
                        }
                        "--profile" if options.reverse.enabled => options.reverse.profile = value,
                        "--shot" if options.reverse.enabled => {
                            options.reverse.shot = path.to_string_lossy().to_string()
                        }
                        "--rail" if options.reverse.enabled => {
                            options.reverse.rail = path.to_string_lossy().to_string()
                        }
                        _ => {
                            eprintln!("{flag} 仅用于 --reverse");
                            return ExitCode::FAILURE;
                        }
                    }
                }
                Some("--emily") if options.reverse.enabled => options.reverse.write = true,
                Some("--jsx") => options.formats[0] = true,
                Some("--py") => options.formats[1] = true,
                Some("--blend") => options.formats[2] = true,
                Some("--aep") => options.formats[3] = true,
                Some("--camera-only") => options.rig = false,
                Some("--") => {
                    options.files.extend(args.map(PathBuf::from));
                    break;
                }
                Some(flag) if flag.starts_with("--") => {
                    eprintln!("未知选项：{flag}");
                    return ExitCode::FAILURE;
                }
                _ => options.files.push(arg.into()),
            }
        }
        let print = |event: export::Event| {
            if let Some(line) = event.line() {
                println!("{line}")
            }
        };
        if !export::batch(options, print) {
            return ExitCode::FAILURE;
        }
    } else {
        // `--classic` keeps the 0.4 Win32 dialog reachable for side-by-side checks.
        let classic = cfg!(windows) && args.next_if(|s| s == "--classic").is_some();
        options.files = args
            .map(PathBuf::from)
            .filter(|p| !p.to_string_lossy().starts_with("-psn_"))
            .collect();
        let fallback = if classic {
            Some(Box::new(options))
        } else {
            app::run(options).err()
        };
        // Also used when the system web view (WebView2) is not installed.
        #[cfg(windows)]
        if let Some(options) = fallback {
            gui::run(*options);
        }
        #[cfg(not(windows))]
        if fallback.is_some() {
            eprintln!("无法打开窗口");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
