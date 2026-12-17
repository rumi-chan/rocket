//! `data_dir()/log.txt`, rotated to `log.old.txt` past 1 MB at startup.
//! Callers pass fixed messages only: never tokens, passwords or raw request errors (they carry the API key URL).

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::data_dir;

const MAX_BYTES: u64 = 1024 * 1024;

fn path() -> PathBuf {
    data_dir().join("log.txt")
}

pub fn init() {
    let p = path();
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&p, data_dir().join("log.old.txt"));
    }
}

/// Appends `<unix seconds> <msg>`.
pub fn line(msg: &str) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path())
    {
        let _ = writeln!(f, "{secs} {msg}");
    }
}
