//! Git worktrees: each session in a git workspace works on a branch of its
//! own, in a worktree under the host's worktrees folder, so several sessions
//! can run in one repository without touching each other's files.
//!
//! Git runs here, on the host and outside any sandbox; inside the sandbox the
//! agent only gets the parts of the repository's `.git` a worktree writes to
//! (see [`GitAccess`]).

use crate::config::HostConfig;
use agenthost_proto::{ForkFilesMode, SessionWorktree};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;

/// Settings that stop a repository's own config from making git run
/// something: each of these can name a command (or a transport helper that
/// is one) that git executes as the user, outside the sandbox, and a session
/// writes its repository's config whenever that repository isn't the
/// protected worktree the host made for it (a folder the agent ran `git
/// init` in, a shared folder, a quick task).
///
/// `-c` wins over every config file, so these hold whatever the repository
/// says. They are also passed on to the git commands git itself starts
/// (through `GIT_CONFIG_PARAMETERS`), so a local `upload-pack` gets them
/// too. `core.askPass` is held through the environment instead, where it
/// keeps git's own order ([`user_askpass`]).
/// `remote.<name>.uploadpack` and `.receivepack` can't be pinned here —
/// their key contains the remote's name, and a `-c` for a key the repository
/// also sets only competes with it — so
/// [`crate::gitremote::Plan::run_args`] pins those on the command line.
const FIXED_GIT_CONFIG: &[&str] = &[
    // Hooks the repository points at files the agent writes. Yours are
    // skipped too: nothing from a repository runs here, by design.
    "core.hooksPath=/dev/null",
    // A filesystem monitor command.
    "core.fsmonitor=false",
    // `ext::sh -c …` as a remote URL is a command by design.
    "protocol.ext.allow=never",
    // A submodule brings its own config and URLs, from inside the worktree.
    "fetch.recurseSubmodules=no",
];

/// The three of these that you might legitimately set yourself, with the
/// default to fall back on. A repository's value is ignored; yours is kept.
const USER_GIT_CONFIG: &[(&str, &str)] = &[
    // Run through `sh -c` for an ssh remote.
    ("core.sshCommand", "ssh"),
    // A `!command` helper is a shell command git runs to "ask" for a
    // password. An empty value resets the list, so yours are added back
    // after it and the repository's are left out.
    ("credential.helper", ""),
    // A proxy command for `git://`. `none` means no proxy, for every domain.
    ("core.gitProxy", "none"),
];

/// Every `-c` setting the host passes git.
///
/// For the settings you might have set yourself, the value comes from your
/// own config — global and system scope, neither of which any sandbox can
/// write — rather than a flat default, so a `core.sshCommand` that picks a
/// key, or a credential helper you rely on, keeps working while the
/// repository's copy of the same setting is ignored. Read once.
pub(crate) fn safe_git_config() -> &'static [String] {
    static CONFIG: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CONFIG.get_or_init(|| build_safe_git_config(&[]))
}

/// [`safe_git_config`], reading your config with `env` added to git's
/// environment (tests point it at a config of their own).
fn build_safe_git_config(env: &[(&str, &str)]) -> Vec<String> {
    let mut out: Vec<String> = FIXED_GIT_CONFIG.iter().map(|c| c.to_string()).collect();
    for (key, default) in USER_GIT_CONFIG {
        // Reset first: this drops whatever the repository set.
        out.push(format!("{key}={default}"));
        // Then yours, in git's own order of precedence.
        if *key == "credential.helper" {
            out.extend(user_credential_helpers(env));
            continue;
        }
        for scope in ["--system", "--global"] {
            for value in user_git_config(scope, key, env) {
                out.push(format!("{key}={value}"));
            }
        }
    }
    out
}

/// Your credential helpers, as `-c` settings in the order git reads them.
///
/// Not only `credential.helper`: a helper is usually kept for one site, as
/// `credential.https://github.com.helper`, which is how `gh auth setup-git`
/// writes GitHub's. git keeps one list for a URL, filled from both kinds of
/// key, and the empty `credential.helper` that drops the repository's
/// helpers empties all of it. So every helper of yours goes back, under its
/// own key (it still answers only for its own site) and with your own empty
/// values, which reset the list where you meant them to.
fn user_credential_helpers(env: &[(&str, &str)]) -> Vec<String> {
    let mut out = vec![];
    for scope in ["--system", "--global"] {
        // git matches the pattern against the key with its section and
        // variable in lower case and the URL between them as written.
        let found = git_config(&[scope, "--includes", "-z", "--get-regexp", r"^credential\.(.*\.)?helper$"], env);
        // With `-z` a setting is its key, a newline, its value and a NUL.
        for entry in found.split('\0').filter(|e| !e.is_empty()) {
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            // `-c key=value` ends the key at the first `=`: a URL with one
            // in it can't be passed on, and is left out.
            if !key.contains('=') {
                out.push(format!("{key}={value}"));
            }
        }
    }
    out
}

/// One config key's values from a scope outside any repository, and the
/// files it includes.
fn user_git_config(scope: &str, key: &str, env: &[(&str, &str)]) -> Vec<String> {
    git_config(&[scope, "--includes", "--get-all", key], env)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// What `git config <args>` prints, or nothing if it fails (no such key).
fn git_config(args: &[&str], env: &[(&str, &str)]) -> String {
    let out = std::process::Command::new("git")
        .arg("config")
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => String::new(),
    }
}

/// The program git starts to ask for a login when no credential helper has
/// one, as the value for `GIT_ASKPASS`: yours, never the repository's.
///
/// `core.askPass` names that program, and git runs it as you whenever it
/// needs a username or password it wasn't given: a remote that answers
/// "401", or a client certificate the config calls password-protected,
/// which asks before anything is connected to. A session writes its
/// repository's config whenever that repository isn't the protected
/// worktree the host made for it.
///
/// git looks for the program in a fixed order: `GIT_ASKPASS` in the
/// environment, then `core.askPass`, then `SSH_ASKPASS` in the environment.
/// The repository can only speak in the middle, so the answer that order
/// gives without the repository is put at the front, where config can't
/// reach: your own `core.askPass` (global and system config, which no
/// sandbox can write), else `SSH_ASKPASS` (the password window a desktop
/// sets up), else nothing. An empty `-c core.askPass=` would drop the
/// repository's too, but it also ends git's search there, and the
/// `SSH_ASKPASS` window would stop appearing.
///
/// `None`: the host's environment has `GIT_ASKPASS` already. git uses it
/// before any config, so there is nothing to hold and nothing is changed.
/// Read once.
pub(crate) fn user_askpass() -> Option<&'static std::ffi::OsStr> {
    static ASKPASS: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    ASKPASS
        .get_or_init(|| build_user_askpass(&[], std::env::var_os("GIT_ASKPASS"), std::env::var_os("SSH_ASKPASS")))
        .as_deref()
}

/// [`user_askpass`], for a host whose environment has these two variables,
/// reading your config with `env` added to git's environment (tests point
/// it at a config of their own).
fn build_user_askpass(
    env: &[(&str, &str)],
    git_askpass: Option<std::ffi::OsString>,
    ssh_askpass: Option<std::ffi::OsString>,
) -> Option<std::ffi::OsString> {
    if git_askpass.is_some() {
        return None;
    }
    // Your own config wins over the system's, as it does for git. A value
    // you set to nothing counts: git stops at it, and so does this.
    let configured = ["--global", "--system"].iter().find_map(|scope| {
        let out = std::process::Command::new("git")
            .args(["config", scope, "--includes", "--get", "core.askPass"])
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let value = String::from_utf8_lossy(&out.stdout);
        out.status
            .success()
            .then(|| std::ffi::OsString::from(value.strip_suffix('\n').unwrap_or(&value)))
    });
    Some(configured.or(ssh_askpass).unwrap_or_default())
}

/// `git -C <dir> <args>` as the host runs it, outside any sandbox: nothing
/// from the repository runs (no hooks, e.g. `post-checkout` on `worktree
/// add` or `pre-push`, which a repository can point into files the agent
/// writes; no fsmonitor command, no command from its config at all, see
/// [`safe_git_config`] and [`user_askpass`]), and the host's own environment
/// can't point git somewhere else or make it prompt.
pub(crate) fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    for c in safe_git_config() {
        cmd.arg("-c").arg(c);
    }
    cmd.args(args);
    if let Some(askpass) = user_askpass() {
        cmd.env("GIT_ASKPASS", askpass);
    }
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_CEILING_DIRECTORIES",
    ] {
        cmd.env_remove(v);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// Run `git -C <dir> <args>` and return its trimmed output.
async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = git_command(dir, args);
    let out = cmd
        .output()
        .await
        .context("run git (is it installed?)")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            if err.is_empty() {
                out.status.to_string()
            } else {
                err
            }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The repository a folder is in.
pub struct Repo {
    /// The repository's top folder (its main worktree).
    pub toplevel: PathBuf,
    /// The folder relative to the top ("" at the top itself), e.g. `crates/host`.
    pub subdir: String,
}

/// The repository `dir` is in, if it is in one that has a commit to branch
/// from. A repository without commits (or no git at all) is `None`: its
/// sessions share the folder.
pub async fn repo_of(dir: &Path) -> Option<Repo> {
    let toplevel = git(dir, &["rev-parse", "--show-toplevel"]).await.ok()?;
    if git(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).await.is_err() {
        tracing::info!(folder = %dir.display(), "git repository has no commits yet; sessions share its folder");
        return None;
    }
    let subdir = git(dir, &["rev-parse", "--show-prefix"])
        .await
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    Some(Repo {
        toplevel: PathBuf::from(toplevel),
        subdir,
    })
}

/// The branch a session works on: `agenthost/<short session id>`.
pub fn branch_for(session_id: &str) -> String {
    let short: String = session_id
        .trim_start_matches("ses_")
        .chars()
        .take(10)
        .collect();
    format!("agenthost/{short}")
}

/// Where a session's worktree and branch will be, decided when the session
/// is created: nothing is made yet (see [`add`]), so creating a session
/// doesn't wait for a checkout. `None` when `workspace` is not in a git
/// repository with a commit. Returns the worktree and the workspace's folder
/// inside it.
pub async fn plan(
    cfg: &HostConfig,
    workspace: &Path,
    session_id: &str,
) -> Result<Option<(SessionWorktree, String)>> {
    let Some(repo) = repo_of(workspace).await else {
        return Ok(None);
    };
    crate::config::create_private_dir(&cfg.worktrees_dir())?;
    let base = std::fs::canonicalize(cfg.worktrees_dir()).unwrap_or(cfg.worktrees_dir());
    Ok(Some((
        SessionWorktree {
            path: base.join(session_id).display().to_string(),
            branch: branch_for(session_id),
        },
        repo.subdir,
    )))
}

/// How fresh the remote's main branch has to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fresh {
    /// As it was fetched last: the remote isn't asked.
    AsIs,
    /// Asked at most once a minute, and not while someone else is asking
    /// (for a view that is opened often).
    Recent,
    /// Asked now (for a new session, which starts from it).
    Now,
}

/// A repository's remote is asked at most this often for [`Fresh::Recent`].
const FETCH_EVERY: Duration = Duration::from_secs(60);
/// How long a fetch for a view may take before what was fetched last stands.
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// The same for a new session, which is worth waiting longer for: what it
/// starts from is what its pull request is measured against.
const START_FETCH_TIMEOUT: Duration = Duration::from_secs(45);

/// The remote's main branch, and how asking for it went.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteMain {
    /// As this repository tracks it, e.g. `refs/remotes/origin/main`.
    pub reference: String,
    /// Why the remote could not be asked this time, if it was asked and
    /// couldn't: what was fetched last stands.
    pub stale: Option<String>,
}

/// One repository's fetch state: when its remote was last asked, behind the
/// lock a fetch holds (two fetches of one ref at once fight over it).
type FetchState = Arc<tokio::sync::Mutex<Option<Instant>>>;

fn fetch_state(repo: &Path) -> FetchState {
    static STATES: Mutex<Option<HashMap<PathBuf, FetchState>>> = Mutex::new(None);
    let mut g = STATES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new).entry(repo.to_path_buf()).or_default().clone()
}

/// The remote's main branch as this repository tracks it
/// (`refs/remotes/origin/HEAD`, else `origin/main` or `origin/master`),
/// brought up to date first as `fresh` asks, when the remote answers in
/// time. `None` for a repository without an `origin` (or one that has never
/// been fetched from).
pub async fn remote_main(repo: &Path, fresh: Fresh) -> Option<RemoteMain> {
    let exists = |r: String| async move {
        git(repo, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).await.ok().map(|_| r)
    };
    let mut found = git(repo, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).await.ok().filter(|r| r.starts_with("refs/remotes/origin/"));
    for name in ["main", "master"] {
        if found.is_none() {
            found = exists(format!("refs/remotes/origin/{name}")).await;
        }
    }
    let reference = found?;
    let name = reference.trim_start_matches("refs/remotes/origin/").to_string();
    let mut stale = None;
    let state = fetch_state(repo);
    let held = match fresh {
        Fresh::AsIs => None,
        // Someone is asking right now: what they bring is recent enough.
        Fresh::Recent => state.try_lock().ok().filter(|at| at.is_none_or(|t| t.elapsed() >= FETCH_EVERY)),
        Fresh::Now => Some(state.lock().await),
    };
    if let Some(mut at) = held {
        *at = Some(Instant::now());
        let refspec = format!("+refs/heads/{name}:{reference}");
        let limit = if fresh == Fresh::Now { START_FETCH_TIMEOUT } else { FETCH_TIMEOUT };
        // Offline, or a remote that wants a password: what was fetched last stands.
        stale = match tokio::time::timeout(limit, git(repo, &["fetch", "--quiet", "--no-tags", "origin", &refspec])).await {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => Some(format!("{e:#}")),
            Err(_) => Some(format!("origin did not answer in {} s", limit.as_secs())),
        };
    }
    let reference = exists(reference).await?;
    Some(RemoteMain { reference, stale })
}

/// What a new session starts from, and how fresh it is.
#[derive(Debug, Clone, PartialEq)]
pub struct StartedFrom {
    /// The commit.
    pub commit: String,
    /// What it is: `origin/main`, or `HEAD` without a remote.
    pub name: String,
    /// Why the remote could not be asked first, if it couldn't.
    pub stale: Option<String>,
}

/// Lock reason written to `<common_dir>/worktrees/<name>/locked` so `git gc`
/// and `git worktree prune` (including from inside sibling sandboxes where
/// other worktrees are hidden) never prune a managed session worktree.
const WORKTREE_LOCK_REASON: &str = "managed by agenthost";

/// Ensure a worktree's admin directory has a `locked` marker so `git gc` and
/// `git worktree prune` never remove it while another sandbox hides the folder.
fn lock_admin_dir(admin_dir: &Path) {
    let locked = admin_dir.join("locked");
    if std::fs::symlink_metadata(&locked).is_err() && admin_dir.is_dir() {
        if let Err(e) = std::fs::write(&locked, format!("{WORKTREE_LOCK_REASON}\n")) {
            tracing::warn!(path = %locked.display(), "could not lock worktree: {e}");
        }
    }
}

/// Make a new session's worktree (as [`plan`] named it), on a new branch
/// from the remote's main branch, fetched first: what everybody has, however
/// far behind your own checkout or its `main` is. Without a remote it starts
/// from the commit the workspace has checked out. The branch follows no
/// other (a push of it names where it goes). A no-op if the worktree is
/// there already.
pub async fn add(workspace: &Path, wt: &SessionWorktree) -> Result<Option<StartedFrom>> {
    let dir = Path::new(&wt.path);
    if dir.join(".git").exists() {
        if let Ok(a) = access(dir).await {
            lock_admin_dir(&a.admin_dir);
            return Ok(None);
        }
    }
    let (reference, name, stale) = match remote_main(workspace, Fresh::Now).await {
        Some(m) => (m.reference.clone(), m.reference.trim_start_matches("refs/remotes/").to_string(), m.stale),
        None => ("HEAD".to_string(), "HEAD".to_string(), None),
    };
    // The commit itself, so the branch is not set up to follow the remote's.
    let commit = git(workspace, &["rev-parse", "--verify", "--quiet", &format!("{reference}^{{commit}}")])
        .await
        .with_context(|| format!("{name} is not a commit to start from"))?;
    if let Some(parent) = dir.parent() {
        crate::config::create_private_dir(parent)?;
    }
    git(
        workspace,
        &[
            "worktree",
            "add",
            "--quiet",
            "--lock",
            "--reason",
            WORKTREE_LOCK_REASON,
            "--no-track",
            "-b",
            &wt.branch,
            &wt.path,
            &commit,
        ],
    )
    .await
    .with_context(|| format!("could not create a worktree for the session in {}", workspace.display()))?;
    Ok(Some(StartedFrom { commit, name, stale }))
}

/// Re-attach an existing worktree directory whose `.git` gitfile points to a
/// missing/pruned admin directory under `<repo>/.git/worktrees/`, without
/// modifying any working tree files.
async fn reattach_worktree(workspace: &Path, wt: &SessionWorktree) -> Result<()> {
    let dir = Path::new(&wt.path);
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        bail!(
            "{} contains a full .git directory rather than a worktree gitfile",
            wt.path
        );
    }
    let common_raw = git(
        workspace,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await
    .with_context(|| format!("{} is not a usable git repository", workspace.display()))?;
    let common_dir = std::fs::canonicalize(&common_raw).unwrap_or_else(|_| PathBuf::from(&common_raw));
    git(
        workspace,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{}^{{commit}}", wt.branch),
        ],
    )
    .await
    .with_context(|| format!("branch {} no longer exists in {}", wt.branch, workspace.display()))?;

    let _ = git(workspace, &["worktree", "prune"]).await;
    let worktrees_dir = common_dir.join("worktrees");
    std::fs::create_dir_all(&worktrees_dir)
        .with_context(|| format!("create {}", worktrees_dir.display()))?;

    let base_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("worktree");
    let mut admin_dir = None;
    for suffix in 0..100usize {
        let name = if suffix == 0 {
            base_name.to_string()
        } else {
            format!("{base_name}-{suffix}")
        };
        let candidate = worktrees_dir.join(&name);
        if std::fs::symlink_metadata(&candidate).is_err() {
            admin_dir = Some(candidate);
            break;
        }
    }
    let admin_dir = admin_dir.ok_or_else(|| {
        anyhow!("could not allocate a git worktree admin directory for {base_name}")
    })?;
    std::fs::create_dir(&admin_dir)
        .with_context(|| format!("create {}", admin_dir.display()))?;

    let canonical_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let canonical_admin = std::fs::canonicalize(&admin_dir).unwrap_or_else(|_| admin_dir.clone());
    let write_meta = || -> Result<()> {
        std::fs::write(admin_dir.join("HEAD"), format!("ref: refs/heads/{}\n", wt.branch))?;
        std::fs::write(admin_dir.join("commondir"), "../..\n")?;
        std::fs::write(
            admin_dir.join("gitdir"),
            format!("{}\n", canonical_dir.join(".git").display()),
        )?;
        std::fs::write(admin_dir.join("locked"), format!("{WORKTREE_LOCK_REASON}\n"))?;
        std::fs::write(&dot_git, format!("gitdir: {}\n", canonical_admin.display()))?;
        Ok(())
    };
    if let Err(e) = write_meta() {
        let _ = std::fs::remove_dir_all(&admin_dir);
        return Err(e).context("write re-attached worktree metadata");
    }
    // Rebuild the git index from HEAD without touching any working tree files,
    // so uncommitted edits and untracked files remain intact.
    if let Err(e) = git(dir, &["read-tree", "HEAD"]).await {
        let _ = std::fs::remove_dir_all(&admin_dir);
        return Err(e).context("rebuild git index for re-attached worktree");
    }
    access(dir).await.context("verify re-attached worktree")?;
    tracing::info!(
        worktree = %wt.path,
        branch = %wt.branch,
        admin = %canonical_admin.display(),
        "re-attached worktree whose git admin entry was missing"
    );
    Ok(())
}

/// Bring back a worktree that was removed (when its session was archived),
/// from its branch. Also verifies and repairs an existing worktree whose
/// `.git` link was broken (for instance, if its `.git/worktrees/<name>` admin
/// directory was pruned), preserving all working tree files.
pub async fn ensure(workspace: &Path, wt: &SessionWorktree) -> Result<()> {
    let dir = Path::new(&wt.path);
    if dir.exists() {
        if let Ok(a) = access(dir).await {
            lock_admin_dir(&a.admin_dir);
            return Ok(());
        }
        // First ask git to repair moved/out-of-date worktree links in place.
        let _ = git(workspace, &["worktree", "repair", &wt.path]).await;
        if let Ok(a) = access(dir).await {
            lock_admin_dir(&a.admin_dir);
            return Ok(());
        }
        // An empty leftover directory (no files at all) can be removed and
        // recreated cleanly via `git worktree add`.
        let is_empty = std::fs::read_dir(dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let _ = std::fs::remove_dir(dir);
        } else {
            return reattach_worktree(workspace, wt)
                .await
                .with_context(|| format!("could not repair the worktree {}", wt.path));
        }
    }
    // The old entry (if git still lists it) would refuse the folder.
    let _ = git(workspace, &["worktree", "prune"]).await;
    if let Some(parent) = dir.parent() {
        crate::config::create_private_dir(parent)?;
    }
    git(
        workspace,
        &[
            "worktree",
            "add",
            "--quiet",
            "--lock",
            "--reason",
            WORKTREE_LOCK_REASON,
            &wt.path,
            &wt.branch,
        ],
    )
    .await
    .with_context(|| format!("could not re-create the worktree from branch {}", wt.branch))?;
    Ok(())
}

/// Maximum size of a single untracked file captured into git objects for an
/// automatic per-turn checkpoint (10 MiB). Larger untracked files are skipped
/// during checkpoints so stray build/download artifacts never bloat `.git`.
pub const CHECKPOINT_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// Private ref namespace for per-turn checkpoints: invisible to `git branch`,
/// `git tag`, `git log` and `git push`, and deleted when a session is archived.
pub const CHECKPOINT_REF_PREFIX: &str = "refs/agenthost/checkpoints";

/// Uncommitted changes in a session's worktree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyCounts {
    /// Modified, added, deleted or renamed tracked entries (staged or unstaged).
    pub uncommitted: usize,
    /// Non-ignored untracked files.
    pub untracked: usize,
}

/// A pinned snapshot of a worktree's tracked and untracked files at a turn boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub head_commit: String,
    pub tree_sha: String,
    pub ref_name: String,
}

/// Run `git -C <dir> <args>` with optional extra env and stdin bytes, returning raw stdout.
async fn git_bytes(
    dir: &Path,
    args: &[&str],
    extra_env: &[(&str, &std::ffi::OsStr)],
    stdin_data: Option<&[u8]>,
) -> Result<Vec<u8>> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = git_command(dir, args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().context("run git (is it installed?)")?;
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(data).await?;
            stdin.shutdown().await?;
        }
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            if err.is_empty() {
                out.status.to_string()
            } else {
                err
            }
        );
    }
    Ok(out.stdout)
}

/// `git status --short` of a folder: what is uncommitted there, a line each.
pub async fn status_short(dir: &Path) -> Result<String> {
    let raw = git_bytes(dir, &["status", "--short"], &[], None).await?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

/// Count uncommitted (staged/unstaged tracked) and non-ignored untracked files.
pub async fn dirty_counts(dir: &Path) -> Result<DirtyCounts> {
    let raw = git_bytes(dir, &["status", "--porcelain", "-z", "-uall"], &[], None).await?;
    let mut counts = DirtyCounts::default();
    let mut iter = raw.split(|b| *b == 0);
    while let Some(entry) = iter.next() {
        if entry.len() < 3 {
            continue;
        }
        let (x, y) = (entry[0], entry[1]);
        if x == b'?' && y == b'?' {
            counts.untracked += 1;
        } else {
            counts.uncommitted += 1;
            // Renames and copies emit the original path as a second NUL record.
            if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
                let _ = iter.next();
            }
        }
    }
    Ok(counts)
}

/// Removes a temporary index file when dropped.
struct TempIndex(PathBuf);
impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Snapshot `dir`'s current working tree into git objects using a temporary
/// index (never touching `dir`'s real index, HEAD or working files).
/// Returns `(head_commit, tree_sha, skipped_large_untracked_rel_paths)`.
async fn snapshot_worktree(
    dir: &Path,
    max_untracked_bytes: Option<u64>,
) -> Result<(String, String, Vec<PathBuf>)> {
    let head = git(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    let idx_path = std::env::temp_dir().join(format!(
        "agenthost-idx-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let _guard = TempIndex(idx_path.clone());
    let env = [("GIT_INDEX_FILE", idx_path.as_os_str())];

    git_bytes(dir, &["read-tree", &head], &env, None).await?;
    git_bytes(dir, &["add", "-u"], &env, None).await?;

    let untracked_raw =
        git_bytes(dir, &["ls-files", "-z", "--others", "--exclude-standard"], &[], None).await?;
    let mut to_stage: Vec<u8> = Vec::new();
    let mut skipped: Vec<PathBuf> = Vec::new();
    for raw_path in untracked_raw.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let Ok(rel_str) = std::str::from_utf8(raw_path) else {
            continue;
        };
        let rel = PathBuf::from(rel_str);
        let full = dir.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            continue;
        };
        if let Some(limit) = max_untracked_bytes {
            if meta.is_file() && meta.len() > limit {
                skipped.push(rel);
                continue;
            }
        }
        to_stage.extend_from_slice(raw_path);
        to_stage.push(0);
    }
    if !to_stage.is_empty() {
        git_bytes(
            dir,
            &["add", "--pathspec-from-file=-", "--pathspec-file-nul"],
            &env,
            Some(&to_stage),
        )
        .await?;
    }
    let tree_raw = git_bytes(dir, &["write-tree"], &env, None).await?;
    let tree = String::from_utf8_lossy(&tree_raw).trim().to_string();
    Ok((head, tree, skipped))
}

fn safe_ref_component(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') { c } else { '_' })
        .collect()
}

/// Capture an invisible git checkpoint of `dir` and pin it under
/// `refs/agenthost/checkpoints/<session_id>/<checkpoint_id>` so `git gc`
/// keeps it until the session is archived.
pub async fn capture_checkpoint(
    dir: &Path,
    session_id: &str,
    checkpoint_id: &str,
) -> Result<Checkpoint> {
    let (head_commit, tree_sha, skipped) =
        snapshot_worktree(dir, Some(CHECKPOINT_MAX_FILE_BYTES)).await?;
    if !skipped.is_empty() {
        tracing::info!(
            session = session_id,
            count = skipped.len(),
            "skipped large untracked file(s) from checkpoint"
        );
    }
    let author = std::ffi::OsStr::new("AgentOS");
    let email = std::ffi::OsStr::new("agenthost@local");
    let env = [
        ("GIT_AUTHOR_NAME", author),
        ("GIT_AUTHOR_EMAIL", email),
        ("GIT_COMMITTER_NAME", author),
        ("GIT_COMMITTER_EMAIL", email),
    ];
    let commit_raw = git_bytes(
        dir,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &tree_sha,
            "-p",
            &head_commit,
            "-m",
            "agenthost checkpoint",
        ],
        &env,
        None,
    )
    .await?;
    let commit_sha = String::from_utf8_lossy(&commit_raw).trim().to_string();
    let ref_name = format!(
        "{CHECKPOINT_REF_PREFIX}/{}/{}",
        safe_ref_component(session_id),
        safe_ref_component(checkpoint_id)
    );
    git(dir, &["update-ref", &ref_name, &commit_sha]).await?;
    Ok(Checkpoint {
        head_commit,
        tree_sha,
        ref_name,
    })
}

/// Delete all checkpoint refs belonging to `session_id` so `git gc` can reclaim them.
pub async fn remove_checkpoints(repo: &Path, session_id: &str) -> Result<usize> {
    let prefix = format!("{CHECKPOINT_REF_PREFIX}/{}/", safe_ref_component(session_id));
    let listed = git(repo, &["for-each-ref", "--format=%(refname)", &prefix]).await?;
    let refs: Vec<&str> = listed.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if refs.is_empty() {
        return Ok(0);
    }
    let mut batch = String::new();
    for r in &refs {
        batch.push_str("delete ");
        batch.push_str(r);
        batch.push('\n');
    }
    git_bytes(repo, &["update-ref", "--stdin"], &[], Some(batch.as_bytes())).await?;
    Ok(refs.len())
}

/// Check out `tree_sha` into `dir`'s working tree while keeping `HEAD` and the
/// index at `HEAD`, so differences from `HEAD` appear cleanly as uncommitted
/// changes.
async fn restore_tree(dir: &Path, tree_sha: &str) -> Result<()> {
    git(dir, &["read-tree", "--reset", "-u", tree_sha]).await?;
    git(dir, &["reset", "--mixed", "--quiet", "HEAD"]).await?;
    Ok(())
}

/// Difference between a live worktree and a previously captured checkpoint.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointDiff {
    pub files_changed: bool,
    pub changed_files: usize,
}

/// Compare `dir`'s current working tree and `HEAD` against a captured
/// `(head_commit, tree_sha)` checkpoint without modifying `dir`.
pub async fn diff_checkpoint(
    dir: &Path,
    head_commit: &str,
    tree_sha: &str,
) -> Result<CheckpointDiff> {
    let (cur_head, cur_tree, _) =
        snapshot_worktree(dir, Some(CHECKPOINT_MAX_FILE_BYTES)).await?;
    if cur_head == head_commit && cur_tree == tree_sha {
        return Ok(CheckpointDiff {
            files_changed: false,
            changed_files: 0,
        });
    }
    if cur_tree == tree_sha {
        return Ok(CheckpointDiff {
            files_changed: true,
            changed_files: 0,
        });
    }
    let raw = git_bytes(
        dir,
        &["diff-tree", "--no-commit-id", "--name-only", "-r", "-z", tree_sha, &cur_tree],
        &[],
        None,
    )
    .await?;
    let changed_files = raw.split(|b| *b == 0).filter(|p| !p.is_empty()).count();
    Ok(CheckpointDiff {
        files_changed: true,
        changed_files,
    })
}

/// Restore `dir` in-place to a previously captured `(head_commit, tree_sha)`
/// checkpoint. Reverts tracked files, resets `HEAD` to `head_commit`, removes
/// non-ignored untracked files created after the checkpoint (keeping ignored
/// build/dependency caches), and restores the exact tracked + untracked state
/// from `tree_sha` as uncommitted changes over `head_commit`.
pub async fn restore_checkpoint_in_place(
    dir: &Path,
    head_commit: &str,
    tree_sha: &str,
) -> Result<()> {
    let commit = git(
        dir,
        &["rev-parse", "--verify", "--quiet", &format!("{head_commit}^{{commit}}")],
    )
    .await
    .context("checkpoint base commit is no longer present in the repository")?;
    git(dir, &["reset", "--hard", "--quiet", &commit]).await?;
    git(dir, &["clean", "-fd", "--quiet"]).await?;
    restore_tree(dir, tree_sha)
        .await
        .context("could not restore checkpoint files into the worktree")?;
    Ok(())
}

/// Create a forked session's worktree from a parent session's worktree/branch
/// according to `mode`. A no-op if `child_wt` already exists on disk.
pub async fn add_from_session(
    repo: &Path,
    child_wt: &SessionWorktree,
    parent_wt: &SessionWorktree,
    mode: ForkFilesMode,
    checkpoint: Option<(&str, &str)>,
) -> Result<()> {
    let child_dir = Path::new(&child_wt.path);
    if child_dir.join(".git").exists() {
        if let Ok(a) = access(child_dir).await {
            lock_admin_dir(&a.admin_dir);
            return Ok(());
        }
    }
    if let Some(parent) = child_dir.parent() {
        crate::config::create_private_dir(parent)?;
    }
    let parent_dir = Path::new(&parent_wt.path);
    let parent_live = parent_dir.join(".git").exists();

    match mode {
        ForkFilesMode::Checkpoint => {
            let (head_commit, tree_sha) = checkpoint
                .ok_or_else(|| anyhow!("no file checkpoint is available for that point"))?;
            let commit = git(
                repo,
                &["rev-parse", "--verify", "--quiet", &format!("{head_commit}^{{commit}}")],
            )
            .await
            .context("checkpoint base commit is no longer present in the repository")?;
            git(
                repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--lock",
                    "--reason",
                    WORKTREE_LOCK_REASON,
                    "--no-track",
                    "-b",
                    &child_wt.branch,
                    &child_wt.path,
                    &commit,
                ],
            )
            .await
            .with_context(|| {
                format!(
                    "could not create a forked worktree for the session in {}",
                    repo.display()
                )
            })?;
            restore_tree(child_dir, tree_sha)
                .await
                .context("could not restore checkpoint files into the forked worktree")?;
        }
        ForkFilesMode::LastCommit => {
            let commit = if parent_live {
                git(parent_dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?
            } else {
                git(
                    repo,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{}^{{commit}}", parent_wt.branch),
                    ],
                )
                .await
                .with_context(|| format!("parent branch {} is no longer present", parent_wt.branch))?
            };
            git(
                repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--lock",
                    "--reason",
                    WORKTREE_LOCK_REASON,
                    "--no-track",
                    "-b",
                    &child_wt.branch,
                    &child_wt.path,
                    &commit,
                ],
            )
            .await
            .with_context(|| {
                format!(
                    "could not create a forked worktree for the session in {}",
                    repo.display()
                )
            })?;
        }
        ForkFilesMode::IncludeUncommitted => {
            if parent_live {
                let (head_commit, tree_sha, skipped_large) =
                    snapshot_worktree(parent_dir, Some(CHECKPOINT_MAX_FILE_BYTES)).await?;
                git(
                    repo,
                    &[
                        "worktree",
                        "add",
                        "--quiet",
                        "--lock",
                        "--reason",
                        WORKTREE_LOCK_REASON,
                        "--no-track",
                        "-b",
                        &child_wt.branch,
                        &child_wt.path,
                        &head_commit,
                    ],
                )
                .await
                .with_context(|| {
                    format!(
                        "could not create a forked worktree for the session in {}",
                        repo.display()
                    )
                })?;
                restore_tree(child_dir, &tree_sha)
                    .await
                    .context("could not copy uncommitted changes into the forked worktree")?;
                for rel in skipped_large {
                    let src = parent_dir.join(&rel);
                    let dst = child_dir.join(&rel);
                    if let Some(p) = dst.parent() {
                        let _ = std::fs::create_dir_all(p);
                    }
                    let _ = std::fs::copy(&src, &dst);
                }
            } else {
                let commit = git(
                    repo,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{}^{{commit}}", parent_wt.branch),
                    ],
                )
                .await
                .with_context(|| format!("parent branch {} is no longer present", parent_wt.branch))?;
                git(
                    repo,
                    &[
                        "worktree",
                        "add",
                        "--quiet",
                        "--lock",
                        "--reason",
                        WORKTREE_LOCK_REASON,
                        "--no-track",
                        "-b",
                        &child_wt.branch,
                        &child_wt.path,
                        &commit,
                    ],
                )
                .await
                .with_context(|| {
                    format!(
                        "could not create a forked worktree for the session in {}",
                        repo.display()
                    )
                })?;
            }
        }
    }
    Ok(())
}

/// Remove a session's worktree if it has no uncommitted changes (its branch
/// stays either way). Returns whether it was removed; a worktree with
/// changes, or one git refuses to remove, is kept as it is.
pub async fn remove_if_clean(wt: &SessionWorktree) -> Result<bool> {
    let dir = Path::new(&wt.path);
    if !dir.exists() {
        return Ok(false);
    }
    let status = git(dir, &["status", "--porcelain"]).await?;
    if !status.is_empty() {
        tracing::info!(worktree = %wt.path, "worktree has uncommitted changes; keeping it");
        return Ok(false);
    }
    let access = access(dir).await?;
    let main = access
        .common_dir
        .parent()
        .ok_or_else(|| anyhow!("no repository above {}", access.common_dir.display()))?
        .to_path_buf();
    let _ = git(&main, &["worktree", "unlock", &wt.path]).await;
    if let Err(e) = git(&main, &["worktree", "remove", &wt.path]).await {
        lock_admin_dir(&access.admin_dir);
        return Err(e);
    }
    Ok(true)
}

/// Where git keeps a worktree's state.
#[derive(Debug, Clone, PartialEq)]
pub struct GitAccess {
    /// The worktree's top folder.
    pub root: PathBuf,
    /// The repository's `.git` (objects, refs, the main config and hooks).
    pub common_dir: PathBuf,
    /// The worktree's own folder in it, `.git/worktrees/<name>`.
    pub admin_dir: PathBuf,
}

/// The files at the top of a repository's `.git` that a worktree session may
/// not write: each can make your own git run something outside the sandbox
/// (`config`, `hooks`, a submodule's config under `modules`) or point your
/// checkout at a config the agent wrote (`commondir`).
pub const PROTECTED_GIT_ENTRIES: &[&str] = &["config", "config.worktree", "hooks", "commondir", "modules"];

/// Make the protected entries exist, so a Linux sandbox can mount them
/// read-only (bubblewrap can only protect what exists, and its empty
/// placeholder for a missing `commondir` would break git). A `commondir` of
/// "." names the repository itself, which is what git assumes without one;
/// `hooks` and `modules` are empty folders. Seatbelt protects missing paths
/// as they are, so on macOS nothing is created.
pub fn protect_common_dir(common: &Path) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    for d in ["hooks", "modules"] {
        let p = common.join(d);
        if std::fs::symlink_metadata(&p).is_err() {
            std::fs::create_dir(&p).with_context(|| format!("create {}", p.display()))?;
        }
    }
    let c = common.join("commondir");
    if std::fs::symlink_metadata(&c).is_err() {
        std::fs::write(&c, ".\n").with_context(|| format!("create {}", c.display()))?;
    }
    Ok(())
}

/// The `.git` folders a worktree uses.
pub async fn access(root: &Path) -> Result<GitAccess> {
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    let admin = git(root, &["rev-parse", "--absolute-git-dir"]).await?;
    Ok(GitAccess {
        root: root.to_path_buf(),
        common_dir: PathBuf::from(common),
        admin_dir: PathBuf::from(admin),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir() -> tempfile::TempDir {
        let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
        tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
    }

    /// git for building a test's repositories; what it printed.
    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str, message: &str) -> String {
        std::fs::write(dir.join(file), message).unwrap();
        sh(dir, &["add", "."]);
        sh(dir, &["commit", "-q", "-m", message]);
        sh(dir, &["rev-parse", "HEAD"])
    }

    /// An `origin`, your clone of it (`work`, returned first) and someone
    /// else's (`theirs`), with one commit that everybody has.
    fn cloned(t: &Path) -> (PathBuf, PathBuf, String) {
        let (origin, work, theirs) = (t.join("origin.git"), t.join("work"), t.join("theirs"));
        std::fs::create_dir(&theirs).unwrap();
        sh(&theirs, &["init", "-q", "-b", "main"]);
        let one = commit(&theirs, "README.md", "one");
        sh(t, &["clone", "-q", "--bare", theirs.to_str().unwrap(), origin.to_str().unwrap()]);
        sh(&theirs, &["remote", "add", "origin", origin.to_str().unwrap()]);
        sh(t, &["clone", "-q", origin.to_str().unwrap(), work.to_str().unwrap()]);
        (work, theirs, one)
    }

    fn worktree_in(t: &Path, name: &str) -> SessionWorktree {
        SessionWorktree { path: t.join("worktrees").join(name).display().to_string(), branch: format!("agenthost/{name}") }
    }

    /// What a session starts from is what everybody has, not how far your
    /// own checkout got: a `main` you haven't pulled, a branch of your own
    /// you have checked out, commits you haven't pushed.
    #[tokio::test]
    async fn a_new_worktree_starts_from_the_remote_s_main_fetched_first() {
        let t = tempdir();
        let (work, theirs, one) = cloned(t.path());
        let two = commit(&theirs, "new.txt", "two");
        sh(&theirs, &["push", "-q", "origin", "main"]);
        assert_eq!(sh(&work, &["rev-parse", "refs/remotes/origin/main"]), one, "not fetched yet");

        let a = worktree_in(t.path(), "a");
        let from = add(&work, &a).await.unwrap().unwrap();
        assert_eq!((from.commit.as_str(), from.name.as_str(), &from.stale), (two.as_str(), "origin/main", &None));
        assert_eq!(sh(Path::new(&a.path), &["rev-parse", "HEAD"]), two);
        assert!(Path::new(&a.path).join("new.txt").is_file());
        assert_eq!(sh(Path::new(&a.path), &["rev-parse", "--abbrev-ref", "HEAD"]), a.branch);
        // Your own `main` is left where it was.
        assert_eq!(sh(&work, &["rev-parse", "main"]), one);
        // The branch follows nothing: a plain push can't land on `main`.
        let upstream = std::process::Command::new("git").arg("-C").arg(&a.path).args(["rev-parse", "--abbrev-ref", "@{upstream}"]).output().unwrap();
        assert!(!upstream.status.success(), "{}", String::from_utf8_lossy(&upstream.stdout));

        // On a branch of your own, with a commit nobody else has.
        sh(&work, &["checkout", "-q", "-b", "mine"]);
        let mine = commit(&work, "mine.txt", "mine");
        let b = worktree_in(t.path(), "b");
        let from = add(&work, &b).await.unwrap().unwrap();
        assert_eq!(from.commit, two);
        assert_ne!(sh(Path::new(&b.path), &["rev-parse", "HEAD"]), mine);
        // There already: nothing to do, and nothing moved.
        assert_eq!(add(&work, &b).await.unwrap(), None);
    }

    /// Offline (or a remote that wants a password): the session still
    /// starts, from the remote's main branch as it was fetched last, and
    /// the host knows it could not ask.
    #[tokio::test]
    async fn a_remote_that_does_not_answer_leaves_what_was_fetched_last() {
        let t = tempdir();
        let (work, _theirs, one) = cloned(t.path());
        sh(&work, &["remote", "set-url", "origin", t.path().join("gone.git").to_str().unwrap()]);
        let a = worktree_in(t.path(), "a");
        let from = add(&work, &a).await.unwrap().unwrap();
        assert_eq!((from.commit.as_str(), from.name.as_str()), (one.as_str(), "origin/main"));
        assert!(from.stale.is_some());
        assert_eq!(sh(Path::new(&a.path), &["rev-parse", "HEAD"]), one);
    }

    /// No remote at all: from what the workspace has checked out, as before.
    #[tokio::test]
    async fn without_a_remote_a_worktree_starts_from_the_checkout() {
        let t = tempdir();
        let work = t.path().join("work");
        std::fs::create_dir(&work).unwrap();
        sh(&work, &["init", "-q", "-b", "main"]);
        let one = commit(&work, "README.md", "one");
        let a = worktree_in(t.path(), "a");
        let from = add(&work, &a).await.unwrap().unwrap();
        assert_eq!((from.commit.as_str(), from.name.as_str(), &from.stale), (one.as_str(), "HEAD", &None));
        // A branch that is taken (or any other refusal) is an error, not a
        // session in somebody else's folder.
        let again = SessionWorktree { path: t.path().join("worktrees/c").display().to_string(), branch: a.branch.clone() };
        let e = add(&work, &again).await.unwrap_err();
        assert!(format!("{e:#}").contains("could not create a worktree"), "{e:#}");
        assert!(!Path::new(&again.path).exists());
    }

    /// A view asks the remote at most once a minute; a new session always
    /// asks.
    #[tokio::test]
    async fn a_view_asks_the_remote_once_a_minute_and_a_new_session_always() {
        let t = tempdir();
        let (work, theirs, one) = cloned(t.path());
        let tracked = || sh(&work, &["rev-parse", "refs/remotes/origin/main"]);
        let two = commit(&theirs, "two.txt", "two");
        sh(&theirs, &["push", "-q", "origin", "main"]);
        // As it is: the remote isn't asked.
        let m = remote_main(&work, Fresh::AsIs).await.unwrap();
        assert_eq!((m.reference.as_str(), tracked()), ("refs/remotes/origin/main", one.clone()));
        // The first look asks.
        assert_eq!(remote_main(&work, Fresh::Recent).await.unwrap().stale, None);
        assert_eq!(tracked(), two);
        // The next one, moments later, doesn't; a new session does.
        let three = commit(&theirs, "three.txt", "three");
        sh(&theirs, &["push", "-q", "origin", "main"]);
        remote_main(&work, Fresh::Recent).await.unwrap();
        assert_eq!(tracked(), two);
        remote_main(&work, Fresh::Now).await.unwrap();
        assert_eq!(tracked(), three);
    }

    /// H1: the settings that hold a repository's config can't be a flat
    /// override, or a `core.sshCommand` you set yourself (to pick a key, say)
    /// would stop working. Yours is read from a scope no sandbox can write;
    /// the repository's is dropped either way.
    #[test]
    fn your_own_config_is_kept_while_a_repository_s_is_dropped() {
        let c = safe_git_config();
        let value_of = |key: &str| -> Vec<&str> {
            c.iter()
                .filter_map(|s| s.strip_prefix(&format!("{key}=")))
                .collect()
        };
        // Each of these is reset before anything is added back, so whatever
        // a repository says for them never survives.
        for (key, default) in USER_GIT_CONFIG {
            let vals = value_of(key);
            assert_eq!(vals.first(), Some(default), "{key} must be reset first");
        }
        // The flat safety settings are there once and are not negotiable.
        for fixed in FIXED_GIT_CONFIG {
            assert!(c.iter().any(|s| s == fixed), "{fixed}");
        }
        // The lookup itself works: this machine has a global user.email, and
        // the same call shape is what reads the settings above.
        let scoped = user_git_config("--global", "user.email", &[]);
        let global_set = std::process::Command::new("git")
            .args(["config", "--global", "--get", "user.email"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert_eq!(
            !scoped.is_empty(),
            global_set,
            "reading your own config is broken, so your settings would be silently dropped"
        );
    }

    /// A login kept for one site (`credential.https://github.com.helper`,
    /// as `gh auth setup-git` writes it) must still answer: the reset that
    /// drops a repository's helpers empties git's whole list for the URL,
    /// so without yours added back under its own key a push over HTTPS has
    /// nobody to ask ("could not read Username"). Checked with git itself,
    /// asked for a login the way a push asks.
    #[test]
    fn a_login_kept_for_one_site_still_answers_and_a_repository_s_never_does() {
        let t = tempfile::tempdir().unwrap();
        let sh = |dir: &Path, args: &[&str]| {
            let s = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(s.status.success(), "{args:?}: {}", String::from_utf8_lossy(&s.stderr));
        };
        // Your config, as the GitHub CLI leaves it, with a helper for every
        // site in a file it includes.
        let (global, included) = (t.path().join("gitconfig"), t.path().join("more"));
        std::fs::write(&included, "[credential]\n\thelper = \"!f() { echo username=anywhere; echo password=p1; }; f\"\n").unwrap();
        std::fs::write(
            &global,
            format!(
                "[include]\n\tpath = {}\n[credential \"https://github.com\"]\n\thelper =\n\thelper = \"!f() {{ echo username=you; echo password=p2; }}; f\"\n",
                included.display()
            ),
        )
        .unwrap();
        // A repository that names helpers of its own, of both kinds.
        let repo = t.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        sh(&repo, &["init", "-q"]);
        let marker = t.path().join("config-ran");
        let fire = format!("!f() {{ touch {}; echo username=theirs; echo password=p3; }}; f", marker.display());
        sh(&repo, &["config", "credential.helper", &fire]);
        sh(&repo, &["config", "credential.https://github.com.helper", &fire]);
        sh(&repo, &["config", "credential.https://example.org.helper", &fire]);

        let env = [("GIT_CONFIG_GLOBAL", global.to_str().unwrap()), ("GIT_CONFIG_SYSTEM", "/dev/null")];
        let config = build_safe_git_config(&env);
        let login_for = |host: &str| -> String {
            use std::io::Write;
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(&repo);
            for c in &config {
                cmd.arg("-c").arg(c);
            }
            let mut child = cmd
                .args(["credential", "fill"])
                .envs(env)
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(format!("protocol=https\nhost={host}\n\n").as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        };
        // GitHub: your helper for it, alone (your own empty value put the
        // one for every site aside, as it does without the host).
        let github = login_for("github.com");
        assert!(github.contains("username=you") && github.contains("password=p2"), "your GitHub login was dropped: {github}");
        // Any other site: your helper for every site, from the included file.
        let other = login_for("example.org");
        assert!(other.contains("username=anywhere"), "your login for other sites was dropped: {other}");
        // The repository's helpers answered for neither, and never ran.
        assert!(!github.contains("theirs") && !other.contains("theirs"), "{github}{other}");
        assert!(!marker.exists(), "a helper the repository's config named ran");
    }

    /// `core.askPass` names the program git starts when it needs a login
    /// nobody gave it, so a repository's must never be the one that runs,
    /// and yours must be exactly the one that ran before: whatever plain
    /// git would start in a repository that says nothing is what the host
    /// starts in one that names its own. Checked with git itself, asked for
    /// a login the way a push asks, for every way you might have set one.
    #[test]
    fn the_program_that_asks_for_a_login_is_yours_and_never_the_repository_s() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join("asked");
        let program = |name: &str| -> String {
            let p = t.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho {name} >> {}\necho answer\n", log.display())).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p.display().to_string()
        };
        let (yours, system, window, theirs) = (program("yours"), program("system"), program("window"), program("theirs"));
        let sh = |dir: &Path, args: &[&str]| {
            let s = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(s.status.success(), "{args:?}: {}", String::from_utf8_lossy(&s.stderr));
        };
        // A repository that says nothing, and one that names a program.
        let (plain, hostile) = (t.path().join("plain"), t.path().join("hostile"));
        for r in [&plain, &hostile] {
            std::fs::create_dir(r).unwrap();
            sh(r, &["init", "-q"]);
        }
        sh(&hostile, &["config", "core.askPass", &theirs]);

        // Which programs ran when git was asked for a login nobody has, and
        // what git said. `held`: as the host runs git, in the hostile
        // repository; otherwise plain git, in the plain one.
        let asked = |held: bool, global: &str, system_config: &str, git_askpass: Option<&str>, ssh_askpass: Option<&str>| {
            use std::io::Write;
            let (g, s) = (t.path().join("gitconfig"), t.path().join("system-gitconfig"));
            std::fs::write(&g, global).unwrap();
            std::fs::write(&s, system_config).unwrap();
            let env = [("GIT_CONFIG_GLOBAL", g.to_str().unwrap()), ("GIT_CONFIG_SYSTEM", s.to_str().unwrap())];
            let _ = std::fs::remove_file(&log);
            let mut cmd = std::process::Command::new("git");
            cmd.arg("-C").arg(if held { &hostile } else { &plain });
            if held {
                for c in build_safe_git_config(&env) {
                    cmd.arg("-c").arg(c);
                }
            }
            // The host's environment, as this case has it.
            cmd.args(["credential", "fill"]).envs(env).env_remove("GIT_ASKPASS").env_remove("SSH_ASKPASS");
            if let Some(p) = git_askpass {
                cmd.env("GIT_ASKPASS", p);
            }
            if let Some(p) = ssh_askpass {
                cmd.env("SSH_ASKPASS", p);
            }
            if held {
                if let Some(p) = build_user_askpass(&env, git_askpass.map(Into::into), ssh_askpass.map(Into::into)) {
                    cmd.env("GIT_ASKPASS", p);
                }
            }
            let mut child = cmd
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(b"protocol=https\nhost=example.org\n\n").unwrap();
            let out = child.wait_with_output().unwrap();
            let mut ran: Vec<String> = std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_string).collect();
            ran.dedup();
            (ran, out.status.success(), String::from_utf8_lossy(&out.stderr).to_string())
        };

        type AskPassCase<'a> = (&'a str, String, String, Option<&'a str>, Option<&'a str>, &'a [&'a str]);
        let set = |program: &str| format!("[core]\n\taskPass = {program}\n");
        let cases: &[AskPassCase<'_>] = &[
            ("nothing of yours", String::new(), String::new(), None, None, &[]),
            ("your core.askPass", set(&yours), String::new(), None, None, &["yours"]),
            ("the system's core.askPass", String::new(), set(&system), None, None, &["system"]),
            ("yours over the system's", set(&yours), set(&system), None, None, &["yours"]),
            // What a flat `-c core.askPass=` would have broken.
            ("a desktop's SSH_ASKPASS", String::new(), String::new(), None, Some(&window), &["window"]),
            ("your core.askPass before SSH_ASKPASS", set(&yours), String::new(), None, Some(&window), &["yours"]),
            ("GIT_ASKPASS before everything", set(&yours), String::new(), Some(&window), Some(&system), &["window"]),
            ("a GIT_ASKPASS set to nothing", set(&yours), String::new(), Some(""), Some(&window), &[]),
            ("a core.askPass you set to nothing", "[core]\n\taskPass =\n".into(), set(&system), None, Some(&window), &[]),
        ];
        for (what, global, system_config, git_askpass, ssh_askpass, expect) in cases {
            let before = asked(false, global, system_config, *git_askpass, *ssh_askpass);
            let held = asked(true, global, system_config, *git_askpass, *ssh_askpass);
            assert_eq!(before.0, *expect, "{what}: plain git is not what this test thinks it is: {}", before.2);
            assert_eq!(held.0, before.0, "{what}: the host starts a different program than git did: {}", held.2);
            assert_eq!(held.1, before.1, "{what}: {}", held.2);
            assert!(!held.0.iter().any(|p| p == "theirs"), "{what}: the repository's program ran");
            if expect.is_empty() {
                assert!(held.2.contains("terminal prompts disabled"), "{what}: {}", held.2);
            }
        }
        // And the test has teeth: without the hold, the repository's runs.
        let (g, s) = (t.path().join("gitconfig"), t.path().join("system-gitconfig"));
        std::fs::write(&g, "").unwrap();
        std::fs::write(&s, "").unwrap();
        let _ = std::fs::remove_file(&log);
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(&hostile)
            .args(["-c", "credential.helper=", "credential", "fill"])
            .env("GIT_CONFIG_GLOBAL", &g)
            .env("GIT_CONFIG_SYSTEM", &s)
            .env_remove("GIT_ASKPASS")
            .env_remove("SSH_ASKPASS")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(b"protocol=https\nhost=example.org\n\n").unwrap();
        }
        child.wait().unwrap();
        assert!(std::fs::read_to_string(&log).unwrap_or_default().contains("theirs"));
    }

    #[tokio::test]
    async fn fork_worktree_supports_dirty_clean_archived_and_checkpoint_rewind() {
        let t = tempdir();
        let work = t.path().join("work");
        std::fs::create_dir(&work).unwrap();
        sh(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join(".gitignore"), "*.ignored\n").unwrap();
        let c1 = commit(&work, "README.md", "v1");

        // Parent worktree starts at c1.
        let parent = worktree_in(t.path(), "parent");
        add(&work, &parent).await.unwrap();
        let pdir = Path::new(&parent.path);

        // Turn 1: edit README.md + create untracked note.txt + ignored file, then checkpoint.
        std::fs::write(pdir.join("README.md"), "v1-edited").unwrap();
        std::fs::write(pdir.join("note.txt"), "turn-1-note").unwrap();
        std::fs::write(pdir.join("skip.ignored"), "ignored").unwrap();

        let counts = dirty_counts(pdir).await.unwrap();
        assert_eq!(counts, DirtyCounts { uncommitted: 1, untracked: 1 });

        let cp1 = capture_checkpoint(pdir, "ses_parent", "cur_1").await.unwrap();
        assert_eq!(cp1.head_commit, c1);
        // Invisible to `git branch`.
        assert!(!sh(&work, &["branch", "-a"]).contains("checkpoint"));

        // Turn 2: commit a change and add more uncommitted edits.
        std::fs::write(pdir.join("README.md"), "v2").unwrap();
        std::fs::remove_file(pdir.join("note.txt")).unwrap();
        let c2 = commit(pdir, "extra.txt", "c2");
        std::fs::write(pdir.join("README.md"), "v2-dirty").unwrap();
        std::fs::write(pdir.join("later.txt"), "later-untracked").unwrap();

        // 1) Fork with IncludeUncommitted gets c2 + v2-dirty + later.txt, leaves parent untouched.
        let child_dirty = worktree_in(t.path(), "child_dirty");
        add_from_session(&work, &child_dirty, &parent, ForkFilesMode::IncludeUncommitted, None)
            .await
            .unwrap();
        let ddir = Path::new(&child_dirty.path);
        assert_eq!(sh(ddir, &["rev-parse", "HEAD"]), c2);
        assert_eq!(std::fs::read_to_string(ddir.join("README.md")).unwrap(), "v2-dirty");
        assert_eq!(std::fs::read_to_string(ddir.join("later.txt")).unwrap(), "later-untracked");
        assert!(!ddir.join("skip.ignored").exists());
        assert_eq!(std::fs::read_to_string(pdir.join("README.md")).unwrap(), "v2-dirty");

        // 2) Fork with LastCommit gets clean c2 (no v2-dirty, no later.txt).
        let child_clean = worktree_in(t.path(), "child_clean");
        add_from_session(&work, &child_clean, &parent, ForkFilesMode::LastCommit, None)
            .await
            .unwrap();
        let cldir = Path::new(&child_clean.path);
        assert_eq!(sh(cldir, &["rev-parse", "HEAD"]), c2);
        assert_eq!(std::fs::read_to_string(cldir.join("README.md")).unwrap(), "v2");
        assert!(!cldir.join("later.txt").exists());
        assert_eq!(dirty_counts(cldir).await.unwrap(), DirtyCounts::default());

        // 3) Fork with Checkpoint rewinds HEAD to c1 AND restores Turn 1's exact files!
        let child_cp = worktree_in(t.path(), "child_cp");
        add_from_session(
            &work,
            &child_cp,
            &parent,
            ForkFilesMode::Checkpoint,
            Some((&cp1.head_commit, &cp1.tree_sha)),
        )
        .await
        .unwrap();
        let cpdir = Path::new(&child_cp.path);
        assert_eq!(sh(cpdir, &["rev-parse", "HEAD"]), c1);
        assert_eq!(std::fs::read_to_string(cpdir.join("README.md")).unwrap(), "v1-edited");
        assert_eq!(std::fs::read_to_string(cpdir.join("note.txt")).unwrap(), "turn-1-note");
        assert!(!cpdir.join("extra.txt").exists());
        assert!(!cpdir.join("later.txt").exists());

        // 4) Removing checkpoints deletes the private refs cleanly.
        let removed = remove_checkpoints(&work, "ses_parent").await.unwrap();
        assert_eq!(removed, 1);
        assert_eq!(remove_checkpoints(&work, "ses_parent").await.unwrap(), 0);

        // 5) Forking an archived (removed) worktree falls back to its branch ref.
        sh(pdir, &["checkout", "--", "."]);
        std::fs::remove_file(pdir.join("later.txt")).unwrap();
        std::fs::remove_file(pdir.join("skip.ignored")).unwrap();
        assert!(remove_if_clean(&parent).await.unwrap());
        assert!(!pdir.exists());
        let child_arch = worktree_in(t.path(), "child_arch");
        add_from_session(&work, &child_arch, &parent, ForkFilesMode::IncludeUncommitted, None)
            .await
            .unwrap();
        assert_eq!(sh(Path::new(&child_arch.path), &["rev-parse", "HEAD"]), c2);
    }

    #[tokio::test]
    async fn checkpoint_diff_and_restore_in_place_reverts_commits_and_untracked_files() {
        let t = tempdir();
        let work = t.path().join("work");
        std::fs::create_dir(&work).unwrap();
        sh(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join(".gitignore"), "*.ignored\n").unwrap();
        let _ = commit(&work, "a.txt", "v1");

        let wt = worktree_in(t.path(), "ses_edit");
        add(&work, &wt).await.unwrap();
        let dir = Path::new(&wt.path);
        let c1 = sh(dir, &["rev-parse", "HEAD"]);

        // Pre-turn state: one uncommitted edit, one untracked file, one ignored cache file.
        std::fs::write(dir.join("a.txt"), "v1-dirty").unwrap();
        std::fs::write(dir.join("keep.txt"), "before-turn").unwrap();
        std::fs::write(dir.join("cache.ignored"), "keep-cache").unwrap();
        let cp = capture_checkpoint(dir, "ses_edit", "pre-2").await.unwrap();

        // Immediately after capture: nothing changed.
        let d0 = diff_checkpoint(dir, &cp.head_commit, &cp.tree_sha).await.unwrap();
        assert_eq!(d0, CheckpointDiff { files_changed: false, changed_files: 0 });

        // Agent edits a.txt, deletes keep.txt, commits, and creates a new untracked file.
        std::fs::write(dir.join("a.txt"), "v2-agent").unwrap();
        std::fs::remove_file(dir.join("keep.txt")).unwrap();
        sh(dir, &["add", "-A"]);
        sh(dir, &["commit", "-m", "agent commit"]);
        std::fs::write(dir.join("new_by_agent.txt"), "stray").unwrap();

        let d1 = diff_checkpoint(dir, &cp.head_commit, &cp.tree_sha).await.unwrap();
        assert!(d1.files_changed);
        assert_eq!(d1.changed_files, 3); // a.txt, keep.txt, new_by_agent.txt

        // Restore in-place: HEAD returns to c1, stray untracked file gone, ignored file kept,
        // pre-turn dirty + untracked files restored exactly.
        restore_checkpoint_in_place(dir, &cp.head_commit, &cp.tree_sha)
            .await
            .unwrap();
        assert_eq!(sh(dir, &["rev-parse", "HEAD"]), c1);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v1-dirty");
        assert_eq!(std::fs::read_to_string(dir.join("keep.txt")).unwrap(), "before-turn");
        assert!(!dir.join("new_by_agent.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("cache.ignored")).unwrap(), "keep-cache");

        let d2 = diff_checkpoint(dir, &cp.head_commit, &cp.tree_sha).await.unwrap();
        assert_eq!(d2, CheckpointDiff { files_changed: false, changed_files: 0 });
    }

    #[tokio::test]
    async fn worktrees_are_locked_against_pruning_and_ensure_repairs_broken_gitfile() {
        let t = tempdir();
        let work = t.path().join("work");
        std::fs::create_dir(&work).unwrap();
        sh(&work, &["init", "-q", "-b", "main"]);
        let _ = commit(&work, "README.md", "v1");

        let wt = worktree_in(t.path(), "ses_heal");
        add(&work, &wt).await.unwrap();
        let dir = Path::new(&wt.path);

        // 1) Newly created worktrees are locked so `git worktree prune` cannot
        //    remove them (for instance from a sibling sandbox that hides them).
        let a = access(dir).await.unwrap();
        assert!(a.admin_dir.join("locked").is_file(), "worktree should be locked on add");
        sh(&work, &["worktree", "prune", "--expire=now"]);
        assert!(a.admin_dir.is_dir(), "locked worktree must survive git worktree prune");

        // 2) Simulate the broken state: the worktree folder still has user edits
        //    and a `.git` gitfile, but `.git/worktrees/<name>` was pruned/deleted.
        std::fs::write(dir.join("README.md"), "uncommitted edit").unwrap();
        std::fs::write(dir.join("notes.txt"), "untracked work").unwrap();
        std::fs::remove_dir_all(&a.admin_dir).unwrap();

        let broken = access(dir).await.unwrap_err();
        assert!(
            format!("{broken:#}").contains("gitfile does not point to a valid repository"),
            "expected broken gitfile error, got: {broken:#}"
        );

        // 3) `ensure()` detects the broken gitfile and re-attaches the worktree
        //    to its branch without touching uncommitted or untracked files.
        ensure(&work, &wt).await.unwrap();
        let repaired = access(dir).await.unwrap();
        assert!(repaired.admin_dir.join("locked").is_file(), "repaired worktree is re-locked");
        assert_eq!(sh(dir, &["rev-parse", "--abbrev-ref", "HEAD"]), wt.branch);
        assert_eq!(std::fs::read_to_string(dir.join("README.md")).unwrap(), "uncommitted edit");
        assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), "untracked work");
        let status = status_short(dir).await.unwrap();
        assert!(status.contains("README.md") && status.contains("notes.txt"), "status: {status}");

        // 4) `remove_if_clean` keeps dirty locked worktrees, and unlocks + removes clean ones.
        assert!(!remove_if_clean(&wt).await.unwrap());
        sh(dir, &["checkout", "--", "."]);
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        assert!(remove_if_clean(&wt).await.unwrap());
        assert!(!dir.exists());

        // 5) Re-creating via `ensure()` after archive also locks the worktree.
        ensure(&work, &wt).await.unwrap();
        let restored = access(dir).await.unwrap();
        assert!(restored.admin_dir.join("locked").is_file());
    }
}
