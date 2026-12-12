//! NEONTASKS — a neon task manager that also tells you where every process came from.
mod neondock;
mod model;
mod monitor;
pub mod origin;
#[cfg(not(windows))]
#[path = "plat_mac.rs"]
mod plat;
#[cfg(windows)]
#[path = "plat_win.rs"]
mod plat;

pub use plat::wait_for_exit;

use model::*;
use monitor::shared;
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;

// ───────────── settings ─────────────

fn data_dir() -> PathBuf {
    std::env::var_os("NEONTASKS_DATA").map(PathBuf::from).unwrap_or_else(|| dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("NeonTasks"))
}
fn load_settings() -> Settings {
    std::fs::read_to_string(data_dir().join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}
fn store_settings(s: &Settings) -> Result<(), String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("settings.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(s).unwrap()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("settings.json")).map_err(|e| e.to_string())
}

// ───────────── commands ─────────────

#[derive(Serialize)]
struct Boot {
    settings: Settings,
    admin: bool,
    platform: &'static str,
    cpu_name: String,
    gpu_name: String,
    history: Vec<SysSample>,
    alerts: Vec<AlertEvent>,
    latest: Option<Tick>,
    data_dir: String,
    version: &'static str,
    smoke_child: Option<u32>,
}

static SMOKE_CHILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

#[tauri::command(async)]
fn boot() -> Boot {
    let s = shared().lock();
    Boot {
        settings: s.settings.clone(),
        admin: plat::is_admin(),
        platform: if cfg!(windows) { "windows" } else { "macos" },
        cpu_name: s.cpu_name.clone(),
        gpu_name: s.gpu_name.clone(),
        history: s.history.iter().cloned().collect(),
        alerts: s.alerts.iter().cloned().collect(),
        latest: s.latest.as_deref().cloned(),
        data_dir: data_dir().to_string_lossy().to_string(),
        version: env!("CARGO_PKG_VERSION"),
        smoke_child: SMOKE_CHILD.get().copied(),
    }
}

#[derive(Serialize)]
struct Detail {
    row: Option<ProcRow>,
    cmd: String,
    cwd: String,
    chain: Vec<(u32, String)>,
    children: Vec<(u32, String)>,
    install: Install,
    signature: String,
    priority: String,
    services: Vec<String>,
    conns: Vec<Conn>,
    hist: Vec<[f32; 3]>,
}

#[tauri::command(async)]
fn detail(pid: u32) -> Detail {
    let (tick, extra, hist) = {
        let s = shared().lock();
        (s.latest.clone(), s.extra.get(&pid).cloned().unwrap_or_default(), s.phist.get(&pid).map(|h| h.iter().cloned().collect()).unwrap_or_default())
    };
    let procs = tick.as_ref().map(|t| t.procs.as_slice()).unwrap_or(&[]);
    let row = procs.iter().find(|r| r.pid == pid).cloned();
    let lite: std::collections::HashMap<u32, origin::ProcLite> = procs.iter().map(|r| (r.pid, origin::ProcLite { ppid: r.ppid, name: &r.name, start: r.start })).collect();
    let chain = origin::chain(pid, &lite);
    let start = row.as_ref().map(|r| r.start).unwrap_or(0);
    let children = procs.iter().filter(|r| r.ppid == pid && r.pid != pid && r.start >= start).map(|r| (r.pid, r.name.clone())).collect();
    let exe = row.as_ref().map(|r| r.exe.clone()).unwrap_or_default();
    let install = monitor::install_of(&exe);
    let cached = shared().lock().sigs.get(&exe).cloned();
    let signature = cached.unwrap_or_else(|| {
        let s = plat::signature(&exe);
        shared().lock().sigs.insert(exe.clone(), s.clone());
        s
    });
    let services = plat::services(false).into_iter().filter(|s| s.pid == pid && pid > 0).map(|s| s.display).collect();
    let conns = plat::connections().into_iter().filter(|c| c.pid == pid).collect();
    Detail { row, cmd: extra.0, cwd: extra.1, chain, children, install, signature, priority: plat::get_priority(pid), services, conns, hist }
}

/// pid plus all of its descendants (children first).
fn tree_of(pid: u32) -> Vec<u32> {
    let tick = shared().lock().latest.clone();
    let Some(t) = tick else { return vec![pid] };
    let mut out = vec![];
    let mut stack = vec![pid];
    let mut seen = HashSet::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) {
            continue;
        }
        out.push(p);
        let start = t.procs.iter().find(|r| r.pid == p).map(|r| r.start).unwrap_or(0);
        for c in t.procs.iter().filter(|r| r.ppid == p && r.pid != p && r.start >= start) {
            stack.push(c.pid);
        }
    }
    out.reverse();
    out
}

#[tauri::command(async)]
fn end_process(pid: u32, tree: bool) -> Result<usize, String> {
    if pid == std::process::id() {
        return Err("That's NEONTASKS itself: use Quit instead".into());
    }
    let targets = if tree { tree_of(pid) } else { vec![pid] };
    let mut ended = 0;
    let mut last_err = None;
    for p in targets {
        match plat::terminate(p) {
            Ok(_) => ended += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if ended == 0 {
        return Err(last_err.unwrap_or_else(|| "Nothing was ended".into()));
    }
    Ok(ended)
}

#[tauri::command(async)]
fn set_priority(pid: u32, level: String) -> Result<String, String> {
    plat::set_priority(pid, &level)?;
    Ok(plat::get_priority(pid))
}

#[tauri::command(async)]
fn suspend(pid: u32, on: bool) -> Result<(), String> {
    if pid == std::process::id() {
        return Err("NEONTASKS can't suspend itself".into());
    }
    plat::suspend(pid, on)?;
    let mut s = shared().lock();
    if on {
        s.suspended.insert(pid);
    } else {
        s.suspended.remove(&pid);
    }
    Ok(())
}

#[tauri::command(async)]
fn open_location(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().reveal_item_in_dir(&path).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn search_online(app: AppHandle, query: String) -> Result<(), String> {
    let q: String = query.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    app.opener().open_url(format!("https://duckduckgo.com/?q={q}"), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn list_services() -> Vec<Service> {
    plat::services(true)
}

#[tauri::command(async)]
fn service_action(name: String, action: String) -> Result<(), String> {
    plat::service_control(&name, &action)
}

#[tauri::command(async)]
fn list_startup() -> Vec<StartupItem> {
    plat::startup_items()
        .into_iter()
        .map(|mut it| {
            if !it.exe.is_empty() && std::path::Path::new(&it.exe).exists() {
                it.meta = monitor::install_of(&it.exe).meta;
            }
            it
        })
        .collect()
}

#[tauri::command(async)]
fn set_startup(id: String, enabled: bool) -> Result<(), String> {
    plat::set_startup(&id, enabled)
}

#[tauri::command(async)]
fn list_connections() -> Vec<Conn> {
    plat::connections()
}

#[tauri::command(async)]
fn history() -> Vec<SysSample> {
    shared().lock().history.iter().cloned().collect()
}

#[tauri::command(async)]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    store_settings(&settings)?;
    let auto = settings.autostart;
    shared().lock().settings = settings;
    if std::env::var_os("NEONTASKS_NO_AUTOSTART").is_none() {
        let al = app.autolaunch();
        if al.is_enabled().unwrap_or(false) != auto {
            let _ = if auto { al.enable() } else { al.disable() };
        }
    }
    Ok(())
}

#[tauri::command(async)]
fn clear_alerts() {
    shared().lock().alerts.clear();
}

#[tauri::command(async)]
fn relaunch_admin(app: AppHandle) -> Result<(), String> {
    plat::relaunch_admin()?;
    app.exit(0);
    Ok(())
}

#[tauri::command(async)]
fn hide_window(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

#[tauri::command(async)]
fn quit(app: AppHandle) {
    neondock::shutdown();
    app.exit(0);
}

#[tauri::command(async)]
fn smoke_report(line: String) {
    println!("SMOKE {line}");
}

#[tauri::command(async)]
fn smoke_done(app: AppHandle, ok: bool) {
    println!("SMOKE done {}", if ok { "PASS" } else { "FAIL" });
    app.exit(if ok { 0 } else { 1 });
}

// ───────────── app ─────────────

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open NEONTASKS", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &sep, &quit_i])?;
    let mut b = TrayIconBuilder::with_id("main")
        .tooltip("NEONTASKS")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "open" => show(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

/// Maximize button: fills the screen minus any docked Neon panels (NeonDock).
#[tauri::command(async)]
fn toggle_max(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        neondock::toggle_max(&w);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    shared().lock().settings = load_settings();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--autostart"])))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            neondock::start(app.handle(), "neontasks", "main", neondock::Kind::Window, None, None);
            let h = app.handle().clone();
            let _ = build_tray(&h);
            let sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyT);
            let _ = h.global_shortcut().on_shortcut(sc, |app, _, ev| {
                if ev.state == ShortcutState::Pressed {
                    let a = app.clone();
                    std::thread::spawn(move || show(&a));
                }
            });
            if std::env::var("NEONTASKS_TEST").as_deref() == Ok("smoke") {
                // a harmless child for the UI to find, inspect and end
                let child = if cfg!(windows) {
                    let mut c = std::process::Command::new("ping");
                    c.args(["-n", "120", "127.0.0.1"]).stdout(std::process::Stdio::null());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                    }
                    c.spawn()
                } else {
                    std::process::Command::new("sleep").arg("120").spawn()
                };
                if let Ok(c) = child {
                    let _ = SMOKE_CHILD.set(c.id());
                }
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(90));
                    println!("SMOKE FAIL timeout");
                    std::process::exit(1);
                });
            }
            monitor::start(h.clone());
            let hidden = std::env::args().any(|a| a == "--autostart") && shared().lock().settings.start_hidden;
            if let Some(w) = app.get_webview_window("main") {
                if !hidden {
                    let _ = w.show();
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            toggle_max,
            boot,
            detail,
            end_process,
            set_priority,
            suspend,
            open_location,
            search_online,
            list_services,
            service_action,
            list_startup,
            set_startup,
            list_connections,
            history,
            save_settings,
            clear_alerts,
            relaunch_admin,
            hide_window,
            quit,
            smoke_report,
            smoke_done
        ])
        .run(tauri::generate_context!())
        .expect("error while running NEONTASKS");
}
