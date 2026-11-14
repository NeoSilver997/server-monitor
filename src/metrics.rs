//! Turn a `/metrics` JSON document into the dashboard tile strings.
//!
//! Field keys and titles match `FIELD_TITLES` in the Python watcher. The order of
//! `FIELD_GROUPS` is the order the Settings picker shows, and the tie-break when two
//! tiles share a number.

use serde_json::Value;

pub const FIELD_GROUPS: &[(&str, &[&str])] = &[
    (
        "hardware",
        &[
            "speed", "gpu_load", "vram", "temp", "power", "pcie_rx", "pcie_tx", "pcie_gen", "cpu",
            "ram", "disk_read", "disk_write",
        ],
    ),
    (
        "engine",
        &[
            "model", "version", "max_context", "context", "kv", "kv_resident", "expert_slots",
            "expert_cache", "arena", "pool_workers", "images", "spec", "mtp_max", "lookup",
        ],
    ),
    (
        "live",
        &[
            "state", "queued", "phase", "prompt_tokens", "prompt_read", "prompt_total",
            "generated", "max_tokens", "elapsed", "tok_s", "tok_s_mean", "prefill_mean",
        ],
    ),
    (
        "totals",
        &[
            "requests", "t_prompt", "t_reused", "t_output", "t_hit", "t_prompt_ms", "t_decode_ms",
            "drafts", "requests_kept",
        ],
    ),
    (
        "conversation_cache",
        &[
            "cc_enabled", "cc_slots", "cc_parked", "cc_bytes", "cc_evictions", "cc_parks",
            "cc_restores", "cc_requests", "cc_reused", "cc_hit",
        ],
    ),
    (
        "hardware_static",
        &["gpu_name", "cpu_name", "cores", "threads", "gpu_count"],
    ),
];

pub fn field_title(key: &str) -> &str {
    match key {
        "speed" => "Speed",
        "gpu_load" => "GPU load",
        "vram" => "VRAM",
        "temp" => "GPU temp",
        "power" => "Power",
        "pcie_rx" => "PCIe rx",
        "pcie_tx" => "PCIe tx",
        "pcie_gen" => "PCIe gen",
        "cpu" => "CPU",
        "ram" => "RAM",
        "disk_read" => "Disk read",
        "disk_write" => "Disk write",
        "model" => "Model",
        "version" => "Engine ver",
        "max_context" => "Max context",
        "context" => "Context used",
        "kv" => "KV type",
        "kv_resident" => "KV resident",
        "expert_slots" => "Expert slots",
        "expert_cache" => "Expert cache",
        "arena" => "Arena",
        "pool_workers" => "Pool workers",
        "images" => "Images",
        "spec" => "Spec",
        "mtp_max" => "MTP max",
        "lookup" => "Lookup",
        "state" => "State",
        "queued" => "Queued",
        "phase" => "Phase",
        "prompt_tokens" => "Prompt tokens",
        "prompt_read" => "Prompt read",
        "prompt_total" => "Prompt total",
        "generated" => "Generated",
        "max_tokens" => "Max tokens",
        "elapsed" => "Elapsed",
        "tok_s" => "tok/s",
        "tok_s_mean" => "tok/s mean",
        "prefill_mean" => "Prefill tok/s",
        "requests" => "Requests",
        "t_prompt" => "Total prompt",
        "t_reused" => "Total reused",
        "t_output" => "Total output",
        "t_hit" => "Hit rate",
        "t_prompt_ms" => "Prompt ms",
        "t_decode_ms" => "Decode ms",
        "drafts" => "Drafts",
        "requests_kept" => "Requests kept",
        "cc_enabled" => "CC enabled",
        "cc_slots" => "CC slots",
        "cc_parked" => "CC parked",
        "cc_bytes" => "CC bytes",
        "cc_evictions" => "CC evictions",
        "cc_parks" => "CC parks",
        "cc_restores" => "CC restores",
        "cc_requests" => "CC requests",
        "cc_reused" => "CC reused",
        "cc_hit" => "CC hit rate",
        "gpu_name" => "GPU",
        "cpu_name" => "CPU model",
        "cores" => "Cores",
        "threads" => "Threads",
        "gpu_count" => "GPU count",
        _ => key,
    }
}

pub fn known_field(key: &str) -> bool {
    FIELD_GROUPS.iter().any(|(_, keys)| keys.contains(&key))
}

pub fn all_field_keys() -> Vec<&'static str> {
    FIELD_GROUPS
        .iter()
        .flat_map(|(_, keys)| keys.iter().copied())
        .collect()
}

/// Rebuild `fields` from the number boxes. Blank or 0 hides a field. Ties keep group order.
pub fn fields_from_order(order: &[(String, i32)]) -> Vec<String> {
    let mut items: Vec<(i32, usize, String)> = Vec::new();
    for (idx, key) in all_field_keys().into_iter().enumerate() {
        if let Some((_, n)) = order.iter().find(|(k, _)| k == key) {
            if *n > 0 {
                items.push((*n, idx, key.to_string()));
            }
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    items.into_iter().map(|(_, _, k)| k).collect()
}

fn child<'a>(data: &'a Value, group: &str) -> Option<&'a serde_json::Map<String, Value>> {
    data.get(group).and_then(|v| v.as_object())
}

fn get<'a>(obj: Option<&'a serde_json::Map<String, Value>>, key: &str) -> Option<&'a Value> {
    obj.and_then(|o| o.get(key)).filter(|v| !v.is_null())
}

fn show(value: Option<&Value>, suffix: &str) -> String {
    let Some(value) = value else {
        return "-".into();
    };
    match value {
        Value::Null => "-".into(),
        Value::Bool(true) => format!("yes{suffix}"),
        Value::Bool(false) => format!("no{suffix}"),
        Value::String(s) if s.is_empty() => "-".into(),
        Value::String(s) => format!("{s}{suffix}"),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                format!("{i}{suffix}")
            } else if let Some(u) = n.as_u64() {
                format!("{u}{suffix}")
            } else if let Some(f) = n.as_f64() {
                format!("{}{suffix}", round1(f))
            } else {
                "-".into()
            }
        }
        _ => "-".into(),
    }
}

fn round1(v: f64) -> String {
    format!("{:.1}", (v * 10.0).round() / 10.0)
}

fn mib(value: Option<&Value>) -> String {
    let Some(n) = value.and_then(|v| v.as_f64()) else {
        return "-".into();
    };
    let v = n / 1024.0 / 1024.0;
    if v < 100.0 {
        round1(v)
    } else {
        format!("{}", v.round() as i64)
    }
}

fn pct(part: Option<&Value>, whole: Option<&Value>) -> String {
    let (Some(p), Some(w)) = (part.and_then(|v| v.as_f64()), whole.and_then(|v| v.as_f64())) else {
        return "-".into();
    };
    if w == 0.0 {
        return "-".into();
    }
    format!("{}%", (p / w * 100.0).round() as i64)
}

/// One display string per known field. Callers pick the ones the dashboard has selected.
pub fn metric_values(data: &Value) -> Vec<(&'static str, String)> {
    let hw = child(data, "hardware");
    let live = child(data, "live");
    let eng = child(data, "engine");
    let tot = child(data, "totals");
    let cc = child(data, "conversation_cache");
    let stat = child(data, "hardware_static");

    let speed = if get(live, "tok_s").is_some() {
        get(live, "tok_s")
    } else {
        get(hw, "tok_s")
    };

    let version = if let Some(v) = get(eng, "version") {
        if v.as_str().is_some_and(|s| s.is_empty()) {
            get(eng, "engine")
        } else {
            Some(v)
        }
    } else {
        get(eng, "engine")
    };

    vec![
        ("speed", show(speed, " tok/s")),
        ("gpu_load", show(get(hw, "gpu_util"), "%")),
        ("vram", pct(get(hw, "gpu_mem_used"), get(hw, "gpu_mem_total"))),
        ("temp", show(get(hw, "gpu_temp"), " C")),
        (
            "power",
            format!(
                "{} / {} W",
                show(get(hw, "gpu_power"), ""),
                show(get(hw, "gpu_power_limit"), "")
            ),
        ),
        ("pcie_rx", show(get(hw, "gpu_pcie_rx_mb"), " MB/s")),
        ("pcie_tx", show(get(hw, "gpu_pcie_tx_mb"), " MB/s")),
        (
            "pcie_gen",
            format!(
                "gen {} max {} x{}",
                show(get(hw, "gpu_pcie_gen"), ""),
                show(get(hw, "gpu_pcie_gen_max"), ""),
                show(get(hw, "gpu_pcie_width"), "")
            ),
        ),
        ("cpu", show(get(hw, "cpu"), "%")),
        ("ram", pct(get(hw, "ram_used"), get(hw, "ram_total"))),
        ("disk_read", show(get(hw, "disk_read_mb"), " MB/s")),
        ("disk_write", show(get(hw, "disk_write_mb"), " MB/s")),
        ("model", show(get(eng, "model"), "")),
        ("version", show(version, "")),
        ("max_context", show(get(eng, "max_context"), "")),
        ("context", pct(get(live, "prompt_total"), get(eng, "max_context"))),
        ("kv", show(get(eng, "kv"), "")),
        ("kv_resident", show(get(eng, "kv_resident"), "")),
        ("expert_slots", show(get(eng, "expert_slots"), "")),
        ("expert_cache", format!("{} MiB", show(get(eng, "expert_cache_mib"), ""))),
        ("arena", format!("{} MiB", show(get(eng, "arena_mib"), ""))),
        ("pool_workers", show(get(eng, "pool_workers"), "")),
        ("images", show(get(eng, "images"), "")),
        ("spec", show(get(eng, "spec"), "")),
        ("mtp_max", show(get(eng, "mtp_max"), "")),
        ("lookup", show(get(eng, "lookup"), "")),
        ("state", show(get(live, "state"), "")),
        ("queued", show(get(live, "queued"), "")),
        ("phase", show(get(live, "phase"), "")),
        ("prompt_tokens", show(get(live, "prompt_tokens"), "")),
        ("prompt_read", show(get(live, "prompt_read"), "")),
        ("prompt_total", show(get(live, "prompt_total"), "")),
        ("generated", show(get(live, "generated"), "")),
        ("max_tokens", show(get(live, "max_tokens"), "")),
        ("elapsed", show(get(live, "elapsed_s"), " s")),
        ("tok_s", show(get(live, "tok_s"), " tok/s")),
        ("tok_s_mean", show(get(live, "tok_s_mean"), " tok/s")),
        ("prefill_mean", show(get(live, "prefill_tok_s_mean"), " tok/s")),
        ("requests", show(get(tot, "requests"), "")),
        ("t_prompt", show(get(tot, "prompt_tokens"), "")),
        ("t_reused", show(get(tot, "reused"), "")),
        ("t_output", show(get(tot, "output_tokens"), "")),
        ("t_hit", pct(get(tot, "reused"), get(tot, "prompt_tokens"))),
        ("t_prompt_ms", show(get(tot, "prompt_ms"), " ms")),
        ("t_decode_ms", show(get(tot, "decode_ms"), " ms")),
        (
            "drafts",
            format!(
                "{} / {}",
                show(get(tot, "drafts_offered"), ""),
                show(get(tot, "drafts_accepted"), "")
            ),
        ),
        ("requests_kept", show(data.get("requests_kept"), "")),
        ("cc_enabled", show(get(cc, "enabled"), "")),
        ("cc_slots", show(get(cc, "slots"), "")),
        ("cc_parked", show(get(cc, "parked"), "")),
        ("cc_bytes", format!("{} MiB", mib(get(cc, "bytes")))),
        ("cc_evictions", show(get(cc, "evictions"), "")),
        ("cc_parks", show(get(cc, "parks"), "")),
        ("cc_restores", show(get(cc, "restores"), "")),
        ("cc_requests", show(get(cc, "requests"), "")),
        ("cc_reused", show(get(cc, "reused_tokens"), "")),
        ("cc_hit", pct(get(cc, "reused_tokens"), get(cc, "prompt_tokens"))),
        ("gpu_name", show(get(stat, "gpu_name"), "")),
        ("cpu_name", show(get(stat, "cpu_name"), "")),
        ("cores", show(get(stat, "cores"), "")),
        ("threads", show(get(stat, "threads"), "")),
        ("gpu_count", show(get(stat, "gpu_count"), "")),
    ]
}

pub fn value_of<'a>(values: &'a [(&'static str, String)], key: &str) -> &'a str {
    values
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.as_str())
        .unwrap_or("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_the_tiles_the_dashboard_shows() {
        let data = serde_json::json!({
            "hardware": {
                "gpu_util": 80,
                "gpu_mem_used": 8192,
                "gpu_mem_total": 16384,
                "gpu_temp": 71.26,
                "gpu_power": 250.0,
                "gpu_power_limit": 450,
                "cpu": 12,
                "ram_used": 16000,
                "ram_total": 32000,
                "disk_read_mb": 1.5
            },
            "live": { "tok_s": 42.0, "prompt_total": 1000, "state": "generating" },
            "engine": { "max_context": 8192, "model": "demo" },
            "totals": { "reused": 25, "prompt_tokens": 100 },
            "conversation_cache": { "bytes": 1048576, "enabled": true },
            "requests_kept": 3
        });
        let v = metric_values(&data);
        assert_eq!(value_of(&v, "speed"), "42.0 tok/s");
        assert_eq!(value_of(&v, "gpu_load"), "80%");
        assert_eq!(value_of(&v, "vram"), "50%");
        assert_eq!(value_of(&v, "temp"), "71.3 C");
        assert_eq!(value_of(&v, "power"), "250.0 / 450 W");
        assert_eq!(value_of(&v, "ram"), "50%");
        assert_eq!(value_of(&v, "context"), "12%");
        assert_eq!(value_of(&v, "state"), "generating");
        assert_eq!(value_of(&v, "t_hit"), "25%");
        assert_eq!(value_of(&v, "cc_bytes"), "1.0 MiB");
        assert_eq!(value_of(&v, "cc_enabled"), "yes");
        assert_eq!(value_of(&v, "requests_kept"), "3");
        assert_eq!(value_of(&v, "model"), "demo");
    }

    #[test]
    fn order_numbers_hide_blanks_and_keep_group_order_on_ties() {
        let order = vec![
            ("cpu".into(), 2),
            ("speed".into(), 1),
            ("vram".into(), 2),
            ("state".into(), 0),
        ];
        assert_eq!(
            fields_from_order(&order),
            vec!["speed".to_string(), "vram".to_string(), "cpu".to_string()]
        );
    }
}
