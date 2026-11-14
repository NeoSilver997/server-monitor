//! Start, stop and scan processes. Windows reads the working directory from the PEB.
//! Linux (including WSL) reads `/proc` and `ss`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::config::{Paths, Service};
use crate::logs::{rotate_log, service_log_path};
use crate::textutil::{
    guess_cwd, is_worker, script_ext, split_command, stamp, to_wsl_path, SCAN_BIND_HOSTS,
    SCAN_EXES,
};

#[derive(Clone, Debug)]
pub struct Candidate {
    pub process: String,
    pub path: String,
    pub cwd: String,
    pub port: u16,
    pub pid: u32,
    pub flag: String,
    pub cmdline: String,
    pub cmd: Vec<String>,
    pub name: String,
}

struct Proc {
    pid: u32,
    name: String,
    cmdline: String,
    cwd: String,
}

pub fn resolve_exe(token: &str) -> String {
    let path = Path::new(token);
    if path.is_absolute() {
        return token.to_string();
    }
    if token.contains('\\') || token.contains('/') {
        return token.to_string();
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    } else {
        Vec::new()
    };
    for dir in std::env::split_paths(&path_var) {
        let direct = dir.join(token);
        if direct.is_file() {
            return direct.display().to_string();
        }
        if path.extension().is_none() {
            for ext in &exts {
                let cand = dir.join(format!("{token}{ext}"));
                if cand.is_file() {
                    return cand.display().to_string();
                }
            }
        }
    }
    token.to_string()
}

fn service_cwd(svc: &Service) -> Option<PathBuf> {
    if svc.cwd.is_empty() {
        return None;
    }
    let text = if cfg!(unix) {
        to_wsl_path(&svc.cwd)
    } else {
        svc.cwd.clone()
    };
    Some(PathBuf::from(text))
}

fn cwd_label(cwd: &Option<PathBuf>) -> String {
    cwd.as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| ".".into())
        })
}

/// `hidden` matches the GUI: no console, stdout appended to `service_logs/<name>_<port>.log`.
/// The CLI asks for a new console on Windows and a detached process on Unix.
pub fn start_service(svc: &Service, paths: &Paths, hidden: bool) -> Result<u32, String> {
    if svc.cmd.is_empty() || svc.cmd[0].is_empty() {
        return Err("no command".into());
    }
    let cwd = service_cwd(svc);
    let mut cmd = Command::new(&svc.cmd[0]);
    cmd.args(&svc.cmd[1..]);
    if let Some(dir) = &cwd {
        cmd.current_dir(dir);
    }
    if hidden {
        fs::create_dir_all(paths.service_logs()).map_err(|e| e.to_string())?;
        let log_path = service_log_path(paths, svc);
        rotate_log(&log_path, true);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| e.to_string())?;
        writeln!(
            file,
            "\n=== {} start (cwd {}): {}",
            stamp(),
            cwd_label(&cwd),
            svc.cmd.join(" ")
        )
        .map_err(|e| e.to_string())?;
        let _ = file.flush();
        let err = file.try_clone().map_err(|e| e.to_string())?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(file))
            .stderr(Stdio::from(err));
    }
    hide_or_detach(&mut cmd, hidden);
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    Ok(child.id())
}

pub fn stop_service(port: u16, started: Option<u32>) -> Vec<u32> {
    let mut pids = BTreeSet::new();
    if let Some(pid) = started {
        if pid != 0 {
            pids.insert(pid);
        }
    }
    if let Ok(map) = listening_ports() {
        for (pid, ports) in map {
            if ports.contains(&port) {
                pids.insert(pid);
            }
        }
    }
    for pid in &pids {
        kill_tree(*pid);
    }
    pids.into_iter().collect()
}

pub fn scan() -> Result<Vec<Candidate>, String> {
    let ports = listening_ports()?;
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    for proc in list_targets()? {
        if !seen.insert(proc.pid) {
            continue;
        }
        let Some(plist) = ports.get(&proc.pid) else {
            continue;
        };
        if plist.is_empty() {
            continue;
        }
        let args = split_command(&proc.cmdline);
        if args.is_empty() {
            continue;
        }
        let port = *plist.iter().min().unwrap_or(&0);
        let exe_path = resolve_exe(&args[0]);
        let script = args
            .iter()
            .skip(1)
            .find(|t| script_ext(t))
            .cloned()
            .unwrap_or_default();
        let call = if Path::new(&script).is_absolute() {
            script
        } else {
            exe_path.clone()
        };
        let cwd = if proc.cwd.is_empty() {
            guess_cwd(&args)
        } else {
            proc.cwd.clone()
        };
        let process = Path::new(&proc.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(proc.name.as_str())
            .to_string();
        let mut cmd = vec![exe_path];
        cmd.extend(args.into_iter().skip(1));
        found.push(Candidate {
            name: format!("{process} :{port}"),
            process,
            path: call,
            cwd,
            port,
            pid: proc.pid,
            flag: if is_worker(&proc.cmdline) {
                "worker"
            } else {
                "main"
            }
            .into(),
            cmdline: proc.cmdline,
            cmd,
        });
    }
    found.sort_by(|a, b| {
        (&a.flag, &a.process, a.port).cmp(&(&b.flag, &b.process, b.port))
    });
    Ok(found)
}

pub fn parse_netstat(text: &str) -> BTreeMap<u32, Vec<u16>> {
    let mut map: BTreeMap<u32, BTreeSet<u16>> = BTreeMap::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 || !parts[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        if !parts[3].eq_ignore_ascii_case("LISTENING") {
            continue;
        }
        let Some((host, port_text)) = split_host_port(parts[1]) else {
            continue;
        };
        let host = host.trim_matches(['[', ']']);
        if !SCAN_BIND_HOSTS.contains(&host) {
            continue;
        }
        let Ok(port) = port_text.parse::<u16>() else {
            continue;
        };
        let Ok(pid) = parts[parts.len() - 1].parse::<u32>() else {
            continue;
        };
        map.entry(pid).or_default().insert(port);
    }
    map.into_iter()
        .map(|(pid, ports)| (pid, ports.into_iter().collect()))
        .collect()
}

pub fn parse_ss(text: &str) -> BTreeMap<u32, Vec<u16>> {
    let mut map: BTreeMap<u32, BTreeSet<u16>> = BTreeMap::new();
    for line in text.lines().skip(1) {
        let parts = split_max(line, 6);
        if parts.len() < 6 || parts[0] != "LISTEN" {
            continue;
        }
        let Some((host, port_text)) = split_host_port(&parts[3]) else {
            continue;
        };
        let host = host.trim_matches(['[', ']']);
        if !SCAN_BIND_HOSTS.contains(&host) {
            continue;
        }
        let Some(pid) = pid_from_ss(&parts[5]) else {
            continue;
        };
        let Ok(port) = port_text.parse::<u16>() else {
            continue;
        };
        map.entry(pid).or_default().insert(port);
    }
    map.into_iter()
        .map(|(pid, ports)| (pid, ports.into_iter().collect()))
        .collect()
}

fn split_max(line: &str, n: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = line.trim_start();
    while out.len() + 1 < n {
        if rest.is_empty() {
            break;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

fn split_host_port(addr: &str) -> Option<(&str, &str)> {
    let i = addr.rfind(':')?;
    Some((&addr[..i], &addr[i + 1..]))
}

fn pid_from_ss(field: &str) -> Option<u32> {
    let key = "pid=";
    let i = field.find(key)?;
    let rest = &field[i + key.len()..];
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

pub fn open_with_shell(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        return win::shell_open(target);
    }
    #[cfg(unix)]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = target;
        Err("no opener".into())
    }
}

#[cfg(windows)]
fn hide_or_detach(cmd: &mut Command, hidden: bool) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const CREATE_NEW_CONSOLE: u32 = 0x00000010;
    cmd.creation_flags(if hidden {
        CREATE_NO_WINDOW
    } else {
        CREATE_NEW_CONSOLE
    });
}

#[cfg(unix)]
fn hide_or_detach(cmd: &mut Command, _hidden: bool) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}

#[cfg(not(any(windows, unix)))]
fn hide_or_detach(_cmd: &mut Command, _hidden: bool) {}

#[cfg(windows)]
fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(not(windows))]
fn kill_tree(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .output();
}

#[cfg(windows)]
fn listening_ports() -> Result<BTreeMap<u32, Vec<u16>>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let out = Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("could not list ports: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(parse_netstat(&text))
}

#[cfg(unix)]
fn listening_ports() -> Result<BTreeMap<u32, Vec<u16>>, String> {
    let out = Command::new("ss")
        .args(["-tlnp"])
        .output()
        .map_err(|e| format!("could not list ports: {e}"))?;
    Ok(parse_ss(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(any(windows, unix)))]
fn listening_ports() -> Result<BTreeMap<u32, Vec<u16>>, String> {
    Ok(BTreeMap::new())
}

pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        return win::pid_alive(pid);
    }
    #[cfg(unix)]
    {
        return Path::new(&format!("/proc/{pid}")).exists();
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

#[cfg(windows)]
fn list_targets() -> Result<Vec<Proc>, String> {
    let names = win::toolhelp_names()?;
    let mut out = Vec::new();
    for (pid, name) in names {
        if !SCAN_EXES.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            continue;
        }
        let (cwd, cmdline) = win::cwd_and_cmdline(pid);
        out.push(Proc {
            pid,
            name,
            cmdline,
            cwd,
        });
    }
    Ok(out)
}

#[cfg(unix)]
fn list_targets() -> Result<Vec<Proc>, String> {
    let mut out = Vec::new();
    let entries = fs::read_dir("/proc").map_err(|e| format!("could not list processes: {e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_text) = name.to_str() else { continue };
        let Ok(pid) = pid_text.parse::<u32>() else { continue };
        let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        let comm = comm.trim();
        if comm != "node" && !comm.starts_with("python") {
            continue;
        }
        let raw = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&raw).replace('\0', " ");
        let cmdline = cmdline.trim().to_string();
        let cwd = fs::read_link(format!("/proc/{pid}/cwd"))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        out.push(Proc {
            pid,
            name: comm.to_string(),
            cmdline,
            cwd,
        });
    }
    Ok(out)
}

#[cfg(not(any(windows, unix)))]
fn list_targets() -> Result<Vec<Proc>, String> {
    Ok(Vec::new())
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_VM_READ: u32 = 0x0010;
    const STILL_ACTIVE: u32 = 259;
    const TH32CS_SNAPPROCESS: u32 = 0x00000002;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn ReadProcessMemory(
            handle: isize,
            addr: *const u8,
            buf: *mut u8,
            size: usize,
            read: *mut usize,
        ) -> i32;
        fn GetExitCodeProcess(handle: isize, code: *mut u32) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snap: isize, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snap: isize, entry: *mut ProcessEntry32W) -> i32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(
            handle: isize,
            class: u32,
            info: *mut ProcessBasicInformation,
            len: u32,
            ret_len: *mut u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct ProcessBasicInformation {
        exit_status: usize,
        peb: usize,
        affinity: usize,
        base_priority: i32,
        unique_pid: usize,
        inherited: usize,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct ProcessEntry32W {
        size: u32,
        cnt_usage: u32,
        pid: u32,
        heap: usize,
        module_id: u32,
        threads: u32,
        parent: u32,
        pri: i32,
        flags: u32,
        exe: [u16; 260],
    }

    pub fn pid_alive(pid: u32) -> bool {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle == 0 {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            if ok == 0 {
                return true;
            }
            code == STILL_ACTIVE
        }
    }

    pub fn toolhelp_names() -> Result<Vec<(u32, String)>, String> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == 0 || snap == -1 {
                return Err("could not list processes".into());
            }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.size = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut out = Vec::new();
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    out.push((entry.pid, wide_cstr(&entry.exe)));
                    entry = std::mem::zeroed();
                    entry.size = std::mem::size_of::<ProcessEntry32W>() as u32;
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
            Ok(out)
        }
    }

    pub fn cwd_and_cmdline(pid: u32) -> (String, String) {
        if cfg!(not(target_pointer_width = "64")) {
            return (String::new(), String::new());
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if handle == 0 {
                return (String::new(), String::new());
            }
            let result = read_pair(handle);
            CloseHandle(handle);
            result
        }
    }

    unsafe fn read_pair(handle: isize) -> (String, String) {
        let mut info = std::mem::zeroed::<ProcessBasicInformation>();
        let mut ret = 0u32;
        if NtQueryInformationProcess(
            handle,
            0,
            &mut info,
            std::mem::size_of::<ProcessBasicInformation>() as u32,
            &mut ret,
        ) != 0
            || info.peb == 0
        {
            return (String::new(), String::new());
        }
        let Some(params) = read_u64(handle, info.peb + 0x20) else {
            return (String::new(), String::new());
        };
        if params == 0 {
            return (String::new(), String::new());
        }
        let cwd = read_unicode(handle, params + 0x38)
            .unwrap_or_default()
            .trim_end_matches('\\')
            .to_string();
        let cmdline = read_unicode(handle, params + 0x70).unwrap_or_default();
        (cwd, cmdline)
    }

    unsafe fn read_u64(handle: isize, addr: usize) -> Option<usize> {
        let buf = read_mem(handle, addr, 8)?;
        let bytes: [u8; 8] = buf.try_into().ok()?;
        Some(usize::from_le_bytes(bytes))
    }

    unsafe fn read_unicode(handle: isize, addr: usize) -> Option<String> {
        let hdr = read_mem(handle, addr, 16)?;
        let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
        if len == 0 || len > 64 * 1024 {
            return Some(String::new());
        }
        let buf_addr = usize::from_le_bytes(hdr[8..16].try_into().ok()?);
        if buf_addr == 0 {
            return Some(String::new());
        }
        let bytes = read_mem(handle, buf_addr, len)?;
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    unsafe fn read_mem(handle: isize, addr: usize, size: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; size];
        let mut read = 0usize;
        let ok = ReadProcessMemory(
            handle,
            addr as *const u8,
            buf.as_mut_ptr(),
            size,
            &mut read,
        );
        if ok == 0 || read == 0 {
            return None;
        }
        buf.truncate(read);
        Some(buf)
    }

    fn wide_cstr(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    pub fn shell_open(target: &str) -> Result<(), String> {
        let op = wide("open");
        let file = wide(target);
        let rc = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if rc <= 32 {
            Err(format!("could not open {target} ({rc})"))
        } else {
            Ok(())
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netstat_keeps_local_listeners_only() {
        let text = "\
Active Connections\n\
  Proto  Local Address          Foreign Address        State           PID\n\
  TCP    0.0.0.0:8080           0.0.0.0:0              LISTENING       42\n\
  TCP    127.0.0.1:3000         0.0.0.0:0              LISTENING       42\n\
  TCP    192.168.1.5:80         0.0.0.0:0              LISTENING       7\n\
  TCP    [::]:8080              [::]:0                 LISTENING       42\n\
  TCP    127.0.0.1:9            0.0.0.0:0              ESTABLISHED     3\n";
        let map = parse_netstat(text);
        assert_eq!(map.get(&42).cloned().unwrap_or_default(), vec![3000, 8080]);
        assert!(!map.contains_key(&7));
    }

    #[test]
    fn ss_reads_pid() {
        let text = "\
State  Recv-Q Send-Q Local Address:Port Peer Address:PortProcess\n\
LISTEN 0      128    127.0.0.1:8080     0.0.0.0:*    users:((\"python\",pid=99,fd=3))\n\
LISTEN 0      128    10.0.0.1:80        0.0.0.0:*    users:((\"nginx\",pid=5,fd=4))\n";
        let map = parse_ss(text);
        assert_eq!(map.get(&99).cloned().unwrap_or_default(), vec![8080]);
        assert!(!map.contains_key(&5));
    }

}
