use crate::util::{parse_policy, print_json};
use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, bail, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Subcommand)]
pub enum ConnCmd {
    List,
    /// Add a remote MCP server (streamable HTTP).
    Add {
        url: String,
        #[arg(long)]
        name: Option<String>,
        /// none, bearer or oauth.
        #[arg(long)]
        auth: Option<String>,
        /// Bearer token (read from stdin if "-").
        #[arg(long)]
        token: Option<String>,
    },
    /// Change policy or settings.
    Set {
        connector: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        enabled: Option<bool>,
        /// auto, ask or disabled.
        #[arg(long)]
        write_policy: Option<String>,
        #[arg(long)]
        read_policy: Option<String>,
        /// Per-tool policy, tool=auto|ask|disabled|default (repeatable).
        #[arg(long = "tool")]
        tools: Vec<String>,
    },
    /// Sign in with OAuth.
    SignIn {
        connector: String,
    },
    /// Re-fetch the tool list.
    Refresh {
        connector: String,
    },
    Rm {
        connector: String,
    },
}


pub async fn run(c: &Client, cmd: ConnCmd, json_out: bool) -> Result<()> {
    match cmd {
        ConnCmd::List => {
            let list: Vec<Connector> = c.call(m::CONNECTOR_LIST, json!({})).await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
                return Ok(());
            }
            if list.is_empty() {
                println!("No connectors. Add one with: agenthost connector add <url>");
            }
            for k in list {
                println!(
                    "{}  {:<16} {:<14} {}  read:{:?} write:{:?}{}",
                    k.connector_id,
                    k.name,
                    k.status,
                    k.url,
                    k.read_policy,
                    k.write_policy,
                    if k.enabled { "" } else { "  (disabled)" }
                );
                if let Some(d) = k.status_detail {
                    println!("    {d}");
                }
                for t in k.tools {
                    println!(
                        "    {:<5} {:<9} {}",
                        format!("{:?}", t.kind).to_lowercase(),
                        format!("{:?}", t.policy).to_lowercase(),
                        t.name
                    );
                }
            }
        }
        ConnCmd::Add {
            url,
            name,
            auth,
            token,
        } => {
            let token = match token.as_deref() {
                Some("-") => {
                    let mut s = String::new();
                    std::io::stdin().read_line(&mut s)?;
                    Some(s.trim().to_string())
                }
                t => t.map(str::to_string),
            };
            let k: Connector = c
                .call(
                    m::CONNECTOR_ADD,
                    json!({"url": url, "name": name, "auth": auth, "token": token}),
                )
                .await?;
            if json_out {
                print_json(&serde_json::to_value(&k)?);
            } else {
                println!(
                    "Added {} as {} ({}, {} tools)",
                    k.url,
                    k.connector_id,
                    k.status,
                    k.tools.len()
                );
                if k.status == "needs_sign_in" {
                    sign_in(c, &k.connector_id).await?;
                }
                println!(
                    "Enable it for a workspace with: agenthost workspace set <workspace> --connectors {}",
                    k.connector_id
                );
            }
        }
        ConnCmd::Set {
            connector,
            name,
            enabled,
            write_policy,
            read_policy,
            tools,
        } => {
            let mut tp = serde_json::Map::new();
            for t in tools {
                let (n, p) = t
                    .split_once('=')
                    .ok_or_else(|| anyhow!("--tool takes name=policy"))?;
                tp.insert(
                    n.into(),
                    if p == "default" {
                        Value::Null
                    } else {
                        serde_json::to_value(parse_policy(p)?)?
                    },
                );
            }
            let params = json!({
                "connector_id": connector,
                "name": name,
                "enabled": enabled,
                "write_policy": write_policy.map(|p| parse_policy(&p)).transpose()?,
                "read_policy": read_policy.map(|p| parse_policy(&p)).transpose()?,
                "tool_policies": if tp.is_empty() { Value::Null } else { Value::Object(tp) },
            });
            let k: Connector = c.call(m::CONNECTOR_UPDATE, params).await?;
            if json_out {
                print_json(&serde_json::to_value(&k)?);
            } else {
                println!("Updated {}", k.name);
            }
        }
        ConnCmd::SignIn { connector } => sign_in(c, &connector).await?,
        ConnCmd::Refresh { connector } => {
            let k: Connector = c
                .call(m::CONNECTOR_REFRESH, json!({"connector_id": connector}))
                .await?;
            println!("{}: {} ({} tools)", k.name, k.status, k.tools.len());
        }
        ConnCmd::Rm { connector } => {
            c.request(m::CONNECTOR_REMOVE, json!({"connector_id": connector}))
                .await
                .map_err(|e| anyhow!(e))?;
            println!("Removed.");
        }
    }
    Ok(())
}

/// Open the connector's OAuth sign-in in the browser and wait for it to finish.
async fn sign_in(c: &Client, connector: &str) -> Result<()> {
    let r: ConnectorSignInResult = c
        .call(m::CONNECTOR_SIGN_IN, json!({"connector_id": connector}))
        .await?;
    let Some(u) = r.authorize_url else {
        println!("{}", r.status);
        return Ok(());
    };
    println!("Opening your browser to sign in. If it doesn't open, visit:\n\n  {u}\n");
    let _ = std::process::Command::new(if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    })
    .arg(&u)
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn();
    println!("Waiting for sign-in to finish…");
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let list: Vec<Connector> = c.call(m::CONNECTOR_LIST, json!({})).await?;
        if let Some(k) = list.iter().find(|k| k.connector_id == connector) {
            if k.status == "ok" {
                println!("Signed in to {}. {} tools.", k.name, k.tools.len());
                return Ok(());
            }
            if k.status == "error" {
                bail!(
                    "sign-in failed: {}",
                    k.status_detail.clone().unwrap_or_default()
                );
            }
        }
    }
    bail!("timed out waiting for sign-in")
}

