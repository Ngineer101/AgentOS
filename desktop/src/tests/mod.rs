//! The desktop's model and bridge against a real host (in process, fake agent).

mod automations;
mod file_viewer;
mod handoff;
mod host_sessions;
mod hybrid;
mod login_and_palette;
mod notes_memory;
mod panels;
mod remote_pairing;
mod rich_and_pins;
mod ui_interactions;
mod updates;
mod usage;

use crate::bridge;
use crate::model::{self, Conn};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[path = "../../../crates/host/tests/common/mcp_server.rs"]
#[allow(dead_code)]
pub(super) mod mcp_server;

/// Serializes only the handful of tests that intentionally mutate process-wide
/// environment variables (`AGENTHOST_DESKTOP_DIR`, `AGENTHOST_BROWSER`,
/// `AGENTHOST_TERMINAL_SHELL`, `WAYLAND_DISPLAY`) when running in-process
/// under `cargo test`. Under `cargo nextest` every test is its own process.
pub(super) static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Build `agenthost-fake-agent` once per test run, safe under both parallel
/// `cargo test` threads and multi-process `cargo nextest`.
pub(super) fn fake_agent() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let build = || {
            let st = std::process::Command::new(env!("CARGO"))
                .args(["build", "-q", "-p", "agenthost-fake-agent"])
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(st.success());
        };
        if let Ok(run) = std::env::var("NEXTEST_RUN_ID") {
            let dir = root.join("target/nextest-fake-agent");
            std::fs::create_dir_all(&dir).unwrap();
            let lock = std::fs::File::create(dir.join("lock")).unwrap();
            #[allow(clippy::incompatible_msrv)]
            lock.lock().unwrap();
            let done = dir.join(run);
            if !done.exists() {
                build();
                std::fs::write(&done, b"").unwrap();
            }
        } else {
            build();
        }
        root.join("target/debug/agenthost-fake-agent").canonicalize().unwrap()
    })
    .clone()
}

/// Create a temp directory for a test, honoring `AGENTHOST_TEST_TMP` (used in
/// sandboxes where `/tmp` is read-only) and falling back to the OS temp dir.
pub(super) fn tempdir(prefix: &str) -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    tempfile::Builder::new().prefix(prefix).tempdir_in(root).unwrap()
}

/// Set env vars for one test and restore/remove them at its end, whatever happens.
pub(super) struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
impl EnvGuard {
    pub(super) fn new(vars: Vec<(&'static str, String)>) -> Self {
        let mut prev = Vec::with_capacity(vars.len());
        for (k, v) in vars {
            prev.push((k, std::env::var_os(k)));
            std::env::set_var(k, v);
        }
        EnvGuard(prev)
    }
}
impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.0 {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

#[track_caller]
pub(super) fn pump(app: &mut model::App, until: impl Fn(&model::App) -> bool) {
    let t0 = Instant::now();
    while !until(app) {
        app.drain();
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timed out; conn={:?} error={:?} notice={:?} toasts={:?}",
            app.conn,
            app.error,
            app.notice,
            app.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A host on a temp dir with the fake agent; returns it with its socket path.
pub(super) fn start_host(rt: &tokio::runtime::Runtime, dir: &Path, relay: Option<String>) -> (Arc<agenthost_host::Host>, PathBuf) {
    let mut cfg = agenthost_host::HostConfig::in_dir(dir);
    cfg.enable_fake_agent = true;
    cfg.fake_agent_unsandboxed = true;
    cfg.fake_agent_path = Some(fake_agent());
    cfg.home_dir = dir.join("home");
    cfg.relay_url = relay;
    std::fs::create_dir_all(&cfg.home_dir).unwrap();
    let socket = cfg.socket_path.clone();
    let h = rt.block_on(async {
        let h = agenthost_host::Host::open(cfg).unwrap();
        agenthost_host::start(h.clone()).await.unwrap();
        h
    });
    (h, socket)
}

pub(super) fn connect(socket: &Path) -> model::App {
    let mut app = model::init();
    app.bridge = Some(bridge::start_at(socket.to_path_buf(), Arc::new(|| {}), Default::default()));
    pump(&mut app, |a| a.conn == Conn::Connected && a.info.is_some() && !a.workspaces.is_empty() && a.seen.is_some());
    app
}

pub(super) fn demo(scene: &str) -> model::App {
    let mut app = model::init();
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).expect(scene).1;
    f(&mut app);
    app
}

pub(super) fn ui_scene(scene: &'static str, look: crate::look::Look, size: (f32, f32)) -> rune::Runtime<model::App> {
    let mut ui = crate::app_offline().headless_runtime(size, rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
    ui.update(move |s, _| {
        s.look = look;
        f(s);
    });
    ui.frame(0.016);
    ui.frame(0.016);
    ui
}

pub(super) fn ui_state(ui: &mut rune::Runtime<model::App>, f: impl Fn(&model::App) -> bool + 'static) -> bool {
    let r = std::rc::Rc::new(std::cell::Cell::new(false));
    let r2 = r.clone();
    ui.update_if(move |s, _| {
        r2.set(f(s));
        false
    });
    r.get()
}
