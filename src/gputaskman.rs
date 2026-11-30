use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

const DEFAULT_EXE: &str =
    r"C:\AI_Server\Tools\gputaskman\gputaskman-0.3.4-windows-x64\gputaskman.exe";
const TIMEOUT: Duration = Duration::from_secs(8);

pub fn collect_values(configured_exe: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let exe = exe_path(configured_exe);
    let output = run(&exe)?;
    let data: Value = serde_json::from_slice(&output).map_err(|e| format!("invalid JSON: {e}"))?;
    values_from_json(&data)
}

fn exe_path(configured_exe: Option<&str>) -> PathBuf {
    configured_exe
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("GPUTASKMAN_EXE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_EXE))
}

fn run(exe: &PathBuf) -> Result<Vec<u8>, String> {
    let mut command = Command::new(exe);
    command
        .arg("--json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }

    let mut child = command
        .spawn()
        .map_err(|e| format!("start {}: {e}", exe.display()))?;
    let stdout = child.stdout.take().ok_or("GpuTaskMan stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("GpuTaskMan stderr unavailable")?;
    let stdout_reader = thread::spawn(move || read_all(stdout));
    let stderr_reader = thread::spawn(move || read_all(stderr));
    let started = Instant::now();

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TIMEOUT => thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = join_reader(stdout_reader);
                let _ = join_reader(stderr_reader);
                return Err(format!("timed out after {} seconds", TIMEOUT.as_secs()));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = join_reader(stdout_reader);
                let _ = join_reader(stderr_reader);
                return Err(format!("wait for GpuTaskMan: {error}"));
            }
        }
    };

    let stdout = join_reader(stdout_reader)?;
    let stderr = join_reader(stderr_reader)?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr);
        return Err(format!("exited with {status}: {}", detail.trim()));
    }
    Ok(stdout)
}

fn read_all(mut reader: impl Read) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    reader.read_to_end(&mut output)?;
    Ok(output)
}

fn join_reader(reader: thread::JoinHandle<io::Result<Vec<u8>>>) -> Result<Vec<u8>, String> {
    reader
        .join()
        .map_err(|_| "GpuTaskMan output reader stopped unexpectedly".to_string())?
        .map_err(|e| format!("read GpuTaskMan output: {e}"))
}

fn values_from_json(data: &Value) -> Result<Vec<(String, String)>, String> {
    let device = data.get("device").unwrap_or(&Value::Null);
    let mut values = Vec::new();

    if let Some(name) = data
        .get("gpu")
        .and_then(Value::as_str)
        .or_else(|| device.get("name").and_then(Value::as_str))
        .filter(|name| !name.is_empty())
    {
        values.push(("gpu_name".into(), name.into()));
    }

    let used = data
        .get("vram_used")
        .and_then(Value::as_u64)
        .or_else(|| device.get("mem_used").and_then(Value::as_u64));
    let total = data
        .get("vram_total")
        .and_then(Value::as_u64)
        .or_else(|| device.get("mem_total").and_then(Value::as_u64));
    if let (Some(used), Some(total)) = (used, total) {
        let pct = if total > 0 {
            format!(
                " ({}%)",
                (used as f64 / total as f64 * 100.0).round() as u64
            )
        } else {
            String::new()
        };
        values.push((
            "vram_usage".into(),
            format!("{} / {}{pct}", format_bytes(used), format_bytes(total)),
        ));
    }

    if let Some(temp) = device.get("temp").and_then(Value::as_f64) {
        values.push(("gpu_temp".into(), format!("{temp:.0} C")));
    }
    if let Some(power) = device.get("power_w").and_then(Value::as_f64) {
        values.push(("gpu_power".into(), format!("{power:.1} W")));
    }

    let mut processes: Vec<(u64, String)> = data
        .get("processes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|process| {
            let name = process.get("name")?.as_str()?;
            let vram = process.get("vram_bytes").and_then(Value::as_u64)?;
            let pid = process
                .get("pid")
                .map(Value::to_string)
                .unwrap_or_else(|| "?".into());
            Some((vram, format!("{name} (PID {pid}), {}", format_bytes(vram))))
        })
        .collect();
    processes.sort_by(|a, b| b.0.cmp(&a.0));
    for (index, (_, process)) in processes.into_iter().take(3).enumerate() {
        values.push((format!("gpu_process_{}", index + 1), process));
    }

    if values.is_empty() {
        return Err("GpuTaskMan returned no displayable GPU data".into());
    }
    Ok(values)
}

fn format_bytes(bytes: u64) -> String {
    for (unit, divisor) in [("GB", 1_000_000_000), ("MB", 1_000_000), ("KB", 1_000)] {
        if bytes >= divisor {
            return format!("{:.1} {unit}", bytes as f64 / divisor as f64);
        }
    }
    format!("{bytes} B")
}

pub fn field_title(key: &str) -> &str {
    match key {
        "gpu_name" => "GPU",
        "vram_usage" => "VRAM",
        "gpu_temp" => "GPU temp",
        "gpu_power" => "GPU power",
        "gpu_process_1" => "Top VRAM process",
        "gpu_process_2" => "Next VRAM process",
        "gpu_process_3" => "Third VRAM process",
        _ => key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_gputaskman_output_to_gpu_only_tiles() {
        let data = serde_json::json!({
            "gpu": "RTX Test",
            "vram_used": 8_000_000_000u64,
            "vram_total": 16_000_000_000u64,
            "device": { "temp": 42, "power_w": 99.5 },
            "processes": [
                { "name": "first.exe", "pid": 42, "vram_bytes": 4_000_000_000u64 },
                { "name": "second.exe", "pid": 43, "vram_bytes": 2_000_000_000u64 },
                { "name": "third.exe", "pid": 44, "vram_bytes": 1_000_000_000u64 },
                { "name": "fourth.exe", "pid": 45, "vram_bytes": 500_000_000u64 }
            ]
        });

        let values = values_from_json(&data).unwrap();
        assert_eq!(values[0], ("gpu_name".into(), "RTX Test".into()));
        assert!(values
            .iter()
            .any(|(key, value)| key == "vram_usage" && value.contains("50%")));
        assert_eq!(values[4].0, "gpu_process_1");
        assert!(values[4].1.starts_with("first.exe"));
        assert_eq!(values.len(), 7);
    }

    #[test]
    fn rejects_empty_gputaskman_output() {
        assert!(values_from_json(&Value::Null).is_err());
    }
}
