use crate::util::print_json;
use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{bail, Context, Result};
use clap::Subcommand;
use serde_json::json;
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum PushCmd {
    /// Whether the host has an APNs key, and which phones get notifications.
    Status,
    /// Give the host the APNs key of the Apple Developer account the iOS app
    /// is signed with (Certificates, Identifiers & Profiles → Keys). A phone
    /// can do this while pairing instead.
    Setup {
        /// The key file, AuthKey_<KEY ID>.p8.
        #[arg(long)]
        key: PathBuf,
        /// The key's id (read from the file name when left out).
        #[arg(long)]
        key_id: Option<String>,
        /// Your Apple team id (Apple Developer → Membership).
        #[arg(long)]
        team_id: String,
    },
    /// Send a test notification to every registered phone, or one.
    Test {
        #[arg(long)]
        device: Option<String>,
    },
    /// Forget the APNs key; phones stop getting notifications.
    RemoveKey,
}


fn key_id_from_file_name(path: &std::path::Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let id = stem.strip_prefix("AuthKey_")?;
    (id.len() == 10 && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| id.to_ascii_uppercase())
}

pub async fn run(c: &Client, cmd: PushCmd, json_out: bool) -> Result<()> {
    let st: PushStatus = match cmd {
        PushCmd::Status => c.call(m::PUSH_STATUS, json!({})).await?,
        PushCmd::Setup { key, key_id, team_id } => {
            let Some(key_id) = key_id.or_else(|| key_id_from_file_name(&key)) else {
                bail!("can't read the key id from the file name; add --key-id");
            };
            let pem = std::fs::read_to_string(&key)
                .with_context(|| format!("reading {}", key.display()))?;
            c.call(m::PUSH_SET_KEY, json!({"key_p8": pem, "key_id": key_id, "team_id": team_id}))
                .await?
        }
        PushCmd::Test { device } => {
            let r: PushTestResult = c.call(m::PUSH_TEST, json!({"device_id": device})).await?;
            if json_out {
                print_json(&serde_json::to_value(&r)?);
            } else {
                println!("Sent to {} phone{}.", r.sent, if r.sent == 1 { "" } else { "s" });
                for e in &r.errors {
                    println!("Not sent: {e}");
                }
            }
            return Ok(());
        }
        PushCmd::RemoveKey => c.call(m::PUSH_CLEAR_KEY, json!({})).await?,
    };
    if json_out {
        print_json(&serde_json::to_value(&st)?);
        return Ok(());
    }
    let direct = st.devices.iter().any(|d| d.gateway.is_none());
    match (&st.key_id, &st.team_id) {
        (Some(k), Some(t)) if st.configured => println!("APNs key: {k} (team {t})"),
        _ if !direct => println!("APNs key: none (not needed: a relay sends to Apple for every phone)"),
        _ => println!("APNs key: not set up (`agenthost push setup`); phones marked \"own key\" get nothing until it is"),
    }
    if let Some(d) = &st.this_device {
        println!("This device: {} ({})", d.name, d.environment.as_str());
    }
    if st.devices.is_empty() && st.this_device.is_none() {
        println!("No phone has turned notifications on.");
    }
    for d in &st.devices {
        let mut what = vec![];
        if d.prefs.approvals {
            what.push("approvals");
        }
        if d.prefs.turn_done {
            what.push("finished turns");
        }
        if d.prefs.failed {
            what.push("failures");
        }
        if d.prefs.automations {
            what.push("automations");
        }
        let what = if what.is_empty() { "nothing".to_string() } else { what.join(", ") };
        let via = match &d.gateway {
            Some(url) => format!("via {}", url.trim_start_matches("https://")),
            None => "own key".to_string(),
        };
        print!("{}  {}  {}  {}  {}", d.device_id, d.name, d.environment.as_str(), via, what);
        match &d.last_error {
            Some(e) => {
                let text = d.last_error_text.clone().unwrap_or_else(|| push_error_text(e, d.gateway.is_some()));
                println!("\n    last refused: {text}");
            }
            None => println!(),
        }
    }
    Ok(())
}

