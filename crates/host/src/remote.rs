//! Remote access: the relay connector, pairing and revocation.
//!
//! The host dials out to the relay (it never listens on the network) and
//! serves the client protocol to paired devices through Noise tunnels. The
//! relay only ever forwards ciphertext. See docs/relay-protocol.md.

use crate::api::{serve_connection, Principal};
use crate::bus::BusMsg;
use crate::ctx::Ctx;
use crate::host::{DeviceAdmin, Host};
use crate::secrets::SecretStore;
use crate::store::DeviceRecord;
use crate::util::{new_id, now_ms};
use agenthost_proto::jsonrpc::{codes, Message, Request, Response, RpcError};
use agenthost_proto::methods::{self as m, Capability};
use agenthost_proto::tunnel::{
    self, b64, unb64, Handshake, PairHello, PairResult, PairingQr, RelayKey, StaticKey, Transport,
};
use agenthost_proto::*;
use anyhow::{anyhow, bail, Context as _, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as WsMsg;

const NOISE_SECRET: &str = "host-noise-key";
const RELAY_SECRET: &str = "host-relay-key";
const RELAY_URL_SETTING: &str = "relay_url";

/// Normalize and validate a relay URL. Accepts `wss://`, `ws://`, `https://`,
/// or `http://`, converting HTTP schemes to their WebSocket equivalent and
/// stripping any trailing slash.
pub fn normalize_relay_url(raw: &str) -> Result<String, RpcError> {
    let trimmed = raw.trim();
    let converted = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        trimmed.to_string()
    };
    let parsed = url::Url::parse(&converted).map_err(|e| {
        RpcError::invalid_params(format!("invalid relay URL (expected wss://...): {e}"))
    })?;
    if !matches!(parsed.scheme(), "wss" | "ws") {
        return Err(RpcError::invalid_params(
            "relay URL must start with wss://, ws://, or https://",
        ));
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err(RpcError::invalid_params("relay URL must include a host"));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(RpcError::invalid_params(
            "relay URL must not include a query string or fragment",
        ));
    }
    Ok(converted.trim_end_matches('/').to_string())
}

enum ControlOut {
    Text(String),
    /// A ping with an id, whose pong is reported on the sender (see `relay_caught_up`).
    Barrier(oneshot::Sender<()>),
}

/// Items carried on a per-priority data lane (`device` or `video`). Carrying
/// per-connection `close` messages on the same lane as that connection's Noise
/// frames guarantees `close` never overtakes queued frames for the same tunnel.
enum LaneOut {
    Binary(Vec<u8>),
    Close(String),
}

impl LaneOut {
    fn into_ws(self) -> WsMsg {
        match self {
            LaneOut::Binary(b) => WsMsg::Binary(b),
            LaneOut::Close(t) => WsMsg::Text(t),
        }
    }
}

#[derive(Clone, Copy)]
enum CloseLane {
    Device,
    Video,
}

/// Outbound channels for one relay host WebSocket, separated by priority so
/// bulk H.264 screen frames cannot starve relay control messages, keepalives,
/// or interactive device/pairing RPCs — and Noise frames are never dropped.
#[derive(Clone)]
struct RelayOut {
    control: mpsc::UnboundedSender<ControlOut>,
    device: mpsc::Sender<LaneOut>,
    video: mpsc::Sender<LaneOut>,
}

struct RelayOutRx {
    control: mpsc::UnboundedReceiver<ControlOut>,
    device: mpsc::Receiver<LaneOut>,
    video: mpsc::Receiver<LaneOut>,
}

const DEVICE_OUT_CAP: usize = 1024;
const VIDEO_OUT_CAP: usize = 64;

fn frame_bytes(conn_id: &str, payload: &[u8]) -> Option<Vec<u8>> {
    let n = u8::try_from(conn_id.len()).ok()?;
    let mut f = Vec::with_capacity(payload.len() + conn_id.len() + 1);
    f.push(n);
    f.extend_from_slice(conn_id.as_bytes());
    f.extend_from_slice(payload);
    Some(f)
}

impl RelayOut {
    fn channel(device_cap: usize, video_cap: usize) -> (RelayOut, RelayOutRx) {
        let (control, control_rx) = mpsc::unbounded_channel();
        let (device, device_rx) = mpsc::channel(device_cap);
        let (video, video_rx) = mpsc::channel(video_cap);
        (
            RelayOut { control, device, video },
            RelayOutRx {
                control: control_rx,
                device: device_rx,
                video: video_rx,
            },
        )
    }

    fn control(&self, text: String) {
        let _ = self.control.send(ControlOut::Text(text));
    }

    fn barrier(&self, done: oneshot::Sender<()>) {
        let _ = self.control.send(ControlOut::Barrier(done));
    }

    async fn send_device(&self, conn_id: &str, payload: &[u8]) -> bool {
        let Some(f) = frame_bytes(conn_id, payload) else {
            return false;
        };
        self.device.send(LaneOut::Binary(f)).await.is_ok()
    }

    async fn send_video(&self, conn_id: &str, payload: &[u8]) -> bool {
        let Some(f) = frame_bytes(conn_id, payload) else {
            return false;
        };
        self.video.send(LaneOut::Binary(f)).await.is_ok()
    }

    async fn close_on(&self, lane: CloseLane, conn_id: &str, code: u16) {
        let msg = json!({"type":"close","conn_id": conn_id, "code": code}).to_string();
        let ch = match lane {
            CloseLane::Device => &self.device,
            CloseLane::Video => &self.video,
        };
        // Bound the wait so a permanently stalled socket can't keep the task alive forever.
        let _ = tokio::time::timeout(Duration::from_secs(2), ch.send(LaneOut::Close(msg))).await;
    }
}

async fn next_outbound(
    rx: &mut RelayOutRx,
    ping: &mut tokio::time::Interval,
    barriers: &Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>>,
    next_id: &mut u64,
) -> Option<WsMsg> {
    // Priority: control > keepalive ping > interactive device/pairing frames > video.
    // Every Noise frame and final `close` for a single tunnel stays on one lane
    // (device or video), preserving strict per-tunnel FIFO ordering while
    // preventing video from starving control messages or approvals.
    //
    // Only return `None` when all three channels are closed so a dropped sender
    // on one channel (e.g. control closing right after the final frames are
    // queued) never truncates buffered frames on another.
    let mut control_open = true;
    let mut device_open = true;
    let mut video_open = true;
    while control_open || device_open || video_open {
        tokio::select! {
            biased;
            c = rx.control.recv(), if control_open => match c {
                Some(ControlOut::Text(t)) => return Some(WsMsg::Text(t)),
                Some(ControlOut::Barrier(done)) => {
                    *next_id += 1;
                    barriers.lock().unwrap().insert(*next_id, done);
                    return Some(WsMsg::Text(json!({"type":"ping","id":*next_id}).to_string()));
                }
                None => control_open = false,
            },
            _ = ping.tick() => return Some(WsMsg::Text(r#"{"type":"ping"}"#.to_string())),
            b = rx.device.recv(), if device_open => match b {
                Some(item) => return Some(item.into_ws()),
                None => device_open = false,
            },
            b = rx.video.recv(), if video_open => match b {
                Some(item) => return Some(item.into_ws()),
                None => video_open = false,
            },
        }
    }
    None
}

struct Pairing {
    pairing_id: String,
    secret: [u8; 32],
    expires_at: i64,
    used: bool,
    decision: Option<oneshot::Sender<bool>>,
}

/// How often the host pings the relay, and how long a silent link may last.
const RELAY_PING: Duration = Duration::from_secs(20);
const RELAY_SILENCE: Duration = Duration::from_secs(50);

pub struct Remote {
    host: Weak<Host>,
    self_ref: std::sync::OnceLock<Weak<Remote>>,
    ctx: Arc<Ctx>,
    noise: StaticKey,
    relay: RelayKey,
    pub relay_id: String,
    url: Mutex<Option<String>>,
    status: Mutex<RelayStatus>,
    out: Arc<Mutex<Option<RelayOut>>>,
    conns: Mutex<HashMap<String, mpsc::Sender<Vec<u8>>>>,
    pairing: Mutex<Option<Pairing>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The last `hooks.set` sent on this relay connection.
    hooks_sent: Mutex<Option<String>>,
}

/// Stops a task when the connection it belongs to ends, however it ends.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Load or create a key in the secret store.
fn load_key(
    secrets: &dyn SecretStore,
    name: &str,
    gen: impl FnOnce() -> Vec<u8>,
) -> Result<Vec<u8>> {
    if let Some(k) = secrets.get(name)? {
        return Ok(k);
    }
    let k = gen();
    secrets.set(name, &k)?;
    Ok(k)
}

fn relay_endpoint(base: &str, relay_id: &str, role: &str) -> String {
    format!("{}/v1/relay/{relay_id}/{role}", base.trim_end_matches('/'))
}

impl Remote {
    pub fn new(host: &Arc<Host>) -> Result<Arc<Remote>> {
        let secrets = host.secrets.as_ref();
        let noise = StaticKey::from_private(&load_key(secrets, NOISE_SECRET, || {
            StaticKey::generate().private.to_vec()
        })?)?;
        let relay = RelayKey::from_bytes(&load_key(secrets, RELAY_SECRET, || {
            RelayKey::generate().to_bytes().to_vec()
        })?)?;
        let relay_id = relay.relay_id();
        host.ctx
            .store
            .host_set("public_key", &hex::encode(noise.public))?;
        let stored_url: Option<String> = host.ctx.store.setting_get(RELAY_URL_SETTING)?;
        let url = match host.ctx.cfg.relay_url.clone() {
            Some(u) => Some(normalize_relay_url(&u).unwrap_or(u)),
            None => stored_url,
        };
        let remote = Arc::new(Remote {
            host: Arc::downgrade(host),
            self_ref: std::sync::OnceLock::new(),
            ctx: host.ctx.clone(),
            noise,
            relay,
            relay_id,
            status: Mutex::new(RelayStatus {
                configured: url.is_some(),
                connected: false,
                url: url.clone(),
                error: None,
            }),
            url: Mutex::new(url),
            out: Arc::new(Mutex::new(None)),
            conns: Mutex::new(HashMap::new()),
            pairing: Mutex::new(None),
            task: Mutex::new(None),
            hooks_sent: Mutex::new(None),
        });
        let _ = remote.self_ref.set(Arc::downgrade(&remote));
        Ok(remote)
    }

    /// Currently configured relay URL, if any.
    pub fn current_url(&self) -> Option<String> {
        self.url.lock().unwrap().clone()
    }

    /// The host's relay key (push notifications through a relay are signed with it).
    pub fn relay_key(&self) -> RelayKey {
        self.relay.clone()
    }

    /// Keep a connection to the relay, reconnecting with backoff.
    pub fn spawn(self: &Arc<Self>) {
        let Some(url) = self.current_url() else { return };
        self.spawn_url(url);
    }

    fn spawn_url(self: &Arc<Self>, url: String) {
        let me = self.clone();
        let task = tokio::spawn(async move {
            let mut backoff = Duration::from_secs(1);
            loop {
                let started = std::time::Instant::now();
                match me.run_once(&url).await {
                    Ok(()) => {}
                    Err(e) => {
                        tracing::warn!("relay: {e:#}");
                        me.status.lock().unwrap().error = Some(format!("{e:#}"));
                    }
                }
                me.status.lock().unwrap().connected = false;
                *me.out.lock().unwrap() = None;
                me.conns.lock().unwrap().clear();
                if started.elapsed() > Duration::from_secs(30) {
                    backoff = Duration::from_secs(1);
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        });
        *self.task.lock().unwrap() = Some(task);
    }

    /// Set or clear the relay URL at runtime, persisting it in SQLite and
    /// immediately reconnecting (or disconnecting) without restarting the host.
    pub fn set_url(&self, raw: Option<String>) -> Result<RelayStatus, RpcError> {
        let next = match raw.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(s) => Some(normalize_relay_url(s)?),
        };
        match &next {
            Some(u) => self
                .ctx
                .store
                .setting_set(RELAY_URL_SETTING, u)
                .map_err(|e| RpcError::internal(e.to_string()))?,
            None => self
                .ctx
                .store
                .setting_delete(RELAY_URL_SETTING)
                .map_err(|e| RpcError::internal(e.to_string()))?,
        }
        // Stop any existing relay task and drop active tunnel state.
        if let Some(t) = self.task.lock().unwrap().take() {
            t.abort();
        }
        *self.out.lock().unwrap() = None;
        self.conns.lock().unwrap().clear();
        *self.hooks_sent.lock().unwrap() = None;
        if let Some(mut p) = self.pairing.lock().unwrap().take() {
            if let Some(tx) = p.decision.take() {
                let _ = tx.send(false);
            }
        }
        *self.url.lock().unwrap() = next.clone();
        let status = RelayStatus {
            configured: next.is_some(),
            connected: false,
            url: next.clone(),
            error: None,
        };
        *self.status.lock().unwrap() = status.clone();
        if let Some(host) = self.host.upgrade() {
            host.automations.set_relay_url(next.clone());
        }
        if let Some(url) = next.clone() {
            if let Some(me) = self.self_ref.get().and_then(|w| w.upgrade()) {
                me.spawn_url(url);
            }
        }
        self.ctx.audit.log("relay.set", json!({"url": next}));
        Ok(status)
    }

    fn control(&self, v: Value) {
        self.send_control_text(v.to_string());
    }

    fn send_control_text(&self, text: String) {
        if let Some(tx) = self.out.lock().unwrap().as_ref() {
            tx.control(text);
        }
    }

    /// Wait until the relay has handled every control message sent so far.
    /// A ping with an id isn't the keepalive the relay auto-answers, so it is
    /// handled in order with the rest, and its pong (echoing the id) means the
    /// messages ahead of it are applied. Gives up after a few seconds: an
    /// older relay doesn't echo the id, and a dropped link re-sends on connect.
    async fn relay_caught_up(&self) {
        let (tx, rx) = oneshot::channel();
        if let Some(out) = self.out.lock().unwrap().as_ref() {
            out.barrier(tx);
        } else {
            return;
        }
        if !matches!(tokio::time::timeout(Duration::from_secs(5), rx).await, Ok(Ok(()))) {
            tracing::warn!("relay did not confirm pending control messages");
        }
    }

    /// Tell the relay which webhooks may deliver and the key to seal them
    /// to, if that changed since the last time on this connection.
    fn send_hooks(&self) {
        let Some(host) = self.host.upgrade() else { return };
        let msg = host.automations.relay_hooks().to_string();
        let mut sent = self.hooks_sent.lock().unwrap();
        if sent.as_deref() != Some(msg.as_str()) {
            self.send_control_text(msg.clone());
            *sent = Some(msg);
        }
    }

    /// A webhook delivery from the relay: hand it to automations, then ack
    /// it so the relay drops its sealed copy.
    fn on_hook(self: &Arc<Self>, v: &Value) {
        let (Some(id), Some(sealed)) = (v["delivery_id"].as_str(), v["sealed"].as_str()) else {
            return;
        };
        let Some(host) = self.host.upgrade() else { return };
        let (id, sealed) = (id.to_string(), sealed.to_string());
        let me = self.clone();
        tokio::spawn(async move {
            host.automations.deliver(&id, &sealed).await;
            me.control(json!({"type": "hook.ack", "delivery_id": id}));
        });
    }

    fn device_keys_b64(&self) -> Vec<String> {
        self.ctx
            .store
            .device_list(false)
            .unwrap_or_default()
            .iter()
            .filter_map(|d| hex::decode(&d.relay_key).ok().map(|k| b64(&k)))
            .collect()
    }

    async fn run_once(self: &Arc<Self>, url: &str) -> Result<()> {
        let endpoint = relay_endpoint(url, &self.relay_id, "host");
        let (ws, _) = tokio::time::timeout(
            Duration::from_secs(15),
            tokio_tungstenite::connect_async(endpoint.as_str()),
        )
        .await
        .map_err(|_| anyhow!("connect timed out"))?
        .with_context(|| format!("connect to {url}"))?;
        let (mut sink, mut stream) = ws.split();
        // Challenge / response.
        let challenge = loop {
            match stream.next().await {
                Some(Ok(WsMsg::Text(t))) => break serde_json::from_str::<Value>(&t)?,
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(e.into()),
                None => bail!("relay closed before challenge"),
            }
        };
        let nonce = challenge["nonce"]
            .as_str()
            .ok_or_else(|| anyhow!("no challenge from relay"))?
            .to_string();
        let sig = self.relay.sign_challenge("host", &self.relay_id, &nonce);
        sink.send(WsMsg::Text(json!({"type":"auth","role":"host","public_key": b64(&self.relay.public()),"signature": sig}).to_string())).await?;
        loop {
            match stream.next().await {
                Some(Ok(WsMsg::Text(t))) => {
                    let v: Value = serde_json::from_str(&t)?;
                    if v["type"] == "ready" {
                        break;
                    }
                }
                Some(Ok(WsMsg::Close(f))) => bail!("relay refused the host: {:?}", f),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
                None => bail!("relay closed during auth"),
            }
        }
        let (out, mut out_rx) = RelayOut::channel(DEVICE_OUT_CAP, VIDEO_OUT_CAP);
        *self.out.lock().unwrap() = Some(out.clone());
        {
            let mut st = self.status.lock().unwrap();
            st.connected = true;
            st.error = None;
        }
        tracing::info!(relay_id = %self.relay_id, "relay connected");
        out.control(json!({"type":"devices.set","public_keys": self.device_keys_b64()}).to_string());
        *self.hooks_sent.lock().unwrap() = None;
        self.send_hooks();
        // Automations that gain, lose or rotate a webhook update the relay.
        let hooks_watch = AbortOnDrop({
            let me = self.clone();
            let mut bus = self.ctx.bus.subscribe();
            tokio::spawn(async move {
                loop {
                    match bus.recv().await {
                        Ok(BusMsg::AutomationChanged(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => me.send_hooks(),
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        Ok(_) => {}
                    }
                }
            })
        });
        // Re-open a pairing slot that is still live.
        if let Some(p) = self
            .pairing
            .lock()
            .unwrap()
            .as_ref()
            .filter(|p| !p.used && p.expires_at > now_ms())
        {
            out.control(json!({"type":"pairing.open","token_hash": b64(&tunnel::sha256(&tunnel::pairing_token(&p.secret))),"expires_at": p.expires_at}).to_string());
        }
        // Pings sent by `relay_caught_up`, by id, until their pong comes back.
        let barriers: Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>> = Default::default();
        let writer_barriers = barriers.clone();
        let writer = AbortOnDrop(tokio::spawn(async move {
            let mut ping = tokio::time::interval(RELAY_PING);
            ping.tick().await;
            let mut next_id = 0u64;
            while let Some(msg) = next_outbound(&mut out_rx, &mut ping, &writer_barriers, &mut next_id).await {
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
        }));
        // The relay answers every ping; silence this long means the link is
        // dead (sleep, network change) even if TCP hasn't noticed.
        loop {
            let msg = match tokio::time::timeout(RELAY_SILENCE, stream.next()).await {
                Err(_) => {
                    drop(writer);
                    drop(hooks_watch);
                    bail!("the relay stopped answering; reconnecting");
                }
                Ok(None) => break,
                Ok(Some(m)) => m,
            };
            match msg? {
                WsMsg::Text(t) => {
                    let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
                    match v["type"].as_str() {
                        Some("open") => {
                            let conn_id = v["conn_id"].as_str().unwrap_or_default().to_string();
                            let role = v["role"].as_str().unwrap_or_default().to_string();
                            self.open_conn(conn_id, role, out.clone());
                        }
                        Some("closed") => {
                            let id = v["conn_id"].as_str().unwrap_or_default();
                            self.conns.lock().unwrap().remove(id);
                        }
                        Some("pong") => {
                            let done = v["id"].as_u64().and_then(|id| barriers.lock().unwrap().remove(&id));
                            if let Some(done) = done {
                                let _ = done.send(());
                            }
                        }
                        Some("hook") => self.on_hook(&v),
                        Some("error") => tracing::warn!("relay error: {}", v["message"]),
                        _ => {}
                    }
                }
                WsMsg::Binary(b) => {
                    let Some((&n, rest)) = b.split_first() else {
                        continue;
                    };
                    let n = n as usize;
                    if rest.len() < n {
                        continue;
                    }
                    let conn_id = String::from_utf8_lossy(&rest[..n]).to_string();
                    let tx = self.conns.lock().unwrap().get(&conn_id).cloned();
                    if let Some(tx) = tx {
                        if tx.try_send(rest[n..].to_vec()).is_err() {
                            // Overflow or gone: close it.
                            self.close_conn(&conn_id, 4000);
                        }
                    }
                }
                WsMsg::Close(f) => {
                    tracing::warn!("relay closed the host socket: {:?}", f);
                    break;
                }
                _ => {}
            }
        }
        drop(writer);
        drop(hooks_watch);
        Ok(())
    }

    fn close_conn(&self, conn_id: &str, code: u16) {
        self.conns.lock().unwrap().remove(conn_id);
        self.control(json!({"type":"close","conn_id": conn_id, "code": code}));
    }

    fn open_conn(self: &Arc<Self>, conn_id: String, role: String, out: RelayOut) {
        if conn_id.is_empty() || conn_id.len() > u8::MAX as usize {
            tracing::warn!("relay sent invalid conn_id length {}", conn_id.len());
            return;
        }
        let (tx, rx) = mpsc::channel::<Vec<u8>>(1024);
        self.conns.lock().unwrap().insert(conn_id.clone(), tx);
        let me = self.clone();
        tokio::spawn(async move {
            let (r, lane) = match role.as_str() {
                "device" => me.serve_device(&conn_id, rx, &out).await,
                "pair" => (me.serve_pairing(&conn_id, rx, &out).await, CloseLane::Device),
                _ => (Err(anyhow!("unknown role {role}")), CloseLane::Device),
            };
            if let Err(e) = &r {
                tracing::info!(conn = %conn_id, "tunnel closed: {e:#}");
            }
            let code = match &r {
                Err(e) if e.to_string().contains("revoked") => 4401,
                Err(e) if e.to_string().contains("unknown device") => 4403,
                _ => 4000,
            };
            me.conns.lock().unwrap().remove(&conn_id);
            out.close_on(lane, &conn_id, code).await;
        });
    }

    /// A paired device: IK handshake, then the client protocol (or a screen stream).
    async fn serve_device(
        self: &Arc<Self>,
        conn_id: &str,
        mut rx: mpsc::Receiver<Vec<u8>>,
        out: &RelayOut,
    ) -> (Result<()>, CloseLane) {
        let mut hs = match Handshake::connect_responder(&self.noise) {
            Ok(h) => h,
            Err(e) => return (Err(e.into()), CloseLane::Device),
        };
        let m1 = match tokio::time::timeout(Duration::from_secs(15), rx.recv()).await {
            Ok(Some(f)) => f,
            Ok(None) => return (Err(anyhow!("closed")), CloseLane::Device),
            Err(e) => return (Err(e.into()), CloseLane::Device),
        };
        if let Err(e) = hs.read(&m1) {
            return (Err(e.into()), CloseLane::Device);
        }
        let Some(remote) = hs.remote_static() else {
            return (Err(anyhow!("no device key")), CloseLane::Device);
        };
        let rec = match self.ctx.store.device_by_key(&hex::encode(remote)) {
            Ok(Some(r)) => r,
            Ok(None) => {
                self.ctx
                    .audit
                    .log("tunnel.unknown_device", json!({"conn_id": conn_id}));
                return (Err(anyhow!("unknown device key")), CloseLane::Device);
            }
            Err(e) => return (Err(e), CloseLane::Device),
        };
        let m2 = match hs.write(&[]) {
            Ok(m) => m,
            Err(e) => return (Err(e.into()), CloseLane::Device),
        };
        if !out.send_device(conn_id, &m2).await {
            return (Err(anyhow!("relay closed")), CloseLane::Device);
        }
        let mut transport = match hs.into_transport() {
            Ok(t) => t,
            Err(e) => return (Err(e.into()), CloseLane::Device),
        };
        let Some(host) = self.host.upgrade() else {
            return (Err(anyhow!("host gone")), CloseLane::Device);
        };
        let principal = Principal {
            device_id: Some(rec.device.device_id.clone()),
            capabilities: rec.device.capabilities.clone(),
            // The device id is in the audit entries next to the label.
            label: rec.device.name.clone(),
        };
        let _ = self.ctx.store.device_seen(&rec.device.device_id);
        // The first message decides what this tunnel is: a client connection
        // (it starts with `hello`) or a screen stream (`screen.attach`).
        let first = loop {
            let frame = match tokio::time::timeout(Duration::from_secs(30), rx.recv()).await {
                Ok(Some(f)) => f,
                Ok(None) => return (Err(anyhow!("closed")), CloseLane::Device),
                Err(e) => return (Err(e.into()), CloseLane::Device),
            };
            match transport.open(&frame) {
                Ok(Some(msg)) => match String::from_utf8(msg) {
                    Ok(s) => break s,
                    Err(_) => return (Err(anyhow!("not UTF-8")), CloseLane::Device),
                },
                Ok(None) => {}
                Err(e) => return (Err(anyhow!("tunnel integrity failure: {e}")), CloseLane::Device),
            }
        };
        if let Ok(Message::Request(req)) = Message::parse(&first) {
            if req.method == m::SCREEN_ATTACH {
                let r = self
                    .serve_screen(conn_id, rx, transport, &host, &principal, req, out)
                    .await;
                return (r, CloseLane::Video);
            }
        }
        let r = self
            .serve_device_rpc(conn_id, rx, transport, host, principal, rec.device.device_id, first, out)
            .await;
        (r, CloseLane::Device)
    }

    #[allow(clippy::too_many_arguments)]
    async fn serve_device_rpc(
        self: &Arc<Self>,
        conn_id: &str,
        mut rx: mpsc::Receiver<Vec<u8>>,
        mut transport: Transport,
        host: Arc<Host>,
        principal: Principal,
        device_id: String,
        first: String,
        out: &RelayOut,
    ) -> Result<()> {
        let (in_tx, in_rx) = mpsc::channel::<String>(256);
        let (out_tx, mut out_rx) = mpsc::channel::<String>(1024);
        in_tx.send(first).await.map_err(|_| anyhow!("closed"))?;
        let serve = tokio::spawn(serve_connection(host, principal, in_rx, out_tx));
        let mut bus = self.ctx.bus.subscribe();
        // Sealed frames for at most one in-flight outbound message. Polling
        // `out.device.reserve()` in `select!` keeps `rx` (inbound frames) and
        // `bus` (`DeviceRevoked`) responsive even when the relay queue is full.
        let mut pending: VecDeque<Vec<u8>> = VecDeque::new();
        loop {
            tokio::select! {
                frame = rx.recv() => {
                    let Some(frame) = frame else { break };
                    // Any decryption failure (tampering, replay, reorder) closes the tunnel.
                    if let Some(msg) = transport.open(&frame).map_err(|e| anyhow!("tunnel integrity failure: {e}"))? {
                        let line = String::from_utf8(msg).map_err(|_| anyhow!("not UTF-8"))?;
                        if in_tx.send(line).await.is_err() { break; }
                    }
                }
                line = out_rx.recv(), if pending.is_empty() => {
                    let Some(line) = line else { break };
                    for f in transport.seal(line.as_bytes())? {
                        if let Some(framed) = frame_bytes(conn_id, &f) {
                            pending.push_back(framed);
                        }
                    }
                }
                permit = out.device.reserve(), if !pending.is_empty() => {
                    let Ok(permit) = permit else { break };
                    if let Some(framed) = pending.pop_front() {
                        permit.send(LaneOut::Binary(framed));
                    }
                }
                msg = bus.recv() => {
                    if let Ok(BusMsg::DeviceRevoked(id)) = msg {
                        if id == device_id {
                            // serve_connection sends device.revoked and exits; flush it.
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            while let Ok(line) = out_rx.try_recv() {
                                for f in transport.seal(line.as_bytes())? {
                                    if let Some(framed) = frame_bytes(conn_id, &f) {
                                        pending.push_back(framed);
                                    }
                                }
                            }
                            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                            while let Some(framed) = pending.pop_front() {
                                let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                                if rem.is_zero()
                                    || !matches!(
                                        tokio::time::timeout(rem, out.device.send(LaneOut::Binary(framed))).await,
                                        Ok(Ok(()))
                                    )
                                {
                                    break;
                                }
                            }
                            serve.abort();
                            bail!("device revoked");
                        }
                    }
                }
            }
        }
        serve.abort();
        // The connection handler stops when the device is revoked; say so with 4401.
        if self.ctx.store.device_get(&device_id).ok().flatten().map(|d| d.device.revoked_at.is_some()).unwrap_or(false) {
            bail!("device revoked");
        }
        Ok(())
    }

    /// A screen stream: answer `screen.attach`, then pipe whole screen-relay
    /// messages between the tunnel and the engine.
    #[allow(clippy::too_many_arguments)]
    async fn serve_screen(
        self: &Arc<Self>,
        conn_id: &str,
        mut rx: mpsc::Receiver<Vec<u8>>,
        mut transport: Transport,
        host: &Arc<Host>,
        principal: &Principal,
        req: Request,
        out: &RelayOut,
    ) -> Result<()> {
        let allowed = m::required_capability(m::SCREEN_ATTACH)
            .is_some_and(|c| principal.capabilities.contains(&c));
        let attached = if allowed {
            serde_json::from_value::<ScreenAttachParams>(req.params.clone())
                .map_err(|e| RpcError::invalid_params(e.to_string()))
                .and_then(|p| host.screen.attach(&p, principal.device_id.as_deref()))
        } else {
            Err(RpcError::new(codes::CAPABILITY_DENIED, "this device may not watch the screen"))
        };
        let resp = match &attached {
            Ok(_) => Response::ok(req.id.clone(), json!({"attached": true})),
            Err(e) => Response::err(req.id.clone(), e.clone()),
        };
        // Every frame for this tunnel (response + video + final close) uses the
        // video lane so per-tunnel Noise nonces stay strictly ordered and close
        // never overtakes the attach response.
        for f in transport.seal(Message::Response(resp).to_json().as_bytes())? {
            if !out.send_video(conn_id, &f).await {
                return Ok(());
            }
        }
        let Ok(attached) = attached else { return Ok(()) };
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>(64);
        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(16);
        let screen = host.screen.clone();
        let mut pipe = tokio::spawn(async move { screen.pipe(attached, in_rx, out_tx).await });
        let mut bus = self.ctx.bus.subscribe();
        let device_id = principal.device_id.clone();
        let mut pending: VecDeque<Vec<u8>> = VecDeque::new();
        let result = loop {
            tokio::select! {
                r = &mut pipe => break r.map_err(|e| anyhow!("{e}")).and_then(|r| r),
                frame = rx.recv() => {
                    let Some(frame) = frame else { break Ok(()) };
                    if let Some(msg) = transport.open(&frame).map_err(|e| anyhow!("tunnel integrity failure: {e}"))? {
                        if in_tx.send(msg).await.is_err() { break Ok(()); }
                    }
                }
                msg = out_rx.recv(), if pending.is_empty() => {
                    let Some(msg) = msg else { continue };
                    for f in transport.seal(&msg)? {
                        if let Some(framed) = frame_bytes(conn_id, &f) {
                            pending.push_back(framed);
                        }
                    }
                }
                permit = out.video.reserve(), if !pending.is_empty() => {
                    let Ok(permit) = permit else { break Ok(()) };
                    if let Some(framed) = pending.pop_front() {
                        permit.send(LaneOut::Binary(framed));
                    }
                }
                msg = bus.recv() => {
                    if let Ok(BusMsg::DeviceRevoked(id)) = msg {
                        if device_id.as_deref() == Some(id.as_str()) {
                            pipe.abort();
                            bail!("device revoked");
                        }
                    }
                }
            }
        };
        pipe.abort();
        result
    }

    /// Pairing: XXpsk3 with the QR secret, then wait for the desktop to confirm.
    async fn serve_pairing(
        self: &Arc<Self>,
        conn_id: &str,
        mut rx: mpsc::Receiver<Vec<u8>>,
        out: &RelayOut,
    ) -> Result<()> {
        let (secret, pairing_id) = {
            let mut p = self.pairing.lock().unwrap();
            let Some(p) = p.as_mut().filter(|p| !p.used && p.expires_at > now_ms()) else {
                bail!("no live pairing code")
            };
            p.used = true;
            (p.secret, p.pairing_id.clone())
        };
        let result: Result<()> = async {
            let mut hs = Handshake::pair_responder(&self.noise, &secret)?;
            hs.read(&recv_frame(&mut rx).await?)?;
            let m2 = hs.write(&[])?;
            if !out.send_device(conn_id, &m2).await {
                bail!("relay closed");
            }
            let hello: PairHello = serde_json::from_slice(&hs.read(&recv_frame(&mut rx).await?)?)?;
            let device_key = hs.remote_static().ok_or_else(|| anyhow!("no device key"))?;
            let relay_key = unb64(&hello.relay_key)?;
            if relay_key.len() != 32 {
                bail!("bad device relay key");
            }
            let short_code = tunnel::short_code(&hs.handshake_hash());
            let mut transport: Transport = hs.into_transport()?;
            let name: String = hello.name.chars().filter(|c| !c.is_control()).take(64).collect();
            let (dtx, drx) = oneshot::channel();
            {
                let mut guard = self.pairing.lock().unwrap();
                let Some(p) = guard.as_mut().filter(|p| p.pairing_id == pairing_id) else {
                    bail!("pairing superseded");
                };
                p.decision = Some(dtx);
            }
            self.ctx.bus.publish(BusMsg::PairingPending(PairingPending { pairing_id: pairing_id.clone(), device_name: name.clone(), short_code }));
            self.ctx.audit.log("pairing.pending", json!({"pairing_id": pairing_id, "device_name": name}));
            let accepted = tokio::time::timeout(Duration::from_secs(120), drx).await.ok().and_then(|r| r.ok()).unwrap_or(false);
            let result = if accepted {
                let device_id = new_id("dev");
                let rec = DeviceRecord {
                    device: Device { device_id: device_id.clone(), name: name.clone(), capabilities: Capability::phone(), created_at: now_ms(), last_seen_at: None, revoked_at: None },
                    public_key: hex::encode(device_key),
                    relay_key: hex::encode(&relay_key),
                };
                self.ctx.store.device_insert(&rec)?;
                out.control(json!({"type":"device.allow","public_key": b64(&relay_key)}).to_string());
                self.ctx.audit.log("pairing.accepted", json!({"device_id": device_id, "device_name": name}));
                PairResult { accepted: true, device_id: Some(device_id), host_id: Some(self.ctx.host_id.clone()), reason: None }
            } else {
                PairResult { accepted: false, device_id: None, host_id: None, reason: Some("refused on the host".into()) }
            };
            for f in transport.seal(&serde_json::to_vec(&result)?)? {
                if !out.send_device(conn_id, &f).await {
                    bail!("relay closed");
                }
            }
            self.ctx.bus.publish(BusMsg::PairingDone {
                pairing_id: pairing_id.clone(),
                result: json!({"ok": result.accepted, "device_id": result.device_id, "device_name": name, "reason": result.reason}),
            });
            tokio::time::sleep(Duration::from_millis(300)).await;
            Ok(())
        }
        .await;
        if let Err(e) = &result {
            self.ctx.bus.publish(BusMsg::PairingDone {
                pairing_id: pairing_id.clone(),
                result: json!({"ok": false, "reason": format!("{e:#}")}),
            });
        }
        let mut guard = self.pairing.lock().unwrap();
        if guard.as_ref().is_some_and(|p| p.pairing_id == pairing_id) {
            *guard = None;
        }
        result
    }

    async fn pair_start(&self) -> Result<PairStartResult, RpcError> {
        let url = self.current_url().ok_or_else(|| {
            RpcError::new(
                codes::UNAVAILABLE,
                "no relay configured; run `agenthost relay setup` or `agenthost relay set <url>`",
            )
        })?;
        if !self.status.lock().unwrap().connected {
            return Err(RpcError::new(
                codes::UNAVAILABLE,
                "not connected to the relay yet",
            ));
        }
        let mut secret = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut secret);
        let expires_at = now_ms() + tunnel::PAIRING_TTL_MS;
        let pairing_id = new_id("pair");
        // One live code at a time: a new one replaces the old.
        if let Some(old) = self.pairing.lock().unwrap().take() {
            self.control(json!({"type":"pairing.close","token_hash": b64(&tunnel::sha256(&tunnel::pairing_token(&old.secret)))}));
        }
        self.control(json!({"type":"pairing.open","token_hash": b64(&tunnel::sha256(&tunnel::pairing_token(&secret))),"expires_at": expires_at}));
        let host_name = hostname();
        let qr = PairingQr {
            relay_url: url,
            relay_id: self.relay_id.clone(),
            host_key: self.noise.public,
            secret,
            host_name,
        };
        *self.pairing.lock().unwrap() = Some(Pairing {
            pairing_id: pairing_id.clone(),
            secret,
            expires_at,
            used: false,
            decision: None,
        });
        // Only hand out the code once the relay knows it: a phone that scans
        // it straight away would otherwise be refused (4403).
        self.relay_caught_up().await;
        self.ctx
            .audit
            .log("pairing.start", json!({"pairing_id": pairing_id}));
        Ok(PairStartResult {
            pairing_id,
            qr_payload: qr.encode(),
            expires_at,
        })
    }
}

async fn recv_frame(rx: &mut mpsc::Receiver<Vec<u8>>) -> Result<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| anyhow!("pairing timed out"))
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .unwrap_or_else(|| "host".into())
}

#[async_trait::async_trait]
impl DeviceAdmin for Remote {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let p = if params.is_null() { json!({}) } else { params };
        let bad = |e: serde_json::Error| RpcError::invalid_params(e.to_string());
        let internal = |e: anyhow::Error| RpcError::internal(e.to_string());
        match method {
            m::DEVICE_LIST => {
                let list: Vec<Device> = self
                    .ctx
                    .store
                    .device_list(false)
                    .map_err(internal)?
                    .into_iter()
                    .map(|d| d.device)
                    .collect();
                Ok(serde_json::to_value(list).unwrap())
            }
            m::DEVICE_PAIR_START => Ok(serde_json::to_value(self.pair_start().await?).unwrap()),
            m::DEVICE_PAIR_CONFIRM => {
                let c: PairConfirmParams = serde_json::from_value(p).map_err(bad)?;
                let tx = {
                    let mut g = self.pairing.lock().unwrap();
                    match g.as_mut() {
                        Some(pr) if pr.pairing_id == c.pairing_id => pr.decision.take(),
                        _ => None,
                    }
                };
                let tx = tx
                    .ok_or_else(|| RpcError::not_found("no pairing is waiting for confirmation"))?;
                let _ = tx.send(c.accept);
                Ok(json!({"ok": true}))
            }
            m::DEVICE_RENAME => {
                let r: DeviceRenameParams = serde_json::from_value(p).map_err(bad)?;
                if !self
                    .ctx
                    .store
                    .device_rename(&r.device_id, &r.name)
                    .map_err(internal)?
                {
                    return Err(RpcError::not_found("no such device"));
                }
                Ok(json!({"ok": true}))
            }
            m::DEVICE_REVOKE => {
                let id: IdParams = serde_json::from_value(p).map_err(bad)?;
                let rec = self
                    .ctx
                    .store
                    .device_get(&id.id)
                    .map_err(internal)?
                    .ok_or_else(|| RpcError::not_found("no such device"))?;
                if rec.device.revoked_at.is_some() {
                    return Ok(json!({"ok": true}));
                }
                self.ctx.store.device_revoke(&id.id).map_err(internal)?;
                // Tell the device first (through its tunnel), then have the
                // relay drop it and refuse it from now on.
                self.ctx.bus.publish(BusMsg::DeviceRevoked(id.id.clone()));
                if let Ok(k) = hex::decode(&rec.relay_key) {
                    let msg = json!({"type":"device.revoke","public_key": b64(&k)}).to_string();
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        if let Some(tx) = out.lock().unwrap().as_ref() {
                            tx.control(msg);
                        }
                    });
                }
                self.ctx
                    .audit
                    .log("device.revoked", json!({"device_id": id.id}));
                Ok(json!({"ok": true}))
            }
            m::RELAY_SET => {
                let req: RelaySetParams = serde_json::from_value(p).map_err(bad)?;
                let status = self.set_url(req.url)?;
                Ok(serde_json::to_value(status).unwrap())
            }
            _ => Err(RpcError::new(codes::METHOD_NOT_FOUND, method.to_string())),
        }
    }

    fn relay_status(&self) -> RelayStatus {
        self.status.lock().unwrap().clone()
    }

    fn shutdown(&self) {
        if let Some(t) = self.task.lock().unwrap().take() {
            t.abort();
        }
        *self.out.lock().unwrap() = None;
        self.conns.lock().unwrap().clear();
        self.status.lock().unwrap().connected = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn close_never_overtakes_queued_frames_on_same_lane() {
        let (out, mut rx) = RelayOut::channel(8, 8);
        assert!(out.send_device("d1", b"revoked-frame").await);
        out.close_on(CloseLane::Device, "d1", 4401).await;
        assert!(out.send_video("v1", b"attach-err").await);
        out.close_on(CloseLane::Video, "v1", 4000).await;

        let barriers: Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>> = Default::default();
        let mut ping = tokio::time::interval(Duration::from_secs(60));
        ping.tick().await;
        let mut next_id = 0u64;

        let m1 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m1, WsMsg::Binary(frame_bytes("d1", b"revoked-frame").unwrap()));
        let m2 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m2, WsMsg::Text(json!({"type":"close","conn_id":"d1","code":4401}).to_string()));

        let m3 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m3, WsMsg::Binary(frame_bytes("v1", b"attach-err").unwrap()));
        let m4 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m4, WsMsg::Text(json!({"type":"close","conn_id":"v1","code":4000}).to_string()));
    }

    #[tokio::test]
    async fn control_and_device_preempt_saturated_video() {
        let (out, mut rx) = RelayOut::channel(8, 4);
        // Saturate the video queue first.
        for i in 0..4u8 {
            assert!(out.send_video("vid", &[i]).await);
        }
        // Enqueue a device frame and a control message after video is full.
        assert!(out.send_device("dev", b"rpc").await);
        out.control(r#"{"type":"hook.ack","delivery_id":"1"}"#.to_string());
        let (btx, _brx) = oneshot::channel();
        out.barrier(btx);

        let barriers: Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>> = Default::default();
        let mut ping = tokio::time::interval(Duration::from_secs(60));
        ping.tick().await;
        let mut next_id = 0u64;

        // 1. Control text comes first.
        let m1 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m1, WsMsg::Text(r#"{"type":"hook.ack","delivery_id":"1"}"#.into()));

        // 2. Barrier stays strictly ordered right after prior control text.
        let m2 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m2, WsMsg::Text(r#"{"id":1,"type":"ping"}"#.into()));
        assert!(barriers.lock().unwrap().contains_key(&1));

        // 3. Interactive device frame preempts queued video frames.
        let m3 = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
        assert_eq!(m3, WsMsg::Binary(frame_bytes("dev", b"rpc").unwrap()));

        // 4. Video frames drain afterwards in FIFO order.
        for i in 0..4u8 {
            let mv = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
            assert_eq!(mv, WsMsg::Binary(frame_bytes("vid", &[i]).unwrap()));
        }
    }

    #[tokio::test]
    async fn device_frames_backpressure_without_dropping() {
        let (out, mut rx) = RelayOut::channel(2, 2);
        let producer = tokio::spawn(async move {
            for i in 0..200u32 {
                assert!(out.send_device("c1", &i.to_be_bytes()).await);
            }
        });

        let barriers: Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>> = Default::default();
        let mut ping = tokio::time::interval(Duration::from_secs(60));
        ping.tick().await;
        let mut next_id = 0u64;

        for i in 0..200u32 {
            let m = next_outbound(&mut rx, &mut ping, &barriers, &mut next_id).await.unwrap();
            assert_eq!(m, WsMsg::Binary(frame_bytes("c1", &i.to_be_bytes()).unwrap()));
        }
        producer.await.unwrap();
    }

    #[test]
    fn normalize_relay_url_accepts_ws_wss_http_https() {
        assert_eq!(
            normalize_relay_url("https://agenthost-relay.me.workers.dev/").unwrap(),
            "wss://agenthost-relay.me.workers.dev"
        );
        assert_eq!(
            normalize_relay_url("  wss://relay.example.com///  ").unwrap(),
            "wss://relay.example.com"
        );
        assert_eq!(
            normalize_relay_url("http://127.0.0.1:8787/").unwrap(),
            "ws://127.0.0.1:8787"
        );
        assert!(normalize_relay_url("ftp://relay.example.com").is_err());
        assert!(normalize_relay_url("not a url").is_err());
        assert!(normalize_relay_url("wss://relay.example.com/?foo=bar").is_err());
    }

    #[tokio::test]
    async fn relay_set_hot_connects_persists_and_disconnects() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = crate::HostConfig::in_dir(dir.path());
        cfg.file_secrets = true;
        let host = Host::open(cfg.clone()).unwrap();
        let remote = Remote::new(&host).unwrap();
        assert!(!remote.relay_status().configured);
        assert!(remote.current_url().is_none());

        // Start a local DevRelay and set it at runtime (no restart).
        let dev = crate::relay_dev::DevRelay::start("127.0.0.1:0").await.unwrap();
        let st = remote.set_url(Some(dev.url())).unwrap();
        assert!(st.configured);
        assert_eq!(st.url.as_deref(), Some(dev.url().as_str()));

        // Wait briefly for the hot-spawned connector to reach `connected: true`.
        let mut connected = false;
        for _ in 0..50 {
            if remote.relay_status().connected {
                connected = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(connected, "expected hot-configured relay to connect");

        // Persisted in SQLite so a fresh Remote without cfg.relay_url loads it.
        let stored: Option<String> = host.ctx.store.setting_get(RELAY_URL_SETTING).unwrap();
        assert_eq!(stored.as_deref(), Some(dev.url().as_str()));

        // Clearing disconnects and deletes the stored setting.
        let cleared = remote.set_url(None).unwrap();
        assert!(!cleared.configured);
        assert!(!cleared.connected);
        assert!(cleared.url.is_none());
        let stored_after: Option<String> = host.ctx.store.setting_get(RELAY_URL_SETTING).unwrap();
        assert!(stored_after.is_none());

        remote.shutdown();
    }
}
