//! `server-watcher check|run|list|start|scan|metrics`. No arguments opens the GUI.

use std::collections::HashMap;
use std::io::{self, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

use serde_json::{json, Value};

use crate::config::{self, load_dashboard, load_services_or_default, save_services, Paths, Service};
use crate::logs::append_log;
use crate::netcheck::{self, probe};
use crate::process::{scan, start_service};
use crate::textutil::{self, clock, is_local, print_table};

pub enum Action {
    Gui,
    Exit(i32),
}

pub fn dispatch(args: Vec<String>) -> Action {
    if args.is_empty() {
        return Action::Gui;
    }
    let parsed = match parse(&args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("{msg}");
            eprint_usage();
            return Action::Exit(2);
        }
    };
    if parsed.help {
        print_usage();
        return Action::Exit(0);
    }
    let paths = Paths::cwd();
    let mut services = load_services_or_default(&paths.config());
    let code = match parsed.cmd.as_str() {
        "list" => cmd_list(&paths, &services),
        "start" => cmd_start(&paths, &services, &parsed.name),
        "scan" => cmd_scan(&paths, &mut services, parsed.add),
        "metrics" => cmd_metrics(&paths, parsed.watch, parsed.gateway),
        "check" => cmd_check(&paths, &mut services, parsed.no_restart, parsed.gateway, false),
        "run" => cmd_check(&paths, &mut services, parsed.no_restart, parsed.gateway, true),
        "gui" => return Action::Gui,
        other => {
            eprintln!("unknown command {other}");
            eprint_usage();
            2
        }
    };
    Action::Exit(code)
}

struct Parsed {
    help: bool,
    cmd: String,
    name: String,
    no_restart: bool,
    add: bool,
    watch: Option<u64>,
    gateway: bool,
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    if args.iter().any(|a| a == "--help" || a == "-h" || a == "help") && args.len() == 1 {
        return Ok(Parsed {
            help: true,
            cmd: String::new(),
            name: String::new(),
            no_restart: false,
            add: false,
            watch: None,
            gateway: false,
        });
    }
    let mut parsed = Parsed {
        help: false,
        cmd: args.first().cloned().unwrap_or_default(),
        name: String::new(),
        no_restart: false,
        add: false,
        watch: None,
        gateway: false,
    };
    let mut positional = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--help" | "-h" => parsed.help = true,
            "--no-restart" => parsed.no_restart = true,
            "--add" => parsed.add = true,
            "--gateway" => parsed.gateway = true,
            "--watch" => {
                i += 1;
                let n = args.get(i).ok_or("--watch needs a number of seconds")?;
                let secs: u64 = n.parse().map_err(|_| format!("--watch {n} is not a number"))?;
                parsed.watch = Some(secs.max(1));
            }
            _ if a.starts_with('-') => return Err(format!("unknown flag {a}")),
            _ => positional.push(a.clone()),
        }
        i += 1;
    }
    if parsed.cmd == "start" {
        if positional.is_empty() {
            return Err("start needs a service name".into());
        }
        parsed.name = positional.join(" ");
    } else if !positional.is_empty() {
        return Err(format!("unexpected argument {}", positional[0]));
    }
    Ok(parsed)
}

fn print_usage() {
    println!(
        "\
server-watcher            open the desktop window
server-watcher check      one pass, restart anything down
server-watcher run        keep watching
server-watcher list       print the configured services
server-watcher start NAME start one service
server-watcher scan       list listening python/node processes
server-watcher metrics    print dashboard fields from the metrics URL

  --no-restart     report only (check, run)
  --add            append main scan rows to the config (scan)
  --watch SECONDS  repeat metrics
  --gateway        on Linux, reach localhost through the WSL default route"
    );
}

fn eprint_usage() {
    let _ = writeln!(io::stderr(), "run `server-watcher help` for commands");
}

fn log(paths: &Paths, msg: &str) {
    let line = format!("[{}] {msg}", clock());
    println!("{line}");
    append_log(&paths.log(), &line);
}

fn cmd_list(paths: &Paths, services: &[Service]) -> i32 {
    let headers = [
        "NAME", "HOST", "PORT", "INTERVAL", "URL", "CMD", "CWD", "AUTO", "RESTARTS",
    ];
    let rows: Vec<Vec<String>> = services
        .iter()
        .map(|s| {
            let cwd = if cfg!(unix) {
                textutil::to_wsl_path(&s.cwd)
            } else {
                s.cwd.clone()
            };
            vec![
                s.name.clone(),
                if s.host.is_empty() { "127.0.0.1".into() } else { s.host.clone() },
                s.port.to_string(),
                s.interval.to_string(),
                s.url.clone(),
                s.cmd.join(" "),
                cwd,
                if s.auto_restart { "yes" } else { "no" }.into(),
                s.restarts.to_string(),
            ]
        })
        .collect();
    print_table(&headers, &rows);
    println!("\nconfig: {}", paths.config().display());
    0
}

fn cmd_start(paths: &Paths, services: &[Service], name: &str) -> i32 {
    let Some(svc) = services.iter().find(|s| s.name == name) else {
        eprintln!("no service named {name:?}");
        return 1;
    };
    if !is_local(&svc.host) {
        log(paths, &format!("{} {}:{} is remote, cannot start locally", svc.name, svc.host, svc.port));
        return 0;
    }
    match start_service(svc, paths, false) {
        Ok(_) => log(paths, &format!("{} ({}) manual start: {}", svc.name, svc.port, svc.cmd.join(" "))),
        Err(e) => log(paths, &format!("FAILED {}: {e}", svc.name)),
    }
    0
}

fn cmd_scan(paths: &Paths, services: &mut Vec<Service>, add: bool) -> i32 {
    let found = match scan() {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("scan failed: {e}");
            return 1;
        }
    };
    let headers = ["PROCESS", "PATH", "CWD", "PORT", "PID", "FLAG", "COMMAND"];
    let rows: Vec<Vec<String>> = found
        .iter()
        .map(|c| {
            vec![
                c.process.clone(),
                c.path.clone(),
                c.cwd.clone(),
                c.port.to_string(),
                c.pid.to_string(),
                c.flag.clone(),
                c.cmdline.clone(),
            ]
        })
        .collect();
    print_table(&headers, &rows);
    println!("\n{} listening process(es)", found.len());
    if add {
        let mut n = 0;
        for c in found.iter().filter(|c| c.flag == "main") {
            services.push(Service {
                name: format!("{} :{}", c.process, c.port),
                host: "127.0.0.1".into(),
                port: c.port,
                interval: 60,
                url: String::new(),
                cmd: c.cmd.clone(),
                cwd: c.cwd.clone(),
                auto_restart: true,
                restarts: 0,
                extra: Default::default(),
            });
            n += 1;
        }
        if let Err(e) = save_services(&paths.config(), services) {
            eprintln!("save failed: {e}");
            return 1;
        }
        log(paths, &format!("added {n} scanned service(s) to {}", paths.config().display()));
    }
    let json_rows: Vec<Value> = found
        .iter()
        .map(|c| {
            json!({
                "process": c.process,
                "path": c.path,
                "cwd": c.cwd,
                "port": c.port,
                "pid": c.pid,
                "flag": c.flag,
                "command": c.cmdline,
            })
        })
        .collect();
    match config::write_export(&paths.scan_export(), &["process", "path", "cwd", "port", "pid", "flag", "command"], &rows, &Value::Array(json_rows))
    {
        Ok((csv, json_path)) => println!("exported {} / {}", csv.display(), json_path.display()),
        Err(e) => eprintln!("export failed: {e}"),
    }
    0
}

fn cmd_metrics(paths: &Paths, watch: Option<u64>, gateway_flag: bool) -> i32 {
    install_ctrlc();
    let dash = load_dashboard(&paths.dashboard());
    let gateway = if gateway_flag { gateway_ip() } else { String::new() };
    if gateway_flag {
        println!("gateway: {}", if gateway.is_empty() { "no default route, using localhost" } else { gateway.as_str() });
    }
    let url = textutil::rewrite_local_host(&dash.url, &gateway);
    loop {
        let data = match netcheck::fetch_metrics(&url, &dash.metrics_token, Duration::from_secs(3)) {
            Ok(v) => v,
            Err(e) => {
                println!("fetch failed: {e}");
                return 1;
            }
        };
        print_metric_tree(&data, &dash.fields);
        let Some(secs) = watch else { return 0 };
        if sleep_or_stop(secs) {
            return 0;
        }
    }
}

fn print_metric_tree(data: &Value, fields: &[String]) {
    let Some(obj) = data.as_object() else {
        println!("{data}");
        return;
    };
    for (group, value) in obj {
        if let Some(keys) = value.as_object() {
            let picked: Vec<(&String, &Value)> = keys
                .iter()
                .filter(|(k, v)| fields.iter().any(|f| f == *k) && !v.is_array() && !v.is_object())
                .collect();
            if picked.is_empty() {
                continue;
            }
            println!("[{group}]");
            for (k, v) in picked {
                let shown = if v.is_null() || v.as_str().is_some_and(|s| s.is_empty()) {
                    "-".to_string()
                } else {
                    v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string())
                };
                println!("  {k}: {shown}");
            }
        } else if fields.iter().any(|f| f == group) && !value.is_array() && !value.is_object() {
            let shown = if value.is_null() || value.as_str().is_some_and(|s| s.is_empty()) {
                "-".into()
            } else {
                value.as_str().map(|s| s.to_string()).unwrap_or_else(|| value.to_string())
            };
            println!("{group}: {shown}");
        }
    }
}

fn cmd_check(paths: &Paths, services: &mut [Service], no_restart: bool, gateway_flag: bool, watch: bool) -> i32 {
    let gateway = if gateway_flag { gateway_ip() } else { String::new() };
    if gateway_flag {
        println!("gateway: {}", if gateway.is_empty() { "no default route, using localhost" } else { gateway.as_str() });
    }
    let mut last: HashMap<usize, Instant> = HashMap::new();
    let down = check_all(paths, services, &mut last, !no_restart, &gateway);
    if !watch {
        return if down > 0 { 1 } else { 0 };
    }
    install_ctrlc();
    println!("watching {} service(s), Ctrl+C to stop", services.len());
    let pause = services.iter().map(|s| s.interval.max(1)).min().unwrap_or(1);
    loop {
        if sleep_or_stop(pause) {
            println!("\nstopped");
            return 0;
        }
        check_all(paths, services, &mut last, !no_restart, &gateway);
    }
}

fn sleep_or_stop(secs: u64) -> bool {
    for _ in 0..secs {
        if STOP.load(Ordering::SeqCst) {
            return true;
        }
        thread::sleep(Duration::from_secs(1));
    }
    STOP.load(Ordering::SeqCst)
}

fn install_ctrlc() {
    #[cfg(windows)]
    unsafe {
        SetConsoleCtrlHandler(Some(on_ctrl), 1);
    }
    #[cfg(unix)]
    unsafe {
        signal(2, on_sig as usize);
    }
}

#[cfg(windows)]
extern "system" fn on_ctrl(_kind: u32) -> i32 {
    STOP.store(true, Ordering::SeqCst);
    1
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

#[cfg(unix)]
extern "C" fn on_sig(_sig: i32) {
    STOP.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}

fn check_all(
    paths: &Paths,
    services: &mut [Service],
    last: &mut HashMap<usize, Instant>,
    restart: bool,
    gateway: &str,
) -> usize {
    let mut rows = Vec::new();
    let mut up = 0usize;
    let mut down = 0usize;
    let mut dirty = false;
    for (i, svc) in services.iter_mut().enumerate() {
        let due = match last.get(&i) {
            None => true,
            Some(t) => t.elapsed() >= Duration::from_secs(svc.interval.max(1)),
        };
        if !due {
            continue;
        }
        last.insert(i, Instant::now());
        let (port_ok, healthy) = probe(&svc.host, svc.port, &svc.url, gateway);
        let host = textutil::probe_host(&svc.host, gateway);
        if healthy {
            up += 1;
            rows.push(row("RUNNING", svc, &host));
            continue;
        }
        down += 1;
        let reason = if port_ok { "HTTP fail" } else { "port closed" };
        if !restart {
        } else if !is_local(&svc.host) {
            log(paths, &format!("{} ({reason}) -> remote, not startable", svc.name));
        } else if !svc.auto_restart {
            log(paths, &format!("{} ({reason}) -> auto-restart off", svc.name));
        } else {
            log(paths, &format!("{} ({reason}) -> starting", svc.name));
            match start_service(svc, paths, false) {
                Ok(_) => {
                    svc.restarts += 1;
                    dirty = true;
                    log(paths, &format!("started: {} (total restarts: {})", svc.cmd.join(" "), svc.restarts));
                }
                Err(e) => log(paths, &format!("FAILED {}: {e}", svc.name)),
            }
        }
        rows.push(row("DOWN", svc, &host));
    }
    if dirty {
        if let Err(e) = save_services(&paths.config(), services) {
            log(paths, &format!("FAILED to save settings: {e}"));
        }
    }
    print_table(
        &["STATUS", "NAME", "HOST", "PORT", "INTERVAL", "RESTARTS", "AUTO"],
        &rows,
    );
    println!("servers up {up} / down {down}");
    down
}

fn row(state: &str, svc: &Service, host: &str) -> Vec<String> {
    vec![
        state.into(),
        svc.name.clone(),
        host.into(),
        svc.port.to_string(),
        svc.interval.to_string(),
        svc.restarts.to_string(),
        if svc.auto_restart { "yes" } else { "no" }.into(),
    ]
}

fn gateway_ip() -> String {
    let Ok(out) = Command::new("ip").args(["route"]).output() else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[0] == "default" && parts[1] == "via" {
            return parts[2].to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flags() {
        let args = ["check".into(), "--no-restart".into(), "--gateway".into()];
        let p = parse(&args).unwrap();
        assert!(p.no_restart && p.gateway && p.cmd == "check");
        let args = ["start".into(), "PTCG".into(), "Web".into()];
        let p = parse(&args).unwrap();
        assert_eq!(p.name, "PTCG Web");
        assert!(parse(&["scan".into(), "extra".into()]).is_err());
    }
}
