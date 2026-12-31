use crate::util::{print_json, resolve_workspace};
use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{bail, Result};
use clap::Subcommand;
use serde_json::{json, Value};

#[derive(Subcommand)]
pub enum SkillCmd {
    /// The skills installed on this computer, and (with a workspace) the
    /// project's own.
    List {
        /// Workspace id, name or folder.
        workspace: Option<String>,
    },
    /// What approving a skill would hand to agents: its warnings, files and SKILL.md.
    Show { skill: String },
    /// Approve a skill as it is installed now. Shows it and asks, unless
    /// --hash names what you already looked at (from `skill show`).
    Approve {
        skill: String,
        #[arg(long)]
        hash: Option<String>,
        /// On in every workspace.
        #[arg(long)]
        everywhere: bool,
    },
    /// Turn an approved skill on: in a workspace, or with --everywhere in all.
    On {
        skill: String,
        workspace: Option<String>,
        #[arg(long)]
        everywhere: bool,
    },
    /// Turn an approved skill off: in a workspace, or with --everywhere
    /// stop it being on in all (workspaces that list it keep it).
    Off {
        skill: String,
        workspace: Option<String>,
        #[arg(long)]
        everywhere: bool,
    },
    /// Take a skill's approval back.
    Revoke { skill: String },
}


fn skill_state(s: &Skill) -> &'static str {
    match s.state {
        SkillState::New => "not approved",
        SkillState::Approved => "approved",
        SkillState::Changed => "changed",
        SkillState::Missing => "uninstalled",
    }
}

fn print_skill_contents(k: &SkillContents) {
    for w in &k.warnings {
        println!("! {w}");
    }
    println!("{} files:", k.files.len());
    for f in &k.files {
        println!("  {:>8}  {}{}", f.bytes, f.path, if f.script { "  (script)" } else { "" });
    }
    println!("--- SKILL.md ---\n{}\n--- end ---", k.text.trim_end());
}

async fn skill_switch(c: &Client, skill: String, workspace: Option<String>, everywhere: bool, on: bool, json_out: bool) -> Result<()> {
    let Some(workspace) = workspace else {
        if !everywhere {
            bail!("name a workspace, or pass --everywhere");
        }
        let s: Skill = c.call(m::SKILL_UPDATE, json!({"skill_id": skill, "everywhere": on})).await?;
        if json_out {
            print_json(&serde_json::to_value(&s)?);
        } else {
            println!("{}: {}", s.skill_id, if s.everywhere { "on in every workspace" } else { "on only in the workspaces that list it" });
        }
        return Ok(());
    };
    if everywhere {
        bail!("name a workspace or pass --everywhere, not both");
    }
    let w = resolve_workspace(c, &workspace).await?;
    let mut list = w.skills.enabled.clone();
    list.retain(|s| *s != skill);
    if on {
        list.push(skill);
    }
    let w: Workspace = c.call(m::WORKSPACE_UPDATE, json!({"workspace_id": w.workspace_id, "skills": list})).await?;
    if json_out {
        print_json(&serde_json::to_value(&w)?);
    } else {
        println!("{}: skills [{}]", w.name, w.skills.enabled.join(", "));
    }
    Ok(())
}

pub async fn run(c: &Client, cmd: SkillCmd, json_out: bool) -> Result<()> {
    match cmd {
        SkillCmd::List { workspace } => {
            let w = match workspace {
                Some(w) => Some(resolve_workspace(c, &w).await?),
                None => None,
            };
            let list: SkillList = c.call(m::SKILL_LIST, json!({"workspace_id": w.as_ref().map(|w| &w.workspace_id)})).await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
                return Ok(());
            }
            if list.skills.is_empty() {
                println!("No skills installed. `npx skills add <repository>` installs them in ~/.agents/skills.");
            }
            for s in &list.skills {
                let on = match &w {
                    _ if s.state == SkillState::New => "",
                    _ if s.everywhere => "  on everywhere",
                    Some(w) if w.skills.enabled.contains(&s.skill_id) => "  on here",
                    _ => "",
                };
                println!("{:<44} {:<13}{on}", s.skill_id, skill_state(s));
                if let Some(src) = &s.source {
                    println!("    from {src}");
                }
                if let Some(p) = &s.problem {
                    println!("    can't be used: {p}");
                }
                for warn in &s.warnings {
                    println!("    ! {warn}");
                }
            }
            if let Some(w) = &w {
                println!("\nThe project's own ({}):", if w.skills.project { "on" } else { "off" });
                if list.project.is_empty() {
                    println!("    none");
                }
                for s in &list.project {
                    println!("    {:<28} {}", s.name, s.path);
                    for warn in &s.warnings {
                        println!("        ! {warn}");
                    }
                }
            }
        }
        SkillCmd::Show { skill } => {
            let k: SkillContents = c.call(m::SKILL_READ, json!({"skill_id": skill})).await?;
            if json_out {
                print_json(&serde_json::to_value(&k)?);
            } else {
                print_skill_contents(&k);
                println!("Approve exactly this with: agenthost skill approve {} --hash {}", k.skill_id, k.hash);
            }
        }
        SkillCmd::Approve { skill, hash, everywhere } => {
            let hash = match hash {
                Some(h) => h,
                None => {
                    let k: SkillContents = c.call(m::SKILL_READ, json!({"skill_id": skill})).await?;
                    print_skill_contents(&k);
                    eprint!("Let agents use this skill? [y/N] ");
                    let mut s = String::new();
                    std::io::stdin().read_line(&mut s)?;
                    if !matches!(s.trim(), "y" | "Y" | "yes") {
                        bail!("not approved");
                    }
                    k.hash
                }
            };
            let mut params = json!({"skill_id": skill, "hash": hash});
            if everywhere {
                params["everywhere"] = json!(true);
            }
            let s: Skill = c.call(m::SKILL_APPROVE, params).await?;
            if json_out {
                print_json(&serde_json::to_value(&s)?);
            } else if s.everywhere {
                println!("Approved {}: on in every workspace, in sessions started from now.", s.skill_id);
            } else {
                println!("Approved {}: on in all workspaces, in sessions started from now (turn off per workspace with: agenthost skill off {} <workspace>).", s.skill_id, s.skill_id);
            }
        }
        SkillCmd::On { skill, workspace, everywhere } => skill_switch(c, skill, workspace, everywhere, true, json_out).await?,
        SkillCmd::Off { skill, workspace, everywhere } => skill_switch(c, skill, workspace, everywhere, false, json_out).await?,
        SkillCmd::Revoke { skill } => {
            let _: Value = c.call(m::SKILL_REVOKE, json!({"skill_id": skill})).await?;
            if !json_out {
                println!("{skill} is no longer approved.");
            }
        }
    }
    Ok(())
}

