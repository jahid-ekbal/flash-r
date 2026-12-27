use crate::paths::AppPaths;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_BACKUPS: usize = 3;

struct LogState {
    path: PathBuf,
    writer: Option<BufWriter<File>>,
    bytes_written: u64,
}

static LOGGER: OnceLock<Mutex<LogState>> = OnceLock::new();

pub fn init(paths: &AppPaths, stem: &str) {
    let _ = std::fs::create_dir_all(&paths.logs_dir);
    let path = paths.log_file(stem);
    rotate_if_needed(&path);
    let bytes_written = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let writer = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
        .map(BufWriter::new);
    let _ = LOGGER.set(Mutex::new(LogState {
        path,
        writer,
        bytes_written,
    }));
}

fn rotate_if_needed(path: &PathBuf) {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if len < MAX_LOG_BYTES {
        return;
    }
    let oldest = path.with_extension(format!("log.{MAX_BACKUPS}"));
    let _ = std::fs::remove_file(oldest);
    for i in (1..MAX_BACKUPS).rev() {
        let from = path.with_extension(format!("log.{i}"));
        let to = path.with_extension(format!("log.{}", i + 1));
        if from.exists() {
            let _ = std::fs::rename(from, to);
        }
    }
    let first = path.with_extension("log.1");
    let _ = std::fs::rename(path, first);
}

fn emit(level: &str, msg: &str, flush_now: bool) {
    let Some(lock) = LOGGER.get() else {
        return;
    };
    let Ok(mut st) = lock.lock() else {
        return;
    };
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let line = format!("[{}.{:03}] [{level}] {msg}\r\n", ts.as_secs(), ts.subsec_millis());
    if st.bytes_written + line.len() as u64 >= MAX_LOG_BYTES {
        st.writer = None;
        rotate_if_needed(&st.path);
        st.bytes_written = 0;
        st.writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&st.path)
            .ok()
            .map(BufWriter::new);
    }
    let mut wrote = false;
    if let Some(w) = st.writer.as_mut() {
        if w.write_all(line.as_bytes()).is_ok() {
            wrote = true;
        }
        if flush_now {
            let _ = w.flush();
        }
    }
    if wrote {
        st.bytes_written += line.len() as u64;
    }
}

pub fn info(msg: &str) {
    emit("INFO", msg, false);
}

pub fn warn(msg: &str) {
    emit("WARN", msg, true);
}

pub fn err(msg: &str) {
    emit("ERROR", msg, true);
}

pub fn flush() {
    if let Some(lock) = LOGGER.get()
        && let Ok(mut st) = lock.lock()
        && let Some(w) = st.writer.as_mut()
    {
        let _ = w.flush();
    }
}
