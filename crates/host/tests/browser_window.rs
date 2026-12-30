//! A workspace's browser as a window of its own (`browser.window`), with a stand-in for
//! Chromium: a script that records how it was started and stays until told to go. No real
//! browser runs here; that the real one shows its window and its passkey prompt can only
//! be seen on a screen.

mod common;

use agenthost_host::Host;
use agenthost_proto::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never: {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_browser_opens_as_a_window_and_comes_back_when_it_closes() {
    let dir = tempdir();
    let root = dir.path();
    // The stand-in: its arguments and the display it was given, then it waits to be closed.
    let (fake, seen) = (root.join("browser"), root.join("seen"));
    std::fs::write(&fake, format!("#!/bin/sh\n{{ printf '%s\\n' \"$@\"; echo \"WAYLAND_DISPLAY=$WAYLAND_DISPLAY\"; echo \"LD_PRELOAD=$LD_PRELOAD\"; }} > '{}'\nexec sleep 60\n", seen.display())).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("AGENTHOST_BROWSER", &fake);

    let host: Arc<Host> = Host::open(common::test_config(root)).unwrap();
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let ws = Workspace {
        workspace_id: "ws_window".into(),
        name: "work".into(),
        path: work.display().to_string(),
        kind: WorkspaceKind::Folder,
        network: NetworkProfile::default(),
        connectors: vec![],
        skills: Default::default(),
        memory: Default::default(),
        created_at: 0,
        default_agent: None,
        default_profile_id: None,
    };
    host.ctx.store.workspace_insert(&ws).unwrap();
    let b = &host.browsers;

    // Only web addresses, and only workspaces there are.
    let bad = b.open_window(BrowserWindowParams { workspace_id: "ws_window".into(), url: Some("chrome://settings".into()), ..Default::default() }).await;
    assert!(bad.is_err());
    assert!(b.open_window(BrowserWindowParams { workspace_id: "ws_none".into(), ..Default::default() }).await.is_err());

    let env = [("WAYLAND_DISPLAY", "wayland-7"), ("LD_PRELOAD", "/evil.so")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let info = b.open_window(BrowserWindowParams { workspace_id: "ws_window".into(), url: Some("vercel.com/login".into()), env }).await.unwrap();
    assert!(info.window && !info.running && info.tabs.is_empty(), "{info:?}");
    assert!(b.list().browsers.iter().any(|x| x.workspace_id == "ws_window" && x.window));

    // Started on the workspace's profile and proxy, with a window (not headless, not driven),
    // on that page, told only of the display.
    until("the stand-in started", || seen.exists() && std::fs::read_to_string(&seen).unwrap().contains("LD_PRELOAD=")).await;
    let said = std::fs::read_to_string(&seen).unwrap();
    let lines: Vec<&str> = said.lines().collect();
    assert!(lines.contains(&format!("--user-data-dir={}", b.profile_dir("ws_window").display()).as_str()), "{said}");
    assert!(lines.iter().any(|l| l.starts_with("--proxy-server=http://127.0.0.1:")) && lines.contains(&"--password-store=basic") || cfg!(target_os = "macos"), "{said}");
    assert!(!said.contains("headless") && !said.contains("remote-debugging"), "{said}");
    assert!(lines.contains(&"https://vercel.com/login") && lines.contains(&"WAYLAND_DISPLAY=wayland-7") && lines.contains(&"LD_PRELOAD="), "{said}");

    // While it is open, nothing else can use the browser, and says why; a second ask is the same window.
    let err = b.agent_navigate("ses_a", "ws_window", Some("example.com"), None).await.unwrap_err();
    assert!(format!("{err:#}").contains("open in a window"), "{err:#}");
    assert!(b.open(BrowserOpenParams { workspace_id: "ws_window".into(), ..Default::default() }).await.is_err());
    assert!(b.clear("ws_window").await.is_err(), "its sign-ins aren't deleted under it");
    assert!(b.open_window(BrowserWindowParams { workspace_id: "ws_window".into(), ..Default::default() }).await.unwrap().window);

    // Closed (from the app here; closing the window is the same exit): the browser is free again.
    b.stop("ws_window").await;
    until("the window is gone", || !b.list().browsers.iter().any(|x| x.window)).await;
    let err = b.open(BrowserOpenParams { workspace_id: "ws_window".into(), ..Default::default() }).await.unwrap_err();
    assert!(!err.message.contains("open in a window"), "now it is the stand-in failing to be a browser: {}", err.message);

    // A window that never shows (no display, a profile in use elsewhere) says so instead of
    // looking open, including what the browser printed to stderr. (One test: both stand-ins
    // are named by the same environment variable.)
    std::fs::write(&fake, "#!/bin/sh\necho 'missing display socket' >&2\nexit 1\n").unwrap();
    let _ = b.open_window(BrowserWindowParams { workspace_id: "ws_window".into(), ..Default::default() }).await.unwrap();
    until("it is noticed", || {
        b.list().browsers.iter().any(|x| {
            x.workspace_id == "ws_window"
                && !x.window
                && x.error.as_deref().is_some_and(|e| e.contains("closed as soon as it opened") && e.contains("missing display socket"))
        })
    })
    .await;
    host.browsers.close_all().await;
}
