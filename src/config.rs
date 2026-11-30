//! `server_watcher_settings.json`, `dashboard_settings.json` and `daily_extremes.json`.
//!
//! Unknown JSON keys are kept. The dashboard file in particular may hold fields this
//! watcher does not use, and a save must not drop them.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const DEFAULT_URL: &str = "http://127.0.0.1:8080/metrics";

pub const DEFAULT_FIELDS: &[&str] = &[
    "speed", "gpu_load", "vram", "temp", "power", "pcie_rx", "cpu", "disk_read", "state",
    "context",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    #[serde(default = "default_host")]
    pub host: String,
    pub port: u16,
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub cmd: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default = "default_true")]
    pub auto_restart: bool,
    #[serde(default)]
    pub restarts: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_host() -> String {
    "127.0.0.1".into()
}
fn default_interval() -> u64 {
    60
}
fn default_true() -> bool {
    true
}

impl Service {
    pub fn key(&self) -> String {
        let host = if self.host.is_empty() {
            "127.0.0.1"
        } else {
            &self.host
        };
        format!("{} {host}:{}", self.name, self.port)
    }

    pub fn defaults() -> Self {
        Self {
            name: "Web Server 2".into(),
            host: "127.0.0.1".into(),
            port: 8080,
            interval: 300,
            url: String::new(),
            cmd: vec![
                "python".into(),
                "-m".into(),
                "http.server".into(),
                "8080".into(),
            ],
            cwd: String::new(),
            auto_restart: true,
            restarts: 0,
            extra: Map::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Dashboard {
    #[serde(default = "default_dash_url")]
    pub url: String,
    #[serde(default)]
    pub metrics_token: String,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default = "default_refresh")]
    pub refresh: u64,
    #[serde(default = "default_fields")]
    pub fields: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_dash_url() -> String {
    DEFAULT_URL.into()
}
fn default_opacity() -> f64 {
    0.85
}
fn default_refresh() -> u64 {
    30
}
fn default_fields() -> Vec<String> {
    DEFAULT_FIELDS.iter().map(|s| (*s).to_string()).collect()
}

impl Default for Dashboard {
    fn default() -> Self {
        Self {
            url: default_dash_url(),
            metrics_token: String::new(),
            opacity: default_opacity(),
            refresh: default_refresh(),
            fields: default_fields(),
            extra: Map::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Daily {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub fields: BTreeMap<String, Vec<f64>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Daily {
    fn default() -> Self {
        Self {
            date: String::new(),
            fields: BTreeMap::new(),
            extra: Map::new(),
        }
    }
}

pub fn load_services(path: &Path) -> Result<Vec<Service>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let data: Vec<Service> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if data.is_empty() {
        return Err("settings array is empty".into());
    }
    Ok(data)
}

/// Missing or unreadable settings fall back to the built-in default. The file is not written
/// until something is actually saved.
pub fn load_services_or_default(path: &Path) -> Vec<Service> {
    match load_services(path) {
        Ok(list) => list,
        Err(_) => vec![Service::defaults()],
    }
}

pub fn save_services(path: &Path, services: &[Service]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(services).map_err(|e| e.to_string())?;
    fs::write(path, text + "\n").map_err(|e| e.to_string())
}

pub fn load_dashboard(path: &Path) -> Dashboard {
    let Ok(text) = fs::read_to_string(path) else {
        return Dashboard::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_dashboard(path: &Path, dash: &Dashboard) -> Result<(), String> {
    let text = serde_json::to_string_pretty(dash).map_err(|e| e.to_string())?;
    fs::write(path, text + "\n").map_err(|e| e.to_string())
}

pub fn load_daily(path: &Path) -> Daily {
    let Ok(text) = fs::read_to_string(path) else {
        return Daily::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn write_export(
    base: &Path,
    headers: &[&str],
    rows: &[Vec<String>],
    json_body: &Value,
) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let csv_path = base.with_extension("csv");
    let json_path = base.with_extension("json");
    let mut csv = String::from("\u{feff}");
    csv.push_str(&headers.iter().map(|h| crate::textutil::csv_cell(h)).collect::<Vec<_>>().join(","));
    csv.push('\n');
    for row in rows {
        csv.push_str(
            &row.iter()
                .map(|c| crate::textutil::csv_cell(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        csv.push('\n');
    }
    fs::write(&csv_path, csv).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(json_body).map_err(|e| e.to_string())?;
    fs::write(&json_path, json + "\n").map_err(|e| e.to_string())?;
    Ok((csv_path, json_path))
}

pub fn save_daily(path: &Path, daily: &Daily) -> Result<(), String> {
    let text = serde_json::to_string_pretty(daily).map_err(|e| e.to_string())?;
    fs::write(path, text + "\n").map_err(|e| e.to_string())
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub root: std::path::PathBuf,
}

impl Paths {
    pub fn cwd() -> Self {
        Self {
            root: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        }
    }

    pub fn config(&self) -> std::path::PathBuf {
        self.root.join("server_watcher_settings.json")
    }
    pub fn log(&self) -> std::path::PathBuf {
        self.root.join("server_watcher.log")
    }
    pub fn dashboard(&self) -> std::path::PathBuf {
        self.root.join("dashboard_settings.json")
    }
    pub fn daily(&self) -> std::path::PathBuf {
        self.root.join("daily_extremes.json")
    }
    pub fn service_logs(&self) -> std::path::PathBuf {
        self.root.join("service_logs")
    }
    pub fn scan_export(&self) -> std::path::PathBuf {
        self.root.join("scan_export")
    }
    pub fn config_export(&self) -> std::path::PathBuf {
        self.root.join("config_export")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_settings_round_trip() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("server_watcher_settings.sample.json");
        let svcs = load_services(&sample).expect("sample");
        assert_eq!(svcs.len(), 2);
        assert_eq!(svcs[0].port, 4001);
        assert!(!svcs[1].auto_restart);
        let dir = std::env::temp_dir().join("wsm-rust-cfg-test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("settings.json");
        save_services(&path, &svcs).unwrap();
        let again = load_services(&path).unwrap();
        assert_eq!(again[0].cmd.len(), 2);
        assert_eq!(again[1].url, "http://127.0.0.1:8080/metrics");
    }

    #[test]
    fn dashboard_keeps_unknown_keys() {
        let dir = std::env::temp_dir().join("wsm-rust-cfg-test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("dash.json");
        fs::write(
            &path,
            r#"{"url":"http://127.0.0.1:9/metrics","metrics_token":"test-token","opacity":0.5,"refresh":12,"fields":["cpu"],"note":"keep-me"}"#,
        )
        .unwrap();
        let dash = load_dashboard(&path);
        assert_eq!(dash.extra.get("note").and_then(|v| v.as_str()), Some("keep-me"));
        save_dashboard(&path, &dash).unwrap();
        let again = load_dashboard(&path);
        assert_eq!(again.extra.get("note").and_then(|v| v.as_str()), Some("keep-me"));
        assert_eq!(again.metrics_token, "test-token");
        assert_eq!(again.fields, vec!["cpu".to_string()]);
    }

    #[test]
    fn live_files_parse_when_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let settings = root.join("server_watcher_settings.json");
        if settings.exists() {
            let svcs = load_services(&settings).expect("live settings");
            assert!(svcs.iter().all(|s| !s.name.is_empty()));
        }
        let dash = root.join("dashboard_settings.json");
        if dash.exists() {
            let d = load_dashboard(&dash);
            assert!(d.url.starts_with("http"));
            assert!(!d.fields.is_empty());
        }
    }
}
