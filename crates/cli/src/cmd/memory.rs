use crate::util::{print_json, resolve_workspace};
use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, Result};
use clap::Subcommand;
use serde_json::json;

#[derive(Subcommand)]
pub enum MemoryCmd {
    /// A workspace's memory notebook (Brief + Topic Pages); with a query, matching pages.
    Ls {
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
        /// Words to look for.
        query: Option<String>,
    },
    /// Show the full Markdown of one page (`brief` or a topic slug).
    Read {
        slug: String,
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
    },
    /// Create or update the brief or a topic page.
    Save {
        slug: String,
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
        /// Human-readable page title (defaults to `Brief` for `brief`).
        #[arg(long, default_value = "")]
        title: String,
        /// One-line summary shown in the Topic Index.
        #[arg(long, default_value = "")]
        summary: String,
        /// Markdown body.
        #[arg(long)]
        body: String,
    },
    /// Delete a page.
    Rm {
        slug: String,
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
    },
    /// Changelog of memory revisions for a workspace.
    History {
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Revert a memory revision.
    Revert { revision_id: String },
    /// Trigger memory consolidation now.
    Consolidate {
        /// Workspace id, name or folder.
        #[arg(long, short)]
        workspace: String,
    },
}

pub async fn run(c: &Client, cmd: MemoryCmd, json_out: bool) -> Result<()> {
    match cmd {
        MemoryCmd::Ls { workspace, query } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let res: MemoryPagesResult =
                c.call(m::MEMORY_PAGES, json!({"workspace_id": ws.workspace_id, "query": query})).await?;
            if json_out {
                print_json(&serde_json::to_value(&res)?);
                return Ok(());
            }
            if res.brief.is_none() && res.topics.is_empty() {
                println!(
                    "No memory pages yet ({} pending session{}). Run `agenthost memory save brief -w <workspace> --body \"…\"` or `agenthost memory consolidate -w <workspace>`.",
                    res.pending_sessions,
                    if res.pending_sessions == 1 { "" } else { "s" }
                );
                return Ok(());
            }
            if let Some(b) = &res.brief {
                println!("Brief (v{}):", b.version);
                for line in b.body.lines() {
                    println!("  {line}");
                }
            }
            if !res.topics.is_empty() {
                println!("Topics:");
                for t in &res.topics {
                    println!("  {}  {} (v{}) — {}", t.slug, t.title, t.version, t.summary);
                }
            }
            if res.consolidating {
                println!("Status: consolidating…");
            } else if res.pending_sessions > 0 {
                println!(
                    "Pending sessions since last consolidation: {}",
                    res.pending_sessions
                );
            }
        }
        MemoryCmd::Read { slug, workspace } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let res: MemoryPagesResult = c.call(m::MEMORY_PAGES, json!({"workspace_id": ws.workspace_id})).await?;
            let page = res
                .brief
                .into_iter()
                .chain(res.topics)
                .find(|p| p.slug == slug)
                .ok_or_else(|| anyhow!("no memory page `{slug}`"))?;
            if json_out {
                print_json(&serde_json::to_value(&page)?);
            } else {
                println!("# {} (`{}`, v{})", page.title, page.slug, page.version);
                if !page.summary.is_empty() {
                    println!("{}\n", page.summary);
                }
                println!("{}", page.body);
            }
        }
        MemoryCmd::Save { slug, workspace, title, summary, body } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let saved: MemoryPageSaveResult = c
                .call(
                    m::MEMORY_PAGE_SAVE,
                    json!({"workspace_id": ws.workspace_id, "slug": slug, "title": title, "summary": summary, "body": body}),
                )
                .await?;
            if json_out {
                print_json(&serde_json::to_value(&saved)?);
            } else {
                println!(
                    "Saved {} (v{}, revision {})",
                    saved.page.slug, saved.page.version, saved.revision.revision_id
                );
            }
        }
        MemoryCmd::Rm { slug, workspace } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let rev: MemoryRevision = c
                .call(m::MEMORY_PAGE_DELETE, json!({"workspace_id": ws.workspace_id, "slug": slug}))
                .await?;
            if json_out {
                print_json(&serde_json::to_value(&rev)?);
            } else {
                println!("Deleted `{slug}` (revision {})", rev.revision_id);
            }
        }
        MemoryCmd::History { workspace, limit } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let list: Vec<MemoryRevision> = c
                .call(m::MEMORY_REVISIONS, json!({"workspace_id": ws.workspace_id, "limit": limit}))
                .await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
                return Ok(());
            }
            if list.is_empty() {
                println!("No memory revisions yet.");
            }
            for r in &list {
                let reverted = if r.reverted_by.is_some() { " [reverted]" } else { "" };
                println!("  {}  [{}] {}{}", r.revision_id, r.actor.as_str(), r.summary, reverted);
            }
        }
        MemoryCmd::Revert { revision_id } => {
            let rev: MemoryRevision = c.call(m::MEMORY_REVERT, json!({"revision_id": revision_id})).await?;
            if json_out {
                print_json(&serde_json::to_value(&rev)?);
            } else {
                println!("Reverted {revision_id} -> {}", rev.revision_id);
            }
        }
        MemoryCmd::Consolidate { workspace } => {
            let ws = resolve_workspace(c, &workspace).await?;
            let res: MemoryConsolidateResult =
                c.call(m::MEMORY_CONSOLIDATE, json!({"workspace_id": ws.workspace_id})).await?;
            if json_out {
                print_json(&serde_json::to_value(&res)?);
            } else if res.started {
                println!("Consolidation started ({} pending session(s)).", res.pending_sessions);
            } else {
                println!("Consolidation not started (already running or nothing to consolidate).");
            }
        }
    }
    Ok(())
}
