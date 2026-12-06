use crate::util::{ago, print_json};
use agenthost_client::Client;
use agenthost_proto::jsonrpc::Notification;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, bail, Result};
use clap::Subcommand;
use serde_json::json;
use std::io::Write;
use tokio::sync::mpsc;

#[derive(Subcommand)]
pub enum DeviceCmd {
    List,
    /// Pair a phone: shows a QR code, then asks you to confirm the code.
    Pair,
    Rename {
        device: String,
        name: String,
    },
    Revoke {
        device: String,
    },
}


pub async fn run(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    cmd: DeviceCmd,
    json_out: bool,
) -> Result<()> {
    match cmd {
        DeviceCmd::List => {
            let list: Vec<Device> = c.call(m::DEVICE_LIST, json!({})).await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
            } else if list.is_empty() {
                println!("No paired devices. Pair one with: agenthost device pair");
            } else {
                for d in list {
                    let seen = d.last_seen_at.map(ago).unwrap_or_else(|| "never".into());
                    println!("{}  {:<24} last seen {}", d.device_id, d.name, seen);
                }
            }
        }
        DeviceCmd::Pair => {
            let r: PairStartResult = c.call(m::DEVICE_PAIR_START, json!({})).await?;
            if json_out {
                print_json(&serde_json::to_value(&r)?);
            } else {
                print_qr(&r.qr_payload);
                println!("Scan this with the app, or paste this into the desktop app:\n\n  {}\n", r.qr_payload);
                println!("It expires in 2 minutes.\n");
            }
            loop {
                let Some(n) = notes.recv().await else {
                    bail!("connection closed")
                };
                if n.method == m::N_PAIRING_PENDING {
                    let p: PairingPending = serde_json::from_value(n.params)?;
                    if p.pairing_id != r.pairing_id {
                        continue;
                    }
                    println!(
                        "Device \"{}\" wants to pair.\nCode on the phone should read:  {}\n",
                        p.device_name, p.short_code
                    );
                    print!("Does it match? [y/N] ");
                    std::io::stdout().flush()?;
                    let ans = tokio::task::spawn_blocking(|| {
                        let mut s = String::new();
                        std::io::stdin().read_line(&mut s).ok();
                        s
                    })
                    .await?;
                    let accept = matches!(ans.trim(), "y" | "Y" | "yes");
                    c.request(
                        m::DEVICE_PAIR_CONFIRM,
                        json!({"pairing_id": p.pairing_id, "accept": accept}),
                    )
                    .await
                    .map_err(|e| anyhow!(e))?;
                    if !accept {
                        println!("Refused.");
                        return Ok(());
                    }
                } else if n.method == m::N_PAIRING_DONE
                    && n.params["pairing_id"] == json!(r.pairing_id)
                {
                    if n.params["ok"] == json!(true) {
                        println!(
                            "Paired {} ({}).",
                            n.params["device_name"].as_str().unwrap_or("device"),
                            n.params["device_id"].as_str().unwrap_or("")
                        );
                    } else {
                        println!(
                            "Pairing ended: {}",
                            n.params["reason"].as_str().unwrap_or("refused")
                        );
                    }
                    return Ok(());
                }
            }
        }
        DeviceCmd::Rename { device, name } => {
            c.request(m::DEVICE_RENAME, json!({"device_id": device, "name": name}))
                .await
                .map_err(|e| anyhow!(e))?;
            println!("Renamed.");
        }
        DeviceCmd::Revoke { device } => {
            c.request(m::DEVICE_REVOKE, json!({"device_id": device}))
                .await
                .map_err(|e| anyhow!(e))?;
            println!("Revoked {device}. It has been disconnected and cannot reconnect.");
        }
    }
    Ok(())
}

fn print_qr(payload: &str) {
    match qrcode::QrCode::new(payload.as_bytes()) {
        Ok(code) => {
            let s = code
                .render::<qrcode::render::unicode::Dense1x2>()
                .quiet_zone(true)
                .build();
            println!("{s}");
        }
        Err(_) => println!("{payload}"),
    }
}

