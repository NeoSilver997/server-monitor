//! Small pure helpers shared by the watcher, the CLI and the UI.

use std::path::{Path, PathBuf};

pub const LOG_MAX_BYTES: u64 = 1_000_000;
pub const LOG_KEEP: u32 = 5;
pub const CONSOLE_TAIL_BYTES: u64 = 200_000;

pub const LOCAL_HOSTS: &[&str] = &["", "127.0.0.1", "localhost", "::1"];
pub const SCAN_EXES: &[&str] = &["python.exe", "pythonw.exe", "node.exe"];
pub const SCAN_BIND_HOSTS: &[&str] = &["0.0.0.0", "127.0.0.1", "::", "::1", "*"];
pub const SCRIPT_EXTS: &[&str] = &[".js", ".mjs", ".cjs", ".ts", ".py", ".bat", ".cmd", ".sh"];
pub const WORKER_PATTERNS: &[&str] = &[
    "webpack-loaders.js",
    "postcss.js",
    "start-server.js",
    "next-router-worker",
    "jest-worker",
    "tsx-loader",
    "babel-loader",
    "css-loader",
    "sass-loader",
    "file-loader",
    "url-loader",
    "mini-css-extract-plugin",
    "fork-ts-checker",
    "eslint-webpack-plugin",
];

pub fn clock() -> String {
    let p = local_parts();
    format!("{:02}:{:02}:{:02}", p.hour, p.minute, p.second)
}

pub fn today() -> String {
    let p = local_parts();
    format!("{:04}-{:02}-{:02}", p.year, p.month, p.day)
}

pub fn stamp() -> String {
    let p = local_parts();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

struct LocalParts {
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
    second: i32,
}

fn local_parts() -> LocalParts {
    #[cfg(windows)]
    {
        let mut st = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        return LocalParts {
            year: st.year as i32,
            month: st.month as i32,
            day: st.day as i32,
            hour: st.hour as i32,
            minute: st.minute as i32,
            second: st.second as i32,
        };
    }
    #[cfg(unix)]
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut out = unsafe { std::mem::zeroed() };
        let tm = unsafe { localtime_r(&t, &mut out) };
        if tm.is_null() {
            return LocalParts { year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
        }
        return LocalParts {
            year: unsafe { (*tm).tm_year } + 1900,
            month: unsafe { (*tm).tm_mon } + 1,
            day: unsafe { (*tm).tm_mday },
            hour: unsafe { (*tm).tm_hour },
            minute: unsafe { (*tm).tm_min },
            second: unsafe { (*tm).tm_sec },
        };
    }
    #[cfg(not(any(unix, windows)))]
    {
        LocalParts { year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0 }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(st: *mut SystemTime);
}

#[cfg(windows)]
#[repr(C)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

#[cfg(unix)]
#[repr(C)]
struct LibcTm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: i64,
    tm_zone: *const i8,
}

#[cfg(unix)]
extern "C" {
    fn localtime_r(t: *const i64, out: *mut LibcTm) -> *mut LibcTm;
}

pub fn is_local(host: &str) -> bool {
    LOCAL_HOSTS.contains(&host)
}

/// Quote-aware split. A quote toggles; whitespace outside quotes separates arguments.
pub fn split_command(cmdline: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in cmdline.chars() {
        if ch == '"' {
            quoted = !quoted;
        } else if ch.is_whitespace() && !quoted {
            if !cur.is_empty() {
                args.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// Settings args box: one argument per line. A line that contains a quote is split quote-aware.
pub fn arg_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.contains('"') {
            out.extend(split_command(line));
        } else {
            out.push(line.to_string());
        }
    }
    out
}

pub fn service_slug(name: &str, port: u16) -> String {
    let raw = format!("{name}_{port}");
    let mut out = String::new();
    let mut prev_us = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    out.trim_matches('_').to_string()
}

pub fn clip(text: &str, length: usize) -> String {
    let count = text.chars().count();
    if count <= length {
        return text.to_string();
    }
    let mut s: String = text.chars().take(length.saturating_sub(1)).collect();
    s.push('…');
    s
}

pub fn first_number(text: &str) -> Option<f64> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        if b[i] == b'-' {
            i += 1;
        }
        let digs = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i > digs {
            if i < b.len() && b[i] == b'.' {
                let dot = i;
                i += 1;
                let frac = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                if i == frac {
                    i = dot;
                }
            }
            if let Ok(n) = text[start..i].parse::<f64>() {
                return Some(n);
            }
        }
        i = start + 1;
    }
    None
}

pub fn is_worker(cmdline: &str) -> bool {
    if cmdline.is_empty() {
        return true;
    }
    let lower = cmdline.to_lowercase();
    WORKER_PATTERNS.iter().any(|pat| lower.contains(pat))
}

pub fn script_ext(token: &str) -> bool {
    let lower = token.to_lowercase();
    SCRIPT_EXTS.iter().any(|ext| lower.ends_with(ext))
}

pub fn guess_cwd(cmd: &[String]) -> String {
    for token in cmd.iter().skip(1) {
        let path = Path::new(token);
        if path.is_absolute() && script_ext(token) && !token.to_lowercase().contains("node_modules")
        {
            return path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
        }
    }
    String::new()
}

/// `C:\foo\bar` -> `/mnt/c/foo/bar`. A path that is not a Windows drive path is returned as-is.
pub fn to_wsl_path(path: &str) -> String {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
    {
        let drive = (b[0] as char).to_ascii_lowercase();
        let rest = path[3..].replace('\\', "/");
        return format!("/mnt/{drive}/{rest}");
    }
    path.to_string()
}

pub fn numbered(path: &Path, n: u32) -> PathBuf {
    PathBuf::from(format!("{}.{n}", path.display()))
}

pub fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(cell.len());
            }
        }
    }
    let line = |cells: &[String]| {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{c:<width$}", width = widths.get(i).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join("  ")
    };
    println!(
        "{}",
        line(&headers.iter().map(|h| (*h).to_string()).collect::<Vec<_>>())
    );
    println!(
        "{}",
        widths
            .iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join("  ")
    );
    for row in rows {
        println!("{}", line(row));
    }
}

/// Replace a localhost host in an http(s) URL. Leaves every other URL alone.
pub fn rewrite_local_host(url: &str, gateway: &str) -> String {
    if gateway.is_empty() {
        return url.to_string();
    }
    for host in ["127.0.0.1", "localhost", "[::1]", "::1"] {
        let marker = format!("//{host}");
        if let Some(i) = url.find(&marker) {
            let rest = &url[i + 2 + host.len()..];
            return format!("{}//{gateway}{rest}", &url[..i]);
        }
    }
    url.to_string()
}

pub fn probe_host(host: &str, gateway: &str) -> String {
    if !gateway.is_empty() && is_local(host) {
        gateway.to_string()
    } else if host.is_empty() {
        "127.0.0.1".to_string()
    } else {
        host.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quotes_and_keeps_spaced_paths() {
        assert_eq!(
            split_command(r#"node "C:\Program Files\app\server.js" --port 1"#),
            vec![
                "node",
                r"C:\Program Files\app\server.js",
                "--port",
                "1"
            ]
        );
    }

    #[test]
    fn arg_lines_one_per_line_and_legacy_quotes() {
        let text = "server.js\n--listen\n\"two words\" still";
        assert_eq!(
            arg_lines(text),
            vec!["server.js", "--listen", "two words", "still"]
        );
    }

    #[test]
    fn slug_collapses_punctuation() {
        assert_eq!(service_slug("PTCG Web", 4400), "PTCG_Web_4400");
        assert_eq!(service_slug("a  b", 1), "a_b_1");
    }

    #[test]
    fn first_number_reads_the_display_string() {
        assert_eq!(first_number("GPU load 80%"), Some(80.0));
        assert_eq!(first_number("-12.5 C"), Some(-12.5));
        assert_eq!(first_number("idle"), None);
    }

    #[test]
    fn clip_uses_an_ellipsis() {
        assert_eq!(clip("hello", 32), "hello");
        assert_eq!(clip("abcdefghijklmnopqrstuvwxyz012345", 8), "abcdefg…");
    }

    #[test]
    fn wsl_maps_drive_letters() {
        assert_eq!(
            to_wsl_path(r"C:\AI_Server\Coding"),
            "/mnt/c/AI_Server/Coding"
        );
        assert_eq!(to_wsl_path("/tmp/x"), "/tmp/x");
    }

    #[test]
    fn workers_and_cwd_guess() {
        assert!(is_worker("node jest-worker/build/index.js"));
        assert!(!is_worker("node server.js"));
        assert!(is_worker(""));
        assert_eq!(
            guess_cwd(&[
                "node".into(),
                r"C:\proj\server.js".into(),
            ]),
            r"C:\proj"
        );
        assert_eq!(
            guess_cwd(&["node".into(), r"C:\proj\node_modules\x\index.js".into()]),
            ""
        );
    }

    #[test]
    fn rewrite_only_local_urls() {
        assert_eq!(
            rewrite_local_host("http://127.0.0.1:8080/metrics", "172.20.0.1"),
            "http://172.20.0.1:8080/metrics"
        );
        assert_eq!(
            rewrite_local_host("http://example.com/metrics", "172.20.0.1"),
            "http://example.com/metrics"
        );
    }
}
