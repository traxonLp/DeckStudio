//! Per-run facts the app window needs (port, token) and process-level plumbing: single instance,
//! listening sockets, logging, crash reports.

use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::paths::Paths;
use crate::win::wide;

/// Held for the lifetime of the supervisor: one deckd per user session.
pub struct SingleInstance(#[allow(dead_code)] HANDLE);

unsafe impl Send for SingleInstance {}

impl SingleInstance {
    /// None if another deckd already runs in this session.
    pub fn acquire(name: &str) -> Option<SingleInstance> {
        let n = wide(format!("Local\\{name}"));
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 1, n.as_ptr());
            if h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
                return None;
            }
            Some(SingleInstance(h))
        }
    }
}

pub fn random_token() -> String {
    let mut b = [0u8; 32];
    getrandom::getrandom(&mut b).expect("random");
    crate::images::hex(&b)
}

/// Bind 127.0.0.1:preferred (exclusive on Windows: std does not set SO_REUSEADDR), retrying for a while
/// (after an update the old process may still hold it), else any free port.
pub fn bind(preferred: u16, wait: Duration) -> std::io::Result<TcpListener> {
    let t0 = std::time::Instant::now();
    loop {
        match TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], preferred))) {
            Ok(l) => return Ok(l),
            Err(_) if t0.elapsed() < wait => std::thread::sleep(Duration::from_millis(250)),
            Err(e) => {
                tracing::warn!("Port {preferred} ist belegt ({e}) - nehme einen freien Port");
                return TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)));
            }
        }
    }
}

pub fn write_runtime(paths: &Paths, port: u16, ws_port: u16, token: &str) -> std::io::Result<()> {
    let v = json!({"pid": std::process::id(), "port": port, "ws_port": ws_port, "token": token,
                   "version": crate::VERSION, "data": paths.data.to_string_lossy(), "started": crate::studio::now()});
    crate::config::write_atomic(&paths.runtime_file(), v.to_string().as_bytes(), false)
}

pub fn read_runtime(paths: &Paths) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(paths.runtime_file()).ok()?).ok()
}

pub fn clear_runtime(paths: &Paths) {
    if read_runtime(paths).is_some_and(|v| v["pid"] == std::process::id()) {
        let _ = std::fs::remove_file(paths.runtime_file());
    }
}

/// Logging to `logs/deckd.log` (daily files, 7 kept) and, when there is one, the console.
pub fn init_logging(logs: &Path, console: bool) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_env("DECKD_LOG").unwrap_or_else(|_| "info".into());
    let file = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("deckd")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs)
        .ok();
    let (file_layer, guard) = match file {
        Some(f) => {
            let (nb, g) = tracing_appender::non_blocking(f);
            (Some(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(nb)), Some(g))
        }
        None => (None, None),
    };
    let console_layer = console.then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stderr));
    let _ = tracing_subscriber::registry().with(filter).with(file_layer).with(console_layer).try_init();
    guard
}

/// Panics go to the log with a backtrace (a panic in one thread must not go unnoticed).
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        tracing::error!("Panic im Thread {thread}: {info}\n{bt}");
        default(info);
    }));
}
