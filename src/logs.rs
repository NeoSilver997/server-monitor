//! Watcher log and per-service console logs. Rotation keeps `.1` … `.5`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::config::{Paths, Service};
use crate::textutil::{numbered, service_slug, LOG_KEEP, LOG_MAX_BYTES};

pub fn rotate_log(path: &Path, force: bool) -> bool {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size == 0 || (!force && size < LOG_MAX_BYTES) {
        return false;
    }
    for i in (1..=LOG_KEEP).rev() {
        let src = if i == 1 {
            path.to_path_buf()
        } else {
            numbered(path, i - 1)
        };
        if !src.exists() {
            continue;
        }
        let dst = numbered(path, i);
        if i == LOG_KEEP && dst.exists() && fs::remove_file(&dst).is_err() {
            return false;
        }
        if fs::rename(&src, &dst).is_err() {
            return false;
        }
    }
    true
}

pub fn append_log(path: &Path, msg: &str) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    rotate_log(path, false);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{msg}");
    }
}

pub fn service_log_path(paths: &Paths, svc: &Service) -> PathBuf {
    paths
        .service_logs()
        .join(format!("{}.log", service_slug(&svc.name, svc.port)))
}

/// Rotate every service log and the watcher log. Returns how many files moved.
pub fn roll_day(paths: &Paths, services: &[Service]) -> usize {
    let mut n = 0;
    if rotate_log(&paths.log(), true) {
        n += 1;
    }
    for svc in services {
        if rotate_log(&service_log_path(paths, svc), true) {
            n += 1;
        }
    }
    n
}

pub fn tail(path: &Path, max_bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return format!("cannot read {}: {e}", path.display()),
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return format!("cannot read {}", path.display());
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return format!("cannot read {}", path.display());
    }
    let text = String::from_utf8_lossy(&bytes);
    if text.is_empty() {
        "(no output yet)".into()
    } else {
        text.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rotate_shifts_and_drops_the_oldest() {
        let dir = std::env::temp_dir().join("wsm-rust-log-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        fs::write(&path, "a").unwrap();
        assert!(rotate_log(&path, true));
        assert_eq!(fs::read_to_string(numbered(&path, 1)).unwrap(), "a");
        assert!(!path.exists());
        // Five generations: the 6th force drops .5.
        for (i, label) in ["b", "c", "d", "e", "f"].iter().enumerate() {
            let mut f = OpenOptions::new().create(true).write(true).open(&path).unwrap();
            write!(f, "{label}").unwrap();
            assert!(rotate_log(&path, true), "step {i}");
        }
        assert_eq!(fs::read_to_string(numbered(&path, 1)).unwrap(), "f");
        assert_eq!(fs::read_to_string(numbered(&path, 5)).unwrap(), "b");
        assert!(!rotate_log(&path, false));
    }
}
