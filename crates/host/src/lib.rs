//! AgentOS daemon library.
//!
//! One daemon owns agents, sandboxes, credentials and data. Clients (desktop,
//! CLI, phone) speak one JSON-RPC protocol to it; see `agenthost-proto`.

pub mod acp;
pub mod agents;
pub mod api;
pub mod audit;
pub mod bus;
pub mod cgroups;
pub mod check;
pub mod config;
pub mod automations;
pub mod browser;
pub mod cron;
pub mod ctx;
pub mod files;
pub mod handoff;
pub mod host;
pub mod gitremote;
pub mod hostcmd;
pub mod installer;
pub mod login;
pub mod mcp;
pub mod memories;
pub mod memory_consolidate;
pub mod model_gateways;
pub mod mp4;
pub mod notes;
pub mod presence;
pub mod profiles;
pub mod prstate;
pub mod projects;
pub mod proxy;
pub mod push;
pub mod relay_dev;
pub mod remote;
pub mod sandbox;
pub mod screen;
pub mod secrets;
pub mod session;
pub mod skills;
pub mod stats;
pub mod store;
pub mod terminal;
pub mod title;
pub mod tools_manifest;
pub mod update;
pub mod uploads;
pub mod usage;
pub mod util;
pub mod voice;
mod voice_level;
pub mod worktree;
pub mod integrations;

pub use config::HostConfig;
pub use host::Host;

/// Build version stamped by `scripts/release.sh` (or `CARGO_PKG_VERSION` for dev builds).
pub const BUILD_VERSION: &str = env!("AGENTHOST_BUILD_VERSION");
/// True when built with `AGENTHOST_RELEASE_VERSION` set (published release artifact).
pub const IS_RELEASE: bool = matches!(env!("AGENTHOST_IS_RELEASE").as_bytes(), b"1");

use std::sync::Arc;

/// Start serving: resume live sessions and listen on the Unix socket.
pub async fn start(host: Arc<Host>) -> anyhow::Result<tokio::task::JoinHandle<()>> {
    let socket = host.ctx.cfg.socket_path.clone();
    api::ensure_no_other_host(&socket).await?;
    let gw = mcp::Gateway::start(host.ctx.clone(), host.secrets.clone(), &host.sessions, host.browsers.clone()).await?;
    gw.set_automations(host.automations.clone());
    let _ = host.ctx.gateway.set(gw.clone());
    let _ = host.connectors.set(Arc::new(gw));
    let remote = remote::Remote::new(&host)?;
    host.automations.set_relay_id(&remote.relay_id);
    host.automations.set_relay_url(remote.current_url());
    host.push.set_relay_key(remote.relay_key());
    let _ = host.devices.set(remote.clone());
    remote.spawn();
    host.push.spawn();
    host.automations.spawn();
    host.pr_states.spawn();
    host.updater.spawn(host.clone());
    let task = api::serve_unix(host.clone(), &socket).await?;
    let resumed = host.sessions.resume_all()?;
    tracing::info!(socket = %socket.display(), resumed, "host listening");
    Ok(task)
}
