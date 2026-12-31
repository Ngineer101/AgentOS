//! `agenthost update [--check]`: check for and apply signed host releases.

use crate::util::print_json;
use agenthost_client::Client;
use agenthost_proto::jsonrpc::Notification;
use agenthost_proto::methods as m;
use agenthost_proto::{HostUpdateStatus, UpdatePhase};
use anyhow::{bail, Result};
use serde_json::json;
use tokio::sync::mpsc;

pub async fn run(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    check_only: bool,
    json_out: bool,
) -> Result<()> {
    let st: HostUpdateStatus = c.call(m::HOST_UPDATE_CHECK, json!({})).await?;
    if check_only {
        if json_out {
            print_json(&serde_json::to_value(&st)?);
        } else {
            print_update_status(&st);
        }
        return Ok(());
    }

    if !st.update_available {
        if json_out {
            print_json(&serde_json::to_value(&st)?);
        } else {
            print_update_status(&st);
        }
        return Ok(());
    }

    if !st.can_update {
        bail!(
            "this host cannot self-update: {}",
            st.cannot_update_reason
                .as_deref()
                .unwrap_or("unsupported install")
        );
    }

    let target = st
        .latest_version
        .clone()
        .unwrap_or_else(|| "latest".to_string());
    if !json_out {
        println!(
            "Updating host from v{} to v{}…",
            st.current_version, target
        );
    }

    let mut cur: HostUpdateStatus = c.call(m::HOST_UPDATE_APPLY, json!({})).await?;
    if json_out {
        print_json(&serde_json::to_value(&cur)?);
        return Ok(());
    }

    let mut last_phase = cur.phase;
    loop {
        match cur.phase {
            UpdatePhase::Restarting => {
                println!("Installed v{target}. Host is restarting into the new version.");
                return Ok(());
            }
            UpdatePhase::Failed => {
                bail!(
                    "update failed: {}",
                    cur.error.as_deref().unwrap_or("unknown error")
                );
            }
            UpdatePhase::Idle if !cur.update_available => {
                println!("Host is already up to date (v{}).", cur.current_version);
                return Ok(());
            }
            _ => {}
        }

        match notes.recv().await {
            Some(n) if n.method == m::N_HOST_UPDATE_CHANGED => {
                if let Ok(next) = serde_json::from_value::<HostUpdateStatus>(n.params) {
                    if next.phase != last_phase {
                        match next.phase {
                            UpdatePhase::Downloading => println!("  downloading…"),
                            UpdatePhase::Verifying => println!("  verifying signature…"),
                            UpdatePhase::Installing => println!("  installing binaries…"),
                            _ => {}
                        }
                        last_phase = next.phase;
                    }
                    cur = next;
                }
            }
            Some(_) => {}
            None => {
                println!("Host disconnected to restart into v{target}.");
                return Ok(());
            }
        }
    }
}

fn print_update_status(st: &HostUpdateStatus) {
    println!("host:    v{}", st.current_version);
    println!("cli:     v{}", env!("AGENTHOST_BUILD_VERSION"));
    if let Some(rev) = st.tools_revision {
        println!("tools:   manifest rev {rev}");
    }
    if let Some(latest) = &st.latest_version {
        if st.update_available {
            println!("latest:  v{latest} (update available)");
            if let Some(url) = &st.release_url {
                println!("release: {url}");
            }
        } else {
            println!("latest:  v{latest} (up to date)");
        }
    } else if let Some(err) = &st.error {
        println!("check:   failed ({err})");
    } else {
        println!("latest:  unknown");
    }
    if !st.can_update {
        if let Some(reason) = &st.cannot_update_reason {
            println!("note:    self-update unavailable ({reason})");
        }
    }
}
