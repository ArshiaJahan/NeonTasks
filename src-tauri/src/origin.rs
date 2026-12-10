//! "Where did this process come from?" — install location, launch origin, workspace link.
use crate::model::{Install, Launch};
use std::collections::{HashMap, HashSet};

fn seg_after<'a>(orig: &'a str, lower: &str, marker: &str) -> Option<&'a str> {
    let i = lower.find(marker)? + marker.len();
    orig.get(i..)?.split(['\\', '/']).find(|s| !s.is_empty())
}

/// Classify an executable path by where it is installed.
pub fn install(exe: &str) -> Install {
    let mut i = Install::default();
    if exe.is_empty() {
        i.cat = "unknown".into();
        i.app = "No path (protected or system)".into();
        return i;
    }
    let l = exe.to_lowercase().replace('/', "\\");
    let o = exe.replace('/', "\\");
    let (cat, app): (&str, String) = if cfg!(windows) || l.contains(":\\") {
        if l.starts_with("c:\\windows\\") || l.starts_with("\\systemroot\\") || l.starts_with("\\??\\c:\\windows\\") {
            ("system", "Windows".into())
        } else if l.contains("\\windowsapps\\") {
            let s = seg_after(&o, &l, "\\windowsapps\\").unwrap_or("");
            ("store", s.split('_').next().unwrap_or(s).replace('.', " ").trim().to_string())
        } else if l.contains("\\program files (x86)\\") {
            ("program", seg_after(&o, &l, "\\program files (x86)\\").unwrap_or("").to_string())
        } else if l.contains("\\program files\\") {
            ("program", seg_after(&o, &l, "\\program files\\").unwrap_or("").to_string())
        } else if l.contains("\\appdata\\local\\temp\\") || l.contains("\\windows\\temp\\") || l.contains("\\temp\\") {
            ("temp", "Temp folder".into())
        } else if l.contains("\\appdata\\local\\programs\\") {
            ("user", seg_after(&o, &l, "\\appdata\\local\\programs\\").unwrap_or("").to_string())
        } else if l.contains("\\appdata\\local\\") {
            ("user", seg_after(&o, &l, "\\appdata\\local\\").unwrap_or("").to_string())
        } else if l.contains("\\appdata\\roaming\\") {
            ("user", seg_after(&o, &l, "\\appdata\\roaming\\").unwrap_or("").to_string())
        } else if l.contains("\\programdata\\") {
            ("programdata", seg_after(&o, &l, "\\programdata\\").unwrap_or("").to_string())
        } else {
            let parent = o.rsplit('\\').nth(1).unwrap_or("").to_string();
            ("other", parent)
        }
    } else {
        let p = exe;
        let app_name = p.split('/').find(|s| s.ends_with(".app")).map(|s| s.trim_end_matches(".app").to_string());
        if p.starts_with("/System/") || p.starts_with("/usr/libexec") || p.starts_with("/usr/sbin") || p.starts_with("/usr/bin") || p.starts_with("/sbin") || p.starts_with("/bin") || p.starts_with("/Library/Apple/") {
            ("system", "macOS".into())
        } else if p.starts_with("/private/var/folders") || p.starts_with("/tmp") || p.starts_with("/private/tmp") {
            ("temp", "Temp folder".into())
        } else if let Some(a) = app_name.clone().filter(|_| p.starts_with("/Applications/")) {
            ("program", a)
        } else if p.contains("/Applications/") && app_name.is_some() {
            ("user", app_name.unwrap_or_default())
        } else if p.starts_with("/opt/homebrew") || p.starts_with("/usr/local") {
            ("cli", "Homebrew / command line".into())
        } else {
            ("other", p.rsplit('/').nth(1).unwrap_or("").to_string())
        }
    };
    i.cat = cat.into();
    i.app = app;
    i
}

pub struct ProcLite<'a> {
    pub ppid: u32,
    pub name: &'a str,
    pub start: u64,
}

const CORE: &[&str] = &["system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "services.exe", "lsass.exe", "winlogon.exe", "fontdrvhost.exe", "dwm.exe", "secure system", "memory compression", "system idle process", "lsaiso.exe", "kernel_task", "launchd"];
const SHELLS: &[&str] = &["cmd.exe", "powershell.exe", "pwsh.exe", "windowsterminal.exe", "wsl.exe", "bash.exe", "wt.exe", "openconsole.exe", "conhost.exe", "zsh", "bash", "fish", "sh", "terminal", "iterm2", "login"];
const TASK_HOSTS: &[&str] = &["taskhostw.exe", "taskeng.exe"];

pub struct Ctx<'a> {
    pub procs: &'a HashMap<u32, ProcLite<'a>>,
    /// pid -> service display names hosted in it
    pub services: &'a HashMap<u32, Vec<String>>,
    /// pid of the svchost that hosts the Task Scheduler
    pub scheduler_pid: Option<u32>,
    /// lowercased exe paths and names started from Run keys / Startup folders
    pub startup: &'a HashSet<String>,
    pub boot_time: u64,
}

/// How the process was started, from its parent chain.
pub fn launch(pid: u32, exe: &str, ctx: &Ctx) -> Launch {
    let mk = |k: &str, l: String| Launch { kind: k.into(), label: l };
    let Some(me) = ctx.procs.get(&pid) else { return mk("unknown", "Unknown".into()) };
    let lname = me.name.to_lowercase();
    if pid <= 4 || CORE.contains(&lname.as_str()) {
        return mk("core", if cfg!(windows) { "Windows core process".into() } else { "macOS core process".into() });
    }
    if let Some(s) = ctx.services.get(&pid) {
        let names = s.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let more = if s.len() > 3 { format!(" +{}", s.len() - 3) } else { String::new() };
        return mk("service", format!("Service: {names}{more}"));
    }
    let lexe = exe.to_lowercase();
    let stem = lname.trim_end_matches(".exe").to_string();
    let from_startup = ctx.startup.contains(&lexe) || ctx.startup.contains(&stem);
    let early = ctx.boot_time > 0 && me.start > 0 && me.start.saturating_sub(ctx.boot_time) < 240;
    let Some(parent) = ctx.procs.get(&me.ppid).filter(|p| p.start <= me.start || me.start == 0) else {
        if from_startup {
            return mk("startup", "Startup entry".into());
        }
        return mk("orphan", if me.ppid > 0 { format!("Parent exited (PID {})", me.ppid) } else { "No parent".into() });
    };
    let pn = parent.name.to_lowercase();
    if Some(me.ppid) == ctx.scheduler_pid || TASK_HOSTS.contains(&pn.as_str()) {
        return mk("task", "Scheduled task".into());
    }
    if pn == "explorer.exe" || pn == "userinit.exe" || pn == "finder" || (pn == "launchd" && !cfg!(windows)) {
        if from_startup && (early || pn == "explorer.exe") {
            return mk("startup", "Startup entry (runs at sign-in)".into());
        }
        if pn == "launchd" {
            return mk("user", "Started by launchd (app or agent)".into());
        }
        return mk("user", "Started by you (Explorer)".into());
    }
    if SHELLS.contains(&pn.as_str()) {
        return mk("terminal", format!("From a terminal ({})", parent.name));
    }
    if ctx.services.contains_key(&me.ppid) || pn == "services.exe" {
        return mk("service", format!("Started by a service ({})", parent.name));
    }
    if pn == "svchost.exe" || pn == "wmiprvse.exe" || pn == "sihost.exe" || pn == "runtimebroker.exe" {
        return mk("service", format!("Started by Windows ({})", parent.name));
    }
    if from_startup && early {
        return mk("startup", "Startup entry".into());
    }
    mk("app", format!("Started by {}", parent.name))
}

/// Ancestors from the root down to the process itself: [(pid, name)].
pub fn chain(pid: u32, procs: &HashMap<u32, ProcLite>) -> Vec<(u32, String)> {
    let mut out = vec![];
    let mut cur = pid;
    let mut seen = HashSet::new();
    while let Some(p) = procs.get(&cur) {
        if !seen.insert(cur) {
            break;
        }
        out.push((cur, p.name.to_string()));
        match procs.get(&p.ppid) {
            Some(par) if par.start <= p.start || p.start == 0 => cur = p.ppid,
            _ => break,
        }
        if out.len() > 40 {
            break;
        }
    }
    out.reverse();
    out
}

/// NEONWORKSPACE workspaces: (name, lowercased path).
pub fn load_workspaces() -> Vec<(String, String)> {
    let dir = std::env::var_os("NEONWS_DATA").map(std::path::PathBuf::from).or_else(|| dirs::data_dir().map(|d| d.join("NeonWorkspace")));
    let Some(dir) = dir else { return vec![] };
    let Ok(text) = std::fs::read_to_string(dir.join("registry.json")) else { return vec![] };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
    v["workspaces"]
        .as_array()
        .map(|a| a.iter().filter_map(|w| Some((w["name"].as_str()?.to_string(), w["path"].as_str()?.to_lowercase().replace('/', "\\")))).collect())
        .unwrap_or_default()
}

pub fn workspace_of(exe: &str, cwd: &str, ws: &[(String, String)]) -> String {
    let norm = |s: &str| s.to_lowercase().replace('/', "\\");
    let (e, c) = (norm(exe), norm(cwd));
    let inside = |p: &str, root: &str| !p.is_empty() && (p == root || p.starts_with(&format!("{}\\", root.trim_end_matches('\\'))));
    ws.iter().filter(|(_, root)| inside(&e, root) || inside(&c, root)).max_by_key(|(_, r)| r.len()).map(|(n, _)| n.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_categories() {
        assert_eq!(install("C:\\Windows\\System32\\svchost.exe").cat, "system");
        let p = install("C:\\Program Files\\Mozilla Firefox\\firefox.exe");
        assert_eq!((p.cat.as_str(), p.app.as_str()), ("program", "Mozilla Firefox"));
        let s = install("C:\\Program Files\\WindowsApps\\Microsoft.WindowsTerminal_1.21.0_x64__8wekyb3d8bbwe\\WindowsTerminal.exe");
        assert_eq!((s.cat.as_str(), s.app.as_str()), ("store", "Microsoft WindowsTerminal"));
        let u = install("C:\\Users\\me\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe");
        assert_eq!((u.cat.as_str(), u.app.as_str()), ("user", "Microsoft VS Code"));
        assert_eq!(install("C:\\Users\\me\\AppData\\Local\\Temp\\x\\setup.exe").cat, "temp");
        assert_eq!(install("").cat, "unknown");
        assert_eq!(install("D:\\Games\\Foo\\foo.exe").app, "Foo");
    }

    #[test]
    fn launch_origins() {
        let mut procs = HashMap::new();
        procs.insert(4, ProcLite { ppid: 0, name: "System", start: 100 });
        procs.insert(700, ProcLite { ppid: 4, name: "services.exe", start: 101 });
        procs.insert(900, ProcLite { ppid: 700, name: "svchost.exe", start: 102 });
        procs.insert(950, ProcLite { ppid: 700, name: "svchost.exe", start: 103 });
        procs.insert(2000, ProcLite { ppid: 1, name: "explorer.exe", start: 150 });
        procs.insert(3000, ProcLite { ppid: 2000, name: "Code.exe", start: 500 });
        procs.insert(3100, ProcLite { ppid: 3000, name: "node.exe", start: 600 });
        procs.insert(3200, ProcLite { ppid: 3300, name: "node.exe", start: 600 });
        procs.insert(3300, ProcLite { ppid: 2000, name: "cmd.exe", start: 590 });
        procs.insert(4000, ProcLite { ppid: 950, name: "updater.exe", start: 700 });
        procs.insert(4100, ProcLite { ppid: 2000, name: "Discord.exe", start: 160 });
        procs.insert(5000, ProcLite { ppid: 9999, name: "orphan.exe", start: 800 });
        let mut services = HashMap::new();
        services.insert(900u32, vec!["Windows Audio".to_string()]);
        services.insert(950u32, vec!["Task Scheduler".to_string()]);
        let startup: HashSet<String> = ["discord".to_string()].into();
        let ctx = Ctx { procs: &procs, services: &services, scheduler_pid: Some(950), startup: &startup, boot_time: 90 };
        assert_eq!(launch(4, "", &ctx).kind, "core");
        assert_eq!(launch(900, "", &ctx).label, "Service: Windows Audio");
        assert_eq!(launch(3000, "", &ctx).kind, "user");
        assert_eq!(launch(3100, "", &ctx).label, "Started by Code.exe");
        assert_eq!(launch(3200, "", &ctx).kind, "terminal");
        assert_eq!(launch(4000, "", &ctx).kind, "task");
        assert_eq!(launch(4100, "C:\\x\\Discord.exe", &ctx).kind, "startup");
        assert_eq!(launch(5000, "", &ctx).kind, "orphan");
        let c = chain(3100, &procs);
        assert_eq!(c.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["explorer.exe", "Code.exe", "node.exe"]);
    }

    #[test]
    fn workspace_match() {
        let ws = vec![("Proj".to_string(), "d:\\projects\\proj".to_string()), ("Inner".to_string(), "d:\\projects\\proj\\tools".to_string())];
        assert_eq!(workspace_of("C:\\node\\node.exe", "D:\\Projects\\Proj\\src", &ws), "Proj");
        assert_eq!(workspace_of("D:\\Projects\\Proj\\tools\\x.exe", "", &ws), "Inner");
        assert_eq!(workspace_of("D:\\Projects\\Project2\\x.exe", "", &ws), "");
    }
}
