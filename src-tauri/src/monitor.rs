//! Background sampler: refreshes processes and system counters every tick, keeps history,
//! resolves origins (cached), evaluates alert rules and emits "tick" / "alert" to the UI.
use crate::model::*;
use crate::origin::{self, Ctx, ProcLite};
use crate::plat;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Gpus, Networks, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};
use tauri::{AppHandle, Emitter, Manager};

pub const HISTORY: usize = 300;
pub const PHISTORY: usize = 120;

#[derive(Default)]
pub struct Shared {
    pub latest: Option<Arc<Tick>>,
    pub history: VecDeque<SysSample>,
    /// pid -> [cpu %, mem MB, gpu %]
    pub phist: HashMap<u32, VecDeque<[f32; 3]>>,
    /// pid -> (command line, working dir)
    pub extra: HashMap<u32, (String, String)>,
    pub alerts: VecDeque<AlertEvent>,
    pub settings: Settings,
    pub suspended: HashSet<u32>,
    pub sigs: HashMap<String, String>,
    pub installs: HashMap<String, Install>,
    pub gpu_name: String,
    pub cpu_name: String,
}

pub fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared::default()))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn install_of(exe: &str) -> Install {
    if let Some(i) = shared().lock().installs.get(exe) {
        return i.clone();
    }
    let mut i = origin::install(exe);
    if !exe.is_empty() {
        i.meta = plat::file_meta(exe);
    }
    shared().lock().installs.insert(exe.to_string(), i.clone());
    i
}

struct AlertState {
    held: HashMap<(String, u32), f32>,
    fired: HashMap<(String, u32), u64>,
    prev: HashMap<u32, String>,
    first: bool,
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || run(app));
}

fn run(app: AppHandle) {
    let mut sys = System::new().expect("sysinfo");
    let mut nets = Networks::new_with_refreshed_list().ok();
    let users = Users::new_with_refreshed_list().ok();
    let mut gpu = plat::Gpu::new();
    let mut gpus = Gpus::new_with_refreshed_list().ok();
    let ncpu = {
        sys.refresh_cpu_all();
        sys.cpus().len().max(1) as f32
    };
    {
        let mut s = shared().lock();
        s.cpu_name = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
        s.gpu_name = gpus.as_ref().and_then(|g| g.iter().find_map(|x| x.model().map(str::to_string))).unwrap_or_default();
    }
    let boot = System::boot_time().unwrap_or(0);
    let kind = ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_disk_usage()
        .with_exe(UpdateKind::OnlyIfNotSet)
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .with_cwd(UpdateKind::OnlyIfNotSet)
        .with_user(UpdateKind::OnlyIfNotSet);
    let mut services: HashMap<u32, Vec<String>> = HashMap::new();
    let mut scheduler: Option<u32> = None;
    let mut startup: HashSet<String> = HashSet::new();
    let mut workspaces: Vec<(String, String)> = vec![];
    let mut windows: HashMap<u32, String> = HashMap::new();
    let mut launches: HashMap<(u32, u64), Launch> = HashMap::new();
    let mut ws_of: HashMap<(u32, u64), String> = HashMap::new();
    let mut alerts = AlertState { held: HashMap::new(), fired: HashMap::new(), prev: HashMap::new(), first: true };
    let mut n: u64 = 0;
    let mut last = Instant::now();
    loop {
        let interval = shared().lock().settings.interval_ms.clamp(500, 5000);
        std::thread::sleep(Duration::from_millis(interval).saturating_sub(last.elapsed().min(Duration::from_millis(interval))));
        let dt = last.elapsed().as_secs_f32().max(0.2);
        last = Instant::now();

        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        if n % 5 == 0 {
            services.clear();
            scheduler = None;
            for s in plat::services(false) {
                if s.pid > 0 {
                    if s.name.eq_ignore_ascii_case("Schedule") {
                        scheduler = Some(s.pid);
                    }
                    services.entry(s.pid).or_default().push(s.display);
                }
            }
        }
        if n % 30 == 0 {
            startup.clear();
            for it in plat::startup_items() {
                if it.enabled {
                    if !it.exe.is_empty() {
                        startup.insert(it.exe.to_lowercase());
                        if let Some(stem) = std::path::Path::new(&it.exe).file_stem() {
                            startup.insert(stem.to_string_lossy().to_lowercase());
                        }
                    }
                    startup.insert(it.name.to_lowercase());
                }
            }
            workspaces = origin::load_workspaces();
            ws_of.clear();
        }
        if n % 2 == 0 {
            windows = plat::windows();
        }

        let (gpu_sys, gpu_pid) = match gpu.as_mut() {
            Some(g) => {
                let (s, p) = g.sample();
                (Some(s), p)
            }
            None => {
                let u = gpus.as_mut().and_then(|g| {
                    g.refresh(false);
                    g.iter().filter_map(|x| x.usage()).reduce(f32::max)
                });
                (u, HashMap::new())
            }
        };

        let (mut rx, mut tx) = (0u64, 0u64);
        if let Some(nw) = nets.as_mut() {
            nw.refresh(true);
            for (_, d) in nw.iter() {
                rx += d.received();
                tx += d.transmitted();
            }
        }

        // lightweight view of every process for origin lookups
        let lite: HashMap<u32, ProcLite> = sys.processes().iter().map(|(pid, p)| (pid.as_u32(), ProcLite { ppid: p.parent().map(|x| x.as_u32()).unwrap_or(0), name: p.name().to_str().unwrap_or(""), start: p.start_time() })).collect();
        let ctx = Ctx { procs: &lite, services: &services, scheduler_pid: scheduler, startup: &startup, boot_time: boot };

        let mut budget = 40;
        let mut rows = Vec::with_capacity(lite.len());
        let (mut dr, mut dw) = (0u64, 0u64);
        let suspended = shared().lock().suspended.clone();
        let mut new_extra: Vec<(u32, (String, String))> = vec![];
        for (pid, p) in sys.processes() {
            let pid = pid.as_u32();
            let exe = p.exe().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
            let start = p.start_time();
            let key = (pid, start);
            let du = p.disk_usage();
            dr += du.read_bytes;
            dw += du.written_bytes;
            let inst = {
                let cached = shared().lock().installs.get(&exe).cloned();
                match cached {
                    Some(i) => i,
                    None if budget > 0 => {
                        budget -= 1;
                        install_of(&exe)
                    }
                    None => origin::install(&exe),
                }
            };
            let launch = launches.entry(key).or_insert_with(|| origin::launch(pid, &exe, &ctx)).clone();
            let cwd = p.cwd().map(|c| c.to_string_lossy().to_string()).unwrap_or_default();
            let ws = ws_of.entry(key).or_insert_with(|| origin::workspace_of(&exe, &cwd, &workspaces)).clone();
            if n % 10 == 0 || !shared().lock().extra.contains_key(&pid) {
                let cmd = p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
                new_extra.push((pid, (cmd.chars().take(4000).collect(), cwd)));
            }
            let name = p.name().to_string_lossy().to_string();
            rows.push(ProcRow {
                pid,
                ppid: p.parent().map(|x| x.as_u32()).unwrap_or(0),
                desc: if inst.meta.description.is_empty() { name.trim_end_matches(".exe").to_string() } else { inst.meta.description.clone() },
                name,
                exe,
                cpu: if pid == 0 { 0.0 } else { p.cpu_usage() / ncpu },
                mem: p.memory(),
                disk_r: (du.read_bytes as f32 / dt) as u64,
                disk_w: (du.written_bytes as f32 / dt) as u64,
                gpu: *gpu_pid.get(&pid).unwrap_or(&0.0),
                start,
                user: p.user_id().and_then(|u| users.as_ref().and_then(|us| us.get_user_by_id(u))).map(|u| u.name().to_string()).unwrap_or_default(),
                suspended: suspended.contains(&pid),
                window: windows.get(&pid).cloned().unwrap_or_default(),
                cat: inst.cat.clone(),
                app: inst.app.clone(),
                company: inst.meta.company.clone(),
                launch: launch.kind,
                launch_label: launch.label,
                ws,
            });
        }
        let alive: HashSet<u32> = rows.iter().map(|r| r.pid).collect();
        launches.retain(|(p, _), _| alive.contains(p));
        ws_of.retain(|(p, _), _| alive.contains(p));

        let sample = SysSample {
            t: now(),
            cpu: sys.global_cpu_usage(),
            cores: sys.cpus().iter().map(|c| c.usage()).collect(),
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory(),
            swap_used: sys.used_swap(),
            swap_total: sys.total_swap(),
            gpu: gpu_sys,
            disk_r: (dr as f32 / dt) as u64,
            disk_w: (dw as f32 / dt) as u64,
            net_rx: (rx as f32 / dt) as u64,
            net_tx: (tx as f32 / dt) as u64,
            procs: rows.len(),
            uptime: System::uptime().unwrap_or(0),
        };

        let fired = eval_alerts(&mut alerts, &sample, &rows, dt);
        let tick = Arc::new(Tick { sys: sample.clone(), procs: rows });
        {
            let mut s = shared().lock();
            for (pid, e) in new_extra {
                s.extra.insert(pid, e);
            }
            s.extra.retain(|p, _| alive.contains(p));
            s.suspended.retain(|p| alive.contains(p));
            for r in &tick.procs {
                let h = s.phist.entry(r.pid).or_default();
                h.push_back([r.cpu, r.mem as f32 / 1_048_576.0, r.gpu]);
                if h.len() > PHISTORY {
                    h.pop_front();
                }
            }
            s.phist.retain(|p, _| alive.contains(p));
            s.history.push_back(sample);
            if s.history.len() > HISTORY {
                s.history.pop_front();
            }
            for a in &fired {
                s.alerts.push_front(a.clone());
            }
            s.alerts.truncate(100);
            s.latest = Some(tick.clone());
        }
        let os_notify = shared().lock().settings.os_notify;
        for a in fired {
            let _ = app.emit("alert", &a);
            if os_notify {
                use tauri_plugin_notification::NotificationExt;
                let _ = app.notification().builder().title(&a.title).body(&a.body).show();
            }
        }
        let visible = app.get_webview_window("main").and_then(|w| w.is_visible().ok()).unwrap_or(false);
        if visible {
            let _ = app.emit("tick", &*tick);
        }
        n += 1;
    }
}

fn matches(target: &str, name: &str) -> bool {
    target.is_empty() || name.to_lowercase().contains(&target.to_lowercase())
}

fn eval_alerts(st: &mut AlertState, sys: &SysSample, rows: &[ProcRow], dt: f32) -> Vec<AlertEvent> {
    let rules = shared().lock().settings.rules.clone();
    let mut out = vec![];
    let t = now();
    let cooldown = 300;
    let mut fire = |st: &mut AlertState, rule: &Rule, pid: u32, title: String, body: String| {
        let k = (rule.id.clone(), pid);
        if t.saturating_sub(*st.fired.get(&k).unwrap_or(&0)) >= cooldown {
            st.fired.insert(k, t);
            out.push(AlertEvent { t, rule: rule.id.clone(), title, body, pid });
        }
    };
    let cur: HashMap<u32, String> = rows.iter().map(|r| (r.pid, r.name.clone())).collect();
    for rule in rules.iter().filter(|r| r.enabled) {
        let hold = |st: &mut AlertState, pid: u32, over: bool| -> bool {
            let k = (rule.id.clone(), pid);
            if over {
                let v = st.held.entry(k).or_default();
                *v += dt;
                *v >= rule.duration as f32
            } else {
                st.held.remove(&k);
                false
            }
        };
        match rule.kind.as_str() {
            "cpu" | "mem" => {
                for r in rows.iter().filter(|r| r.pid > 4 && matches(&rule.target, &r.name)) {
                    let (v, over) = if rule.kind == "cpu" { (r.cpu, r.cpu >= rule.threshold) } else { (r.mem as f32 / 1_048_576.0, r.mem as f32 / 1_048_576.0 >= rule.threshold) };
                    if hold(st, r.pid, over) {
                        let what = if rule.kind == "cpu" { format!("{v:.0}% CPU") } else { format!("{:.1} GB memory", v / 1024.0) };
                        fire(st, rule, r.pid, format!("{} is using {what}", r.name), format!("PID {} has been over the limit for {}s.", r.pid, rule.duration));
                    }
                }
            }
            "sys_cpu" => {
                if hold(st, 0, sys.cpu >= rule.threshold) {
                    fire(st, rule, 0, format!("CPU at {:.0}%", sys.cpu), format!("Total CPU has been over {:.0}% for {}s.", rule.threshold, rule.duration));
                }
            }
            "sys_mem" => {
                let pct = sys.mem_used as f32 * 100.0 / sys.mem_total.max(1) as f32;
                if hold(st, 0, pct >= rule.threshold) {
                    fire(st, rule, 0, format!("Memory at {pct:.0}%"), format!("Memory use has been over {:.0}% for {}s.", rule.threshold, rule.duration));
                }
            }
            "start" if !st.first && !rule.target.is_empty() => {
                let new: Vec<(u32, String)> = cur.iter().filter(|(p, n)| !st.prev.contains_key(p) && matches(&rule.target, n)).map(|(p, n)| (*p, n.clone())).collect();
                for (pid, name) in new {
                    fire(st, rule, pid, format!("{name} started"), format!("PID {pid}"));
                }
            }
            "exit" if !st.first && !rule.target.is_empty() => {
                let gone: Vec<(u32, String)> = st.prev.iter().filter(|(p, n)| !cur.contains_key(p) && matches(&rule.target, n)).map(|(p, n)| (*p, n.clone())).collect();
                for (pid, name) in gone {
                    fire(st, rule, pid, format!("{name} exited"), format!("PID {pid} is no longer running."));
                }
            }
            _ => {}
        }
    }
    st.held.retain(|(_, p), _| *p == 0 || cur.contains_key(p));
    st.prev = cur;
    st.first = false;
    out
}
