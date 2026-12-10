//! Windows platform layer: GPU counters, file metadata & signatures, services, startup items,
//! connections, priority / suspend / terminate, visible windows, elevation.
#![allow(non_snake_case, clippy::missing_safety_doc)]

use crate::model::{Conn, FileMeta, Service, StartupItem};
use std::collections::HashMap;
use std::ffi::c_void;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::Security::WinTrust::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Performance::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
unsafe fn from_wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

// ───────────── GPU (PDH "GPU Engine" counters) ─────────────

pub struct Gpu {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}
unsafe impl Send for Gpu {}

impl Gpu {
    pub fn new() -> Option<Gpu> {
        unsafe {
            let mut q: PDH_HQUERY = null_mut();
            if PdhOpenQueryW(null(), 0, &mut q) != 0 {
                return None;
            }
            let mut c: PDH_HCOUNTER = null_mut();
            let path = wide("\\GPU Engine(*)\\Utilization Percentage");
            if PdhAddEnglishCounterW(q, path.as_ptr(), 0, &mut c) != 0 {
                return None;
            }
            PdhCollectQueryData(q);
            Some(Gpu { query: q, counter: c })
        }
    }
    /// (system GPU %, per-pid GPU %). Like Task Manager: per engine, sum the processes; the busiest engine wins.
    pub fn sample(&mut self) -> (f32, HashMap<u32, f32>) {
        let mut per: HashMap<(u32, String), f64> = HashMap::new();
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return (0.0, HashMap::new());
            }
            let (mut size, mut count) = (0u32, 0u32);
            let r = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, null_mut());
            if r != PDH_MORE_DATA || size == 0 {
                return (0.0, HashMap::new());
            }
            let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                return (0.0, HashMap::new());
            }
            for i in 0..count as usize {
                let it = &*items.add(i);
                if it.FmtValue.CStatus != 0 {
                    continue;
                }
                let v = it.FmtValue.Anonymous.doubleValue;
                if v <= 0.0 {
                    continue;
                }
                let name = from_wide(it.szName);
                // pid_1234_luid_0x..._phys_0_eng_0_engtype_3D
                let pid = name.strip_prefix("pid_").and_then(|r| r.split('_').next()).and_then(|p| p.parse::<u32>().ok());
                // one physical engine = everything after the pid
                let ty = name.split_once("_luid_").map(|x| x.1).unwrap_or("").to_string();
                if let Some(pid) = pid {
                    *per.entry((pid, ty)).or_default() += v;
                }
            }
        }
        let mut by_pid: HashMap<u32, f32> = HashMap::new();
        let mut by_type: HashMap<String, f64> = HashMap::new();
        for ((pid, ty), v) in per {
            let e = by_pid.entry(pid).or_default();
            *e = e.max(v.min(100.0) as f32);
            *by_type.entry(ty).or_default() += v;
        }
        let sys = by_type.values().cloned().fold(0.0, f64::max).min(100.0) as f32;
        (sys, by_pid)
    }
}

// ───────────── file metadata / signature ─────────────

pub fn file_meta(exe: &str) -> FileMeta {
    let mut m = FileMeta::default();
    unsafe {
        let w = wide(exe);
        let mut h = 0u32;
        let size = GetFileVersionInfoSizeW(w.as_ptr(), &mut h);
        if size == 0 {
            return m;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(w.as_ptr(), 0, size, data.as_mut_ptr() as *mut c_void) == 0 {
            return m;
        }
        let mut langs: Vec<String> = vec![];
        let mut p: *mut c_void = null_mut();
        let mut len = 0u32;
        if VerQueryValueW(data.as_ptr() as _, wide("\\VarFileInfo\\Translation").as_ptr(), &mut p, &mut len) != 0 && len >= 4 {
            let pairs = std::slice::from_raw_parts(p as *const u16, (len / 2) as usize);
            for c in pairs.chunks(2) {
                if c.len() == 2 {
                    langs.push(format!("{:04x}{:04x}", c[0], c[1]));
                }
            }
        }
        langs.extend(["040904b0".into(), "040904e4".into(), "04090000".into()]);
        let q = |lang: &str, key: &str| -> Option<String> {
            let mut p: *mut c_void = null_mut();
            let mut len = 0u32;
            let path = wide(&format!("\\StringFileInfo\\{lang}\\{key}"));
            if VerQueryValueW(data.as_ptr() as _, path.as_ptr(), &mut p, &mut len) != 0 && len > 0 {
                let s = from_wide(p as *const u16).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
            None
        };
        for l in &langs {
            if m.company.is_empty() {
                m.company = q(l, "CompanyName").unwrap_or_default();
            }
            if m.description.is_empty() {
                m.description = q(l, "FileDescription").unwrap_or_default();
            }
            if m.version.is_empty() {
                m.version = q(l, "ProductVersion").or_else(|| q(l, "FileVersion")).unwrap_or_default();
            }
            if m.product.is_empty() {
                m.product = q(l, "ProductName").unwrap_or_default();
            }
        }
    }
    m
}

/// Authenticode check of the file itself (embedded signature).
pub fn signature(exe: &str) -> String {
    if exe.is_empty() {
        return "Unknown".into();
    }
    unsafe {
        let w = wide(exe);
        let mut file = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: w.as_ptr(), hFile: null_mut(), pgKnownSubject: null_mut() };
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        let mut guid = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let r = WinVerifyTrust(null_mut(), &mut guid, &mut data as *mut _ as *mut c_void);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(null_mut(), &mut guid, &mut data as *mut _ as *mut c_void);
        match r {
            0 => "Signed".into(),
            x if x == TRUST_E_NOSIGNATURE => {
                if exe.to_lowercase().starts_with("c:\\windows\\") {
                    "Windows component (catalog)".into()
                } else {
                    "Not signed".into()
                }
            }
            _ => "Signature not trusted".into(),
        }
    }
}

// ───────────── services ─────────────

pub fn services(with_config: bool) -> Vec<Service> {
    let mut out = vec![];
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ENUMERATE_SERVICE | SC_MANAGER_CONNECT);
        if scm.is_null() {
            return out;
        }
        let (mut needed, mut count, mut resume) = (0u32, 0u32, 0u32);
        EnumServicesStatusExW(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, null_mut(), 0, &mut needed, &mut count, &mut resume, null());
        let mut buf = vec![0u64; needed as usize / 8 + 64];
        resume = 0;
        if EnumServicesStatusExW(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, buf.as_mut_ptr() as *mut u8, (buf.len() * 8) as u32, &mut needed, &mut count, &mut resume, null()) != 0 {
            let arr = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize);
            for s in arr {
                let st = &s.ServiceStatusProcess;
                let state = match st.dwCurrentState {
                    SERVICE_RUNNING => "running",
                    SERVICE_STOPPED => "stopped",
                    SERVICE_START_PENDING => "starting",
                    SERVICE_STOP_PENDING => "stopping",
                    SERVICE_PAUSED => "paused",
                    _ => "other",
                };
                let name = from_wide(s.lpServiceName);
                let mut svc = Service { name: name.clone(), display: from_wide(s.lpDisplayName), state: state.into(), pid: st.dwProcessId, start: String::new(), path: String::new(), can_stop: st.dwControlsAccepted & 1 != 0 };
                if with_config {
                    let h = OpenServiceW(scm, wide(&name).as_ptr(), SERVICE_QUERY_CONFIG);
                    if !h.is_null() {
                        let mut need = 0u32;
                        QueryServiceConfigW(h, null_mut(), 0, &mut need);
                        if need > 0 {
                            let mut cb = vec![0u64; need as usize / 8 + 2];
                            let cfg = cb.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
                            if QueryServiceConfigW(h, cfg, (cb.len() * 8) as u32, &mut need) != 0 {
                                svc.start = match (*cfg).dwStartType {
                                    SERVICE_AUTO_START => "Automatic",
                                    SERVICE_DEMAND_START => "Manual",
                                    SERVICE_DISABLED => "Disabled",
                                    SERVICE_BOOT_START | SERVICE_SYSTEM_START => "System",
                                    _ => "",
                                }
                                .into();
                                svc.path = from_wide((*cfg).lpBinaryPathName);
                            }
                        }
                        CloseServiceHandle(h);
                    }
                }
                out.push(svc);
            }
        }
        CloseServiceHandle(scm);
    }
    out
}

pub fn service_control(name: &str, action: &str) -> Result<(), String> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Err("Can't open the service manager".into());
        }
        let h = OpenServiceW(scm, wide(name).as_ptr(), SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS);
        if h.is_null() {
            let e = GetLastError();
            CloseServiceHandle(scm);
            return Err(if e == ERROR_ACCESS_DENIED { "Needs administrator rights: use Run as admin".into() } else { format!("Can't open service (error {e})") });
        }
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        let mut stop = |h| ControlService(h, SERVICE_CONTROL_STOP, &mut st) != 0;
        let ok = match action {
            "start" => StartServiceW(h, 0, null()) != 0,
            "stop" => stop(h),
            "restart" => {
                stop(h);
                let mut ok = false;
                for _ in 0..40 {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    if StartServiceW(h, 0, null()) != 0 {
                        ok = true;
                        break;
                    }
                }
                ok
            }
            _ => false,
        };
        let e = GetLastError();
        CloseServiceHandle(h);
        CloseServiceHandle(scm);
        if ok {
            Ok(())
        } else if e == ERROR_ACCESS_DENIED {
            Err("Needs administrator rights: use Run as admin".into())
        } else {
            Err(format!("The service didn't {action} (error {e})"))
        }
    }
}

// ───────────── registry helpers ─────────────

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}
fn open_key(root: HKEY, path: &str, write: bool) -> Option<Key> {
    let mut h: HKEY = null_mut();
    let sam = if write { KEY_READ | KEY_SET_VALUE } else { KEY_READ } | KEY_WOW64_64KEY;
    let r = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, sam, &mut h) };
    (r == 0).then_some(Key(h))
}
fn values(k: &Key) -> Vec<(String, u32, Vec<u8>)> {
    let mut out = vec![];
    for i in 0.. {
        let mut name = vec![0u16; 16384];
        let mut nlen = name.len() as u32;
        let mut ty = 0u32;
        let mut data = vec![0u8; 65536];
        let mut dlen = data.len() as u32;
        let r = unsafe { RegEnumValueW(k.0, i, name.as_mut_ptr(), &mut nlen, null(), &mut ty, data.as_mut_ptr(), &mut dlen) };
        if r != 0 {
            break;
        }
        data.truncate(dlen as usize);
        out.push((String::from_utf16_lossy(&name[..nlen as usize]), ty, data));
    }
    out
}
fn reg_string(data: &[u8]) -> String {
    let w: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&w).trim_end_matches('\0').to_string()
}
fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        if let Some(b) = after.find('%') {
            let var = &after[..b];
            match std::env::var(var) {
                Ok(v) => out.push_str(&v),
                Err(_) => {
                    out.push('%');
                    out.push_str(var);
                    out.push('%');
                }
            }
            rest = &after[b + 1..];
        } else {
            out.push_str(&rest[a..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}
/// The program a Run-key command line starts.
pub fn exe_of_command(cmd: &str) -> String {
    let c = expand_env(cmd.trim());
    if let Some(r) = c.strip_prefix('"') {
        return r.split('"').next().unwrap_or("").to_string();
    }
    let lower = c.to_lowercase();
    if let Some(i) = lower.find(".exe") {
        return c[..i + 4].to_string();
    }
    c.split_whitespace().next().unwrap_or("").to_string()
}

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved";

fn approved_map(root: HKEY, sub: &str) -> HashMap<String, bool> {
    let mut m = HashMap::new();
    if let Some(k) = open_key(root, &format!("{APPROVED}\\{sub}"), false) {
        for (n, _, d) in values(&k) {
            m.insert(n.to_lowercase(), d.first().map(|b| b % 2 == 0).unwrap_or(true));
        }
    }
    m
}

pub fn startup_items() -> Vec<StartupItem> {
    let mut out = vec![];
    let sources: [(HKEY, &str, &str, &str, &str); 3] = [
        (HKEY_CURRENT_USER, RUN, "Run", "HKCU", "Registry · current user"),
        (HKEY_LOCAL_MACHINE, RUN, "Run", "HKLM", "Registry · all users"),
        (HKEY_LOCAL_MACHINE, RUN32, "Run32", "HKLM32", "Registry · all users (32-bit)"),
    ];
    for (root, path, sub, tag, label) in sources {
        let approved = approved_map(root, sub);
        if let Some(k) = open_key(root, path, false) {
            for (name, ty, data) in values(&k) {
                if ty != REG_SZ && ty != REG_EXPAND_SZ {
                    continue;
                }
                let command = reg_string(&data);
                let exe = exe_of_command(&command);
                let enabled = *approved.get(&name.to_lowercase()).unwrap_or(&true);
                out.push(StartupItem { id: format!("{tag}|{name}"), name, command, exe, location: label.into(), enabled, admin: tag != "HKCU", meta: FileMeta::default() });
            }
        }
    }
    let user = dirs::data_dir().map(|d| d.join("Microsoft\\Windows\\Start Menu\\Programs\\Startup"));
    let common = std::env::var("ProgramData").ok().map(|p| std::path::PathBuf::from(p).join("Microsoft\\Windows\\Start Menu\\Programs\\StartUp"));
    for (dir, root, tag, label) in [(user, HKEY_CURRENT_USER, "SFU", "Startup folder · current user"), (common, HKEY_LOCAL_MACHINE, "SFC", "Startup folder · all users")] {
        let Some(dir) = dir else { continue };
        let approved = approved_map(root, "StartupFolder");
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let path = e.path().to_string_lossy().to_string();
                let enabled = *approved.get(&name.to_lowercase()).unwrap_or(&true);
                let display = name.trim_end_matches(".lnk").to_string();
                let exe = if name.to_lowercase().ends_with(".lnk") { String::new() } else { path.clone() };
                out.push(StartupItem { id: format!("{tag}|{name}"), name: display, command: path, exe, location: label.into(), enabled, admin: tag == "SFC", meta: FileMeta::default() });
            }
        }
    }
    out
}

pub fn set_startup(id: &str, enabled: bool) -> Result<(), String> {
    let (tag, name) = id.split_once('|').ok_or("bad id")?;
    let (root, sub) = match tag {
        "HKCU" => (HKEY_CURRENT_USER, "Run"),
        "HKLM" => (HKEY_LOCAL_MACHINE, "Run"),
        "HKLM32" => (HKEY_LOCAL_MACHINE, "Run32"),
        "SFU" => (HKEY_CURRENT_USER, "StartupFolder"),
        "SFC" => (HKEY_LOCAL_MACHINE, "StartupFolder"),
        _ => return Err("unknown startup source".into()),
    };
    let path = format!("{APPROVED}\\{sub}");
    let mut h: HKEY = null_mut();
    let mut disp = 0u32;
    let r = unsafe { RegCreateKeyExW(root, wide(&path).as_ptr(), 0, null(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, null(), &mut h, &mut disp) };
    if r != 0 {
        return Err(if r == ERROR_ACCESS_DENIED { "Needs administrator rights: use Run as admin".into() } else { format!("Can't open the startup settings (error {r})") });
    }
    let k = Key(h);
    let mut data = [0u8; 12];
    if enabled {
        data[0] = 2;
    } else {
        data[0] = 3;
        let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        unsafe { windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut ft) };
        data[4..8].copy_from_slice(&ft.dwLowDateTime.to_le_bytes());
        data[8..12].copy_from_slice(&ft.dwHighDateTime.to_le_bytes());
    }
    let r = unsafe { RegSetValueExW(k.0, wide(name).as_ptr(), 0, REG_BINARY, data.as_ptr(), 12) };
    if r != 0 {
        return Err(if r == ERROR_ACCESS_DENIED { "Needs administrator rights: use Run as admin".into() } else { format!("Couldn't save (error {r})") });
    }
    Ok(())
}

// ───────────── connections ─────────────

const TCP_STATES: [&str; 13] = ["", "CLOSED", "LISTEN", "SYN_SENT", "SYN_RCVD", "ESTABLISHED", "FIN_WAIT1", "FIN_WAIT2", "CLOSE_WAIT", "CLOSING", "LAST_ACK", "TIME_WAIT", "DELETE_TCB"];

fn table(f: impl Fn(*mut c_void, *mut u32) -> u32) -> Vec<u64> {
    let mut size = 0u32;
    f(null_mut(), &mut size);
    for _ in 0..4 {
        let mut buf = vec![0u64; size as usize / 8 + 16];
        size = (buf.len() * 8) as u32;
        let r = f(buf.as_mut_ptr() as *mut c_void, &mut size);
        if r == 0 {
            return buf;
        }
        if r != ERROR_INSUFFICIENT_BUFFER {
            break;
        }
    }
    vec![]
}
fn port(p: u32) -> u16 {
    u16::from_be(p as u16)
}

pub fn connections() -> Vec<Conn> {
    let mut out = vec![];
    unsafe {
        let b = table(|p, s| GetExtendedTcpTable(p, s, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0));
        if !b.is_empty() {
            let n = *(b.as_ptr() as *const u32) as usize;
            let rows = std::slice::from_raw_parts((b.as_ptr() as *const u8).add(4) as *const MIB_TCPROW_OWNER_PID, n);
            for r in rows {
                out.push(Conn { proto: "TCP".into(), local: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(), lport: port(r.dwLocalPort), remote: Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes()).to_string(), rport: port(r.dwRemotePort), state: TCP_STATES.get(r.dwState as usize).unwrap_or(&"").to_string(), pid: r.dwOwningPid });
            }
        }
        let b = table(|p, s| GetExtendedTcpTable(p, s, 0, AF_INET6 as u32, TCP_TABLE_OWNER_PID_ALL, 0));
        if !b.is_empty() {
            let n = *(b.as_ptr() as *const u32) as usize;
            let rows = std::slice::from_raw_parts((b.as_ptr() as *const u8).add(4) as *const MIB_TCP6ROW_OWNER_PID, n);
            for r in rows {
                out.push(Conn { proto: "TCP6".into(), local: Ipv6Addr::from(r.ucLocalAddr).to_string(), lport: port(r.dwLocalPort), remote: Ipv6Addr::from(r.ucRemoteAddr).to_string(), rport: port(r.dwRemotePort), state: TCP_STATES.get(r.dwState as usize).unwrap_or(&"").to_string(), pid: r.dwOwningPid });
            }
        }
        let b = table(|p, s| GetExtendedUdpTable(p, s, 0, AF_INET as u32, UDP_TABLE_OWNER_PID, 0));
        if !b.is_empty() {
            let n = *(b.as_ptr() as *const u32) as usize;
            let rows = std::slice::from_raw_parts((b.as_ptr() as *const u8).add(4) as *const MIB_UDPROW_OWNER_PID, n);
            for r in rows {
                out.push(Conn { proto: "UDP".into(), local: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(), lport: port(r.dwLocalPort), remote: String::new(), rport: 0, state: String::new(), pid: r.dwOwningPid });
            }
        }
        let b = table(|p, s| GetExtendedUdpTable(p, s, 0, AF_INET6 as u32, UDP_TABLE_OWNER_PID, 0));
        if !b.is_empty() {
            let n = *(b.as_ptr() as *const u32) as usize;
            let rows = std::slice::from_raw_parts((b.as_ptr() as *const u8).add(4) as *const MIB_UDP6ROW_OWNER_PID, n);
            for r in rows {
                out.push(Conn { proto: "UDP6".into(), local: Ipv6Addr::from(r.ucLocalAddr).to_string(), lport: port(r.dwLocalPort), remote: String::new(), rport: 0, state: String::new(), pid: r.dwOwningPid });
            }
        }
    }
    out
}

// ───────────── process control ─────────────

struct Proc(HANDLE);
impl Drop for Proc {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
fn open(pid: u32, access: u32) -> Result<Proc, String> {
    let h = unsafe { OpenProcess(access, 0, pid) };
    if h.is_null() {
        let e = unsafe { GetLastError() };
        return Err(if e == ERROR_ACCESS_DENIED { "Access denied: this process belongs to the system or another user (try Run as admin)".into() } else { format!("Can't open process {pid} (error {e})") });
    }
    Ok(Proc(h))
}

pub fn terminate(pid: u32) -> Result<(), String> {
    let p = open(pid, PROCESS_TERMINATE)?;
    if unsafe { TerminateProcess(p.0, 1) } == 0 {
        return Err(format!("Couldn't end process {pid} (error {})", unsafe { GetLastError() }));
    }
    Ok(())
}

pub fn get_priority(pid: u32) -> String {
    let Ok(p) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return String::new() };
    match unsafe { GetPriorityClass(p.0) } {
        IDLE_PRIORITY_CLASS => "low",
        BELOW_NORMAL_PRIORITY_CLASS => "below",
        NORMAL_PRIORITY_CLASS => "normal",
        ABOVE_NORMAL_PRIORITY_CLASS => "above",
        HIGH_PRIORITY_CLASS => "high",
        REALTIME_PRIORITY_CLASS => "realtime",
        _ => "",
    }
    .into()
}

pub fn set_priority(pid: u32, level: &str) -> Result<(), String> {
    let class = match level {
        "low" => IDLE_PRIORITY_CLASS,
        "below" => BELOW_NORMAL_PRIORITY_CLASS,
        "normal" => NORMAL_PRIORITY_CLASS,
        "above" => ABOVE_NORMAL_PRIORITY_CLASS,
        "high" => HIGH_PRIORITY_CLASS,
        "realtime" => REALTIME_PRIORITY_CLASS,
        _ => return Err("unknown priority".into()),
    };
    let p = open(pid, PROCESS_SET_INFORMATION)?;
    if unsafe { SetPriorityClass(p.0, class) } == 0 {
        return Err(format!("Couldn't change priority (error {})", unsafe { GetLastError() }));
    }
    Ok(())
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(h: HANDLE) -> i32;
    fn NtResumeProcess(h: HANDLE) -> i32;
}

pub fn suspend(pid: u32, on: bool) -> Result<(), String> {
    let p = open(pid, PROCESS_SUSPEND_RESUME)?;
    let r = unsafe { if on { NtSuspendProcess(p.0) } else { NtResumeProcess(p.0) } };
    if r != 0 {
        return Err(format!("Couldn't {} the process (status {r:#x})", if on { "suspend" } else { "resume" }));
    }
    Ok(())
}

// ───────────── windows (for the Apps view) ─────────────

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
    let map = unsafe { &mut *(lp as *mut HashMap<u32, String>) };
    unsafe {
        if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        if (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW != 0 {
            return 1;
        }
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), 256);
        if n <= 0 {
            return 1;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        map.entry(pid).or_insert_with(|| String::from_utf16_lossy(&buf[..n as usize]));
    }
    1
}

/// pid -> title of its first visible top-level window.
pub fn windows() -> HashMap<u32, String> {
    let mut map: HashMap<u32, String> = HashMap::new();
    unsafe { EnumWindows(Some(enum_cb), &mut map as *mut _ as LPARAM) };
    map
}

// ───────────── elevation ─────────────

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

pub fn relaunch_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args = format!("--wait-for {}", std::process::id());
    let r = unsafe { ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), wide(&args).as_ptr(), null(), SW_SHOWNORMAL) };
    if (r as isize) <= 32 {
        return Err("Elevation was cancelled".into());
    }
    Ok(())
}

pub fn wait_for_exit(pid: u32) {
    if let Ok(p) = open(pid, PROCESS_SYNCHRONIZE) {
        unsafe { WaitForSingleObject(p.0, 8000) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_probe() {
        let s = services(true);
        let running = s.iter().filter(|x| x.state == "running").count();
        println!("services {} running {} sched {:?}", s.len(), running, s.iter().find(|x| x.name == "Schedule").map(|x| (&x.start, x.pid)));
        assert!(running > 10);
        let st = startup_items();
        println!("startup {}: {:?}", st.len(), st.iter().map(|i| (&i.location, i.enabled, i.exe.rsplit('\\').next().unwrap_or(""))).take(4).collect::<Vec<_>>());
        let c = connections();
        println!("conns {} listen {}", c.len(), c.iter().filter(|x| x.state == "LISTEN").count());
        assert!(!c.is_empty());
        let m = file_meta("C:\\Windows\\explorer.exe");
        println!("explorer meta {:?}", m);
        assert!(m.company.contains("Microsoft"));
        println!("sig notepad {} explorer {}", signature("C:\\Windows\\System32\\notepad.exe"), signature("C:\\Windows\\explorer.exe"));
        println!("windows {}", windows().len());
        let mut g = Gpu::new();
        std::thread::sleep(std::time::Duration::from_millis(700));
        println!("gpu {:?}", g.as_mut().map(|g| { let (s, p) = g.sample(); (s, p.len()) }));
        println!("admin {} prio(self) {}", is_admin(), get_priority(std::process::id()));
        assert_eq!(exe_of_command("\"C:\\Program Files\\X\\x.exe\" --min"), "C:\\Program Files\\X\\x.exe");
        assert_eq!(exe_of_command("C:\\Apps\\y.exe -silent"), "C:\\Apps\\y.exe");
    }
}
