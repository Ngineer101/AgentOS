use crate::util::{
    parse_agent, parse_presets, print_agents, print_json, print_workspace_added, resolve_agent,
    resolve_workspace,
};
use agenthost_client::Client;
use agenthost_proto::jsonrpc::Notification;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, bail, Context, Result};
use clap::Subcommand;
use serde_json::json;
use std::path::PathBuf;
use tokio::sync::mpsc;

#[derive(Subcommand)]
pub enum ProjectCmd {
    /// The project folders, or the subfolders of one (or of a folder inside one).
    Ls { path: Option<String> },
    /// Make a folder inside a project folder a workspace.
    Use { path: String },
    /// Create a new folder in a project folder (or inside one) as a workspace.
    New { parent: String, name: String },
    /// Show or replace the project folders (desktop only; default ~/Code).
    Roots {
        /// Replace them (comma separated).
        #[arg(long, value_delimiter = ',')]
        set: Option<Vec<String>>,
    },
}

#[derive(Subcommand)]
pub enum AgentCmd {
    /// Every agent login: the default ones and the profiles.
    List,
    /// Add a profile: another login of an agent, kept in its own config
    /// folder (what CLAUDE_CONFIG_DIR, CODEX_HOME, or XDG_DATA_HOME for
    /// OpenCode point at). Use it as agent:name.
    Add {
        /// codex, claude, opencode or cursor.
        agent: String,
        /// A short name, e.g. work.
        name: String,
        /// The agent's config folder, e.g. ~/.claude-work.
        #[arg(long)]
        config_dir: String,
    },
    /// Remove a profile (agent:name or its id). Its folder is left as it is.
    Rm { profile: String },
}

#[derive(Subcommand)]
pub enum GatewayCmd {
    /// The gateways set up, with the last characters of each key.
    List,
    /// Set a gateway up, or replace its key. The key is read from stdin
    /// (paste it, then press Enter), so it stays out of your shell history.
    Set {
        /// vercel.
        kind: String,
    },
    /// Remove a gateway and its key.
    Rm { kind: String },
}

#[derive(Subcommand)]
pub enum VoiceCmd {
    /// Whether the speech model is installed.
    Status,
    /// Download and install the speech model, showing progress.
    Download,
    /// Transcribe a WAV recording.
    Transcribe {
        wav: PathBuf,
        /// Language hint, e.g. en (detected when absent).
        #[arg(long)]
        language: Option<String>,
    },
}


#[derive(Subcommand)]
pub enum WsCmd {
    List,
    /// Add a folder as a workspace.
    Add {
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// Network presets: packages, github, web (any public site) (comma separated).
        #[arg(long, value_delimiter = ',')]
        profile: Vec<String>,
        /// Extra allowed hosts: a name, or *.example.com for every subdomain.
        #[arg(long = "host")]
        hosts: Vec<String>,
    },
    /// Change a workspace.
    Set {
        workspace: String,
        #[arg(long)]
        name: Option<String>,
        /// Replace the network presets: packages, github, web ("agent-only" for none).
        #[arg(long, value_delimiter = ',')]
        profile: Option<Vec<String>>,
        /// Add one host to the custom profile: a name, or *.example.com for every subdomain.
        #[arg(long)]
        add_host: Option<String>,
        /// Replace the custom host list (names, or *.example.com for every subdomain).
        #[arg(long, value_delimiter = ',')]
        hosts: Option<Vec<String>>,
        /// Enabled connector ids (comma separated, "none" for none).
        #[arg(long, value_delimiter = ',')]
        connectors: Option<Vec<String>>,
        /// Whether sessions get the skills in the project's own folder: on or off.
        #[arg(long)]
        project_skills: Option<String>,
    },
    Rm {
        workspace: String,
    },
    /// Show or set the login new sessions here start with (agent or
    /// agent:profile; "none" clears it).
    Default {
        workspace: String,
        agent: Option<String>,
    },
}


pub async fn run_project(c: &Client, p: ProjectCmd, json_out: bool) -> Result<()> {
    match p {
ProjectCmd::Ls { path } => {
    let path = path.map(|p| {
        std::fs::canonicalize(&p)
            .map(|c| c.display().to_string())
            .unwrap_or(p)
    });
    let b: ProjectBrowse = c.call(m::PROJECT_BROWSE, json!({"path": path})).await?;
    if json_out {
        print_json(&serde_json::to_value(&b)?);
    } else {
        if b.path.is_none() {
            println!("project folders:");
        }
        for f in &b.folders {
            let mark = if f.workspace_id.is_some() { "  (workspace)" } else { "" };
            println!("  {}{mark}", if b.path.is_none() { &f.path } else { &f.name });
        }
        if b.path.is_some() && b.folders.is_empty() {
            println!("  (no folders)");
        }
    }
}
ProjectCmd::Use { path } => {
    let path = std::fs::canonicalize(&path)
        .map(|c| c.display().to_string())
        .unwrap_or(path);
    let w: Workspace = c.call(m::PROJECT_CREATE, json!({"path": path})).await?;
    print_workspace_added(&w, json_out)?;
}
ProjectCmd::New { parent, name } => {
    let parent = std::fs::canonicalize(&parent)
        .map(|c| c.display().to_string())
        .unwrap_or(parent);
    let w: Workspace = c
        .call(m::PROJECT_CREATE, json!({"parent": parent, "name": name}))
        .await?;
    print_workspace_added(&w, json_out)?;
}
ProjectCmd::Roots { set } => {
    let roots: Vec<String> = match set {
        Some(r) => c.call(m::PROJECT_SET_ROOTS, json!({"roots": r})).await?,
        None => {
            let b: ProjectBrowse = c.call(m::PROJECT_BROWSE, json!({})).await?;
            b.roots
        }
    };
    if json_out {
        print_json(&serde_json::to_value(&roots)?);
    } else {
        for r in roots {
            println!("{r}");
        }
    }
}
    }
    Ok(())
}

pub async fn run_gateway(c: &Client, g: GatewayCmd, json_out: bool) -> Result<()> {
let kind = |k: &str| {
    ModelGatewayKind::parse(k).ok_or_else(|| {
        let all: Vec<&str> = ModelGatewayKind::ALL.iter().map(|k| k.as_str()).collect();
        anyhow!("unknown gateway {k:?}; use {}", all.join(", "))
    })
};
match g {
    GatewayCmd::List => {
        let list: Vec<ModelGateway> = c.call(m::MODEL_GATEWAY_LIST, json!({})).await?;
        if json_out {
            print_json(&serde_json::to_value(&list)?);
        } else if list.is_empty() {
            println!("No model gateways. Set one up with: agenthost gateway set vercel");
        } else {
            for g in list {
                let agents: Vec<&str> = g.agents.iter().map(|a| a.display_name()).collect();
                println!("{} ({})  key {}  for {}", g.display_name, g.kind.as_str(), g.key_hint, agents.join(", "));
            }
        }
    }
    GatewayCmd::Set { kind: k } => {
        let k = kind(&k)?;
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            eprintln!("Paste your {} API key ({}), then press Enter:", k.display_name(), k.key_page());
        }
        let mut key = String::new();
        std::io::stdin().read_line(&mut key)?;
        let g: ModelGateway = c.call(m::MODEL_GATEWAY_SET, json!({"kind": k, "api_key": key.trim()})).await?;
        if json_out {
            print_json(&serde_json::to_value(&g)?);
        } else {
            let agents: Vec<&str> = g.agents.iter().map(|a| a.display_name()).collect();
            println!("Saved the {} key {}. New {} sessions get its models.", g.display_name, g.key_hint, agents.join(", "));
        }
    }
    GatewayCmd::Rm { kind: k } => {
        let k = kind(&k)?;
        let _: serde_json::Value = c.call(m::MODEL_GATEWAY_REMOVE, json!({"kind": k})).await?;
        if !json_out {
            println!("Removed {} and its key", k.display_name());
        }
    }
}
    Ok(())
}

pub async fn run_agent(c: &Client, a: AgentCmd, json_out: bool) -> Result<()> {
    match a {
AgentCmd::List => {
    let info: HostInfo = c.call(m::HOST_INFO, json!({})).await?;
    if json_out {
        print_json(&serde_json::to_value(&info.agents)?);
    } else {
        print_agents(&info.agents);
    }
}
AgentCmd::Add {
    agent,
    name,
    config_dir,
} => {
    let p = c.add_profile(parse_agent(&agent)?, &name, &config_dir).await?;
    if json_out {
        print_json(&serde_json::to_value(&p)?);
    } else {
        println!(
            "Added {} profile {} ({}, {}). Start it as {}:{}",
            p.agent.display_name(),
            p.name,
            p.config_dir,
            p.profile_id,
            p.agent,
            p.name.to_lowercase()
        );
    }
}
AgentCmd::Rm { profile } => {
    let id = if profile.starts_with("prof_") {
        profile.clone()
    } else {
        match resolve_agent(c, &profile).await? {
            (_, Some(id)) if id.starts_with("prof_") => id,
            _ => bail!("{profile:?} is a default login, not a profile"),
        }
    };
    c.remove_profile(&id).await?;
    if !json_out {
        println!("Removed {profile}");
    }
}
    }
    Ok(())
}

pub async fn run_workspace(c: &Client, w: WsCmd, json_out: bool) -> Result<()> {
    match w {
WsCmd::List => {
    let list: Vec<Workspace> = c.call(m::WORKSPACE_LIST, json!({})).await?;
    if json_out {
        print_json(&serde_json::to_value(&list)?);
    } else if list.is_empty() {
        println!("No workspaces. Add one with: agenthost workspace add <folder>");
    } else {
        for w in list {
            println!(
                "{}  {:<20} {:<6} {:<18} {}",
                w.workspace_id,
                w.name,
                format!("{:?}", w.kind).to_lowercase(),
                w.network.label(),
                w.path
            );
            if !w.connectors.is_empty() {
                println!("    connectors: {}", w.connectors.join(", "));
            }
        }
    }
}
WsCmd::Add {
    path,
    name,
    profile,
    hosts,
} => {
    let path =
        std::fs::canonicalize(&path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let network = NetworkProfile {
        presets: parse_presets(&profile)?,
        custom_hosts: hosts,
    };
    let w: Workspace = c
        .call(
            m::WORKSPACE_ADD,
            json!({"path": path, "name": name, "network": network}),
        )
        .await?;
    if json_out {
        print_json(&serde_json::to_value(&w)?);
    } else {
        println!(
            "Added {} ({}) as {}",
            w.path,
            w.network.label(),
            w.workspace_id
        );
    }
}
WsCmd::Set {
    workspace,
    name,
    profile,
    add_host,
    hosts,
    connectors,
    project_skills,
} => {
    let w = resolve_workspace(c, &workspace).await?;
    let mut params = json!({"workspace_id": w.workspace_id, "name": name, "add_custom_host": add_host});
    if profile.is_some() || hosts.is_some() {
        let presets = match profile {
            Some(p) => parse_presets(&p)?,
            None => w.network.presets.clone(),
        };
        params["network"] = serde_json::to_value(NetworkProfile {
            presets,
            custom_hosts: hosts.unwrap_or(w.network.custom_hosts.clone()),
        })?;
    }
    if let Some(cs) = connectors {
        let cs: Vec<String> = cs
            .into_iter()
            .filter(|c| c != "none" && !c.is_empty())
            .collect();
        params["connectors"] = json!(cs);
    }
    match project_skills.as_deref() {
        Some("on") => params["project_skills"] = json!(true),
        Some("off") => params["project_skills"] = json!(false),
        Some(other) => bail!("--project-skills takes on or off, not {other}"),
        None => {}
    }
    let w: Workspace = c.call(m::WORKSPACE_UPDATE, params).await?;
    if json_out {
        print_json(&serde_json::to_value(&w)?);
    } else {
        println!(
            "{}: network {} {:?}, connectors [{}], skills [{}], project skills {}",
            w.name,
            w.network.label(),
            w.network.custom_hosts,
            w.connectors.join(", "),
            w.skills.enabled.join(", "),
            if w.skills.project { "on" } else { "off" }
        );
    }
}
WsCmd::Default { workspace, agent } => {
    let w = resolve_workspace(c, &workspace).await?;
    let w = match agent.as_deref() {
        None => w,
        Some("none") => {
            c.call::<Workspace>(
                m::WORKSPACE_SET_DEFAULT_AGENT,
                json!({"workspace_id": w.workspace_id, "agent": null}),
            )
            .await?
        }
        Some(a) => {
            let (kind, profile) = resolve_agent(c, a).await?;
            c.call::<Workspace>(
                m::WORKSPACE_SET_DEFAULT_AGENT,
                json!({"workspace_id": w.workspace_id, "agent": kind, "profile_id": profile}),
            )
            .await?
        }
    };
    match w.default_agent {
        Some(a) => println!(
            "{}: {}{}",
            w.name,
            a,
            w.default_profile_id
                .map(|p| format!(" (profile {p})"))
                .unwrap_or_default()
        ),
        None => println!("{}: no default yet (the next session sets it)", w.name),
    }
}
WsCmd::Rm { workspace } => {
    let w = resolve_workspace(c, &workspace).await?;
    c.request(m::WORKSPACE_REMOVE, json!({"workspace_id": w.workspace_id}))
        .await?;
    println!("Removed {}", w.path);
}
    }
    Ok(())
}

pub async fn run_voice(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    v: VoiceCmd,
    json_out: bool,
) -> Result<()> {
    match v {
VoiceCmd::Status => {
    let st: VoiceStatus = c.call(m::VOICE_STATUS, json!({})).await?;
    if json_out {
        println!("{}", serde_json::to_string_pretty(&st)?);
    } else {
        print_voice(&st);
    }
}
VoiceCmd::Download => {
    let mut st: VoiceStatus = c.call(m::VOICE_DOWNLOAD, json!({})).await?;
    while st.progress.is_some() {
        if let Some(p) = &st.progress {
            eprint!(
                "\rdownloading {}: {} / {} MB   ",
                st.model,
                p.received / 1_000_000,
                p.total / 1_000_000
            );
        }
        match notes.recv().await {
            Some(n) if n.method == m::N_VOICE_CHANGED => {
                st = serde_json::from_value(n.params)?;
            }
            Some(_) => {}
            None => bail!("lost the host connection"),
        }
    }
    eprintln!();
    print_voice(&st);
    if !st.ready {
        bail!("the speech model is not installed");
    }
}
VoiceCmd::Transcribe { wav, language } => {
    let data = std::fs::read(&wav).with_context(|| format!("read {}", wav.display()))?;
    let text = c.transcribe_wav(&data, language.as_deref()).await?;
    if json_out {
        println!("{}", json!({"text": text}));
    } else {
        println!("{text}");
    }
}
    }
    Ok(())
}

fn print_voice(st: &VoiceStatus) {
    let state = if let Some(p) = &st.progress {
        format!("downloading ({} of {} MB)", p.received / 1_000_000, p.total / 1_000_000)
    } else if st.ready {
        "installed".to_string()
    } else {
        format!(
            "not installed ({} MB download): run `agenthost voice download`",
            st.download_bytes / 1_000_000
        )
    };
    println!("{}: {state}", st.model);
    if let Some(e) = &st.error {
        println!("  {e}");
    }
}
