//! Data shapes shared by the sampler, the platform layers and the UI.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Clone, Default, Debug)]
pub struct FileMeta {
    pub company: String,
    pub description: String,
    pub product: String,
    pub version: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Service {
    pub name: String,
    pub display: String,
    pub state: String,
    pub pid: u32,
    pub start: String,
    pub path: String,
    pub can_stop: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct StartupItem {
    pub id: String,
    pub name: String,
    pub command: String,
    pub exe: String,
    pub location: String,
    pub enabled: bool,
    pub admin: bool,
    pub meta: FileMeta,
}

#[derive(Serialize, Clone, Debug)]
pub struct Conn {
    pub proto: String,
    pub local: String,
    pub lport: u16,
    pub remote: String,
    pub rport: u16,
    pub state: String,
    pub pid: u32,
}

/// Where a program lives on disk.
#[derive(Serialize, Clone, Default, Debug)]
pub struct Install {
    /// system | program | store | user | programdata | cli | temp | other | unknown
    pub cat: String,
    /// "Mozilla Firefox", "Windows", "Temp folder"…
    pub app: String,
    pub meta: FileMeta,
}

/// How a process was started.
#[derive(Serialize, Clone, Default, Debug)]
pub struct Launch {
    /// core | service | task | startup | user | terminal | app | orphan | unknown
    pub kind: String,
    pub label: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct ProcRow {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub exe: String,
    pub cpu: f32,
    pub mem: u64,
    pub disk_r: u64,
    pub disk_w: u64,
    pub gpu: f32,
    pub start: u64,
    pub user: String,
    pub suspended: bool,
    pub window: String,
    pub cat: String,
    pub app: String,
    pub desc: String,
    pub company: String,
    pub launch: String,
    pub launch_label: String,
    pub ws: String,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct SysSample {
    pub t: u64,
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub gpu: Option<f32>,
    pub disk_r: u64,
    pub disk_w: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub procs: usize,
    pub uptime: u64,
}

#[derive(Serialize, Clone)]
pub struct Tick {
    pub sys: SysSample,
    pub procs: Vec<ProcRow>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Rule {
    pub id: String,
    /// cpu | mem | start | exit | sys_cpu | sys_mem
    pub kind: String,
    /// process name (substring, case-insensitive); empty = any process
    #[serde(default)]
    pub target: String,
    /// % for cpu kinds, MB for mem, % for sys_mem
    #[serde(default)]
    pub threshold: f32,
    /// seconds the condition must hold
    #[serde(default)]
    pub duration: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

#[derive(Serialize, Clone, Debug)]
pub struct AlertEvent {
    pub t: u64,
    pub rule: String,
    pub title: String,
    pub body: String,
    pub pid: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub interval_ms: u64,
    pub view: String,
    pub confirm_end: bool,
    pub os_notify: bool,
    pub autostart: bool,
    pub start_hidden: bool,
    pub rules: Vec<Rule>,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            interval_ms: 1000,
            view: "apps".into(),
            confirm_end: true,
            os_notify: false,
            autostart: false,
            start_hidden: false,
            rules: vec![
                Rule { id: "r-default-cpu".into(), kind: "cpu".into(), target: String::new(), threshold: 90.0, duration: 30, enabled: true },
                Rule { id: "r-default-mem".into(), kind: "sys_mem".into(), target: String::new(), threshold: 92.0, duration: 20, enabled: true },
            ],
        }
    }
}
