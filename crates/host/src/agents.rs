//! Per-agent configuration. All agents are driven the same way (ACP over
//! stdio); what differs is here: where the binary is, what it may read,
//! write and reach, how to tell it is logged in, and how to fix it.

use crate::config::HostConfig;
use agenthost_proto::{AgentKind, AgentProfile, AgentStatus};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Pinned adapter versions the host installs into its own tools directory.
pub const CODEX_ACP_PACKAGE: &str = "@agentclientprotocol/codex-acp@2.18.0";
pub const CLAUDE_ACP_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp@0.120.1";
pub const SANDBOX_RUNTIME_PACKAGE: &str = "@anthropic-ai/sandbox-runtime@0.0.84";
/// `AgentStatus.problem` of an installed agent with no login (and nothing else wrong).
pub const NOT_LOGGED_IN: &str = "not logged in";
/// Oldest OpenCode with a working `opencode acp`.
pub const OPENCODE_MIN_MAJOR: u32 = 2;

#[derive(Debug, Clone)]
pub struct AgentSpec {
    pub kind: AgentKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Hosts the agent needs for a turn (its model provider).
    pub hosts: Vec<String>,
    /// The agent's own state paths: readable and writable inside its sandbox.
    pub state_paths: Vec<PathBuf>,
    /// Extra read-only paths (the adapter install, the CLI's install dir).
    pub read_paths: Vec<PathBuf>,
    /// Files whose presence means "logged in".
    pub credential_paths: Vec<PathBuf>,
    /// Command that logs the CLI in.
    pub login_fix: String,
    /// Command that installs the agent.
    pub install_fix: String,
    /// ACP session mode to switch to after `session/new` / `session/load`,
    /// when the agent offers it (turns the agent's own sandbox and prompts off).
    pub session_mode: Option<String>,
    /// `_meta` sent with `session/new` and `session/load`.
    pub session_meta: Option<serde_json::Value>,
    /// Extra paths this agent's own sandbox may not read (its personal config).
    pub deny_read: Vec<PathBuf>,
    /// Write a host-controlled config folder and point `XDG_CONFIG_HOME` at it.
    pub host_xdg_config: Option<(&'static str, &'static str)>,
    /// Write a host-controlled file (name, content) and point this env var at it.
    pub host_config_file: Option<(&'static str, &'static str, &'static str)>,
    /// Reach the gateway at the proxy's own address rather than through it
    /// (the agent's MCP client does not use HTTP_PROXY).
    pub direct_gateway: bool,
    /// ACP `authenticate` method to call after `initialize`, when the agent
    /// offers it (agents that refuse `session/new` until told which login to use).
    pub auth_method: Option<&'static str>,
    /// The profile this spec runs as (`None`: the agent's default login).
    pub profile: Option<AgentProfile>,
    /// Why this profile can't run here (set by [`spec_for`]).
    pub profile_problem: Option<String>,
    /// Other logins' folders (other profiles, of any agent), hidden from this
    /// session's sandbox. Filled in by the session from the host's profiles.
    pub other_logins: Vec<PathBuf>,
}

impl AgentSpec {
    /// Claude Code's config folder: the profile's, else `~/.claude`.
    pub fn claude_config_dir(&self, cfg: &HostConfig) -> PathBuf {
        match &self.profile {
            Some(p) if self.kind == AgentKind::Claude => PathBuf::from(&p.config_dir),
            _ => cfg.home_dir.join(".claude"),
        }
    }

    /// Codex's config folder: the profile's, else `~/.codex`.
    pub fn codex_home(&self, cfg: &HostConfig) -> PathBuf {
        match &self.profile {
            Some(p) if self.kind == AgentKind::Codex => PathBuf::from(&p.config_dir),
            _ => cfg.home_dir.join(".codex"),
        }
    }
}

/// Every real agent's credential and state paths, so each sandbox can deny
/// the other agents' credentials.
pub fn all_credential_paths(home: &Path) -> Vec<(AgentKind, PathBuf)> {
    vec![
        (AgentKind::Codex, home.join(".codex")),
        (AgentKind::Claude, home.join(".claude")),
        (AgentKind::Claude, home.join(".claude.json")),
        (AgentKind::Opencode, home.join(".local/share/opencode")),
        (AgentKind::Opencode, home.join(".config/opencode")),
        (AgentKind::Cursor, home.join(".config/cursor")),
        (AgentKind::Cursor, home.join(".cursor")),
        (AgentKind::Cursor, home.join(CURSOR_STATE)),
        (AgentKind::Antigravity, home.join(".gemini")),
    ]
}

/// Antigravity's own folders in `~/.gemini`: settings, logs and the login it
/// saves when the keyring is out of reach (`antigravity-cli`), and its
/// conversations (`antigravity`). The rest of `~/.gemini` is yours: plugins,
/// MCP servers, hooks, skills and rules in `config`, and Gemini CLI's files.
pub const ANTIGRAVITY_STATE: &[&str] = &[".gemini/antigravity-cli", ".gemini/antigravity"];

/// Your Antigravity customizations, hidden from its sessions: they would add
/// MCP servers that bypass the gateway, hooks and plugins.
pub const ANTIGRAVITY_PERSONAL: &[&str] = &[
    ".gemini/config",
    ".gemini/skills",
    ".gemini/extensions",
    ".gemini/commands",
];

/// Signs Antigravity in from a terminal. On Linux the session's sandbox can't
/// reach the keyring (D-Bus), so the login is made without it too, which
/// makes Antigravity keep it in its own folder, where the session can read it.
pub fn antigravity_login_fix(program: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("{program} acp --login")
    } else {
        format!("DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent {program} acp --login")
    }
}

/// Cursor's config and data folder inside AgentOS sessions (instead of
/// `~/.cursor`, which holds your personal MCP servers, hooks and plugins).
pub const CURSOR_STATE: &str = ".local/share/agenthost-cursor";

/// First program found: the override env var, then each name on PATH.
fn find_program(env: &str, names: &[&str]) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        return Some(PathBuf::from(p));
    }
    names
        .iter()
        .find_map(|n| find_in_path(n).into_iter().next())
}

/// The folder holding a binary, with symlinks resolved.
fn real_parent(program: &Path) -> Vec<PathBuf> {
    std::fs::canonicalize(program)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .into_iter()
        .collect()
}

fn find_in_path(name: &str) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join(name);
            if p.is_file() && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

static VERSION_CACHE: Mutex<Option<HashMap<PathBuf, Option<String>>>> = Mutex::new(None);

/// `<program> --version`, cached per path.
pub fn program_version(program: &Path) -> Option<String> {
    let mut cache = VERSION_CACHE.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if let Some(v) = map.get(program) {
        return v.clone();
    }
    let v = std::process::Command::new(program)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    map.insert(program.to_path_buf(), v.clone());
    v
}

fn major(version: &str) -> Option<u32> {
    version
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|s| {
            s.chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        })
        .and_then(|s| s.split('.').next())
        .and_then(|s| s.parse().ok())
}

/// Resolve the OpenCode binary: `AGENTHOST_OPENCODE_BIN`, else the first
/// `opencode` on PATH that is new enough to have `opencode acp`.
fn find_opencode() -> (Option<PathBuf>, Option<String>) {
    if let Some(p) = std::env::var_os("AGENTHOST_OPENCODE_BIN") {
        let p = PathBuf::from(p);
        let v = program_version(&p);
        return (Some(p), v);
    }
    let candidates = find_in_path("opencode");
    let mut first = None;
    for c in &candidates {
        let v = program_version(c);
        if first.is_none() {
            first = Some((c.clone(), v.clone()));
        }
        if v.as_deref()
            .and_then(major)
            .map(|m| m >= OPENCODE_MIN_MAJOR)
            .unwrap_or(false)
        {
            return (Some(c.clone()), v);
        }
    }
    match first {
        Some((p, v)) => (Some(p), v),
        None => (None, None),
    }
}

/// The directory holding a binary, with symlinks resolved, so the sandbox can read it.
fn install_root(program: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(real) = std::fs::canonicalize(program) {
        // e.g. .../lib/node_modules/pkg/bin/x -> allow the whole package tree.
        let mut p = real.as_path();
        for _ in 0..4 {
            if let Some(parent) = p.parent() {
                p = parent;
            }
        }
        v.push(p.to_path_buf());
    }
    v
}

/// App-server overrides for every Codex session: no notify command, and the
/// features that load your hooks, plugins, ChatGPT apps (connectors that
/// would bypass the gateway) or drive a browser or the desktop turned off.
pub const CODEX_OVERRIDES: &[&str] = &[
    "notify=[]",
    "features.hooks=false",
    "features.plugins=false",
    "features.remote_plugin=false",
    "features.plugin_sharing=false",
    "features.apps=false",
    "features.browser_use=false",
    "features.browser_use_external=false",
    "features.browser_use_full_cdp_access=false",
    "features.in_app_browser=false",
    "features.in_app_local_automation=false",
    "features.in_app_updates=false",
    "features.computer_use=false",
    "features.skill_mcp_dependency_install=false",
    "features.daemon_auto_start=false",
    "features.daemon_updates=false",
    "features.mcp_oauth_refresh_coordination=false",
    "features.external_agent_memory_import=false",
];

/// Names of MCP servers configured in a Codex config file.
fn codex_mcp_names(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![];
    };
    let Ok(v) = text.parse::<toml::Table>() else {
        return vec![];
    };
    v.get("mcp_servers")
        .and_then(|t| t.as_table())
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default()
}

/// Codex merges `-c` overrides into your config rather than replacing it, so
/// every MCP server you configured (globally or in the workspace) is turned
/// off by name. Only the names are read; nothing else from the file is used.
/// `skills_off` are the `SKILL.md` files of skills the session may not have
/// (see [`crate::skills`]).
pub fn codex_overrides(codex_home: &Path, workspace: &Path, skills_off: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = CODEX_OVERRIDES.iter().map(|s| s.to_string()).collect();
    let mut names = codex_mcp_names(&codex_home.join("config.toml"));
    names.extend(codex_mcp_names(&workspace.join(".codex/config.toml")));
    names.sort();
    names.dedup();
    for n in names {
        if n == "agenthost" {
            continue;
        }
        let key = if n
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            n
        } else {
            format!("\"{}\"", n.replace('"', ""))
        };
        out.push(format!("mcp_servers.{key}.enabled=false"));
    }
    if !skills_off.is_empty() {
        let entries: Vec<String> = skills_off
            .iter()
            .filter_map(|p| p.to_str())
            .map(|p| format!("{{path={},enabled=false}}", toml::Value::String(p.to_string())))
            .collect();
        out.push(format!("{CODEX_SKILLS_KEY}=[{}]", entries.join(",")));
    }
    out
}

/// Same as [`codex_overrides`], plus any extra `features.<ident>=false`
/// overrides persisted by a verified `tools.json` manifest in `tools_dir`.
pub fn codex_overrides_for_tools(
    tools_dir: &Path,
    codex_home: &Path,
    workspace: &Path,
    skills_off: &[PathBuf],
) -> Vec<String> {
    let mut out = codex_overrides(codex_home, workspace, skills_off);
    for extra in crate::tools_manifest::load_codex_extra_overrides(tools_dir) {
        if !out.contains(&extra) {
            out.push(extra);
        }
    }
    out
}

/// Codex's list of skills turned on or off one by one.
const CODEX_SKILLS_KEY: &str = "skills.config";

/// The same overrides as a codex-acp thread config map (dotted keys, TOML values parsed).
pub fn codex_thread_config(codex_home: &Path, workspace: &Path, skills_off: &[PathBuf]) -> serde_json::Value {
    codex_thread_config_from(&codex_overrides(codex_home, workspace, skills_off), skills_off)
}

/// Same as [`codex_thread_config`], including extra feature disables from a
/// verified `tools.json` manifest in `tools_dir`.
pub fn codex_thread_config_for_tools(
    tools_dir: &Path,
    codex_home: &Path,
    workspace: &Path,
    skills_off: &[PathBuf],
) -> serde_json::Value {
    codex_thread_config_from(
        &codex_overrides_for_tools(tools_dir, codex_home, workspace, skills_off),
        skills_off,
    )
}

fn codex_thread_config_from(overrides: &[String], skills_off: &[PathBuf]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for o in overrides {
        let Some((k, v)) = o.split_once('=') else {
            continue;
        };
        if k == CODEX_SKILLS_KEY {
            continue;
        }
        let value = match v {
            "true" => serde_json::Value::Bool(true),
            "false" => serde_json::Value::Bool(false),
            "[]" => serde_json::json!([]),
            "{}" => serde_json::json!({}),
            other => serde_json::Value::String(other.trim_matches('"').to_string()),
        };
        map.insert(k.replace('"', ""), value);
    }
    if !skills_off.is_empty() {
        let entries: Vec<serde_json::Value> = skills_off
            .iter()
            .filter_map(|p| p.to_str())
            .map(|p| serde_json::json!({"path": p, "enabled": false}))
            .collect();
        map.insert(CODEX_SKILLS_KEY.into(), serde_json::Value::Array(entries));
    }
    serde_json::Value::Object(map)
}

/// Write the per-session wrapper codex-acp runs as its Codex binary. It
/// lives next to the session's temp folder, where the sandbox can read but
/// not write it.
pub fn write_codex_wrapper(
    cfg: &HostConfig,
    codex_home: &Path,
    path: &Path,
    workspace: &Path,
    skills_off: &[PathBuf],
) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let codex_js = cfg
        .tools_dir
        .join("node_modules/@openai/codex/bin/codex.js");
    let node = find_in_path("node")
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("node"));
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let overrides: Vec<String> =
        codex_overrides_for_tools(&cfg.tools_dir, codex_home, workspace, skills_off)
            .iter()
            .map(|o| format!("-c {}", q(o)))
            .collect();
    let script = format!(
        "#!/bin/sh\n# Generated by AgentOS: runs the pinned Codex with host-controlled config.\nexec {} {} \"$@\" {}\n",
        q(&node.display().to_string()),
        q(&codex_js.display().to_string()),
        overrides.join(" ")
    );
    std::fs::write(path, &script)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

pub fn spec(kind: AgentKind, cfg: &HostConfig) -> AgentSpec {
    let home = &cfg.home_dir;
    let bin = cfg.tools_dir.join("node_modules/.bin");
    match kind {
        AgentKind::Codex => AgentSpec {
            kind,
            program: bin.join("codex-acp"),
            args: vec![],
            // Host-controlled configuration: codex-acp starts `codex app-server`
            // through CODEX_PATH; our wrapper adds overrides that drop your
            // personal MCP servers, hooks and notify commands.
            // CODEX_PATH is set per session (see `write_codex_wrapper`).
            env: vec![],
            hosts: vec!["chatgpt.com".into()],
            state_paths: vec![home.join(".codex")],
            read_paths: vec![cfg.tools_dir.clone()],
            credential_paths: vec![home.join(".codex/auth.json")],
            login_fix: "codex login".into(),
            install_fix: "agenthostd install-tools".into(),
            // Full access inside our sandbox, never ask: ours is the boundary.
            session_mode: Some("agent-full-access".into()),
            session_meta: None,
            deny_read: vec![],
            host_xdg_config: None,
            host_config_file: None,
            auth_method: None,
            direct_gateway: false,
            profile: None,
            profile_problem: None,
            other_logins: vec![],
        },
        AgentKind::Claude => AgentSpec {
            kind,
            program: bin.join("claude-agent-acp"),
            args: vec![],
            // Host-controlled configuration: no claude.ai connectors (they would
            // bypass the gateway), no marketplace installs, no updates or telemetry.
            env: vec![
                ("DISABLE_AUTOUPDATER".into(), "1".into()),
                (
                    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
                    "1".into(),
                ),
                ("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "false".into()),
                (
                    "CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL".into(),
                    "1".into(),
                ),
                ("DISABLE_TELEMETRY".into(), "1".into()),
                ("DISABLE_ERROR_REPORTING".into(), "1".into()),
            ],
            hosts: vec![
                "api.anthropic.com".into(),
                "console.anthropic.com".into(),
                "claude.ai".into(),
                "platform.claude.com".into(),
            ],
            state_paths: vec![home.join(".claude"), home.join(".claude.json")],
            read_paths: vec![cfg.tools_dir.clone()],
            credential_paths: if cfg!(target_os = "macos") {
                // On macOS the login lives in the Keychain; the state file is the best signal.
                vec![home.join(".claude.json")]
            } else {
                vec![home.join(".claude/.credentials.json")]
            },
            login_fix: "claude auth login".into(),
            install_fix: "agenthostd install-tools".into(),
            session_mode: None,
            // No user/project/local settings (so no personal hooks, plugins or
            // MCP servers), and only the MCP servers the host passes.
            session_meta: Some(serde_json::json!({
                "claudeCode": {"options": {"settingSources": [], "strictMcpConfig": true, "plugins": []}}
            })),
            deny_read: vec![],
            host_xdg_config: None,
            host_config_file: None,
            auth_method: None,
            direct_gateway: false,
            profile: None,
            profile_problem: None,
            other_logins: vec![],
        },
        AgentKind::Opencode => {
            let (program, _) = find_opencode();
            let program = program.unwrap_or_else(|| PathBuf::from("opencode"));
            let read_paths = install_root(&program);
            AgentSpec {
                kind,
                program,
                args: vec!["acp".into()],
                env: vec![
                    ("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into()),
                    ("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into()),
                    ("OPENCODE_DISABLE_CLAUDE_CODE".into(), "1".into()),
                ],
                hosts: vec!["opencode.ai".into(), "*.opencode.ai".into(), "models.dev".into()],
                // Login and history live in the data dir; your personal config
                // (plugins, MCP servers) in ~/.config/opencode is hidden and a
                // host-written config is used instead.
                state_paths: vec![
                    home.join(".local/share/opencode"),
                    home.join(".cache/opencode"),
                    home.join(".local/state/opencode"),
                ],
                read_paths,
                credential_paths: vec![home.join(".local/share/opencode/auth.json")],
                login_fix: "opencode auth login".into(),
                install_fix: "install OpenCode 2.3 or newer (https://opencode.ai) or set AGENTHOST_OPENCODE_BIN".into(),
                session_mode: None,
                session_meta: None,
                deny_read: vec![home.join(".config/opencode")],
                host_xdg_config: Some(("opencode/opencode.json", r#"{"$schema":"https://opencode.ai/config.json","autoupdate":false,"share":"disabled","mcp":{},"plugin":[]}"#)),
                host_config_file: None,
                auth_method: None,
                direct_gateway: false,
                profile: None,
                profile_problem: None,
                other_logins: vec![],
            }
        }
        AgentKind::Fake => {
            let program = cfg.fake_agent_path.clone().unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.join("agenthost-fake-agent")))
                    .unwrap_or_else(|| PathBuf::from("agenthost-fake-agent"))
            });
            let state = home.join(".fake-agent");
            AgentSpec {
                kind,
                read_paths: install_root(&program),
                program,
                args: vec![],
                env: vec![("FAKE_AGENT_HOME".into(), state.display().to_string())],
                hosts: vec![],
                state_paths: vec![state],
                credential_paths: vec![],
                login_fix: "fake-agent login".into(),
                install_fix: "cargo build -p agenthost-fake-agent".into(),
                session_mode: None,
                session_meta: None,
                deny_read: vec![],
                host_xdg_config: None,
                host_config_file: None,
                auth_method: None,
                direct_gateway: false,
                profile: None,
                profile_problem: None,
                other_logins: vec![],
            }
        }
        AgentKind::Cursor => {
            let program = find_program("AGENTHOST_CURSOR_BIN", &["cursor-agent", "agent"])
                .unwrap_or_else(|| PathBuf::from("cursor-agent"));
            let state = home.join(CURSOR_STATE);
            AgentSpec {
                kind,
                read_paths: real_parent(&program),
                program,
                // Cursor's own sandbox off: ours is the boundary (and nested
                // namespaces are not allowed inside it).
                args: vec!["--sandbox".into(), "disabled".into(), "acp".into()],
                // Login stays in ~/.config/cursor; config and data (chats,
                // MCP approvals) in a folder of our own.
                env: vec![
                    (
                        "CURSOR_CONFIG_DIR".into(),
                        state.join("config").display().to_string(),
                    ),
                    (
                        "CURSOR_DATA_DIR".into(),
                        state.join("data").display().to_string(),
                    ),
                ],
                hosts: vec![
                    "cursor.sh".into(),
                    "*.cursor.sh".into(),
                    "cursor.com".into(),
                    "*.cursor.com".into(),
                ],
                state_paths: vec![home.join(".config/cursor"), state],
                credential_paths: vec![home.join(".config/cursor/auth.json")],
                login_fix: "cursor-agent login".into(),
                install_fix:
                    "curl https://cursor.com/install -fsS | bash (or set AGENTHOST_CURSOR_BIN)"
                        .into(),
                session_mode: None,
                session_meta: None,
                // ~/.cursor/mcp.json, hooks.json, plugins and skills.
                deny_read: vec![home.join(".cursor")],
                host_xdg_config: None,
                host_config_file: None,
                auth_method: Some("cursor_login"),
                direct_gateway: true,
                profile: None,
                profile_problem: None,
                other_logins: vec![],
            }
        }
        AgentKind::Antigravity => {
            let program = find_program("AGENTHOST_ANTIGRAVITY_BIN", &["agy"])
                .or_else(|| {
                    let p = home.join(".local/bin/agy");
                    p.is_file().then_some(p)
                })
                .unwrap_or_else(|| PathBuf::from("agy"));
            let on_path = find_in_path("agy").first() == Some(&program);
            let login_fix = antigravity_login_fix(&if on_path {
                "agy".to_string()
            } else {
                shell_quote(&program)
            });
            AgentSpec {
                kind,
                read_paths: real_parent(&program),
                program,
                // Its own terminal sandbox stays off (it is opt-in with
                // `--sandbox`): ours is the boundary.
                args: vec!["acp".into(), "--disable-telemetry".into()],
                env: vec![],
                hosts: vec![
                    "cloudcode-pa.googleapis.com".into(),
                    "daily-cloudcode-pa.googleapis.com".into(),
                    "aicode.googleapis.com".into(),
                    "businessaicode.googleapis.com".into(),
                    "generativelanguage.googleapis.com".into(),
                    "aiplatform.googleapis.com".into(),
                    "oauth2.googleapis.com".into(),
                    "sts.googleapis.com".into(),
                    "iamcredentials.googleapis.com".into(),
                    "www.googleapis.com".into(),
                    "antigravity.google".into(),
                ],
                state_paths: ANTIGRAVITY_STATE.iter().map(|p| home.join(p)).collect(),
                // The login is in the keyring or a file whose name Antigravity
                // doesn't document; its folder appears once you have run it.
                credential_paths: vec![home.join(ANTIGRAVITY_STATE[0])],
                login_fix,
                install_fix: "curl -fsSL https://antigravity.google/cli/install.sh | bash (or set AGENTHOST_ANTIGRAVITY_BIN)".into(),
                session_mode: None,
                session_meta: None,
                deny_read: ANTIGRAVITY_PERSONAL.iter().map(|p| home.join(p)).collect(),
                host_xdg_config: None,
                host_config_file: None,
                auth_method: None,
                // Its MCP client may not use HTTP_PROXY.
                direct_gateway: true,
                profile: None,
                profile_problem: None,
                other_logins: vec![],
            }
        }
    }
}

fn shell_quote(p: &Path) -> String {
    let s = p.display().to_string();
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        s
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// The spec for one login of an agent: its default login, or a profile whose
/// config folder replaces the agent's own (see [`AgentKind::profile_env`]).
pub fn spec_for(kind: AgentKind, profile: Option<&AgentProfile>, cfg: &HostConfig) -> AgentSpec {
    let mut s = spec_for_login(kind, profile, cfg);
    if kind == AgentKind::Opencode {
        // OpenCode talks to whichever providers you signed it in to, so the
        // hosts follow its login file rather than a fixed list.
        if let Some(dir) = s.credential_paths.first().and_then(|p| p.parent()) {
            for h in opencode_provider_hosts(dir) {
                if !s.hosts.contains(&h) {
                    s.hosts.push(h);
                }
            }
        }
    }
    s
}

/// Hosts each OpenCode provider needs, by its id in OpenCode's `auth.json`.
/// A provider not listed here needs its hosts added to the workspace.
const OPENCODE_PROVIDER_HOSTS: &[(&str, &[&str])] = &[
    // ChatGPT sign-in refreshes at auth.openai.com and runs on chatgpt.com;
    // an API key uses api.openai.com.
    ("openai", &["api.openai.com", "auth.openai.com", "chatgpt.com"]),
    ("anthropic", &["api.anthropic.com", "console.anthropic.com"]),
    ("github-copilot", &["api.githubcopilot.com", "*.githubcopilot.com", "api.github.com"]),
    ("openrouter", &["openrouter.ai"]),
    ("google", &["generativelanguage.googleapis.com"]),
    ("groq", &["api.groq.com"]),
    ("xai", &["api.x.ai"]),
    ("mistral", &["api.mistral.ai"]),
    ("deepseek", &["api.deepseek.com"]),
    ("vercel", &["ai-gateway.vercel.sh"]),
];

/// The providers an OpenCode data folder (`…/share/opencode`) is signed in
/// to, by id. OpenCode 2 keeps its logins in `opencode.db` (its `credential`
/// table, and `account` for an OpenCode account); older ones in `auth.json`.
pub fn opencode_logins(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    let db = dir.join("opencode.db");
    if db.is_file() {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if let Ok(c) = rusqlite::Connection::open_with_flags(&db, flags) {
            let _ = c.busy_timeout(std::time::Duration::from_millis(500));
            if let Ok(mut q) = c.prepare("SELECT DISTINCT integration_id FROM credential WHERE integration_id IS NOT NULL AND (active IS NULL OR active != 0)") {
                if let Ok(rows) = q.query_map([], |r| r.get::<_, String>(0)) {
                    ids.extend(rows.flatten());
                }
            }
            if c.query_row("SELECT count(*) FROM account", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0 {
                ids.push("opencode".into());
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("auth.json")) {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) {
            ids.extend(map.keys().cloned());
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

/// The hosts for the providers an OpenCode data folder is signed in to.
pub fn opencode_provider_hosts(dir: &Path) -> Vec<String> {
    let ids = opencode_logins(dir);
    OPENCODE_PROVIDER_HOSTS
        .iter()
        .filter(|(id, _)| ids.iter().any(|i| i == id))
        .flat_map(|(_, hosts)| hosts.iter().map(|h| h.to_string()))
        .collect()
}

fn spec_for_login(kind: AgentKind, profile: Option<&AgentProfile>, cfg: &HostConfig) -> AgentSpec {
    let mut s = spec(kind, cfg);
    let Some(p) = profile else { return s };
    s.profile = Some(p.clone());
    let Some(var) = kind.profile_env() else {
        s.profile_problem = Some(format!(
            "{} can't use a separate config folder on this system",
            kind.display_name()
        ));
        return s;
    };
    let dir = PathBuf::from(&p.config_dir);
    let home = &cfg.home_dir;
    s.env.retain(|(k, _)| k != var);
    s.env.push((var.into(), dir.display().to_string()));
    let with_env = |cmd: &str| format!("{var}={} {cmd}", shell_quote(&dir));
    match kind {
        AgentKind::Claude => {
            s.state_paths = vec![dir.clone()];
            s.credential_paths = if cfg!(target_os = "macos") {
                // The login is in the Keychain, under a name derived from the folder.
                vec![dir.join(".claude.json")]
            } else {
                vec![dir.join(".credentials.json")]
            };
            s.login_fix = with_env("claude auth login");
        }
        AgentKind::Codex => {
            s.state_paths = vec![dir.clone()];
            s.credential_paths = vec![dir.join("auth.json")];
            s.login_fix = with_env("codex login");
        }
        // No profiles (see `AgentKind::profile_env`).
        AgentKind::Antigravity => {}
        AgentKind::Opencode => {
            let default = home.join(".local/share/opencode");
            s.state_paths.retain(|x| x != &default);
            s.state_paths.insert(0, dir.clone());
            s.credential_paths = vec![dir.join("opencode/auth.json")];
            s.login_fix = with_env("opencode auth login");
        }
        AgentKind::Cursor => {
            let default = home.join(".config/cursor");
            s.state_paths.retain(|x| x != &default);
            s.state_paths.insert(0, dir.clone());
            s.credential_paths = vec![dir.join("cursor/auth.json")];
            s.login_fix = with_env("cursor-agent login");
        }
        AgentKind::Fake => {
            s.state_paths = vec![dir.clone()];
            s.login_fix = with_env("fake-agent login");
        }
    }
    s
}

/// Whether the agent's default login is installed and logged in, with the fix if not.
pub fn status(kind: AgentKind, cfg: &HostConfig) -> AgentStatus {
    status_for(kind, None, cfg)
}

/// [`status`] for one login (the default one, or a profile).
pub fn status_for(kind: AgentKind, profile: Option<&AgentProfile>, cfg: &HostConfig) -> AgentStatus {
    let s = spec_for(kind, profile, cfg);
    let installed = s.program.is_file();
    let version = match kind {
        AgentKind::Opencode | AgentKind::Cursor | AgentKind::Antigravity | AgentKind::Fake
            if installed =>
        {
            program_version(&s.program)
        }
        AgentKind::Codex if installed => {
            crate::tools_manifest::installed_npm_version(
                &cfg.tools_dir,
                crate::tools_manifest::CODEX_PACKAGE_NAME,
            )
            .or_else(|| Some(CODEX_ACP_PACKAGE.rsplit('@').next().unwrap().to_string()))
        }
        AgentKind::Claude if installed => {
            crate::tools_manifest::installed_npm_version(
                &cfg.tools_dir,
                crate::tools_manifest::CLAUDE_PACKAGE_NAME,
            )
            .or_else(|| Some(CLAUDE_ACP_PACKAGE.rsplit('@').next().unwrap().to_string()))
        }
        _ => None,
    };
    let mut problem = None;
    let mut fix = None;
    if !installed {
        problem = Some(format!(
            "{} is not installed ({} not found)",
            kind.display_name(),
            s.program.display()
        ));
        fix = Some(s.install_fix.clone());
    } else if kind == AgentKind::Opencode {
        if let Some(m) = version.as_deref().and_then(major) {
            if m < OPENCODE_MIN_MAJOR {
                problem = Some(format!(
                    "OpenCode {} at {} is too old; 2.3 or newer is needed",
                    version.clone().unwrap_or_default(),
                    s.program.display()
                ));
                fix = Some(s.install_fix.clone());
            }
        }
    }
    if let (None, Some(p)) = (&problem, &s.profile_problem) {
        problem = Some(p.clone());
    }
    if let (None, Some(p)) = (&problem, &s.profile) {
        if !Path::new(&p.config_dir).is_dir() {
            problem = Some(format!("the config folder {} is missing", p.config_dir));
        }
    }
    let logged_in = match kind {
        // Its data folder exists before any login: what counts is a login in it.
        AgentKind::Opencode => s
            .credential_paths
            .first()
            .and_then(|p| p.parent())
            .is_some_and(|d| !opencode_logins(d).is_empty()),
        _ => s.credential_paths.iter().all(|p| p.exists()),
    };
    if problem.is_none() && !logged_in {
        problem = Some(NOT_LOGGED_IN.into());
        fix = Some(s.login_fix.clone());
    }
    // A missing config folder can't hold a login; anything else can be signed in to.
    let sign_in = installed
        && s.profile.as_ref().is_none_or(|p| Path::new(&p.config_dir).is_dir())
        && crate::login::recipe(&s, cfg).is_some();
    AgentStatus {
        sign_in,
        agent: kind,
        display_name: kind.display_name().into(),
        installed,
        version,
        logged_in,
        available: problem.is_none(),
        problem,
        fix,
        profile_id: Some(
            s.profile
                .as_ref()
                .map(|p| p.profile_id.clone())
                .unwrap_or_else(|| kind.as_str().to_string()),
        ),
        profile_name: s.profile.as_ref().map(|p| p.name.clone()),
        config_dir: s.profile.as_ref().map(|p| p.config_dir.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_reaches_the_providers_it_is_signed_in_to() {
        let d = tempfile::tempdir().unwrap();
        assert!(opencode_provider_hosts(d.path()).is_empty());
        // OpenCode 1: auth.json.
        std::fs::write(d.path().join("auth.json"), r#"{"openai":{"type":"oauth"},"someone-else":{"type":"api"}}"#).unwrap();
        let hosts = opencode_provider_hosts(d.path());
        assert!(hosts.contains(&"auth.openai.com".to_string()));
        assert!(hosts.contains(&"chatgpt.com".to_string()));
        assert!(!hosts.contains(&"api.anthropic.com".to_string()));
        // OpenCode 2: its database, as `opencode auth login` 2.4 leaves it.
        let d = tempfile::tempdir().unwrap();
        let c = rusqlite::Connection::open(d.path().join("opencode.db")).unwrap();
        c.execute_batch(
            "CREATE TABLE credential (id text PRIMARY KEY, integration_id text, label text NOT NULL, value text NOT NULL, connector_id text, method_id text, active integer, time_created integer NOT NULL, time_updated integer NOT NULL);
             CREATE TABLE account (id text PRIMARY KEY, email text NOT NULL);",
        )
        .unwrap();
        assert!(opencode_logins(d.path()).is_empty());
        c.execute_batch(
            "INSERT INTO credential VALUES ('c1','opencode','OpenCode','{}',NULL,'key',1,0,0);
             INSERT INTO credential VALUES ('c2','anthropic','Anthropic','{}',NULL,'key',0,0,0);",
        )
        .unwrap();
        assert_eq!(opencode_logins(d.path()), vec!["opencode"], "an inactive login is not one");
    }

    #[test]
    fn parses_major() {
        assert_eq!(major("1.2.22"), Some(1));
        assert_eq!(major("opencode 2.3.0"), Some(2));
        assert_eq!(major("codex-cli 0.169.0"), Some(0));
        assert_eq!(major("none"), None);
    }

    #[test]
    fn forgets_only_the_gateway_s_auth_failure() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("mcp-needs-auth-cache.json");
        // Nothing to do: no file, or no entry for the gateway.
        forget_gateway_auth_failure(d.path());
        assert!(!file.exists());
        std::fs::write(&file, r#"{"claude.ai Sentry":{"timestamp":1}}"#).unwrap();
        forget_gateway_auth_failure(d.path());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"claude.ai Sentry":{"timestamp":1}}"#);

        std::fs::write(&file, r#"{"claude.ai Sentry":{"timestamp":1},"agenthost":{"timestamp":2}}"#).unwrap();
        forget_gateway_auth_failure(d.path());
        let left: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(left, serde_json::json!({"claude.ai Sentry": {"timestamp": 1}}));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "left a temporary file");

        // A file it can't read as JSON is left alone.
        std::fs::write(&file, "not json").unwrap();
        forget_gateway_auth_failure(d.path());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "not json");
    }
}

/// Claude Code remembers an MCP server that failed to connect as "needs
/// authentication", by name, in its config folder, and every session on that
/// login then skips connecting to it for a while: one moment the gateway was
/// unreachable left all new sessions without the host's tools (no push, no
/// pull requests) after the gateway was back. The gateway never asks for
/// authentication, so drop its entry before each Claude session starts.
pub fn forget_gateway_auth_failure(claude_dir: &Path) {
    let file = claude_dir.join("mcp-needs-auth-cache.json");
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let Ok(serde_json::Value::Object(mut cache)) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    if cache.remove(agenthost_proto::BUILTIN_CONNECTOR_ID).is_none() {
        return;
    }
    // Replace, never truncate in place: Claude Code may be reading it.
    let tmp = file.with_extension("json.agenthost-tmp");
    let body = serde_json::Value::Object(cache).to_string();
    if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, &file).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod skill_override_tests {
    use super::*;

    #[test]
    fn codex_is_told_which_skills_are_off_at_launch_and_for_each_thread() {
        let none = Path::new("/nonexistent");
        let off = [PathBuf::from("/home/u/.agents/skills/seo/SKILL.md"), PathBuf::from("/home/u/a \"b\"/SKILL.md")];
        let o = codex_overrides(none, none, &off);
        let line = o.iter().find(|l| l.starts_with("skills.config=")).expect("an override for skills");
        // A TOML value Codex's `-c` parses: an array of inline tables.
        let parsed: toml::Table = format!("x = {}", line.strip_prefix("skills.config=").unwrap()).parse().unwrap();
        let entries = parsed["x"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["path"].as_str(), Some("/home/u/.agents/skills/seo/SKILL.md"));
        assert_eq!(entries[1]["path"].as_str(), Some("/home/u/a \"b\"/SKILL.md"));
        assert_eq!(entries[1]["enabled"].as_bool(), Some(false));

        let t = codex_thread_config(none, none, &off);
        assert_eq!(t["skills.config"][0], serde_json::json!({"path": "/home/u/.agents/skills/seo/SKILL.md", "enabled": false}));
        assert_eq!(t["skills.config"].as_array().unwrap().len(), 2);
        assert_eq!(t["features.hooks"], false);

        // Nothing to turn off: your own config's list is left as it is.
        assert!(!codex_overrides(none, none, &[]).iter().any(|l| l.starts_with("skills.config")));
        assert!(codex_thread_config(none, none, &[]).get("skills.config").is_none());
    }
}
