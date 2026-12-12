//! Provider quota and rolling usage limits (`usage.quotas`, protocol 32;
//! answered at once and filled in by `usage.quota_changed` from protocol 34).
//!
//! Fetches normalized short-term (e.g. 5-hour / daily) and weekly quota windows
//! across each logged-in agent account on the host, while keeping all provider
//! OAuth tokens strictly on the host:
//!
//! - **Claude Code**: queries `https://api.anthropic.com/api/oauth/usage` using
//!   the OAuth access token from `~/.claude/.credentials.json` (or macOS
//!   Keychain), with host-side caching to avoid upstream 429 rate limits.
//! - **Codex**: queries `https://chatgpt.com/backend-api/wham/usage` using
//!   `~/.codex/auth.json`, falling back to the latest `rate_limits` snapshot
//!   recorded in `~/.codex/sessions/**/*.jsonl`.
//! - **Antigravity / Gemini**: invokes `agy usage --json` with a bounded
//!   timeout and parses model-group quota buckets.
//! - **Cursor / OpenCode**: no individual quota API is available; returns
//!   host-recorded 24h and 7d token/spend activity (`QuotaSource::LocalUsage`).

use crate::agents::{spec_for, status_for};
use crate::ctx::Ctx;
use crate::usage::{parse_usage_breakdown, pricing};
use crate::util::now_ms;
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const WEEK_MS: i64 = 7 * DAY_MS;
/// Serve cached quota snapshots for up to 3 minutes on normal opens.
const CACHE_TTL_MS: i64 = 3 * 60 * 1000;
/// `agy usage` takes seconds to answer, so Antigravity's numbers are kept longer.
const SLOW_CACHE_TTL_MS: i64 = 10 * 60 * 1000;
/// Host-recorded token totals are added up at most this often.
const LOCAL_ACTIVITY_TTL_MS: i64 = 30 * 1000;
/// Even when the user pulls to refresh (`force: true`), enforce a 30s cooldown
/// so rapid pulls never trigger upstream 429 rate limits.
const FORCE_COOLDOWN_MS: i64 = 30 * 1000;
/// Timeout for HTTP requests to Anthropic / OpenAI usage endpoints.
const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
/// Timeout for `agy usage --json` subprocess calls.
const CLI_TIMEOUT: Duration = Duration::from_secs(12);
/// Max Codex rollout file bytes read when scanning for local `rate_limits`.
const MAX_ROLLOUT_BYTES: u64 = 8 * 1024 * 1024;
/// Inspect at most this many newest Codex rollout files.
const MAX_ROLLOUT_FILES: usize = 5;
/// Consider a local log snapshot stale after 1 hour.
const LOCAL_LOG_STALE_MS: i64 = 60 * 60 * 1000;

/// The provider refused the stored login (HTTP 401/403): `needs_sign_in`.
const CLAUDE_EXPIRED: &str = "Claude session expired — sign in again to refresh limits";
const CODEX_EXPIRED: &str = "Codex session expired — sign in again to refresh limits";

const DEFAULT_CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const DEFAULT_CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

/// Per-host in-memory cache for `usage.quotas`: one entry per login, so a
/// slow provider never holds back the others.
#[derive(Default)]
pub struct QuotaCache {
    state: Mutex<CacheState>,
    /// One HTTP client for every refresh, so connections are reused.
    client: OnceLock<reqwest::Client>,
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<String, CachedQuota>,
    /// Logins a background refresh is reading right now.
    in_flight: HashSet<String>,
    /// Host-recorded activity and when it was added up.
    local: Option<(i64, HashMap<String, LocalQuotaActivity>)>,
}

struct CachedQuota {
    /// When the provider was last asked (a failed try counts).
    checked_at: i64,
    quota: ProviderQuota,
}

impl QuotaCache {
    pub fn clear(&self) {
        if let Ok(mut g) = self.state.lock() {
            g.entries.clear();
            g.local = None;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn client(&self) -> Result<reqwest::Client, RpcError> {
        if let Some(c) = self.client.get() {
            return Ok(c.clone());
        }
        let c = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|e| RpcError::internal(format!("http client: {e}")))?;
        Ok(self.client.get_or_init(|| c).clone())
    }
}

/// One logged-in agent account to inspect.
struct LoginTarget {
    id: String,
    kind: AgentKind,
    display_name: String,
    profile: Option<AgentProfile>,
    spec: crate::agents::AgentSpec,
}

/// How long a login's numbers are served without asking the provider again.
fn ttl_ms(kind: AgentKind, force: bool) -> i64 {
    if force {
        FORCE_COOLDOWN_MS
    } else if kind == AgentKind::Antigravity {
        SLOW_CACHE_TTL_MS
    } else {
        CACHE_TTL_MS
    }
}

/// Providers with no quota API: their numbers are the host's own records.
fn is_local_only(kind: AgentKind) -> bool {
    matches!(kind, AgentKind::Cursor | AgentKind::Opencode | AgentKind::Fake)
}

/// What one login contributes to this call.
#[allow(clippy::large_enum_variant)]
enum Slot {
    Ready(ProviderQuota),
    /// Has to be read; the last numbers, if any, are shown meanwhile.
    Fetch(LoginTarget, Option<ProviderQuota>),
}

/// Fetch (or serve cached) quota windows across all logged-in providers.
///
/// A plain call waits for every provider. A `progressive` one (protocol 34)
/// answers at once with what is known, reads the rest in the background and
/// publishes each login as `usage.quota_changed` when its answer arrives.
pub async fn get(ctx: &Arc<Ctx>, params: &UsageQuotasParams) -> Result<UsageQuotasReport, RpcError> {
    let now = now_ms();
    let local_activity = local_activity(ctx, now);
    let targets = collect_logged_in_targets(ctx);
    let client = ctx.quota_cache.client()?;

    let mut oldest = now;
    let mut slots: Vec<Slot> = Vec::with_capacity(targets.len());
    {
        let st = ctx.quota_cache.lock();
        for target in targets {
            let local = local_activity.get(&target.id).cloned().unwrap_or_default();
            if is_local_only(target.kind) {
                slots.push(Slot::Ready(local_only_quota(target, local, now)));
                continue;
            }
            match st.entries.get(&target.id) {
                Some(e) if now.saturating_sub(e.checked_at) < ttl_ms(target.kind, params.force) => {
                    oldest = oldest.min(e.checked_at);
                    let mut q = e.quota.clone();
                    q.local = local;
                    slots.push(Slot::Ready(q));
                }
                e => slots.push(Slot::Fetch(target, e.map(|e| e.quota.clone()))),
            }
        }
    }

    let asked = slots.iter().any(|s| matches!(s, Slot::Fetch(..)));
    let providers: Vec<ProviderQuota> = if params.progressive {
        slots
            .into_iter()
            .map(|slot| match slot {
                Slot::Ready(q) => q,
                Slot::Fetch(target, prev) => {
                    let local = local_activity.get(&target.id).cloned().unwrap_or_default();
                    let mut shown = match &prev {
                        Some(old) => {
                            let mut q = old.clone();
                            q.local = local.clone();
                            q
                        }
                        None => placeholder(&target, local.clone()),
                    };
                    shown.refreshing = true;
                    spawn_refresh(ctx, client.clone(), target, prev, local, now);
                    shown
                }
            })
            .collect()
    } else {
        let futs = slots.into_iter().map(|slot| {
            let client = client.clone();
            let local_activity = &local_activity;
            async move {
                match slot {
                    Slot::Ready(q) => q,
                    Slot::Fetch(target, prev) => {
                        let id = target.id.clone();
                        let local = local_activity.get(&id).cloned().unwrap_or_default();
                        let q = fetch_provider(&client, &ctx.cfg, target, prev, local, now).await;
                        ctx.quota_cache.lock().entries.insert(
                            id,
                            CachedQuota {
                                checked_at: now,
                                quota: q.clone(),
                            },
                        );
                        q
                    }
                }
            }
        });
        futures::future::join_all(futs).await
    };

    Ok(UsageQuotasReport {
        providers,
        fetched_at: if asked { now } else { oldest },
        cached: !asked,
    })
}

/// Read one login in the background, keep the answer and tell every client.
/// A login that is already being read is left to the refresh that has it.
fn spawn_refresh(
    ctx: &Arc<Ctx>,
    client: reqwest::Client,
    target: LoginTarget,
    prev: Option<ProviderQuota>,
    local: LocalQuotaActivity,
    now: i64,
) {
    if !ctx.quota_cache.lock().in_flight.insert(target.id.clone()) {
        return;
    }
    /// Frees the login even if the refresh is dropped half way.
    struct InFlight(Arc<Ctx>, String);
    impl Drop for InFlight {
        fn drop(&mut self) {
            self.0.quota_cache.lock().in_flight.remove(&self.1);
        }
    }
    let guard = InFlight(ctx.clone(), target.id.clone());
    tokio::spawn(async move {
        let ctx = guard.0.clone();
        let q = fetch_provider(&client, &ctx.cfg, target, prev, local, now).await;
        ctx.quota_cache.lock().entries.insert(
            guard.1.clone(),
            CachedQuota {
                checked_at: now,
                quota: q.clone(),
            },
        );
        drop(guard);
        ctx.bus.publish(crate::bus::BusMsg::QuotaChanged(q));
    });
}

/// A login nothing is known about yet.
fn placeholder(target: &LoginTarget, local: LocalQuotaActivity) -> ProviderQuota {
    ProviderQuota {
        id: target.id.clone(),
        agent: target.kind,
        display_name: target.display_name.clone(),
        profile_id: target.profile.as_ref().map(|p| p.profile_id.clone()),
        profile_name: target.profile.as_ref().map(|p| p.name.clone()),
        plan: None,
        source: QuotaSource::Unavailable,
        stale: false,
        windows: vec![],
        credits: None,
        local,
        fetched_at: 0,
        error: None,
        refreshing: false,
        needs_sign_in: false,
    }
}

/// Cursor and OpenCode: what the host recorded, nothing to ask anyone.
fn local_only_quota(target: LoginTarget, local: LocalQuotaActivity, now: i64) -> ProviderQuota {
    let mut q = placeholder(&target, local);
    q.plan = (target.kind == AgentKind::Opencode).then(|| "API".to_string());
    q.source = QuotaSource::LocalUsage;
    q.fetched_at = now;
    q
}

/// Host-recorded activity per login, added up at most every 30 seconds.
fn local_activity(ctx: &Ctx, now: i64) -> HashMap<String, LocalQuotaActivity> {
    if let Some((at, map)) = &ctx.quota_cache.lock().local {
        if now.saturating_sub(*at) < LOCAL_ACTIVITY_TTL_MS {
            return map.clone();
        }
    }
    let map = compute_local_activity(ctx, now);
    ctx.quota_cache.lock().local = Some((now, map.clone()));
    map
}

fn collect_logged_in_targets(ctx: &Ctx) -> Vec<LoginTarget> {
    let profiles = ctx.store.profile_list().unwrap_or_default();
    let order = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Antigravity,
        AgentKind::Cursor,
        AgentKind::Opencode,
    ];
    let mut out = Vec::new();
    for kind in order {
        let default_st = status_for(kind, None, &ctx.cfg);
        if default_st.installed && default_st.logged_in {
            out.push(LoginTarget {
                id: kind.as_str().to_string(),
                kind,
                display_name: kind.display_name().to_string(),
                profile: None,
                spec: spec_for(kind, None, &ctx.cfg),
            });
        }
        for p in profiles.iter().filter(|p| p.agent == kind) {
            let st = status_for(kind, Some(p), &ctx.cfg);
            if st.installed && st.logged_in {
                out.push(LoginTarget {
                    id: p.profile_id.clone(),
                    kind,
                    display_name: kind.display_name().to_string(),
                    profile: Some(p.clone()),
                    spec: spec_for(kind, Some(p), &ctx.cfg),
                });
            }
        }
    }
    out
}

async fn fetch_provider(
    client: &reqwest::Client,
    cfg: &crate::config::HostConfig,
    target: LoginTarget,
    prev: Option<ProviderQuota>,
    local: LocalQuotaActivity,
    now: i64,
) -> ProviderQuota {
    let profile_id = target.profile.as_ref().map(|p| p.profile_id.clone());
    let profile_name = target.profile.as_ref().map(|p| p.name.clone());

    match target.kind {
        AgentKind::Claude => {
            let dir = target.spec.claude_config_dir(cfg);
            let is_default = target.profile.is_none();
            match fetch_claude_quota(client, &dir, is_default, now).await {
                Ok(mut q) => {
                    q.id = target.id;
                    q.display_name = target.display_name;
                    q.profile_id = profile_id;
                    q.profile_name = profile_name;
                    q.local = local;
                    q
                }
                Err(err) => fallback_on_error(target, prev, local, now, err),
            }
        }
        AgentKind::Codex => {
            let codex_home = target.spec.codex_home(cfg);
            match fetch_codex_quota(client, &codex_home, now).await {
                Ok(mut q) => {
                    q.id = target.id;
                    q.display_name = target.display_name;
                    q.profile_id = profile_id;
                    q.profile_name = profile_name;
                    q.local = local;
                    q
                }
                Err(err) => {
                    // Fall back to the latest local rollout log rate_limits before giving up.
                    if let Some(mut from_log) = read_codex_rollout_rate_limits(&codex_home, now) {
                        from_log.id = target.id;
                        from_log.display_name = target.display_name;
                        from_log.profile_id = profile_id;
                        from_log.profile_name = profile_name;
                        from_log.local = local;
                        from_log.error = Some(err);
                        from_log
                    } else {
                        fallback_on_error(target, prev, local, now, err)
                    }
                }
            }
        }
        AgentKind::Antigravity => {
            match fetch_antigravity_quota(&target.spec.program, now).await {
                Ok(mut q) => {
                    q.id = target.id;
                    q.display_name = target.display_name;
                    q.profile_id = profile_id;
                    q.profile_name = profile_name;
                    q.local = local;
                    q
                }
                Err(err) => fallback_on_error(target, prev, local, now, err),
            }
        }
        AgentKind::Cursor | AgentKind::Opencode | AgentKind::Fake => {
            local_only_quota(target, local, now)
        }
    }
}

/// If a live refresh fails and we have a previous snapshot with windows, keep
/// showing those numbers marked `stale: true` alongside the error message.
fn fallback_on_error(
    target: LoginTarget,
    prev: Option<ProviderQuota>,
    local: LocalQuotaActivity,
    now: i64,
    err: String,
) -> ProviderQuota {
    let needs_sign_in = err == CLAUDE_EXPIRED || err == CODEX_EXPIRED;
    if let Some(mut old) = prev {
        if !old.windows.is_empty() {
            old.stale = true;
            old.local = local;
            old.error = Some(err);
            old.needs_sign_in = needs_sign_in;
            return old;
        }
    }
    ProviderQuota {
        id: target.id,
        agent: target.kind,
        display_name: target.display_name,
        profile_id: target.profile.as_ref().map(|p| p.profile_id.clone()),
        profile_name: target.profile.as_ref().map(|p| p.name.clone()),
        plan: None,
        source: QuotaSource::Unavailable,
        stale: false,
        windows: vec![],
        credits: None,
        local,
        fetched_at: now,
        error: Some(err),
        refreshing: false,
        needs_sign_in,
    }
}

// ---------------------------------------------------------------------------
// Claude Code (`api.anthropic.com/api/oauth/usage`)
// ---------------------------------------------------------------------------

pub(crate) struct ClaudeCredentials {
    pub access_token: String,
    pub plan: Option<String>,
}

fn read_claude_credentials(config_dir: &Path, is_default: bool) -> Result<ClaudeCredentials, String> {
    let cred_path = config_dir.join(".credentials.json");
    if let Ok(raw) = std::fs::read_to_string(&cred_path) {
        if let Some(creds) = parse_claude_credentials_json(&raw) {
            return Ok(creds);
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(raw) = read_claude_keychain(config_dir, is_default) {
            if let Some(creds) = parse_claude_credentials_json(&raw) {
                return Ok(creds);
            }
        }
    }

    let _ = is_default;
    Err("No Claude OAuth credentials found — sign in with `claude auth login`".into())
}

#[cfg(target_os = "macos")]
fn read_claude_keychain(config_dir: &Path, is_default: bool) -> Option<String> {
    use sha2::{Digest, Sha256};

    let service = if is_default {
        "Claude Code-credentials".to_string()
    } else {
        let mut h = Sha256::new();
        h.update(config_dir.to_string_lossy().as_bytes());
        let digest = hex::encode(h.finalize());
        format!("Claude Code-credentials-{}", &digest[..8])
    };
    let user = std::env::var("USER").unwrap_or_default();
    for account in [user.as_str(), ""] {
        if let Ok(bytes) = security_framework::passwords::get_generic_password(&service, account) {
            if let Ok(s) = String::from_utf8(bytes) {
                if !s.trim().is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

pub(crate) fn parse_claude_credentials_json(raw: &str) -> Option<ClaudeCredentials> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let oauth = v
        .get("claudeAiOauth")
        .or_else(|| v.get("claude_ai_oauth"))
        .unwrap_or(&v);
    let access_token = oauth
        .get("accessToken")
        .or_else(|| oauth.get("access_token"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?
        .to_string();
    let plan = oauth
        .get("subscriptionType")
        .or_else(|| oauth.get("subscription_type"))
        .or_else(|| oauth.get("rateLimitTier"))
        .or_else(|| oauth.get("rate_limit_tier"))
        .and_then(Value::as_str)
        .and_then(format_claude_plan);
    Some(ClaudeCredentials { access_token, plan })
}

fn format_claude_plan(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("max_20x") || lower.contains("20x") {
        Some("Max 20x".into())
    } else if lower.contains("max_5x") || lower.contains("5x") {
        Some("Max 5x".into())
    } else if lower.contains("max") {
        Some("Max".into())
    } else if lower.contains("pro") {
        Some("Pro".into())
    } else if lower.contains("team") {
        Some("Team".into())
    } else if lower.contains("enterprise") {
        Some("Enterprise".into())
    } else if !raw.trim().is_empty() {
        Some(capitalize(raw.trim()))
    } else {
        None
    }
}

async fn fetch_claude_quota(
    client: &reqwest::Client,
    config_dir: &Path,
    is_default: bool,
    now: i64,
) -> Result<ProviderQuota, String> {
    let creds = read_claude_credentials(config_dir, is_default)?;
    let url = std::env::var("AGENTHOST_CLAUDE_USAGE_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_CLAUDE_USAGE_URL.to_string());

    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", creds.access_token))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "claude-code/2.1")
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Could not reach Anthropic usage API: {e}"))?;

    let status = resp.status();
    if status.as_u16() == 429 {
        return Err("Rate limited by Anthropic — try again in a few minutes".into());
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(CLAUDE_EXPIRED.into());
    }
    if !status.is_success() {
        return Err(format!("Anthropic usage API returned HTTP {}", status.as_u16()));
    }

    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid Claude usage response: {e}"))?;
    parse_claude_usage_response(&body, creds.plan, now)
}

pub(crate) fn parse_claude_usage_response(
    v: &Value,
    plan: Option<String>,
    now: i64,
) -> Result<ProviderQuota, String> {
    let mut windows = Vec::new();

    if let Some(w) = parse_claude_window(&v["five_hour"], "five_hour", "5-hour", None, Some(300)) {
        windows.push(w);
    }
    if let Some(w) =
        parse_claude_window(&v["seven_day"], "seven_day", "Weekly", None, Some(10_080))
    {
        windows.push(w);
    }
    if let Some(w) = parse_claude_window(
        &v["seven_day_sonnet"],
        "seven_day_sonnet",
        "Weekly",
        Some("Sonnet"),
        Some(10_080),
    ) {
        windows.push(w);
    }
    if let Some(w) = parse_claude_window(
        &v["seven_day_opus"],
        "seven_day_opus",
        "Weekly",
        Some("Opus"),
        Some(10_080),
    ) {
        windows.push(w);
    }

    // Pick up any additional `seven_day_*` model pools defensively.
    if let Some(obj) = v.as_object() {
        let mut extra_keys: Vec<&String> = obj
            .keys()
            .filter(|k| {
                k.starts_with("seven_day_")
                    && *k != "seven_day_sonnet"
                    && *k != "seven_day_opus"
                    && !k.contains("oauth_apps")
            })
            .collect();
        extra_keys.sort();
        for key in extra_keys {
            let group_raw = key.trim_start_matches("seven_day_");
            let group = prettify_identifier(group_raw);
            if let Some(w) = parse_claude_window(
                &obj[key],
                key,
                "Weekly",
                Some(&group),
                Some(10_080),
            ) {
                windows.push(w);
            }
        }
    }

    let credits = parse_claude_extra_usage(&v["extra_usage"]);

    if windows.is_empty() && credits.is_none() {
        return Err("Claude usage response contained no quota windows".into());
    }

    Ok(ProviderQuota {
        id: AgentKind::Claude.as_str().to_string(),
        agent: AgentKind::Claude,
        display_name: AgentKind::Claude.display_name().to_string(),
        profile_id: None,
        profile_name: None,
        plan,
        source: QuotaSource::Live,
        stale: false,
        windows,
        credits,
        local: LocalQuotaActivity::default(),
        fetched_at: now,
        error: None,
        refreshing: false,
        needs_sign_in: false,
    })
}

fn parse_claude_window(
    v: &Value,
    id: &str,
    label: &str,
    group: Option<&str>,
    window_minutes: Option<u32>,
) -> Option<QuotaWindow> {
    let obj = v.as_object()?;
    let used_pct = obj
        .get("utilization")
        .and_then(Value::as_f64)?
        .clamp(0.0, 100.0);
    let resets_at = obj.get("resets_at").and_then(parse_timestamp_ms);
    Some(QuotaWindow {
        id: id.to_string(),
        label: label.to_string(),
        group: group.map(str::to_string),
        window_minutes,
        used_pct,
        resets_at,
    })
}

fn parse_claude_extra_usage(v: &Value) -> Option<QuotaCredits> {
    let obj = v.as_object()?;
    let enabled = obj
        .get("is_enabled")
        .or_else(|| obj.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return None;
    }
    // Anthropic returns extra_usage amounts in minor currency units (cents).
    let used_usd = obj
        .get("used_credits")
        .and_then(Value::as_f64)
        .map(|c| c / 100.0);
    let limit_usd = obj
        .get("monthly_limit")
        .and_then(Value::as_f64)
        .map(|c| c / 100.0);
    let remaining_usd = match (used_usd, limit_usd) {
        (Some(u), Some(l)) => Some((l - u).max(0.0)),
        _ => None,
    };
    let used_pct = obj
        .get("utilization")
        .and_then(Value::as_f64)
        .map(|p| p.clamp(0.0, 100.0))
        .or_else(|| match (used_usd, limit_usd) {
            (Some(u), Some(l)) if l > 0.0 => Some((u * 100.0 / l).clamp(0.0, 100.0)),
            _ => None,
        });
    let resets_at = obj.get("resets_at").and_then(parse_timestamp_ms);
    Some(QuotaCredits {
        enabled,
        used_usd,
        limit_usd,
        remaining_usd,
        used_pct,
        resets_at,
    })
}

// ---------------------------------------------------------------------------
// Codex (`chatgpt.com/backend-api/wham/usage` + local rollout JSONL fallback)
// ---------------------------------------------------------------------------

struct CodexAuth {
    access_token: Option<String>,
    account_id: Option<String>,
    api_key_only: bool,
}

fn read_codex_auth(codex_home: &Path) -> Result<CodexAuth, String> {
    let path = codex_home.join("auth.json");
    let raw = std::fs::read_to_string(&path)
        .map_err(|_| "No Codex auth file found — sign in with `codex login`".to_string())?;
    let v: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Could not read Codex auth.json: {e}"))?;
    let tokens = v.get("tokens").unwrap_or(&v);
    let access_token = tokens
        .get("access_token")
        .or_else(|| tokens.get("accessToken"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let account_id = tokens
        .get("account_id")
        .or_else(|| tokens.get("chatgpt_account_id"))
        .or_else(|| v.get("account_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let has_api_key = v
        .get("OPENAI_API_KEY")
        .or_else(|| v.get("openai_api_key"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());

    Ok(CodexAuth {
        api_key_only: access_token.is_none() && has_api_key,
        access_token,
        account_id,
    })
}

async fn fetch_codex_quota(
    client: &reqwest::Client,
    codex_home: &Path,
    now: i64,
) -> Result<ProviderQuota, String> {
    let auth = read_codex_auth(codex_home)?;
    if auth.api_key_only {
        return Ok(ProviderQuota {
            id: AgentKind::Codex.as_str().to_string(),
            agent: AgentKind::Codex,
            display_name: AgentKind::Codex.display_name().to_string(),
            profile_id: None,
            profile_name: None,
            plan: Some("API".into()),
            source: QuotaSource::LocalUsage,
            stale: false,
            windows: vec![],
            credits: None,
            local: LocalQuotaActivity::default(),
            fetched_at: now,
            error: None,
            refreshing: false,
            needs_sign_in: false,
        });
    }
    let Some(token) = auth.access_token else {
        return Err("Codex login token missing — sign in with `codex login`".into());
    };

    let url = std::env::var("AGENTHOST_CODEX_USAGE_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_CODEX_USAGE_URL.to_string());

    let mut req = client
        .get(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .header("User-Agent", "codex-cli/0.1");
    if let Some(acct) = auth.account_id {
        req = req.header("ChatGPT-Account-Id", acct);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("Could not reach ChatGPT usage API: {e}"))?;

    let status = resp.status();
    if status.as_u16() == 429 {
        return Err("Rate limited by OpenAI — try again shortly".into());
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(CODEX_EXPIRED.into());
    }
    if !status.is_success() {
        return Err(format!("Codex usage API returned HTTP {}", status.as_u16()));
    }

    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid Codex usage response: {e}"))?;
    parse_codex_usage_response(&body, QuotaSource::Live, now)
}

pub(crate) fn parse_codex_usage_response(
    v: &Value,
    source: QuotaSource,
    now: i64,
) -> Result<ProviderQuota, String> {
    let plan = v
        .get("plan_type")
        .or_else(|| v.get("planType"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| capitalize(s.trim()));

    let mut windows = Vec::new();

    // `wham/usage` returns `rate_limit.{primary_window, secondary_window}`;
    // rollout JSONL returns `rate_limits.{primary, secondary}`.
    let rl = v
        .get("rate_limit")
        .or_else(|| v.get("rate_limits"))
        .unwrap_or(v);

    if let Some(w) = parse_codex_window(
        rl.get("primary_window").or_else(|| rl.get("primary")),
        "primary",
        None,
        now,
    ) {
        windows.push(w);
    }
    if let Some(w) = parse_codex_window(
        rl.get("secondary_window").or_else(|| rl.get("secondary")),
        "secondary",
        None,
        now,
    ) {
        windows.push(w);
    }

    if let Some(cr) = v.get("code_review_rate_limit") {
        if let Some(w) = parse_codex_window(
            cr.get("primary_window").or_else(|| cr.get("primary")),
            "code_review",
            Some("Code Review"),
            now,
        ) {
            windows.push(w);
        }
    }

    // Parse any `additional_rate_limits` array if present.
    if let Some(arr) = v.get("additional_rate_limits").and_then(Value::as_array) {
        for (i, item) in arr.iter().enumerate() {
            let group = item
                .get("limit_name")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .map(prettify_identifier);
            let sub = item.get("rate_limit").unwrap_or(item);
            if let Some(w) = parse_codex_window(
                sub.get("primary_window").or_else(|| sub.get("primary")),
                &format!("additional_{i}_primary"),
                group.as_deref(),
                now,
            ) {
                windows.push(w);
            }
            if let Some(w) = parse_codex_window(
                sub.get("secondary_window").or_else(|| sub.get("secondary")),
                &format!("additional_{i}_secondary"),
                group.as_deref(),
                now,
            ) {
                windows.push(w);
            }
        }
    }

    let credits = parse_codex_credits(&v["credits"]);

    if windows.is_empty() && credits.is_none() {
        return Err("Codex usage response contained no quota windows".into());
    }

    Ok(ProviderQuota {
        id: AgentKind::Codex.as_str().to_string(),
        agent: AgentKind::Codex,
        display_name: AgentKind::Codex.display_name().to_string(),
        profile_id: None,
        profile_name: None,
        plan,
        source,
        stale: false,
        windows,
        credits,
        local: LocalQuotaActivity::default(),
        fetched_at: now,
        error: None,
        refreshing: false,
        needs_sign_in: false,
    })
}

fn parse_codex_window(
    v: Option<&Value>,
    id: &str,
    group: Option<&str>,
    now: i64,
) -> Option<QuotaWindow> {
    let obj = v?.as_object()?;
    let used_pct = obj
        .get("used_percent")
        .or_else(|| obj.get("usedPercent"))
        .and_then(Value::as_f64)?
        .clamp(0.0, 100.0);

    let window_minutes = obj
        .get("window_minutes")
        .or_else(|| obj.get("windowMinutes"))
        .and_then(Value::as_u64)
        .map(|m| m as u32)
        .or_else(|| {
            obj.get("limit_window_seconds")
                .or_else(|| obj.get("limitWindowSeconds"))
                .and_then(Value::as_u64)
                .map(|s| (s / 60) as u32)
        });

    let resets_at = obj
        .get("reset_at")
        .or_else(|| obj.get("resets_at"))
        .or_else(|| obj.get("resetsAt"))
        .and_then(parse_timestamp_ms)
        .or_else(|| {
            obj.get("reset_after_seconds")
                .or_else(|| obj.get("resetAfterSeconds"))
                .and_then(Value::as_i64)
                .filter(|&s| s > 0)
                .map(|s| now + s * 1000)
        });

    let label = label_for_window_minutes(window_minutes, id);
    Some(QuotaWindow {
        id: id.to_string(),
        label,
        group: group.map(str::to_string),
        window_minutes,
        used_pct,
        resets_at,
    })
}

fn parse_codex_credits(v: &Value) -> Option<QuotaCredits> {
    let obj = v.as_object()?;
    let has_credits = obj
        .get("has_credits")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let unlimited = obj
        .get("unlimited")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let balance = obj.get("balance").and_then(|b| {
        b.as_f64()
            .or_else(|| b.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    });
    if !has_credits && !unlimited && balance.is_none() {
        return None;
    }
    Some(QuotaCredits {
        enabled: has_credits || unlimited,
        used_usd: None,
        limit_usd: None,
        remaining_usd: balance,
        used_pct: None,
        resets_at: None,
    })
}

/// Read the latest `rate_limits` snapshot written by Codex into its local
/// rollout JSONL files (`~/.codex/sessions/**/*.jsonl`).
pub(crate) fn read_codex_rollout_rate_limits(codex_home: &Path, now: i64) -> Option<ProviderQuota> {
    let sessions_dir = codex_home.join("sessions");
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    collect_jsonl_files(&sessions_dir, 4, &mut files);
    files.sort_by(|a, b| b.0.cmp(&a.0));

    let mut best: Option<(i64, Value)> = None;
    for (_, path) in files.into_iter().take(MAX_ROLLOUT_FILES) {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_ROLLOUT_BYTES {
            continue;
        }
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let reader = BufReader::new(file);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.contains("rate_limits") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let payload = v.get("payload").unwrap_or(&v);
            if payload["type"].as_str() != Some("token_count") {
                continue;
            }
            let Some(rl) = payload.get("rate_limits").filter(|r| r.is_object()) else {
                continue;
            };
            if rl.get("primary").is_none() && rl.get("secondary").is_none() {
                continue;
            }
            let ts = parse_timestamp_ms(&v["timestamp"]).unwrap_or(now);
            if best.as_ref().is_none_or(|(best_ts, _)| ts >= *best_ts) {
                best = Some((ts, rl.clone()));
            }
        }
        if best.is_some() {
            break;
        }
    }

    let (ts, rl) = best?;
    let mut q = parse_codex_usage_response(&rl, QuotaSource::LocalLog, ts).ok()?;
    q.stale = now.saturating_sub(ts) > LOCAL_LOG_STALE_MS;
    Some(q)
}

fn collect_jsonl_files(root: &Path, max_depth: usize, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file() {
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                out.push((mtime, path));
            }
        } else if path.is_dir() && max_depth > 0 {
            collect_jsonl_files(&path, max_depth - 1, out);
        }
    }
}

// ---------------------------------------------------------------------------
// Antigravity / Gemini (`agy usage --json`)
// ---------------------------------------------------------------------------

async fn fetch_antigravity_quota(program: &Path, now: i64) -> Result<ProviderQuota, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = tokio::time::timeout(CLI_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "Timed out running `agy usage --json`".to_string())?
        .map_err(|e| format!("Could not run `agy usage --json`: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        let msg = stderr
            .lines()
            .chain(stdout.lines())
            .find(|l| !l.trim().is_empty())
            .unwrap_or("`agy usage` failed");
        return Err(truncate_str(msg.trim(), 160));
    }

    let v: Value = parse_json_from_cli_output(&stdout)
        .ok_or_else(|| "Could not parse JSON from `agy usage --json`".to_string())?;
    parse_antigravity_usage_json(&v, now)
}

fn parse_json_from_cli_output(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    // If the CLI printed status lines before JSON, find the first `{`.
    if let Some(idx) = trimmed.find('{') {
        if let Ok(v) = serde_json::from_str::<Value>(&trimmed[idx..]) {
            return Some(v);
        }
    }
    None
}

pub(crate) fn parse_antigravity_usage_json(v: &Value, now: i64) -> Result<ProviderQuota, String> {
    // Check explicit error status in `{ "command": { "status": "ERROR", ... } }`.
    if let Some(status) = v["command"]["status"].as_str() {
        if status.eq_ignore_ascii_case("error") || status.eq_ignore_ascii_case("failed") {
            let msg = v["command"]["error"]
                .as_str()
                .or_else(|| v["command"]["message"].as_str())
                .unwrap_or("Antigravity quota lookup failed");
            return Err(truncate_str(msg, 160));
        }
    }

    let data = v
        .get("command")
        .and_then(|c| c.get("data"))
        .or_else(|| v.get("data"))
        .unwrap_or(v);

    let plan = data
        .get("plan")
        .or_else(|| data.get("tier"))
        .or_else(|| data.get("subscription_tier"))
        .or_else(|| data.get("subscriptionTier"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| prettify_identifier(s.trim()));

    let mut windows = Vec::new();

    if let Some(groups) = data.get("groups").and_then(Value::as_array) {
        for (gi, g) in groups.iter().enumerate() {
            let group_id = g
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("group");
            let group_label = g
                .get("description")
                .or_else(|| g.get("name"))
                .or_else(|| g.get("label"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(normalize_antigravity_group_name)
                .unwrap_or_else(|| prettify_identifier(group_id));

            if let Some(buckets) = g.get("buckets").and_then(Value::as_array) {
                for (bi, b) in buckets.iter().enumerate() {
                    if let Some(w) = parse_antigravity_bucket(
                        b,
                        &format!("{group_id}:{bi}"),
                        Some(&group_label),
                        gi,
                    ) {
                        windows.push(w);
                    }
                }
            }
        }
    } else if let Some(buckets) = data.get("buckets").and_then(Value::as_array) {
        for (bi, b) in buckets.iter().enumerate() {
            let group = b
                .get("model_id")
                .or_else(|| b.get("modelId"))
                .or_else(|| b.get("group"))
                .and_then(Value::as_str)
                .map(normalize_antigravity_group_name);
            if let Some(w) = parse_antigravity_bucket(b, &format!("bucket:{bi}"), group.as_deref(), 0) {
                windows.push(w);
            }
        }
    }

    if windows.is_empty() {
        return Err("No quota windows returned by `agy usage --json`".into());
    }

    Ok(ProviderQuota {
        id: AgentKind::Antigravity.as_str().to_string(),
        agent: AgentKind::Antigravity,
        display_name: AgentKind::Antigravity.display_name().to_string(),
        profile_id: None,
        profile_name: None,
        plan,
        source: QuotaSource::Live,
        stale: false,
        windows,
        credits: None,
        local: LocalQuotaActivity::default(),
        fetched_at: now,
        error: None,
        refreshing: false,
        needs_sign_in: false,
    })
}

fn parse_antigravity_bucket(
    b: &Value,
    fallback_id: &str,
    group: Option<&str>,
    _group_idx: usize,
) -> Option<QuotaWindow> {
    let obj = b.as_object()?;
    let used_pct = if let Some(p) = obj
        .get("used_percent")
        .or_else(|| obj.get("usedPercent"))
        .or_else(|| obj.get("utilization"))
        .and_then(Value::as_f64)
    {
        p.clamp(0.0, 100.0)
    } else if let Some(rem) = obj
        .get("remaining_fraction")
        .or_else(|| obj.get("remainingFraction"))
        .and_then(Value::as_f64)
    {
        ((1.0 - rem) * 100.0).clamp(0.0, 100.0)
    } else if let Some(used_f) = obj
        .get("used_fraction")
        .or_else(|| obj.get("usedFraction"))
        .and_then(Value::as_f64)
    {
        (used_f * 100.0).clamp(0.0, 100.0)
    } else {
        return None;
    };

    let bucket_id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_id);

    let window_str = obj
        .get("window")
        .or_else(|| obj.get("window_label"))
        .and_then(Value::as_str);

    let window_minutes = obj
        .get("window_minutes")
        .or_else(|| obj.get("windowMinutes"))
        .and_then(Value::as_u64)
        .map(|m| m as u32)
        .or_else(|| window_str.and_then(parse_duration_minutes))
        .or_else(|| parse_duration_minutes(bucket_id));

    let resets_at = obj
        .get("reset_time")
        .or_else(|| obj.get("resetTime"))
        .or_else(|| obj.get("resets_at"))
        .or_else(|| obj.get("resetsAt"))
        .and_then(parse_timestamp_ms);

    let label = label_for_window_minutes(window_minutes, bucket_id);
    let id = match group {
        Some(_) if !bucket_id.contains(':') => format!("{fallback_id}:{bucket_id}"),
        _ => bucket_id.to_string(),
    };

    Some(QuotaWindow {
        id,
        label,
        group: group.map(str::to_string),
        window_minutes,
        used_pct,
        resets_at,
    })
}

fn normalize_antigravity_group_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("gemini models") || trimmed.eq_ignore_ascii_case("gemini-models")
    {
        "Gemini".into()
    } else if trimmed.eq_ignore_ascii_case("claude and gpt models")
        || trimmed.eq_ignore_ascii_case("claude-gpt-models")
    {
        "Claude & GPT".into()
    } else {
        trimmed.to_string()
    }
}

// ---------------------------------------------------------------------------
// Host-recorded 24h & 7d local activity (all providers)
// ---------------------------------------------------------------------------

fn compute_local_activity(ctx: &Ctx, now: i64) -> HashMap<String, LocalQuotaActivity> {
    let day_since = now - DAY_MS;
    let week_since = now - WEEK_MS;

    let sessions = match ctx.store.session_list(None) {
        Ok(s) => s,
        Err(_) => return HashMap::new(),
    };
    let events = ctx.store.turn_end_events(week_since).unwrap_or_default();
    let gw_reqs = ctx
        .store
        .gateway_requests_since(Some(week_since))
        .unwrap_or_default();

    let session_map: HashMap<&str, &Session> = sessions
        .iter()
        .map(|s| (s.session_id.as_str(), s))
        .collect();

    let mut out: HashMap<String, LocalQuotaActivity> = HashMap::new();
    let mut sessions_with_gw: std::collections::HashSet<&str> = std::collections::HashSet::new();

    for g in &gw_reqs {
        if g.ts < week_since {
            continue;
        }
        let Some(&s) = session_map.get(g.session_id.as_str()) else {
            continue;
        };
        sessions_with_gw.insert(s.session_id.as_str());
        let key = s
            .profile_id
            .clone()
            .unwrap_or_else(|| s.agent.as_str().to_string());
        let entry = out.entry(key).or_default();
        let tb = TokenBreakdown {
            fresh_input: g.input_tokens,
            cache_read: g.cached_tokens,
            cache_write: 0,
            cache_write_5m: 0,
            cache_write_1h: 0,
            output: g.output_tokens,
            thought: g.reasoning_tokens,
        };
        let toks = tb.total();
        let cost = g.cost_usd.unwrap_or_else(|| {
            let rate = pricing::pricing_for(g.model.as_deref(), s.agent);
            pricing::compute_cost_and_savings(&tb, rate).0
        });
        entry.weekly_tokens = entry.weekly_tokens.saturating_add(toks);
        entry.weekly_cost_usd += cost;
        if g.ts >= day_since {
            entry.daily_tokens = entry.daily_tokens.saturating_add(toks);
            entry.daily_cost_usd += cost;
        }
        entry.billing = if g.cost_exact && g.cost_usd.is_some() {
            BillingKind::ApiExact
        } else if entry.billing != BillingKind::ApiExact {
            BillingKind::ApiCalc
        } else {
            BillingKind::ApiExact
        };
    }

    for ev in &events {
        if ev.ts < week_since || ev.kind != EventType::TurnEnd {
            continue;
        }
        let Some(&s) = session_map.get(ev.session_id.as_str()) else {
            continue;
        };
        if sessions_with_gw.contains(s.session_id.as_str()) {
            continue;
        }
        let tb = parse_usage_breakdown(&ev.payload["usage"]);
        if tb.is_empty() {
            continue;
        }
        let key = s
            .profile_id
            .clone()
            .unwrap_or_else(|| s.agent.as_str().to_string());
        let entry = out.entry(key).or_default();
        let model = ev.payload["model"].as_str().filter(|m| !m.is_empty());
        let cost = ev.payload["cost_usd"]
            .as_f64()
            .filter(|&c| c > 0.0)
            .unwrap_or_else(|| {
                let rate = pricing::pricing_for(model, s.agent);
                pricing::compute_cost_and_savings(&tb, rate).0
            });
        let toks = tb.total();
        entry.weekly_tokens = entry.weekly_tokens.saturating_add(toks);
        entry.weekly_cost_usd += cost;
        if ev.ts >= day_since {
            entry.daily_tokens = entry.daily_tokens.saturating_add(toks);
            entry.daily_cost_usd += cost;
        }
        if s.agent == AgentKind::Opencode && entry.billing == BillingKind::SubEquiv {
            entry.billing = BillingKind::ApiCalc;
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

fn parse_duration_minutes(raw: &str) -> Option<u32> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("weekly") || lower == "7d" || lower == "1w" || lower.contains("7-day") {
        return Some(10_080);
    }
    if lower.contains("daily") || lower == "24h" || lower == "1d" || lower.contains("24-hour") {
        return Some(1_440);
    }
    if lower.contains("5-hour") || lower.contains("5_hour") || lower == "5h" {
        return Some(300);
    }
    if lower.contains("3-hour") || lower.contains("3_hour") || lower == "3h" {
        return Some(180);
    }
    if let Some(num) = lower.strip_suffix('h').and_then(|s| s.parse::<u32>().ok()) {
        return Some(num.saturating_mul(60));
    }
    if let Some(num) = lower.strip_suffix('d').and_then(|s| s.parse::<u32>().ok()) {
        return Some(num.saturating_mul(1_440));
    }
    if let Some(num) = lower.strip_suffix('w').and_then(|s| s.parse::<u32>().ok()) {
        return Some(num.saturating_mul(10_080));
    }
    if let Some(num) = lower.strip_suffix('m').and_then(|s| s.parse::<u32>().ok()) {
        return Some(num);
    }
    None
}

fn label_for_window_minutes(minutes: Option<u32>, fallback_id: &str) -> String {
    match minutes {
        Some(m) if (9_900..=10_200).contains(&m) => "Weekly".into(),
        Some(m) if (1_380..=1_500).contains(&m) => "Daily".into(),
        Some(m) if m >= 2_880 && m % 1_440 == 0 => format!("{}-day", m / 1_440),
        Some(m) if m >= 60 && m % 60 == 0 => format!("{}-hour", m / 60),
        Some(m) if m > 0 => format!("{m}-min"),
        _ => {
            let lower = fallback_id.to_ascii_lowercase();
            if lower.contains("week") || lower.contains("secondary") {
                "Weekly".into()
            } else if lower.contains("day") || lower.contains("daily") {
                "Daily".into()
            } else if lower.contains("primary") || lower.contains("rolling") || lower.contains("session") {
                "Session".into()
            } else {
                prettify_identifier(fallback_id)
            }
        }
    }
}

/// Parse an RFC3339 timestamp string (with optional fractional seconds and UTC
/// offset) or a Unix timestamp (seconds or milliseconds) into epoch ms.
/// Returns `None` for uninitialized timestamps near epoch zero (`<= 1970-01-02`).
pub(crate) fn parse_timestamp_ms(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        let ms = if n < 10_000_000_000 { n * 1000 } else { n };
        return (ms > DAY_MS).then_some(ms);
    }
    if let Some(f) = v.as_f64() {
        if !f.is_finite() {
            return None;
        }
        let ms = if f < 10_000_000_000.0 {
            (f * 1000.0) as i64
        } else {
            f as i64
        };
        return (ms > DAY_MS).then_some(ms);
    }
    let s = v.as_str()?.trim();
    if s.len() < 19 || &s[4..5] != "-" || &s[7..8] != "-" {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;

    // Optional fractional seconds and timezone offset (`Z`, `+HH:MM`, `-HH:MM`).
    let rest = &s[19..];
    let tz_start = rest.find(['Z', 'z', '+', '-']);
    let tz_offset_sec: i64 = match tz_start {
        Some(idx) => {
            let tz = &rest[idx..];
            if tz.starts_with('Z') || tz.starts_with('z') {
                0
            } else if tz.len() >= 6 && &tz[3..4] == ":" {
                let sign = if tz.starts_with('-') { -1 } else { 1 };
                let zh: i64 = tz[1..3].parse().ok()?;
                let zm: i64 = tz[4..6].parse().ok()?;
                sign * (zh * 3600 + zm * 60)
            } else {
                0
            }
        }
        None => 0,
    };

    let days = days_from_civil(year, month, day);
    let utc_sec = days * 86_400 + hour * 3600 + min * 60 + sec - tz_offset_sec;
    let ms = utc_sec * 1000;
    (ms > DAY_MS).then_some(ms)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn prettify_identifier(s: &str) -> String {
    s.split(['_', '-'])
        .filter(|p| !p.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "ai" => "AI".into(),
            "api" => "API".into(),
            "gpt" => "GPT".into(),
            _ => capitalize(part),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_claude_usage_windows_and_extra_usage() {
        let payload = serde_json::json!({
            "five_hour": {
                "utilization": 37.5,
                "resets_at": "2026-12-09T23:59:59.500000+00:00"
            },
            "seven_day": {
                "utilization": 62.0,
                "resets_at": "2026-12-14T00:00:00Z"
            },
            "seven_day_sonnet": {
                "utilization": 12.0,
                "resets_at": "2026-12-14T00:00:00Z"
            },
            "seven_day_opus": null,
            "extra_usage": {
                "is_enabled": true,
                "monthly_limit": 5000,
                "used_credits": 1250,
                "utilization": 25.0
            }
        });

        let q = parse_claude_usage_response(&payload, Some("Max".into()), 1_700_000_000_000).unwrap();
        assert_eq!(q.agent, AgentKind::Claude);
        assert_eq!(q.plan.as_deref(), Some("Max"));
        assert_eq!(q.source, QuotaSource::Live);
        assert_eq!(q.windows.len(), 3);
        assert_eq!(q.windows[0].label, "5-hour");
        assert_eq!(q.windows[0].used_pct, 37.5);
        assert_eq!(q.windows[0].window_minutes, Some(300));
        assert!(q.windows[0].resets_at.is_some());
        assert_eq!(q.windows[1].label, "Weekly");
        assert_eq!(q.windows[1].used_pct, 62.0);
        assert_eq!(q.windows[2].group.as_deref(), Some("Sonnet"));
        assert_eq!(q.windows[2].used_pct, 12.0);

        let credits = q.credits.unwrap();
        assert!(credits.enabled);
        assert_eq!(credits.used_usd, Some(12.5));
        assert_eq!(credits.limit_usd, Some(50.0));
        assert_eq!(credits.remaining_usd, Some(37.5));
        assert_eq!(credits.used_pct, Some(25.0));
    }

    #[test]
    fn parses_codex_wham_usage_response() {
        let now = 1_790_000_000_000i64;
        let payload = serde_json::json!({
            "plan_type": "pro",
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": {
                    "used_percent": 18,
                    "limit_window_seconds": 18000,
                    "reset_after_seconds": 7200,
                    "reset_at": 1790007200
                },
                "secondary_window": {
                    "used_percent": 44.5,
                    "limit_window_seconds": 604800,
                    "reset_after_seconds": 300000,
                    "reset_at": 1790300000
                }
            },
            "credits": {
                "has_credits": true,
                "unlimited": false,
                "balance": "19.50"
            }
        });

        let q = parse_codex_usage_response(&payload, QuotaSource::Live, now).unwrap();
        assert_eq!(q.plan.as_deref(), Some("Pro"));
        assert_eq!(q.windows.len(), 2);
        assert_eq!(q.windows[0].label, "5-hour");
        assert_eq!(q.windows[0].used_pct, 18.0);
        assert_eq!(q.windows[0].resets_at, Some(1_790_007_200_000));
        assert_eq!(q.windows[1].label, "Weekly");
        assert_eq!(q.windows[1].used_pct, 44.5);
        assert_eq!(q.credits.unwrap().remaining_usd, Some(19.5));
    }

    #[test]
    fn reads_codex_rollout_rate_limits_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let sess = dir.path().join("sessions/2026/12/09");
        std::fs::create_dir_all(&sess).unwrap();
        let path = sess.join("rollout-2026-12-09-abc.jsonl");
        let mut f = File::create(&path).unwrap();
        writeln!(
            f,
            r#"{{"timestamp":"2026-12-09T20:00:00Z","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"plan_type":"plus","primary":{{"used_percent":81.0,"window_minutes":300,"resets_at":1796853600}},"secondary":{{"used_percent":24.0,"window_minutes":10080,"resets_at":1797200000}}}}}}}}"#
        )
        .unwrap();

        let now = parse_timestamp_ms(&Value::String("2026-12-09T20:15:00Z".into())).unwrap();
        let q = read_codex_rollout_rate_limits(dir.path(), now).unwrap();
        assert_eq!(q.source, QuotaSource::LocalLog);
        assert!(!q.stale);
        assert_eq!(q.plan.as_deref(), Some("Plus"));
        assert_eq!(q.windows.len(), 2);
        assert_eq!(q.windows[0].label, "5-hour");
        assert_eq!(q.windows[0].used_pct, 81.0);
        assert_eq!(q.windows[1].label, "Weekly");
        assert_eq!(q.windows[1].used_pct, 24.0);
    }

    #[test]
    fn parses_antigravity_agy_usage_json() {
        let payload = serde_json::json!({
            "command": {
                "status": "SUCCESS",
                "data": {
                    "groups": [
                        {
                            "id": "gemini-models",
                            "description": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "5-hour-window",
                                    "window": "5h",
                                    "remaining_fraction": 0.72,
                                    "reset_time": "2026-12-09T23:30:00Z"
                                },
                                {
                                    "id": "weekly-limit",
                                    "window": "7d",
                                    "remaining_fraction": 0.40,
                                    "reset_time": "2026-12-14T00:00:00Z"
                                }
                            ]
                        },
                        {
                            "id": "claude-gpt-models",
                            "description": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "rolling-window",
                                    "window": "5h",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        });

        let q = parse_antigravity_usage_json(&payload, 1_796_840_000_000).unwrap();
        assert_eq!(q.agent, AgentKind::Antigravity);
        assert_eq!(q.source, QuotaSource::Live);
        assert_eq!(q.windows.len(), 3);
        assert_eq!(q.windows[0].group.as_deref(), Some("Gemini"));
        assert_eq!(q.windows[0].label, "5-hour");
        assert!((q.windows[0].used_pct - 28.0).abs() < 0.01);
        assert!(q.windows[0].resets_at.is_some());
        assert_eq!(q.windows[1].label, "Weekly");
        assert!((q.windows[1].used_pct - 60.0).abs() < 0.01);
        assert_eq!(q.windows[2].group.as_deref(), Some("Claude & GPT"));
        assert_eq!(q.windows[2].used_pct, 0.0);
        // Uninitialized 1970 reset timestamp must be omitted.
        assert_eq!(q.windows[2].resets_at, None);
    }

    #[test]
    fn parses_timestamps_with_offsets_and_ignores_epoch_zero() {
        assert_eq!(parse_timestamp_ms(&Value::String("1970-01-01T00:00:00Z".into())), None);
        assert_eq!(parse_timestamp_ms(&Value::from(0)), None);
        let utc = parse_timestamp_ms(&Value::String("2026-12-09T12:00:00Z".into())).unwrap();
        let plus2 = parse_timestamp_ms(&Value::String("2026-12-09T14:00:00+02:00".into())).unwrap();
        let minus5 = parse_timestamp_ms(&Value::String("2026-12-09T07:00:00.123-05:00".into())).unwrap();
        assert_eq!(utc, plus2);
        assert_eq!(utc, minus5);
    }
}
