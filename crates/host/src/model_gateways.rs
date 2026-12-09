//! Model gateways: services such as Vercel AI Gateway that serve many
//! providers' models behind one API key.
//!
//! The key stays on the host, like a connector's credential. An agent that
//! can use a gateway (OpenCode) is pointed at the MCP gateway's address,
//! `http://mcp.agenthost.internal/s/<session token>/ai/<kind>/…`, with a
//! placeholder key; the host checks the session token, puts the real key on
//! the request and forwards it, path unchanged, to the gateway's own address,
//! streaming the answer back. The agent never holds the key, and the
//! gateway's real address stays off the sandbox's allow list.
//!
//! What differs between gateways is in [`def`]: where the service is, which
//! paths it serves, how the key is sent and how each agent is told about it.
//! Adding one is a [`ModelGatewayKind`] and an entry there.

use crate::secrets::SecretStore;
use crate::store::{GatewayRequestRow, Store};
use crate::util::now_ms;
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::{AgentKind, AgentStatus, ModelGateway, ModelGatewayKind, ModelGatewaySetParams};
use bytes::Bytes;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::Frame;
use hyper::{Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The body of a forwarded answer (streamed) or of the gateway's own answers.
pub type Body = UnsyncBoxBody<Bytes, std::io::Error>;

/// Settings key holding what is set up (never the keys).
const SETTING: &str = "model_gateways";
/// The key agents are given instead of the real one.
pub const PLACEHOLDER_KEY: &str = "agenthost-holds-this-key";
/// The path segment after the session token that leads here.
pub const ROUTE: &str = "ai";
/// Largest request forwarded (a long conversation with images).
const MAX_REQUEST: usize = 64 * 1024 * 1024;
/// Longest key accepted.
const MAX_KEY: usize = 1024;

/// How the key goes on a request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeyHeader {
    /// `Authorization: Bearer <key>`.
    Bearer,
}

/// What the host knows about one kind of gateway.
#[derive(Debug, Clone)]
pub struct GatewayDef {
    /// Scheme and host of the service, no trailing slash. Requests go here
    /// with the path the agent asked for.
    pub upstream: &'static str,
    /// Paths the agent may ask for (prefixes): the model APIs, nothing else
    /// the key might open.
    pub paths: &'static [&'static str],
    pub key_header: KeyHeader,
    /// OpenCode: the provider whose models this is (one of its built-in
    /// providers, listed from models.dev), and the path its base URL ends with.
    pub opencode: Option<(&'static str, &'static str)>,
}

pub fn def(kind: ModelGatewayKind) -> GatewayDef {
    match kind {
        // OpenAI (`/v1/chat/completions`, `/v1/responses`), Anthropic
        // (`/v1/messages`) and model list (`/v1/models`) APIs, all under /v1;
        // the AI SDK's own protocol under /v3/ai and /v4/ai.
        ModelGatewayKind::Vercel => GatewayDef {
            upstream: "https://ai-gateway.vercel.sh",
            paths: &["/v1/", "/v3/ai/", "/v4/ai/"],
            key_header: KeyHeader::Bearer,
            opencode: Some(("vercel", "/v1")),
        },
    }
}

/// What is stored per gateway, besides its key (in the secret store).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Stored {
    kind: ModelGatewayKind,
    key_hint: String,
    created_at: i64,
    updated_at: i64,
}

fn secret_name(kind: ModelGatewayKind) -> String {
    format!("model-gateway-{}", kind.as_str())
}

fn view(s: &Stored) -> ModelGateway {
    ModelGateway {
        kind: s.kind,
        display_name: s.kind.display_name().into(),
        key_hint: s.key_hint.clone(),
        agents: s.kind.agents().to_vec(),
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

/// A key as typed or pasted: one line of visible characters.
fn check_key(raw: &str) -> Result<String, RpcError> {
    let key = raw.trim();
    if key.is_empty() {
        return Err(RpcError::invalid_params("the API key is empty"));
    }
    if key.len() > MAX_KEY {
        return Err(RpcError::invalid_params("that is too long to be an API key"));
    }
    if !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(RpcError::invalid_params(
            "an API key has no spaces, line breaks or other special characters",
        ));
    }
    Ok(key.to_string())
}

fn hint(key: &str) -> String {
    let tail: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("…{tail}")
}

pub struct ModelGateways {
    store: Arc<Store>,
    secrets: Arc<dyn SecretStore>,
    /// Keys read from the secret store, so a request doesn't start
    /// `secret-tool` each time. Changed only here.
    keys: Mutex<HashMap<ModelGatewayKind, String>>,
    /// No overall timeout: an answer streams for as long as the model writes.
    http: reqwest::Client,
    /// Tests: where every gateway's requests go instead.
    upstream: Option<String>,
}

impl ModelGateways {
    pub fn new(store: Arc<Store>, secrets: Arc<dyn SecretStore>) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(ModelGateways {
            store,
            secrets,
            keys: Mutex::new(HashMap::new()),
            upstream: None,
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(600))
                .user_agent(concat!("agenthost/", env!("CARGO_PKG_VERSION")))
                .build()?,
        }))
    }

    fn stored(&self) -> Vec<Stored> {
        self.store
            .setting_get::<Vec<Stored>>(SETTING)
            .unwrap_or_else(|e| {
                tracing::warn!("model gateways setting unreadable: {e:#}");
                None
            })
            .unwrap_or_default()
    }

    pub fn list(&self) -> Vec<ModelGateway> {
        self.stored().iter().map(view).collect()
    }

    /// Set a gateway up, or replace its key.
    pub fn set(&self, p: ModelGatewaySetParams) -> Result<ModelGateway, RpcError> {
        let key = check_key(&p.api_key)?;
        self.secrets
            .set(&secret_name(p.kind), key.as_bytes())
            .map_err(|e| RpcError::internal(format!("could not keep the key: {e:#}")))?;
        let mut all = self.stored();
        let now = now_ms();
        let entry = match all.iter_mut().find(|s| s.kind == p.kind) {
            Some(s) => {
                s.key_hint = hint(&key);
                s.updated_at = now;
                s.clone()
            }
            None => {
                let s = Stored { kind: p.kind, key_hint: hint(&key), created_at: now, updated_at: now };
                all.push(s.clone());
                s
            }
        };
        self.store
            .setting_set(SETTING, &all)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        self.keys.lock().unwrap().insert(p.kind, key);
        Ok(view(&entry))
    }

    pub fn remove(&self, kind: ModelGatewayKind) -> Result<(), RpcError> {
        let mut all = self.stored();
        let before = all.len();
        all.retain(|s| s.kind != kind);
        if all.len() == before {
            return Err(RpcError::invalid_params(format!("{} is not set up", kind.display_name())));
        }
        self.store
            .setting_set(SETTING, &all)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        self.keys.lock().unwrap().remove(&kind);
        if let Err(e) = self.secrets.delete(&secret_name(kind)) {
            tracing::warn!("could not delete the {} key: {e:#}", kind.display_name());
        }
        Ok(())
    }

    /// The gateways that serve this agent.
    pub fn for_agent(&self, agent: AgentKind) -> Vec<ModelGatewayKind> {
        self.stored()
            .into_iter()
            .map(|s| s.kind)
            .filter(|k| k.agents().contains(&agent))
            .collect()
    }

    /// An agent with a gateway is ready without a login of its own: its
    /// models come through the gateway.
    pub fn adjust_status(&self, status: &mut AgentStatus) {
        if status.logged_in || !status.installed || status.problem.as_deref() != Some(crate::agents::NOT_LOGGED_IN) {
            return;
        }
        if self.for_agent(status.agent).is_empty() {
            return;
        }
        status.logged_in = true;
        status.available = true;
        status.problem = None;
        status.fix = None;
    }

    fn key(&self, kind: ModelGatewayKind) -> Option<String> {
        if let Some(k) = self.keys.lock().unwrap().get(&kind) {
            return Some(k.clone());
        }
        let raw = self.secrets.get(&secret_name(kind)).ok().flatten()?;
        let key = String::from_utf8(raw).ok()?;
        self.keys.lock().unwrap().insert(kind, key.clone());
        Some(key)
    }

    /// Forward one request from `agent` to `kind`'s gateway, the real key on
    /// it. `rest` is the path (and query) after `/ai/<kind>`.
    ///
    /// Passively inspects streamed response chunks to record exact billed USD
    /// cost, token usage, TTFT/duration, and `/v1/models` dynamic pricing
    /// without buffering the stream.
    pub async fn forward<B>(
        &self,
        session_id: &str,
        agent: AgentKind,
        kind: ModelGatewayKind,
        rest: &str,
        req: Request<B>,
    ) -> Response<Body>
    where
        B: hyper::body::Body<Data = Bytes>,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let d = def(kind);
        if !kind.agents().contains(&agent) || !self.stored().iter().any(|s| s.kind == kind) {
            return error(StatusCode::NOT_FOUND, &format!("{} is not set up for this agent", kind.display_name()));
        }
        if !path_allowed(&d, rest) {
            return error(StatusCode::FORBIDDEN, "the host forwards only the gateway's model APIs");
        }
        let Some(key) = self.key(kind) else {
            return error(StatusCode::BAD_GATEWAY, &format!("the {} key is missing on the host; set it again in Settings", kind.display_name()));
        };
        let method = req.method().clone();
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in req.headers() {
            if forwardable_request_header(name.as_str()) {
                headers.append(name.clone(), value.clone());
            }
        }
        match d.key_header {
            KeyHeader::Bearer => {
                let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")) else {
                    return error(StatusCode::BAD_GATEWAY, "the stored key can't be sent");
                };
                headers.insert(reqwest::header::AUTHORIZATION, v);
            }
        }
        let body = match Limited::new(req.into_body(), MAX_REQUEST).collect().await {
            Ok(b) => b.to_bytes(),
            Err(_) => return error(StatusCode::PAYLOAD_TOO_LARGE, "the request is too large or broke off"),
        };
        let path_only = rest.split(['?', '#']).next().unwrap_or("");
        let req_model = extract_request_model(&body);
        let is_models_list = path_only == "/v1/models";
        let track_usage = method == hyper::Method::POST && !is_models_list;
        let started_at = Instant::now();
        let ts = now_ms();

        let url = format!("{}{rest}", self.upstream.as_deref().unwrap_or(d.upstream));
        let sent = self.http.request(method, &url).headers(headers).body(body).send().await;
        let upstream = match sent {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(gateway = kind.as_str(), "model gateway unreachable: {e}");
                return error(StatusCode::BAD_GATEWAY, &format!("{} could not be reached: {}", kind.display_name(), describe(&e)));
            }
        };
        let status_code = upstream.status().as_u16();
        let header_cost = header_cost_usd(upstream.headers());
        let is_sse = upstream
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

        let mut out = Response::builder().status(status_code);
        for (name, value) in upstream.headers() {
            if forwardable_response_header(name.as_str()) {
                out = out.header(name.as_str(), value.as_bytes());
            }
        }
        let tap = if is_models_list && (200..300).contains(&status_code) {
            Some(StreamTap::Models(Vec::new()))
        } else if track_usage {
            Some(StreamTap::Usage(Box::new(UsageTap {
                store: self.store.clone(),
                session_id: session_id.to_string(),
                gateway: kind.as_str().to_string(),
                status: status_code,
                ts,
                started_at,
                ttft_ms: None,
                is_sse,
                model: req_model,
                input_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                output_tokens: 0,
                thought_tokens: 0,
                cost_usd: header_cost,
                line_buf: Vec::new(),
                json_buf: Vec::new(),
                recorded: false,
            })))
        } else {
            None
        };
        let stream = futures_util::stream::unfold(Some((upstream, tap)), |state| async move {
            let (mut r, mut tap) = state?;
            match r.chunk().await {
                Ok(Some(b)) => {
                    if let Some(t) = tap.as_mut() {
                        t.observe(&b);
                    }
                    Some((Ok(Frame::data(b)), Some((r, tap))))
                }
                Ok(None) => {
                    if let Some(t) = tap.take() {
                        t.finish();
                    }
                    None
                }
                Err(e) => {
                    if let Some(t) = tap.take() {
                        t.finish();
                    }
                    Some((Err(std::io::Error::other(describe(&e))), None))
                }
            }
        });
        out.body(BodyExt::boxed_unsync(StreamBody::new(stream)))
            .unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY, "the gateway's answer could not be passed on"))
    }
}

/// `/s/<token>/ai/<kind><rest>` → (token, kind, rest), `rest` starting with
/// `/` and keeping the query. `None` for any other path.
pub fn split_route(path_and_query: &str) -> Option<(&str, &str, &str)> {
    let r = path_and_query.strip_prefix("/s/")?;
    let (token, r) = r.split_once('/')?;
    let r = r.strip_prefix(ROUTE)?.strip_prefix('/')?;
    let slash = r.find('/')?;
    let (kind, rest) = r.split_at(slash);
    if token.is_empty() || kind.is_empty() {
        return None;
    }
    Some((token, kind, rest))
}

/// Under one of the gateway's model paths, with no way to climb out of it.
fn path_allowed(d: &GatewayDef, rest: &str) -> bool {
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let lower = path.to_ascii_lowercase();
    if lower.contains("..") || lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") || path.contains('\\') || path.contains("//") {
        return false;
    }
    d.paths.iter().any(|p| path.starts_with(p))
}

/// Request headers passed on: not the agent's own key, cookies or the
/// connection's own headers. `accept-encoding` stays off so answers come
/// uncompressed and stream as they are written.
fn forwardable_request_header(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "x-api-key"
            | "api-key"
            | "cookie"
            | "host"
            | "content-length"
            | "accept-encoding"
            | "connection"
            | "keep-alive"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn forwardable_response_header(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "set-cookie"
            | "content-length"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "alt-svc"
            | "strict-transport-security"
    )
}

/// A request error, briefly. Its URL is the gateway's own, never with a key.
fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "could not connect".into()
    } else {
        e.to_string()
    }
}

/// An answer of the host's own, in the shape OpenAI- and Anthropic-style
/// clients both show (`error.message`).
pub fn error(status: StatusCode, message: &str) -> Response<Body> {
    let body = serde_json::json!({"error": {"message": format!("agenthost: {message}"), "type": "agenthost_error"}}).to_string();
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)).map_err(|e| match e {}).boxed_unsync())
        .unwrap()
}

/// OpenCode's host-written config with the gateways' providers added: base
/// URL through the session's MCP gateway address, a placeholder key.
/// `base` is `http://mcp.agenthost.internal/s/<token>`.
pub fn opencode_config(content: &str, base: &str, kinds: &[ModelGatewayKind]) -> String {
    let mut cfg: serde_json::Value = match serde_json::from_str(content) {
        Ok(v) => v,
        Err(_) => return content.to_string(),
    };
    let mut providers = serde_json::Map::new();
    for &k in kinds {
        if let Some((provider, path)) = def(k).opencode {
            providers.insert(
                provider.into(),
                serde_json::json!({"options": {"baseURL": format!("{base}/{ROUTE}/{}{path}", k.as_str()), "apiKey": PLACEHOLDER_KEY}}),
            );
        }
    }
    if providers.is_empty() {
        return content.to_string();
    }
    if let Some(o) = cfg.as_object_mut() {
        o.insert("provider".into(), serde_json::Value::Object(providers));
    }
    cfg.to_string()
}

// ---------------------------------------------------------------------------
// Passive telemetry tap for forwarded gateway streams
// ---------------------------------------------------------------------------

const MAX_MODELS_BODY: usize = 4 * 1024 * 1024;
const MAX_TAP_JSON_BODY: usize = 256 * 1024;
const MAX_TAP_LINE_BUF: usize = 256 * 1024;

enum StreamTap {
    Models(Vec<u8>),
    Usage(Box<UsageTap>),
}

impl StreamTap {
    fn observe(&mut self, chunk: &[u8]) {
        match self {
            StreamTap::Models(buf) => {
                if buf.len() + chunk.len() <= MAX_MODELS_BODY {
                    buf.extend_from_slice(chunk);
                }
            }
            StreamTap::Usage(u) => u.observe(chunk),
        }
    }

    fn finish(self) {
        match self {
            StreamTap::Models(buf) => parse_models_pricing(&buf),
            StreamTap::Usage(mut u) => u.flush(),
        }
    }
}

struct UsageTap {
    store: Arc<Store>,
    session_id: String,
    gateway: String,
    status: u16,
    ts: i64,
    started_at: Instant,
    ttft_ms: Option<u64>,
    is_sse: bool,
    model: Option<String>,
    input_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    thought_tokens: u64,
    cost_usd: Option<f64>,
    line_buf: Vec<u8>,
    json_buf: Vec<u8>,
    recorded: bool,
}

impl UsageTap {
    fn observe(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if self.ttft_ms.is_none() {
            self.ttft_ms = Some(self.started_at.elapsed().as_millis() as u64);
        }
        if self.is_sse {
            self.line_buf.extend_from_slice(chunk);
            while let Some(pos) = self.line_buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = self.line_buf.drain(..=pos).collect();
                if let Ok(line) = std::str::from_utf8(&line_bytes) {
                    self.inspect_sse_line(line.trim());
                }
            }
            if self.line_buf.len() > MAX_TAP_LINE_BUF {
                self.line_buf.clear();
            }
        } else if self.json_buf.len() + chunk.len() <= MAX_TAP_JSON_BODY {
            self.json_buf.extend_from_slice(chunk);
        }
    }

    fn inspect_sse_line(&mut self, line: &str) {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            return;
        };
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return;
        };
        self.absorb_json(&v);
    }

    fn absorb_json(&mut self, v: &Value) {
        if let Some(m) = v["model"]
            .as_str()
            .or_else(|| v["message"]["model"].as_str())
            .or_else(|| v["response"]["model"].as_str())
        {
            if !m.is_empty() {
                self.model = Some(m.to_string());
            }
        }

        // Exact cost from Vercel AI Gateway / OpenRouter style envelopes.
        if let Some(c) = extract_cost(v) {
            self.cost_usd = Some(c);
        }

        // Usage can sit at root, `message.usage` (Anthropic message_start),
        // `response.usage` (OpenAI Responses), or `delta.usage`.
        for candidate in [
            v.get("usage"),
            v.get("message").and_then(|m| m.get("usage")),
            v.get("response").and_then(|r| r.get("usage")),
        ]
        .into_iter()
        .flatten()
        {
            if !candidate.is_object() {
                continue;
            }
            if let Some(c) = extract_cost(candidate) {
                self.cost_usd = Some(c);
            }
            // Anthropic format: input_tokens is non-cached fresh input;
            // OpenAI format: prompt_tokens includes cached_tokens!
            if let Some(prompt_tok) = candidate["prompt_tokens"].as_u64() {
                let cached = candidate["prompt_tokens_details"]["cached_tokens"]
                    .as_u64()
                    .or_else(|| candidate["cached_tokens"].as_u64())
                    .unwrap_or(0);
                self.input_tokens = self.input_tokens.max(prompt_tok.saturating_sub(cached));
                self.cache_read_tokens = self.cache_read_tokens.max(cached);
            } else if let Some(in_tok) = candidate["input_tokens"].as_u64() {
                // Distinguish OpenAI Responses (`input_tokens_details.cached_tokens`)
                // from Anthropic (`cache_read_input_tokens` + `cache_creation_input_tokens`).
                if let Some(cached) = candidate["input_tokens_details"]["cached_tokens"].as_u64() {
                    self.input_tokens = self.input_tokens.max(in_tok.saturating_sub(cached));
                    self.cache_read_tokens = self.cache_read_tokens.max(cached);
                } else {
                    self.input_tokens = self.input_tokens.max(in_tok);
                }
            }
            if let Some(cr) = candidate["cache_read_input_tokens"]
                .as_u64()
                .or_else(|| candidate["cachedInputTokens"].as_u64())
                .or_else(|| candidate["cached_input_tokens"].as_u64())
            {
                self.cache_read_tokens = self.cache_read_tokens.max(cr);
            }
            if let Some(cw) = candidate["cache_creation_input_tokens"]
                .as_u64()
                .or_else(|| candidate["cacheWriteTokens"].as_u64())
                .or_else(|| candidate["cache_write_tokens"].as_u64())
            {
                self.cache_write_tokens = self.cache_write_tokens.max(cw);
            }
            if let Some(out_tok) = candidate["output_tokens"]
                .as_u64()
                .or_else(|| candidate["completion_tokens"].as_u64())
            {
                self.output_tokens = self.output_tokens.max(out_tok);
            }
            if let Some(r_tok) = candidate["completion_tokens_details"]["reasoning_tokens"]
                .as_u64()
                .or_else(|| candidate["output_tokens_details"]["reasoning_tokens"].as_u64())
                .or_else(|| candidate["reasoning_tokens"].as_u64())
                .or_else(|| candidate["reasoningTokens"].as_u64())
            {
                self.thought_tokens = self.thought_tokens.max(r_tok);
            }
        }
    }

    fn flush(&mut self) {
        if self.recorded {
            return;
        }
        self.recorded = true;
        if self.is_sse && !self.line_buf.is_empty() {
            let tail = std::mem::take(&mut self.line_buf);
            if let Ok(line) = std::str::from_utf8(&tail) {
                self.inspect_sse_line(line.trim());
            }
        } else if !self.is_sse && !self.json_buf.is_empty() {
            let body = std::mem::take(&mut self.json_buf);
            if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                self.absorb_json(&v);
            }
        }
        if !(200..300).contains(&self.status)
            && self.cost_usd.is_none()
            && self.input_tokens == 0
            && self.output_tokens == 0
        {
            return;
        }
        let duration_ms = self.started_at.elapsed().as_millis() as i64;
        let row = GatewayRequestRow {
            session_id: self.session_id.clone(),
            gateway: self.gateway.clone(),
            model: self.model.clone(),
            ts: self.ts,
            ttft_ms: self.ttft_ms.map(|v| v as i64),
            duration_ms,
            input_tokens: self.input_tokens.saturating_add(self.cache_write_tokens),
            cached_tokens: self.cache_read_tokens,
            output_tokens: self.output_tokens,
            reasoning_tokens: self.thought_tokens,
            cost_usd: self.cost_usd,
            cost_exact: self.cost_usd.is_some(),
        };
        if let Err(e) = self.store.gateway_request_insert(&row) {
            tracing::debug!("record gateway request telemetry: {e:#}");
        }
    }
}

impl Drop for UsageTap {
    fn drop(&mut self) {
        self.flush();
    }
}

fn extract_request_model(body: &[u8]) -> Option<String> {
    if body.is_empty() || body.len() > 2 * 1024 * 1024 {
        return None;
    }
    let v: Value = serde_json::from_slice(body).ok()?;
    v["model"].as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn header_cost_usd(headers: &reqwest::header::HeaderMap) -> Option<f64> {
    for name in ["x-vercel-ai-gateway-cost", "x-ai-gateway-cost", "x-cost"] {
        if let Some(v) = headers.get(name).and_then(|h| h.to_str().ok()) {
            if let Ok(c) = v.trim().parse::<f64>() {
                if c.is_finite() && c >= 0.0 {
                    return Some(c);
                }
            }
        }
    }
    None
}

fn parse_f64_any(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|c| c.is_finite() && *c >= 0.0)
}

fn extract_cost(v: &Value) -> Option<f64> {
    parse_f64_any(&v["cost"])
        .or_else(|| parse_f64_any(&v["usage"]["cost"]))
        .or_else(|| parse_f64_any(&v["providerMetadata"]["gateway"]["cost"]))
        .or_else(|| parse_f64_any(&v["gateway"]["cost"]))
}

/// Parse `/v1/models` responses (Vercel AI Gateway / OpenRouter shape) and cache
/// per-model pricing in `usage::pricing`.
fn parse_models_pricing(body: &[u8]) {
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return;
    };
    let Some(arr) = v["data"].as_array() else {
        return;
    };
    for m in arr {
        let Some(id) = m["id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let p = &m["pricing"];
        if !p.is_object() {
            continue;
        }
        // Gateway `/v1/models` typically reports USD per single token (string or number).
        let Some(input_tok) = parse_f64_any(&p["input"]).or_else(|| parse_f64_any(&p["prompt"])) else {
            continue;
        };
        let Some(output_tok) = parse_f64_any(&p["output"]).or_else(|| parse_f64_any(&p["completion"])) else {
            continue;
        };
        let to_per_m = |rate: f64| if rate < 0.01 { rate * 1_000_000.0 } else { rate };
        let input_per_m = to_per_m(input_tok);
        let output_per_m = to_per_m(output_tok);
        let cache_read_per_m = parse_f64_any(&p["input_cache_read"])
            .or_else(|| parse_f64_any(&p["cache_read"]))
            .map(to_per_m)
            .unwrap_or(input_per_m * 0.1);
        let cache_write_5m_per_m = parse_f64_any(&p["input_cache_write"])
            .or_else(|| parse_f64_any(&p["cache_write"]))
            .map(to_per_m)
            .unwrap_or(input_per_m * 1.25);
        let context_window = m["context_window"]
            .as_u64()
            .or_else(|| m["context_length"].as_u64())
            .unwrap_or(200_000);
        crate::usage::pricing::record_dynamic_pricing(
            id,
            crate::usage::pricing::ModelPricing {
                input_per_m,
                cache_read_per_m,
                cache_write_5m_per_m,
                cache_write_1h_per_m: cache_write_5m_per_m * 1.6,
                output_per_m,
                context_window,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert_eq!(split_route("/s/abc/ai/vercel/v1/messages"), Some(("abc", "vercel", "/v1/messages")));
        assert_eq!(split_route("/s/abc/ai/vercel/v1/models?x=1"), Some(("abc", "vercel", "/v1/models?x=1")));
        assert_eq!(split_route("/s/abc/mcp"), None);
        assert_eq!(split_route("/s/abc/ai/vercel"), None);
        assert_eq!(split_route("/s//ai/vercel/v1/x"), None);
        assert_eq!(split_route("/s/abc/aix/vercel/v1/x"), None);
    }

    #[test]
    fn only_the_model_apis() {
        let d = def(ModelGatewayKind::Vercel);
        for ok in ["/v1/messages", "/v1/chat/completions", "/v1/responses", "/v1/models", "/v4/ai/language-model", "/v1/models?a=b"] {
            assert!(path_allowed(&d, ok), "{ok}");
        }
        for bad in ["/", "/v2/x", "/v1", "/v1/../credits", "/v1/%2e%2e/x", "/v1/%2E%2E/x", "/v1//x", "/v1\\x", "/v1/a%2fb", "/v10/x"] {
            assert!(!path_allowed(&d, bad), "{bad}");
        }
    }

    #[test]
    fn the_agent_s_key_and_cookies_stay_behind() {
        for h in ["Authorization", "x-api-key", "Cookie", "Host", "Accept-Encoding", "Transfer-Encoding"] {
            assert!(!forwardable_request_header(h), "{h}");
        }
        for h in ["content-type", "anthropic-version", "anthropic-beta", "x-opencode-session", "accept"] {
            assert!(forwardable_request_header(h), "{h}");
        }
        assert!(!forwardable_response_header("Set-Cookie"));
        assert!(forwardable_response_header("content-type"));
    }

    #[test]
    fn keys() {
        assert_eq!(check_key("  vck_abc123  ").unwrap(), "vck_abc123");
        assert!(check_key("").is_err());
        assert!(check_key("a b").is_err());
        assert!(check_key("ab\ncd").is_err());
        assert!(check_key(&"x".repeat(MAX_KEY + 1)).is_err());
        assert_eq!(hint("vck_abcdef1234"), "…1234");
        assert_eq!(hint("ab"), "…ab");
    }

    #[test]
    fn opencode_gets_the_provider_with_a_placeholder_key() {
        let base = r#"{"autoupdate":false,"mcp":{}}"#;
        let out = opencode_config(base, "http://mcp.agenthost.internal/s/tok", &[ModelGatewayKind::Vercel]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["autoupdate"], false);
        assert_eq!(v["provider"]["vercel"]["options"]["baseURL"], "http://mcp.agenthost.internal/s/tok/ai/vercel/v1");
        assert_eq!(v["provider"]["vercel"]["options"]["apiKey"], PLACEHOLDER_KEY);
        assert_eq!(opencode_config(base, "http://x/s/t", &[]), base);
    }

    /// A gateway stand-in: records what it was sent and answers in two
    /// chunks, the second only after the test lets it go (so the first must
    /// arrive on its own: the answer streams).
    struct Upstream {
        url: String,
        seen: tokio::sync::mpsc::Receiver<(String, hyper::HeaderMap, Bytes)>,
        release: tokio::sync::mpsc::Sender<()>,
    }

    async fn upstream() -> Upstream {
        use tokio::sync::mpsc;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (seen_tx, seen) = mpsc::channel(8);
        let (release, release_rx) = mpsc::channel::<()>(8);
        let release_rx = Arc::new(tokio::sync::Mutex::new(release_rx));
        tokio::spawn(async move {
            while let Ok((stream, _)) = l.accept().await {
                let (seen_tx, release_rx) = (seen_tx.clone(), release_rx.clone());
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
                        let (seen_tx, release_rx) = (seen_tx.clone(), release_rx.clone());
                        async move {
                            let target = req.uri().path_and_query().unwrap().to_string();
                            let headers = req.headers().clone();
                            let body = req.into_body().collect().await.unwrap().to_bytes();
                            seen_tx.send((target, headers, body)).await.unwrap();
                            let chunks = futures_util::stream::unfold(0, move |n| {
                                let release_rx = release_rx.clone();
                                async move {
                                    match n {
                                        0 => Some((Ok::<_, std::io::Error>(Frame::data(Bytes::from("data: one\n\n"))), 1)),
                                        1 => {
                                            release_rx.lock().await.recv().await;
                                            Some((Ok(Frame::data(Bytes::from("data: two\n\n"))), 2))
                                        }
                                        _ => None,
                                    }
                                }
                            });
                            Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(201)
                                    .header("content-type", "text/event-stream")
                                    .header("set-cookie", "track=1")
                                    .body(StreamBody::new(chunks))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(stream), svc)
                        .await;
                });
            }
        });
        Upstream { url, seen, release }
    }

    fn gateways(dir: &std::path::Path, upstream: &str) -> Arc<ModelGateways> {
        let store = Arc::new(Store::open(&dir.join("db.sqlite")).unwrap());
        let secrets: Arc<dyn SecretStore> = Arc::new(crate::secrets::FileSecrets::new(dir.join("secrets")).unwrap());
        let mut g = Arc::try_unwrap(ModelGateways::new(store, secrets).unwrap()).ok().unwrap();
        g.upstream = Some(upstream.to_string());
        Arc::new(g)
    }

    fn request(path: &str) -> Request<Full<Bytes>> {
        Request::builder()
            .method("POST")
            .uri(format!("http://mcp.agenthost.internal/s/tok/ai/vercel{path}"))
            .header("authorization", format!("Bearer {PLACEHOLDER_KEY}"))
            .header("x-api-key", PLACEHOLDER_KEY)
            .header("cookie", "a=b")
            .header("accept-encoding", "gzip")
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(r#"{"model":"moonshotai/kimi-k2","stream":true}"#)))
            .unwrap()
    }

    #[tokio::test]
    async fn forwards_with_the_real_key_and_streams_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let mut up = upstream().await;
        let g = gateways(dir.path(), &up.url);
        let set = g.set(ModelGatewaySetParams { kind: ModelGatewayKind::Vercel, api_key: " vck_real_key_9876 ".into() }).unwrap();
        assert_eq!(set.key_hint, "…9876");
        assert_eq!(set.agents, vec![AgentKind::Opencode]);
        // The key is in the secret store, not the settings.
        assert!(!serde_json::to_string(&g.store.setting_get::<serde_json::Value>(SETTING).unwrap()).unwrap().contains("vck_real"));

        let resp = g.forward("ses_test", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/messages?beta=true", request("/v1/messages?beta=true")).await;
        let (target, headers, body) = up.seen.recv().await.unwrap();
        assert_eq!(target, "/v1/messages?beta=true");
        assert_eq!(headers["authorization"], "Bearer vck_real_key_9876");
        assert_eq!(headers.get_all("authorization").iter().count(), 1);
        for gone in ["x-api-key", "cookie", "accept-encoding"] {
            assert!(headers.get(gone).is_none(), "{gone} was passed on");
        }
        assert_eq!(headers["anthropic-version"], "2023-06-01");
        assert_eq!(body, Bytes::from(r#"{"model":"moonshotai/kimi-k2","stream":true}"#));

        assert_eq!(resp.status(), 201);
        assert_eq!(resp.headers()["content-type"], "text/event-stream");
        assert!(resp.headers().get("set-cookie").is_none());
        let mut body = resp.into_body();
        let first = tokio::time::timeout(Duration::from_secs(5), body.frame()).await.expect("the first chunk came before the answer ended").unwrap().unwrap();
        assert_eq!(first.into_data().unwrap(), Bytes::from("data: one\n\n"));
        up.release.send(()).await.unwrap();
        let rest = body.collect().await.unwrap().to_bytes();
        assert_eq!(rest, Bytes::from("data: two\n\n"));

        // A new host reads the key back from the secret store.
        drop(g);
        let g = gateways(dir.path(), &up.url);
        let _ = g.forward("ses_test", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/models", request("/v1/models")).await;
        let (_, headers, _) = up.seen.recv().await.unwrap();
        assert_eq!(headers["authorization"], "Bearer vck_real_key_9876");
        up.release.send(()).await.unwrap();
    }

    #[tokio::test]
    async fn refuses_what_it_should_not_forward() {
        let dir = tempfile::tempdir().unwrap();
        let mut up = upstream().await;
        let g = gateways(dir.path(), &up.url);
        // Not set up yet.
        let r = g.forward("ses_test", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/messages", request("/v1/messages")).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        g.set(ModelGatewaySetParams { kind: ModelGatewayKind::Vercel, api_key: "vck_k".into() }).unwrap();
        // An agent it doesn't serve.
        let r = g.forward("ses_test", AgentKind::Claude, ModelGatewayKind::Vercel, "/v1/messages", request("/v1/messages")).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        // Outside the model APIs.
        let r = g.forward("ses_test", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/../v2/keys", request("/v1/../v2/keys")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let body = r.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("agenthost:"));
        // Removed: refused again, and the key is gone.
        g.remove(ModelGatewayKind::Vercel).unwrap();
        assert!(g.remove(ModelGatewayKind::Vercel).is_err());
        assert!(g.secrets.get(&secret_name(ModelGatewayKind::Vercel)).unwrap().is_none());
        let r = g.forward("ses_test", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/messages", request("/v1/messages")).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert!(up.seen.try_recv().is_err(), "nothing reached the gateway");
    }

    #[test]
    fn a_gateway_makes_its_agents_ready_without_a_login() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateways(dir.path(), "http://127.0.0.1:9");
        let status = |agent| AgentStatus {
            sign_in: false,
            agent,
            display_name: String::new(),
            installed: true,
            version: None,
            logged_in: false,
            available: false,
            problem: Some("not logged in".into()),
            fix: Some("opencode auth login".into()),
            profile_id: None,
            profile_name: None,
            config_dir: None,
        };
        let mut s = status(AgentKind::Opencode);
        g.adjust_status(&mut s);
        assert!(!s.available, "no gateway yet");
        g.set(ModelGatewaySetParams { kind: ModelGatewayKind::Vercel, api_key: "vck_k".into() }).unwrap();
        g.adjust_status(&mut s);
        assert!(s.available && s.logged_in && s.problem.is_none() && s.fix.is_none());
        let mut c = status(AgentKind::Claude);
        g.adjust_status(&mut c);
        assert!(!c.available, "Vercel doesn't serve Claude Code here");
        let mut missing = status(AgentKind::Opencode);
        missing.installed = false;
        missing.problem = Some("OpenCode is not installed".into());
        g.adjust_status(&mut missing);
        assert!(!missing.available);
    }

    #[tokio::test]
    async fn captures_exact_sse_usage_cost_and_models_pricing() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((stream, _)) = l.accept().await {
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| async move {
                        let path = req.uri().path().to_string();
                        let _ = req.into_body().collect().await;
                        if path == "/v1/models" {
                            let body = r#"{"data":[{"id":"acme/super-fast-v1","context_window":131072,"pricing":{"input":"0.000002","output":"0.000008","input_cache_read":"0.0000002"}}]}"#;
                            return Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(200)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            );
                        }
                        let sse = concat!(
                            "data: {\"id\":\"chatcmpl-1\",\"model\":\"moonshotai/kimi-k2.5\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
                            "data: {\"id\":\"chatcmpl-1\",\"model\":\"moonshotai/kimi-k2.5\",\"usage\":{\"prompt_tokens\":10000,\"prompt_tokens_details\":{\"cached_tokens\":8000},\"completion_tokens\":500,\"completion_tokens_details\":{\"reasoning_tokens\":120},\"cost\":0.0142}}\n\n",
                            "data: [DONE]\n\n"
                        );
                        Ok(Response::builder()
                            .status(200)
                            .header("content-type", "text/event-stream")
                            .body(Full::new(Bytes::from(sse)))
                            .unwrap())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(stream), svc)
                        .await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let g = gateways(dir.path(), &url);
        g.set(ModelGatewaySetParams { kind: ModelGatewayKind::Vercel, api_key: "vck_live_1234".into() }).unwrap();

        // 1. Streamed SSE completion records exact usage, cost, and TTFT.
        let resp = g.forward("ses_gw_1", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/chat/completions", request("/v1/chat/completions")).await;
        assert_eq!(resp.status(), 200);
        let _ = resp.into_body().collect().await.unwrap();

        let rows = g.store.gateway_requests_for_session("ses_gw_1").unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.model.as_deref(), Some("moonshotai/kimi-k2.5"));
        assert_eq!(row.input_tokens, 2_000);
        assert_eq!(row.cached_tokens, 8_000);
        assert_eq!(row.output_tokens, 500);
        assert_eq!(row.reasoning_tokens, 120);
        assert!(row.cost_exact);
        assert!((row.cost_usd.unwrap() - 0.0142).abs() < 1e-6);
        assert!(row.ttft_ms.is_some());

        // 2. /v1/models populates dynamic pricing cache.
        let mreq = Request::builder()
            .method("GET")
            .uri("http://mcp.agenthost.internal/s/tok/ai/vercel/v1/models")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let mresp = g.forward("ses_gw_1", AgentKind::Opencode, ModelGatewayKind::Vercel, "/v1/models", mreq).await;
        assert_eq!(mresp.status(), 200);
        let _ = mresp.into_body().collect().await.unwrap();

        let p = crate::usage::pricing::pricing_for(Some("acme/super-fast-v1"), AgentKind::Opencode);
        assert!((p.input_per_m - 2.0).abs() < 1e-6);
        assert!((p.output_per_m - 8.0).abs() < 1e-6);
        assert_eq!(p.context_window, 131_072);
    }
}
