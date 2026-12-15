use crate::util::print_json;
use agenthost_client::Client;
use agenthost_proto::jsonrpc::Notification;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, bail, Context, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio::sync::mpsc;

const DEFAULT_REPO: &str = "Ngineer101/AgentOS";

#[derive(Subcommand)]
pub enum RelayCmd {
    /// Show the current relay connection status.
    Status,
    /// Point the host at a relay URL (no restart needed).
    Set {
        /// Relay URL, e.g. wss://agenthost-relay.<subdomain>.workers.dev (https:// is accepted too).
        url: String,
    },
    /// Disconnect from the relay and turn remote access off.
    Off,
    /// Deploy the Cloudflare Worker relay to your own Cloudflare account and connect this host to it.
    Setup {
        /// Path to a local relay directory or pre-bundled agentos-relay-*.tar.gz archive.
        #[arg(long)]
        bundle: Option<PathBuf>,
        /// Release tag to download the pre-bundled relay from (default: latest release).
        #[arg(long)]
        version: Option<String>,
        /// GitHub repo to download the relay bundle from (default: Ngineer101/AgentOS).
        #[arg(long, env = "AGENTHOST_REPO")]
        repo: Option<String>,
        /// Do not offer to start device pairing right after connecting.
        #[arg(long)]
        no_pair: bool,
    },
}

pub async fn run(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    cmd: RelayCmd,
    json_out: bool,
) -> Result<()> {
    match cmd {
        RelayCmd::Status => {
            let info: HostInfo = c.call(m::HOST_INFO, json!({})).await?;
            if json_out {
                print_json(&serde_json::to_value(&info.relay)?);
            } else {
                print_relay_status(&info.relay);
            }
        }
        RelayCmd::Set { url } => {
            let st: RelayStatus = c
                .call(m::RELAY_SET, json!({"url": url}))
                .await
                .map_err(|e| anyhow!(e))?;
            let final_st = wait_for_connection(c, st).await;
            if json_out {
                print_json(&serde_json::to_value(&final_st)?);
            } else {
                print_relay_status(&final_st);
            }
        }
        RelayCmd::Off => {
            let st: RelayStatus = c
                .call(m::RELAY_SET, json!({"url": null}))
                .await
                .map_err(|e| anyhow!(e))?;
            if json_out {
                print_json(&serde_json::to_value(&st)?);
            } else {
                println!("Relay turned off. Remote access is disabled.");
            }
        }
        RelayCmd::Setup {
            bundle,
            version,
            repo,
            no_pair,
        } => {
            run_setup(c, notes, bundle, version, repo, no_pair, json_out).await?;
        }
    }
    Ok(())
}

fn print_relay_status(r: &RelayStatus) {
    if !r.configured {
        println!("Relay: off");
        println!("  Set one up with: agenthost relay setup");
        println!("  Or point at an existing relay: agenthost relay set wss://<your-relay>");
        return;
    }
    let state = if r.connected { "connected" } else { "connecting" };
    println!("Relay: {state}");
    if let Some(u) = &r.url {
        println!("  Address: {u}");
    }
    if let Some(e) = &r.error {
        println!("  Last error: {e}");
    }
}

async fn wait_for_connection(c: &Client, initial: RelayStatus) -> RelayStatus {
    if !initial.configured || initial.connected {
        return initial;
    }
    let mut latest = initial;
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Ok(info) = c.call::<HostInfo>(m::HOST_INFO, json!({})).await {
            latest = info.relay;
            if latest.connected || latest.error.is_some() {
                return latest;
            }
        }
    }
    latest
}

async fn run_setup(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    bundle: Option<PathBuf>,
    version: Option<String>,
    repo: Option<String>,
    no_pair: bool,
    json_out: bool,
) -> Result<()> {
    // Ensure Node / npx is available before downloading anything.
    ensure_command("npx", "Node.js 22+ is required to deploy the Cloudflare Worker relay")?;

    let tmp_dir = tempfile::tempdir().context("create temporary directory")?;
    let (relay_dir, prebuilt) = resolve_relay_dir(
        tmp_dir.path(),
        bundle.as_deref(),
        version.as_deref(),
        repo.as_deref().unwrap_or(DEFAULT_REPO),
    )?;

    // Check Cloudflare auth: API token skips login; otherwise use Wrangler's OAuth device flow
    // which works identically on headless SSH servers and desktop terminals.
    if std::env::var("CLOUDFLARE_API_TOKEN")
        .ok()
        .is_none_or(|v| v.trim().is_empty())
    {
        let logged_in = Command::new("npx")
            .args(["-y", "wrangler@4", "whoami"])
            .current_dir(&relay_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !logged_in {
            println!("==> Signing in to Cloudflare (Workers Free plan is enough)");
            println!("    Open the link below on any device (laptop or phone) to approve:");
            let status = Command::new("npx")
                .args(["-y", "wrangler@4", "login", "--device", "--browser=false"])
                .current_dir(&relay_dir)
                .status()
                .context("run wrangler login")?;
            if !status.success() {
                bail!("Cloudflare sign-in did not complete");
            }
        }
    }

    println!("==> Deploying AgentOS relay to your Cloudflare account");
    let output_file = tmp_dir.path().join("wrangler-output.ndjson");
    let mut deploy_cmd = Command::new("npx");
    deploy_cmd.args(["-y", "wrangler@4", "deploy"]);
    if prebuilt {
        deploy_cmd.arg("--no-bundle");
    }
    let status = deploy_cmd
        .current_dir(&relay_dir)
        .env("WRANGLER_OUTPUT_FILE_PATH", &output_file)
        .status()
        .context("run wrangler deploy")?;
    if !status.success() {
        bail!("wrangler deploy failed");
    }

    let raw_output = std::fs::read_to_string(&output_file).unwrap_or_default();
    let deployed_url = match extract_wrangler_url(&raw_output) {
        Some(u) => u,
        None => {
            // Fallback: let the user paste the URL Wrangler just printed.
            print!("Could not detect the deployed URL automatically. Paste the *.workers.dev URL: ");
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let trimmed = line.trim().to_string();
            if trimmed.is_empty() {
                bail!("no relay URL provided");
            }
            trimmed
        }
    };
    let wss_url = to_wss_url(&deployed_url);
    println!("==> Configuring host to use {wss_url}");
    let st: RelayStatus = c
        .call(m::RELAY_SET, json!({"url": wss_url}))
        .await
        .map_err(|e| anyhow!(e))?;
    let final_st = wait_for_connection(c, st).await;
    if json_out {
        print_json(&serde_json::to_value(&final_st)?);
        return Ok(());
    }
    print_relay_status(&final_st);
    if !final_st.connected {
        println!("The host will keep retrying in the background. Once connected, run: agenthost device pair");
        return Ok(());
    }
    if !no_pair {
        println!();
        println!("==> Ready to pair a device (laptop desktop app or iPhone)");
        crate::cmd::devices::run(c, notes, crate::cmd::devices::DeviceCmd::Pair, false).await?;
    }
    Ok(())
}

fn ensure_command(name: &str, hint: &str) -> Result<()> {
    let ok = Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        bail!("{name} not found on PATH ({hint})");
    }
    Ok(())
}

/// Locate or download the relay bundle to deploy. Returns `(dir, is_prebuilt_js)`.
fn resolve_relay_dir(
    tmp: &Path,
    bundle: Option<&Path>,
    version: Option<&str>,
    repo: &str,
) -> Result<(PathBuf, bool)> {
    if let Some(p) = bundle {
        if p.is_dir() {
            let prebuilt = p.join("index.js").is_file() && !p.join("src/index.ts").is_file();
            return Ok((p.to_path_buf(), prebuilt));
        }
        if p.is_file() {
            let dir = tmp.join("relay");
            std::fs::create_dir_all(&dir)?;
            extract_tar_gz(p, &dir)?;
            let prebuilt = dir.join("index.js").is_file() && !dir.join("src/index.ts").is_file();
            return Ok((dir, prebuilt));
        }
        bail!("--bundle path does not exist: {}", p.display());
    }

    // If run inside a local repo checkout, deploy ./relay directly.
    if version.is_none() {
        let local = Path::new("relay");
        if local.join("wrangler.toml").is_file() && local.join("src/index.ts").is_file() {
            return Ok((local.to_path_buf(), false));
        }
    }

    // Otherwise download the pre-bundled relay tarball from GitHub Releases.
    ensure_command("curl", "curl is required to download the relay bundle")?;
    ensure_command("tar", "tar is required to extract the relay bundle")?;
    let url = match version {
        Some(tag) => {
            let tag = if tag.starts_with('v') {
                tag.to_string()
            } else {
                format!("v{tag}")
            };
            format!("https://github.com/{repo}/releases/download/{tag}/agentos-relay-{tag}.tar.gz")
        }
        None => format!("https://github.com/{repo}/releases/latest/download/agentos-relay.tar.gz"),
    };
    let archive = tmp.join("agentos-relay.tar.gz");
    println!("==> Downloading relay bundle from {url}");
    let status = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&archive)
        .arg(&url)
        .status()
        .context("download relay bundle with curl")?;
    if !status.success() {
        bail!(
            "failed to download relay bundle from {url}\n\
             (If you have a local repo checkout, run from its root or pass --bundle ./relay)"
        );
    }
    let dir = tmp.join("relay");
    std::fs::create_dir_all(&dir)?;
    extract_tar_gz(&archive, &dir)?;
    let prebuilt = dir.join("index.js").is_file() && !dir.join("src/index.ts").is_file();
    Ok((dir, prebuilt))
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<()> {
    let status = Command::new("tar")
        .args(["-xzf"])
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .status()
        .context("extract relay archive")?;
    if !status.success() {
        bail!("failed to extract {}", archive.display());
    }
    Ok(())
}

/// Convert `https://...` / `http://...` to `wss://...` / `ws://...`.
pub fn to_wss_url(raw: &str) -> String {
    let t = raw.trim().trim_end_matches('/');
    if let Some(rest) = t.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = t.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        t.to_string()
    }
}

/// Extract the deployed `https://...` URL from Wrangler's NDJSON output file
/// (`WRANGLER_OUTPUT_FILE_PATH`).
pub fn extract_wrangler_url(ndjson: &str) -> Option<String> {
    let mut fallback: Option<String> = None;
    for line in ndjson.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) == Some("deploy") {
            if let Some(targets) = v.get("targets").and_then(Value::as_array) {
                for t in targets.iter().filter_map(Value::as_str) {
                    if t.starts_with("https://") || t.starts_with("http://") {
                        return Some(t.to_string());
                    }
                    if t.contains(".workers.dev") {
                        return Some(format!("https://{t}"));
                    }
                }
            }
        }
        if fallback.is_none() {
            fallback = find_workers_url(&v);
        }
    }
    fallback
}

fn find_workers_url(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            if (s.starts_with("https://") || s.starts_with("http://"))
                && s.contains(".workers.dev")
            {
                Some(s.clone())
            } else {
                None
            }
        }
        Value::Array(arr) => arr.iter().find_map(find_workers_url),
        Value::Object(map) => map.values().find_map(find_workers_url),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_wss_url_converts_http_schemes() {
        assert_eq!(
            to_wss_url("https://agenthost-relay.alice.workers.dev/"),
            "wss://agenthost-relay.alice.workers.dev"
        );
        assert_eq!(
            to_wss_url("http://127.0.0.1:8787/"),
            "ws://127.0.0.1:8787"
        );
        assert_eq!(
            to_wss_url("wss://relay.example.com"),
            "wss://relay.example.com"
        );
    }

    #[test]
    fn extract_wrangler_url_parses_deploy_event() {
        let ndjson = r#"
{"version":1,"type":"wrangler-session","timestamp":"2026-12-15T00:00:00Z"}
{"version":1,"type":"deploy","worker_name":"agenthost-relay","targets":["https://agenthost-relay.alice.workers.dev"]}
"#;
        assert_eq!(
            extract_wrangler_url(ndjson).as_deref(),
            Some("https://agenthost-relay.alice.workers.dev")
        );
    }

    #[test]
    fn extract_wrangler_url_handles_bare_workers_dev_target() {
        let ndjson = r#"{"version":1,"type":"deploy","targets":["agenthost-relay.bob.workers.dev"]}"#;
        assert_eq!(
            extract_wrangler_url(ndjson).as_deref(),
            Some("https://agenthost-relay.bob.workers.dev")
        );
    }
}
