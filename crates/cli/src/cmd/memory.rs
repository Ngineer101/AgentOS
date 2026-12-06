use crate::util::{print_json, resolve_workspace};
use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, Result};
use clap::Subcommand;
use serde_json::{json, Value};

#[derive(Subcommand)]
pub enum MemoryCmd {
    /// A workspace's memories, newest first; with a query, the best matches.
    Ls {
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
        /// Words to look for.
        query: Option<String>,
        /// Also replaced and retired ones.
        #[arg(long)]
        all: bool,
    },
    /// Add a memory.
    Add {
        text: String,
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
        /// Why it holds.
        #[arg(long, default_value = "")]
        why: String,
        /// decision, convention, gotcha or fact.
        #[arg(long, default_value = "fact")]
        kind: String,
        /// Give it to every new session.
        #[arg(long)]
        pin: bool,
    },
    /// Mark a memory no longer true.
    Retire { id: String },
    /// Delete a memory (what it replaced is live again).
    Rm { id: String },
    /// Suggestions from ended sessions, waiting for you.
    Suggestions {
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
    },
    /// Accept a suggestion.
    Accept { id: String },
    /// Reject a suggestion.
    Reject { id: String },
}


pub async fn run(c: &Client, cmd: MemoryCmd, json_out: bool) -> Result<()> {
    let show = |m: &Memory| -> Result<()> {
        if json_out {
            print_json(&serde_json::to_value(m)?);
        } else {
            print_memory(m);
        }
        Ok(())
    };
    match cmd {
        MemoryCmd::Ls { workspace, query, all } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let list: Vec<Memory> =
                c.call(m::MEMORY_LIST, json!({"workspace_id": ws.workspace_id, "query": query, "include_old": all})).await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
                return Ok(());
            }
            if list.is_empty() {
                println!("No memories. Agents save them as they work, or add one with `agenthost memory add \"…\" -w <workspace>`.");
            }
            for m in &list {
                print_memory(m);
            }
        }
        MemoryCmd::Add { text, workspace, why, kind, pin } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let kind = MemoryKind::parse(&kind).ok_or_else(|| anyhow!("--kind is decision, convention, gotcha or fact"))?;
            show(
                &c.call(m::MEMORY_CREATE, json!({"workspace_id": ws.workspace_id, "text": text, "why": why, "kind": kind, "pinned": pin}))
                    .await?,
            )?
        }
        MemoryCmd::Retire { id } => show(&c.call(m::MEMORY_RETIRE, json!({"memory_id": id, "retired": true})).await?)?,
        MemoryCmd::Rm { id } => {
            let _: Value = c.call(m::MEMORY_DELETE, json!({"memory_id": id})).await?;
            if !json_out {
                println!("Deleted {id}");
            }
        }
        MemoryCmd::Suggestions { workspace } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let list: Vec<MemoryProposal> = c.call(m::MEMORY_PROPOSALS, json!({"workspace_id": ws.workspace_id})).await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
                return Ok(());
            }
            if list.is_empty() {
                println!("No suggestions waiting.");
            }
            for p in &list {
                let what = match (p.action, &p.target_memory_id) {
                    (ProposalAction::Add, _) => "add".to_string(),
                    (ProposalAction::Supersede, Some(t)) => format!("replace {t}"),
                    (ProposalAction::Retire, Some(t)) => format!("retire {t}"),
                    (a, _) => a.as_str().to_string(),
                };
                println!("  {}  ({what}, {})", p.text, p.proposal_id);
                if !p.why.is_empty() {
                    println!("      why: {}", p.why);
                }
                if let Some(t) = &p.session_title {
                    println!("      from: {t}");
                }
            }
        }
        MemoryCmd::Accept { id } => {
            let made: Option<Memory> = c.call(m::MEMORY_RESOLVE, json!({"proposal_id": id, "accept": true})).await?;
            match made {
                Some(m) => show(&m)?,
                None if !json_out => println!("Accepted {id}"),
                None => {}
            }
        }
        MemoryCmd::Reject { id } => {
            let _: Value = c.call(m::MEMORY_RESOLVE, json!({"proposal_id": id, "accept": false})).await?;
            if !json_out {
                println!("Rejected {id}");
            }
        }
    }
    Ok(())
}

/// "  [decision] text  (mem_…, pinned)" and why under it.
fn print_memory(m: &Memory) {
    let mut tags = vec![m.memory_id.clone()];
    if m.pinned {
        tags.push("pinned".into());
    }
    if m.superseded_by.is_some() {
        tags.push("replaced".into());
    } else if m.retired_at.is_some() {
        tags.push("retired".into());
    }
    println!("  [{}] {}  ({})", m.kind.as_str(), m.text, tags.join(", "));
    if !m.why.is_empty() {
        println!("      why: {}", m.why);
    }
}

