//! The 0.4 Win32 dialog, started with `--classic` or when WebView2 is missing.
//! Only the UI thread owns controls; conversions use a worker.
use crate::export::{self, HAS_MODEL, Options};
use std::{
    cell::RefCell,
    mem::size_of,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    thread,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Gdi::{CreateFontIndirectW, DeleteObject, GetObjectW, LOGFONTW},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::*, Input::KeyboardAndMouse::EnableWindow, Shell::*, WindowsAndMessaging::*},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

enum Update {
    Line(String),
    End(bool),
}
#[derive(Default)]
struct State {
    options: Options,
    updates: Option<Receiver<Update>>,
    log: String,
    title_font: isize,
}
thread_local! {static STATE: RefCell<State> = RefCell::new(State::default());}

fn set(hwnd: HWND, id: i32, s: &str) {
    unsafe {
        SetDlgItemTextW(hwnd, id, wide(s).as_ptr());
    }
}
fn text(hwnd: HWND, id: i32) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetDlgItemTextW(hwnd, id, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n as usize])
}
fn enable(hwnd: HWND, id: i32, enabled: bool) {
    unsafe {
        EnableWindow(GetDlgItem(hwnd, id), enabled as i32);
    }
}
fn checked(hwnd: HWND, id: i32) -> bool {
    unsafe { IsDlgButtonChecked(hwnd, id) == BST_CHECKED }
}
fn busy() -> bool {
    STATE.with_borrow(|s| s.updates.is_some())
}

fn refresh(hwnd: HWND) {
    let opt = STATE.with_borrow(|s| s.options.clone());
    let rev = &opt.reverse;
    let back = rev.enabled;
    for id in 120..=133 {
        let show = !back && (id != 124 || HAS_MODEL);
        unsafe {
            ShowWindow(GetDlgItem(hwnd, id), if show { SW_SHOW } else { SW_HIDE });
        }
    }
    for id in 160..=172 {
        unsafe {
            ShowWindow(GetDlgItem(hwnd, id), if back { SW_SHOW } else { SW_HIDE });
        }
    }
    set(
        hwnd,
        101,
        if back {
            "相机反向预检"
        } else {
            "运镜转换"
        },
    );
    set(
        hwnd,
        1,
        if back && checked(hwnd, 172) {
            "检查并导出"
        } else if back {
            "开始预检"
        } else {
            "开始转换"
        },
    );
    if back {
        set(
            hwnd,
            161,
            &rev.reference
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or("使用工程中的 E1 或指定固定值".into()),
        );
        set(
            hwnd,
            165,
            &rev.profile
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or("未提供，仅统计和预检".into()),
        );
        enable(hwnd, 163, rev.reference.is_some());
        enable(hwnd, 167, rev.profile.is_some());
        enable(hwnd, 172, rev.profile.is_some());
        enable(hwnd, 171, rev.reference.is_none());
    }
    let input = match opt.files.as_slice() {
        [] => "选择运镜文件或相机工程".into(),
        [path] => path.display().to_string(),
        files => format!(
            "已选择 {} 个文件：{}",
            files.len(),
            files
                .iter()
                .map(|p| p.file_name().unwrap_or_default().to_string_lossy())
                .collect::<Vec<_>>()
                .join("、")
        ),
    };
    set(hwnd, 110, &input);
    set(
        hwnd,
        112,
        &opt.output
            .map(|p| p.display().to_string())
            .unwrap_or("与源文件相同".into()),
    );
    for (id, host, missing) in [
        (
            140,
            opt.blender,
            if back {
                "读取 .blend 需要 Blender"
            } else {
                "未找到 Blender，可直接生成 .py 脚本"
            },
        ),
        (
            142,
            opt.ae,
            if back {
                "读取 .aep 需要 After Effects"
            } else {
                "未找到 After Effects，可直接生成 .jsx 脚本"
            },
        ),
    ] {
        set(
            hwnd,
            id,
            &host
                .map(|p| p.display().to_string())
                .unwrap_or(missing.into()),
        );
    }
    enable(hwnd, 124, HAS_MODEL && checked(hwnd, 122));
    enable(
        hwnd,
        1,
        !opt.files.is_empty() && (back || (120..124).any(|id| checked(hwnd, id))),
    );
    enable(hwnd, 152, !opt.files.is_empty());
}

fn select(hwnd: HWND, files: Vec<PathBuf>) {
    if files.is_empty() {
        return;
    }
    let names = files
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\r\n");
    let back = files.iter().any(|p| crate::reverse::is_project(p));
    STATE.with_borrow_mut(|s| {
        s.options.files = files;
        s.options.reverse = crate::reverse::Settings {
            enabled: back,
            ..Default::default()
        };
    });
    set(hwnd, 169, "");
    set(hwnd, 171, "");
    unsafe {
        CheckDlgButton(hwnd, 172, 0);
    }
    refresh(hwnd);
    if back {
        set(
            hwnd,
            150,
            "仅打开可信工程。每次一个工程，镜头序号留空可列出多个镜头。\r\n有地轨数据时留空 E1；否则指定固定 E1 或同长度参考轨迹。\r\n预检不包含现场碰撞验证，未复核的轨迹禁止导出。",
        );
    } else {
        set(hwnd, 150, &names);
    }
    set(
        hwnd,
        151,
        if back {
            "离线预检  /  25 fps"
        } else {
            "PRO   /   25 fps"
        },
    );
}

fn init(hwnd: HWND) {
    let opt = STATE.with_borrow(|s| s.options.clone());
    unsafe {
        let icon = LoadIconW(GetModuleHandleW(null()), 10 as _);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
        DragAcceptFiles(hwnd, 1);
        let mut font = LOGFONTW::default();
        let handle = SendDlgItemMessageW(hwnd, 101, WM_GETFONT, 0, 0);
        if GetObjectW(
            handle as _,
            size_of::<LOGFONTW>() as i32,
            (&mut font as *mut LOGFONTW).cast(),
        ) > 0
        {
            font.lfHeight = font.lfHeight * 3 / 2;
            font.lfWeight = 600;
            let bold = CreateFontIndirectW(&font);
            STATE.with_borrow_mut(|s| s.title_font = bold as isize);
            SendDlgItemMessageW(hwnd, 101, WM_SETFONT, bold as usize, 1);
        }
        for (i, on) in opt.formats.into_iter().chain([opt.rig]).enumerate() {
            CheckDlgButton(hwnd, 120 + i as i32, on as u32);
        }
    }
    unsafe {
        let caption = if HAS_MODEL {
            "MoCo 运镜转换器 · PRO 预演版"
        } else {
            ShowWindow(GetDlgItem(hwnd, 124), SW_HIDE);
            "MoCo 运镜转换器 · 纯摄像机版"
        };
        SetWindowTextW(hwnd, wide(caption).as_ptr());
    }
    for (id, value) in [(130, "1920"), (131, "1080"), (132, "35"), (133, "36")] {
        set(hwnd, id, value);
    }
    set(
        hwnd,
        150,
        "脚本可直接导出。生成工程会调用本机的 Blender 或 AE。\r\n遇到同名文件会自动编号，原文件保持不变。",
    );
    refresh(hwnd);
    select(hwnd, opt.files);
}

fn start(hwnd: HWND) {
    let mut opt = STATE.with_borrow(|s| s.options.clone());
    opt.formats = std::array::from_fn(|i| checked(hwnd, 120 + i as i32));
    opt.rig = HAS_MODEL && checked(hwnd, 124);
    opt.width = text(hwnd, 130).trim().parse().unwrap_or_default();
    opt.height = text(hwnd, 131).trim().parse().unwrap_or_default();
    opt.lens = text(hwnd, 132).trim().parse().unwrap_or_default();
    opt.sensor = text(hwnd, 133).trim().parse().unwrap_or_default();
    if opt.reverse.enabled {
        opt.reverse.shot = text(hwnd, 169).trim().into();
        opt.reverse.rail = text(hwnd, 171).trim().into();
        opt.reverse.write = checked(hwnd, 172);
    }
    if let Err(e) = opt.validate() {
        set(hwnd, 150, &e);
        return;
    }
    let (tx, rx) = mpsc::channel();
    STATE.with_borrow_mut(|s| {
        s.log.clear();
        s.updates = Some(rx);
    });
    for id in [
        1, 111, 113, 120, 121, 122, 123, 124, 130, 131, 132, 133, 141, 143, 152, 162, 163, 166,
        167, 169, 171, 172,
    ] {
        enable(hwnd, id, false);
    }
    set(hwnd, 150, "正在读取文件…");
    set(
        hwnd,
        151,
        if opt.reverse.enabled {
            "正在预检…"
        } else {
            "正在转换…"
        },
    );
    set(
        hwnd,
        1,
        if opt.reverse.enabled {
            "预检中…"
        } else {
            "转换中…"
        },
    );
    unsafe {
        SetTimer(hwnd, 1, 100, None);
    }
    thread::spawn(move || {
        let ok = export::batch(opt, |event| {
            if let Some(msg) = event.line() {
                let _ = tx.send(Update::Line(msg));
            }
        });
        let _ = tx.send(Update::End(ok));
    });
}

fn tick(hwnd: HWND) {
    let mut done = None;
    let mut changed = false;
    let log = STATE.with_borrow_mut(|s| {
        let Some(rx) = s.updates.as_ref() else {
            return String::new();
        };
        loop {
            match rx.try_recv() {
                Ok(Update::Line(msg)) => {
                    s.log.push_str(&msg);
                    s.log.push_str("\r\n");
                    changed = true;
                }
                Ok(Update::End(ok)) => {
                    done = Some(ok);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    done = Some(false);
                    break;
                }
            }
        }
        if changed {
            s.log.clone()
        } else {
            String::new()
        }
    });
    if changed {
        set(hwnd, 150, &log);
        unsafe {
            let end = log.encode_utf16().count();
            SendDlgItemMessageW(hwnd, 150, EM_SETSEL, end, end as isize);
            SendDlgItemMessageW(hwnd, 150, EM_SCROLLCARET, 0, 0);
        }
    }
    if let Some(ok) = done {
        STATE.with_borrow_mut(|s| s.updates = None);
        unsafe {
            KillTimer(hwnd, 1);
        }
        for id in [
            111, 113, 120, 121, 122, 123, 130, 131, 132, 133, 141, 143, 162, 166, 169,
        ] {
            enable(hwnd, id, true);
        }
        set(hwnd, 1, "开始转换");
        set(
            hwnd,
            151,
            if STATE.with_borrow(|s| s.options.reverse.enabled) {
                if !ok {
                    "未导出 EMILY"
                } else if checked(hwnd, 172) {
                    "已写出离线轨迹"
                } else {
                    "已生成预检报告"
                }
            } else if ok {
                "转换完成"
            } else {
                "部分或全部未完成"
            },
        );
        unsafe {
            CheckDlgButton(hwnd, 172, 0);
        }
        refresh(hwnd);
    }
}

fn pick_host(hwnd: HWND, blender: bool) {
    let name = if blender {
        "blender.exe"
    } else {
        "AfterFX.com"
    };
    let extensions: &[&str] = if blender { &["exe"] } else { &["com", "exe"] };
    let Some(path) = rfd::FileDialog::new()
        .set_title(format!("选择 {name}"))
        .add_filter(name, extensions)
        .pick_file()
    else {
        return;
    };
    let path = if !blender
        && path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("AfterFX.exe"))
    {
        path.with_extension("com")
    } else {
        path
    };
    if !path.is_file()
        || !path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    {
        set(hwnd, 150, &format!("请指定已安装的 {name}"));
        return;
    }
    STATE.with_borrow_mut(|s| {
        if blender {
            s.options.blender = Some(path)
        } else {
            s.options.ae = Some(path)
        }
    });
    refresh(hwnd);
}

fn command(hwnd: HWND, id: i32) {
    if busy() {
        return;
    }
    match id {
        1 => start(hwnd),
        2 => unsafe {
            EndDialog(hwnd, 0);
        },
        111 => {
            if let Some(files) = rfd::FileDialog::new()
                .add_filter("运镜文件或相机工程", &["ump", "emily", "blend", "aep"])
                .pick_files()
            {
                select(hwnd, files)
            }
        }
        113 => {
            if let Some(p) = rfd::FileDialog::new()
                .set_title("选择输出目录")
                .pick_folder()
            {
                STATE.with_borrow_mut(|s| s.options.output = Some(p));
                refresh(hwnd);
            }
        }
        120..=123 | 172 => refresh(hwnd),
        162 | 163 | 166 | 167 => {
            let reference = id < 165;
            let path = if id == 162 || id == 166 {
                let Some(p) = rfd::FileDialog::new()
                    .add_filter(
                        if reference {
                            "参考轨迹"
                        } else {
                            "现场参数"
                        },
                        &[if reference { "emily" } else { "json" }],
                    )
                    .pick_file()
                else {
                    return;
                };
                Some(p)
            } else {
                None
            };
            STATE.with_borrow_mut(|s| {
                if reference {
                    s.options.reverse.reference = path;
                } else {
                    s.options.reverse.profile = path;
                }
            });
            if reference {
                set(hwnd, 171, "");
            }
            unsafe {
                CheckDlgButton(hwnd, 172, 0);
            }
            refresh(hwnd);
        }
        141 | 143 => pick_host(hwnd, id == 141),
        152 => {
            let dest = STATE.with_borrow(|s| {
                s.options
                    .output
                    .clone()
                    .or_else(|| s.options.files.first()?.parent().map(Path::to_owned))
            });
            if let Some(p) = dest.filter(|p| p.is_dir()) {
                unsafe {
                    ShellExecuteW(
                        hwnd,
                        wide("open").as_ptr(),
                        wide(&p.to_string_lossy()).as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
        }
        _ => (),
    }
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, _lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => init(hwnd),
        WM_COMMAND if wp >> 16 == 0 => command(hwnd, (wp & 65535) as i32),
        WM_TIMER => tick(hwnd),
        WM_DROPFILES => unsafe {
            let drop = wp as HDROP;
            let mut files = vec![];
            if !busy() {
                for i in 0..DragQueryFileW(drop, u32::MAX, null_mut(), 0) {
                    let n = DragQueryFileW(drop, i, null_mut(), 0);
                    let mut buf = vec![0; n as usize + 1];
                    DragQueryFileW(drop, i, buf.as_mut_ptr(), n + 1);
                    files.push(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])));
                }
            }
            DragFinish(drop);
            select(hwnd, files);
        },
        WM_CLOSE => {
            if busy() {
                set(hwnd, 151, "转换完成后可关闭")
            } else {
                unsafe {
                    EndDialog(hwnd, 0);
                }
            }
        }
        WM_DESTROY => STATE.with_borrow(|s| unsafe {
            DeleteObject(s.title_font as _);
        }),
        _ => return 0,
    }
    1
}

pub fn run(opt: Options) {
    STATE.with_borrow_mut(|s| s.options = opt);
    unsafe {
        if DialogBoxParamW(
            GetModuleHandleW(null()),
            100 as _,
            null_mut(),
            Some(dialog),
            0,
        ) == -1
        {
            MessageBoxW(
                null_mut(),
                wide("无法打开转换窗口").as_ptr(),
                wide("MoCo").as_ptr(),
                MB_ICONERROR,
            );
        }
    }
}

#[cfg(test)]
#[test]
fn native_dialog_drop_and_convert() {
    use std::fs;
    use windows_sys::Win32::{
        System::Memory::{GMEM_FIXED, GlobalAlloc},
        UI::Input::KeyboardAndMouse::IsWindowEnabled,
    };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("移动 镜头.emily");
    fs::write(
        &src,
        "[HEADER]\nNUM_EXT_JOINTS=6\n[RECORDS]\n0 1 2 3 4 5 6 100 0 0 0 0 0 0\n[END]",
    )
    .unwrap();
    let paths = wide(&format!("{}\0{}\0", src.display(), src.display()));
    // Exercise the real dialog resource and handlers in a hidden, modeless window.
    unsafe {
        let hwnd = CreateDialogParamW(
            GetModuleHandleW(null()),
            100 as _,
            null_mut(),
            Some(dialog),
            0,
        );
        assert!(!hwnd.is_null(), "{}", std::io::Error::last_os_error());
        let enabled = |id| IsWindowEnabled(GetDlgItem(hwnd, id)) != 0;
        let click = |id| SendDlgItemMessageW(hwnd, id, BM_CLICK, 0, 0);
        assert!(!enabled(1));
        let bytes = size_of::<DROPFILES>();
        let drop = GlobalAlloc(GMEM_FIXED, bytes + size_of_val(&paths[..]));
        assert!(!drop.is_null());
        drop.cast::<DROPFILES>().write(DROPFILES {
            pFiles: bytes as u32,
            fWide: 1,
            ..Default::default()
        });
        std::ptr::copy_nonoverlapping(
            paths.as_ptr(),
            drop.cast::<u8>().add(bytes).cast(),
            paths.len(),
        );
        SendMessageW(hwnd, WM_DROPFILES, drop as _, 0);
        assert!(text(hwnd, 110).contains("已选择 2 个文件"));
        assert!(enabled(1) && checked(hwnd, 120));
        click(122);
        assert_eq!(enabled(124), HAS_MODEL);
        click(122);
        assert!(!enabled(124));
        click(121);
        set(hwnd, 132, "0");
        click(1);
        assert!(!busy() && text(hwnd, 150).contains("焦距"));
        set(hwnd, 132, "35");
        click(1);
        assert!(busy() && !enabled(1));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while busy() {
            assert!(std::time::Instant::now() < deadline);
            let mut msg = MSG::default();
            assert!(GetMessageW(&mut msg, hwnd, 0, 0) > 0);
            DispatchMessageW(&msg);
        }
        assert!(enabled(1));
        assert_eq!(text(hwnd, 151), "转换完成");
        assert!(src.with_extension("jsx").is_file());
        assert!(dir.path().join("移动 镜头 (2).py").is_file());
        let project = dir.path().join("轨迹.blend");
        let visible = |id| GetWindowLongW(GetDlgItem(hwnd, id), GWL_STYLE) as u32 & WS_VISIBLE != 0;
        select(hwnd, vec![project.clone()]);
        assert!(visible(171) && !visible(120) && !enabled(172) && enabled(1));
        assert_eq!(text(hwnd, 1), "开始预检");
        set(hwnd, 169, "0");
        click(1);
        assert!(!busy() && text(hwnd, 150).contains("序号"));
        STATE.with_borrow_mut(|s| s.options.reverse.profile = Some(dir.path().join("site.json")));
        refresh(hwnd);
        assert!(enabled(172));
        click(172);
        assert!(checked(hwnd, 172) && text(hwnd, 1) == "检查并导出");
        select(hwnd, vec![project.with_extension("aep")]);
        assert!(!checked(hwnd, 172) && !enabled(172) && text(hwnd, 169).is_empty());
        select(hwnd, vec![src]);
        assert!(!visible(171) && visible(120) && text(hwnd, 1) == "开始转换");
        DestroyWindow(hwnd);
    }
}
