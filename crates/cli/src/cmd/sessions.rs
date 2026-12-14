use crate::render::{follow_turn, wait_ready, Renderer};
use crate::util::{ago, print_json, resolve_agent, resolve_workspace};
use agenthost_client::{as_event, Client};
use agenthost_proto::jsonrpc::Notification;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, Result};
use clap::Subcommand;
use serde_json::json;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Subcommand)]
pub enum SessionCmd {
    List {
        #[arg(long)]
        workspace: Option<String>,
        /// Keep printing changes.
        #[arg(long)]
        watch: bool,
        /// List archived sessions instead.
        #[arg(long)]
        archived: bool,
    },
    /// Start a session.
    New {
        workspace: String,
        /// Agent, or agent:profile.
        agent: String,
    },
    /// Print a session's transcript.
    Show {
        session: String,
    },
    /// Send a prompt.
    Prompt {
        session: String,
        text: String,
        /// Wait for the turn to end, printing output.
        #[arg(long)]
        wait: bool,
        /// Client prompt id (for safe retries).
        #[arg(long)]
        id: Option<String>,
    },
    /// Stream a session's events.
    Attach {
        session: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
    },
    Cancel {
        session: String,
    },
    End {
        session: String,
    },
    /// End a session (if live) and hide it from the list.
    Archive {
        session: String,
    },
    /// Show an archived session in the list again.
    Unarchive {
        session: String,
    },
    /// Start an ended, failed or archived session again with its conversation.
    Resume {
        session: String,
    },
    /// Carry a session on with another agent (or another login of its
    /// agent): same files, branch and waiting messages; the new agent is
    /// told what came before. Stop a running turn first.
    Handoff {
        session: String,
        /// The agent that takes over, or agent:profile.
        agent: String,
    },
    /// Fork a session into a new standalone session (optionally from a cursor).
    Fork {
        session: String,
        /// Optional title for the forked session.
        #[arg(long)]
        title: Option<String>,
        /// Optional ACP cursor id (`session.cursor` event) to fork from an earlier point.
        #[arg(long)]
        cursor: Option<String>,
        /// Start from the parent branch's last commit without copying uncommitted changes.
        #[arg(long, conflicts_with = "checkpoint")]
        clean: bool,
        /// Restore the exact git file checkpoint captured at `--cursor`.
        #[arg(long, requires = "cursor")]
        checkpoint: bool,
    },
    /// Show the agent's settings for a session (model, effort, …), or change one.
    Config {
        session: String,
        /// The setting to change, e.g. `model`.
        config_id: Option<String>,
        /// Its new value.
        value: Option<String>,
    },
    /// Ask a side question (/btw) without interrupting the session.
    Btw {
        session: String,
        question: String,
        /// Continue this side conversation.
        #[arg(long)]
        side: Option<String>,
    },
}


pub async fn run_session(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    s: SessionCmd,
    json_out: bool,
) -> Result<()> {
    match s {
SessionCmd::List {
    workspace,
    watch,
    archived,
} => {
    let ws = match &workspace {
        Some(w) => Some(resolve_workspace(c, w).await?.workspace_id),
        None => None,
    };
    let list: Vec<Session> = c
        .call(
            m::SESSION_LIST,
            json!({"workspace_id": ws, "watch": watch, "archived": archived}),
        )
        .await?;
    let names: Vec<Workspace> = c
        .call(m::WORKSPACE_LIST, json!({}))
        .await
        .unwrap_or_default();
    if json_out {
        print_json(&serde_json::to_value(&list)?);
    } else {
        print_sessions(&list, &names);
    }
    if watch {
        while let Some(n) = notes.recv().await {
            if n.method == m::N_SESSION_CHANGED {
                if let Ok(s) = serde_json::from_value::<Session>(n.params.clone()) {
                    if json_out {
                        print_json(&n.params);
                    } else {
                        println!(
                            "{}  {:<9} {:<16} {}",
                            s.session_id,
                            s.agent,
                            s.state,
                            s.state_reason.unwrap_or_default()
                        );
                    }
                }
            }
        }
    }
}
SessionCmd::New { workspace, agent } => {
    let w = resolve_workspace(c, &workspace).await?;
    let (kind, profile) = resolve_agent(c, &agent).await?;
    let s = c
        .create_session_as(&w.workspace_id, kind, profile.as_deref())
        .await?;
    let s = wait_ready(c, notes, &s.session_id, json_out).await?;
    if json_out {
        print_json(&serde_json::to_value(&s)?);
    } else {
        println!("{}", s.session_id);
    }
}
SessionCmd::Show { session } => {
    c.subscribe(&session, 0).await?;
    let s = c.get_session(&session).await?;
    let mut r = Renderer::new(json_out);
    // Drain the replay up to the current last seq.
    while r.last_seq < s.last_seq {
        match tokio::time::timeout(Duration::from_secs(5), notes.recv()).await {
            Ok(Some(n)) => {
                r.note(&n);
            }
            _ => break,
        }
    }
}
SessionCmd::Prompt {
    session,
    text,
    wait,
    id,
} => {
    let before = c.get_session(&session).await?;
    if wait {
        c.subscribe(&session, before.last_seq).await?;
    }
    let id = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let r = c.prompt_with_id(&session, &id, &text).await?;
    if !r.accepted && !json_out {
        eprintln!("(prompt {id} was already sent; not sent again)");
    }
    if wait {
        let mut rd = Renderer::new(json_out);
        rd.skip_prompt_seq = Some(r.seq);
        follow_turn(notes, &mut rd, r.seq).await;
    } else if json_out {
        print_json(&serde_json::to_value(&r)?);
    }
}
SessionCmd::Attach { session, after } => {
    c.subscribe(&session, after).await?;
    let mut r = Renderer::new(json_out);
    while let Some(n) = notes.recv().await {
        r.note(&n);
    }
}
SessionCmd::Cancel { session } => {
    c.request(m::SESSION_CANCEL, json!({"session_id": session}))
        .await?;
}
SessionCmd::End { session } => {
    c.request(m::SESSION_END, json!({"session_id": session}))
        .await?;
}
SessionCmd::Archive { session } => {
    c.request(m::SESSION_ARCHIVE, json!({"session_id": session}))
        .await?;
}
SessionCmd::Unarchive { session } => {
    c.request(m::SESSION_UNARCHIVE, json!({"session_id": session}))
        .await?;
}
SessionCmd::Resume { session } => {
    c.request(m::SESSION_RESUME, json!({"session_id": session}))
        .await?;
}
SessionCmd::Handoff { session, agent } => {
    let (kind, profile) = resolve_agent(c, &agent).await?;
    let s: Session = c
        .call(
            m::SESSION_HANDOFF,
            serde_json::to_value(SessionHandoffParams { session_id: session, agent: kind, profile_id: profile })?,
        )
        .await?;
    let s = wait_ready(c, notes, &s.session_id, json_out).await?;
    if json_out {
        print_json(&serde_json::to_value(&s)?);
    } else {
        println!("{} now runs with {}", s.session_id, s.agent.display_name());
    }
}
SessionCmd::Fork {
    session,
    title,
    cursor,
    clean,
    checkpoint,
} => {
    let files = if checkpoint {
        ForkFilesMode::Checkpoint
    } else if clean {
        ForkFilesMode::LastCommit
    } else {
        ForkFilesMode::IncludeUncommitted
    };
    let s: Session = c
        .call(
            m::SESSION_FORK,
            json!({
                "session_id": session,
                "title": title,
                "cursor_id": cursor,
                "files": files,
            }),
        )
        .await?;
    if json_out {
        print_json(&serde_json::to_value(&s)?);
    } else {
        println!("{}", s.session_id);
        if let Some(wt) = &s.worktree {
            eprintln!("branch: {}", wt.branch);
        }
    }
}
SessionCmd::Config {
    session,
    config_id,
    value,
} => {
    let s = match (config_id, value) {
        (Some(id), Some(v)) => {
            c.call::<Session>(
                m::SESSION_SET_CONFIG,
                json!({"session_id": session, "config_id": id, "value": v}),
            )
            .await?
        }
        (None, None) => c.get_session(&session).await?,
        _ => anyhow::bail!("give both the setting and its new value, e.g. `session config {session} model <value>`"),
    };
    if json_out {
        print_json(&serde_json::to_value(&s.config_options)?);
    } else if s.config_options.is_empty() {
        println!("{} reports no settings for this session", s.agent.display_name());
    } else {
        for o in &s.config_options {
            println!("{} ({}):", o.name, o.id);
            for v in &o.options {
                let mark = if v.value == o.current_value { "*" } else { " " };
                println!("  {mark} {}  {}", v.value, v.name);
            }
        }
    }
}
SessionCmd::Btw {
    session,
    question,
    side,
} => {
    let before = c.get_session(&session).await?;
    c.subscribe(&session, before.last_seq).await?;
    let r: SessionSideAskResult = c
        .call(
            m::SESSION_SIDE_ASK,
            json!({"session_id": session, "side_id": side, "text": question}),
        )
        .await?;
    if !json_out {
        eprintln!("side conversation {} (continue it with --side {})", r.side_id, r.side_id);
    }
    while let Some(n) = notes.recv().await {
        let Some(e) = as_event(&n) else { continue };
        if e.payload["side_id"] != r.side_id.as_str() {
            continue;
        }
        if json_out {
            print_json(&serde_json::to_value(&e)?);
        }
        match e.kind {
            EventType::SideMessage if !json_out => {
                println!("{}", e.payload["text"].as_str().unwrap_or(""))
            }
            EventType::SideEnd => {
                if let Some(err) = e.payload["error"].as_str() {
                    anyhow::bail!("the side question failed: {err}");
                }
                break;
            }
            _ => {}
        }
    }
}
    }
    Ok(())
}

pub struct OneShotArgs {
    pub workspace: String,
    pub agent: String,
    pub prompt: String,
    pub end: bool,
    pub attach: Vec<PathBuf>,
}

pub async fn run_one_shot(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    args: OneShotArgs,
    json_out: bool,
) -> Result<()> {
    let OneShotArgs {
        workspace,
        agent,
        prompt,
        end,
        attach,
    } = args;
let mut ids = vec![];
for f in &attach {
    ids.push(c.upload_file(f).await?.attachment_id);
}
let w = resolve_workspace(c, &workspace).await?;
let (kind, profile) = resolve_agent(c, &agent).await?;
let s = c
    .create_session_as(&w.workspace_id, kind, profile.as_deref())
    .await?;
let s = wait_ready(c, notes, &s.session_id, json_out).await?;
if !json_out {
    eprintln!("session {}", s.session_id);
}
c.subscribe(&s.session_id, s.last_seq).await?;
let prompt_id = uuid::Uuid::new_v4().to_string();
let r = c
    .prompt_with_attachments(&s.session_id, &prompt_id, &prompt, &ids)
    .await?;
let mut rd = Renderer::new(json_out);
rd.skip_prompt_seq = Some(r.seq);
follow_turn(notes, &mut rd, r.seq).await;
if end {
    c.request(m::SESSION_END, json!({"session_id": s.session_id}))
        .await?;
}
    Ok(())
}

pub async fn run_chat(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    workspace: Option<String>,
    agent: Option<String>,
    session: Option<String>,
) -> Result<()> {
let sid = match session {
    Some(s) => s,
    None => {
        let w = resolve_workspace(
            c,
            workspace
                .as_deref()
                .ok_or_else(|| anyhow!("give a workspace and agent, or --session"))?,
        )
        .await?;
        // No agent given: the workspace's default, else Codex.
        let (kind, profile) = match agent.as_deref() {
            Some(a) => resolve_agent(c, a).await?,
            None => match w.default_agent {
                Some(k) => (k, w.default_profile_id.clone()),
                None => (AgentKind::Codex, None),
            },
        };
        let s = c
            .create_session_as(&w.workspace_id, kind, profile.as_deref())
            .await?;
        wait_ready(c, notes, &s.session_id, false)
            .await?
            .session_id
    }
};
let s = c.get_session(&sid).await?;
c.subscribe(&sid, 0).await?;
let mut rd = Renderer::new(false);
while rd.last_seq < s.last_seq {
    match tokio::time::timeout(Duration::from_secs(5), notes.recv()).await {
        Ok(Some(n)) => {
            rd.note(&n);
        }
        _ => break,
    }
}
eprintln!("session {sid} — type a prompt, /cancel, /end or /quit");
let (line_tx, mut line_rx) = mpsc::channel::<String>(16);
std::thread::spawn(move || {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines().map_while(Result::ok) {
        if line_tx.blocking_send(line).is_err() {
            break;
        }
    }
});
print!("> ");
let _ = std::io::stdout().flush();
loop {
    tokio::select! {
        line = line_rx.recv() => {
            let Some(line) = line else { break };
            let t = line.trim();
            match t {
                "" => {}
                "/quit" | "/exit" => break,
                "/cancel" => { let _ = c.request(m::SESSION_CANCEL, json!({"session_id": sid})).await; }
                "/end" => { let _ = c.request(m::SESSION_END, json!({"session_id": sid})).await; break; }
                _ => {
                    let r = c.prompt(&sid, t).await?;
                    rd.skip_prompt_seq = Some(r.seq);
                }
            }
        }
        n = notes.recv() => {
            let Some(n) = n else { break };
            let ended = rd.note(&n);
            if ended { print!("> "); let _ = std::io::stdout().flush(); }
        }
    }
}
    Ok(())
}

fn print_sessions(list: &[Session], ws: &[Workspace]) {
    if list.is_empty() {
        println!("No sessions.");
        return;
    }
    let mut by_ws: Vec<(&str, Vec<&Session>)> = vec![];
    for s in list {
        match by_ws.iter_mut().find(|(w, _)| *w == s.workspace_id) {
            Some((_, v)) => v.push(s),
            None => by_ws.push((&s.workspace_id, vec![s])),
        }
    }
    for (w, ss) in by_ws {
        let name = ws
            .iter()
            .find(|x| x.workspace_id == w)
            .map(|x| x.name.as_str())
            .unwrap_or(w);
        println!("{name}");
        for s in ss {
            println!(
                "  {}  {:<9} {:<16} {}  {}",
                s.session_id,
                s.agent.as_str(),
                s.state.as_str(),
                ago(s.updated_at),
                s.state_reason.clone().unwrap_or_default()
            );
        }
    }
}

