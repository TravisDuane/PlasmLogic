//! For testers: the build number, a log file of every session, and a crash
//! report. On a crash the machine is told to stop (torch off) first.

use crate::machine::Cmd;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Shown in the title bar, the log and crash reports.
pub const BUILD: &str = "23";

/// Log files kept (oldest deleted).
const KEEP_LOGS: usize = 30;

static STOP: OnceLock<Mutex<Option<Sender<Cmd>>>> = OnceLock::new();
static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// The machine's command line, for the emergency stop on a crash.
pub fn set_stop(tx: Sender<Cmd>) {
    *STOP.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
}

/// "2026-12-10 14-03-22" (UTC) from the system clock.
pub fn stamp() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    // Days since 1970 → civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Start this session's log file in `dir\logs` and the crash handler.
pub fn install(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
    let logs = dir.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    // Keep the newest few.
    if let Ok(rd) = std::fs::read_dir(&logs) {
        let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
        v.sort();
        while v.len() >= KEEP_LOGS {
            let _ = std::fs::remove_file(v.remove(0));
        }
    }
    let f = std::fs::File::create(logs.join(format!("PlasmLogic {}.log", stamp()))).ok();
    *LOG.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = f;
    log_to_file(&format!("PlasmLogic build {BUILD}, started {} UTC", stamp()));

    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        // A crash on the screen side: the machine thread is still there –
        // stop it (torch off) before PlasmLogic closes.
        if thread != "machine" {
            if let Some(tx) = STOP.get().and_then(|m| m.lock().ok()).and_then(|g| g.clone()) {
                let _ = tx.send(Cmd::Stop);
                std::thread::sleep(Duration::from_millis(400));
            }
        }
        let report = format!(
            "PlasmLogic build {BUILD} crashed {} UTC\nthread: {thread}\n{info}\n\nbacktrace:\n{}",
            stamp(),
            std::backtrace::Backtrace::force_capture()
        );
        log_to_file(&format!("CRASH: {info}"));
        let path = DIR.get().map(|d| d.join(format!("crash {}.txt", stamp())));
        if let Some(p) = &path {
            let _ = std::fs::write(p, &report);
        }
        default(info);
        if thread != "machine" {
            message_box(&format!(
                "PlasmLogic stopped unexpectedly. The machine was told to stop.\n\nPlease send this file:\n{}",
                path.as_ref().map_or("(could not save)".into(), |p| p.display().to_string())
            ));
        }
    }));
}

/// Append a line to this session's log file.
/// Settings folder: %APPDATA%\PlasmLogic. The first time, settings from
/// the old name (%APPDATA%\MyPlasm-NG) are copied across.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("PlasmLogic");
    let old = base.join("MyPlasm-NG");
    if !dir.exists() && old.is_dir() {
        let _ = copy_dir(&old, &dir);
    }
    dir
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&p, to.join(e.file_name()))?;
        }
    }
    Ok(())
}

pub fn log_to_file(line: &str) {
    if let Some(m) = LOG.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

/// The folder with the log files.
pub fn log_dir() -> Option<PathBuf> {
    DIR.get().map(|d| d.join("logs"))
}

#[cfg(windows)]
fn message_box(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (t, c) = (w(text), w("PlasmLogic"));
    // SAFETY: null-terminated strings that live across the call.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), 0x10);
    }
}

#[cfg(not(windows))]
fn message_box(_text: &str) {}

#[cfg(test)]
mod tests {
    #[test]
    fn stamp_looks_like_a_date() {
        let s = super::stamp();
        assert_eq!(s.len(), 19, "{s}");
        assert!(s.starts_with("20"), "{s}");
    }
}
