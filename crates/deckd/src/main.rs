//! deckd: the Deck Studio backend. Runs in the user's session (autostart), drives the Ulanzi D200,
//! runs key actions and Ulanzi plugins and serves the editor API on 127.0.0.1.
//!
//! ```text
//! deckd                 supervisor: starts the worker, restarts it after a crash, rolls a bad update back
//! deckd --worker        the actual backend (started by the supervisor)
//! deckd --shutdown      ask a running deckd to save and quit (used by the installer)
//! deckd --open          open the editor of the running deckd
//! options: --data <dir>  --port <n>  --no-tray  --console
//! ```
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod anim;
mod autostart;
mod clock;
mod config;
mod datasrc;
mod faces;
mod game;
mod games;
mod http;
mod images;
mod importer;
mod lang;
mod market;
mod media;
mod paths;
mod plugins;
mod profilefile;
mod runtime;
mod selfupdate;
mod sensors;
mod studio;
mod tray;
mod uistate;
mod updates;
mod wallpapers;
mod win;

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use paths::Paths;
use studio::Studio;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_PORT: u16 = 8200;
const PLUGIN_PORT: u16 = 3906;
const MUTEX: &str = "DeckStudio.deckd";

#[derive(Default, Clone)]
struct Args {
    worker: bool,
    shutdown: bool,
    open: bool,
    data: Option<PathBuf>,
    port: Option<u16>,
    no_tray: bool,
    console: bool,
    import_legacy: Option<PathBuf>,
}

fn parse_args() -> Args {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--worker" => a.worker = true,
            "--shutdown" => a.shutdown = true,
            "--open" => a.open = true,
            "--no-tray" => a.no_tray = true,
            "--console" => a.console = true,
            "--data" => a.data = it.next().map(PathBuf::from),
            "--port" => a.port = it.next().and_then(|p| p.parse().ok()),
            "--import-legacy" => a.import_legacy = it.next().map(PathBuf::from),
            _ => {}
        }
    }
    a
}

fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() {
    let args = parse_args();
    if args.console || cfg!(debug_assertions) {
        attach_console();
    }
    lang::init();
    let paths = Paths::resolve(args.data.clone());
    let code = if args.shutdown {
        shutdown_running(&paths)
    } else if args.open {
        match runtime::read_runtime(&paths) {
            Some(r) => {
                tray::open_studio(r["port"].as_u64().unwrap_or(DEFAULT_PORT as u64) as u16);
                0
            }
            None => 1,
        }
    } else if args.worker {
        worker(args, paths)
    } else {
        supervise(&args, &paths)
    };
    std::process::exit(code);
}

/// Ask the running deckd to save and quit; wait for it. 0 = gone.
fn shutdown_running(paths: &Paths) -> i32 {
    let Some(r) = runtime::read_runtime(paths) else { return 0 };
    let port = r["port"].as_u64().unwrap_or(0);
    let token = r["token"].as_str().unwrap_or("");
    let _ = reqwest::blocking::Client::new()
        .post(format!("http://127.0.0.1:{port}/api/shutdown"))
        .bearer_auth(token)
        .timeout(Duration::from_secs(5))
        .send();
    let pid = r["pid"].as_u64().unwrap_or(0) as u32;
    for _ in 0..50 {
        if win::exe_of_pid(pid).is_none() {
            return 0;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    1
}

// ---------------------------------------------------------------- supervisor
const EXIT_OK: i32 = 0;

fn supervise(args: &Args, paths: &Paths) -> i32 {
    let Some(_lock) = runtime::SingleInstance::acquire(MUTEX) else {
        // already running (e.g. autostart and a manual start): nothing to do
        return 0;
    };
    let _ = paths.ensure();
    let _guard = runtime::init_logging(&paths.logs, args.console);
    runtime::install_panic_hook();
    tracing::info!("Deck Studio {VERSION} startet (Daten: {})", paths.data.display());
    let job = win::KillOnCloseJob::new_silent_breakaway();
    let exe = std::env::current_exe().expect("own exe");
    let mut crashes: Vec<Instant> = Vec::new();
    let mut restart_after_update = false;
    loop {
        let mut cmd = Command::new(&exe);
        cmd.arg("--worker");
        if let Some(d) = &args.data {
            cmd.arg("--data").arg(d);
        }
        if let Some(p) = args.port {
            cmd.args(["--port", &p.to_string()]);
        }
        if args.no_tray {
            cmd.arg("--no-tray");
        }
        if args.console {
            cmd.arg("--console");
        }
        if restart_after_update {
            cmd.env("DECKSTUDIO_RESTART", "1");
        }
        if let Some(p) = &args.import_legacy {
            cmd.arg("--import-legacy").arg(p);
        }
        let mut child = match cmd.creation_flags(win::CREATE_NO_WINDOW).spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("Worker startet nicht: {e}");
                win::message_box("Deck Studio", &i18n::trf!("Deck Studio kann nicht starten:\n{}", e), true);
                return 1;
            }
        };
        if let Some(j) = &job {
            j.assign(&child);
        }
        let status = child.wait();
        let code = status.as_ref().ok().and_then(|s| s.code()).unwrap_or(-1);
        if code == EXIT_OK {
            tracing::info!("Deck Studio beendet");
            return 0;
        }
        restart_after_update = false;
        let now = Instant::now();
        crashes.retain(|t| now.duration_since(*t) < Duration::from_secs(120));
        crashes.push(now);
        tracing::error!("Worker beendet mit Code {code} ({}. Absturz in 2 Minuten)", crashes.len());
        if crashes.len() >= 5 {
            lang::init(); // the language may have changed in the app since the supervisor started
            if selfupdate::pending(paths) {
                match selfupdate::emergency_rollback(paths) {
                    Ok(v) => {
                        win::message_box(
                            "Deck Studio",
                            &i18n::trf!("Das Update startet nicht. Deck Studio {} wird wieder installiert.", v),
                            true,
                        );
                        return 1;
                    }
                    Err(e) => tracing::error!("Rollback nicht möglich: {e}"),
                }
            }
            let log = paths.logs.display();
            win::message_box(
                "Deck Studio",
                &i18n::trf!("Deck Studio stürzt wiederholt ab und wurde angehalten.\n\nDetails im Log: {}", log),
                true,
            );
            return 1;
        }
        let backoff = [1, 2, 5, 10, 30][crashes.len().saturating_sub(1).min(4)];
        std::thread::sleep(Duration::from_secs(backoff));
    }
}

// ---------------------------------------------------------------- worker
fn worker(args: Args, paths: Paths) -> i32 {
    if let Err(e) = paths.ensure() {
        win::message_box(
            "Deck Studio",
            &i18n::trf!("Datenordner nicht nutzbar: {}\n{}", paths.data.display(), e),
            true,
        );
        return 2;
    }
    let _guard = runtime::init_logging(&paths.logs, args.console || cfg!(debug_assertions));
    runtime::install_panic_hook();
    let after_update = std::env::var_os("DECKSTUDIO_RESTART").is_some();

    let http = match runtime::bind(
        args.port.unwrap_or(DEFAULT_PORT),
        Duration::from_secs(if after_update { 10 } else { 2 }),
    ) {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("Kein Port für die Oberfläche: {e}");
            return 3;
        }
    };
    let ws = match runtime::bind(PLUGIN_PORT, Duration::ZERO) {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("Kein Port für Plugins: {e}");
            return 3;
        }
    };
    let (port, ws_port) =
        (http.local_addr().map(|a| a.port()).unwrap_or(0), ws.local_addr().map(|a| a.port()).unwrap_or(0));

    let st = match Studio::new(paths.clone()) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("Start fehlgeschlagen: {e:#}");
            return 2;
        }
    };
    if let Some(src) = &args.import_legacy {
        let r = (|| -> anyhow::Result<()> {
            let cfg: serde_json::Value = serde_json::from_slice(&std::fs::read(src.join("config.json"))?)?;
            config::validate(&cfg).map_err(|e| anyhow::anyhow!(e))?;
            for d in ["icons", "plugins", "iconpacks", "wallpapers"] {
                if src.join(d).is_dir() {
                    paths::copy_tree(&src.join(d), &paths.data.join(d))?;
                }
            }
            st.set_config(cfg, None, None)?;
            Ok(())
        })();
        if let Err(e) = r {
            tracing::error!("Übernahme aus {} fehlgeschlagen: {e:#}", src.display());
        }
    }
    let host = plugins::PluginHost::new(&st, port, ws_port);
    let _ = st.plugins.set(host.clone());
    let upd = updates::Updater::new(&st);
    let _ = st.updates.set(upd.clone());
    let token = runtime::random_token();
    if let Err(e) = runtime::write_runtime(&paths, port, ws_port, &token) {
        tracing::error!("run/deckd.json nicht schreibbar: {e}");
    }
    {
        let p = paths.clone();
        let _ = st.on_shutdown.set(Box::new(move || {
            runtime::clear_runtime(&p);
            std::process::exit(EXIT_OK);
        }));
    }
    st.start();
    host.start();
    upd.start(Duration::from_secs(20));
    if let Some(msg) = selfupdate::started(&paths) {
        st.log_ui(&msg);
    }
    tracing::info!("Oberfläche: http://127.0.0.1:{port}/  Plugins: ws://127.0.0.1:{ws_port}");

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("tokio");
    let app = http::App { st: st.clone(), token: Arc::new(token), port };
    rt.spawn(async move {
        http.set_nonblocking(true).expect("nonblocking");
        let l = tokio::net::TcpListener::from_std(http).expect("listener");
        if let Err(e) = axum::serve(l, http::router(app)).await {
            tracing::error!("HTTP-Server beendet: {e}");
            std::process::exit(4);
        }
    });
    rt.spawn(async move {
        ws.set_nonblocking(true).expect("nonblocking");
        let l = tokio::net::TcpListener::from_std(ws).expect("listener");
        if let Err(e) = axum::serve(l, http::plugin_router(host)).await {
            tracing::error!("Plugin-Server beendet: {e}");
            std::process::exit(4);
        }
    });
    // the message loop (tray, logoff) owns the main thread
    tray::run(st.clone(), port, !args.no_tray);
    st.shutdown();
    EXIT_OK
}
