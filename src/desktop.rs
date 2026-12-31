//! 桌面界面：主窗口和小浮窗。只在 Windows 上编译。
use crate::fsx;
use crate::intake::Outcome;
use crate::web::{self, App, Note};
use muda::{ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon, Window, WindowBuilder};
use wry::{DragDropEvent, NewWindowResponse, WebContext, WebView, WebViewBuilder};

enum Ev {
    Note(Note),
    Ipc(String),
    Drag(bool, bool),
    Drop(bool, Vec<String>),
    Menu(String),
}

const SIZE: (f64, f64) = (136.0, 112.0);

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(h: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
    fn AllowSetForegroundWindow(pid: u32) -> i32;
}

pub fn alert(text: &str) {
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe { MessageBoxW(0, w(text).as_ptr(), w("工作文件管理").as_ptr(), 0x30) };
}

/// 允许已经在运行的那个程序把窗口放到最前面。
pub fn allow_front() {
    unsafe { AllowSetForegroundWindow(u32::MAX) };
}

struct Prefs {
    file: Option<PathBuf>,
    pos: Option<(i32, i32)>,
    show: bool,
}
impl Prefs {
    fn load(file: Option<PathBuf>) -> Self {
        let v: Value = file.as_ref().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let n = |k: &str| v[k].as_i64().map(|x| x as i32);
        Prefs { file, pos: n("x").zip(n("y")), show: v["show"].as_bool().unwrap_or(true) }
    }
    fn save(&self) {
        let Some(p) = &self.file else { return };
        let _ = p.parent().map(std::fs::create_dir_all);
        let _ = fsx::write_atomic(p, json!({ "x": self.pos.map(|p| p.0), "y": self.pos.map(|p| p.1), "show": self.show }).to_string().as_bytes());
    }
}

fn on_drag(tx: EventLoopProxy<Ev>, float: bool) -> impl Fn(DragDropEvent) -> bool + 'static {
    move |e| {
        let _ = match e {
            DragDropEvent::Enter { .. } => tx.send_event(Ev::Drag(float, true)),
            DragDropEvent::Leave => tx.send_event(Ev::Drag(float, false)),
            DragDropEvent::Drop { paths, .. } => tx.send_event(Ev::Drop(float, paths.iter().map(|p| fsx::plain(p)).collect())),
            _ => Ok(()),
        };
        true
    }
}

fn js(v: &WebView, f: &str, a: Value) {
    // 页面没准备好时没有这个函数，忽略即可；页面打开后会自己来取状态
    let _ = v.evaluate_script(&format!("window.{f}&&window.{f}({a})"));
}

/// 小浮窗放在记住的位置；屏幕换了、位置看不见时放回主屏幕右下角。
fn place(w: &Window, saved: Option<(i32, i32)>) {
    let s = w.outer_size();
    let seen = |(x, y): (i32, i32)| {
        let (cx, cy) = (x + s.width as i32 / 2, y + s.height as i32 / 2);
        w.available_monitors().any(|m| {
            let (p, z) = (m.position(), m.size());
            cx >= p.x && cy >= p.y && cx < p.x + z.width as i32 && cy < p.y + z.height as i32
        })
    };
    let at = saved.filter(|p| seen(*p)).or_else(|| {
        let m = w.primary_monitor()?;
        let (p, z, k) = (m.position(), m.size(), m.scale_factor());
        Some((p.x + z.width as i32 - s.width as i32 - (28.0 * k) as i32, p.y + z.height as i32 - s.height as i32 - (90.0 * k) as i32))
    });
    if let Some((x, y)) = at {
        w.set_outer_position(PhysicalPosition::new(x, y));
    }
}

struct Ui {
    main: Window,
    main_v: WebView,
    float: Window,
    float_v: WebView,
    menu: Menu,
    _ctx: WebContext,
}

fn build(app: &Arc<App>, el: &EventLoop<Ev>) -> Result<Ui, String> {
    let e = |x: &dyn std::fmt::Display| x.to_string();
    let icon = Icon::from_rgba(include_bytes!("../assets/icon.rgba").to_vec(), 64, 64).ok();
    let mut ctx = WebContext::new(Some(crate::loader::data_dir().join("webview")));
    let url = format!("http://127.0.0.1:{}/", app.port);
    let main = WindowBuilder::new()
        .with_title("工作文件管理")
        .with_inner_size(LogicalSize::new(1240.0, 800.0))
        .with_min_inner_size(LogicalSize::new(820.0, 520.0))
        .with_window_icon(icon.clone())
        .with_taskbar_icon(icon.clone())
        .with_visible(false)
        .build(el)
        .map_err(|x| e(&x))?;
    let (tx, home) = (el.create_proxy(), url.clone());
    let main_v = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url(&url)
        .with_clipboard(true)
        .with_hotkeys_zoom(true)
        .with_navigation_handler(move |u| u.starts_with(&home))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |r| {
            let _ = tx.send_event(Ev::Ipc(r.body().clone()));
        })
        .with_drag_drop_handler(on_drag(el.create_proxy(), false))
        .build(&main)
        .map_err(|x| e(&x))?;
    let float = WindowBuilder::new()
        .with_title("拖入整理")
        .with_inner_size(LogicalSize::new(SIZE.0, SIZE.1))
        .with_decorations(false)
        .with_undecorated_shadow(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_always_on_top(true)
        .with_skip_taskbar(true)
        .with_focused(false)
        .with_window_icon(icon)
        .with_visible(false)
        .build(el)
        .map_err(|x| e(&x))?;
    let tx = el.create_proxy();
    let float_v = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_html(include_str!("../assets/float.html"))
        .with_transparent(true)
        .with_focused(false)
        .with_navigation_handler(|u| !u.starts_with("http"))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |r| {
            let _ = tx.send_event(Ev::Ipc(r.body().clone()));
        })
        .with_drag_drop_handler(on_drag(el.create_proxy(), true))
        .build(&float)
        .map_err(|x| e(&x))?;
    let menu = Menu::new();
    let item = |id: &str, t: &str| MenuItem::with_id(id, t, true, None);
    menu.append_items(&[&item("open", "打开主窗口"), &item("hide", "隐藏浮窗"), &PredefinedMenuItem::separator(), &item("quit", "退出程序")]).map_err(|x| e(&x))?;
    Ok(Ui { main, main_v, float, float_v, menu, _ctx: ctx })
}

fn summary(o: &Outcome) -> Value {
    json!({ "moved": o.moved.len(), "pending": o.pending.len(), "same": o.same.len(), "skipped": o.skipped.len() })
}

/// 正常情况下不返回，关闭程序时直接结束。窗口建不起来才返回原因。
pub fn run(app: Arc<App>, prefs: Option<PathBuf>) -> Result<(), String> {
    let el = EventLoopBuilder::<Ev>::with_user_event().build();
    let ui = build(&app, &el)?;
    let tx = el.create_proxy();
    *app.notify.lock().unwrap() = Some(Box::new(move |n| {
        let _ = tx.send_event(Ev::Note(n));
    }));
    let tx = el.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        let _ = tx.send_event(Ev::Menu(e.id.0.clone()));
    })));
    let mut p = Prefs::load(prefs);
    let mut quitting = false;
    el.run(move |ev, _, flow| {
        let show = || {
            ui.main.set_visible(true);
            ui.main.set_minimized(false);
            ui.main.set_focus();
            js(&ui.main_v, "nativeSync", json!(null));
        };
        let set_float = |p: &mut Prefs, on: bool| {
            p.show = on;
            p.save();
            ui.float.set_visible(on);
            js(&ui.main_v, "nativeFloat", json!(on));
        };
        if !quitting {
            *flow = ControlFlow::Wait;
        }
        match ev {
            Event::NewEvents(StartCause::Init) => {
                place(&ui.float, p.pos);
                ui.float.set_visible(p.show);
                show();
            }
            Event::WindowEvent { window_id, event, .. } if window_id == ui.main.id() => {
                if let WindowEvent::CloseRequested = event {
                    // 浮窗还在就只收起主窗口，否则退出
                    ui.main.set_visible(false);
                    quitting |= !p.show;
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => set_float(&mut p, false),
            Event::WindowEvent { event: WindowEvent::Moved(at), .. } => p.pos = Some((at.x, at.y)),
            Event::UserEvent(Ev::Drag(true, on)) => js(&ui.float_v, "over", json!(on)),
            Event::UserEvent(Ev::Drag(false, on)) => js(&ui.main_v, "nativeDrag", json!(on)),
            Event::UserEvent(Ev::Drop(false, l)) => js(&ui.main_v, "nativeDrop", json!(l)),
            Event::UserEvent(Ev::Drop(true, l)) => {
                js(&ui.float_v, "over", json!(false));
                if !l.is_empty() {
                    if let Err(e) = web::take_paths(&app, l) {
                        js(&ui.float_v, "fail", json!(e));
                        show();
                    }
                }
            }
            Event::UserEvent(Ev::Ipc(m)) => match m.as_str() {
                "open" => show(),
                "drag" => drop(ui.float.drag_window()),
                "moved" => p.save(),
                "menu" => unsafe {
                    ui.menu.show_context_menu_for_hwnd(ui.float.hwnd(), None);
                },
                "float" => {
                    let on = !p.show;
                    set_float(&mut p, on)
                }
                "ready" => js(&ui.main_v, "nativeFloat", json!(p.show)),
                _ => {}
            },
            Event::UserEvent(Ev::Menu(m)) => match m.as_str() {
                "open" => show(),
                "hide" => {
                    set_float(&mut p, false);
                    // 两个窗口都看不见时用户就找不到程序了
                    if !ui.main.is_visible() {
                        show();
                    }
                }
                _ => quitting = true,
            },
            Event::UserEvent(Ev::Note(n)) => match n {
                Note::Show => show(),
                Note::Quit => quitting = true,
                Note::Busy => js(&ui.float_v, "busy", json!(null)),
                Note::Done(r) => {
                    match &r {
                        Ok(o) => js(&ui.float_v, "done", summary(o)),
                        Err(e) => js(&ui.float_v, "fail", json!(e)),
                    }
                    js(&ui.main_v, "nativeSync", json!(null));
                }
            },
            _ => {}
        }
        if quitting {
            ui.main.set_visible(false);
            ui.float.set_visible(false);
            // 正在复制或归档时等它做完再退出
            *flow = if app.busy.load(Ordering::SeqCst) || app.prog.lock().is_ok_and(|p| p.queued > 0) {
                ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(200))
            } else {
                p.save();
                ControlFlow::Exit
            };
        }
    })
}
