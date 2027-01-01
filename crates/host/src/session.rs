//! Session manager and the per-session actor.
//!
//! Each live session has one actor task that owns its agent process, its
//! sandbox and its egress proxy, and is the only writer of its state. All
//! agent output becomes events through the actor.

use crate::acp::{self, AcpConn, Incoming};
use crate::agents::{self, AgentSpec};
use crate::bus::BusMsg;
use crate::ctx::Ctx;
use crate::proxy::{EgressProxy, ProxyHooks};
use crate::sandbox::{self, SandboxPolicy};
use crate::store::PromptAppend;
use crate::title::{self, TitleSource};
use crate::util::{now_ms, truncate};
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::*;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// Tool output above this is truncated in the event log.
pub const TOOL_OUTPUT_LIMIT: usize = 64 * 1024;
/// The same failing tool call this many times in one turn cancels the turn.
pub const REPEAT_FAILURE_LIMIT: usize = 3;
/// How long an agent gets to honour `session/cancel` before it is restarted.
pub const CANCEL_GRACE: Duration = Duration::from_secs(3);
const INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// Why a session failed when its agent was stopped for want of memory.
pub const OUT_OF_MEMORY: &str = "the session ran out of memory and was stopped";
/// How long text the agent streams outside a prompt's turn (a reply to a
/// background task finishing, say) waits for more before it is written out.
/// No turn end comes to flush it, so without this it sat unwritten until the
/// next prompt, and showed up below that prompt.
const OUT_OF_TURN_SETTLE: Duration = Duration::from_millis(800);

#[derive(Debug)]
pub enum Cmd {
    Prompt {
        seq: i64,
        text: String,
        attachments: Vec<Attachment>,
    },
    Cancel,
    /// Take back a prompt that is still waiting.
    RemovePrompt {
        seq: i64,
        reply: oneshot::Sender<Result<(), RpcError>>,
    },
    /// Rewind the session to before a sent prompt and replace it with an edited one.
    EditPrompt(Box<PendingEdit>),
    /// Send the waiting prompts that were held back.
    ResumeQueue,
    End,
    /// The MCP gateway is holding (true) or released (false) a call for approval.
    Approval {
        waiting: bool,
    },
    /// Stop the actor without changing the session's state (host shutdown).
    Shutdown,
    /// Change one of the agent's session settings (`session/set_config_option`).
    SetConfig {
        config_id: String,
        value: String,
        reply: oneshot::Sender<Result<Session, RpcError>>,
    },
    /// Ask a side question; replies with its side id once it is recorded.
    SideAsk {
        side_id: Option<String>,
        text: String,
        reply: oneshot::Sender<Result<String, RpcError>>,
    },
    // The actor's own: answers to its requests, sent back from the tasks
    // that wait for them so the actor keeps serving the agent meanwhile.
    ConfigDone {
        config_id: String,
        value: String,
        result: Result<Value, RpcError>,
        reply: oneshot::Sender<Result<Session, RpcError>>,
    },
    SideForked {
        side_id: String,
        result: Result<Value, RpcError>,
    },
    SideDone {
        side_id: String,
        result: Result<Value, RpcError>,
    },
    /// A step of asking the agent for a title (see [`Actor::ask_title`]).
    Title {
        ask: u64,
        step: TitleStep,
        result: Result<Value, RpcError>,
    },
}

/// Where asking the agent for a session's title has got to.
#[derive(Debug, Clone, Copy)]
pub enum TitleStep {
    /// Its conversation exists (`session/new`).
    Created,
    /// It is on its quickest model (`session/set_config_option`).
    ModelSet,
    /// It has answered (`session/prompt`).
    Answered,
}

/// An in-place prompt edit waiting for the current turn (if any) to cancel
/// before rewinding the agent and sending the replacement prompt.
#[derive(Debug)]
pub struct PendingEdit {
    pub prompt_seq: i64,
    pub prompt_id: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub origin: String,
    pub restore_files: bool,
    pub reply: oneshot::Sender<Result<SessionPromptResult, RpcError>>,
}

/// How the agent conversation is rewound to before a sent prompt.
#[derive(Debug, Clone)]
enum RewindKind {
    /// First active prompt of a non-forked session: start a fresh `session/new`.
    FreshSession,
    /// Subsequent prompt with a recorded forkable ACP cursor before it.
    ForkCursor {
        cursor_id: String,
        source_acp_id: String,
    },
}

/// Resolved plan for rewinding and replacing a sent prompt in-place.
#[derive(Debug, Clone)]
struct EditPlan {
    cutoff_seq: i64,
    rewind: RewindKind,
    file_checkpoint: Option<(String, String)>,
    /// The rewound conversation is a new one that lacks what the log says
    /// up to this seq (it was said to another agent, before a handoff): the
    /// agent is told of it with the edited message (see [`crate::handoff`]).
    brief_upto: Option<i64>,
    /// The handoff the rewind hides (`agent.changed` events after the
    /// cutoff), as one from the first of those agents to the one the session
    /// has now: said again after the rewind, so the log still shows whose
    /// answers follow.
    hidden_handoff: Option<Value>,
}

/// Determine whether `prompt_seq` in `session` can be edited in-place and how
/// to rewind both its ACP conversation and its worktree files.
/// The tracked messages still shown after the log's rewinds whose fate is
/// not: neither the turn they began nor a `prompt.dropped` is visible. Each
/// with its prompt id and why it was not sent: the reason of the drop the
/// rewind hid (so one its sender took back stays taken back), or `rewound`
/// when what it hid was the message's turn. Those still waiting are among them.
fn fateless_prompts(events: &[Event]) -> Vec<(i64, String, String)> {
    let active = agenthost_proto::active_events(events);
    let mut drop_reason: HashMap<i64, String> = HashMap::new();
    for e in events.iter().filter(|e| e.kind == EventType::PromptDropped) {
        if let (Some(p), Some(r)) = (e.payload["prompt_seq"].as_i64(), e.payload["reason"].as_str()) {
            drop_reason.insert(p, r.to_string());
        }
    }
    let mut fated: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for e in &active {
        let has_fate = match e.kind {
            EventType::PromptDropped => true,
            EventType::SessionState => e.payload["state"] == "running",
            _ => false,
        };
        if has_fate {
            if let Some(p) = e.payload["prompt_seq"].as_i64() {
                fated.insert(p);
            }
        }
    }
    active
        .iter()
        .filter(|e| e.kind == EventType::Prompt && e.payload["tracked"] == true && !fated.contains(&e.seq))
        .map(|e| {
            let reason = drop_reason.get(&e.seq).cloned().unwrap_or_else(|| "rewound".to_string());
            (e.seq, e.payload["prompt_id"].as_str().unwrap_or_default().to_string(), reason)
        })
        .collect()
}

fn resolve_edit_plan(
    store: &crate::store::Store,
    session: &Session,
    prompt_seq: i64,
) -> Result<Result<EditPlan, String>, RpcError> {
    if session.state.is_terminal() {
        return Ok(Err(format!("session is {}", session.state)));
    }
    if matches!(session.state, SessionState::Created | SessionState::Starting) {
        return Ok(Err("session is still starting".into()));
    }
    let events = store
        .events_after(&session.session_id, 0, usize::MAX)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    let active = agenthost_proto::active_events(&events);

    let mut dropped: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut started_at: HashMap<i64, i64> = HashMap::new();
    for e in &active {
        match e.kind {
            EventType::PromptDropped => {
                if let Some(p) = e.payload["prompt_seq"].as_i64() {
                    dropped.insert(p);
                }
            }
            EventType::SessionState if e.payload["state"] == "running" => {
                if let Some(p) = e.payload["prompt_seq"].as_i64() {
                    started_at.insert(p, e.seq);
                }
            }
            _ => {}
        }
    }

    // Active prompts that have already been handed to the agent: (prompt_seq, turn_start_seq).
    let mut started_prompts: Vec<(i64, i64)> = Vec::new();
    let mut found_queued = false;
    for e in &active {
        if e.kind != EventType::Prompt || dropped.contains(&e.seq) {
            continue;
        }
        if e.payload["tracked"] == true {
            if let Some(&run_seq) = started_at.get(&e.seq) {
                started_prompts.push((e.seq, run_seq));
            } else if e.seq == prompt_seq {
                found_queued = true;
            }
        } else {
            started_prompts.push((e.seq, e.seq));
        }
    }
    let Some(&(_, target_turn_start)) = started_prompts.iter().find(|(p, _)| *p == prompt_seq) else {
        if found_queued {
            return Ok(Err("this message is still waiting in the queue".into()));
        }
        return Ok(Err("message not found in active conversation".into()));
    };

    let turn_cp = store
        .turn_checkpoint_get(&session.session_id, prompt_seq)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    let default_cutoff = active
        .iter()
        .filter(|e| e.seq < target_turn_start && e.seq != prompt_seq)
        .map(|e| e.seq)
        .max()
        .unwrap_or(0);
    let cutoff_seq = turn_cp.as_ref().map(|tc| tc.cutoff_seq).unwrap_or(default_cutoff);
    let turn_file_cp = turn_cp
        .as_ref()
        .and_then(|tc| tc.head_commit.clone().zip(tc.tree_sha.clone()));

    let has_earlier_prompt = started_prompts
        .iter()
        .any(|&(p, start)| p != prompt_seq && start < target_turn_start);

    // The newest handoff (`agent.changed`): what is older was said to
    // another agent, whose conversation this one cannot rewind into.
    let seam = crate::handoff::seam(&active).unwrap_or(0);
    let hidden: Vec<&&Event> = active
        .iter()
        .filter(|e| e.kind == EventType::AgentChanged && e.seq > cutoff_seq)
        .collect();
    let hidden_handoff = match (hidden.first(), hidden.last()) {
        (Some(first), Some(last)) => Some(json!({
            "from": first.payload["from"],
            "to": last.payload["to"],
            "device": last.payload["device"],
        })),
        _ => None,
    };
    // A message this agent answered after an earlier one of its own.
    let earlier_with_this_agent = started_prompts
        .iter()
        .any(|&(p, start)| p != prompt_seq && start > seam && start < target_turn_start);

    if !has_earlier_prompt && session.forked_from.is_none() {
        return Ok(Ok(EditPlan {
            cutoff_seq,
            rewind: RewindKind::FreshSession,
            file_checkpoint: turn_file_cp,
            brief_upto: None,
            hidden_handoff,
        }));
    }
    if seam > 0 && !earlier_with_this_agent {
        // The message is from before the handoff, or the first after it:
        // what precedes it is not in a conversation of this agent's (its own
        // began with the brief). It starts afresh, told what came before.
        return Ok(Ok(EditPlan {
            cutoff_seq,
            rewind: RewindKind::FreshSession,
            file_checkpoint: turn_file_cp,
            brief_upto: Some(cutoff_seq),
            hidden_handoff,
        }));
    }

    if !session.side_questions {
        return Ok(Err(format!(
            "{} only supports editing the first message of a session",
            session.agent.display_name()
        )));
    }

    // Find the newest active forkable cursor before `target_turn_start` with no
    // other active started prompt sitting between that cursor and `target_turn_start`.
    let mut best: Option<(i64, crate::store::SessionCheckpoint)> = None;
    for e in active.iter().rev() {
        if e.kind != EventType::SessionCursor || e.payload["can_fork"] != true {
            continue;
        }
        // Another agent's cursor: not one this agent can fork from.
        if e.seq < seam {
            continue;
        }
        let Some(cid) = e.payload["cursor_id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let c_cutoff = e.payload["cutoff_seq"].as_i64().unwrap_or(e.seq);
        if c_cutoff >= target_turn_start {
            continue;
        }
        let intervening = started_prompts.iter().any(|&(p, start)| {
            p != prompt_seq && start > c_cutoff && start < target_turn_start
        });
        if intervening {
            continue;
        }
        if let Some(cp) = store
            .checkpoint_get(&session.session_id, cid)
            .map_err(|err| RpcError::internal(err.to_string()))?
        {
            if best.as_ref().is_none_or(|(b, _)| c_cutoff > *b) {
                best = Some((c_cutoff, cp));
            }
        }
    }

    let Some((_, cp)) = best else {
        return Ok(Err(format!(
            "{} did not record a rewind point before this message",
            session.agent.display_name()
        )));
    };
    let Some(source_acp_id) = cp.acp_session_id.or_else(|| session.acp_session_id.clone()) else {
        return Ok(Err("this session has no active agent conversation to rewind".into()));
    };
    let file_checkpoint = turn_file_cp.or_else(|| cp.head_commit.zip(cp.tree_sha));
    Ok(Ok(EditPlan {
        cutoff_seq,
        rewind: RewindKind::ForkCursor {
            cursor_id: cp.cursor_id,
            source_acp_id,
        },
        file_checkpoint,
        brief_upto: None,
        hidden_handoff,
    }))
}

#[derive(Clone)]
pub struct SessionHandle {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl SessionHandle {
    pub fn send(&self, cmd: Cmd) -> bool {
        self.tx.send(cmd).is_ok()
    }
}

pub struct SessionManager {
    ctx: Arc<Ctx>,
    live: Mutex<HashMap<String, SessionHandle>>,
    /// When this host run started (placeholders older than this aren't ours).
    started_at: std::time::SystemTime,
    /// Folders several sessions' sandboxes share.
    folders: Arc<sandbox::SharedFolders>,
    /// Sessions being handed to another agent right now: one at a time each.
    handing_over: Mutex<std::collections::HashSet<String>>,
}

/// How long `session.handoff` waits for the session's agent to stop.
const HANDOFF_STOP_TIMEOUT: Duration = Duration::from_secs(20);

/// How long `session.set_config` and `session.side_ask` wait for the actor.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// How an actor starts its session.
enum StartMode {
    New,
    Resume,
    Fork(Box<ForkStart>),
    /// A session that was handed to another agent (`session.handoff`): a
    /// new conversation in a session that has its files and waiting
    /// messages already.
    Handoff,
}

struct ForkStart {
    parent_session_id: String,
    parent_acp_id: String,
    parent_cwd: PathBuf,
    parent_worktree: Option<SessionWorktree>,
    parent_scratch: Option<PathBuf>,
    cursor_id: Option<String>,
    files: ForkFilesMode,
    checkpoint: Option<(String, String)>,
}

impl SessionManager {
    pub fn new(ctx: Arc<Ctx>) -> Arc<Self> {
        Arc::new(Self {
            ctx,
            live: Mutex::new(HashMap::new()),
            started_at: std::time::SystemTime::now(),
            folders: Arc::new(sandbox::SharedFolders::default()),
            handing_over: Mutex::new(Default::default()),
        })
    }

    pub fn handle(&self, session_id: &str) -> Option<SessionHandle> {
        self.live.lock().unwrap().get(session_id).cloned()
    }

    fn spawn_actor(self: &Arc<Self>, session: Session, workspace: Workspace, mode: StartMode) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.live
            .lock()
            .unwrap()
            .insert(session.session_id.clone(), SessionHandle { tx: tx.clone() });
        let mgr = self.clone();
        let sid = session.session_id.clone();
        tokio::spawn(async move {
            let actor = Actor::new(mgr.ctx.clone(), session, workspace, rx, tx, mgr.folders.clone());
            actor.run(mode).await;
            mgr.live.lock().unwrap().remove(&sid);
            // A prompt that reached the actor as it stopped for good.
            if let Ok(Some(s)) = mgr.ctx.store.session_get(&sid) {
                if s.state.is_terminal() {
                    mgr.ctx.drop_queued(&sid, "ended");
                }
            }
        });
    }

    /// Create and start a session. In a git workspace it gets a worktree and
    /// a branch of its own; elsewhere sessions share the folder. The worktree
    /// is only named here: checking it out can take a while in a large
    /// repository, so it is made as the session starts (see [`Actor::start`])
    /// and the caller has its session at once.
    pub async fn create(
        self: &Arc<Self>,
        p: SessionCreateParams,
        origin: Option<&str>,
    ) -> Result<Session, RpcError> {
        self.create_inner(p, origin, None).await
    }

    /// Create a session as a run of an automation. Only the host does this
    /// (never a client), because an automation's runs may use the tools it
    /// pre-approves.
    pub async fn create_for_automation(
        self: &Arc<Self>,
        p: SessionCreateParams,
        automation_id: &str,
    ) -> Result<Session, RpcError> {
        self.create_inner(p, Some("automation"), Some(automation_id)).await
    }

    /// The profile a client names for `agent`. The agent's own name (or
    /// none) stands for its default login: `None`.
    fn profile_of(&self, agent: AgentKind, profile_id: Option<&str>) -> Result<Option<AgentProfile>, RpcError> {
        match profile_id {
            None => Ok(None),
            Some(id) if id == agent.as_str() => Ok(None),
            Some(id) => {
                let prof = self
                    .ctx
                    .store
                    .profile_get(id)
                    .map_err(|e| RpcError::internal(e.to_string()))?
                    .ok_or_else(|| RpcError::not_found(format!("no agent profile {id}")))?;
                if prof.agent != agent {
                    return Err(RpcError::invalid_params(format!(
                        "profile {} ({}) is not a {} profile",
                        prof.name,
                        prof.agent.display_name(),
                        agent.display_name()
                    )));
                }
                Ok(Some(prof))
            }
        }
    }

    async fn create_inner(
        self: &Arc<Self>,
        p: SessionCreateParams,
        origin: Option<&str>,
        automation_id: Option<&str>,
    ) -> Result<Session, RpcError> {
        let ws = self
            .ctx
            .store
            .workspace_get(&p.workspace_id)
            .map_err(|e| RpcError::internal(e.to_string()))?
            .ok_or_else(|| RpcError::not_found(format!("no workspace {}", p.workspace_id)))?;
        if let Some(note_id) = &p.note_id {
            crate::notes::check_start(&self.ctx, note_id, &ws.workspace_id)?;
        }
        if p.agent == AgentKind::Fake && !self.ctx.cfg.enable_fake_agent {
            return Err(RpcError::new(
                jsonrpc::codes::UNAVAILABLE,
                "the fake agent is not enabled on this host",
            ));
        }
        let profile_id = self.profile_of(p.agent, p.profile_id.as_deref())?.map(|prof| prof.profile_id);
        let session_id = crate::util::new_id("ses");
        // Quick tasks each have a folder of their own already.
        let worktree = if ws.kind == WorkspaceKind::Scratch {
            None
        } else {
            crate::worktree::plan(&self.ctx.cfg, Path::new(&ws.path), &session_id)
                .await
                .map_err(|e| RpcError::new(jsonrpc::codes::UNAVAILABLE, format!("{e:#}")))?
        };
        let now = now_ms();
        let s = Session {
            session_id,
            workspace_id: ws.workspace_id.clone(),
            agent: p.agent,
            profile_id: profile_id.clone(),
            archived_at: None,
            worktree: worktree.as_ref().map(|(w, _)| w.clone()),
            config_options: vec![],
            side_questions: false,
            commands: vec![],
            pull_request: None,
            pinned_at: None,
            queue_paused: false,
            allowed_hosts: vec![],
            forked_from: None,
            approval_mode: Default::default(),
            automation_id: None,
            state: SessionState::Created,
            state_reason: None,
            acp_session_id: None,
            title: p.title,
            created_at: now,
            updated_at: now,
            last_seq: 0,
        };
        let s = Session { automation_id: automation_id.map(str::to_string), ..s };
        self.ctx
            .store
            .session_insert(&s)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        if let Some((wt, subdir)) = &worktree {
            self.ctx
                .store
                .session_set_worktree(&s.session_id, wt, subdir)
                .map_err(|e| RpcError::internal(e.to_string()))?;
        }
        // Creation is the first `session.state` event.
        self.ctx
            .append(&s.session_id, EventType::SessionState, json!({"state": "created", "agent": p.agent, "profile_id": profile_id, "workspace_id": ws.workspace_id, "by": origin, "worktree": s.worktree}))
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let s = self
            .ctx
            .store
            .session_get(&s.session_id)
            .ok()
            .flatten()
            .unwrap_or(s);
        // The first login started in a workspace becomes its default.
        if ws.default_agent.is_none() {
            let _ = self.ctx.store.workspace_set_default_agent(
                &ws.workspace_id,
                Some(p.agent),
                profile_id.as_deref(),
            );
        }
        if let Some(note_id) = &p.note_id {
            if let Err(e) = crate::notes::link_session(&self.ctx, note_id, &s.session_id) {
                tracing::warn!(session = %s.session_id, note = %note_id, "could not link the note: {}", e.message);
            }
        }
        self.ctx.bus.publish(BusMsg::SessionChanged(s.clone()));
        self.spawn_actor(s.clone(), ws, StartMode::New);
        Ok(s)
    }

    /// Inspect a session's worktree state and checkpoint availability before
    /// forking, so clients know whether to prompt the user for how to handle
    /// uncommitted changes or restore files to an earlier cursor.
    pub async fn fork_preview(
        &self,
        p: SessionForkPreviewParams,
    ) -> Result<SessionForkPreview, RpcError> {
        let parent = self.get(&p.session_id)?;
        let has_checkpoint = match p.cursor_id.as_deref() {
            Some(cid) => self
                .ctx
                .store
                .checkpoint_get(&parent.session_id, cid)
                .map_err(|e| RpcError::internal(e.to_string()))?
                .is_some_and(|c| c.head_commit.is_some() && c.tree_sha.is_some()),
            None => false,
        };
        if let Some(wt) = &parent.worktree {
            let dir = Path::new(&wt.path);
            let counts = if dir.join(".git").exists() {
                crate::worktree::dirty_counts(dir).await.unwrap_or_default()
            } else {
                crate::worktree::DirtyCounts::default()
            };
            Ok(SessionForkPreview {
                has_worktree: true,
                branch: Some(wt.branch.clone()),
                uncommitted_files: counts.uncommitted,
                untracked_files: counts.untracked,
                has_checkpoint,
            })
        } else {
            Ok(SessionForkPreview {
                has_worktree: false,
                branch: None,
                uncommitted_files: 0,
                untracked_files: 0,
                has_checkpoint: false,
            })
        }
    }

    /// Fork an existing session into a new standalone session, copying its
    /// conversation history (up to `cursor_id`, if given) and branching its
    /// workspace files according to `p.files`.
    pub async fn fork(
        self: &Arc<Self>,
        p: SessionForkParams,
        origin: Option<&str>,
    ) -> Result<Session, RpcError> {
        let parent = self.get(&p.session_id)?;
        if !parent.side_questions {
            return Err(RpcError::invalid_state(format!(
                "{} does not support forking sessions",
                parent.agent.display_name()
            )));
        }
        let Some(parent_acp_id) = parent.acp_session_id.clone() else {
            return Err(RpcError::invalid_state(
                "this session has no conversation to fork yet",
            ));
        };
        if matches!(
            parent.state,
            SessionState::Created
                | SessionState::Starting
                | SessionState::Running
                | SessionState::WaitingApproval
        ) {
            return Err(RpcError::invalid_state(
                "wait for the current turn to finish (or stop it) before forking",
            ));
        }
        let has_turns = self
            .ctx
            .store
            .session_has_turns(&parent.session_id)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        if !has_turns {
            return Err(RpcError::invalid_state(
                "send at least one message before forking this session",
            ));
        }
        let ws = self
            .ctx
            .store
            .workspace_get(&parent.workspace_id)
            .map_err(|e| RpcError::internal(e.to_string()))?
            .ok_or_else(|| RpcError::invalid_state("the session's workspace was removed"))?;

        // After a handoff the conversation to fork is the new agent's: it
        // has to exist, and it does not reach back past the handoff.
        if self.ctx.store.session_brief_seq(&parent.session_id).ok().flatten().is_some() {
            return Err(RpcError::invalid_state(format!(
                "{} has not answered in this session yet; send it a message before forking",
                parent.agent.display_name()
            )));
        }
        let seam = {
            let events = self
                .ctx
                .store
                .events_after(&parent.session_id, 0, usize::MAX)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            crate::handoff::seam(&agenthost_proto::active_events(&events)).unwrap_or(0)
        };

        let (cutoff_seq, checkpoint_pair, fork_parent_acp_id) = match p.cursor_id.as_deref() {
            Some(cid) => {
                let cp = self
                    .ctx
                    .store
                    .checkpoint_get(&parent.session_id, cid)
                    .map_err(|e| RpcError::internal(e.to_string()))?
                    .ok_or_else(|| RpcError::invalid_params("unknown fork cursor"))?;
                let pair = cp.head_commit.zip(cp.tree_sha);
                if p.files == ForkFilesMode::Checkpoint && pair.is_none() {
                    return Err(RpcError::invalid_state(
                        "no file checkpoint is available for that message",
                    ));
                }
                if cp.cutoff_seq < seam {
                    return Err(RpcError::invalid_state(
                        "that message was answered by another agent, before the session was handed over; fork from a later message",
                    ));
                }
                let src_acp = cp.acp_session_id.unwrap_or(parent_acp_id);
                (Some(cp.cutoff_seq), pair, src_acp)
            }
            None => {
                if p.files == ForkFilesMode::Checkpoint {
                    return Err(RpcError::invalid_params(
                        "checkpoint file mode requires a cursor_id",
                    ));
                }
                (None, None, parent_acp_id)
            }
        };

        let user_title = p
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        if user_title
            .as_deref()
            .is_some_and(|t| t.chars().count() > agenthost_proto::MAX_SESSION_TITLE)
        {
            return Err(RpcError::invalid_params(format!(
                "a session title has at most {} characters",
                agenthost_proto::MAX_SESSION_TITLE
            )));
        }

        let parent_cwd = if ws.kind == WorkspaceKind::Scratch {
            scratch_folder(&self.ctx, &parent.session_id)
        } else if let Some(wt) = &parent.worktree {
            let sub = self
                .ctx
                .store
                .session_worktree_subdir(&parent.session_id)
                .unwrap_or_default();
            let mut path = PathBuf::from(&wt.path);
            if !sub.is_empty() {
                path.push(sub);
            }
            path
        } else {
            PathBuf::from(&ws.path)
        };

        let child_id = crate::util::new_id("ses");
        let worktree = if ws.kind == WorkspaceKind::Scratch {
            None
        } else {
            crate::worktree::plan(&self.ctx.cfg, Path::new(&ws.path), &child_id)
                .await
                .map_err(|e| RpcError::new(jsonrpc::codes::UNAVAILABLE, format!("{e:#}")))?
        };
        let fork_origin = SessionForkOrigin {
            session_id: parent.session_id.clone(),
            title: parent.title.clone(),
            branch: parent.worktree.as_ref().map(|w| w.branch.clone()),
        };
        let now = now_ms();
        let child = Session {
            session_id: child_id.clone(),
            workspace_id: ws.workspace_id.clone(),
            agent: parent.agent,
            profile_id: parent.profile_id.clone(),
            archived_at: None,
            worktree: worktree.as_ref().map(|(w, _)| w.clone()),
            config_options: parent.config_options.clone(),
            side_questions: true,
            commands: vec![],
            pull_request: None,
            pinned_at: None,
            queue_paused: false,
            allowed_hosts: parent.allowed_hosts.clone(),
            forked_from: Some(fork_origin.clone()),
            approval_mode: ApprovalMode::Ask,
            automation_id: None,
            state: SessionState::Created,
            state_reason: None,
            acp_session_id: None,
            title: user_title.clone(),
            created_at: now,
            updated_at: now,
            last_seq: 0,
        };
        self.ctx
            .store
            .session_insert(&child)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        if let Some((wt, subdir)) = &worktree {
            self.ctx
                .store
                .session_set_worktree(&child.session_id, wt, subdir)
                .map_err(|e| RpcError::internal(e.to_string()))?;
        }
        if !parent.allowed_hosts.is_empty() {
            self.ctx
                .store
                .session_set_allowed_hosts(&child.session_id, &parent.allowed_hosts)
                .map_err(|e| RpcError::internal(e.to_string()))?;
        }
        if user_title.is_none() {
            let default_title = match parent.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                Some(t) => {
                    let prefix = "Fork of ";
                    let full = format!("{prefix}{t}");
                    if full.chars().count() > agenthost_proto::MAX_SESSION_TITLE {
                        let mut cut: String = full
                            .chars()
                            .take(agenthost_proto::MAX_SESSION_TITLE - 1)
                            .collect();
                        cut.push('…');
                        cut
                    } else {
                        full
                    }
                }
                None => "Forked session".into(),
            };
            let _ = self
                .ctx
                .store
                .session_set_auto_title(&child.session_id, &default_title, TitleSource::Asked);
        }

        let create_payload = json!({
            "state": "created",
            "agent": child.agent,
            "profile_id": child.profile_id,
            "workspace_id": ws.workspace_id,
            "by": origin,
            "worktree": child.worktree,
            "forked_from": fork_origin,
            "fork_files": p.files,
        });
        let (_boundary_seq, attachments) = self
            .ctx
            .store
            .fork_copy_events(
                &parent.session_id,
                &child.session_id,
                cutoff_seq,
                &fork_origin,
                create_payload,
            )
            .map_err(|e| RpcError::internal(e.to_string()))?;
        self.ctx
            .uploads
            .clone_kept(&parent.session_id, &child.session_id, &attachments);

        let s = self
            .ctx
            .store
            .session_get(&child.session_id)
            .ok()
            .flatten()
            .unwrap_or(child);
        self.ctx.bus.publish(BusMsg::SessionChanged(s.clone()));
        let fork_start = ForkStart {
            parent_session_id: parent.session_id,
            parent_acp_id: fork_parent_acp_id,
            parent_cwd,
            parent_worktree: parent.worktree,
            parent_scratch: (ws.kind == WorkspaceKind::Scratch)
                .then(|| scratch_folder(&self.ctx, &fork_origin.session_id)),
            cursor_id: p.cursor_id,
            files: p.files,
            checkpoint: checkpoint_pair,
        };
        self.spawn_actor(s.clone(), ws, StartMode::Fork(Box::new(fork_start)));
        Ok(s)
    }

    /// Archive (ending it first if it is live) or unarchive a session. An
    /// archived session's worktree is removed when it has no uncommitted
    /// changes (its branch stays); unarchiving brings it back from the branch.
    pub async fn set_archived(self: &Arc<Self>, session_id: &str, archived: bool) -> Result<Session, RpcError> {
        let s = self.get(session_id)?;
        if archived {
            self.end(session_id).await?;
            // Drop private checkpoint refs so `git gc` reclaims checkpoint objects.
            if s.worktree.is_some() {
                if let Ok(Some(ws)) = self.ctx.store.workspace_get(&s.workspace_id) {
                    if let Err(e) =
                        crate::worktree::remove_checkpoints(Path::new(&ws.path), session_id).await
                    {
                        tracing::warn!(session = session_id, "remove checkpoints: {e:#}");
                    }
                }
                let _ = self.ctx.store.checkpoint_clear_trees(session_id);
            }
            if let Some(wt) = s.worktree.clone() {
                if self.handle(session_id).is_some() {
                    // Its agent is still at work in it (saying what was worth
                    // keeping), with the sandbox's placeholders there: remove
                    // it once the agent has gone.
                    let mgr = self.clone();
                    let sid = session_id.to_string();
                    tokio::spawn(async move {
                        let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
                        while mgr.handle(&sid).is_some() && tokio::time::Instant::now() < deadline {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                        // Unarchived meanwhile: it is wanted again.
                        if matches!(mgr.ctx.store.session_get(&sid), Ok(Some(s)) if s.archived_at.is_some()) {
                            remove_worktree(&sid, &wt).await;
                        }
                    });
                } else {
                    remove_worktree(session_id, &wt).await;
                }
            }
        } else if let Some(wt) = &s.worktree {
            let ws = self
                .ctx
                .store
                .workspace_get(&s.workspace_id)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            if let Some(ws) = ws {
                if let Err(e) = crate::worktree::ensure(Path::new(&ws.path), wt).await {
                    tracing::warn!(session = session_id, "{e:#}");
                }
            }
        }
        self.ctx
            .store
            .session_set_archived(session_id, archived.then(now_ms))
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let s = self.get(session_id)?;
        self.ctx.bus.publish(BusMsg::SessionChanged(s.clone()));
        if archived {
            crate::notes::session_archived(&self.ctx, session_id);
        }
        Ok(s)
    }

    /// Start an ended or failed session again, with the conversation its
    /// agent kept (`session/load`, as after a host restart). An archived one
    /// is unarchived first, which brings its worktree back from its branch.
    /// A session that is live already is returned as it is, so two devices
    /// asking at once both get it.
    pub async fn resume(self: &Arc<Self>, session_id: &str) -> Result<Session, RpcError> {
        let s = self.get(session_id)?;
        if !s.state.is_terminal() {
            return Ok(s);
        }
        if self.handle(session_id).is_some() {
            // Ended for everyone, with its agent still saying what was worth
            // keeping (or stopping).
            return Err(RpcError::invalid_state(
                "the session is still finishing; try again in a moment",
            ));
        }
        // Handed to an agent that then could not start (it was signed out,
        // say): there is no conversation of its own to load, but the host
        // still owes it the brief of the old one, so it starts as it would have.
        let owed_brief = s.acp_session_id.is_none()
            && self.ctx.store.session_brief_seq(session_id).ok().flatten().is_some();
        if s.acp_session_id.is_none() && !owed_brief {
            return Err(RpcError::invalid_state(
                "the session stopped before its agent started, so there is no conversation to resume; start a new session",
            ));
        }
        let ws = self
            .ctx
            .store
            .workspace_get(&s.workspace_id)
            .map_err(|e| RpcError::internal(e.to_string()))?
            .ok_or_else(|| RpcError::invalid_state("the session's workspace was removed"))?;
        if s.archived_at.is_some() {
            self.set_archived(session_id, false).await?;
        }
        // `starting` here, not when the actor gets to it: whoever asked sees
        // it at once, and a second request finds the session live.
        let s = self
            .ctx
            .set_state(session_id, SessionState::Starting, Some("resuming"), None)
            .map_err(|e| RpcError::invalid_state(e.to_string()))?;
        let mode = if owed_brief { StartMode::Handoff } else { StartMode::Resume };
        self.spawn_actor(s.clone(), ws, mode);
        Ok(s)
    }

    /// How a login is named to people: "Claude Code", "Claude Code · Work".
    fn login_name(agent: AgentKind, profile: Option<&AgentProfile>) -> String {
        match profile {
            Some(p) => format!("{} · {}", agent.display_name(), p.name),
            None => agent.display_name().to_string(),
        }
    }

    /// `session.handoff`: carry the session on with another agent, or
    /// another login of its agent. The session stays what it is (its files,
    /// branch, waiting messages, approval mode and log); its agent is
    /// stopped and the new one starts a conversation of its own, which the
    /// host opens with a brief of what came before (see [`crate::handoff`]).
    ///
    /// Not while a turn runs: stopping it is the user's to do, since what it
    /// was changing is left half done. An ended or failed session is started
    /// again by this, which is the way out for one whose agent can no longer
    /// run (signed out, out of quota).
    pub async fn handoff(self: &Arc<Self>, p: SessionHandoffParams, origin: &str) -> Result<Session, RpcError> {
        let internal = |e: anyhow::Error| RpcError::internal(e.to_string());
        let sid = p.session_id.as_str();
        let s = self.get(sid)?;
        if p.agent == AgentKind::Fake && !self.ctx.cfg.enable_fake_agent {
            return Err(RpcError::new(jsonrpc::codes::UNAVAILABLE, "the fake agent is not enabled on this host"));
        }
        let profile = self.profile_of(p.agent, p.profile_id.as_deref())?;
        let profile_id = profile.as_ref().map(|x| x.profile_id.clone());
        let to_name = Self::login_name(p.agent, profile.as_ref());
        if s.agent == p.agent && s.profile_id == profile_id {
            return Err(RpcError::invalid_state(format!("the session already runs with {to_name}")));
        }
        match s.state {
            SessionState::Created | SessionState::Starting => {
                return Err(RpcError::invalid_state("the session is still starting; try again in a moment"))
            }
            SessionState::Running | SessionState::WaitingApproval => {
                return Err(RpcError::invalid_state(
                    "stop the current turn before handing the session to another agent",
                ))
            }
            SessionState::Idle | SessionState::Ended | SessionState::Failed => {}
        }
        // The agent to be: one that cannot start would only fail the session.
        let mut status = agents::status_for(p.agent, profile.as_ref(), &self.ctx.cfg);
        self.ctx.models.adjust_status(&mut status);
        if !status.installed || (status.problem.is_some() && status.logged_in) {
            let why = status.problem.clone().unwrap_or_else(|| "it is not installed".into());
            return Err(RpcError::new(jsonrpc::codes::UNAVAILABLE, format!("{to_name} cannot take over: {why}")));
        }
        if !status.logged_in {
            return Err(RpcError::new(
                jsonrpc::codes::UNAVAILABLE,
                format!("{to_name} is not signed in; sign it in, then hand the session over"),
            ));
        }
        let ws = self
            .ctx
            .store
            .workspace_get(&s.workspace_id)
            .map_err(internal)?
            .ok_or_else(|| RpcError::invalid_state("the session's workspace was removed"))?;

        // One handoff of a session at a time.
        struct Handing<'a>(&'a SessionManager, &'a str);
        impl Drop for Handing<'_> {
            fn drop(&mut self) {
                self.0.handing_over.lock().unwrap().remove(self.1);
            }
        }
        if !self.handing_over.lock().unwrap().insert(sid.to_string()) {
            return Err(RpcError::invalid_state("the session is being handed over already"));
        }
        let _handing = Handing(self, sid);

        if s.archived_at.is_some() {
            self.set_archived(sid, false).await?;
        }
        // Stop the agent it has. The actor leaves the session's state alone,
        // as when the host stops.
        if let Some(h) = self.handle(sid) {
            if s.state.is_terminal() {
                return Err(RpcError::invalid_state("the session is still finishing; try again in a moment"));
            }
            h.send(Cmd::Shutdown);
            let deadline = Instant::now() + HANDOFF_STOP_TIMEOUT;
            while self.handle(sid).is_some() {
                if Instant::now() >= deadline {
                    return Err(RpcError::new(
                        jsonrpc::codes::UNAVAILABLE,
                        format!("{} did not stop in time; try again", s.agent.display_name()),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        // As it is now: a waiting message may have started a turn just as
        // the agent was told to stop, and that turn went with it.
        let s = self.get(sid)?;
        if matches!(s.state, SessionState::Running | SessionState::WaitingApproval) {
            let _ = self.ctx.append(
                sid,
                EventType::TurnEnd,
                json!({"stop_reason": "interrupted", "host_reason": "the session was handed to another agent during the turn"}),
            );
        }
        let old_profile = match s.profile_id.as_deref() {
            Some(id) => self.ctx.store.profile_get(id).ok().flatten(),
            None => None,
        };
        let from = json!({
            "agent": s.agent,
            "profile_id": s.profile_id,
            "name": Self::login_name(s.agent, old_profile.as_ref()),
        });
        let to = json!({"agent": p.agent, "profile_id": profile_id, "name": to_name});
        self.ctx.store.session_handoff(sid, p.agent, profile_id.as_deref()).map_err(internal)?;
        let ev = self
            .ctx
            .append(sid, EventType::AgentChanged, json!({"from": from, "to": to, "device": origin}))
            .map_err(internal)?;
        // Everything up to here was said to another agent: the new one is
        // told of it with its first message.
        self.ctx.store.session_set_brief_seq(sid, Some(ev.seq)).map_err(internal)?;
        self.ctx.audit.log("session.handoff", json!({"session_id": sid, "from": from, "to": to, "by": origin}));
        // `starting` here, as for a resume: whoever asked sees it at once.
        let s = self
            .ctx
            .set_state(sid, SessionState::Starting, Some("handing over"), None)
            .map_err(|e| RpcError::invalid_state(e.to_string()))?;
        self.spawn_actor(s.clone(), ws, StartMode::Handoff);
        Ok(s)
    }

    /// Give a session a title of its own, or clear it (`None` or blank).
    pub fn rename(&self, session_id: &str, title: Option<&str>) -> Result<Session, RpcError> {
        self.get(session_id)?;
        let title = title.map(str::trim).filter(|t| !t.is_empty());
        if title.is_some_and(|t| t.chars().count() > agenthost_proto::MAX_SESSION_TITLE) {
            return Err(RpcError::invalid_params(format!(
                "a session title has at most {} characters",
                agenthost_proto::MAX_SESSION_TITLE
            )));
        }
        self.ctx
            .store
            .session_set_title(session_id, title)
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let s = self.get(session_id)?;
        self.ctx.bus.publish(BusMsg::SessionChanged(s.clone()));
        Ok(s)
    }

    /// Pin or unpin a session. Pinning a pinned one keeps its place.
    pub fn set_pinned(&self, session_id: &str, pinned: bool) -> Result<Session, RpcError> {
        let s = self.get(session_id)?;
        let at = match (pinned, s.pinned_at) {
            (true, Some(at)) => Some(at),
            (true, None) => Some(now_ms()),
            (false, _) => None,
        };
        if at != s.pinned_at {
            self.ctx
                .store
                .session_set_pinned(session_id, at)
                .map_err(|e| RpcError::internal(e.to_string()))?;
        }
        let s = self.get(session_id)?;
        self.ctx.bus.publish(BusMsg::SessionChanged(s.clone()));
        Ok(s)
    }

    /// `session.set_approval_mode`. The first Run everything on this host
    /// needs `confirmed` (the client shows its warning, then asks again);
    /// after that it just switches.
    pub fn set_approval_mode(&self, p: &SessionApprovalModeParams) -> Result<Session, RpcError> {
        let s = self.get(&p.session_id)?;
        if s.automation_id.is_some() && !p.mode.is_ask() {
            return Err(RpcError::invalid_state("a run of an automation asks as its automation says"));
        }
        if p.mode == ApprovalMode::RunEverything && s.approval_mode != p.mode {
            let key = crate::mcp::RUN_EVERYTHING_CONFIRMED_KEY;
            let confirmed = self.ctx.store.setting_get::<bool>(key).ok().flatten().unwrap_or(false);
            if !confirmed && !p.confirmed {
                return Err(RpcError::new(
                    agenthost_proto::jsonrpc::codes::CONFIRMATION_REQUIRED,
                    "confirm running everything without asking first",
                ));
            }
            if !confirmed {
                self.ctx.store.setting_set(key, &true).map_err(|e| RpcError::internal(e.to_string()))?;
            }
        }
        if s.approval_mode != p.mode {
            self.ctx
                .store
                .session_set_approval_mode(&p.session_id, p.mode)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            self.ctx.audit.log("session.approval_mode", json!({"session_id": p.session_id, "mode": p.mode}));
        }
        let s = self.get(&p.session_id)?;
        self.ctx.bus.publish(BusMsg::SessionChanged(s.clone()));
        Ok(s)
    }

    /// Record a prompt (once per prompt id) and hand it to the actor.
    pub fn prompt(
        &self,
        p: SessionPromptParams,
        origin: &str,
    ) -> Result<SessionPromptResult, RpcError> {
        let s = self.get(&p.session_id)?;
        if s.state.is_terminal() {
            return Err(RpcError::invalid_state(format!("session is {}", s.state)));
        }
        if p.text.trim().is_empty() && p.attachments.is_empty() {
            return Err(RpcError::invalid_params("empty prompt"));
        }
        if p.attachments.len() > MAX_ATTACHMENTS_PER_PROMPT {
            return Err(RpcError::invalid_params(format!(
                "at most {MAX_ATTACHMENTS_PER_PROMPT} attachments per message"
            )));
        }
        // Before anything is recorded: a prompt no agent will get is refused.
        let h = self
            .handle(&p.session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        let mut attachments = vec![];
        for id in &p.attachments {
            // The session's kept copy too: a message that was not sent can be
            // sent again with its pictures.
            match self.ctx.uploads.get_for(&p.session_id, id) {
                Ok((a, _)) => attachments.push(a),
                // A retried prompt whose files were already handed over.
                Err(e) => {
                    if let Ok(Some(seq)) = self.ctx.store.prompt_seq(&p.session_id, &p.prompt_id) {
                        return Ok(SessionPromptResult {
                            seq,
                            accepted: false,
                        });
                    }
                    return Err(e);
                }
            }
        }
        let mut payload = json!({"text": p.text, "prompt_id": p.prompt_id, "device": origin, "tracked": true});
        if !attachments.is_empty() {
            payload["attachments"] = serde_json::to_value(&attachments).unwrap();
        }
        let ev = match self
            .ctx
            .store
            .append_prompt(&p.session_id, &p.prompt_id, payload, MAX_QUEUED_PROMPTS)
            .map_err(|e| RpcError::internal(e.to_string()))?
        {
            PromptAppend::New(ev) => ev,
            PromptAppend::Known(seq) => {
                return Ok(SessionPromptResult {
                    seq,
                    accepted: false,
                })
            }
            PromptAppend::Full => {
                return Err(RpcError::invalid_state(format!(
                    "{MAX_QUEUED_PROMPTS} messages are already waiting for the agent; remove one, or wait for it to catch up"
                )))
            }
        };
        let seq = ev.seq;
        // Prompt attachments stay with the session so clients can show images
        // again and editing a sent prompt preserves its attached files.
        for a in attachments.iter().filter(|a| self.ctx.uploads.get(&a.attachment_id).is_ok()) {
            if let Err(e) = self.ctx.uploads.keep(&p.session_id, &a.attachment_id) {
                tracing::warn!(session = %p.session_id, "keep {}: {e}", a.attachment_id);
            }
        }
        self.ctx.bus.publish(BusMsg::Event(ev));
        // Until the agent names it, a session is named by its first message
        // (kept under a title the user gives it, for if they clear theirs).
        let t = title::from_prompt(&p.text).or_else(|| attachments.first().and_then(|a| title::from_prompt(&a.name)));
        if let Some(t) = t {
            match self.ctx.store.session_set_auto_title(&p.session_id, &t, TitleSource::Prompt) {
                Ok(true) => self.ctx.publish_session(&p.session_id),
                Ok(false) => {}
                Err(e) => tracing::warn!(session = %p.session_id, "title from the first message: {e:#}"),
            }
        }
        let sent = h.send(Cmd::Prompt {
            seq,
            text: p.text,
            attachments,
        });
        if !sent {
            // The session stopped meanwhile.
            self.ctx.drop_prompts(&p.session_id, &[seq], "ended");
            return Err(RpcError::invalid_state("session is not running"));
        }
        Ok(SessionPromptResult {
            seq,
            accepted: true,
        })
    }

    /// Change one of the agent's settings for a live session, and remember
    /// the choice for the next session with the same login.
    pub async fn set_config(&self, p: SessionSetConfigParams) -> Result<Session, RpcError> {
        let s = self.get(&p.session_id)?;
        if s.state.is_terminal() {
            return Err(RpcError::invalid_state(format!(
                "session is {}; start a new session to change its settings",
                s.state
            )));
        }
        let Some(opt) = s.config_options.iter().find(|o| o.id == p.config_id) else {
            return Err(RpcError::invalid_params(format!(
                "{} has no setting {} in this session",
                s.agent.display_name(),
                p.config_id
            )));
        };
        if !opt.options.iter().any(|v| v.value == p.value) {
            let choices: Vec<&str> = opt.options.iter().map(|v| v.value.as_str()).collect();
            return Err(RpcError::invalid_params(format!(
                "{} is not a choice for {}; pick one of: {}",
                p.value,
                opt.name,
                choices.join(", ")
            )));
        }
        let h = self
            .handle(&p.session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        let (tx, rx) = oneshot::channel();
        h.send(Cmd::SetConfig {
            config_id: p.config_id,
            value: p.value,
            reply: tx,
        });
        await_reply(rx).await
    }

    /// Ask a side question in a fork of the conversation; returns its side id
    /// at once, the answer follows as `side.*` events.
    pub async fn side_ask(&self, p: SessionSideAskParams) -> Result<SessionSideAskResult, RpcError> {
        let s = self.get(&p.session_id)?;
        if s.state.is_terminal() {
            return Err(RpcError::invalid_state(format!(
                "session is {}; side questions need a live session",
                s.state
            )));
        }
        if !s.side_questions {
            return Err(RpcError::invalid_state(format!(
                "{} can't answer side questions (it can't fork a conversation)",
                s.agent.display_name()
            )));
        }
        if p.text.trim().is_empty() {
            return Err(RpcError::invalid_params("empty question"));
        }
        let h = self
            .handle(&p.session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        let (tx, rx) = oneshot::channel();
        h.send(Cmd::SideAsk {
            side_id: p.side_id,
            text: p.text,
            reply: tx,
        });
        Ok(SessionSideAskResult {
            side_id: await_reply(rx).await?,
        })
    }

    /// Take back a message that is still waiting for the agent.
    pub async fn remove_prompt(&self, p: SessionPromptRemoveParams) -> Result<(), RpcError> {
        self.get(&p.session_id)?;
        let h = self
            .handle(&p.session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        let (tx, rx) = oneshot::channel();
        h.send(Cmd::RemovePrompt {
            seq: p.prompt_seq,
            reply: tx,
        });
        await_reply(rx).await
    }

    /// Inspect whether a sent prompt can be edited in-place and whether
    /// workspace files changed since its pre-turn git checkpoint.
    pub async fn edit_preview(
        &self,
        p: SessionEditPreviewParams,
    ) -> Result<SessionEditPreview, RpcError> {
        let s = self.get(&p.session_id)?;
        if self.handle(&p.session_id).is_none() {
            return Ok(SessionEditPreview {
                can_edit: false,
                reason: Some("session is not running".into()),
                has_checkpoint: false,
                files_changed: false,
                changed_files: 0,
            });
        }
        let plan = match resolve_edit_plan(&self.ctx.store, &s, p.prompt_seq)? {
            Ok(plan) => plan,
            Err(reason) => {
                return Ok(SessionEditPreview {
                    can_edit: false,
                    reason: Some(reason),
                    has_checkpoint: false,
                    files_changed: false,
                    changed_files: 0,
                });
            }
        };
        if let (Some(wt), Some((head_commit, tree_sha))) = (&s.worktree, &plan.file_checkpoint) {
            let dir = Path::new(&wt.path);
            if dir.join(".git").exists() {
                if let Ok(diff) =
                    crate::worktree::diff_checkpoint(dir, head_commit, tree_sha).await
                {
                    return Ok(SessionEditPreview {
                        can_edit: true,
                        reason: None,
                        has_checkpoint: true,
                        files_changed: diff.files_changed,
                        changed_files: diff.changed_files,
                    });
                }
            }
        }
        Ok(SessionEditPreview {
            can_edit: true,
            reason: None,
            has_checkpoint: false,
            files_changed: false,
            changed_files: 0,
        })
    }

    /// Rewind a live session to before a sent prompt, optionally restoring
    /// pre-turn workspace files, and submit the replacement prompt.
    pub async fn edit_prompt(
        &self,
        p: SessionEditPromptParams,
        origin: &str,
    ) -> Result<SessionPromptResult, RpcError> {
        let s = self.get(&p.session_id)?;
        if s.state.is_terminal() {
            return Err(RpcError::invalid_state(format!("session is {}", s.state)));
        }
        if matches!(s.state, SessionState::Created | SessionState::Starting) {
            return Err(RpcError::invalid_state("session is still starting"));
        }
        if p.text.trim().is_empty() && p.attachments.is_empty() {
            return Err(RpcError::invalid_params("empty prompt"));
        }
        if p.attachments.len() > MAX_ATTACHMENTS_PER_PROMPT {
            return Err(RpcError::invalid_params(format!(
                "at most {MAX_ATTACHMENTS_PER_PROMPT} attachments per message"
            )));
        }
        if let Ok(Some(seq)) = self.ctx.store.prompt_seq(&p.session_id, &p.prompt_id) {
            return Ok(SessionPromptResult {
                seq,
                accepted: false,
            });
        }
        let h = self
            .handle(&p.session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        let mut attachments = vec![];
        for id in &p.attachments {
            let (a, _) = self.ctx.uploads.get_for(&p.session_id, id)?;
            attachments.push(a);
        }
        if let Err(reason) = resolve_edit_plan(&self.ctx.store, &s, p.prompt_seq)? {
            return Err(RpcError::invalid_state(reason));
        }
        let (tx, rx) = oneshot::channel();
        let sent = h.send(Cmd::EditPrompt(Box::new(PendingEdit {
            prompt_seq: p.prompt_seq,
            prompt_id: p.prompt_id,
            text: p.text,
            attachments,
            origin: origin.to_string(),
            restore_files: p.restore_files,
            reply: tx,
        })));
        if !sent {
            return Err(RpcError::invalid_state("session is not running"));
        }
        await_reply(rx).await
    }

    /// Send the waiting messages of a session whose queue is paused.
    pub fn resume_queue(&self, session_id: &str) -> Result<(), RpcError> {
        self.get(session_id)?;
        let h = self
            .handle(session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        h.send(Cmd::ResumeQueue);
        Ok(())
    }

    pub fn cancel(&self, session_id: &str) -> Result<(), RpcError> {
        self.get(session_id)?;
        let h = self
            .handle(session_id)
            .ok_or_else(|| RpcError::invalid_state("session is not running"))?;
        h.send(Cmd::Cancel);
        Ok(())
    }

    /// End a session and wait (up to 15s) until its agent has stopped.
    pub async fn end(&self, session_id: &str) -> Result<(), RpcError> {
        let s = self.get(session_id)?;
        if s.state.is_terminal() {
            return Ok(());
        }
        match self.handle(session_id) {
            Some(h) => {
                h.send(Cmd::End);
                let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
                while self.handle(session_id).is_some()
                    && tokio::time::Instant::now() < deadline
                {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
            None => {
                self.ctx
                    .set_state(session_id, SessionState::Ended, Some("ended"), None)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                self.ctx.drop_queued(session_id, "ended");
            }
        }
        Ok(())
    }

    pub fn notify_approval(&self, session_id: &str, waiting: bool) {
        if let Some(h) = self.handle(session_id) {
            h.send(Cmd::Approval { waiting });
        }
    }

    fn get(&self, session_id: &str) -> Result<Session, RpcError> {
        self.ctx
            .store
            .session_get(session_id)
            .map_err(|e| RpcError::internal(e.to_string()))?
            .ok_or_else(|| RpcError::not_found(format!("no session {session_id}")))
    }

    /// After a host restart: resume every session that was live.
    pub fn resume_all(self: &Arc<Self>) -> Result<usize> {
        let mut n = 0;
        for s in self.ctx.store.session_list(None)? {
            if s.state.is_terminal() {
                continue;
            }
            let ws = self.ctx.store.workspace_get(&s.workspace_id)?;
            match (ws, &s.acp_session_id) {
                (Some(ws), Some(_)) => {
                    if matches!(
                        s.state,
                        SessionState::Running | SessionState::WaitingApproval
                    ) {
                        let _ = self.ctx.append(
                            &s.session_id,
                            EventType::TurnEnd,
                            json!({"stop_reason": "interrupted", "host_reason": "the host restarted during the turn"}),
                        );
                    }
                    self.spawn_actor(s, ws, StartMode::Resume);
                    n += 1;
                }
                (None, _) => {
                    let _ = self.ctx.set_state(
                        &s.session_id,
                        SessionState::Failed,
                        Some("workspace was removed"),
                        None,
                    );
                    self.ctx.drop_queued(&s.session_id, "ended");
                }
                (Some(_), None) => {
                    let _ = self.ctx.set_state(
                        &s.session_id,
                        SessionState::Failed,
                        Some("the host restarted before the agent session was created"),
                        None,
                    );
                    self.ctx.drop_queued(&s.session_id, "ended");
                }
            }
        }
        Ok(n)
    }

    /// Stop every actor, leaving state as is so the next start resumes.
    pub fn shutdown(&self) {
        for h in self.live.lock().unwrap().values() {
            h.send(Cmd::Shutdown);
        }
    }

    /// Stop every agent, wait (up to `timeout`) for them to exit, then remove
    /// sandbox placeholders this host run left in workspaces. Each session's
    /// own sweep skips a workspace while other sessions there are live, which
    /// at shutdown is all of them.
    pub async fn shutdown_and_wait(&self, timeout: Duration) {
        self.shutdown();
        let deadline = Instant::now() + timeout;
        while self.live_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if self.live_count() > 0 {
            return; // still running: their placeholders are still mounted
        }
        if let Ok(list) = self.ctx.store.workspace_list() {
            // Quick tasks' folders are swept by their own sessions.
            for w in list.into_iter().filter(|w| w.kind != WorkspaceKind::Scratch) {
                sandbox::sweep_mount_points(Path::new(&w.path), self.started_at);
            }
        }
    }

    pub fn live_count(&self) -> usize {
        self.live.lock().unwrap().len()
    }

    /// How many live sandboxes share `folder` (a workspace outside git).
    pub fn folder_users(&self, folder: &Path) -> usize {
        self.folders.users(folder)
    }
}

async fn await_reply<T>(rx: oneshot::Receiver<Result<T, RpcError>>) -> Result<T, RpcError> {
    match tokio::time::timeout(REPLY_TIMEOUT, rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err(RpcError::invalid_state("the session ended")),
        Err(_) => Err(RpcError::new(
            jsonrpc::codes::UNAVAILABLE,
            "the agent did not answer in time; try again",
        )),
    }
}

/// The settings key for a login's last choice of a session setting.
fn config_choice_key(agent: AgentKind, profile_id: Option<&str>, config_id: &str) -> String {
    format!(
        "config_choice:{}:{}:{config_id}",
        agent.as_str(),
        profile_id.unwrap_or("")
    )
}

/// ACP `availableCommands`: the slash commands the agent takes, skills
/// included. Names a client could not offer after a "/" are left out, and
/// what is kept is cut to a size worth sending to every client.
pub fn parse_commands(v: &Value) -> Vec<SessionCommand> {
    const MOST: usize = 500;
    fn line(s: &str, most: usize) -> String {
        let l = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        if l.chars().count() > most {
            let mut cut: String = l.chars().take(most - 1).collect();
            cut.push('…');
            cut
        } else {
            l.to_string()
        }
    }
    let mut out: Vec<SessionCommand> = vec![];
    for c in v.as_array().map(Vec::as_slice).unwrap_or_default() {
        let name = c["name"].as_str().unwrap_or_default().trim().trim_start_matches('/');
        if name.is_empty()
            || name.chars().count() > 100
            || name.chars().any(|ch| ch.is_whitespace() || ch.is_control())
            || out.iter().any(|o| o.name == name)
        {
            continue;
        }
        out.push(SessionCommand {
            name: name.to_string(),
            description: line(c["description"].as_str().unwrap_or_default(), 300),
            hint: c["input"]["hint"].as_str().map(|h| line(h, 100)).filter(|h| !h.is_empty()),
        });
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// ACP `configOptions`: the `select` ones (grouped choices flattened), less
/// the permission mode, which the host sets. `None` when there are none.
pub fn parse_config_options(v: &Value) -> Option<Vec<SessionConfigOption>> {
    let list = v.as_array()?;
    let mut out = vec![];
    for o in list {
        if o["type"].as_str().unwrap_or("select") != "select" {
            continue;
        }
        let (Some(id), Some(current)) = (o["id"].as_str(), o["currentValue"].as_str()) else {
            continue;
        };
        let category = o["category"].as_str().map(str::to_string);
        if category.as_deref() == Some("mode") || id == "mode" {
            continue;
        }
        let mut options = vec![];
        fn flatten(items: &Value, out: &mut Vec<SessionConfigValue>) {
            for it in items.as_array().into_iter().flatten() {
                if it.get("options").is_some() {
                    flatten(&it["options"], out);
                } else if let Some(value) = it["value"].as_str() {
                    out.push(SessionConfigValue {
                        value: value.to_string(),
                        name: it["name"].as_str().unwrap_or(value).to_string(),
                        description: it["description"].as_str().map(str::to_string),
                    });
                }
            }
        }
        flatten(&o["options"], &mut options);
        out.push(SessionConfigOption {
            id: id.to_string(),
            name: o["name"].as_str().unwrap_or(id).to_string(),
            description: o["description"].as_str().map(str::to_string),
            category,
            current_value: current.to_string(),
            options,
        });
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Network hooks for this session's egress proxy
// ---------------------------------------------------------------------------

/// Let a session reach `host:port` from now on, and tell the clients.
pub fn allow_host(ctx: &Ctx, session_id: &str, host: &str, port: u16) -> anyhow::Result<()> {
    if ctx.store.session_allow_host(session_id, &format!("{host}:{port}"))? {
        if let Some(s) = ctx.store.session_get(session_id)? {
            ctx.bus.publish(BusMsg::SessionChanged(s));
        }
    }
    Ok(())
}

struct SessionNet {
    ctx: Arc<Ctx>,
    session_id: String,
    workspace_id: String,
    agent_hosts: Vec<String>,
}

impl ProxyHooks for SessionNet {
    fn allowed_hosts(&self) -> Vec<String> {
        let mut hosts = self.agent_hosts.clone();
        if let Ok(Some(ws)) = self.ctx.store.workspace_get(&self.workspace_id) {
            hosts.extend(sandbox::profile_hosts(&ws.network));
        }
        if let Ok(Some(s)) = self.ctx.store.session_get(&self.session_id) {
            hosts.extend(s.allowed_hosts);
        }
        hosts
    }
    fn ask(&self, host: &str, port: u16) -> Option<futures::future::BoxFuture<'static, crate::proxy::Asked>> {
        let gw = self.ctx.gateway.get()?.clone();
        let ctx = self.ctx.clone();
        let sid = self.session_id.clone();
        let host = host.to_string();
        Some(Box::pin(async move {
            let a = gw.ask_network(&sid, &host, port).await;
            if a == crate::proxy::Asked::Allowed {
                if let Err(e) = allow_host(&ctx, &sid, &host, port) {
                    tracing::warn!(session = %sid, host, "could not keep the allowed host: {e}");
                }
            }
            a
        }))
    }
    fn on_denied(&self, host: &str, port: u16, reason: &str) {
        let _ = self.ctx.append(
            &self.session_id,
            EventType::NetDenied,
            json!({"host": host, "port": port, "reason": reason, "workspace_id": self.workspace_id}),
        );
    }
    fn gateway_socket(&self) -> Option<PathBuf> {
        self.ctx.gateway.get().map(|g| g.socket_path())
    }
}

// ---------------------------------------------------------------------------
// Actor
// ---------------------------------------------------------------------------

type TurnFuture = Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send>>;

struct ToolInfo {
    signature: String,
    is_mcp: bool,
    title: String,
    finished: bool,
    /// Output streamed outside `content` (Codex: `_meta.terminal_output_delta`).
    streamed: String,
    /// The `tool.call` event is written once the arguments are known.
    recorded: bool,
    kind: Value,
    raw_input: Value,
    locations: Value,
    /// The agent's own name for the tool (Claude: `_meta.claudeCode.toolName`).
    tool_name: Option<String>,
    /// The subagent call this call was made inside
    /// (Claude: `_meta.claudeCode.parentToolUseId`); later updates of a call
    /// can lose it, so the first one seen is kept.
    parent: Option<String>,
}

/// `_meta.claudeCode.parentToolUseId` of an update: the subagent's
/// `Agent`/`Task` call that produced it, if a subagent did.
fn parent_tool_use_id(u: &Value) -> Option<String> {
    u["_meta"]["claudeCode"]["parentToolUseId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Whether a tool starts a subagent (Claude Code's `Agent`, formerly `Task`).
fn is_subagent_tool(name: Option<&str>) -> bool {
    matches!(name, Some("Agent" | "Task"))
}

/// `{description, agent_type, prompt}` of a subagent call, from its input.
fn subagent_info(raw_input: &Value) -> Value {
    let mut o = serde_json::Map::new();
    for (from, to) in [
        ("description", "description"),
        ("subagent_type", "agent_type"),
        ("prompt", "prompt"),
    ] {
        if let Some(v) = raw_input[from].as_str() {
            o.insert(to.into(), json!(v));
        }
    }
    Value::Object(o)
}

struct Running {
    child: Child,
    conn: Arc<AcpConn>,
    incoming: mpsc::Receiver<Incoming>,
    _proxy: EgressProxy,
    /// Its memory group, where the host keeps them.
    group: Option<crate::cgroups::Group>,
}

struct Queued {
    seq: i64,
    text: String,
    attachments: Vec<Attachment>,
}

fn resource_link(uri: &str, a: &Attachment) -> Value {
    json!({"type": "resource_link", "uri": uri, "name": a.name, "mimeType": a.mime, "size": a.size})
}

fn is_text_mime(m: &str) -> bool {
    m.starts_with("text/") || m == "application/json"
}

fn human_size(b: u64) -> String {
    if b >= 1024 * 1024 {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    } else if b >= 1024 {
        format!("{} KB", b / 1024)
    } else {
        format!("{b} bytes")
    }
}

/// Where a session's attached files are staged: beside its temp folder, not
/// in it. The agent reads them (the sandbox allows it, see
/// [`crate::sandbox::policy_for`]) and cannot write the folder, so it can't
/// put a symlink where the host is about to write — the same arrangement as
/// the generated config in `<temp>.cfg`.
pub fn attach_dir(temp_dir: &Path) -> PathBuf {
    temp_dir.with_extension("att")
}

/// Copy an upload to `dir/name` (or `dir/name (2).ext`, and so on, if that
/// name is taken) and hand back the path and the open file, rewound.
///
/// The folder is the host's, outside every sandbox's write set and
/// read-only inside this one, so nothing of the agent's is in the way. The
/// write is still `O_CREAT|O_EXCL|O_NOFOLLOW`, which refuses to follow a
/// symlink of any kind (a dangling one included, which is what `exists()`
/// reports as free), and the read-back comes from that same descriptor
/// rather than the path, so the file the agent is told about is always the
/// file the host wrote.
fn stage_attachment(dir: &Path, name: &str, src: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::os::unix::fs::OpenOptionsExt;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut last = None;
    for i in 1..100 {
        let path = if i == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({i}){ext}"))
        };
        let open = std::fs::OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path);
        match open {
            Ok(mut dest) => {
                let mut from = std::fs::File::open(src)?;
                std::io::copy(&mut from, &mut dest)?;
                use std::io::Seek;
                dest.rewind()?;
                return Ok((path, dest));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free name for the attachment")))
}

struct Actor {
    ctx: Arc<Ctx>,
    session: Session,
    workspace: Workspace,
    spec: AgentSpec,
    rx: mpsc::UnboundedReceiver<Cmd>,
    /// What woke a session that was waiting without an agent (see
    /// [`Actor::wait_to_be_needed`]): the main loop's first command.
    woken_by: Option<Cmd>,
    state: SessionState,
    temp_dir: PathBuf,
    agent: Option<Running>,
    /// Prompts waiting for the agent, oldest first. The store has the same
    /// list (`prompt_ids.status`), which is what survives a restart.
    queue: VecDeque<Queued>,
    /// The queue is held back (`Session::queue_paused`): the turn before it
    /// did not finish, or the host restarted.
    paused: bool,
    /// Start the queue's first prompt although it is held back: a message
    /// sent while it was.
    run_next: bool,
    /// The agent's `promptCapabilities` from `initialize`.
    prompt_caps: Value,
    turn: Option<TurnFuture>,
    turn_prompt_seq: i64,
    cancel_deadline: Option<Instant>,
    cancel_requested: bool,
    host_cancel_reason: Option<String>,
    /// Text being streamed: (event kind, accumulated text).
    buf: Option<(EventType, String)>,
    /// When text last streamed in; out of a turn, it is written out once it settles.
    streamed_at: Option<Instant>,
    /// What each running subagent is saying, by its parent tool call id, in
    /// the order the subagents first spoke; kept apart from `buf`, since
    /// parallel subagents interleave with each other and the main agent.
    sub_bufs: Vec<(String, String)>,
    tools: HashMap<String, ToolInfo>,
    failures: HashMap<String, usize>,
    /// Ignore `session/update` while the agent replays history on load.
    loading: bool,
    /// When this actor started the agent (for the mount-point sweep).
    started_at: std::time::SystemTime,
    /// For tasks that wait on the agent's answers and report back.
    self_tx: mpsc::UnboundedSender<Cmd>,
    folders: Arc<sandbox::SharedFolders>,
    /// The shared folder this actor's sandbox counts as a user of.
    shared_folder: Option<PathBuf>,
    /// The workspace's own folder (the session works in its worktree when
    /// it has one, or its quick-task folder).
    repo_path: PathBuf,
    /// Side conversations (`/btw`), by side id.
    sides: HashMap<String, Side>,
    /// The fork's ACP session id → side id.
    side_routes: HashMap<String, String>,
    /// The agent can close a conversation (`session/close`).
    can_close: bool,
    /// The agent has been asked for a title since this actor started (once is enough).
    title_asked: bool,
    /// The title being asked for.
    title_ask: Option<TitleAsk>,
    /// The agent's conversation is new (not resumed): its next turn includes
    /// the workspace's memory brief and topic index.
    memory_due: bool,
    /// Whether the host has injected `<workspace-memory>` or `<session-handoff>`
    /// into the current ACP conversation. When true, the agent's own
    /// `session_info_update` titles are ignored so its auto-titler cannot name
    /// the session after our injected context instead of the user's prompt.
    context_injected: bool,
    /// This start's MCP gateway address (`…/s/<token>/mcp`), registered
    /// before the agent's config is written: model gateways use it too.
    gateway_url: Option<String>,
    /// Whether the active turn has streamed any output or tool call yet.
    turn_had_output: bool,
    /// Invisible git tree snapshot taken right before the current turn started,
    /// attached to an ACP `cursor_update` emitted before the turn produces output.
    pre_turn_checkpoint: Option<crate::worktree::Checkpoint>,
    /// Event `seq` immediately preceding the current turn's `prompt` event.
    pre_turn_cutoff_seq: i64,
    /// Latest `usage_update` context window snapshot during the active turn.
    turn_context_used: Option<u64>,
    turn_context_size: Option<u64>,
    turn_cost_usd: Option<f64>,
    /// An in-place prompt edit waiting for an active turn to cancel before rewinding.
    pending_edit: Option<PendingEdit>,
    /// The active turn began with the brief of a conversation this agent
    /// did not have (`sessions.brief_seq`); owed until the turn gets through.
    brief_sent: bool,
}

/// Asking the agent for a title, in a conversation of its own that no client
/// sees: no tools, no connectors, just the session's first message.
struct TitleAsk {
    /// Tells this ask's answers from an earlier one's (before a restart).
    id: u64,
    /// The conversation, once it exists.
    acp_id: Option<String>,
    /// The message asking for the title.
    prompt: String,
    /// The answer so far.
    text: String,
}

/// A side conversation: a fork of the session the agent answers in.
struct Side {
    acp_id: Option<String>,
    /// A question is being answered.
    busy: bool,
    /// The question waiting for the fork to exist.
    pending: Option<String>,
    /// The answer streamed so far.
    text: String,
}

enum Exit {
    Ended,
    Failed(String, Value),
    Shutdown,
}

/// A quick task's own folder. Kept after the session ends, with whatever the
/// agent left there.
pub fn scratch_folder(ctx: &Ctx, session_id: &str) -> PathBuf {
    ctx.cfg.scratch_dir().join(session_id)
}

/// A session's temp folder (its agent's `TMPDIR`), deleted when it ends.
/// Short, so Unix socket paths inside it stay under their length limit.
pub fn temp_dir_for(cfg: &crate::config::HostConfig, session_id: &str) -> PathBuf {
    let short: String = session_id.trim_start_matches("ses_").chars().take(10).collect();
    cfg.runtime_dir.join(format!("s{short}"))
}

/// The session's agent spec: its profile's login (if it has one and the
/// profile still exists), with every other profile's folder to hide.
fn session_spec(ctx: &Ctx, session: &Session) -> AgentSpec {
    let profiles = ctx.store.profile_list().unwrap_or_default();
    let own = session
        .profile_id
        .as_deref()
        .and_then(|id| profiles.iter().find(|p| p.profile_id == id));
    let mut spec = agents::spec_for(session.agent, own, &ctx.cfg);
    spec.other_logins = profiles
        .iter()
        .filter(|p| Some(p.profile_id.as_str()) != session.profile_id.as_deref())
        .map(|p| PathBuf::from(&p.config_dir))
        .collect();
    spec
}

impl Actor {
    fn new(
        ctx: Arc<Ctx>,
        session: Session,
        workspace: Workspace,
        rx: mpsc::UnboundedReceiver<Cmd>,
        self_tx: mpsc::UnboundedSender<Cmd>,
        folders: Arc<sandbox::SharedFolders>,
    ) -> Self {
        let spec = session_spec(&ctx, &session);
        let mut workspace = workspace;
        let repo_path = PathBuf::from(&workspace.path);
        if workspace.kind == WorkspaceKind::Scratch {
            workspace.path = scratch_folder(&ctx, &session.session_id)
                .display()
                .to_string();
        } else if let Some(wt) = &session.worktree {
            // The same folder of the repository, in the session's worktree.
            let sub = ctx
                .store
                .session_worktree_subdir(&session.session_id)
                .unwrap_or_default();
            let mut p = PathBuf::from(&wt.path);
            if !sub.is_empty() {
                p.push(sub);
            }
            workspace.path = p.display().to_string();
        }
        let temp_dir = temp_dir_for(&ctx.cfg, &session.session_id);
        let state = session.state;
        Actor {
            ctx,
            session,
            workspace,
            spec,
            rx,
            state,
            temp_dir,
            agent: None,
            queue: VecDeque::new(),
            paused: false,
            run_next: false,
            woken_by: None,
            prompt_caps: Value::Null,
            turn: None,
            turn_prompt_seq: 0,
            cancel_deadline: None,
            cancel_requested: false,
            host_cancel_reason: None,
            buf: None,
            streamed_at: None,
            sub_bufs: Vec::new(),
            tools: HashMap::new(),
            failures: HashMap::new(),
            loading: false,
            started_at: std::time::SystemTime::now(),
            self_tx,
            folders,
            shared_folder: None,
            repo_path,
            sides: HashMap::new(),
            side_routes: HashMap::new(),
            can_close: false,
            title_asked: false,
            title_ask: None,
            memory_due: false,
            context_injected: false,
            gateway_url: None,
            turn_had_output: false,
            pre_turn_checkpoint: None,
            pre_turn_cutoff_seq: 0,
            turn_context_used: None,
            turn_context_size: None,
            turn_cost_usd: None,
            pending_edit: None,
            brief_sent: false,
        }
    }

    fn sid(&self) -> String {
        self.session.session_id.clone()
    }

    fn set_state(&mut self, state: SessionState, reason: Option<&str>, extra: Option<Value>) {
        if self.state == state {
            return;
        }
        match self
            .ctx
            .set_state(&self.session.session_id, state, reason, extra)
        {
            Ok(s) => {
                self.state = s.state;
                self.session = s;
            }
            Err(e) => {
                tracing::error!(session = %self.session.session_id, "state change refused: {e}")
            }
        }
    }

    fn append(&self, kind: EventType, payload: Value) {
        if let Err(e) = self.ctx.append(&self.session.session_id, kind, payload) {
            tracing::error!(session = %self.session.session_id, "append event: {e}");
        }
    }

    /// Whether this session's login can be signed in from the app, so a
    /// failure for want of a login can offer it (`sign_in` in its detail).
    fn can_sign_in(&self) -> bool {
        agents::status_for(self.session.agent, self.spec.profile.as_ref(), &self.ctx.cfg).sign_in
    }

    /// After a restart: the prompts that were waiting wait again, held back
    /// (`hold`) until the user says to send them (what they follow did not
    /// finish). Without `hold` they are held back only if they already were.
    fn load_queue(&mut self, hold: bool) {
        let waiting = match self.ctx.store.queued_prompts(&self.session.session_id) {
            Ok(w) => w,
            Err(e) => {
                tracing::error!(session = %self.session.session_id, "read waiting prompts: {e:#}");
                return;
            }
        };
        for e in waiting {
            if self.queue.iter().any(|q| q.seq == e.seq) {
                continue;
            }
            self.queue.push_back(Queued {
                seq: e.seq,
                text: e.payload["text"].as_str().unwrap_or_default().to_string(),
                attachments: serde_json::from_value(e.payload["attachments"].clone()).unwrap_or_default(),
            });
        }
        self.paused = self.session.queue_paused;
        if hold || self.queue.is_empty() {
            self.set_paused(!self.queue.is_empty());
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if !paused {
            self.run_next = false;
        }
        match self.ctx.store.session_set_queue_paused(&self.session.session_id, paused) {
            Ok(true) => self.ctx.publish_session(&self.session.session_id),
            Ok(false) => {}
            Err(e) => tracing::error!(session = %self.session.session_id, "hold the queue back: {e:#}"),
        }
    }

    /// Say of every message a rewind left without a fate that it was not
    /// sent. A message's place in the conversation is where its turn began,
    /// not where it was recorded: one that was held back and answered after a
    /// later message loses its turn when that later message is edited, while
    /// its own `prompt` event (older than the cutoff) stays. Without a
    /// `prompt.dropped` the apps can see, it would show as waiting for ever.
    /// Also mends logs written before drops were recorded after the marker.
    fn close_hidden_fates(&self) {
        let sid = &self.session.session_id;
        let events = match self.ctx.store.events_after(sid, 0, usize::MAX) {
            Ok(e) => e,
            Err(e) => {
                tracing::error!(session = %sid, "read events to close hidden fates: {e:#}");
                return;
            }
        };
        let waiting: std::collections::HashSet<i64> = match self.ctx.store.queued_prompts(sid) {
            Ok(q) => q.iter().map(|e| e.seq).collect(),
            Err(e) => {
                tracing::error!(session = %sid, "read waiting prompts: {e:#}");
                return;
            }
        };
        for (seq, prompt_id, reason) in fateless_prompts(&events) {
            if waiting.contains(&seq) {
                continue;
            }
            self.append(
                EventType::PromptDropped,
                json!({"prompt_seq": seq, "prompt_id": prompt_id, "reason": reason}),
            );
        }
    }

    /// Stop the turn so a waiting edit can rewind. Unlike the user's Stop,
    /// nothing is dropped yet: the edit does that once it has rewound, and if
    /// it fails what waited is held back, not sent after a turn that was cut.
    async fn cancel_for_edit(&mut self) {
        self.cancel_requested = true;
        if let Some(a) = &self.agent {
            let acp_id = self.session.acp_session_id.clone().unwrap_or_default();
            let _ = a
                .conn
                .notify("session/cancel", json!({"sessionId": acp_id}))
                .await;
        }
        if self.cancel_deadline.is_none() {
            self.cancel_deadline = Some(Instant::now() + CANCEL_GRACE);
        }
    }

    /// The waiting prompts will not be sent.
    fn drop_queue(&mut self, reason: &str) {
        let seqs: Vec<i64> = self.queue.drain(..).map(|q| q.seq).collect();
        if !seqs.is_empty() {
            self.ctx.drop_prompts(&self.session.session_id, &seqs, reason);
        }
        self.set_paused(false);
    }

    async fn run(mut self, mode: StartMode) {
        let resume = matches!(mode, StartMode::Resume);
        if matches!(mode, StartMode::Handoff) {
            // What waited for the old agent waits for the new one, held back
            // or not as it was.
            self.load_queue(false);
        }
        if resume {
            self.load_queue(true);
            // A log an older host left with a message whose fate a rewind hid.
            if self.ctx.store.has_event(&self.session.session_id, EventType::SessionRewound).unwrap_or(false) {
                self.close_hidden_fates();
            }
        }
        let exit = if resume && !self.wait_to_be_needed().await {
            Exit::Shutdown
        } else {
            self.run_agent(mode).await
        };
        self.finish(exit).await;
    }

    /// After a host restart, a session with nothing to do does not start its
    /// agent (some 400 MB each, for sessions that may never be used again):
    /// it waits here, idle as far as anyone can tell, until something is
    /// asked of it. `false` if the host stopped first.
    async fn wait_to_be_needed(&mut self) -> bool {
        if self.session.state != SessionState::Idle || !self.queue.is_empty() {
            return true;
        }
        // One that cannot start says so now, as it always has; and one whose
        // worktree is gone gets it back now (you may open its files first).
        let worktree_gone = self.session.worktree.as_ref().is_some_and(|wt| !Path::new(&wt.path).is_dir());
        if worktree_gone || self.can_start().is_err() {
            return true;
        }
        match self.rx.recv().await {
            None | Some(Cmd::Shutdown) => false,
            Some(cmd) => {
                // What it is and may use can have changed while it waited.
                if let Ok(Some(s)) = self.ctx.store.session_get(&self.session.session_id) {
                    self.session = s;
                }
                self.spec = session_spec(&self.ctx, &self.session);
                self.woken_by = Some(cmd);
                true
            }
        }
    }

    async fn run_agent(&mut self, mode: StartMode) -> Exit {
        match self.start(mode).await {
            Ok(()) => self.main_loop().await,
            // The agent was stopped along with the host: resume next start.
            Err(_) if self.ctx.is_stopping() => Exit::Shutdown,
            Err(e) => match e.downcast::<StartFailure>() {
                Ok(f) => Exit::Failed(f.reason, f.detail),
                Err(e) => {
                    let reason = format!("{e:#}");
                    // The agent turned the session down for want of a login.
                    let detail = if is_login_error(&reason) {
                        json!({"fix": self.spec.login_fix, "sign_in": self.can_sign_in()})
                    } else {
                        Value::Null
                    };
                    Exit::Failed(reason, detail)
                }
            },
        }
    }

    async fn finish(&mut self, exit: Exit) {
        if let Some(edit) = self.pending_edit.take() {
            let _ = edit
                .reply
                .send(Err(RpcError::invalid_state("session stopped before edit completed")));
        }
        self.end_sides(match exit {
            Exit::Shutdown => "the host restarted; ask again",
            _ => "the session ended",
        });
        self.stop_agent().await;
        if let Some(g) = self.ctx.gateway.get() {
            g.unregister_session(&self.session.session_id);
        }
        match exit {
            Exit::Ended => {
                self.ctx.drop_queued(&self.session.session_id, "ended");
                let _ = std::fs::remove_dir_all(&self.temp_dir);
                let _ = std::fs::remove_file(self.temp_dir.with_extension("codex"));
                let _ = std::fs::remove_dir_all(self.temp_dir.with_extension("cfg"));
                let _ = std::fs::remove_dir_all(attach_dir(&self.temp_dir));
                self.set_state(SessionState::Ended, Some("ended"), None);
                let base = self
                    .ctx
                    .store
                    .session_forked_base_seq(&self.session.session_id)
                    .unwrap_or(0);
                if let Ok(events) = self.ctx.store.events_after(&self.session.session_id, base, 50_000) {
                    let session = self
                        .ctx
                        .store
                        .session_get(&self.session.session_id)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| self.session.clone());
                    crate::memory_consolidate::on_session_ended(&self.ctx, &session, &events);
                }
            }
            Exit::Failed(reason, detail) => {
                self.ctx.drop_queued(&self.session.session_id, "ended");
                let _ = std::fs::remove_dir_all(&self.temp_dir);
                let extra = if detail.is_null() { None } else { Some(detail) };
                self.set_state(SessionState::Failed, Some(&reason), extra);
            }
            Exit::Shutdown => {}
        }
    }

    /// What must hold before the agent is started: its profile is there, it
    /// is installed and it is logged in.
    fn can_start(&self) -> Result<()> {
        if let Some(id) = &self.session.profile_id {
            if self.spec.profile.is_none() {
                return Err(StartFailure::new(
                    format!("the agent profile {id} was removed"),
                    Value::Null,
                ));
            }
        }
        if let Some(problem) = &self.spec.profile_problem {
            return Err(StartFailure::new(problem.clone(), Value::Null));
        }
        let mut status = agents::status_for(
            self.session.agent,
            self.spec.profile.as_ref(),
            &self.ctx.cfg,
        );
        self.ctx.models.adjust_status(&mut status);
        if !status.installed || (status.problem.is_some() && status.logged_in) {
            return Err(StartFailure::new(
                status
                    .problem
                    .clone()
                    .unwrap_or_else(|| "agent is not installed".into()),
                json!({"fix": status.fix}),
            ));
        }
        if !status.logged_in {
            return Err(StartFailure::new(
                "not logged in",
                json!({"fix": status.fix, "sign_in": status.sign_in}),
            ));
        }
        Ok(())
    }

    /// `starting`: sandbox, agent launch and the ACP handshake.
    async fn start(&mut self, mode: StartMode) -> Result<()> {
        let start_reason = match &mode {
            StartMode::New => "starting",
            StartMode::Resume => "resuming",
            StartMode::Fork(_) => "forking",
            StartMode::Handoff => "handing over",
        };
        self.set_state(SessionState::Starting, Some(start_reason), None);

        self.can_start()?;

        crate::config::create_private_dir(&self.temp_dir)?;
        self.gateway_url = self.ctx.gateway.get().and_then(|g| {
            g.register_session(&self.session.session_id, &self.workspace.workspace_id)
        });
        if let Some((rel, content)) = self.spec.host_xdg_config {
            // Readable inside the sandbox, not writable: a sibling of the temp folder.
            let dir = self.temp_dir.with_extension("cfg");
            let file = dir.join(rel);
            std::fs::create_dir_all(file.parent().unwrap())?;
            let mut content = content.to_string();
            // The model gateways that serve this agent, reached through the
            // MCP gateway's address (which the host holds the keys behind).
            let models = self.ctx.models.for_agent(self.spec.kind);
            if let Some(base) = self.gateway_url.as_deref().and_then(|u| u.strip_suffix("/mcp")) {
                if self.spec.kind == AgentKind::Opencode && !models.is_empty() {
                    content = crate::model_gateways::opencode_config(&content, base, &models);
                }
            }
            std::fs::write(&file, content)?;
            self.spec
                .env
                .push(("XDG_CONFIG_HOME".into(), dir.display().to_string()));
        }
        if let Some((var, rel, content)) = self.spec.host_config_file {
            let file = self.temp_dir.with_extension("cfg").join(rel);
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, content)?;
            self.spec.env.push((var.into(), file.display().to_string()));
        }
        if self.spec.kind == AgentKind::Claude {
            agents::forget_gateway_auth_failure(&self.spec.claude_config_dir(&self.ctx.cfg));
            let policy = crate::mcp::deferral_policy(&self.ctx.store);
            if policy.claude_tool_search_pct > 0
                && !self.spec.env.iter().any(|(k, _)| k == "ENABLE_TOOL_SEARCH")
            {
                let val = if policy.claude_tool_search_pct >= 100 {
                    "true".to_string()
                } else {
                    format!("auto:{}", policy.claude_tool_search_pct)
                };
                self.spec.env.push(("ENABLE_TOOL_SEARCH".into(), val));
            }
        }
        let workspace_path = PathBuf::from(&self.workspace.path);
        if self.workspace.kind == WorkspaceKind::Scratch {
            crate::config::create_private_dir(&workspace_path)?;
            if let StartMode::Fork(f) = &mode {
                if let Some(src) = &f.parent_scratch {
                    if src.is_dir() {
                        if let Err(e) = copy_dir_contents(src, &workspace_path) {
                            tracing::warn!(session = %self.session.session_id, "copy quick-task folder on fork: {e:#}");
                        }
                    }
                }
            }
        }
        let mut git_access = None;
        if let Some(wt) = self.session.worktree.clone() {
            match &mode {
                StartMode::Resume => {
                    // Removed when the session was archived: back from its branch.
                    crate::worktree::ensure(&self.repo_path, &wt)
                        .await
                        .map_err(|e| StartFailure::new(format!("{e:#}"), Value::Null))?;
                }
                StartMode::Handoff => {
                    // As for a resume. A session whose first agent never
                    // started has no worktree yet, nor a branch to bring one
                    // back from: it gets the one it was promised.
                    if let Err(gone) = crate::worktree::ensure(&self.repo_path, &wt).await {
                        crate::worktree::add(&self.repo_path, &wt)
                            .await
                            .map_err(|e| StartFailure::new(format!("{gone:#}; and making it anew: {e:#}"), Value::Null))?;
                    }
                }
                StartMode::Fork(f) => {
                    let parent_wt = f
                        .parent_worktree
                        .as_ref()
                        .ok_or_else(|| StartFailure::new("parent session has no worktree to fork from", Value::Null))?;
                    let cp = f.checkpoint.as_ref().map(|(h, t)| (h.as_str(), t.as_str()));
                    crate::worktree::add_from_session(&self.repo_path, &wt, parent_wt, f.files, cp)
                        .await
                        .map_err(|e| StartFailure::new(format!("{e:#}"), Value::Null))?;
                }
                StartMode::New => {
                    // A new session: its worktree was only named when it was
                    // created. From the remote's main branch, fetched first.
                    let from = crate::worktree::add(&self.repo_path, &wt).await.map_err(|e| {
                        StartFailure::new(format!("{e:#}; check the repository with `git worktree list`"), Value::Null)
                    })?;
                    if let Some(from) = from {
                        match &from.stale {
                            Some(why) => tracing::warn!(session = %self.session.session_id, commit = %from.commit, "started from {} as it was fetched last; origin could not be asked: {why}", from.name),
                            None => tracing::info!(session = %self.session.session_id, commit = %from.commit, "started from {}", from.name),
                        }
                    }
                }
            }
            let access = crate::worktree::access(Path::new(&wt.path))
                .await
                .map_err(|e| StartFailure::new(format!("the session's worktree {} is not usable: {e:#}", wt.path), Value::Null))?;
            crate::worktree::protect_common_dir(&access.common_dir)
                .map_err(|e| StartFailure::new(format!("could not protect the repository's .git: {e:#}"), Value::Null))?;
            git_access = Some(access);
        }
        if !workspace_path.is_dir() {
            return Err(StartFailure::new(
                format!("workspace folder {} does not exist", self.workspace.path),
                Value::Null,
            ));
        }
        // The session's skills: the approved ones turned on here and the
        // project's own (see `crate::skills`). Decided each time the agent
        // starts, from the workspace's settings as they are now.
        let stored = self
            .ctx
            .store
            .workspace_get(&self.workspace.workspace_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| self.workspace.clone());
        let skills = crate::skills::for_session(
            &self.ctx,
            self.spec.kind,
            &self.spec.codex_home(&self.ctx.cfg),
            &stored,
            &workspace_path,
            git_access.as_ref().map(|g| g.root.as_path()).unwrap_or(&workspace_path),
            &self.temp_dir.with_extension("cfg"),
        );
        if !skills.names.is_empty() {
            tracing::info!(session = %self.session.session_id, skills = %skills.names.join(", "), "skills for this session");
        }
        if self.spec.kind == AgentKind::Claude {
            if let Some(options) = self
                .spec
                .session_meta
                .as_mut()
                .and_then(|m| m["claudeCode"]["options"].as_object_mut())
            {
                let plugins: Vec<Value> = skills
                    .plugins
                    .iter()
                    .map(|p| json!({"type": "local", "path": p.display().to_string()}))
                    .collect();
                options.insert("plugins".into(), Value::Array(plugins));
            }
        }
        // After the worktree exists: the overrides name what its folder holds.
        if self.spec.kind == AgentKind::Codex {
            let wrapper = self.temp_dir.with_extension("codex");
            agents::write_codex_wrapper(
                &self.ctx.cfg,
                &self.spec.codex_home(&self.ctx.cfg),
                &wrapper,
                std::path::Path::new(&self.workspace.path),
                &skills.codex_off,
            )?;
            self.spec
                .env
                .retain(|(k, _)| k != "CODEX_PATH" && k != "CODEX_CONFIG");
            self.spec
                .env
                .push(("CODEX_PATH".into(), wrapper.display().to_string()));
            // codex-acp starts each thread with this config map; Codex reloads
            // your config.toml for a thread, so the same overrides go here too.
            let thread_cfg = agents::codex_thread_config_for_tools(
                &self.ctx.cfg.tools_dir,
                &self.spec.codex_home(&self.ctx.cfg),
                std::path::Path::new(&self.workspace.path),
                &skills.codex_off,
            );
            self.spec
                .env
                .push(("CODEX_CONFIG".into(), thread_cfg.to_string()));
        }
        let mut policy_spec = self.spec.clone();
        policy_spec.deny_read.extend(skills.deny_read.iter().cloned());
        let policy: SandboxPolicy = match &git_access {
            Some(git) => sandbox::policy_for_worktree(
                &self.ctx.cfg,
                &policy_spec,
                &workspace_path,
                &self.temp_dir,
                &self.workspace.network,
                git,
            ),
            None => sandbox::policy_for(
                &self.ctx.cfg,
                &policy_spec,
                &workspace_path,
                &self.temp_dir,
                &self.workspace.network,
            ),
        };
        let sandboxed = !(self.spec.kind == AgentKind::Fake && self.ctx.cfg.fake_agent_unsandboxed);
        // A folder other sessions may be using at the same time.
        if sandboxed
            && git_access.is_none()
            && self.workspace.kind != WorkspaceKind::Scratch
            && self.shared_folder.is_none()
        {
            self.folders.acquire(&workspace_path);
            self.shared_folder = Some(workspace_path.clone());
        }

        let proxy = EgressProxy::start(Arc::new(SessionNet {
            ctx: self.ctx.clone(),
            session_id: self.sid(),
            workspace_id: self.workspace.workspace_id.clone(),
            agent_hosts: self.spec.hosts.clone(),
        }))
        .await?;

        // Its own memory group, where the host keeps them: if it eats the
        // memory it is stopped alone.
        let group = crate::cgroups::session(&self.session.session_id);
        let launch = if !sandboxed {
            sandbox::launch_unsandboxed_fake(&self.ctx.cfg, &self.spec, &policy, proxy.http_port, group)
        } else {
            sandbox::launch_sandboxed(
                &self.ctx.cfg,
                &self.spec,
                &policy,
                proxy.http_port,
                proxy.socks_port,
                group,
            )
        }
        .map_err(|e| StartFailure::new(format!("sandbox failed to start: {e:#}"), Value::Null))?;

        let mut child = launch.child;
        let log = self
            .ctx
            .cfg
            .logs_dir()
            .join(format!("{}.agent.log", self.session.session_id));
        let (conn, incoming) = AcpConn::attach(&mut child, Some(log))?;
        self.agent = Some(Running {
            child,
            conn: conn.clone(),
            incoming,
            _proxy: proxy,
            group: launch.group,
        });

        // initialize
        let init = self
            .call_during_start("initialize", acp::initialize_params())
            .await?;
        let version = init["protocolVersion"].as_i64().unwrap_or(-1);
        if version != acp::ACP_PROTOCOL_VERSION {
            return Err(StartFailure::new(
                format!(
                    "ACP protocol version mismatch: agent speaks {version}, host speaks {}",
                    acp::ACP_PROTOCOL_VERSION
                ),
                Value::Null,
            ));
        }
        self.prompt_caps = init["agentCapabilities"]["promptCapabilities"].clone();
        let can_fork = init["agentCapabilities"]["sessionCapabilities"]
            .get("fork")
            .map(|f| !f.is_null())
            .unwrap_or(false);
        self.can_close = init["agentCapabilities"]["sessionCapabilities"]
            .get("close")
            .is_some_and(|c| !c.is_null());
        if can_fork != self.session.side_questions {
            self.ctx
                .store
                .session_set_side_questions(&self.session.session_id, can_fork)?;
            self.session.side_questions = can_fork;
        }
        // This agent tells its commands afresh: skills may have changed
        // since the last one ran.
        if !self.session.commands.is_empty() {
            self.ctx.store.session_set_commands(&self.session.session_id, &[])?;
            self.session.commands.clear();
        }
        let can_load = init["agentCapabilities"]["loadSession"]
            .as_bool()
            .unwrap_or(false);
        // Agents that need to be told which of their logins to use.
        if let Some(method) = self.spec.auth_method {
            let offered = init["authMethods"]
                .as_array()
                .map(|m| m.iter().any(|x| x["id"] == method))
                .unwrap_or(false);
            if offered {
                self.call_during_start("authenticate", json!({"methodId": method}))
                    .await
                    .map_err(|e| {
                        StartFailure::new(
                            format!("{} sign-in failed: {e:#}", self.spec.kind.display_name()),
                            json!({"fix": self.spec.login_fix}),
                        )
                    })?;
            }
        }

        let mcp_servers = self.mcp_servers();
        let cwd = self.workspace.path.clone();
        match &mode {
            StartMode::Resume => {
                let acp_id = self
                    .session
                    .acp_session_id
                    .clone()
                    .ok_or_else(|| anyhow!("no ACP session id to resume"))?;
                if !can_load {
                    return Err(StartFailure::new(
                        "agent cannot resume sessions (no loadSession capability)",
                        Value::Null,
                    ));
                }
                self.loading = true;
                let mut params = json!({"sessionId": acp_id, "cwd": cwd, "mcpServers": mcp_servers});
                if let Some(m) = &self.spec.session_meta {
                    params["_meta"] = m.clone();
                }
                let r = self.call_during_start("session/load", params).await;
                self.loading = false;
                let r = r.map_err(|e| prefix_failure(e, "resume failed"))?;
                self.context_injected = self
                    .ctx
                    .store
                    .session_had_injected_context(&self.session.session_id)
                    .unwrap_or(false);
                if let Some(opts) = parse_config_options(&r["configOptions"]) {
                    self.set_config_options(opts);
                }
            }
            StartMode::Fork(f) => {
                if !can_fork {
                    return Err(StartFailure::new(
                        format!("{} cannot fork sessions (no fork capability)", self.spec.kind.display_name()),
                        Value::Null,
                    ));
                }
                // Claude Code indexes session JSONL files by encoded `cwd`; seed
                // the parent's transcript into the child worktree's project folder
                // before `session/fork`, then clean up the temporary seed file.
                let _seeded = if self.spec.kind == AgentKind::Claude && f.parent_cwd != Path::new(&cwd) {
                    seed_claude_transcript(
                        &self.spec.claude_config_dir(&self.ctx.cfg),
                        &f.parent_acp_id,
                        &f.parent_session_id,
                        &self.session.session_id,
                        Path::new(&cwd),
                    )
                } else {
                    None
                };
                self.loading = true;
                let mut params = json!({
                    "sessionId": f.parent_acp_id,
                    "cwd": cwd,
                    "mcpServers": mcp_servers,
                });
                if let Some(cid) = &f.cursor_id {
                    params["cursorId"] = json!(cid);
                }
                if let Some(m) = &self.spec.session_meta {
                    params["_meta"] = m.clone();
                }
                let r = self.call_during_start("session/fork", params).await;
                self.loading = false;
                let r = r.map_err(|e| prefix_failure(e, "fork failed"))?;
                let acp_id = r["sessionId"]
                    .as_str()
                    .ok_or_else(|| anyhow!("session/fork returned no sessionId"))?
                    .to_string();
                self.ctx
                    .store
                    .session_set_acp_id(&self.session.session_id, &acp_id)?;
                self.session.acp_session_id = Some(acp_id);
                // The parent conversation already received workspace memory.
                self.memory_due = false;
                self.context_injected = self
                    .ctx
                    .store
                    .session_had_injected_context(&self.session.session_id)
                    .unwrap_or(false);
                if let Some(opts) = parse_config_options(&r["configOptions"]) {
                    self.set_config_options(opts);
                }
            }
            StartMode::New | StartMode::Handoff => {
                let mut params = json!({"cwd": cwd, "mcpServers": mcp_servers});
                if let Some(m) = &self.spec.session_meta {
                    params["_meta"] = m.clone();
                }
                let r = self.call_during_start("session/new", params).await?;
                let acp_id = r["sessionId"]
                    .as_str()
                    .ok_or_else(|| anyhow!("session/new returned no sessionId"))?
                    .to_string();
                self.ctx
                    .store
                    .session_set_acp_id(&self.session.session_id, &acp_id)?;
                self.session.acp_session_id = Some(acp_id);
                // A conversation that remembers nothing yet.
                self.memory_due = true;
                self.context_injected = false;
                if let Some(opts) = parse_config_options(&r["configOptions"]) {
                    self.set_config_options(opts);
                }
            }
        }
        self.apply_session_mode().await?;
        if matches!(mode, StartMode::New | StartMode::Handoff) {
            self.apply_remembered_config().await;
        }
        self.set_state(
            SessionState::Idle,
            None,
            Some(json!({"agent_info": init.get("agentInfo")})),
        );
        Ok(())
    }

    /// Switch to the agent's no-prompt, no-inner-sandbox mode, if it has one.
    async fn apply_session_mode(&mut self) -> Result<()> {
        let Some(mode) = self.spec.session_mode.clone() else {
            return Ok(());
        };
        let acp_id = self.session.acp_session_id.clone().unwrap_or_default();
        self.call_during_start(
            "session/set_mode",
            json!({"sessionId": acp_id, "modeId": mode}),
        )
        .await
        .map_err(|e| prefix_failure(e, &format!("could not switch the agent to mode {mode}")))?;
        Ok(())
    }

    /// Store the agent's settings as it reports them, and tell clients.
    fn set_config_options(&mut self, opts: Vec<SessionConfigOption>) {
        if opts == self.session.config_options {
            return;
        }
        if let Err(e) = self
            .ctx
            .store
            .session_set_config_options(&self.session.session_id, &opts)
        {
            tracing::error!(session = %self.session.session_id, "store config options: {e}");
        }
        self.session.config_options = opts;
        // While starting, the change goes out with the session becoming idle.
        if self.state != SessionState::Starting {
            self.ctx.publish_session(&self.session.session_id);
        }
    }

    fn active_config_value(&self, key: &str) -> Option<String> {
        self.session
            .config_options
            .iter()
            .find(|o| o.category.as_deref() == Some(key) || o.id.eq_ignore_ascii_case(key))
            .map(|o| o.current_value.clone())
            .filter(|v| !v.is_empty())
    }

    /// Store the agent's slash commands as it reports them, and tell clients.
    fn set_commands(&mut self, commands: Vec<SessionCommand>) {
        if commands == self.session.commands {
            return;
        }
        if let Err(e) = self.ctx.store.session_set_commands(&self.session.session_id, &commands) {
            tracing::error!(session = %self.session.session_id, "store commands: {e}");
        }
        self.session.commands = commands;
        // While starting, the change goes out with the session becoming idle.
        if self.state != SessionState::Starting {
            self.ctx.publish_session(&self.session.session_id);
        }
    }

    /// A new session starts with the choices last made for this login
    /// (model, effort, …), where the agent still offers them.
    async fn apply_remembered_config(&mut self) {
        let ids: Vec<String> = self.session.config_options.iter().map(|o| o.id.clone()).collect();
        for id in ids {
            let key = config_choice_key(self.session.agent, self.session.profile_id.as_deref(), &id);
            let Ok(Some(value)) = self.ctx.store.setting_get::<String>(&key) else {
                continue;
            };
            // Re-read: changing one setting (the model) can change another's choices.
            let Some(opt) = self.session.config_options.iter().find(|o| o.id == id) else {
                continue;
            };
            if opt.current_value == value || !opt.options.iter().any(|v| v.value == value) {
                continue;
            }
            let acp_id = self.session.acp_session_id.clone().unwrap_or_default();
            match self
                .call_during_start(
                    "session/set_config_option",
                    json!({"sessionId": acp_id, "configId": id, "value": value}),
                )
                .await
            {
                Ok(r) => self.config_changed(&id, &value, &r),
                Err(e) => tracing::warn!(session = %self.session.session_id, "could not apply the remembered {id}: {e:#}"),
            }
        }
    }

    /// After `session/set_config_option`: the agent's settings as it now reports them.
    fn config_changed(&mut self, config_id: &str, value: &str, result: &Value) {
        let opts = parse_config_options(&result["configOptions"]).unwrap_or_else(|| {
            let mut o = self.session.config_options.clone();
            if let Some(x) = o.iter_mut().find(|x| x.id == config_id) {
                x.current_value = value.to_string();
            }
            o
        });
        self.set_config_options(opts);
    }

    fn mcp_servers(&self) -> Value {
        match self.gateway_url.clone() {
            Some(mut url) => {
                if self.spec.direct_gateway {
                    if let Some(a) = &self.agent {
                        let base = crate::proxy::direct_gateway_base(a._proxy.http_port);
                        url = url.replacen(
                            &format!("http://{}", crate::proxy::GATEWAY_HOST),
                            &base,
                            1,
                        );
                    }
                }
                json!([{"type": "http", "name": "agenthost", "url": url, "headers": []}])
            }
            None => json!([]),
        }
    }

    /// A request during `starting`, while still serving agent requests and
    /// noticing if the agent dies.
    async fn call_during_start(&mut self, method: &str, params: Value) -> Result<Value> {
        let conn = self.agent.as_ref().unwrap().conn.clone();
        let mut fut = Box::pin(async move { conn.call(method, params).await });
        let deadline = tokio::time::sleep(INIT_TIMEOUT);
        tokio::pin!(deadline);
        enum Step {
            Done(Result<Value, RpcError>),
            Msg(Option<Incoming>),
            Timeout,
        }
        loop {
            let step = {
                let running = self.agent.as_mut().unwrap();
                tokio::select! {
                    r = &mut fut => Step::Done(r),
                    m = running.incoming.recv() => Step::Msg(m),
                    _ = &mut deadline => Step::Timeout,
                }
            };
            match step {
                Step::Done(r) => {
                    return r.map_err(|e| {
                        if acp::is_auth_error(&e) {
                            StartFailure::new(
                                "not logged in",
                                json!({"fix": self.spec.login_fix, "sign_in": self.can_sign_in(), "agent_error": e.message}),
                            )
                        } else {
                            let tail = self
                                .agent
                                .as_ref()
                                .map(|a| a.conn.stderr.text())
                                .unwrap_or_default();
                            StartFailure::new(
                                format!("{method} failed: {}", e.message),
                                json!({"stderr": last_lines(&tail, 15)}),
                            )
                        }
                    });
                }
                Step::Msg(Some(Incoming::Closed(_))) | Step::Msg(None) => {
                    if let Some(running) = &self.agent {
                        running.conn.fail_pending();
                    }
                    // Give stderr a moment to drain so the reason is complete.
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    let running = self.agent.as_mut().unwrap();
                    let tail = running.conn.stderr.text();
                    let exit =
                        match tokio::time::timeout(Duration::from_secs(2), running.child.wait())
                            .await
                        {
                            Ok(Ok(s)) => format!(" ({s})"),
                            _ => String::new(),
                        };
                    return Err(StartFailure::new(
                        format!("agent exited during {method}{exit}"),
                        json!({"stderr": last_lines(&tail, 20)}),
                    ));
                }
                Step::Msg(Some(m)) => self.on_incoming(m).await,
                Step::Timeout => {
                    let tail = self.agent.as_ref().unwrap().conn.stderr.text();
                    return Err(StartFailure::new(
                        format!("{method} timed out after {}s", INIT_TIMEOUT.as_secs()),
                        json!({"stderr": last_lines(&tail, 15)}),
                    ));
                }
            }
        }
    }

    async fn main_loop(&mut self) -> Exit {
        loop {
            if self.turn.is_none()
                && self.pending_edit.is_none()
                && self.state == SessionState::Idle
                && (!self.paused || self.run_next)
            {
                self.run_next = false;
                if let Some(q) = self.queue.pop_front() {
                    if self.queue.is_empty() {
                        self.set_paused(false);
                    }
                    if let Err(e) = self.start_turn(q).await {
                        return Exit::Failed(format!("could not send prompt: {e}"), Value::Null);
                    }
                }
            }
            enum Step {
                Cmd(Option<Cmd>),
                Msg(Option<Incoming>),
                Turn(Result<Value, RpcError>),
                CancelTimeout,
                Settled,
            }
            let cancel_deadline = self.cancel_deadline;
            let settle_at = self
                .streamed_at
                .filter(|_| self.turn.is_none() && (self.buf.is_some() || !self.sub_bufs.is_empty()))
                .map(|t| t + OUT_OF_TURN_SETTLE);
            let step = if let Some(cmd) = self.woken_by.take() {
                Step::Cmd(Some(cmd))
            } else {
                let agent = self.agent.as_mut().expect("agent running in main loop");
                let turn = &mut self.turn;
                let has_turn = turn.is_some();
                tokio::select! {
                    c = self.rx.recv() => Step::Cmd(c),
                    m = agent.incoming.recv() => Step::Msg(m),
                    r = async { turn.as_mut().unwrap().await }, if has_turn => Step::Turn(r),
                    _ = async { tokio::time::sleep_until(cancel_deadline.unwrap()).await }, if cancel_deadline.is_some() && has_turn => Step::CancelTimeout,
                    _ = async { tokio::time::sleep_until(settle_at.unwrap()).await }, if settle_at.is_some() => Step::Settled,
                }
            };
            match step {
                Step::Cmd(None) | Step::Cmd(Some(Cmd::Shutdown)) => return Exit::Shutdown,
                Step::Cmd(Some(Cmd::End)) => return Exit::Ended,
                Step::Cmd(Some(Cmd::Prompt {
                    seq,
                    text,
                    attachments,
                })) => {
                    // Anything the agent said on its own goes before this prompt's reply.
                    if self.turn.is_none() {
                        self.flush_all();
                    }
                    let q = Queued {
                        seq,
                        text,
                        attachments,
                    };
                    if self.queue.iter().any(|x| x.seq == seq) {
                        // Already read back from the store as the actor started.
                    } else if !self.ctx.store.prompt_is_queued(&self.session.session_id, seq).unwrap_or(true) {
                        // Dropped before it got here (an edit rewound the
                        // conversation meanwhile): the log says it was not sent.
                    } else if self.paused && self.turn.is_none() && !self.run_next {
                        // What the user says to a turn that did not finish is
                        // answered first; what was waiting keeps waiting.
                        self.queue.push_front(q);
                        self.run_next = true;
                    } else {
                        self.queue.push_back(q);
                    }
                }
                Step::Cmd(Some(Cmd::RemovePrompt { seq, reply })) => {
                    let r = match self.queue.iter().position(|q| q.seq == seq) {
                        Some(i) => {
                            self.queue.remove(i);
                            if i == 0 {
                                self.run_next = false;
                            }
                            self.ctx.drop_prompts(&self.session.session_id, &[seq], "removed");
                            if self.queue.is_empty() {
                                self.set_paused(false);
                            }
                            Ok(())
                        }
                        None => Err(RpcError::invalid_state("the agent already has this message")),
                    };
                    let _ = reply.send(r);
                }
                Step::Cmd(Some(Cmd::EditPrompt(edit))) => {
                    let edit = *edit;
                    if self.pending_edit.is_some() {
                        let _ = edit
                            .reply
                            .send(Err(RpcError::invalid_state("another edit is already in progress")));
                    } else if self.turn.is_some() {
                        self.pending_edit = Some(edit);
                        self.cancel_for_edit().await;
                    } else {
                        self.execute_edit(edit).await;
                    }
                }
                Step::Cmd(Some(Cmd::ResumeQueue)) => self.set_paused(false),
                Step::Settled => {
                    self.record_pending_calls();
                    self.flush_all();
                    self.streamed_at = None;
                }
                Step::Cmd(Some(Cmd::Cancel)) => self.request_cancel(None).await,
                Step::Cmd(Some(Cmd::SetConfig {
                    config_id,
                    value,
                    reply,
                })) => self.send_config(config_id, value, reply).await,
                Step::Cmd(Some(Cmd::ConfigDone {
                    config_id,
                    value,
                    result,
                    reply,
                })) => {
                    let r = match result {
                        Ok(v) => {
                            self.config_changed(&config_id, &value, &v);
                            let key = config_choice_key(
                                self.session.agent,
                                self.session.profile_id.as_deref(),
                                &config_id,
                            );
                            if let Err(e) = self.ctx.store.setting_set(&key, &value) {
                                tracing::warn!("remember {config_id}: {e}");
                            }
                            Ok(self.ctx.store.session_get(&self.session.session_id).ok().flatten().unwrap_or_else(|| self.session.clone()))
                        }
                        Err(e) => Err(RpcError::new(
                            jsonrpc::codes::UNAVAILABLE,
                            format!("{} refused the change: {}", self.spec.kind.display_name(), e.message),
                        )),
                    };
                    let _ = reply.send(r);
                }
                Step::Cmd(Some(Cmd::SideAsk {
                    side_id,
                    text,
                    reply,
                })) => {
                    let r = self.side_ask(side_id, text).await;
                    let _ = reply.send(r);
                }
                Step::Cmd(Some(Cmd::SideForked { side_id, result })) => {
                    self.side_forked(side_id, result).await
                }
                Step::Cmd(Some(Cmd::SideDone { side_id, result })) => {
                    self.side_done(&side_id, result)
                }
                Step::Cmd(Some(Cmd::Title { ask, step, result })) => {
                    self.title_step(ask, step, result).await
                }
                Step::Cmd(Some(Cmd::Approval { waiting })) => {
                    if waiting && self.state == SessionState::Running {
                        self.set_state(
                            SessionState::WaitingApproval,
                            Some("an MCP write call waits for approval"),
                            None,
                        );
                    } else if !waiting && self.state == SessionState::WaitingApproval {
                        self.set_state(SessionState::Running, None, None);
                    }
                }
                Step::Msg(Some(Incoming::Closed(_))) | Step::Msg(None) => {
                    if let Some(agent) = &self.agent {
                        agent.conn.fail_pending();
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    let agent = self.agent.as_mut().unwrap();
                    let tail = agent.conn.stderr.text();
                    let status = match tokio::time::timeout(
                        Duration::from_secs(2),
                        agent.child.wait(),
                    )
                    .await
                    {
                        Ok(Ok(s)) => s.to_string(),
                        _ => "still running".into(),
                    };
                    // Stopped for want of memory: say that, not "signal: 9".
                    let out_of_memory = agent.group.as_ref().is_some_and(|g| g.ran_out_of_memory());
                    if self.ctx.is_stopping() {
                        // Stopped with the host (a service manager signals the
                        // whole group at once). Leave the state as is: the
                        // next start resumes it and closes an open turn.
                        return Exit::Shutdown;
                    }
                    if self.turn.is_some() {
                        self.flush_all();
                        let why = if out_of_memory { OUT_OF_MEMORY } else { "the agent exited" };
                        self.append(EventType::TurnEnd, json!({"stop_reason": "error", "host_reason": why, "prompt_seq": self.turn_prompt_seq}));
                        self.turn = None;
                    }
                    let reason = if out_of_memory {
                        OUT_OF_MEMORY.to_string()
                    } else {
                        format!("agent exited unexpectedly ({status})")
                    };
                    return Exit::Failed(reason, json!({"stderr": last_lines(&tail, 20)}));
                }
                Step::Msg(Some(m)) => self.on_incoming(m).await,
                Step::Turn(r) => {
                    self.turn = None;
                    self.finish_turn(r);
                    if let Some(edit) = self.pending_edit.take() {
                        self.execute_edit(edit).await;
                    }
                }
                Step::CancelTimeout => {
                    // The agent ignored session/cancel: restart it and resume.
                    self.cancel_deadline = None;
                    self.turn = None;
                    self.flush_all();
                    let reason = self.host_cancel_reason.take();
                    let stopped_by_user = reason.is_none() && self.pending_edit.is_none();
                    self.append(EventType::TurnEnd, json!({
                        "stop_reason": "cancelled",
                        "host_reason": reason.unwrap_or_else(|| "the agent did not stop in time; it was restarted".into()),
                        "prompt_seq": self.turn_prompt_seq,
                        "forced": true
                    }));
                    if !stopped_by_user && !self.queue.is_empty() {
                        self.set_paused(true);
                    }
                    self.cancel_requested = false;
                    self.end_sides("the agent was restarted; ask again");
                    self.stop_agent().await;
                    if let Err(e) = self.start(StartMode::Resume).await {
                        let (reason, detail) = match e.downcast::<StartFailure>() {
                            Ok(f) => (f.reason, f.detail),
                            Err(e) => (e.to_string(), Value::Null),
                        };
                        return Exit::Failed(
                            format!("restart after cancel failed: {reason}"),
                            detail,
                        );
                    }
                    if let Some(edit) = self.pending_edit.take() {
                        self.execute_edit(edit).await;
                    }
                }
            }
        }
    }

    /// Send a request to the agent and have its answer come back as a
    /// command, so the actor keeps serving the agent while it waits.
    async fn request_then(
        &mut self,
        method: &str,
        params: Value,
        then: impl FnOnce(Result<Value, RpcError>) -> Cmd + Send + 'static,
    ) {
        let tx = self.self_tx.clone();
        let rx = match &self.agent {
            Some(a) => a.conn.request(method, params).await,
            None => Err(anyhow!("the agent is not running")),
        };
        match rx {
            Ok(rx) => {
                tokio::spawn(async move {
                    let r = rx
                        .await
                        .unwrap_or_else(|_| Err(RpcError::internal("the agent exited")));
                    let _ = tx.send(then(r));
                });
            }
            Err(e) => {
                let _ = tx.send(then(Err(RpcError::internal(e.to_string()))));
            }
        }
    }

    async fn send_config(
        &mut self,
        config_id: String,
        value: String,
        reply: oneshot::Sender<Result<Session, RpcError>>,
    ) {
        let acp_id = self.session.acp_session_id.clone().unwrap_or_default();
        let params = json!({"sessionId": acp_id, "configId": config_id, "value": value});
        self.request_then("session/set_config_option", params, move |result| Cmd::ConfigDone {
            config_id,
            value,
            result,
            reply,
        })
        .await;
    }

    /// Record a side question and put it to its fork (forking first for a
    /// new side conversation). The main turn, if any, carries on meanwhile.
    async fn side_ask(&mut self, side_id: Option<String>, text: String) -> Result<String, RpcError> {
        if self.agent.is_none() {
            return Err(RpcError::invalid_state("the agent is not running"));
        }
        let side_id = match side_id {
            Some(id) => {
                let Some(side) = self.sides.get(&id) else {
                    return Err(RpcError::invalid_state(
                        "this side conversation ended when the host restarted; ask again",
                    ));
                };
                if side.busy {
                    return Err(RpcError::invalid_state(
                        "this side conversation is still answering; wait for it to finish",
                    ));
                }
                id
            }
            None => crate::util::new_id("side"),
        };
        self.append(
            EventType::SideQuestion,
            json!({"side_id": side_id, "text": text}),
        );
        match self.sides.get_mut(&side_id) {
            Some(side) => {
                side.busy = true;
                side.text.clear();
                let acp = side.acp_id.clone().unwrap_or_default();
                self.side_prompt(&side_id, &acp, &text).await;
            }
            None => {
                self.sides.insert(
                    side_id.clone(),
                    Side {
                        acp_id: None,
                        busy: true,
                        pending: Some(text),
                        text: String::new(),
                    },
                );
                let mut params = json!({
                    "sessionId": self.session.acp_session_id.clone().unwrap_or_default(),
                    "cwd": self.workspace.path,
                    // No connectors in a side conversation: their calls would
                    // land in the session's own transcript.
                    "mcpServers": [],
                });
                if let Some(m) = &self.spec.session_meta {
                    params["_meta"] = m.clone();
                }
                let id = side_id.clone();
                self.request_then("session/fork", params, move |result| Cmd::SideForked {
                    side_id: id,
                    result,
                })
                .await;
            }
        }
        Ok(side_id)
    }

    async fn side_forked(&mut self, side_id: String, result: Result<Value, RpcError>) {
        let acp = match result {
            Ok(v) => v["sessionId"].as_str().map(str::to_string),
            Err(e) => {
                self.side_done(&side_id, Err(e));
                return;
            }
        };
        let Some(acp) = acp else {
            self.side_done(&side_id, Err(RpcError::internal("session/fork returned no sessionId")));
            return;
        };
        let Some(side) = self.sides.get_mut(&side_id) else {
            return; // ended meanwhile
        };
        side.acp_id = Some(acp.clone());
        let text = side.pending.take().unwrap_or_default();
        self.side_routes.insert(acp.clone(), side_id.clone());
        self.side_prompt(&side_id, &acp, &text).await;
    }

    async fn side_prompt(&mut self, side_id: &str, acp_id: &str, text: &str) {
        let id = side_id.to_string();
        self.request_then(
            "session/prompt",
            json!({"sessionId": acp_id, "prompt": [{"type": "text", "text": text}]}),
            move |result| Cmd::SideDone { side_id: id, result },
        )
        .await;
    }

    /// Record a side answer (or its failure) once the fork's turn is over.
    fn side_done(&mut self, side_id: &str, result: Result<Value, RpcError>) {
        let Some(side) = self.sides.get_mut(side_id) else {
            return; // from before a restart
        };
        if !side.busy {
            return;
        }
        side.busy = false;
        let text = std::mem::take(&mut side.text);
        let forked = side.acp_id.is_some();
        if !forked {
            self.sides.remove(side_id);
        }
        if !text.is_empty() {
            self.append(
                EventType::SideMessage,
                json!({"side_id": side_id, "text": text}),
            );
        }
        let payload = match result {
            Ok(v) => json!({
                "side_id": side_id,
                "stop_reason": v["stopReason"].as_str().unwrap_or("end_turn"),
                "usage": v.get("usage").cloned().unwrap_or(Value::Null),
            }),
            Err(e) => json!({"side_id": side_id, "stop_reason": "error", "error": e.message}),
        };
        self.append(EventType::SideEnd, payload);
    }

    /// End every side conversation (the agent is stopping), recording the
    /// end of any answer still running.
    fn end_sides(&mut self, why: &str) {
        let busy: Vec<String> = self
            .sides
            .iter()
            .filter(|(_, s)| s.busy)
            .map(|(k, _)| k.clone())
            .collect();
        for id in busy {
            self.side_done(&id, Err(RpcError::internal(why)));
        }
        self.sides.clear();
        self.side_routes.clear();
    }

    /// An update from a side conversation's fork: only its answer counts.
    fn on_side_update(&mut self, side_id: &str, u: &Value) {
        if u["sessionUpdate"].as_str() != Some("agent_message_chunk")
            || parent_tool_use_id(u).is_some()
        {
            return; // tool calls, thoughts, plans, subagents: not the answer
        }
        let text = acp::content_text(&u["content"]);
        let Some(side) = self.sides.get_mut(side_id) else {
            return;
        };
        if text.is_empty() || !side.busy {
            return;
        }
        side.text.push_str(&text);
        self.ctx.bus.publish(BusMsg::Delta(SessionDelta {
            session_id: self.session.session_id.clone(),
            kind: EventType::SideMessage,
            text,
            side_id: Some(side_id.to_string()),
        }));
    }

    /// Ask the agent for a title for the session, unless it has a good one
    /// already (the user's, or the agent's own). The session's first message
    /// is what's titled; `fallback` (this message) if none is recorded.
    async fn ask_title(&mut self, fallback: &str) {
        let sid = self.session.session_id.clone();
        let first = self.ctx.store.first_prompt_text(&sid).ok().flatten();
        let request = first.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| fallback.to_string());
        if request.trim().is_empty() {
            // Only files so far: the name from the first message stands until
            // a message has words to name the session by.
            return;
        }
        self.title_asked = true;
        match self.ctx.store.session_wants_title(&sid) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                tracing::warn!(session = %sid, "title: {e:#}");
                return;
            }
        }
        let id = self.title_ask.as_ref().map_or(1, |a| a.id + 1);
        self.title_ask = Some(TitleAsk {
            id,
            acp_id: None,
            prompt: title::ask(&request),
            text: String::new(),
        });
        let mut params = json!({"cwd": self.workspace.path, "mcpServers": []});
        if let Some(m) = &self.spec.session_meta {
            params["_meta"] = m.clone();
        }
        self.request_then("session/new", params, move |result| Cmd::Title {
            ask: id,
            step: TitleStep::Created,
            result,
        })
        .await;
    }

    async fn title_step(&mut self, ask: u64, step: TitleStep, result: Result<Value, RpcError>) {
        let Some(a) = self.title_ask.as_mut().filter(|a| a.id == ask) else {
            return; // from before a restart
        };
        let sid = self.session.session_id.clone();
        let then = move |step| move |result| Cmd::Title { ask, step, result };
        match step {
            TitleStep::Created => {
                let Some(acp_id) = result.as_ref().ok().and_then(|v| v["sessionId"].as_str()).map(str::to_string) else {
                    tracing::info!(session = %sid, "could not ask the agent for a title: {:?}", result.err().map(|e| e.message));
                    self.title_ask = None;
                    return;
                };
                a.acp_id = Some(acp_id.clone());
                let options = result.ok().and_then(|v| parse_config_options(&v["configOptions"])).unwrap_or_default();
                match title::quick_model(&options) {
                    Some((config_id, value)) => {
                        let params = json!({"sessionId": acp_id, "configId": config_id, "value": value});
                        self.request_then("session/set_config_option", params, then(TitleStep::ModelSet)).await;
                    }
                    None => self.title_prompt(ask).await,
                }
            }
            // On its own model if it couldn't switch: a title is still wanted.
            TitleStep::ModelSet => self.title_prompt(ask).await,
            TitleStep::Answered => {
                let a = self.title_ask.take().expect("checked above");
                if let Some(acp_id) = a.acp_id.filter(|_| self.can_close) {
                    // Done with: closed, its answer ignored (asks are numbered from 1).
                    self.request_then("session/close", json!({"sessionId": acp_id}), |_| Cmd::Title {
                        ask: 0,
                        step: TitleStep::Answered,
                        result: Ok(Value::Null),
                    })
                    .await;
                }
                if let Err(e) = &result {
                    tracing::info!(session = %sid, "the agent did not give a title: {}", e.message);
                    return;
                }
                let Some(t) = title::from_answer(&a.text) else {
                    tracing::info!(session = %sid, "the agent's title answer had no title in it");
                    return;
                };
                self.set_auto_title(&t, TitleSource::Asked);
            }
        }
    }

    async fn title_prompt(&mut self, ask: u64) {
        let Some((acp_id, prompt)) = self
            .title_ask
            .as_ref()
            .and_then(|a| Some((a.acp_id.clone()?, a.prompt.clone())))
        else {
            return;
        };
        self.request_then(
            "session/prompt",
            json!({"sessionId": acp_id, "prompt": [{"type": "text", "text": prompt}]}),
            move |result| Cmd::Title { ask, step: TitleStep::Answered, result },
        )
        .await;
    }

    /// Record a title the host or agent came up with, and tell clients if it shows.
    fn set_auto_title(&mut self, t: &str, source: TitleSource) {
        let sid = &self.session.session_id;
        match self.ctx.store.session_set_auto_title(sid, t, source) {
            Ok(true) => self.ctx.publish_session(sid),
            Ok(false) => {}
            Err(e) => tracing::warn!(session = %sid, "store the title: {e:#}"),
        }
    }

    /// Rewind the session's ACP conversation to right before `edit.prompt_seq`,
    /// optionally restore pre-turn worktree files, append a `session.rewound`
    /// marker, and enqueue the replacement prompt.
    async fn execute_edit(&mut self, edit: PendingEdit) {
        let sid = self.session.session_id.clone();
        // Refresh session snapshot so `resolve_edit_plan` sees the latest state.
        let latest = self
            .ctx
            .store
            .session_get(&sid)
            .ok()
            .flatten()
            .unwrap_or_else(|| self.session.clone());
        let plan = match resolve_edit_plan(&self.ctx.store, &latest, edit.prompt_seq) {
            Ok(Ok(p)) => p,
            Ok(Err(reason)) => {
                let _ = edit.reply.send(Err(RpcError::invalid_state(reason)));
                return;
            }
            Err(e) => {
                let _ = edit.reply.send(Err(e));
                return;
            }
        };

        self.flush_all();
        // What waits is dropped below, after the `session.rewound` marker: a
        // drop recorded before it would be hidden by the rewind, and a message
        // older than the edited turn would look as if it still waited. And an
        // edit that fails from here on changes nothing: what waited still does.
        self.end_sides("the conversation was rewound");

        let prev_config: Vec<(String, String)> = self
            .session
            .config_options
            .iter()
            .map(|o| (o.id.clone(), o.current_value.clone()))
            .collect();
        let mcp_servers = self.mcp_servers();
        let cwd = self.workspace.path.clone();

        let (acp_result, is_fresh) = match &plan.rewind {
            RewindKind::FreshSession => {
                let mut params = json!({"cwd": cwd, "mcpServers": mcp_servers});
                if let Some(m) = &self.spec.session_meta {
                    params["_meta"] = m.clone();
                }
                self.loading = true;
                let r = self.call_during_start("session/new", params).await;
                self.loading = false;
                (r, true)
            }
            RewindKind::ForkCursor {
                cursor_id,
                source_acp_id,
            } => {
                let mut params = json!({
                    "sessionId": source_acp_id,
                    "cursorId": cursor_id,
                    "cwd": cwd,
                    "mcpServers": mcp_servers,
                });
                if let Some(m) = &self.spec.session_meta {
                    params["_meta"] = m.clone();
                }
                self.loading = true;
                let r = self.call_during_start("session/fork", params).await;
                self.loading = false;
                (r, false)
            }
        };

        let r = match acp_result {
            Ok(v) => v,
            Err(e) => {
                let msg = match e.downcast::<StartFailure>() {
                    Ok(f) => f.reason,
                    Err(e) => e.to_string(),
                };
                let _ = edit.reply.send(Err(RpcError::new(
                    jsonrpc::codes::UNAVAILABLE,
                    format!("rewind failed: {msg}"),
                )));
                return;
            }
        };
        let Some(new_acp_id) = r["sessionId"].as_str().map(str::to_string) else {
            let _ = edit
                .reply
                .send(Err(RpcError::internal("agent rewind returned no sessionId")));
            return;
        };
        if let Err(e) = self.ctx.store.session_set_acp_id(&sid, &new_acp_id) {
            let _ = edit.reply.send(Err(RpcError::internal(e.to_string())));
            return;
        }
        self.session.acp_session_id = Some(new_acp_id.clone());
        if let Some(opts) = parse_config_options(&r["configOptions"]) {
            self.set_config_options(opts);
        }
        if let Err(e) = self.apply_session_mode().await {
            tracing::warn!(session = %sid, "apply session mode after rewind: {e:#}");
        }
        // Preserve the user's current model / thought-level choices on the rewound conversation.
        for (cid, wanted) in prev_config {
            let differs = self
                .session
                .config_options
                .iter()
                .find(|o| o.id == cid)
                .is_some_and(|o| o.current_value != wanted && o.options.iter().any(|v| v.value == wanted));
            if differs {
                if let Ok(v) = self
                    .call_during_start(
                        "session/set_config_option",
                        json!({"sessionId": new_acp_id, "configId": cid, "value": wanted}),
                    )
                    .await
                {
                    self.config_changed(&cid, &wanted, &v);
                }
            }
        }
        if is_fresh {
            self.memory_due = true;
            self.context_injected = false;
            // A session that begins again is named again; one that only
            // lost a conversation another agent had keeps its name.
            if plan.brief_upto.is_none() {
                self.title_asked = false;
                self.title_ask = None;
                let _ = self.ctx.store.session_clear_auto_title(&sid);
            }
            // What the new conversation is owed of the log, if anything
            // (a brief owed since a handoff is replaced by this one).
            self.brief_sent = false;
            if let Err(e) = self.ctx.store.session_set_brief_seq(&sid, plan.brief_upto) {
                tracing::warn!(session = %sid, "note the brief owed after the rewind: {e:#}");
            }
        }

        let mut restored_files = false;
        if edit.restore_files {
            if let (Some(wt), Some((head_commit, tree_sha))) =
                (&self.session.worktree, &plan.file_checkpoint)
            {
                let dir = Path::new(&wt.path);
                if dir.join(".git").exists() {
                    match crate::worktree::restore_checkpoint_in_place(dir, head_commit, tree_sha)
                        .await
                    {
                        Ok(()) => restored_files = true,
                        Err(e) => {
                            tracing::warn!(session = %sid, "restore checkpoint on edit: {e:#}");
                        }
                    }
                }
            }
        }

        if let Err(e) =
            self.ctx
                .store
                .checkpoints_prune_after(&sid, plan.cutoff_seq, edit.prompt_seq)
        {
            tracing::warn!(session = %sid, "prune checkpoints on edit: {e:#}");
        }
        match self
            .ctx
            .store
            .message_pin_prune_rewound(&sid, plan.cutoff_seq, edit.prompt_seq)
        {
            Ok(pruned) => {
                for pin in pruned {
                    self.ctx.bus.publish(BusMsg::MessagePinChanged(MessagePinChanged {
                        session_id: pin.session_id,
                        pin_id: pin.pin_id,
                        pin: None,
                        removed: true,
                    }));
                }
            }
            Err(e) => {
                tracing::warn!(session = %sid, "prune message pins on edit: {e:#}");
            }
        }

        self.append(
            EventType::SessionRewound,
            json!({
                "cutoff_seq": plan.cutoff_seq,
                "replaced_prompt_seq": edit.prompt_seq,
                "restored_files": restored_files,
            }),
        );
        // The rewind hid the handoff: the log says again whose answers follow.
        if let Some(h) = &plan.hidden_handoff {
            self.append(EventType::AgentChanged, h.clone());
        }
        // Editing stops what was going on, as Stop does: nothing that waited
        // is sent. That includes a message recorded while the agent was being
        // rewound, which this actor has not been handed yet (it is skipped
        // when it arrives). Said after the marker, so the apps can see it.
        self.queue.clear();
        self.run_next = false;
        self.ctx.drop_queued(&sid, "stopped");
        self.paused = false;
        self.close_hidden_fates();

        let mut payload = json!({
            "text": edit.text,
            "prompt_id": edit.prompt_id,
            "device": edit.origin,
            "tracked": true,
        });
        if !edit.attachments.is_empty() {
            payload["attachments"] = serde_json::to_value(&edit.attachments).unwrap();
        }
        let ev = match self
            .ctx
            .store
            .append_prompt(&sid, &edit.prompt_id, payload, MAX_QUEUED_PROMPTS)
        {
            Ok(PromptAppend::New(ev)) => ev,
            Ok(PromptAppend::Known(seq)) => {
                let _ = edit
                    .reply
                    .send(Ok(SessionPromptResult { seq, accepted: false }));
                return;
            }
            Ok(PromptAppend::Full) => {
                let _ = edit.reply.send(Err(RpcError::invalid_state(
                    "prompt queue is full",
                )));
                return;
            }
            Err(e) => {
                let _ = edit.reply.send(Err(RpcError::internal(e.to_string())));
                return;
            }
        };
        let seq = ev.seq;
        for a in edit
            .attachments
            .iter()
            .filter(|a| self.ctx.uploads.get(&a.attachment_id).is_ok())
        {
            if let Err(e) = self.ctx.uploads.keep(&sid, &a.attachment_id) {
                tracing::warn!(session = %sid, "keep {}: {e}", a.attachment_id);
            }
        }
        self.ctx.bus.publish(BusMsg::Event(ev));
        if is_fresh && plan.brief_upto.is_none() {
            let t = title::from_prompt(&edit.text).or_else(|| {
                edit.attachments
                    .first()
                    .and_then(|a| title::from_prompt(&a.name))
            });
            if let Some(t) = t {
                let _ = self
                    .ctx
                    .store
                    .session_set_auto_title(&sid, &t, TitleSource::Prompt);
            }
        }
        self.ctx.publish_session(&sid);
        self.queue.push_back(Queued {
            seq,
            text: edit.text,
            attachments: edit.attachments,
        });
        let _ = edit
            .reply
            .send(Ok(SessionPromptResult { seq, accepted: true }));
    }

    async fn start_turn(&mut self, q: Queued) -> Result<()> {
        if !self.title_asked {
            self.ask_title(&q.text).await;
        }
        let seq = q.seq;
        // Capture a lightweight git tree snapshot before this turn touches any
        // files, so either an ACP cursor or an in-place prompt edit can restore
        // exact files.
        self.turn_had_output = false;
        let last_seq = self
            .ctx
            .store
            .session_get(&self.session.session_id)
            .ok()
            .flatten()
            .map(|s| s.last_seq)
            .unwrap_or(seq);
        self.pre_turn_cutoff_seq = if last_seq == seq {
            seq.saturating_sub(1)
        } else {
            last_seq
        };
        self.pre_turn_checkpoint = if let Some(wt) = &self.session.worktree {
            let dir = Path::new(&wt.path);
            if dir.join(".git").exists() {
                let cp_id = format!("pre-{seq}");
                match crate::worktree::capture_checkpoint(dir, &self.session.session_id, &cp_id).await {
                    Ok(cp) => Some(cp),
                    Err(e) => {
                        tracing::debug!(session = %self.session.session_id, "pre-turn checkpoint: {e:#}");
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        let tc = crate::store::TurnCheckpoint {
            session_id: self.session.session_id.clone(),
            prompt_seq: seq,
            cutoff_seq: self.pre_turn_cutoff_seq,
            head_commit: self.pre_turn_checkpoint.as_ref().map(|c| c.head_commit.clone()),
            tree_sha: self.pre_turn_checkpoint.as_ref().map(|c| c.tree_sha.clone()),
            ref_name: self.pre_turn_checkpoint.as_ref().map(|c| c.ref_name.clone()),
            created_at: now_ms(),
        };
        if let Err(e) = self.ctx.store.turn_checkpoint_upsert(&tc) {
            tracing::debug!(session = %self.session.session_id, "store pre-turn checkpoint: {e:#}");
        }
        let acp_id = self.session.acp_session_id.clone().unwrap_or_default();
        let conn = self.agent.as_ref().unwrap().conn.clone();
        let memory = if std::mem::take(&mut self.memory_due) { self.memory_block() } else { None };
        let brief = self.handoff_brief().await;
        let mut prompt = self.prompt_blocks(q)?;
        let mut state_extra = json!({"prompt_seq": seq});
        if memory.is_some() || brief.is_some() {
            self.context_injected = true;
        }
        if let Some((block, used)) = memory {
            // Appended after the user's message with a blank line so agents
            // that concatenate text blocks without a separator (e.g. `agy acp`)
            // keep the user's request first and visually separated.
            prompt.push(json!({"type": "text", "text": format!("\n\n{block}")}));
            state_extra["memory"] = serde_json::to_value(used).unwrap();
        }
        // First of all: what the session was about before this agent had it.
        self.brief_sent = brief.is_some();
        if let Some(block) = brief {
            prompt.insert(0, json!({"type": "text", "text": block}));
            state_extra["handoff_brief"] = json!(true);
        }
        let rx = conn
            .request(
                "session/prompt",
                json!({"sessionId": acp_id, "prompt": prompt}),
            )
            .await?;
        self.turn = Some(Box::pin(async move {
            rx.await
                .unwrap_or_else(|_| Err(RpcError::internal("agent exited")))
        }));
        self.turn_prompt_seq = seq;
        self.turn_context_used = None;
        self.turn_context_size = None;
        self.turn_cost_usd = None;
        self.failures.clear();
        self.cancel_requested = false;
        self.host_cancel_reason = None;
        self.set_state(SessionState::Running, None, Some(state_extra));
        Ok(())
    }

    /// The brief of the conversation this agent did not have, when it is
    /// owed one (see [`crate::handoff`]): the session was handed to it, or an
    /// edit rewound to a message another agent answered. The whole of that
    /// conversation is written beside the session's attachments for it.
    async fn handoff_brief(&mut self) -> Option<String> {
        let sid = self.session.session_id.clone();
        let upto = self.ctx.store.session_brief_seq(&sid).ok().flatten()?;
        let events = match self.ctx.store.events_after(&sid, 0, usize::MAX) {
            Ok(e) => e,
            Err(e) => {
                tracing::error!(session = %sid, "read events for the handoff brief: {e:#}");
                return None;
            }
        };
        let dir = Path::new(&self.workspace.path);
        let changes = match &self.session.worktree {
            Some(_) => crate::worktree::status_short(dir).await.ok(),
            None => None,
        };
        let file = attach_dir(&self.temp_dir).join(crate::handoff::TRANSCRIPT_FILE);
        let Some(brief) = crate::handoff::build(&events, upto, changes.as_deref(), Some(&file.to_string_lossy())) else {
            // Nothing had been said: there is nothing to owe.
            let _ = self.ctx.store.session_set_brief_seq(&sid, None);
            return None;
        };
        let written = std::fs::create_dir_all(attach_dir(&self.temp_dir))
            .and_then(|()| {
                // The folder is the host's (see [`stage_attachment`]); a file
                // from an earlier brief is replaced, not written through.
                let _ = std::fs::remove_file(&file);
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .mode(0o600)
                    .open(&file)
            })
            .and_then(|mut f| std::io::Write::write_all(&mut f, brief.transcript.as_bytes()));
        let text = match written {
            Ok(()) => brief.text,
            Err(e) => {
                tracing::warn!(session = %sid, "write the earlier conversation for the new agent: {e}");
                // The brief without the file it would point to.
                crate::handoff::build(&events, upto, changes.as_deref(), None)?.text
            }
        };
        tracing::info!(session = %sid, upto, bytes = text.len(), "the turn starts with a brief of the earlier conversation");
        Some(text)
    }

    /// The agent has the brief its turn began with: it answered, or at
    /// least began to. (A turn that failed before that is briefed again.)
    fn brief_got_through(&mut self) {
        if std::mem::take(&mut self.brief_sent) {
            if let Err(e) = self.ctx.store.session_set_brief_seq(&self.session.session_id, None) {
                tracing::warn!(session = %self.session.session_id, "note that the brief was given: {e:#}");
            }
        }
    }

    /// The workspace's memory brief and topic index for the first turn, when
    /// memory is enabled and the workspace has at least one page.
    fn memory_block(&self) -> Option<(String, MemoryUsed)> {
        let ws = self.ctx.store.workspace_get(&self.workspace.workspace_id).ok()??;
        if !ws.memory.enabled {
            return None;
        }
        let (text, used) = crate::memories::session_block(&self.ctx, &ws.workspace_id)?;
        tracing::info!(
            session = %self.session.session_id,
            brief = used.brief,
            topics = used.topics,
            "the session starts with workspace memory"
        );
        Some((text, used))
    }

    /// ACP content for a prompt. Attached files are copied into the session's
    /// attachments folder, which the agent can read but not write, and named
    /// in the text so every agent sees them; images also go inline and small
    /// text files embedded when the agent says it accepts those.
    fn prompt_blocks(&self, q: Queued) -> Result<Vec<Value>> {
        if q.attachments.is_empty() {
            return Ok(vec![json!({"type": "text", "text": q.text})]);
        }
        let dir = attach_dir(&self.temp_dir);
        std::fs::create_dir_all(&dir)?;
        let image_ok = self.prompt_caps["image"].as_bool().unwrap_or(false);
        let embed_ok = self.prompt_caps["embeddedContext"].as_bool().unwrap_or(false);
        let mut listing = String::from("Attached files (read them from these paths):");
        let mut extra = vec![];
        for a in &q.attachments {
            let src = match self.ctx.uploads.get_for(&self.session.session_id, &a.attachment_id) {
                Ok((_, p)) => p,
                Err(_) => {
                    listing.push_str(&format!("\n- {} (no longer available)", a.name));
                    continue;
                }
            };
            let (dest, mut staged) = stage_attachment(&dir, &a.name, &src)?;
            self.ctx.uploads.remove(&a.attachment_id);
            let path = dest.to_string_lossy().to_string();
            listing.push_str(&format!("\n- {path} ({}, {})", a.mime, human_size(a.size)));
            let uri = format!("file://{path}");
            // Read back from the descriptor the copy wrote, never the path.
            let read_back = |f: &mut std::fs::File, limit: u64| -> std::io::Result<Vec<u8>> {
                use std::io::Read;
                let mut buf = vec![];
                f.take(limit).read_to_end(&mut buf)?;
                Ok(buf)
            };
            if a.is_image() && image_ok && a.size <= 5 * 1024 * 1024 && a.mime != "image/heic" {
                use base64::Engine;
                let bytes = read_back(&mut staged, 5 * 1024 * 1024)?;
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                extra.push(json!({"type": "image", "mimeType": a.mime, "data": data, "uri": uri}));
            } else if embed_ok && is_text_mime(&a.mime) && a.size <= 256 * 1024 {
                match read_back(&mut staged, 256 * 1024).map(String::from_utf8) {
                    Ok(Ok(text)) => extra.push(json!({
                        "type": "resource",
                        "resource": {"uri": uri, "mimeType": a.mime, "text": text}
                    })),
                    _ => extra.push(resource_link(&uri, a)),
                }
            } else {
                extra.push(resource_link(&uri, a));
            }
        }
        let text = if q.text.trim().is_empty() {
            listing
        } else {
            format!("{}\n\n{listing}", q.text)
        };
        let mut blocks = vec![json!({"type": "text", "text": text})];
        blocks.extend(extra);
        Ok(blocks)
    }

    async fn request_cancel(&mut self, host_reason: Option<String>) {
        // Stop is the user's: what waits behind the turn is not sent. When the
        // host stops a turn, it waits (held back as the turn ends).
        let by_user = host_reason.is_none();
        if self.turn.is_none() {
            if by_user {
                self.drop_queue("stopped");
            }
            return;
        }
        self.cancel_requested = true;
        if host_reason.is_some() {
            self.host_cancel_reason = host_reason;
        }
        if by_user {
            self.drop_queue("stopped");
        }
        if let Some(a) = &self.agent {
            let acp_id = self.session.acp_session_id.clone().unwrap_or_default();
            let _ = a
                .conn
                .notify("session/cancel", json!({"sessionId": acp_id}))
                .await;
        }
        if self.cancel_deadline.is_none() {
            self.cancel_deadline = Some(Instant::now() + CANCEL_GRACE);
        }
    }

    fn finish_turn(&mut self, r: Result<Value, RpcError>) {
        self.record_pending_calls();
        self.flush_all();
        self.cancel_deadline = None;
        if r.is_ok() {
            self.brief_got_through();
        }
        // A turn that failed with nothing said: the next one is briefed again.
        self.brief_sent = false;
        let mut payload = match &r {
            Ok(v) => json!({
                "stop_reason": v["stopReason"].as_str().unwrap_or("end_turn"),
                "usage": v.get("usage").cloned().unwrap_or(Value::Null),
            }),
            Err(e) => json!({"stop_reason": "error", "error": e.message}),
        };
        // Its login ran out mid-session (OpenCode says so per turn): the
        // apps can offer to sign in again from here.
        if let Err(e) = &r {
            if acp::is_auth_error(e) && self.can_sign_in() {
                payload["sign_in"] = json!(true);
            }
        }
        if self.cancel_requested && payload["stop_reason"] != "error" {
            payload["stop_reason"] = json!("cancelled");
        }
        // The user's own Stop: what they say next is meant to be answered.
        // (A turn stopped for an edit is not that: what waits is held until
        // the edit has rewound and dropped it, or for the user if it fails.)
        let stopped_by_user = self.cancel_requested && self.host_cancel_reason.is_none() && self.pending_edit.is_none();
        if let Some(reason) = self.host_cancel_reason.take() {
            payload["host_reason"] = json!(reason);
        }
        payload["prompt_seq"] = json!(self.turn_prompt_seq);
        if let Some(model) = self.active_config_value("model") {
            payload["model"] = json!(model);
        }
        if let Some(effort) = self.active_config_value("thought_level").or_else(|| self.active_config_value("effort")) {
            payload["effort"] = json!(effort);
        }
        if let Some(used) = self.turn_context_used.take() {
            payload["context_used"] = json!(used);
        }
        if let Some(size) = self.turn_context_size.take() {
            payload["context_size"] = json!(size);
        }
        if let Some(cost) = self.turn_cost_usd.take() {
            payload["cost_usd"] = json!(cost);
        }
        // Messages written to follow a finished turn wait for the user's word
        // when it did not finish.
        let finished = payload["stop_reason"] == "end_turn";
        self.append(EventType::TurnEnd, payload);
        if !finished && !stopped_by_user && !self.queue.is_empty() {
            self.set_paused(true);
        }
        self.cancel_requested = false;
        self.pre_turn_checkpoint = None;
        self.tools.retain(|_, t| !t.finished);
        if matches!(
            self.state,
            SessionState::Running | SessionState::WaitingApproval
        ) {
            self.set_state(SessionState::Idle, None, None);
        }
    }

    /// Write out streamed text as one coalesced event.
    fn flush(&mut self) {
        if let Some((kind, text)) = self.buf.take() {
            if !text.is_empty() {
                self.append(kind, json!({"text": text}));
            }
        }
    }

    /// Write out the main agent's streamed text and every subagent's.
    fn flush_all(&mut self) {
        self.flush();
        for (parent, text) in std::mem::take(&mut self.sub_bufs) {
            self.append_subagent_text(&parent, text);
        }
    }

    /// Write out what one subagent has said since its last step.
    fn flush_subagent(&mut self, parent: &str) {
        if let Some(i) = self.sub_bufs.iter().position(|(p, _)| p == parent) {
            let (parent, text) = self.sub_bufs.remove(i);
            self.append_subagent_text(&parent, text);
        }
    }

    fn append_subagent_text(&self, parent: &str, text: String) {
        if !text.trim().is_empty() {
            self.append(
                EventType::SubagentMessage,
                json!({"parent_tool_call_id": parent, "text": text}),
            );
        }
    }

    /// A subagent's message chunk: coalesced per subagent, never part of the
    /// main reply (and not streamed as deltas).
    fn stream_subagent(&mut self, parent: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        self.record_pending_calls_of(Some(parent));
        self.streamed_at = Some(Instant::now());
        match self.sub_bufs.iter_mut().find(|(p, _)| p == parent) {
            Some((_, buf)) => buf.push_str(text),
            None => self.sub_bufs.push((parent.to_string(), text.to_string())),
        }
    }

    fn stream(&mut self, kind: EventType, text: &str) {
        if text.is_empty() {
            return;
        }
        self.record_pending_calls_of(None);
        self.streamed_at = Some(Instant::now());
        match &mut self.buf {
            Some((k, buf)) if *k == kind => buf.push_str(text),
            _ => {
                self.flush();
                self.buf = Some((kind, text.to_string()));
            }
        }
        self.ctx.bus.publish(BusMsg::Delta(SessionDelta {
            session_id: self.sid(),
            kind,
            text: text.to_string(),
            side_id: None,
        }));
    }

    async fn on_incoming(&mut self, msg: Incoming) {
        match msg {
            Incoming::Notification(n) if n.method == "session/update" => {
                // Updates for another ACP session are a side conversation's
                // (or one the host doesn't know): never the transcript's.
                if let (Some(from), Some(main)) =
                    (n.params["sessionId"].as_str(), self.session.acp_session_id.as_deref())
                {
                    if from != main {
                        if let Some(side_id) = self.side_routes.get(from).cloned() {
                            self.on_side_update(&side_id, &n.params["update"]);
                        } else if let Some(a) = self.title_ask.as_mut().filter(|a| a.acp_id.as_deref() == Some(from)) {
                            let u = &n.params["update"];
                            if u["sessionUpdate"] == "agent_message_chunk" && parent_tool_use_id(u).is_none() {
                                a.text.push_str(&acp::content_text(&u["content"]));
                            }
                        }
                        return;
                    }
                }
                let u = &n.params["update"];
                // Replaying a conversation (`session/load`) writes nothing
                // to the log, but the commands told meanwhile are today's.
                if u["sessionUpdate"] == "available_commands_update" {
                    self.set_commands(parse_commands(&u["availableCommands"]));
                } else if !self.loading {
                    self.on_update(u).await;
                }
            }
            Incoming::Notification(_) => {}
            Incoming::Request(r) => {
                let conn = self.agent.as_ref().unwrap().conn.clone();
                let result = match r.method.as_str() {
                    // Sandbox-local tools are approved automatically: the
                    // sandbox is the boundary.
                    // Writing a title needs no tools.
                    "session/request_permission" if self.is_title_conversation(&r.params) => {
                        Ok(acp::auto_reject_outcome(&r.params))
                    }
                    "session/request_permission" => Ok(acp::auto_allow_outcome(&r.params)),
                    m => Err(RpcError::new(
                        jsonrpc::codes::METHOD_NOT_FOUND,
                        format!("host does not provide {m}"),
                    )),
                };
                let _ = conn.respond(r.id, result).await;
            }
            Incoming::Response(r) => {
                if let Some(a) = &self.agent {
                    a.conn.resolve(r);
                }
            }
            Incoming::Closed(_) => {
                if let Some(a) = &self.agent {
                    a.conn.fail_pending();
                }
            }
        }
    }

    fn is_title_conversation(&self, params: &Value) -> bool {
        let from = params["sessionId"].as_str();
        from.is_some() && self.title_ask.as_ref().is_some_and(|a| a.acp_id.as_deref() == from)
    }

    async fn on_update(&mut self, u: &Value) {
        let kind = u["sessionUpdate"].as_str().unwrap_or_default();
        let parent = parent_tool_use_id(u);
        match kind {
            "agent_message_chunk" => {
                self.turn_had_output = true;
                self.brief_got_through();
                match parent {
                    Some(p) => self.stream_subagent(&p, &acp::content_text(&u["content"])),
                    None => self.stream(EventType::AgentMessage, &acp::content_text(&u["content"])),
                }
            }
            // A subagent's thinking is dropped: its steps and words are shown.
            "agent_thought_chunk" if parent.is_some() => {}
            "agent_thought_chunk" => {
                self.turn_had_output = true;
                self.brief_got_through();
                self.stream(EventType::AgentThought, &acp::content_text(&u["content"]))
            }
            "tool_call" | "tool_call_update" => {
                self.turn_had_output = true;
                self.brief_got_through();
                self.on_tool(kind == "tool_call", u).await
            }
            "cursor_update" => self.on_cursor_update(u).await,
            "config_option_update" => {
                if let Some(opts) = parse_config_options(&u["configOptions"]) {
                    self.set_config_options(opts);
                }
            }
            // The agent names the session itself: its name wins over the host's
            // unless the host injected `<workspace-memory>` or `<session-handoff>`
            // into this conversation, which can cause the agent's auto-titler to
            // name the session after the injected context rather than the user's
            // request (while `ask_title` names it from the raw prompt alone).
            "session_info_update" => {
                if self.context_injected {
                    tracing::debug!(
                        session = %self.session.session_id,
                        title = u["title"].as_str().unwrap_or(""),
                        "ignoring agent session_info_update because host injected context into this conversation"
                    );
                } else if let Some(t) = u["title"].as_str().and_then(title::from_agent) {
                    self.set_auto_title(&t, TitleSource::Agent);
                }
            }
            "usage_update" => {
                if let Some(used) = u["used"].as_u64() {
                    self.turn_context_used = Some(used);
                }
                if let Some(size) = u["size"].as_u64() {
                    self.turn_context_size = Some(size);
                }
                if let Some(cost) = u["cost"]["amount"].as_f64() {
                    self.turn_cost_usd = Some(cost);
                }
            }
            _ => {}
        }
    }

    /// Record a forkable history cursor reported by the agent (`cursor_update`)
    /// along with its git tree checkpoint (if this session has a worktree).
    async fn on_cursor_update(&mut self, u: &Value) {
        let Some(cursor_id) = u["cursorId"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let can_fork = u["capabilities"]
            .get("fork")
            .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
        if !can_fork {
            return;
        }
        let sid = self.session.session_id.clone();
        // If this cursor arrives at the start of a turn before any output, it
        // anchors right before `turn_prompt_seq` (i.e. after the previous turn).
        let (cutoff_seq, prompt_seq, checkpoint) = if self.turn.is_some() && !self.turn_had_output {
            // Skip a cursor before the very first turn when no prior turn exists.
            if self.pre_turn_cutoff_seq <= 0
                || !self.ctx.store.session_has_turns(&sid).unwrap_or(false)
            {
                return;
            }
            (
                self.pre_turn_cutoff_seq,
                Some(self.turn_prompt_seq),
                self.pre_turn_checkpoint.take(),
            )
        } else {
            let last_seq = self
                .ctx
                .store
                .session_get(&sid)
                .ok()
                .flatten()
                .map(|s| s.last_seq)
                .unwrap_or(0);
            let cp = if let Some(wt) = &self.session.worktree {
                let dir = Path::new(&wt.path);
                if dir.join(".git").exists() {
                    crate::worktree::capture_checkpoint(dir, &sid, cursor_id)
                        .await
                        .ok()
                } else {
                    None
                }
            } else {
                None
            };
            (
                last_seq,
                (self.turn_prompt_seq > 0).then_some(self.turn_prompt_seq),
                cp,
            )
        };
        let has_checkpoint = checkpoint.is_some();
        let row = crate::store::SessionCheckpoint {
            session_id: sid.clone(),
            cursor_id: cursor_id.to_string(),
            cutoff_seq,
            prompt_seq,
            acp_session_id: self.session.acp_session_id.clone(),
            head_commit: checkpoint.as_ref().map(|c| c.head_commit.clone()),
            tree_sha: checkpoint.as_ref().map(|c| c.tree_sha.clone()),
            ref_name: checkpoint.as_ref().map(|c| c.ref_name.clone()),
            created_at: now_ms(),
        };
        if let Err(e) = self.ctx.store.checkpoint_upsert(&row) {
            tracing::warn!(session = %sid, cursor = cursor_id, "store cursor checkpoint: {e:#}");
            return;
        }
        self.append(
            EventType::SessionCursor,
            json!({
                "cursor_id": cursor_id,
                "cutoff_seq": cutoff_seq,
                "prompt_seq": prompt_seq,
                "can_fork": true,
                "has_checkpoint": has_checkpoint,
            }),
        );
    }

    /// Write the `tool.call` event for a call whose arguments are now known.
    fn record_call(&mut self, id: &str) {
        let Some(t) = self.tools.get_mut(id) else {
            return;
        };
        if t.recorded || t.is_mcp {
            t.recorded = true;
            return;
        }
        t.recorded = true;
        let mut payload = json!({
            "tool_call_id": id,
            "name": t.title,
            "kind": t.kind,
            "arguments": t.raw_input,
            "source": "sandbox",
            "locations": t.locations,
        });
        if let Some(n) = &t.tool_name {
            payload["tool_name"] = json!(n);
        }
        if is_subagent_tool(t.tool_name.as_deref()) {
            payload["subagent"] = subagent_info(&t.raw_input);
        }
        let parent = t.parent.clone().filter(|p| p != id);
        if let Some(p) = &parent {
            payload["parent_tool_call_id"] = json!(p);
            // The subagent's call comes first, then what it said before
            // this step.
            self.record_call(p);
            self.flush_subagent(p);
        }
        self.append(EventType::ToolCall, payload);
    }

    /// Record calls still waiting for arguments (before other output).
    fn record_pending_calls(&mut self) {
        let ids: Vec<String> = self
            .tools
            .iter()
            .filter(|(_, t)| !t.recorded)
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            self.record_call(&id);
        }
    }

    /// Record the pending calls of one agent (`None`: the main agent's)
    /// before its text, leaving parallel subagents' calls to their input.
    fn record_pending_calls_of(&mut self, parent: Option<&str>) {
        let ids: Vec<String> = self
            .tools
            .iter()
            .filter(|(_, t)| !t.recorded && t.parent.as_deref() == parent)
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            self.record_call(&id);
        }
    }

    async fn on_tool(&mut self, is_new: bool, u: &Value) {
        let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
        if id.is_empty() {
            return;
        }
        let has_input = |v: &Value| match v {
            Value::Null => false,
            Value::Object(o) => !o.is_empty(),
            _ => true,
        };
        let parent = parent_tool_use_id(u);
        let tool_name = u["_meta"]["claudeCode"]["toolName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if is_new || !self.tools.contains_key(&id) {
            // A main-agent call ends the main agent's text; a subagent's
            // call ends only that subagent's (in `record_call`).
            if parent.is_none() {
                self.flush();
            }
            let title = u["title"].as_str().unwrap_or("tool").to_string();
            let raw_input = u.get("rawInput").cloned().unwrap_or(Value::Null);
            // Calls to our own MCP gateway are recorded by the gateway itself.
            let is_mcp = is_gateway_tool(&title, u);
            let signature = call_signature(parent.as_deref(), &title, &raw_input);
            self.tools.insert(
                id.clone(),
                ToolInfo {
                    signature,
                    is_mcp,
                    title,
                    finished: false,
                    streamed: String::new(),
                    recorded: false,
                    kind: u.get("kind").cloned().unwrap_or(Value::Null),
                    raw_input: raw_input.clone(),
                    locations: u.get("locations").cloned().unwrap_or(Value::Null),
                    tool_name,
                    parent,
                },
            );
            if has_input(&raw_input) {
                self.record_call(&id);
            }
        } else if let Some(t) = self.tools.get_mut(&id) {
            if let Some(title) = u["title"].as_str() {
                t.title = title.to_string();
                if !t.is_mcp {
                    t.is_mcp = is_gateway_tool(title, u);
                }
            }
            if t.parent.is_none() {
                t.parent = parent;
            }
            if tool_name.is_some() {
                t.tool_name = tool_name;
            }
            if let Some(ri) = u.get("rawInput").filter(|v| has_input(v)) {
                t.raw_input = ri.clone();
                t.signature = call_signature(t.parent.as_deref(), &t.title, ri);
            }
            if let Some(k) = u.get("kind") {
                t.kind = k.clone();
            }
            if let Some(l) = u.get("locations").filter(|v| !v.is_null()) {
                t.locations = l.clone();
            }
            let ready = has_input(&t.raw_input)
                || matches!(
                    u["status"].as_str(),
                    Some("in_progress" | "completed" | "failed")
                );
            if ready && !t.recorded {
                self.record_call(&id);
            }
        }
        if let Some(t) = self.tools.get_mut(&id) {
            for key in ["terminal_output_delta", "terminal_output"] {
                if let Some(d) = u["_meta"][key]["data"].as_str() {
                    if t.streamed.len() < TOOL_OUTPUT_LIMIT * 2 {
                        t.streamed.push_str(d);
                    }
                }
            }
        }
        let status = u["status"].as_str().unwrap_or_default();
        if status != "completed" && status != "failed" {
            return;
        }
        self.record_call(&id);
        let Some(info) = self.tools.get_mut(&id) else {
            return;
        };
        if info.finished {
            return;
        }
        info.finished = true;
        let is_mcp = info.is_mcp;
        let signature = info.signature.clone();
        let title = info.title.clone();
        let parent = info.parent.clone();
        let streamed = std::mem::take(&mut info.streamed);
        let mut output = acp::content_text(&u["content"]);
        if output.is_empty() {
            output = streamed;
        }
        let exit_code = u["rawOutput"]["exit_code"]
            .as_i64()
            .or(u["rawOutput"]["exitCode"].as_i64());
        if output.is_empty() {
            if let Some(ro) = u.get("rawOutput") {
                output = match ro {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    v => v.to_string(),
                };
            }
        }
        let raw_bytes = output.len();
        let (output, truncated) = truncate(&output, TOOL_OUTPUT_LIMIT);
        let sandbox_denied = looks_like_sandbox_denial(&output);
        // A finished subagent's last words come before its report.
        self.flush_subagent(&id);
        if let Some(p) = &parent {
            self.flush_subagent(p);
        }
        if !is_mcp {
            let mut payload = json!({
                "tool_call_id": id,
                "name": title,
                "status": status,
                "output": output,
                "truncated": truncated,
                "raw_bytes": raw_bytes,
                "sandbox_denied": sandbox_denied,
                "exit_code": exit_code,
            });
            if let Some(p) = &parent {
                payload["parent_tool_call_id"] = json!(p);
            }
            self.append(EventType::ToolResult, payload);
        }
        if status == "failed" {
            let n = self.failures.entry(signature).or_insert(0);
            *n += 1;
            if *n >= REPEAT_FAILURE_LIMIT && !self.cancel_requested {
                let reason = format!("the same tool call failed {REPEAT_FAILURE_LIMIT} times in one turn ({title}); the host stopped the turn");
                tracing::warn!(session = %self.session.session_id, "{reason}");
                self.request_cancel(Some(reason)).await;
            }
        }
    }

    /// Stop the agent so the sandbox runtime can clean up after itself:
    /// close stdin, then SIGTERM the runtime alone (it forwards the signal and
    /// removes its mount points), and only then kill the whole group.
    async fn stop_agent(&mut self) {
        self.title_ask = None;
        let Some(mut a) = self.agent.take() else {
            if let Some(dir) = self.shared_folder.take() {
                self.folders.release(&dir, self.started_at);
            }
            return;
        };
        drop(a.conn);
        drop(a.incoming);
        // Capture the process-group id before waiting: once `child.wait()`
        // reaps the leader, `child.id()` becomes `None` and we would fail to
        // kill any orphaned grandchildren left in the group.
        let pgid = a.child.id();
        let mut exited = matches!(
            tokio::time::timeout(Duration::from_secs(2), a.child.wait()).await,
            Ok(Ok(_))
        );
        if !exited {
            sandbox::terminate(&mut a.child);
            exited = matches!(
                tokio::time::timeout(Duration::from_secs(5), a.child.wait()).await,
                Ok(Ok(_))
            );
        }
        if !exited {
            sandbox::kill_tree(&mut a.child);
            // Kill any remaining group members while the leader is still
            // unreaped so the pgid cannot be reused before SIGKILL lands.
            if let Some(pgid) = pgid {
                sandbox::kill_group_pid(pgid);
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), a.child.wait()).await;
        } else if let Some(pgid) = pgid {
            sandbox::kill_group_pid(pgid);
        }
        // Whatever left the process group (a daemon it started) is still in
        // the memory group.
        if let Some(g) = &a.group {
            g.close();
        }
        if let Some(dir) = self.shared_folder.take() {
            // The last session out removes the placeholders.
            self.folders.release(&dir, self.started_at);
        } else if !self.ctx.cfg.fake_agent_unsandboxed || self.spec.kind != AgentKind::Fake {
            // A folder of its own: a quick task's, or its worktree.
            sandbox::sweep_mount_points(
                std::path::Path::new(&self.workspace.path),
                self.started_at,
            );
        }
    }
}

/// An archived session's worktree goes, unless it has changes nobody committed.
async fn remove_worktree(session_id: &str, wt: &SessionWorktree) {
    match crate::worktree::remove_if_clean(wt).await {
        Ok(removed) => tracing::info!(session = session_id, removed, "archived session's worktree"),
        Err(e) => tracing::warn!(session = session_id, "could not remove the worktree {}: {e:#}", wt.path),
    }
}

/// What the repeat-failure guard counts: the same call by the same agent
/// (parallel subagents doing the same thing are counted apart).
fn call_signature(parent: Option<&str>, title: &str, raw_input: &Value) -> String {
    format!("{}\u{0}{title}\u{0}{raw_input}", parent.unwrap_or(""))
}

/// Whether an ACP tool call is a call to our MCP gateway (named `agenthost`),
/// which records MCP calls itself. Agents name MCP tools differently:
/// `mcp__agenthost__<tool>` (Claude Code), `agenthost.<tool>` or
/// `agenthost/<tool>` (Codex, OpenCode).
pub fn is_gateway_tool(title: &str, update: &Value) -> bool {
    let t = title.trim().to_ascii_lowercase();
    let named = t.starts_with("mcp__agenthost__")
        || t.starts_with("agenthost.")
        || t.starts_with("agenthost/")
        || t.starts_with("agenthost_")
        || t.starts_with("agenthost:")
        || t.starts_with("agenthost-")
        || t.contains("(agenthost");
    let server = update["rawInput"]["server"]
        .as_str()
        .or(update["rawInput"]["providerIdentifier"].as_str())
        .or(update["_meta"]["server"].as_str())
        == Some("agenthost");
    named || server
}

/// Output that suggests the sandbox refused a file operation.
pub fn looks_like_sandbox_denial(output: &str) -> bool {
    let o = output.to_ascii_lowercase();
    o.contains("read-only file system")
        || o.contains("operation not permitted")
        || o.contains("permission denied")
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// A start-up failure with a user-facing reason and structured detail.
#[derive(Debug)]
struct StartFailure {
    reason: String,
    detail: Value,
}

impl StartFailure {
    #[allow(clippy::new_ret_no_self)]
    fn new(reason: impl Into<String>, detail: Value) -> anyhow::Error {
        anyhow::Error::new(StartFailure {
            reason: reason.into(),
            detail,
        })
    }
}

impl std::fmt::Display for StartFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for StartFailure {}

/// An agent's "log in first" error, as ACP's `auth_required` or in words.
fn is_login_error(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    [
        "authentication required",
        "authentication failed",
        "authentication expired",
        "authentication_error",
        "auth_required",
        "not logged in",
        "please log in",
        "log back in",
        "login required",
        "run /login",
        "sign in again",
        "not signed in",
        "token has expired",
        "token expired",
        "token is expired",
        "invalid api key",
        "invalid_grant",
        "401 unauthorized",
    ]
    .iter()
    .any(|p| r.contains(p))
}

fn prefix_failure(e: anyhow::Error, prefix: &str) -> anyhow::Error {
    match e.downcast::<StartFailure>() {
        Ok(f) => StartFailure::new(format!("{prefix}: {}", f.reason), f.detail),
        Err(e) => e.context(prefix.to_string()),
    }
}

#[allow(dead_code)]
fn _assert_send() {
    fn is_send<T: Send>() {}
    is_send::<Actor>();
}

/// Temporary copy of a parent Claude Code `.jsonl` transcript placed in the
/// child worktree's encoded project directory so `claude-agent-acp` can find
/// it during `session/fork` across different `cwd`s. Removed automatically on drop.
struct SeededClaudeTranscript(PathBuf);

impl Drop for SeededClaudeTranscript {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn encode_claude_project_dir(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect()
}

fn seed_claude_transcript(
    claude_dir: &Path,
    parent_acp_id: &str,
    parent_session_id: &str,
    child_session_id: &str,
    child_cwd: &Path,
) -> Option<SeededClaudeTranscript> {
    let projects = claude_dir.join("projects");
    let file_name = format!("{parent_acp_id}.jsonl");
    let entries = std::fs::read_dir(&projects).ok()?;
    let (src_dir_name, src_file) = entries.flatten().find_map(|e| {
        let p = e.path().join(&file_name);
        if p.is_file() {
            Some((e.file_name().to_string_lossy().into_owned(), p))
        } else {
            None
        }
    })?;

    // Derive the exact encoded directory name for `child_cwd` by substituting
    // the worktree session id using the same `_` / `-` convention Claude used
    // for the parent, falling back to Claude's standard path encoding.
    let parent_dashed = parent_session_id.replace('_', "-");
    let child_dashed = child_session_id.replace('_', "-");
    let dst_dir_name = if src_dir_name.contains(parent_session_id) {
        src_dir_name.replace(parent_session_id, child_session_id)
    } else if src_dir_name.contains(&parent_dashed) {
        src_dir_name.replace(&parent_dashed, &child_dashed)
    } else {
        encode_claude_project_dir(child_cwd)
    };

    let dst_dir = projects.join(dst_dir_name);
    let dst_file = dst_dir.join(&file_name);
    if dst_file == src_file || dst_file.exists() {
        return None;
    }
    std::fs::create_dir_all(&dst_dir).ok()?;
    std::fs::copy(&src_file, &dst_file).ok()?;
    Some(SeededClaudeTranscript(dst_file))
}

/// Recursively copy regular files and directories from `src` into `dst`
/// (skipping symlinks so a quick task can't plant a link outside its folder).
fn copy_dir_contents(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_contents(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

impl From<StartFailure> for RpcError {
    fn from(f: StartFailure) -> Self {
        RpcError::new(jsonrpc::codes::UNAVAILABLE, f.reason).with_data(f.detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// H2: staging an attachment must never write through a name the agent
    /// put there, and what the host reads back must be what it wrote.
    #[test]
    fn staging_an_attachment_refuses_a_planted_name() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("src.txt"), dir.path().join("dest"));
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(&src, b"the attachment").unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, b"a file outside the sandbox").unwrap();

        // A symlink pointing at a file outside: the write must not follow it.
        std::os::unix::fs::symlink(&secret, dest.join("note.txt")).unwrap();
        let (path, mut file) = stage_attachment(&dest, "note.txt", &src).unwrap();
        assert_eq!(path, dest.join("note (2).txt"), "a taken name must not be written through");
        assert_eq!(std::fs::read(&secret).unwrap(), b"a file outside the sandbox");

        // The read-back comes from the descriptor, so swapping the path after
        // the copy changes nothing the agent is told.
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&secret, &path).unwrap();
        use std::io::Read;
        let mut back = String::new();
        file.read_to_string(&mut back).unwrap();
        assert_eq!(back, "the attachment", "the host read a file the agent swapped in");

        // A dangling symlink reports as free to `exists()`, and is the
        // clobber this guards: `O_CREAT|O_EXCL` refuses it all the same.
        let gone = dir.path().join("not-there.txt");
        std::os::unix::fs::symlink(&gone, dest.join("x.txt")).unwrap();
        assert!(!dest.join("x.txt").exists(), "a dangling link looks free");
        let (path, _) = stage_attachment(&dest, "x.txt", &src).unwrap();
        assert_eq!(path, dest.join("x (2).txt"));
        assert!(!gone.exists(), "the copy was written through a dangling link");
    }

    #[test]
    fn login_errors() {
        assert!(is_login_error("session/new: Authentication required"));
        assert!(is_login_error("Authentication expired. Please log back in."));
        assert!(is_login_error("session/new: OAuth token has expired"));
        assert!(is_login_error("API Error: 401 Unauthorized"));
        assert!(is_login_error("Invalid API key · Please run /login"));
        assert!(!is_login_error("agent exited (code 1)"));
        // A tool's own trouble isn't the agent's login.
        assert!(!is_login_error("session/prompt failed: model rate limit reached"));
        assert!(!is_login_error("could not read /srv/app/tokens/expired.json"));
    }

    #[test]
    fn gateway_tools_by_agent() {
        let none = json!({});
        assert!(is_gateway_tool("mcp__agenthost__probe__echo", &none)); // Claude Code
        assert!(is_gateway_tool("agenthost: magic_word", &none)); // Cursor
        assert!(is_gateway_tool("agenthost-magic_word: magic_word", &none)); // Cursor (permission)
        assert!(is_gateway_tool(
            "MCP: tool",
            &json!({"rawInput": {"providerIdentifier": "agenthost"}})
        ));
        assert!(is_gateway_tool("magic_word (agenthost MCP Server)", &none)); // Gemini CLI
        assert!(!is_gateway_tool("Shell: ls", &none));
        assert!(!is_gateway_tool(
            "MCP: tool",
            &json!({"rawInput": {"providerIdentifier": "figma"}})
        ));
    }
}
