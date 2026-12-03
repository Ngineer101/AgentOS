//! The browser against a real Chromium, in process (no socket, no gateway).
//!
//! Chromium can't start inside an agent session's sandbox (its own sandbox
//! needs user namespaces, and it needs Unix sockets), so this runs only when
//! asked: `AGENTHOST_TEST_BROWSER=1 cargo test -p agenthost-host --test browser_core`.
//! `AGENTHOST_TEST_BROWSER_NET=1` also opens https://example.com through the
//! workspace's proxy.

mod common;

use agenthost_host::Host;
use agenthost_proto::*;
use base64::Engine as _;
use serde_json::json;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn wanted() -> bool {
    if std::env::var_os("AGENTHOST_TEST_BROWSER").is_none() {
        eprintln!("skipped: set AGENTHOST_TEST_BROWSER=1 to run against a real Chromium");
        return false;
    }
    assert!(agenthost_host::browser::find_browser().is_some(), "no Chromium-based browser installed");
    true
}

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

fn open(root: &std::path::Path) -> (Arc<Host>, String) {
    let cfg = common::test_config(root);
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let host = Host::open(cfg).unwrap();
    let ws = Workspace {
        workspace_id: "ws_browser".into(),
        name: "work".into(),
        path: work.display().to_string(),
        kind: WorkspaceKind::Folder,
        network: NetworkProfile { presets: vec![NetworkPreset::Web], custom_hosts: vec![] },
        connectors: vec![],
        skills: Default::default(),
        memory: Default::default(),
        created_at: 0,
        default_agent: None,
        default_profile_id: None,
    };
    host.ctx.store.workspace_insert(&ws).unwrap();
    (host, ws.workspace_id)
}

/// The ref of the first line of a snapshot that contains `what`.
fn ref_of(snapshot: &str, what: &str) -> String {
    let line = snapshot.lines().find(|l| l.contains(what)).unwrap_or_else(|| panic!("no {what} in:\n{snapshot}"));
    let at = line.find("[ref=").unwrap_or_else(|| panic!("no ref on {line}"));
    line[at + 5..].trim_end_matches(']').split(']').next().unwrap().to_string()
}

const FORM: &str = r#"document.body.innerHTML = `
  <h1>Test form</h1>
  <label>Name <input id="name"></label>
  <label><input type="checkbox" id="agree"> Agree</label>
  <select id="size" aria-label="Size"><option value="s">Small</option><option value="l">Large</option></select>
  <button onclick="document.title = 'Hello ' + document.getElementById('name').value + ' ' + document.getElementById('size').value; console.error('clicked')">Go</button>`;
  'ok'"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_fills_a_form_and_the_panel_sees_it() {
    if !wanted() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let b = &host.browsers;
    let mut bus = host.ctx.bus.subscribe();

    // The first call starts the workspace's browser and gives the session a tab.
    let out = b.agent_navigate("ses_a", &ws, Some("about:blank"), None).await.expect("navigate");
    assert!(out.text.contains("URL: about:blank"), "{}", out.text);
    let list = b.list();
    assert!(list.support.available);
    let info = list.browsers.iter().find(|x| x.workspace_id == ws).expect("the workspace's browser");
    assert!(info.running);
    assert_eq!(info.tabs.len(), 1);
    assert_eq!(info.tabs[0].session_id.as_deref(), Some("ses_a"));
    let tab_id = info.tabs[0].tab_id.clone();
    let mut saw_change = false;
    while let Ok(m) = bus.try_recv() {
        saw_change |= matches!(m, agenthost_host::bus::BusMsg::BrowserChanged(_));
    }
    assert!(saw_change, "browser.changed went out");

    // The page as an outline, with refs to act on.
    assert_eq!(b.agent_evaluate("ses_a", &ws, FORM).await.unwrap().text, "ok");
    let snap = b.agent_snapshot("ses_a", &ws).await.unwrap().text;
    assert!(snap.contains("heading \"Test form\""), "{snap}");
    assert!(snap.contains("checkbox \"Agree\" [checked=false]"), "{snap}");
    let name = ref_of(&snap, "textbox \"Name\"");
    let size = ref_of(&snap, "combobox \"Size\"");
    let go = ref_of(&snap, "button \"Go\"");
    let agree = ref_of(&snap, "checkbox \"Agree\"");

    let after = b.agent_type("ses_a", &ws, &name, "Ada", false, false).await.unwrap().text;
    assert!(after.contains("textbox \"Name\": Ada"), "{after}");
    // Typing again replaces; append adds.
    b.agent_type("ses_a", &ws, &name, "Grace", false, false).await.unwrap();
    b.agent_type("ses_a", &ws, &name, " Hopper", false, true).await.unwrap();
    b.agent_select("ses_a", &ws, &size, &["Large".to_string()]).await.unwrap();
    let after = b.agent_click("ses_a", &ws, &agree, false, BrowserButton::Left).await.unwrap().text;
    // Clicked, it's checked (and focused, which its line says too).
    let line = after.lines().find(|l| l.contains("checkbox \"Agree\"")).unwrap_or_default();
    assert!(line.contains("[checked]") && !line.contains("checked=false"), "{after}");
    let after = b.agent_click("ses_a", &ws, &go, false, BrowserButton::Left).await.unwrap().text;
    if !after.contains("Title: Hello Grace Hopper l") {
        let title = b.agent_evaluate("ses_a", &ws, "document.title").await.map(|o| o.text);
        let at = b.agent_evaluate("ses_a", &ws, "(() => { const r = [...document.querySelectorAll('button')][0].getBoundingClientRect(); const e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return JSON.stringify({rect: r, at: e && e.outerHTML.slice(0, 80), active: document.activeElement && document.activeElement.tagName, scroll: [scrollX, scrollY], inner: [innerWidth, innerHeight]}); })()").await.map(|o| o.text);
        let console = b.agent_console("ses_a", &ws).await.map(|o| o.text);
        panic!("the click on Go didn't show: document.title = {title:?}; {at:?}; console {console:?}\n{after}");
    }
    assert!(after.contains("new console error"), "{after}");
    let console = b.agent_console("ses_a", &ws).await.unwrap().text;
    assert!(console.contains("[console.error] clicked"), "{console}");
    assert_eq!(b.agent_console("ses_a", &ws).await.unwrap().text, "Nothing new in the console.");

    // A stale ref says to take a new snapshot.
    let err = b.agent_click("ses_a", &ws, "e999999", false, BrowserButton::Left).await.unwrap_err();
    assert!(format!("{err:#}").contains("new snapshot"), "{err:#}");

    // Keys: Enter in a field, a shortcut, and a bad key.
    b.agent_press("ses_a", &ws, "Control+a").await.unwrap();
    assert!(b.agent_press("ses_a", &ws, "Hyper+q").await.is_err());

    // A screenshot is a JPEG.
    let shot = b.agent_screenshot("ses_a", &ws, false).await.unwrap();
    let jpeg = base64::engine::general_purpose::STANDARD.decode(shot.image.unwrap()).unwrap();
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);

    // The panel: frames of the tab, held back until acknowledged.
    let mut a = b.attach(&tab_id).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<BrowserFrame>();
    a.start(move |f| {
        let tx = tx.clone();
        async move { tx.send(f).is_ok() }
    });
    let f = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("a first frame").unwrap();
    let pic = base64::engine::general_purpose::STANDARD.decode(&f.data).unwrap();
    assert!(pic_size(&pic).is_some(), "a PNG (the page is still) or a JPEG");
    assert_eq!((f.page_width, f.page_height), BROWSER_DEFAULT_SIZE);
    a.ack(f.frame_id);

    // You type in the panel: a click in the field, then text and keys.
    let rect = b.agent_evaluate("ses_a", &ws, "JSON.stringify(document.getElementById('name').getBoundingClientRect())").await.unwrap().text;
    let r: serde_json::Value = serde_json::from_str(&rect).unwrap();
    let (x, y) = ((r["x"].as_f64().unwrap() + 5.0) as f32, (r["y"].as_f64().unwrap() + 5.0) as f32);
    for phase in [BrowserPointer::Down, BrowserPointer::Up] {
        b.input(BrowserInputParams { tab_id: tab_id.clone(), input: BrowserInput::Mouse { phase, x, y, button: Some(BrowserButton::Left), clicks: Some(3), mods: BrowserMods::default() } }).await.unwrap();
    }
    b.input(BrowserInputParams { tab_id: tab_id.clone(), input: BrowserInput::Text { text: "Lin".into() } }).await.unwrap();
    b.input(BrowserInputParams { tab_id: tab_id.clone(), input: BrowserInput::Key { key: "Backspace".into(), text: None, mods: BrowserMods::default() } }).await.unwrap();
    b.input(BrowserInputParams { tab_id: tab_id.clone(), input: BrowserInput::Key { key: "a".into(), text: Some("a".into()), mods: BrowserMods::default() } }).await.unwrap();
    let v = b.agent_evaluate("ses_a", &ws, "document.getElementById('name').value").await.unwrap().text;
    assert_eq!(v, "Lia", "a triple click selected the field's text, which the typing replaced");
    // The page changed, so another frame comes.
    let f2 = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("a frame after typing").unwrap();
    assert!(f2.frame_id > f.frame_id);
    drop(a);

    // The panel's own tab, resized to the panel, and back/forward.
    let mine = b.open(BrowserOpenParams { workspace_id: ws.clone(), url: Some("about:blank".into()), width: Some(500), height: Some(700), scale: None }).await.unwrap();
    assert_eq!((mine.width, mine.height, mine.session_id.clone()), (500, 700, None));
    let mine2 = b.resize(BrowserResizeParams { tab_id: mine.tab_id.clone(), width: 640, height: 480, scale: None }).await.unwrap();
    assert_eq!((mine2.width, mine2.height), (640, 480));
    assert!(b.navigate(BrowserNavigateParams { tab_id: mine.tab_id.clone(), url: Some("file:///etc/passwd".into()), action: None }).await.is_err());
    b.close_tab(&mine.tab_id).await.unwrap();
    assert!(!b.list().browsers[0].tabs.iter().any(|t| t.tab_id == mine.tab_id));

    host.browsers.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_browser_cannot_reach_this_computer() {
    if !wanted() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    // A server on loopback that counts who reaches it.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in server.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
            let mut s = s;
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.0 200 OK\r\n\r\nsecret");
        }
    });
    for url in [format!("http://localhost:{port}/"), format!("http://127.0.0.1:{port}/")] {
        let err = host.browsers.agent_navigate("ses_b", &ws, Some(&url), None).await.err();
        let snap = host.browsers.agent_snapshot("ses_b", &ws).await.unwrap().text;
        assert!(err.is_some() || !snap.contains("secret"), "{url} opened: {snap}");
        if let Some(e) = err {
            assert!(format!("{e:#}").contains("localhost") || format!("{e:#}").contains("did not open"), "{e:#}");
        }
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0, "nothing reached the local server");
    // Not listed for the panel to ask about: no network rule could let this computer in.
    let info = host.browsers.list().browsers.into_iter().find(|x| x.workspace_id == ws).unwrap();
    assert!(info.blocked.is_empty(), "{info:?}");
    host.browsers.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_ins_outlast_the_browser_and_clearing_forgets_them() {
    if !wanted() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let b = &host.browsers;
    let expires = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 86_400;
    b.raw_call(&ws, "Storage.setCookies", json!({"cookies": [{"name": "sid", "value": "alice", "domain": "example.com", "path": "/", "expires": expires, "secure": true}]})).await.unwrap();
    // Quit as the host does at shutdown, then start again on the same profile.
    b.stop(&ws).await;
    assert!(!b.list().browsers.iter().any(|x| x.workspace_id == ws && x.running));
    let got = b.raw_call(&ws, "Storage.getCookies", json!({})).await.unwrap();
    assert!(got["cookies"].as_array().unwrap().iter().any(|c| c["name"] == "sid" && c["value"] == "alice"), "{got}");
    // Another workspace's browser has its own sign-ins.
    let other_dir = dir.path().join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other = Workspace { workspace_id: "ws_other".into(), name: "other".into(), path: other_dir.display().to_string(), ..host.ctx.store.workspace_get(&ws).unwrap().unwrap() };
    host.ctx.store.workspace_insert(&other).unwrap();
    let got = b.raw_call("ws_other", "Storage.getCookies", json!({})).await.unwrap();
    assert!(!got["cookies"].as_array().unwrap().iter().any(|c| c["name"] == "sid"), "{got}");
    // Clearing deletes the profile.
    b.clear(&ws).await.unwrap();
    assert!(!b.profile_dir(&ws).exists());
    let got = b.raw_call(&ws, "Storage.getCookies", json!({})).await.unwrap();
    assert!(!got["cookies"].as_array().unwrap().iter().any(|c| c["name"] == "sid"), "{got}");
    host.browsers.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_public_page_opens_through_the_proxy() {
    if !wanted() || std::env::var_os("AGENTHOST_TEST_BROWSER_NET").is_none() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let out = host.browsers.agent_navigate("ses_c", &ws, Some("example.com"), None).await.expect("example.com");
    assert!(out.text.contains("Example Domain"), "{}", out.text);
    let ua = host.browsers.agent_evaluate("ses_c", &ws, "navigator.userAgent + ' ' + navigator.webdriver").await.unwrap().text;
    assert!(!ua.contains("Headless"), "{ua}");
    assert!(ua.ends_with("false"), "navigator.webdriver: {ua}");
    // A workspace without the open web can't.
    let mut closed = host.ctx.store.workspace_get(&ws).unwrap().unwrap();
    closed.network = NetworkProfile::default();
    closed.workspace_id = "ws_closed".into();
    let closed_dir = dir.path().join("closed");
    std::fs::create_dir_all(&closed_dir).unwrap();
    closed.path = closed_dir.display().to_string();
    host.ctx.store.workspace_insert(&closed).unwrap();
    let err = host.browsers.agent_navigate("ses_d", "ws_closed", Some("example.com"), None).await.unwrap_err();
    assert!(format!("{err:#}").contains("network settings"), "{err:#}");
    host.browsers.close_all().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recording_of_the_agents_tab_is_an_mp4() {
    if !wanted() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let b = &host.browsers;
    b.agent_navigate("ses_r", &ws, Some("about:blank"), None).await.unwrap();
    assert!(b.agent_record_stop("ses_r").await.is_err(), "nothing to stop yet");
    let out = b.agent_record_start("ses_r", &ws).await.expect("record");
    assert!(out.text.contains("browser_record_stop"), "{}", out.text);
    assert!(b.agent_record_start("ses_r", &ws).await.is_err(), "one recording at a time");

    // A page that changes: a counter, ten times, with nobody watching.
    let page = r#"document.body.innerHTML = '<h1 id="n" style="font-size:120px">0</h1>';
      let i = 0; const t = setInterval(() => { document.getElementById('n').textContent = ++i; if (i == 10) clearInterval(t); }, 150); 'ok'"#;
    assert_eq!(b.agent_evaluate("ses_r", &ws, page).await.unwrap().text, "ok");
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    // Someone watches for a moment, then leaves: the recording carries on.
    let tab_id = b.list().browsers.iter().find(|x| x.workspace_id == ws).unwrap().tabs[0].tab_id.clone();
    let viewer = b.attach(&tab_id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(viewer);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let started = std::time::Instant::now();
    let f = b.agent_record_stop("ses_r").await.expect("stop");
    assert!(started.elapsed() < Duration::from_secs(5), "stopping is quick");
    assert_eq!((f.width, f.height), BROWSER_DEFAULT_SIZE);
    assert!(!f.cut);
    assert!((1_000..4_000).contains(&f.duration_ms), "{} ms", f.duration_ms);
    assert!(f.poster.as_ref().is_some_and(|p| p.starts_with(&[0xff, 0xd8])), "a JPEG poster");
    assert!(f.mp4.len() > 1_000 && f.mp4.len() < 2_000_000, "{} bytes", f.mp4.len());

    if std::process::Command::new("ffprobe").arg("-version").output().is_ok() {
        let path = dir.path().join("r.mp4");
        std::fs::write(&path, &f.mp4).unwrap();
        let out = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=codec_name,profile,width,height,nb_read_frames", "-of", "default=nw=1"])
            .arg(&path)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        eprintln!("ffprobe:\n{text}");
        assert!(out.status.success() && out.stderr.is_empty(), "{text}");
        assert!(text.contains("codec_name=h264") && text.contains("width=1280") && text.contains("height=800"), "{text}");
        let frames: u32 = text.lines().find_map(|l| l.strip_prefix("nb_read_frames=")).unwrap().parse().unwrap();
        // The counter changed ten times; at most 10 pictures a second.
        assert!((5..=40).contains(&frames), "{frames} frames\n{text}");
    }
    // Stopped, the tab's screencast stopped too (nobody watches).
    assert!(b.agent_record_stop("ses_r").await.is_err());
    host.browsers.close_all().await;
}

/// Not a pass/fail test: what the panel gets of a real site, the way the desktop asks for
/// it (open, attach, size to the panel, Allow each refused site and reload). Prints a
/// timeline and writes the frames to `AGENTHOST_TEST_BROWSER_OUT`.
/// `AGENTHOST_TEST_BROWSER_URL=https://vercel.com AGENTHOST_TEST_BROWSER_OPEN=0|1`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_panel_gets_of_a_real_site() {
    let Some(url) = std::env::var("AGENTHOST_TEST_BROWSER_URL").ok() else { return };
    if !wanted() {
        return;
    }
    let out = std::env::var("AGENTHOST_TEST_BROWSER_OUT").ok();
    let open_web = std::env::var("AGENTHOST_TEST_BROWSER_OPEN").as_deref() == Ok("1");
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    if !open_web {
        let mut w = host.ctx.store.workspace_get(&ws).unwrap().unwrap();
        w.network = NetworkProfile::default();
        host.ctx.store.workspace_update(&w).unwrap();
    }
    let b = &host.browsers;
    let t0 = std::time::Instant::now();
    let say = |what: String| eprintln!("[{:6.2}s] {what}", t0.elapsed().as_secs_f32());
    let tab = b.open(BrowserOpenParams { workspace_id: ws.clone(), url: Some(url.clone()), ..Default::default() }).await.unwrap();
    let tab_id = tab.tab_id.clone();
    say(format!("opened {tab:?}"));
    let mut a = b.attach(&tab_id).await.expect("the panel can attach to a tab that is still opening a refused site");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<BrowserFrame>();
    a.start(move |f| {
        let tx = tx.clone();
        async move { tx.send(f).is_ok() }
    });
    say("attached".into());
    let scale: f32 = std::env::var("AGENTHOST_TEST_BROWSER_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(2.0);
    let r = b.resize(BrowserResizeParams { tab_id: tab_id.clone(), width: 1510, height: 1650, scale: Some(scale) }).await;
    say(format!("resized: {:?}", r.map(|t| (t.width, t.height, t.scale))));
    let mut sharp = false;
    let mut frames = 0u32;
    let mut allowed: Vec<String> = vec![];
    let mut last = String::new();
    let end = t0 + Duration::from_secs(40);
    while std::time::Instant::now() < end {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Some(f)) => {
                frames += 1;
                let jpeg = base64::engine::general_purpose::STANDARD.decode(&f.data).unwrap_or_default();
                let px = pic_size(&jpeg);
                // Only the first few and the odd one out: hundreds follow on a page that moves.
                if frames <= 5 || frames % 50 == 0 {
                    say(format!("frame {} page {}x{} CSS, picture {px:?} pixels, jpeg {} bytes", f.frame_id, f.page_width, f.page_height, jpeg.len()));
                }
                if (f.page_width, f.page_height) == (1510, 1650) && px == Some(((1510.0 * scale) as u32, (1650.0 * scale) as u32)) {
                    sharp = true;
                }
                if let Some(o) = &out {
                    // An absolute path: tests run in the crate's folder, not where cargo was started.
                    std::fs::create_dir_all(o).expect("the folder for frames");
                    std::fs::write(format!("{o}/frame-{}-{}.{}", if open_web { "open" } else { "rules" }, if frames == 1 { "first" } else { "last" }, if is_png(&jpeg) { "png" } else { "jpg" }), &jpeg).expect("a frame saved");
                }
                a.ack(f.frame_id);
            }
            Ok(None) => {
                say("the frame channel closed".into());
                break;
            }
            Err(_) => {}
        }
        let info = b.list().browsers.into_iter().find(|x| x.workspace_id == ws);
        let now = format!("{info:?}");
        if now != last {
            say(format!("browser: {now}"));
            last = now;
        }
        // Allow, as the panel's bar does: the rule, then a reload.
        let blocked = info.map(|i| i.blocked).unwrap_or_default();
        if let Some(h) = blocked.into_iter().find(|h| !allowed.contains(h)) {
            let mut w = host.ctx.store.workspace_get(&ws).unwrap().unwrap();
            w.network.custom_hosts.push(h.clone());
            host.ctx.store.workspace_update(&w).unwrap();
            allowed.push(h.clone());
            let r = b.navigate(BrowserNavigateParams { tab_id: tab_id.clone(), url: None, action: Some(BrowserAction::Reload) }).await;
            say(format!("allowed {h} and reloaded: {:?}", r.map(|t| (t.url, t.title, t.loading)).map_err(|e| e.message)));
        }
    }
    say(format!("{frames} frames in all; allowed {allowed:?}"));
    assert!(frames > 0, "the panel got no picture of {url}");
    assert!(sharp, "no picture came at {scale} pixels per CSS pixel of a 1510x1650 page");
    host.browsers.close_all().await;
}

/// A picture's size in pixels, PNG or JPEG.
fn pic_size(d: &[u8]) -> Option<(u32, u32)> {
    if is_png(d) {
        return (d.len() > 24).then(|| (u32::from_be_bytes([d[16], d[17], d[18], d[19]]), u32::from_be_bytes([d[20], d[21], d[22], d[23]])));
    }
    jpeg_size(d)
}

fn is_png(d: &[u8]) -> bool {
    d.starts_with(&[0x89, b'P', b'N', b'G'])
}

/// A tab opened for a sharp display is drawn that sharp from its first picture; a still page's
/// picture is an exact PNG, a moving one's JPEG, and exact again once it stops; the agent's
/// own screenshot stays one pixel to each of the page's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_are_as_sharp_as_the_display_and_exact_when_the_page_is_still() {
    if !wanted() {
        return;
    }
    use base64::Engine as _;
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let b = &host.browsers;
    let decode = |f: &BrowserFrame| base64::engine::general_purpose::STANDARD.decode(&f.data).unwrap();

    // Your own tab, opened at 1.5 pixels per point.
    let mine = b.open(BrowserOpenParams { workspace_id: ws.clone(), url: None, width: Some(500), height: Some(400), scale: Some(1.5) }).await.unwrap();
    assert_eq!(mine.scale, 1.5);
    let mut a = b.attach(&mine.tab_id).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<BrowserFrame>();
    a.start(move |f| {
        let tx = tx.clone();
        async move { tx.send(f).is_ok() }
    });
    let f = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("a first frame").unwrap();
    let pic = decode(&f);
    println!("first frame of a 500x400 tab at 1.5: {} {:?}", if is_png(&pic) { "png" } else { "jpeg" }, pic_size(&pic));
    assert!(is_png(&pic), "a still page's picture is a PNG");
    assert_eq!(pic_size(&pic), Some((750, 600)));
    drop(a);

    // The agent's tab, watched on a display with 2 pixels per point.
    b.agent_navigate("ses_s", &ws, Some("about:blank"), None).await.expect("navigate");
    let tab = b.list().browsers[0].tabs.iter().find(|t| t.session_id.as_deref() == Some("ses_s")).unwrap().clone();
    b.resize(BrowserResizeParams { tab_id: tab.tab_id.clone(), width: tab.width, height: tab.height, scale: Some(2.0) }).await.unwrap();
    let shot = b.agent_screenshot("ses_s", &ws, false).await.unwrap();
    let shot = base64::engine::general_purpose::STANDARD.decode(shot.image.unwrap()).unwrap();
    assert_eq!(pic_size(&shot), Some((tab.width, tab.height)), "the agent's screenshot is not doubled");
    let mut a = b.attach(&tab.tab_id).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<BrowserFrame>();
    a.start(move |f| {
        let tx = tx.clone();
        async move { tx.send(f).is_ok() }
    });
    // The page moves for a second and a half, then stops.
    b.agent_evaluate("ses_s", &ws, "(() => { const t0 = performance.now(); const step = () => { const t = performance.now() - t0; document.body.style.background = `hsl(${Math.round(t / 4) % 360} 80% 50%)`; if (t < 1500) requestAnimationFrame(step); else document.body.style.background = 'white'; }; step(); return 'started'; })()").await.unwrap();
    let (mut kinds, mut last_size) = (String::new(), None);
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < until {
        if let Ok(Some(f)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            let pic = decode(&f);
            kinds.push(if is_png(&pic) { 'P' } else { 'J' });
            last_size = pic_size(&pic);
            a.ack(f.frame_id);
        }
    }
    println!("frames while the page moved and after (P png, J jpeg): {kinds}");
    assert!(kinds.contains('J'), "a moving page's pictures are JPEG: {kinds}");
    assert!(kinds.ends_with('P'), "the last picture of a page at rest is a PNG: {kinds}");
    assert_eq!(last_size, Some((tab.width * 2, tab.height * 2)));
    host.browsers.close_all().await;
}

/// What makes the tab feel like a browser's: the site's icon, the pointer the page wants, a
/// menu for a `<select>` (a browser without a window draws none), and a dialog that waits
/// for your answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_has_its_icon_its_pointer_a_select_menu_and_dialogs_that_wait() {
    if !wanted() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let b = &host.browsers;
    let page = dir.path().join("work/page.html");
    std::fs::write(
        &page,
        r##"<!doctype html><title>Page</title>
<link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'%3E%3Crect width='16' height='16' fill='red'/%3E%3C/svg%3E">
<style>* { position: absolute; margin: 0 } a { left: 20px; top: 20px; width: 100px; height: 20px } select { left: 20px; top: 80px; width: 150px; height: 24px } button { left: 20px; top: 140px; width: 100px; height: 24px }</style>
<a href="#x">A link</a>
<select onchange="document.title = 'picked ' + this.value"><option>Apple</option><option>Banana</option><option>Cherry</option></select>
<button onclick="document.title = 'said ' + confirm('Sure?')">Ask</button>"##,
    )
    .unwrap();
    let tab = b.open(BrowserOpenParams { workspace_id: ws.clone(), url: Some(page.to_str().unwrap().into()), width: Some(800), height: Some(600), scale: None }).await.unwrap();
    let id = tab.tab_id.clone();
    let mut a = b.attach(&id).await.unwrap();
    a.start(|_| async { true });
    let now = || b.list().browsers.into_iter().flat_map(|x| x.tabs).find(|t| t.tab_id == id).unwrap();
    let until = |what: &str, ok: &dyn Fn(&BrowserTab) -> bool| {
        let (what, t0) = (what.to_string(), std::time::Instant::now());
        loop {
            let t = now();
            if ok(&t) {
                return t;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "{what}: {t:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let mouse = |phase, x: f32, y: f32| BrowserInputParams { tab_id: id.clone(), input: BrowserInput::Mouse { phase, x, y, button: (phase != BrowserPointer::Move).then_some(BrowserButton::Left), clicks: Some(1), mods: BrowserMods::default() } };
    let key = |k: &str| BrowserInputParams { tab_id: id.clone(), input: BrowserInput::Key { key: k.into(), text: None, mods: BrowserMods::default() } };

    let t = until("the page's icon", &|t| !t.loading && t.favicon.is_some());
    use base64::Engine as _;
    let icon = base64::engine::general_purpose::STANDARD.decode(t.favicon.unwrap()).unwrap();
    assert_eq!(pic_size(&icon), Some((32, 32)), "a 32 pixel PNG");

    b.input(mouse(BrowserPointer::Move, 30.0, 30.0)).await.unwrap();
    until("a hand over the link", &|t| t.cursor.as_deref() == Some("pointer"));
    b.input(mouse(BrowserPointer::Move, 400.0, 400.0)).await.unwrap();
    until("the arrow over nothing", &|t| t.cursor.is_none());

    // A press on the select opens the host's menu; the arrow and Return pick from it.
    b.input(mouse(BrowserPointer::Down, 40.0, 90.0)).await.unwrap();
    b.input(mouse(BrowserPointer::Up, 40.0, 90.0)).await.unwrap();
    b.input(key("ArrowDown")).await.unwrap();
    b.input(key("Enter")).await.unwrap();
    until("the select's menu picked Banana", &|t| t.title == "picked Banana");

    // The page asks: it waits, the tab says what it asks, and Cancel is its answer.
    b.input(mouse(BrowserPointer::Down, 40.0, 150.0)).await.unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), b.input(mouse(BrowserPointer::Up, 40.0, 150.0))).await;
    let t = until("the page's question", &|t| t.dialog.is_some());
    let d = t.dialog.unwrap();
    assert_eq!((d.kind.as_str(), d.message.as_str()), ("confirm", "Sure?"));
    b.navigate(BrowserNavigateParams { tab_id: id.clone(), url: None, action: Some(BrowserAction::DismissDialog) }).await.unwrap();
    until("Cancel reached the page", &|t| t.dialog.is_none() && t.title == "said false");
    drop(a);
    host.browsers.close_all().await;
}

/// A JPEG's size in pixels, from its frame header.
fn jpeg_size(d: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < d.len() {
        if d[i] != 0xFF {
            return None;
        }
        let (m, len) = (d[i + 1], u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize);
        if matches!(m, 0xC0..=0xC3) {
            return Some((u16::from_be_bytes([d[i + 7], d[i + 8]]) as u32, u16::from_be_bytes([d[i + 5], d[i + 6]]) as u32));
        }
        i += 2 + len;
    }
    None
}

/// A local page in the workspace's folder opens by its path, with its own stylesheet and
/// script; a file outside the workspace does not, by path or pulled in by the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_page_in_the_workspace_opens_and_nothing_outside_it() {
    if !wanted() {
        return;
    }
    let dir = tempdir();
    let (host, ws) = open(dir.path());
    let site = dir.path().join("work/my site");
    std::fs::create_dir_all(&site).unwrap();
    let secret = dir.path().join("secret.js");
    std::fs::write(&secret, "window.leaked = 'the key';").unwrap();
    std::fs::write(site.join("style.css"), "h1 { color: rgb(1, 2, 3); }").unwrap();
    std::fs::write(site.join("app.js"), "document.title = 'Scripted';").unwrap();
    std::fs::write(
        site.join("index.html"),
        format!("<!doctype html><link rel=stylesheet href=style.css><h1>Local page</h1><script src=app.js></script><script src=\"{}\"></script>", agenthost_proto::browser_file_url(secret.to_str().unwrap())),
    )
    .unwrap();
    let b = &host.browsers;
    let out = b.agent_navigate("ses_f", &ws, Some(site.join("index.html").to_str().unwrap()), None).await.expect("the local page");
    assert!(out.text.contains("Local page"), "{}", out.text);
    let seen = b.agent_evaluate("ses_f", &ws, "JSON.stringify([document.title, getComputedStyle(document.querySelector('h1')).color, String(window.leaked), location.href, isSecureContext])").await.unwrap().text;
    eprintln!("the page says: {seen}");
    assert!(seen.contains("Scripted") && seen.contains("rgb(1, 2, 3)"), "its own script and stylesheet loaded: {seen}");
    assert!(seen.contains("undefined") && !seen.contains("the key"), "a file outside the workspace did not: {seen}");
    // Outside the workspace, by its path: the proxy's refusal, not the file.
    let out = b.agent_navigate("ses_f", &ws, Some(secret.to_str().unwrap()), None).await.map(|o| o.text).unwrap_or_else(|e| format!("{e:#}"));
    assert!(!out.contains("the key"), "{out}");
    host.browsers.close_all().await;
}
