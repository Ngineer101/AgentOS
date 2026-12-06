//! Background workspace memory consolidation.
//!
//! Substantive ended sessions accumulate per workspace in
//! `memory_pending_sessions`. Once a workspace reaches
//! [`CONSOLIDATE_THRESHOLD`] pending sessions (and `auto_consolidate` is on),
//! or whenever the user triggers **Consolidate now**, the host runs a single
//! standalone consolidation pass using the workspace's default agent in a
//! read-only sandbox.
//!
//! The consolidator sees the current `brief` and all topic pages, condensed
//! transcripts of the pending sessions, and read-only access to the workspace
//! repository so it can verify what is already obvious from the code and prune
//! stale notes. Its output is validated, applied atomically, and recorded as a
//! reversible [`MemoryRevision`].

use crate::acp::{self, AcpConn, Incoming};
use crate::agents::{self, AgentSpec};
use crate::ctx::Ctx;
use crate::memories;
use crate::proxy::{EgressProxy, ProxyHooks};
use crate::sandbox;
use crate::store::MemoryPageOp;
use crate::util::{new_id, now_ms};
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::*;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Prompt prefix (also recognized by `fake-agent` in integration tests).
pub const ASK_PREFIX: &str = "Consolidate workspace memory from these recent sessions.";

/// Time limit for a full consolidation run.
const CONSOLIDATE_TIMEOUT: Duration = Duration::from_secs(240);
/// Budget per session transcript included in a consolidation prompt.
const PER_SESSION_HEAD: usize = 3_000;
const PER_SESSION_TAIL: usize = 5_000;
/// Total character budget across all session transcripts in one batch.
const TOTAL_TRANSCRIPTS_CAP: usize = 40_000;
/// Longest single message line in a condensed transcript.
const ITEM_CAP: usize = 1_500;
/// Maximum sessions processed in a single consolidation batch.
const MAX_BATCH_SESSIONS: usize = 15;

/// Tracks which workspaces currently have a consolidation run in flight.
#[derive(Default)]
pub struct Consolidator {
    running: Mutex<HashSet<String>>,
}

impl Consolidator {
    pub fn running(&self, workspace_id: &str) -> bool {
        self.running.lock().unwrap().contains(workspace_id)
    }

    fn try_acquire(&self, workspace_id: &str) -> Option<RunGuard<'_>> {
        let mut set = self.running.lock().unwrap();
        if set.contains(workspace_id) {
            return None;
        }
        set.insert(workspace_id.to_string());
        Some(RunGuard { set: &self.running, workspace_id: workspace_id.to_string() })
    }
}

struct RunGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    workspace_id: String,
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        self.set.lock().unwrap().remove(&self.workspace_id);
    }
}

/// Whether an ended session did enough substantive work to count toward the
/// next consolidation batch.
pub fn worth_consolidating(events: &[Event], automation: bool) -> bool {
    let prompts = events.iter().filter(|e| e.kind == EventType::Prompt).count();
    if automation {
        let failed = events
            .iter()
            .filter(|e| e.kind == EventType::ToolResult && e.payload["status"] == "failed")
            .count();
        return failed >= 1 || prompts >= 2;
    }
    let tools = events.iter().filter(|e| e.kind == EventType::ToolCall).count();
    prompts >= 2 || (prompts == 1 && tools >= 5)
}

/// Called when a session finishes cleanly (`Exit::Ended`). Records it if
/// substantive, notifies clients, and spawns auto-consolidation once the
/// workspace reaches [`CONSOLIDATE_THRESHOLD`].
pub fn on_session_ended(ctx: &Arc<Ctx>, session: &Session, events: &[Event]) {
    if ctx.is_stopping() {
        return;
    }
    let Ok(Some(ws)) = ctx.store.workspace_get(&session.workspace_id) else {
        return;
    };
    if !ws.memory.enabled {
        return;
    }
    let automation = session.automation_id.is_some();
    if !worth_consolidating(events, automation) {
        return;
    }
    if let Err(e) = ctx.store.memory_pending_add(&session.session_id, &ws.workspace_id, now_ms()) {
        tracing::warn!(session = %session.session_id, "record pending memory session: {e:#}");
        return;
    }
    memories::publish(ctx, &ws.workspace_id, None);
    if !ws.memory.auto_consolidate {
        return;
    }
    let pending = ctx.store.memory_pending_count(&ws.workspace_id).unwrap_or(0);
    if pending >= CONSOLIDATE_THRESHOLD {
        if let Err(e) = trigger(ctx, &ws, false) {
            tracing::info!(workspace = %ws.workspace_id, "auto-consolidation skipped: {}", e.message);
        }
    }
}

/// Trigger a background consolidation run for `ws`. When `manual` is false,
/// returns `started: false` quietly if a run is already in progress.
pub fn trigger(ctx: &Arc<Ctx>, ws: &Workspace, manual: bool) -> Result<MemoryConsolidateResult, RpcError> {
    let pending_sessions = ctx
        .store
        .memory_pending_count(&ws.workspace_id)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    if ctx.memory_consolidator.running(&ws.workspace_id) {
        return Ok(MemoryConsolidateResult { started: false, pending_sessions });
    }
    let (agent_kind, profile_id) = pick_agent(ctx, ws).ok_or_else(|| {
        RpcError::invalid_params("no installed and signed-in agent is available to consolidate memory")
    })?;
    if manual {
        // Make sure there is something to do: either pending sessions, existing pages, or legacy memories.
        let has_pages = !ctx.store.memory_page_list(&ws.workspace_id).unwrap_or_default().is_empty();
        let has_legacy = !ctx.store.memory_legacy_live(&ws.workspace_id).unwrap_or_default().is_empty();
        if pending_sessions == 0 && !has_pages && !has_legacy {
            return Ok(MemoryConsolidateResult { started: false, pending_sessions: 0 });
        }
    }
    let ctx = ctx.clone();
    let ws = ws.clone();
    tokio::spawn(async move {
        run_workspace(ctx, ws, agent_kind, profile_id).await;
    });
    Ok(MemoryConsolidateResult { started: true, pending_sessions })
}

/// Pick which agent should run consolidation for a workspace:
/// 1. The workspace's `default_agent` (and its `default_profile_id`), if installed & logged in.
/// 2. The agent of the most recent pending session.
/// 3. The first installed & logged-in agent on the host.
fn pick_agent(ctx: &Ctx, ws: &Workspace) -> Option<(AgentKind, Option<String>)> {
    let usable = |kind: AgentKind, profile_id: Option<&str>| -> bool {
        if kind == AgentKind::Fake {
            return ctx.cfg.enable_fake_agent;
        }
        let profile = profile_id.and_then(|id| ctx.store.profile_get(id).ok().flatten());
        let mut st = agents::status_for(kind, profile.as_ref(), &ctx.cfg);
        ctx.models.adjust_status(&mut st);
        st.installed && st.logged_in
    };

    if let Some(kind) = ws.default_agent {
        if usable(kind, ws.default_profile_id.as_deref()) {
            return Some((kind, ws.default_profile_id.clone()));
        }
    }
    if let Ok(pending) = ctx.store.memory_pending_list(&ws.workspace_id) {
        for sid in pending.iter().rev() {
            if let Ok(Some(s)) = ctx.store.session_get(sid) {
                if usable(s.agent, s.profile_id.as_deref()) {
                    return Some((s.agent, s.profile_id));
                }
            }
        }
    }
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Opencode, AgentKind::Antigravity] {
        if usable(kind, None) {
            return Some((kind, None));
        }
    }
    if ctx.cfg.enable_fake_agent {
        return Some((AgentKind::Fake, None));
    }
    None
}

async fn run_workspace(ctx: Arc<Ctx>, ws: Workspace, agent_kind: AgentKind, profile_id: Option<String>) {
    let Some(_guard) = ctx.memory_consolidator.try_acquire(&ws.workspace_id) else {
        return;
    };
    memories::publish(&ctx, &ws.workspace_id, None);
    let result = execute(&ctx, &ws, agent_kind, profile_id.as_deref()).await;
    match result {
        Ok(rev_id) => {
            let _ = ctx.store.memory_state_set(&ws.workspace_id, Some(now_ms()), None);
            drop(_guard);
            memories::publish(&ctx, &ws.workspace_id, rev_id);
        }
        Err(e) => {
            let msg = format!("{e:#}");
            tracing::warn!(workspace = %ws.workspace_id, "memory consolidation failed: {msg}");
            let _ = ctx.store.memory_state_set(&ws.workspace_id, None, Some(&msg));
            drop(_guard);
            memories::publish(&ctx, &ws.workspace_id, None);
        }
    }
}

async fn execute(
    ctx: &Arc<Ctx>,
    ws: &Workspace,
    agent_kind: AgentKind,
    profile_id: Option<&str>,
) -> Result<Option<String>> {
    let pending_all = ctx.store.memory_pending_list(&ws.workspace_id)?;
    let batch: Vec<String> = pending_all.into_iter().take(MAX_BATCH_SESSIONS).collect();
    let pages = ctx.store.memory_page_list(&ws.workspace_id)?;
    let legacy = if pages.is_empty() {
        ctx.store.memory_legacy_live(&ws.workspace_id).unwrap_or_default()
    } else {
        vec![]
    };

    let mut transcripts: Vec<(String, String, String)> = vec![];
    let mut used_chars = 0usize;
    for sid in &batch {
        if used_chars >= TOTAL_TRANSCRIPTS_CAP {
            break;
        }
        let title = ctx
            .store
            .session_get(sid)
            .ok()
            .flatten()
            .and_then(|s| s.title)
            .unwrap_or_else(|| sid.clone());
        let events = ctx.store.events_after(sid, 0, 50_000).unwrap_or_default();
        let t = session_transcript(&events);
        if t.is_empty() {
            continue;
        }
        used_chars += t.chars().count();
        transcripts.push((sid.clone(), title, t));
    }

    let prompt = build_prompt(&pages, &transcripts, &legacy);
    let answer = run_agent(ctx, ws, agent_kind, profile_id, &prompt).await?;
    let plan = parse_plan(&answer)?;

    let existing_slugs: HashSet<String> = pages.iter().map(|p| p.slug.clone()).collect();
    let ops = validate_plan(&plan, &existing_slugs);

    let rev_id = if ops.is_empty() {
        None
    } else {
        let summary = if plan.summary.trim().is_empty() {
            if batch.is_empty() {
                "Consolidated workspace memory".into()
            } else {
                format!("Consolidated {} session{}", batch.len(), if batch.len() == 1 { "" } else { "s" })
            }
        } else {
            cut(&plan.summary, 200)
        };
        let (_, rev) = ctx
            .store
            .memory_apply(
                &ws.workspace_id,
                MemoryActor::Consolidation,
                Some(agent_kind.as_str()),
                &summary,
                &batch,
                &ops,
                None,
            )
            .map_err(|e| anyhow!("{e:?}"))?;
        rev.map(|r| r.revision_id)
    };

    if !batch.is_empty() {
        ctx.store.memory_pending_clear(&batch)?;
    }
    tracing::info!(
        workspace = %ws.workspace_id,
        sessions = batch.len(),
        ops = ops.len(),
        revision = ?rev_id,
        "memory consolidation done"
    );
    Ok(rev_id)
}

// ---------------------------------------------------------------------------
// Transcript condensing, prompt, and answer parsing
// ---------------------------------------------------------------------------

fn cut(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Condensed transcript of one session: user prompts, agent messages, top-level
/// tool names, failed tool results (up to 300 chars), and `agenthost__memory_*`
/// calls. Thoughts and raw non-error tool outputs are omitted to prevent bloat
/// and prompt injection from external content.
pub fn session_transcript(events: &[Event]) -> String {
    let mut lines: Vec<String> = vec![];
    for e in events {
        let p = &e.payload;
        match e.kind {
            EventType::Prompt => {
                let t = p["text"].as_str().unwrap_or_default();
                if !t.trim().is_empty() {
                    lines.push(format!("USER: {}", cut(t, ITEM_CAP)));
                }
            }
            EventType::AgentMessage => {
                let t = p["text"].as_str().unwrap_or_default();
                if !t.trim().is_empty() {
                    lines.push(format!("AGENT: {}", cut(t, ITEM_CAP)));
                }
            }
            EventType::ToolCall => {
                let exposed = p["exposed_name"].as_str().unwrap_or_default();
                let name = p["name"].as_str().unwrap_or_default();
                if exposed.starts_with("agenthost__memory_") {
                    lines.push(format!("TOOL {exposed}: {}", cut(&p["arguments"].to_string(), ITEM_CAP)));
                } else if p["parent_tool_call_id"].is_null() {
                    lines.push(format!("TOOL: {}", cut(name, 160)));
                }
            }
            EventType::ToolResult if p["status"] == "failed" => {
                let out = p["output"].as_str().unwrap_or_default();
                lines.push(format!("  FAILED: {}", cut(out, 300)));
            }
            _ => {}
        }
    }
    let all = lines.join("\n");
    let n = all.chars().count();
    if n <= PER_SESSION_HEAD + PER_SESSION_TAIL {
        return all;
    }
    let head: String = all.chars().take(PER_SESSION_HEAD).collect();
    let tail: String = all.chars().skip(n - PER_SESSION_TAIL).collect();
    format!("{head}\n[… {} characters left out …]\n{tail}", n - PER_SESSION_HEAD - PER_SESSION_TAIL)
}

/// Build the consolidation prompt for the read-only agent.
pub fn build_prompt(
    pages: &[MemoryPage],
    transcripts: &[(String, String, String)],
    legacy: &[(String, String, String)],
) -> String {
    let mut s = format!(
        "{ASK_PREFIX}\n\n\
         You are maintaining this workspace's shared memory notebook: timeless project knowledge used by every \
         future session and agent here. You have read-only access to the repository if you want to verify whether \
         a note is already obvious from the code/README or whether an existing note is now stale. Do not attempt \
         to modify files or run mutating commands.\n\n\
         Structure:\n\
         - One short `brief` page (slug: \"brief\", max {MAX_BRIEF_TEXT} chars): always injected at session start. \
           Keep it crisp and high-signal: standing user rules/corrections, critical invariants, and top traps.\n\
         - Up to {MAX_TOPICS_PER_WORKSPACE} topic pages (lowercase kebab-case slugs like `testing-ci`, \
           `architecture-decisions`, `external-services`; each max {MAX_TOPIC_TEXT} chars, with a 1-line `summary` \
           of at most {MAX_PAGE_SUMMARY} chars): read on demand.\n\n\
         What BELONGS in memory:\n\
         - Standing rules, preferences, and corrections stated by the user.\n\
         - Architectural decisions and WHY alternatives were rejected.\n\
         - Hard-won gotchas (what failed, why, and what works instead).\n\
         - Facts about outside services, CI/billing rules, or deployment setup not visible in git.\n\n\
         What does NOT belong:\n\
         - Summaries of what a session built (that is in git log).\n\
         - File paths or code structure easily found by reading the repo.\n\
         - One-off task details or bugs that are now fixed.\n\
         - Credentials, tokens, API keys, or secrets.\n\n\
         Prefer editing/merging existing pages and pruning stale content over creating new pages. \
         If the sessions were routine work with nothing timeless to add or prune, return empty `operations` — \
         that is a completely normal, good outcome.\n\n\
         Respond with ONLY a single JSON object:\n\
         {{\n\
           \"summary\": \"One short line describing what changed (or 'No changes needed')\",\n\
           \"operations\": [\n\
             {{\"action\": \"upsert\", \"slug\": \"brief\", \"title\": \"Brief\", \"summary\": \"\", \"body\": \"full markdown body\"}},\n\
             {{\"action\": \"upsert\", \"slug\": \"testing-ci\", \"title\": \"Testing & CI\", \"summary\": \"One-line index description\", \"body\": \"full markdown body\"}},\n\
             {{\"action\": \"delete\", \"slug\": \"obsolete-topic\"}}\n\
           ]\n\
         }}\n\n"
    );

    s.push_str("## Current memory notebook\n");
    if pages.is_empty() {
        s.push_str("(empty)\n");
    } else {
        for p in pages {
            s.push_str(&format!(
                "\n### {} (slug: `{}`, v{})\n",
                p.title, p.slug, p.version
            ));
            if !p.summary.is_empty() {
                s.push_str(&format!("Summary: {}\n", p.summary));
            }
            s.push_str("```markdown\n");
            s.push_str(&p.body);
            s.push_str("\n```\n");
        }
    }

    if !legacy.is_empty() {
        s.push_str("\n## Existing notes to organize into Brief + Topic Pages\n");
        for (kind, text, why) in legacy {
            if why.is_empty() {
                s.push_str(&format!("- [{kind}] {text}\n"));
            } else {
                s.push_str(&format!("- [{kind}] {text} (why: {why})\n"));
            }
        }
    }

    s.push_str("\n## Recent ended sessions\n");
    if transcripts.is_empty() {
        s.push_str("(none — audit existing memory against the repository for staleness or bloat)\n");
    } else {
        for (sid, title, body) in transcripts {
            s.push_str(&format!("\n<session id=\"{sid}\" title=\"{title}\">\n{body}\n</session>\n"));
        }
    }
    s
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsolidationPlan {
    pub summary: String,
    pub operations: Vec<RawOp>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RawOp {
    Upsert { slug: String, title: String, summary: String, body: String },
    Delete { slug: String },
}

/// Parse the consolidator's JSON answer (tolerating prose or markdown fences around it).
pub fn parse_plan(answer: &str) -> Result<ConsolidationPlan> {
    let trimmed = answer.trim();
    let start = trimmed.find('{').ok_or_else(|| anyhow!("no JSON object in consolidation answer"))?;
    let end = trimmed.rfind('}').ok_or_else(|| anyhow!("unterminated JSON object in consolidation answer"))?;
    if end < start {
        return Err(anyhow!("malformed JSON bounds in consolidation answer"));
    }
    let val: Value = serde_json::from_str(&trimmed[start..=end])
        .map_err(|e| anyhow!("invalid JSON in consolidation answer: {e}"))?;
    let summary = val["summary"].as_str().unwrap_or_default().trim().to_string();
    let mut operations = vec![];
    if let Some(arr) = val["operations"].as_array() {
        for item in arr {
            match item["action"].as_str() {
                Some("upsert") => {
                    let slug = item["slug"].as_str().unwrap_or_default().to_string();
                    let title = item["title"].as_str().unwrap_or_default().to_string();
                    let p_summary = item["summary"].as_str().unwrap_or_default().to_string();
                    let body = item["body"].as_str().unwrap_or_default().to_string();
                    operations.push(RawOp::Upsert { slug, title, summary: p_summary, body });
                }
                Some("delete") => {
                    let slug = item["slug"].as_str().unwrap_or_default().to_string();
                    operations.push(RawOp::Delete { slug });
                }
                _ => {}
            }
        }
    }
    Ok(ConsolidationPlan { summary, operations })
}

/// Validate and sanitize every operation in a parsed plan, dropping anything
/// invalid, secret-bearing, or over the topic page cap.
pub fn validate_plan(plan: &ConsolidationPlan, existing_slugs: &HashSet<String>) -> Vec<MemoryPageOp> {
    let mut live_topics: HashSet<String> = existing_slugs
        .iter()
        .filter(|s| s.as_str() != BRIEF_SLUG)
        .cloned()
        .collect();
    let mut seen_slugs: HashSet<String> = HashSet::new();
    let mut out: Vec<MemoryPageOp> = vec![];

    // Process deletes first so merging/renaming topics stays under the page cap.
    let mut ordered: Vec<&RawOp> = plan.operations.iter().filter(|o| matches!(o, RawOp::Delete { .. })).collect();
    ordered.extend(plan.operations.iter().filter(|o| matches!(o, RawOp::Upsert { .. })));

    for op in ordered {
        match op {
            RawOp::Delete { slug } => {
                let Ok(slug) = memories::normalize_slug(slug) else { continue };
                if !existing_slugs.contains(&slug) || !seen_slugs.insert(slug.clone()) {
                    continue;
                }
                live_topics.remove(&slug);
                out.push(MemoryPageOp::Delete { slug });
            }
            RawOp::Upsert { slug, title, summary, body } => {
                let Ok((slug, title, summary, body)) = memories::clean_page(slug, title, summary, body) else {
                    continue;
                };
                if !seen_slugs.insert(slug.clone()) {
                    continue;
                }
                if slug != BRIEF_SLUG && !live_topics.contains(&slug) {
                    if live_topics.len() >= MAX_TOPICS_PER_WORKSPACE {
                        continue;
                    }
                    live_topics.insert(slug.clone());
                }
                out.push(MemoryPageOp::Upsert {
                    slug,
                    title,
                    summary,
                    body,
                    expected_version: None,
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Read-only ACP runner
// ---------------------------------------------------------------------------

struct ConsolidateNet {
    hosts: Vec<String>,
}

impl ProxyHooks for ConsolidateNet {
    fn allowed_hosts(&self) -> Vec<String> {
        self.hosts.clone()
    }
    fn on_denied(&self, host: &str, port: u16, reason: &str) {
        tracing::debug!(host, port, reason, "consolidation network request denied");
    }
    fn gateway_socket(&self) -> Option<PathBuf> {
        None
    }
}

/// Launch a short-lived, read-only ACP agent for `ws`, send `prompt`, and
/// collect its final text response.
async fn run_agent(
    ctx: &Arc<Ctx>,
    ws: &Workspace,
    agent_kind: AgentKind,
    profile_id: Option<&str>,
    prompt: &str,
) -> Result<String> {
    let run_id = new_id("mcon");
    let temp_dir = ctx.cfg.runtime_dir.join(format!("consolidate-{run_id}"));
    std::fs::create_dir_all(&temp_dir)?;
    struct TempCleanup(PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            let _ = std::fs::remove_file(self.0.with_extension("codex"));
            let _ = std::fs::remove_dir_all(self.0.with_extension("cfg"));
        }
    }
    let _cleanup = TempCleanup(temp_dir.clone());

    let profile = profile_id.and_then(|id| ctx.store.profile_get(id).ok().flatten());
    let mut spec: AgentSpec = agents::spec_for(agent_kind, profile.as_ref(), &ctx.cfg);
    if spec.kind == AgentKind::Codex {
        let wrapper = temp_dir.with_extension("codex");
        agents::write_codex_wrapper(
            &ctx.cfg,
            &spec.codex_home(&ctx.cfg),
            &wrapper,
            std::path::Path::new(&ws.path),
            &[],
        )?;
        spec.env.retain(|(k, _)| k != "CODEX_PATH" && k != "CODEX_CONFIG");
        spec.env.push(("CODEX_PATH".into(), wrapper.display().to_string()));
        let thread_cfg = agents::codex_thread_config(
            &spec.codex_home(&ctx.cfg),
            std::path::Path::new(&ws.path),
            &[],
        );
        spec.env.push(("CODEX_CONFIG".into(), thread_cfg.to_string()));
    }

    let workspace_path = PathBuf::from(&ws.path);
    let policy = sandbox::policy_for_readonly(&ctx.cfg, &spec, &workspace_path, &temp_dir);
    let proxy = EgressProxy::start(Arc::new(ConsolidateNet { hosts: spec.hosts.clone() })).await?;
    let sandboxed = !(spec.kind == AgentKind::Fake && ctx.cfg.fake_agent_unsandboxed);
    let group = crate::cgroups::session(&run_id);

    let launch = if !sandboxed {
        sandbox::launch_unsandboxed_fake(&ctx.cfg, &spec, &policy, proxy.http_port, group)
    } else {
        sandbox::launch_sandboxed(&ctx.cfg, &spec, &policy, proxy.http_port, proxy.socks_port, group)
    }?;

    let mut child = launch.child;
    let log = ctx.cfg.logs_dir().join(format!("{run_id}.consolidate.log"));
    let (conn, mut incoming) = AcpConn::attach(&mut child, Some(log))?;
    let deadline = tokio::time::Instant::now() + CONSOLIDATE_TIMEOUT;

    let res = drive_acp(&conn, &mut incoming, &spec, &ws.path, prompt, deadline).await;
    sandbox::terminate(&mut child);
    drop(proxy);
    res
}

async fn drive_acp(
    conn: &Arc<AcpConn>,
    incoming: &mut tokio::sync::mpsc::Receiver<Incoming>,
    spec: &AgentSpec,
    cwd: &str,
    prompt: &str,
    deadline: tokio::time::Instant,
) -> Result<String> {
    let mut answer = String::new();
    let init = call_pumping(conn, incoming, "initialize", acp::initialize_params(), &mut answer, deadline).await?;
    let version = init["protocolVersion"].as_i64().unwrap_or(-1);
    if version != acp::ACP_PROTOCOL_VERSION {
        return Err(anyhow!("ACP protocol mismatch: {version}"));
    }
    if let Some(method) = spec.auth_method {
        let offered = init["authMethods"]
            .as_array()
            .map(|m| m.iter().any(|x| x["id"] == method))
            .unwrap_or(false);
        if offered {
            let _ = call_pumping(conn, incoming, "authenticate", json!({"methodId": method}), &mut answer, deadline).await?;
        }
    }
    let mut new_params = json!({"cwd": cwd, "mcpServers": []});
    if let Some(m) = &spec.session_meta {
        new_params["_meta"] = m.clone();
    }
    let created = call_pumping(conn, incoming, "session/new", new_params, &mut answer, deadline).await?;
    let acp_id = created["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("session/new returned no sessionId"))?
        .to_string();

    answer.clear();
    let p = json!({"sessionId": acp_id, "prompt": [{"type": "text", "text": prompt}]});
    let _ = call_pumping(conn, incoming, "session/prompt", p, &mut answer, deadline).await?;
    Ok(answer)
}

async fn call_pumping(
    conn: &Arc<AcpConn>,
    incoming: &mut tokio::sync::mpsc::Receiver<Incoming>,
    method: &str,
    params: Value,
    answer: &mut String,
    deadline: tokio::time::Instant,
) -> Result<Value> {
    let mut rx = conn.request(method, params).await?;
    loop {
        tokio::select! {
            res = &mut rx => {
                return res.map_err(|_| anyhow!("agent exited during {method}"))?
                    .map_err(|e| anyhow!("{method} failed: {}", e.message));
            }
            msg = incoming.recv() => {
                match msg {
                    Some(Incoming::Response(r)) => conn.resolve(r),
                    Some(Incoming::Notification(n)) => {
                        if n.method == "session/update" {
                            let u = &n.params["update"];
                            if u["sessionUpdate"] == "agent_message_chunk" {
                                answer.push_str(&acp::content_text(&u["content"]));
                            }
                        }
                    }
                    Some(Incoming::Request(req)) => {
                        if req.method == "session/request_permission" {
                            let kind = req.params["toolCall"]["kind"].as_str().unwrap_or("");
                            let outcome = if matches!(kind, "read" | "search" | "think") {
                                acp::auto_allow_outcome(&req.params)
                            } else {
                                json!({"outcome": {"outcome": "cancelled"}})
                            };
                            let _ = conn.respond(req.id, Ok(outcome)).await;
                        } else {
                            let err = RpcError::new(
                                jsonrpc::codes::METHOD_NOT_FOUND,
                                format!("host does not provide {}", req.method),
                            );
                            let _ = conn.respond(req.id, Err(err)).await;
                        }
                    }
                    Some(Incoming::Closed(reason)) => {
                        return Err(anyhow!("agent closed during {method}: {reason}"));
                    }
                    None => {
                        return Err(anyhow!("agent stream ended during {method}"));
                    }
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Err(anyhow!("consolidation timed out during {method}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: i64, kind: EventType, payload: Value) -> Event {
        Event { session_id: "s".into(), seq, kind, payload, ts: 0 }
    }

    #[test]
    fn substantive_filter_ignores_trivial_sessions() {
        let p = ev(1, EventType::Prompt, json!({"text": "hi"}));
        assert!(!worth_consolidating(std::slice::from_ref(&p), false));
        // 1 prompt + 2 tools is too trivial
        assert!(!worth_consolidating(
            &[p.clone(), ev(2, EventType::ToolCall, json!({"name": "Read"})), ev(3, EventType::ToolCall, json!({"name": "Read"}))],
            false,
        ));
        // 2 prompts counts
        assert!(worth_consolidating(&[p.clone(), ev(2, EventType::Prompt, json!({"text": "more"}))], false));
        // 1 prompt + 5 tools counts
        let mut many = vec![p.clone()];
        for i in 2..=6 {
            many.push(ev(i, EventType::ToolCall, json!({"name": "Read"})));
        }
        assert!(worth_consolidating(&many, false));
        // Automation without failure or follow-up is skipped
        assert!(!worth_consolidating(&many, true));
        // Automation with a failed tool counts
        many.push(ev(7, EventType::ToolResult, json!({"status": "failed", "output": "boom"})));
        assert!(worth_consolidating(&many, true));
    }

    #[test]
    fn parses_and_validates_plan_with_secret_and_cap_checks() {
        let answer = r#"Sure, here is the update:
        ```json
        {
          "summary": "Added CI notes and pruned old topic",
          "operations": [
            {"action": "upsert", "slug": "brief", "title": "Brief", "summary": "", "body": "- macOS CI only on main or macos label"},
            {"action": "upsert", "slug": "Testing & CI", "title": "Testing & CI", "summary": "Sandbox and CI quirks", "body": "Run cargo test --features voice"},
            {"action": "upsert", "slug": "secrets", "title": "Secrets", "summary": "Keys", "body": "token ghp_abcdefghijklmnopqrstuvwxyz0123"},
            {"action": "delete", "slug": "stale-topic"},
            {"action": "delete", "slug": "nonexistent"}
          ]
        }
        ```"#;
        let plan = parse_plan(answer).unwrap();
        assert_eq!(plan.summary, "Added CI notes and pruned old topic");
        let existing: HashSet<String> = ["stale-topic".into()].into_iter().collect();
        let ops = validate_plan(&plan, &existing);
        assert_eq!(ops.len(), 3, "{ops:?}");
        assert!(matches!(&ops[0], MemoryPageOp::Delete { slug } if slug == "stale-topic"));
        assert!(matches!(&ops[1], MemoryPageOp::Upsert { slug, .. } if slug == "brief"));
        assert!(matches!(&ops[2], MemoryPageOp::Upsert { slug, .. } if slug == "testing-ci"));
    }

    #[test]
    fn empty_operations_plan_is_valid() {
        let plan = parse_plan(r#"{"summary":"No changes needed","operations":[]}"#).unwrap();
        let ops = validate_plan(&plan, &HashSet::new());
        assert!(ops.is_empty());
    }
}
