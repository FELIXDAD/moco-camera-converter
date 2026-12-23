//! The window shared by Windows and macOS. `ui/index.html` draws every control;
//! this file owns the native window, the file dialogs and the worker thread.
//! The page is embedded and can only reach the commands in `command` below.
use crate::{
    export::{self, Event as Progress, HAS_MODEL, Options},
    fiz, host, reverse,
};
use serde_json::{Value, json};
use std::{borrow::Cow, path::PathBuf, thread};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Theme, Window, WindowBuilder},
};
use wry::{DragDropEvent, WebContext, WebViewBuilder, http};

const PAGE: &str = include_str!("../ui/index.html");
const TITLE: &str = "MoCo 运镜转换器";

enum Message {
    Command(String),
    Page(Value),
    Progress(Progress),
    End(bool),
    #[cfg_attr(windows, allow(dead_code))]
    Quit,
}

fn edition() -> &'static str {
    if HAS_MODEL {
        "PRO 预演版"
    } else {
        "纯摄像机版"
    }
}

fn text(path: &Option<PathBuf>) -> Value {
    path.as_ref().map(|p| p.display().to_string()).into()
}

fn paths(list: &[PathBuf]) -> Vec<String> {
    list.iter().map(|p| p.display().to_string()).collect()
}

fn options(v: &Value, found: &Options) -> Options {
    let path = |key: &str| v[key].as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
    let number = |key: &str| v[key].as_str().unwrap_or_default().trim().to_owned();
    let back = v["reverse"] == true;
    Options {
        files: v["files"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default(),
        output: path("output"),
        blender: path("blender").or_else(|| found.blender.clone()),
        ae: path("ae").or_else(|| found.ae.clone()),
        formats: std::array::from_fn(|i| v["formats"][i] == true),
        rig: HAS_MODEL && v["rig"] == true,
        // An unreadable number becomes 0 and is refused by `validate`.
        width: number("width").parse().unwrap_or_default(),
        height: number("height").parse().unwrap_or_default(),
        lens: number("lens").parse().unwrap_or_default(),
        sensor: number("sensor").parse().unwrap_or_default(),
        reverse: reverse::Settings {
            enabled: back,
            reference: path("reference"),
            profile: path("profile"),
            shot: number("shot"),
            rail: number("rail"),
            write: back && v["write"] == true,
        },
    }
}

struct App {
    window: Window,
    found: Options,
    busy: bool,
    ready: bool,
    proxy: EventLoopProxy<Message>,
}

impl App {
    fn dialog(&self, title: &str) -> rfd::FileDialog {
        rfd::FileDialog::new()
            .set_title(title)
            .set_parent(&self.window)
    }

    /// Runs one request of the page and returns what to send back.
    fn command(&mut self, v: &Value) -> Option<Value> {
        let name = v["cmd"].as_str()?;
        if self.busy && name != "reveal" && name != "ready" {
            return None;
        }
        Some(match name {
            "ready" => {
                self.ready = true;
                self.window.set_visible(true);
                self.window.set_focus();
                json!({"type": "init", "version": env!("CARGO_PKG_VERSION"),
                    "edition": edition(), "has_model": HAS_MODEL,
                    "platform": if cfg!(windows) { "windows" } else { "macos" },
                    "ae_direct": host::AE_DIRECT, "ae_note": host::AE_UNAVAILABLE,
                    "blender_name": host::BLENDER, "ae_name": host::AE,
                    "blender": text(&self.found.blender), "ae": text(&self.found.ae),
                    "formats": self.found.formats, "notice": reverse::WARNING,
                    "files": paths(&self.found.files)})
            }
            "pick_files" => {
                let files = self
                    .dialog("选择运镜文件或相机工程")
                    .add_filter("运镜文件或相机工程", &["ump", "emily", "blend", "aep"])
                    .pick_files()?;
                json!({"type": "files", "paths": paths(&files)})
            }
            "pick_folder" => {
                let folder = self.dialog("选择输出目录").pick_folder()?;
                json!({"type": "output", "path": folder.display().to_string()})
            }
            "pick_reference" => {
                let file = self
                    .dialog("选择同镜头的参考 EMILY")
                    .add_filter("参考轨迹", &["emily"])
                    .pick_file()?;
                json!({"type": "reference", "path": file.display().to_string()})
            }
            "pick_profile" => {
                let file = self
                    .dialog("选择现场参数")
                    .add_filter("现场参数", &["json"])
                    .pick_file()?;
                json!({"type": "profile", "info": fiz::info(&file)})
            }
            "profile" => {
                json!({"type": "profile", "info": fiz::info(&PathBuf::from(v["path"].as_str()?))})
            }
            "pick_host" => {
                let blender = v["which"] == "blender";
                let name = if blender { host::BLENDER } else { host::AE };
                let dialog = self.dialog(&format!("选择 {name}"));
                let dialog = if cfg!(windows) {
                    dialog.add_filter(
                        name,
                        if blender {
                            &["exe"][..]
                        } else {
                            &["com", "exe"]
                        },
                    )
                } else {
                    dialog.add_filter(name, &["app"])
                };
                match host::resolve(dialog.pick_file()?, blender) {
                    Ok(path) => {
                        let slot = if blender {
                            &mut self.found.blender
                        } else {
                            &mut self.found.ae
                        };
                        *slot = Some(path.clone());
                        json!({"type": "host", "which": v["which"],
                            "path": path.display().to_string()})
                    }
                    Err(e) => json!({"type": "toast", "text": e}),
                }
            }
            "reveal" => {
                host::reveal(&PathBuf::from(v["path"].as_str()?));
                return None;
            }
            "fiz_load" => {
                let base = v["base"].as_str().map(PathBuf::from);
                match fiz::load(base.as_deref()) {
                    Ok(list) => json!({"type": "fiz", "fiz": list, "base": v["base"]}),
                    Err(e) => json!({"type": "toast", "text": e}),
                }
            }
            "fiz_save" => {
                let base = v["base"].as_str().map(PathBuf::from);
                if let Err(e) = fiz::check(&v["fiz"]) {
                    return Some(json!({"type": "fiz_checked", "error": e}));
                }
                let folder = match base {
                    Some(_) => None,
                    None => Some(self.dialog("选择新现场参数的保存位置").pick_folder()?),
                };
                match fiz::save(base.as_deref(), folder.as_deref(), &v["fiz"]) {
                    Ok(path) => json!({"type": "fiz_saved", "info": fiz::info(&path)}),
                    Err(e) => json!({"type": "fiz_checked", "error": e}),
                }
            }
            "run" => {
                let opt = options(&v["options"], &self.found);
                if let Err(text) = opt.validate() {
                    return Some(json!({"type": "invalid", "text": text}));
                }
                self.busy = true;
                let proxy = self.proxy.clone();
                thread::spawn(move || {
                    let ok = export::batch(opt, |e| {
                        let _ = proxy.send_event(Message::Progress(e));
                    });
                    let _ = proxy.send_event(Message::End(ok));
                });
                json!({"type": "started"})
            }
            _ => return None,
        })
    }
}

#[cfg(target_os = "macos")]
fn menu(proxy: EventLoopProxy<Message>) -> muda::Menu {
    use muda::{
        AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem as Item, Submenu,
        accelerator::{Accelerator, Code, Modifiers},
    };
    let about = AboutMetadata {
        name: Some(TITLE.into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        comments: Some(format!("{} · 仅离线转换，不连接设备", edition())),
        ..Default::default()
    };
    let quit = MenuItem::with_id(
        "quit",
        format!("退出 {TITLE}"),
        true,
        Some(Accelerator::new(Modifiers::META, Code::KeyQ)),
    );
    let app = Submenu::with_items(
        TITLE,
        true,
        &[
            &Item::about(Some(&format!("关于 {TITLE}")), Some(about)),
            &Item::separator(),
            &Item::hide(Some(&format!("隐藏 {TITLE}"))),
            &Item::hide_others(Some("隐藏其他")),
            &Item::show_all(Some("全部显示")),
            &Item::separator(),
            &quit,
        ],
    )
    .unwrap();
    let edit = Submenu::with_items(
        "编辑",
        true,
        &[
            &Item::undo(Some("撤销")),
            &Item::redo(Some("重做")),
            &Item::separator(),
            &Item::cut(Some("剪切")),
            &Item::copy(Some("拷贝")),
            &Item::paste(Some("粘贴")),
            &Item::select_all(Some("全选")),
        ],
    )
    .unwrap();
    let window = Submenu::with_items(
        "窗口",
        true,
        &[&Item::minimize(Some("最小化")), &Item::zoom(Some("缩放"))],
    )
    .unwrap();
    let menu = Menu::with_items(&[&app, &edit, &window]).unwrap();
    menu.init_for_nsapp();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        if e.id() == "quit" {
            let _ = proxy.send_event(Message::Quit);
        }
    })));
    menu
}

/// `--bg` of the page.
fn background(theme: Theme) -> (u8, u8, u8, u8) {
    match theme {
        Theme::Dark => (0x1e, 0x1e, 0x1f, 255),
        _ => (255, 255, 255, 255),
    }
}

/// Opens the window. Returns the options if the system web view is missing, so
/// the caller can fall back.
pub fn run(found: Options) -> Result<(), Box<Options>> {
    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    let builder = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(640., 600.))
        .with_min_inner_size(LogicalSize::new(560., 480.))
        .with_visible(false);
    // The title bar takes the page colour, so the window reads as one sheet.
    #[cfg(target_os = "macos")]
    let builder = {
        use tao::platform::macos::WindowBuilderExtMacOS;
        builder.with_titlebar_transparent(true)
    };
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::IconExtWindows;
        builder.with_window_icon(tao::window::Icon::from_resource(10, None).ok())
    };
    let Ok(window) = builder.build(&event_loop) else {
        return Err(Box::new(found));
    };
    window.set_background_color(Some(background(window.theme())));
    let proxy = event_loop.create_proxy();
    #[cfg(target_os = "macos")]
    let _menu = menu(proxy.clone());

    // WebView2 keeps its profile in a folder. Keep it away from a portable EXE.
    let data = cfg!(windows).then(|| {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("MoCo Converter")
            .join("WebView2")
    });
    let mut context = WebContext::new(data);
    let origin = if cfg!(windows) {
        "http://moco.localhost/"
    } else {
        "moco://localhost/"
    };
    let (commands, drops) = (proxy.clone(), proxy.clone());
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_custom_protocol("moco".into(), |_, _| {
            http::Response::builder()
                .header("Content-Type", "text/html; charset=utf-8")
                .header(
                    "Content-Security-Policy",
                    "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:",
                )
                .body(Cow::Borrowed(PAGE.as_bytes()))
                .unwrap()
        })
        .with_url(origin)
        .with_navigation_handler(move |url| url == origin)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_ipc_handler(move |request| {
            let _ = commands.send_event(Message::Command(request.into_body()));
        })
        .with_drag_drop_handler(move |event| {
            let page = match event {
                DragDropEvent::Enter { .. } => json!({"type": "drag", "over": true}),
                DragDropEvent::Leave => json!({"type": "drag", "over": false}),
                DragDropEvent::Drop { paths: list, .. } => {
                    json!({"type": "files", "paths": paths(&list), "dropped": true})
                }
                _ => return true,
            };
            let _ = drops.send_event(Message::Page(page));
            true
        })
        .build(&window);
    let Ok(webview) = webview else {
        return Err(Box::new(found));
    };

    let mut app = App {
        window,
        found,
        busy: false,
        ready: false,
        proxy,
    };
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let send = |v: Value| {
            let _ = webview.evaluate_script(&format!("moco.receive({v})"));
        };
        match event {
            Event::UserEvent(Message::Command(body)) => {
                if let Some(reply) = serde_json::from_str(&body)
                    .ok()
                    .and_then(|v| app.command(&v))
                {
                    send(reply);
                }
            }
            Event::UserEvent(Message::Page(v)) => send(v),
            Event::UserEvent(Message::Progress(e)) => {
                send(json!({"type": "progress", "line": e.line(), "event": e}))
            }
            Event::UserEvent(Message::End(ok)) => {
                app.busy = false;
                send(json!({"type": "end", "ok": ok}));
            }
            Event::WindowEvent {
                event: WindowEvent::ThemeChanged(theme),
                ..
            } => app.window.set_background_color(Some(background(theme))),
            // Files opened from Finder or dropped on the Dock icon.
            Event::Opened { urls } => {
                let list: Vec<_> = urls.iter().filter_map(|u| u.to_file_path().ok()).collect();
                if app.ready {
                    send(json!({"type": "files", "paths": paths(&list), "dropped": true}));
                } else {
                    app.found.files.extend(list);
                }
            }
            Event::UserEvent(Message::Quit)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if app.busy {
                    // A background host is still writing. Leaving now would orphan it.
                    send(json!({"type": "toast", "text": "正在处理，完成后可关闭"}));
                } else {
                    *flow = ControlFlow::Exit;
                }
            }
            _ => (),
        }
    })
}
