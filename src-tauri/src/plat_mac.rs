//! macOS (and other Unix) platform layer. Uses system tools where there is no simple API.
use crate::model::{Conn, FileMeta, Service, StartupItem};
use std::collections::HashMap;
use std::process::Command;

pub struct Gpu;
impl Gpu {
    pub fn new() -> Option<Gpu> {
        None
    }
    pub fn sample(&mut self) -> (f32, HashMap<u32, f32>) {
        (0.0, HashMap::new())
    }
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).output().ok()?;
    Some(String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

/// Reads CFBundle keys of the .app bundle the executable sits in.
pub fn file_meta(exe: &str) -> FileMeta {
    let mut m = FileMeta::default();
    if let Some(i) = exe.find(".app/") {
        let plist = format!("{}.app/Contents/Info.plist", &exe[..i]);
        let read = |k: &str| run("/usr/bin/defaults", &["read", &plist, k]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !s.contains("does not exist"));
        m.product = read("CFBundleName").unwrap_or_default();
        m.version = read("CFBundleShortVersionString").unwrap_or_default();
        m.description = m.product.clone();
        if let Some(id) = read("CFBundleIdentifier") {
            m.company = id.split('.').take(2).collect::<Vec<_>>().join(".");
        }
    }
    m
}

pub fn signature(exe: &str) -> String {
    let target = exe.find(".app/").map(|i| format!("{}.app", &exe[..i])).unwrap_or(exe.to_string());
    match run("/usr/bin/codesign", &["-dv", "--verbose=2", &target]) {
        Some(o) if o.contains("not signed") => "Not signed".into(),
        Some(o) => o.lines().find_map(|l| l.strip_prefix("Authority=")).map(|a| format!("Signed · {a}")).unwrap_or_else(|| if o.contains("adhoc") { "Ad-hoc signed".into() } else { "Unknown".into() }),
        None => "Unknown".into(),
    }
}

pub fn services(_with_config: bool) -> Vec<Service> {
    let mut out = vec![];
    if let Some(o) = run("/bin/launchctl", &["list"]) {
        for l in o.lines().skip(1) {
            let p: Vec<&str> = l.split('\t').collect();
            if p.len() < 3 {
                continue;
            }
            let pid = p[0].parse::<u32>().unwrap_or(0);
            out.push(Service { name: p[2].into(), display: p[2].into(), state: if pid > 0 { "running".into() } else { "stopped".into() }, pid, start: String::new(), path: String::new(), can_stop: false });
        }
    }
    out
}

pub fn service_control(_name: &str, _action: &str) -> Result<(), String> {
    Err("Starting and stopping launchd services isn't supported on macOS yet".into())
}

pub fn startup_items() -> Vec<StartupItem> {
    let mut out = vec![];
    let home = dirs::home_dir().unwrap_or_default();
    let dirs_ = [(home.join("Library/LaunchAgents"), "Launch agent · current user"), ("/Library/LaunchAgents".into(), "Launch agent · all users"), ("/Library/LaunchDaemons".into(), "Launch daemon")];
    for (dir, label) in dirs_ {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().trim_end_matches(".plist").to_string();
                let path = e.path().to_string_lossy().to_string();
                let program = run("/usr/bin/defaults", &["read", &path, "Program"]).map(|s| s.trim().to_string()).filter(|s| s.starts_with('/')).unwrap_or_default();
                out.push(StartupItem { id: path.clone(), name, command: path, exe: program, location: label.into(), enabled: true, admin: true, meta: FileMeta::default() });
            }
        }
    }
    out
}

pub fn set_startup(_id: &str, _enabled: bool) -> Result<(), String> {
    Err("On macOS, turn login items on or off in System Settings › General › Login Items".into())
}

pub fn connections() -> Vec<Conn> {
    let mut out = vec![];
    let Some(o) = run("/usr/sbin/lsof", &["-nP", "-i"]) else { return out };
    for l in o.lines().skip(1) {
        let c: Vec<&str> = l.split_whitespace().collect();
        if c.len() < 9 {
            continue;
        }
        let pid = c[1].parse().unwrap_or(0);
        let proto = c[7].to_string();
        let name = c[8];
        let state = c.get(9).map(|s| s.trim_matches(|x| x == '(' || x == ')').to_string()).unwrap_or_default();
        let split = |s: &str| -> (String, u16) {
            match s.rfind(':') {
                Some(i) => (s[..i].trim_matches(|x| x == '[' || x == ']').to_string(), s[i + 1..].parse().unwrap_or(0)),
                None => (s.to_string(), 0),
            }
        };
        let (l, r) = name.split_once("->").map(|(a, b)| (a, Some(b))).unwrap_or((name, None));
        let (local, lport) = split(l);
        let (remote, rport) = r.map(split).unwrap_or_default();
        out.push(Conn { proto, local, lport, remote, rport, state, pid });
    }
    out
}

pub fn terminate(pid: u32) -> Result<(), String> {
    let o = Command::new("/bin/kill").args(["-9", &pid.to_string()]).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

pub fn get_priority(pid: u32) -> String {
    let nice: i32 = run("/bin/ps", &["-o", "nice=", "-p", &pid.to_string()]).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    match nice {
        n if n >= 15 => "low",
        n if n > 0 => "below",
        0 => "normal",
        n if n > -10 => "above",
        n if n > -20 => "high",
        _ => "realtime",
    }
    .into()
}

pub fn set_priority(pid: u32, level: &str) -> Result<(), String> {
    let n = match level {
        "low" => "19",
        "below" => "10",
        "normal" => "0",
        "above" => "-5",
        "high" => "-10",
        "realtime" => "-20",
        _ => return Err("unknown priority".into()),
    };
    let o = Command::new("/usr/bin/renice").args(["-n", n, "-p", &pid.to_string()]).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(format!("Couldn't change priority: {}", String::from_utf8_lossy(&o.stderr).trim())) }
}

pub fn suspend(pid: u32, on: bool) -> Result<(), String> {
    let o = Command::new("/bin/kill").args([if on { "-STOP" } else { "-CONT" }, &pid.to_string()]).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

pub fn windows() -> HashMap<u32, String> {
    HashMap::new()
}

pub fn is_admin() -> bool {
    run("/usr/bin/id", &["-u"]).map(|s| s.trim() == "0").unwrap_or(false)
}

pub fn relaunch_admin() -> Result<(), String> {
    Err("Running as administrator isn't supported on macOS".into())
}

pub fn wait_for_exit(_pid: u32) {}
