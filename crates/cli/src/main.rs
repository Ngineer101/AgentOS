//! `agenthost`: the command-line client. Everything the desktop app can do
//! is possible here, using only the client protocol.

mod cmd;
mod render;
mod util;

use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use cmd::automations::AutoCmd;
use cmd::connectors::ConnCmd;
use cmd::devices::DeviceCmd;
use cmd::memory::MemoryCmd;
use cmd::notes::NoteCmd;
use cmd::push::PushCmd;
use cmd::relay::RelayCmd;
use cmd::screen::ScreenCmd;
use cmd::sessions::SessionCmd;
use cmd::skills::SkillCmd;
use cmd::workspaces::{AgentCmd, GatewayCmd, ProjectCmd, VoiceCmd, WsCmd};
use serde_json::{json, Value};
use std::path::PathBuf;
use util::{print_json, print_status};

#[derive(Parser)]
#[command(
    name = "agenthost",
    version = env!("AGENTHOST_BUILD_VERSION"),
    about = "Control AgentOS, a self-hosted agent host"
)]
struct Cli {
    /// Host socket (default: the per-user socket, or $AGENTHOST_SOCKET).
    #[arg(long, global = true, env = "AGENTHOST_SOCKET")]
    socket: Option<PathBuf>,
    /// Print raw JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    /// Act as a paired device: connect through the relay using this state
    /// file (created by `agenthost remote pair`) instead of the local socket.
    #[arg(long, global = true, env = "AGENTHOST_REMOTE")]
    remote: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Host status: sandbox health, agents, relay.
    Status,
    /// Check for or apply a signed release update on the host.
    Update {
        /// Only check and display version/update status without installing.
        #[arg(long)]
        check: bool,
    },
    /// Manage workspaces.
    #[command(subcommand, alias = "ws")]
    Workspace(WsCmd),
    /// Projects: new workspaces inside the project folders (as a phone can).
    #[command(subcommand)]
    Project(ProjectCmd),
    /// Agent logins: add a profile per subscription (its own config folder).
    #[command(subcommand)]
    Agent(AgentCmd),
    /// Model gateways (Vercel AI Gateway): open models for OpenCode, with a
    /// key only the host holds.
    #[command(subcommand)]
    Gateway(GatewayCmd),
    /// Manage sessions.
    #[command(subcommand, alias = "s")]
    Session(SessionCmd),
    /// Start a session, send one prompt, print the reply.
    Run {
        /// Workspace id or folder path.
        workspace: String,
        /// codex, claude, opencode, cursor, antigravity (or fake, if enabled);
        /// add :name for a profile, e.g. claude:work.
        agent: String,
        prompt: String,
        /// End the session afterwards.
        #[arg(long)]
        end: bool,
        /// Attach a file (repeatable).
        #[arg(long = "attach", short = 'a')]
        attach: Vec<PathBuf>,
    },
    /// Interactive chat in a new or existing session.
    Chat {
        /// Workspace id or folder path (for a new session).
        workspace: Option<String>,
        /// Agent, or agent:profile (default codex).
        agent: Option<String>,
        /// Continue this session instead.
        #[arg(long)]
        session: Option<String>,
    },
    /// List pending MCP approvals.
    Approvals,
    /// Approve a pending MCP call.
    Approve { approval_id: String },
    /// Deny a pending MCP call.
    Deny { approval_id: String },
    /// Manage MCP connectors.
    #[command(subcommand, alias = "conn")]
    Connector(ConnCmd),
    /// Skills: approve the ones you installed, and choose where each is on.
    #[command(subcommand)]
    Skill(SkillCmd),
    /// Paired devices.
    #[command(subcommand, alias = "dev")]
    Device(DeviceCmd),
    /// Remote-access relay: deploy on Cloudflare, set URL, or turn off.
    #[command(subcommand)]
    Relay(RelayCmd),
    /// Voice input: the local speech model.
    #[command(subcommand)]
    Voice(VoiceCmd),
    /// Screen sharing with paired phones (through screen-relay).
    #[command(subcommand)]
    Screen(ScreenCmd),
    /// Push notifications to paired iPhones (through Apple's APNs).
    #[command(subcommand)]
    Push(PushCmd),
    /// Automations: sessions that run on a schedule, from a webhook or by hand.
    #[command(subcommand, alias = "auto")]
    Automation(AutoCmd),
    /// Notes: ideas and todos kept with a workspace for later.
    #[command(subcommand)]
    Note(NoteCmd),
    /// Workspace memory: what every session in a workspace knows.
    #[command(subcommand, alias = "mem")]
    Memory(MemoryCmd),
    /// Send any protocol method.
    Raw {
        method: String,
        params: Option<String>,
    },
    /// Pair this CLI as a remote device (like a phone).
    #[command(subcommand)]
    Remote(RemoteCmd),
}


#[derive(Subcommand)]
enum RemoteCmd {
    /// Pair using the QR payload shown by `agenthost device pair`.
    Pair {
        qr: String,
        /// Where to keep this device's keys.
        #[arg(long)]
        state: PathBuf,
        #[arg(long, default_value = "AgentOS CLI")]
        name: String,
    },
}


fn socket_path(cli: &Cli) -> PathBuf {
    if let Some(s) = &cli.socket {
        return s.clone();
    }
    let uid = unsafe_getuid();
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_default();
        return PathBuf::from(format!(
            "{home}/Library/Application Support/agenthost/host.sock"
        ));
    }
    if let Ok(x) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(x).join("agenthost");
        if p.as_os_str().len() < 40 {
            return p.join("host.sock");
        }
    }
    PathBuf::from(format!("/tmp/agenthost-{uid}/host.sock"))
}

fn unsafe_getuid() -> u32 {
    // Avoid a libc dependency: read it from /proc or `id -u`.
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|u| u.parse().ok())
        })
        .or_else(|| {
            std::process::Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        })
        .unwrap_or(0)
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}


async fn run(cli: Cli) -> Result<()> {
    if let Cmd::Remote(RemoteCmd::Pair { qr, state, name }) = &cli.cmd {
        println!("Pairing with the host…");
        let st = agenthost_client::remote::pair(qr, name, |code| {
            println!("Confirmation code: {code}\nCheck that the host shows the same code, and confirm there.");
        })
        .await?;
        st.save(state)?;
        println!(
            "Paired as {} with {}. Use: agenthost --remote {} status",
            st.device_id,
            st.host_name,
            state.display()
        );
        return Ok(());
    }
    let (c, mut notes) = match &cli.remote {
        Some(state) => {
            let st = agenthost_client::remote::DeviceState::load(state)?;
            let (c, n, _closed) = agenthost_client::remote::connect(&st).await?;
            (c, n)
        }
        None => Client::connect(&socket_path(&cli)).await?,
    };
    let json_out = cli.json;
    let remote_state = cli.remote.clone();
    match cli.cmd {
        Cmd::Screen(cmd) => cmd::screen::run(&c, cmd, remote_state.as_deref(), json_out).await?,
        Cmd::Push(cmd) => cmd::push::run(&c, cmd, json_out).await?,
        Cmd::Automation(cmd) => cmd::automations::run(&c, cmd, json_out).await?,
        Cmd::Note(cmd) => cmd::notes::run(&c, cmd, json_out).await?,
        Cmd::Memory(cmd) => cmd::memory::run(&c, cmd, json_out).await?,
        Cmd::Status => {
            let info: HostInfo = c.call(m::HOST_INFO, json!({})).await?;
            if json_out {
                print_json(&serde_json::to_value(&info)?);
            } else {
                print_status(&info);
            }
        }
        Cmd::Update { check } => cmd::update::run(&c, &mut notes, check, json_out).await?,
        Cmd::Project(p) => cmd::workspaces::run_project(&c, p, json_out).await?,
        Cmd::Gateway(g) => cmd::workspaces::run_gateway(&c, g, json_out).await?,
        Cmd::Agent(a) => cmd::workspaces::run_agent(&c, a, json_out).await?,
        Cmd::Workspace(w) => cmd::workspaces::run_workspace(&c, w, json_out).await?,
        Cmd::Session(s) => cmd::sessions::run_session(&c, &mut notes, s, json_out).await?,
        Cmd::Run {
            workspace,
            agent,
            prompt,
            end,
            attach,
        } => {
            cmd::sessions::run_one_shot(
                &c,
                &mut notes,
                cmd::sessions::OneShotArgs {
                    workspace,
                    agent,
                    prompt,
                    end,
                    attach,
                },
                json_out,
            )
            .await?;
        }
        Cmd::Voice(v) => cmd::workspaces::run_voice(&c, &mut notes, v, json_out).await?,
        Cmd::Chat { workspace, agent, session } => {
            cmd::sessions::run_chat(&c, &mut notes, workspace, agent, session).await?;
        }
        Cmd::Approvals => {
            let list: Vec<PendingApproval> = c.call(m::APPROVAL_LIST, json!({})).await?;
            if json_out {
                print_json(&serde_json::to_value(&list)?);
            } else if list.is_empty() {
                println!("No pending approvals.");
            } else {
                for a in list {
                    println!(
                        "{}  {} / {}  session {}\n    {}",
                        a.approval_id, a.connector_name, a.tool, a.session_id, a.arguments
                    );
                }
            }
        }
        Cmd::Approve { approval_id } => {
            c.request(
                m::APPROVAL_RESPOND,
                json!({"approval_id": approval_id, "decision": "approve"}),
            )
            .await?;
            println!("Approved.");
        }
        Cmd::Deny { approval_id } => {
            c.request(
                m::APPROVAL_RESPOND,
                json!({"approval_id": approval_id, "decision": "deny"}),
            )
            .await?;
            println!("Denied.");
        }
        Cmd::Remote(_) => unreachable!(),
        Cmd::Connector(cc) => cmd::connectors::run(&c, cc, json_out).await?,
        Cmd::Skill(sc) => cmd::skills::run(&c, sc, json_out).await?,
        Cmd::Device(d) => cmd::devices::run(&c, &mut notes, d, json_out).await?,
        Cmd::Relay(r) => cmd::relay::run(&c, &mut notes, r, json_out).await?,
        Cmd::Raw { method, params } => {
            let p: Value = match params {
                Some(s) => serde_json::from_str(&s)?,
                None => json!({}),
            };
            let v = c.request(&method, p).await.map_err(|e| anyhow!(e))?;
            print_json(&v);
        }
    }
    Ok(())
}
