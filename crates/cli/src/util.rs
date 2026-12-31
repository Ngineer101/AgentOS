//! Shared CLI formatting, parsing, and lookup helpers.

use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

pub fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

pub async fn resolve_workspace(c: &Client, s: &str) -> Result<Workspace> {
    let list: Vec<Workspace> = c.call(m::WORKSPACE_LIST, json!({})).await?;
    // "quick": a quick task, in a fresh folder of its own.
    let s = if s == "quick" { QUICK_WORKSPACE_ID } else { s };
    if let Some(w) = list.iter().find(|w| w.workspace_id == s || w.name == s) {
        return Ok(w.clone());
    }
    let p = std::fs::canonicalize(s).map_err(|_| anyhow!("no workspace {s:?}"))?;
    let ps = p.display().to_string();
    if let Some(w) = list.into_iter().find(|w| w.path == ps) {
        return Ok(w);
    }
    bail!(
        "{} is not a workspace; add it with: agenthost workspace add {}",
        ps,
        ps
    )
}

pub fn parse_agent(s: &str) -> Result<AgentKind> {
    AgentKind::parse(s).ok_or_else(|| {
        anyhow!("unknown agent {s:?}; use codex, claude, opencode, cursor or antigravity")
    })
}

/// `claude` (the default login), `claude:work` (a profile by name) or a
/// profile id, as the agent and the profile id to start a session with.
pub async fn resolve_agent(c: &Client, s: &str) -> Result<(AgentKind, Option<String>)> {
    let (kind, name) = match s.split_once(':') {
        Some((k, n)) => (Some(parse_agent(k)?), Some(n.trim())),
        None if s.starts_with("prof_") => (None, None),
        None => return Ok((parse_agent(s)?, None)),
    };
    let info: HostInfo = c.call(m::HOST_INFO, json!({})).await?;
    let found = info.agents.iter().find(|a| match (kind, name) {
        (Some(k), Some(n)) => {
            a.agent == k
                && a.profile_name
                    .as_deref()
                    .map(|p| p.eq_ignore_ascii_case(n))
                    .unwrap_or(n.eq_ignore_ascii_case("default"))
        }
        _ => a.profile_id.as_deref() == Some(s),
    });
    match found {
        Some(a) => Ok((a.agent, a.profile_id.clone())),
        None => {
            let names: Vec<String> = info
                .agents
                .iter()
                .filter(|a| kind.map(|k| a.agent == k).unwrap_or(true))
                .filter_map(|a| a.profile_name.as_ref().map(|n| format!("{}:{n}", a.agent)))
                .collect();
            bail!(
                "no agent profile {s:?}{}",
                if names.is_empty() {
                    "; add one with: agenthost agent add <agent> <name> --config-dir <folder>".to_string()
                } else {
                    format!("; profiles: {}", names.join(", "))
                }
            )
        }
    }
}

pub fn parse_presets(v: &[String]) -> Result<Vec<NetworkPreset>> {
    let mut out = vec![];
    for p in v {
        match p.trim() {
            "packages" => out.push(NetworkPreset::Packages),
            "web" => out.push(NetworkPreset::Web),
            "github" => out.push(NetworkPreset::Github),
            "agent-only" | "" => {}
            other => bail!("unknown profile {other:?}; use packages, github, web or agent-only"),
        }
    }
    Ok(out)
}

pub fn parse_policy(s: &str) -> Result<ToolPolicy> {
    Ok(match s {
        "auto" => ToolPolicy::Auto,
        "ask" => ToolPolicy::Ask,
        "disabled" | "off" => ToolPolicy::Disabled,
        _ => bail!("policy must be auto, ask or disabled"),
    })
}

pub fn when(ts: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    if ts <= now {
        return ago(ts);
    }
    let m = (ts - now + 59_999) / 60_000;
    match m {
        m if m < 60 => format!("in {m}m"),
        m if m < 1440 => format!("in {}h {}m", m / 60, m % 60),
        m => format!("in {}d {}h", m / 1440, (m % 1440) / 60),
    }
}


pub fn ago(ts: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let s = (now - ts) / 1000;
    match s {
        s if s < 60 => format!("{s}s ago"),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

pub fn print_workspace_added(w: &Workspace, json_out: bool) -> Result<()> {
    if json_out {
        print_json(&serde_json::to_value(w)?);
    } else {
        println!("{}  {}  {}", w.workspace_id, w.name, w.path);
    }
    Ok(())
}

/// One line per login; profiles show their name (use it as agent:name) and folder.
pub fn print_agents(agents: &[AgentStatus]) {
    for a in agents {
        let v = a.version.clone().unwrap_or_default();
        let name = match &a.profile_name {
            Some(n) => format!("{}:{n}", a.agent),
            None => a.agent.to_string(),
        };
        let state = if a.available {
            "ready".to_string()
        } else {
            format!(
                "{} — fix: {}",
                a.problem.clone().unwrap_or_default(),
                a.fix.clone().unwrap_or_default()
            )
        };
        println!("  {name:<18} {v:<10} {state}");
        if let Some(dir) = &a.config_dir {
            println!("  {:<18} {:<10} {dir}", "", "");
        }
    }
}

pub fn print_status(info: &HostInfo) {
    println!(
        "host {}  v{}  {}  (protocol {}, cli v{})",
        info.host_id,
        info.version,
        info.os,
        info.protocol_version,
        env!("AGENTHOST_BUILD_VERSION")
    );
    let sb = &info.sandbox;
    println!(
        "\nsandbox: {} {}",
        sb.backend,
        if sb.ok { "ok" } else { "NOT READY" }
    );
    for p in &sb.prerequisites {
        if !p.present {
            println!(
                "  missing {:<16} install: {}",
                p.name,
                p.install.clone().unwrap_or_default()
            );
        }
    }
    println!("\nagents:");
    print_agents(&info.agents);
    let r = &info.relay;
    println!(
        "\nrelay: {}",
        if !r.configured {
            "not configured".to_string()
        } else if r.connected {
            format!("connected ({})", r.url.clone().unwrap_or_default())
        } else {
            format!(
                "disconnected ({}) {}",
                r.url.clone().unwrap_or_default(),
                r.error.clone().unwrap_or_default()
            )
        }
    );
}


pub fn first_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let mut out = lines.iter().take(n).cloned().collect::<Vec<_>>().join("\n");
    if lines.len() > n {
        out.push_str(&format!(" … (+{} lines)", lines.len() - n));
    }
    out
}

pub fn truncate_str(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

