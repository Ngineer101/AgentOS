//! Skills: which of the ones you installed sessions get, and how.
//!
//! A skill is a folder with a `SKILL.md`: instructions an agent loads when a
//! task calls for them, and maybe scripts and reference files. It runs
//! nothing outside the sandbox, but it is text the agent acts on, so one you
//! did not read is a prompt injection you installed yourself, and one that
//! updates itself can become that later.
//!
//! So the host owns the list, as it does for connectors:
//!
//! - **Your skills** (`~/.agents/skills`, where `npx skills add` puts them,
//!   `~/.claude/skills`, `~/.codex/skills`) reach no session until you
//!   approve them. Approving copies the folder into the host's data folder
//!   and records its hash; sessions get that copy, so a later
//!   `npx skills update` changes nothing until you approve what it became.
//!   Once approved, a skill is on by default in every workspace (including new
//!   ones), and can be switched off per workspace or locked on everywhere.
//! - **A project's skills** (`.agents/skills`, `.claude/skills` in its
//!   folder) come with the project: opening a project is trusting it. A
//!   workspace can turn them off.
//!
//! How they reach an agent ([`for_session`]):
//!
//! - Claude Code runs with its settings off, so it loads no skills of its
//!   own. The host builds two plugins for the session, with skills and
//!   nothing else in them (`skills:<name>` from the approved copies,
//!   `project:<name>` copied from the project when the agent starts), next
//!   to the session's temp folder, where the sandbox can read and not write.
//! - Codex reads `~/.agents/skills`, `$CODEX_HOME/skills` and the project's
//!   `.agents/skills` itself and has no setting for another folder. The host
//!   turns off, by path, every skill there that is not approved, on in this
//!   workspace and unchanged since it was approved.
//! - `~/.agents/skills` is hidden from every sandbox (for Codex, the folders
//!   in it that are not on), so an agent can't read a skill off the disk
//!   that it was not given.
//!
//! The host reads skill folders with its own rights, outside any sandbox,
//! and a project's are written by agents. So nothing here follows a link
//! inside a skill: folders are opened one name at a time, never through a
//! link ([`read_tree`]), and a project's skill must be inside the project.

use crate::config::HostConfig;
use crate::ctx::Ctx;
use crate::store::SkillRow;
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::{
    AgentKind, ProjectSkill, Skill, SkillApproveParams, SkillContents, SkillFile, SkillList,
    SkillState, SkillUpdateParams, Workspace, WorkspaceKind,
};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Where skills you installed live, under your home folder, and the name
/// each place has in a skill's id.
pub const ROOTS: &[(&str, &str)] = &[
    ("agents", ".agents/skills"),
    ("claude", ".claude/skills"),
    ("codex", ".codex/skills"),
];

/// The folders a project keeps its skills in.
pub const PROJECT_DIRS: &[&str] = &[".claude/skills", ".agents/skills"];

/// A skill larger than this is not read: it is copied for every session.
const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 32 << 20;
const MAX_DEPTH: usize = 12;
/// A project's skills beyond this many are left out.
const MAX_PROJECT_SKILLS: usize = 200;

/// One file of a skill.
pub struct TreeFile {
    /// From the skill's folder, with `/` between names.
    pub rel: String,
    pub exec: bool,
    pub data: Vec<u8>,
}

/// A skill's folder, read once: what is hashed is what is shown, and what
/// is copied.
pub struct Tree {
    pub files: Vec<TreeFile>,
    /// Links and special files, which are never read.
    pub skipped: usize,
}

fn open_at(dir: Option<&OwnedFd>, name: &OsStr, flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let c = CString::new(name.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let at = dir.map(|d| d.as_raw_fd()).unwrap_or(libc::AT_FDCWD);
    // Never through a link, and never waiting on a pipe someone left there.
    let fd = unsafe { libc::openat(at, c.as_ptr(), flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn stat(fd: &OwnedFd) -> std::io::Result<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(st)
}

fn names_in(dir: &OwnedFd) -> std::io::Result<Vec<OsString>> {
    // A second descriptor: closedir closes the one it is given.
    let dup = open_at(Some(dir), OsStr::new("."), libc::O_RDONLY | libc::O_DIRECTORY)?;
    let d = unsafe { libc::fdopendir(dup.as_raw_fd()) };
    if d.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let _ = dup.into_raw_fd();
    let mut names = vec![];
    loop {
        let e = unsafe { libc::readdir(d) };
        if e.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            names.push(OsString::from_vec(name.to_vec()));
        }
    }
    unsafe { libc::closedir(d) };
    names.sort();
    Ok(names)
}

/// Open the folder `rel` inside `base`, one name at a time and through no
/// link: where it is can't be changed under us by whoever may write there.
fn open_beneath(base: &Path, rel: &Path) -> Result<OwnedFd> {
    let mut fd = open_at(None, base.as_os_str(), libc::O_RDONLY | libc::O_DIRECTORY)
        .with_context(|| format!("open {}", base.display()))?;
    for part in rel.components() {
        match part {
            std::path::Component::Normal(name) => {
                fd = open_at(Some(&fd), name, libc::O_RDONLY | libc::O_DIRECTORY)
                    .with_context(|| format!("open {} in {}", rel.display(), base.display()))?;
            }
            std::path::Component::CurDir => {}
            _ => bail!("{} is not a folder inside {}", rel.display(), base.display()),
        }
    }
    Ok(fd)
}

/// Read every file of the folder `dir`. Links and special files are counted
/// and left out; `.git` is left out.
pub fn read_tree(dir: OwnedFd) -> Result<Tree> {
    fn walk(dir: &OwnedFd, prefix: &str, depth: usize, out: &mut Tree, bytes: &mut u64) -> Result<()> {
        if depth > MAX_DEPTH {
            bail!("its folders are nested more than {MAX_DEPTH} deep");
        }
        for name in names_in(dir)? {
            let Some(n) = name.to_str() else {
                out.skipped += 1;
                continue;
            };
            if depth == 0 && n == ".git" {
                continue;
            }
            let rel = if prefix.is_empty() { n.to_string() } else { format!("{prefix}/{n}") };
            let fd = match open_at(Some(dir), &name, libc::O_RDONLY) {
                Ok(fd) => fd,
                // A link (ELOOP), or something that can't be opened for reading.
                Err(_) => {
                    out.skipped += 1;
                    continue;
                }
            };
            let st = stat(&fd)?;
            match st.st_mode & libc::S_IFMT {
                libc::S_IFDIR => walk(&fd, &rel, depth + 1, out, bytes)?,
                libc::S_IFREG => {
                    *bytes += st.st_size.max(0) as u64;
                    if out.files.len() >= MAX_FILES {
                        bail!("it has more than {MAX_FILES} files");
                    }
                    if *bytes > MAX_BYTES {
                        bail!("it is larger than {} MB", MAX_BYTES >> 20);
                    }
                    use std::io::Read;
                    let mut data = Vec::with_capacity(st.st_size.max(0) as usize);
                    // No more than it said it held: a file growing under us can't fill memory.
                    std::fs::File::from(fd).take(MAX_BYTES + 1).read_to_end(&mut data)?;
                    if data.len() as u64 > MAX_BYTES {
                        bail!("it is larger than {} MB", MAX_BYTES >> 20);
                    }
                    out.files.push(TreeFile { rel, exec: st.st_mode & 0o111 != 0, data });
                }
                _ => out.skipped += 1,
            }
        }
        Ok(())
    }
    let mut tree = Tree { files: vec![], skipped: 0 };
    let mut bytes = 0;
    walk(&dir, "", 0, &mut tree, &mut bytes)?;
    tree.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(tree)
}

/// Read a skill you installed. The folder may itself be a link (a skill your
/// system ships, linked into `~/.agents/skills`); nothing inside it is followed.
fn read_installed(dir: &Path) -> Result<Tree> {
    let real = std::fs::canonicalize(dir).with_context(|| format!("open {}", dir.display()))?;
    read_tree(open_beneath(&real, Path::new(""))?)
}

impl Tree {
    /// Of every file's path, whether it may be run, and what it holds.
    pub fn hash(&self) -> String {
        let mut h = Sha256::new();
        for f in &self.files {
            h.update(f.rel.as_bytes());
            h.update([0, f.exec as u8]);
            h.update((f.data.len() as u64).to_le_bytes());
            h.update(&f.data);
        }
        hex::encode(h.finalize())
    }

    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.data.len() as u64).sum()
    }

    /// The `SKILL.md`, if the folder is a skill.
    pub fn skill_md(&self) -> Option<String> {
        self.files
            .iter()
            .find(|f| f.rel == "SKILL.md")
            .map(|f| String::from_utf8_lossy(&f.data).into_owned())
    }

    /// Write the files into the new folder `dest`.
    pub fn write_to(&self, dest: &Path) -> Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::create_dir_all(dest)?;
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755))?;
        for f in &self.files {
            let path = dest.join(&f.rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            use std::io::Write;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if f.exec { 0o755 } else { 0o644 })
                .open(&path)
                .and_then(|mut file| file.write_all(&f.data))
                .with_context(|| format!("write {}", path.display()))?;
        }
        Ok(())
    }
}

/// The top-level keys of a `SKILL.md`'s front matter. Enough YAML for the
/// names and descriptions skills are written with; a nested value is kept
/// as the text of its lines.
pub fn front_matter(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return map;
    }
    let mut key: Option<String> = None;
    for line in lines {
        if matches!(line.trim_end(), "---" | "...") {
            break;
        }
        let nested = line.starts_with(' ') || line.starts_with('\t');
        if !nested && !line.trim().is_empty() && !line.starts_with('#') {
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim();
                let block = matches!(v, "" | ">" | "|" | ">-" | "|-" | ">+" | "|+");
                let v = v
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                    .unwrap_or(v);
                map.insert(k.trim().to_string(), if block { String::new() } else { v.to_string() });
                key = Some(k.trim().to_string());
                continue;
            }
        }
        if let (true, Some(k)) = (nested, &key) {
            let v = map.entry(k.clone()).or_default();
            if !v.is_empty() {
                v.push(' ');
            }
            v.push_str(line.trim());
        }
    }
    map
}

const SCRIPT_EXTENSIONS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "py", "js", "mjs", "cjs", "ts", "rb", "pl", "php", "lua", "ps1", "bat", "cmd", "exe",
];

fn is_script(f: &TreeFile) -> bool {
    let ext = f.rel.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    f.exec || f.data.starts_with(b"#!") || ext.is_some_and(|e| SCRIPT_EXTENSIONS.contains(&e.as_str()))
}

/// Commands that fetch or install software, as skills write them.
const INSTALLERS: &[&str] = &[
    "npx ", "npm install", "npm i ", "pnpm add", "pnpm dlx", "yarn add", "bunx ", "bun add", "pip install",
    "pipx ", "uvx ", "uv tool install", "cargo install", "go install", "brew install", "apt install",
    "apt-get install", "curl ", "wget ", "git clone",
];

/// What a skill is, for a list and for the person deciding about it.
pub struct Summary {
    pub name: String,
    pub description: String,
    pub hash: String,
    pub files: Vec<SkillFile>,
    pub bytes: u64,
    pub text: String,
    pub warnings: Vec<String>,
}

fn list_some(items: &[String]) -> String {
    let mut s = items.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > 4 {
        s.push_str(&format!(" and {} more", items.len() - 4));
    }
    s
}

pub fn summarize(tree: &Tree, dir_name: &str) -> Result<Summary> {
    let text = tree.skill_md().ok_or_else(|| anyhow!("it has no SKILL.md"))?;
    let fm = front_matter(&text);
    let files: Vec<SkillFile> = tree
        .files
        .iter()
        .map(|f| SkillFile { path: f.rel.clone(), bytes: f.data.len() as u64, script: is_script(f) })
        .collect();
    let mut warnings = vec![];
    let scripts: Vec<String> = files.iter().filter(|f| f.script).map(|f| f.path.clone()).collect();
    if !scripts.is_empty() {
        warnings.push(format!(
            "Includes {} the agent can run, inside the sandbox: {}",
            if scripts.len() == 1 { "a script".to_string() } else { format!("{} scripts", scripts.len()) },
            list_some(&scripts)
        ));
    }
    if let Some(tools) = fm.get("allowed-tools").filter(|t| !t.is_empty()) {
        warnings.push(format!("Lets the agent use these tools without asking while it is in use: {tools}"));
    }
    if fm.contains_key("hooks") {
        warnings.push("Defines hooks: commands that run by themselves while it is in use, inside the sandbox".into());
    }
    let mut installers: Vec<String> = vec![];
    for f in tree.files.iter().filter(|f| f.rel.ends_with(".md")) {
        let body = String::from_utf8_lossy(&f.data);
        for i in INSTALLERS {
            let word = i.trim().to_string();
            if body.contains(i) && !installers.contains(&word) {
                installers.push(word);
            }
        }
    }
    if !installers.is_empty() {
        warnings.push(format!("Tells the agent to download or install software: {}", list_some(&installers)));
    }
    if tree.skipped > 0 {
        warnings.push(format!(
            "{} left out: links and special files are never read",
            if tree.skipped == 1 { "1 entry is".to_string() } else { format!("{} entries are", tree.skipped) }
        ));
    }
    Ok(Summary {
        name: fm.get("name").filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| dir_name.to_string()),
        description: fm.get("description").cloned().unwrap_or_default(),
        hash: tree.hash(),
        bytes: tree.bytes(),
        files,
        text,
        warnings,
    })
}

/// A folder name that can be part of a skill's id and of a path.
fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && !n.starts_with('.')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A skill installed under your home folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub skill_id: String,
    pub root: &'static str,
    pub dir_name: String,
    pub dir: PathBuf,
}

/// The skills installed in [`ROOTS`]: folders with a `SKILL.md`.
pub fn discover(home: &Path) -> Vec<Found> {
    let mut out = vec![];
    for (root, rel) in ROOTS {
        let Ok(rd) = std::fs::read_dir(home.join(rel)) else { continue };
        let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
        names.sort();
        for n in names {
            let dir = home.join(rel).join(&n);
            if valid_name(&n) && dir.join("SKILL.md").is_file() {
                out.push(Found { skill_id: format!("{root}:{n}"), root, dir_name: n, dir });
            }
        }
    }
    out
}

fn split_id(skill_id: &str) -> Option<(&'static str, &str)> {
    let (root, name) = skill_id.split_once(':')?;
    let root = ROOTS.iter().find(|(r, _)| *r == root)?.0;
    valid_name(name).then_some((root, name))
}

/// Where the host keeps the approved copy of a skill: in its data folder,
/// which no sandbox can read.
pub fn snapshot_dir(cfg: &HostConfig, skill_id: &str) -> Option<PathBuf> {
    let (root, name) = split_id(skill_id)?;
    Some(cfg.data_dir.join("skills").join(root).join(name))
}

fn installed_dir(cfg: &HostConfig, skill_id: &str) -> Option<PathBuf> {
    let (root, name) = split_id(skill_id)?;
    let rel = ROOTS.iter().find(|(r, _)| *r == root)?.1;
    Some(cfg.home_dir.join(rel).join(name))
}

/// The repositories `npx skills` installed skills from, by folder name.
fn lock_sources(home: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(home.join(".agents/.skill-lock.json")) else { return out };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return out };
    if let Some(skills) = v["skills"].as_object() {
        for (name, s) in skills {
            if let Some(src) = s["source"].as_str().filter(|s| !s.is_empty() && s.len() < 200) {
                out.insert(name.clone(), src.to_string());
            }
        }
    }
    out
}

fn tilde(home: &Path, p: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

fn describe(cfg: &HostConfig, f: &Found, row: Option<&SkillRow>, sources: &BTreeMap<String, String>) -> Skill {
    let mut s = Skill {
        skill_id: f.skill_id.clone(),
        name: f.dir_name.clone(),
        description: String::new(),
        path: tilde(&cfg.home_dir, &f.dir),
        source: (f.root == "agents").then(|| sources.get(&f.dir_name).cloned()).flatten(),
        state: if row.is_some() { SkillState::Changed } else { SkillState::New },
        everywhere: row.is_some_and(|r| r.everywhere),
        files: 0,
        bytes: 0,
        warnings: vec![],
        approved_at: row.map(|r| r.approved_at),
        problem: None,
    };
    match read_installed(&f.dir).and_then(|t| summarize(&t, &f.dir_name)) {
        Ok(sum) => {
            if row.is_some_and(|r| r.hash == sum.hash) {
                s.state = SkillState::Approved;
            }
            s.name = sum.name;
            s.description = sum.description;
            s.files = sum.files.len() as u32;
            s.bytes = sum.bytes;
            s.warnings = sum.warnings;
        }
        Err(e) => s.problem = Some(format!("{e:#}")),
    }
    s
}

/// Every skill installed for you, and every approved one that no longer is.
pub fn list(ctx: &Ctx) -> Result<Vec<Skill>> {
    let cfg = &ctx.cfg;
    let rows = ctx.store.skill_list()?;
    let sources = lock_sources(&cfg.home_dir);
    let found = discover(&cfg.home_dir);
    let mut out: Vec<Skill> = found
        .iter()
        .map(|f| describe(cfg, f, rows.iter().find(|r| r.skill_id == f.skill_id), &sources))
        .collect();
    for r in rows.iter().filter(|r| !found.iter().any(|f| f.skill_id == r.skill_id)) {
        let Some((_, name)) = split_id(&r.skill_id) else { continue };
        let mut s = Skill {
            skill_id: r.skill_id.clone(),
            name: name.to_string(),
            description: String::new(),
            path: installed_dir(cfg, &r.skill_id).map(|p| tilde(&cfg.home_dir, &p)).unwrap_or_default(),
            source: None,
            state: SkillState::Missing,
            everywhere: r.everywhere,
            files: 0,
            bytes: 0,
            warnings: vec![],
            approved_at: Some(r.approved_at),
            problem: None,
        };
        if let Some(sum) = snapshot_dir(cfg, &r.skill_id)
            .and_then(|d| read_installed(&d).ok())
            .and_then(|t| summarize(&t, name).ok())
        {
            s.name = sum.name;
            s.description = sum.description;
            s.files = sum.files.len() as u32;
            s.bytes = sum.bytes;
            s.warnings = sum.warnings;
        }
        out.push(s);
    }
    Ok(out)
}

fn one(ctx: &Ctx, skill_id: &str) -> Result<Skill, RpcError> {
    list(ctx)
        .map_err(|e| RpcError::internal(format!("{e:#}")))?
        .into_iter()
        .find(|s| s.skill_id == skill_id)
        .ok_or_else(|| RpcError::not_found(format!("no skill {skill_id}")))
}

fn read_for(ctx: &Ctx, skill_id: &str) -> Result<(Tree, Summary), RpcError> {
    let (_, name) = split_id(skill_id).ok_or_else(|| RpcError::not_found(format!("no skill {skill_id}")))?;
    let dir = installed_dir(&ctx.cfg, skill_id).filter(|d| d.join("SKILL.md").is_file()).ok_or_else(|| {
        RpcError::not_found(format!("{skill_id} is not installed on this computer any more"))
    })?;
    let tree = read_installed(&dir).map_err(|e| RpcError::invalid_params(format!("{skill_id} can't be used: {e:#}")))?;
    let sum = summarize(&tree, name).map_err(|e| RpcError::invalid_params(format!("{skill_id} can't be used: {e:#}")))?;
    Ok((tree, sum))
}

/// What approving `skill_id` would hand to agents, as it is installed now.
pub fn read(ctx: &Ctx, skill_id: &str) -> Result<SkillContents, RpcError> {
    let (_, sum) = read_for(ctx, skill_id)?;
    Ok(SkillContents { skill_id: skill_id.to_string(), hash: sum.hash, text: sum.text, files: sum.files, warnings: sum.warnings })
}

/// Approve a skill as it was shown: the folder is read once, and that is
/// what is compared with the hash the reviewer saw and what is kept.
pub fn approve(ctx: &Ctx, p: SkillApproveParams) -> Result<Skill, RpcError> {
    let internal = |e: anyhow::Error| RpcError::internal(format!("{e:#}"));
    let (tree, sum) = read_for(ctx, &p.skill_id)?;
    if sum.hash != p.hash {
        return Err(RpcError::invalid_params(format!(
            "{} changed after it was shown; look at it again before approving",
            p.skill_id
        )));
    }
    let dest = snapshot_dir(&ctx.cfg, &p.skill_id).ok_or_else(|| RpcError::not_found("no such skill"))?;
    let fresh = dest.with_extension("new");
    let _ = std::fs::remove_dir_all(&fresh);
    tree.write_to(&fresh).map_err(internal)?;
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&fresh, &dest).map_err(|e| internal(e.into()))?;
    ctx.store.skill_approve(&p.skill_id, &sum.hash, p.everywhere).map_err(internal)?;
    ctx.audit.log(
        "skill.approved",
        json!({"skill_id": p.skill_id, "hash": sum.hash, "files": sum.files.len(), "everywhere": p.everywhere}),
    );
    one(ctx, &p.skill_id)
}

pub fn update(ctx: &Ctx, p: SkillUpdateParams) -> Result<Skill, RpcError> {
    let changed = ctx
        .store
        .skill_set_everywhere(&p.skill_id, p.everywhere)
        .map_err(|e| RpcError::internal(format!("{e:#}")))?;
    if !changed {
        return Err(RpcError::not_found(format!("{} is not approved", p.skill_id)));
    }
    ctx.audit.log("skill.updated", json!({"skill_id": p.skill_id, "everywhere": p.everywhere}));
    one(ctx, &p.skill_id)
}

/// Take a skill's approval back: its copy goes, and no workspace has it on.
pub fn revoke(ctx: &Ctx, skill_id: &str) -> Result<(), RpcError> {
    let removed = ctx.store.skill_remove(skill_id).map_err(|e| RpcError::internal(format!("{e:#}")))?;
    if !removed {
        return Err(RpcError::not_found(format!("{skill_id} is not approved")));
    }
    if let Some(d) = snapshot_dir(&ctx.cfg, skill_id) {
        let _ = std::fs::remove_dir_all(d);
    }
    ctx.audit.log("skill.revoked", json!({"skill_id": skill_id}));
    Ok(())
}

/// Check a workspace's list of skills to turn on: each must be approved.
pub fn check_enabled(ctx: &Ctx, ids: &[String]) -> Result<(), RpcError> {
    for id in ids {
        if ctx.store.skill_get(id).map_err(|e| RpcError::internal(format!("{e:#}")))?.is_none() {
            return Err(RpcError::not_found(format!("{id} is not an approved skill")));
        }
    }
    Ok(())
}

/// A skill in a project's folder.
pub struct ProjectFound {
    pub name: String,
    /// Its folder, from `root`, with links resolved.
    pub rel: PathBuf,
    /// As the project names it, from `cwd`: `.claude/skills/release`.
    pub shown: String,
    /// The `SKILL.md` as agents that find skills themselves would name it.
    pub skill_md: PathBuf,
}

/// The skills a project keeps: in [`PROJECT_DIRS`] of `cwd` and of each
/// folder above it up to `root` (the repository's top, or `cwd` itself).
/// Nearest first; a name is taken by the first skill found with it. A skill
/// whose folder is a link is read where it points, if that is inside `root`.
pub fn project_skills(root: &Path, cwd: &Path) -> Vec<ProjectFound> {
    let (Ok(root), Ok(cwd)) = (std::fs::canonicalize(root), std::fs::canonicalize(cwd)) else { return vec![] };
    let mut out: Vec<ProjectFound> = vec![];
    let mut seen: Vec<PathBuf> = vec![];
    for dir in cwd.ancestors().take_while(|d| d.starts_with(&root)) {
        for rel in PROJECT_DIRS {
            let skills = dir.join(rel);
            let Ok(rd) = std::fs::read_dir(&skills) else { continue };
            let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            names.sort();
            for n in names {
                if !valid_name(&n) || out.len() >= MAX_PROJECT_SKILLS {
                    continue;
                }
                let Ok(real) = std::fs::canonicalize(skills.join(&n)) else { continue };
                // Not a link out of the project: the host reads this with your rights.
                let Ok(inside) = real.strip_prefix(&root) else {
                    tracing::warn!(skill = %skills.join(&n).display(), "a project skill that links outside the project is left out");
                    continue;
                };
                if !real.join("SKILL.md").is_file() || seen.contains(&real) || out.iter().any(|f| f.name == n) {
                    continue;
                }
                seen.push(real.clone());
                let shown = skills.join(&n);
                out.push(ProjectFound {
                    name: n.clone(),
                    rel: inside.to_path_buf(),
                    shown: shown.strip_prefix(&cwd).unwrap_or(&shown).display().to_string(),
                    skill_md: shown.join("SKILL.md"),
                });
            }
        }
    }
    out
}

/// A workspace's own skills, for its settings.
pub fn project_list(w: &Workspace) -> Vec<ProjectSkill> {
    if w.kind == WorkspaceKind::Scratch {
        return vec![];
    }
    let root = Path::new(&w.path);
    project_skills(root, root)
        .into_iter()
        .filter_map(|f| {
            let tree = open_beneath(&std::fs::canonicalize(root).ok()?, &f.rel).and_then(read_tree).ok()?;
            let sum = summarize(&tree, &f.name).ok()?;
            Some(ProjectSkill { name: sum.name, description: sum.description, path: f.shown, warnings: sum.warnings })
        })
        .collect()
}

pub fn list_for(ctx: &Ctx, workspace_id: Option<&str>) -> Result<SkillList, RpcError> {
    let internal = |e: anyhow::Error| RpcError::internal(format!("{e:#}"));
    let project = match workspace_id {
        Some(id) => {
            let w = ctx.store.workspace_get(id).map_err(internal)?.ok_or_else(|| RpcError::not_found("no such workspace"))?;
            project_list(&w)
        }
        None => vec![],
    };
    Ok(SkillList { skills: list(ctx).map_err(internal)?, project })
}

/// What a starting agent gets.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SessionSkills {
    /// Claude Code: plugin folders holding the session's skills.
    pub plugins: Vec<PathBuf>,
    /// Codex: `SKILL.md` files of skills to turn off.
    pub codex_off: Vec<PathBuf>,
    /// Folders the sandbox hides.
    pub deny_read: Vec<PathBuf>,
    /// The skills the session has, for the log.
    pub names: Vec<String>,
}

fn write_plugin(dir: &Path, name: &str, what: &str, skills: &[(String, Tree)]) -> Result<()> {
    for (skill, tree) in skills {
        tree.write_to(&dir.join("skills").join(skill))?;
    }
    std::fs::create_dir_all(dir.join(".claude-plugin"))?;
    std::fs::write(
        dir.join(".claude-plugin/plugin.json"),
        serde_json::to_vec_pretty(&json!({"name": name, "description": what, "version": "1.0.0"}))?,
    )?;
    Ok(())
}

/// Every `SKILL.md` under `dir`, links not followed.
fn skill_mds(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            skill_mds(&e.path(), depth + 1, out);
        } else if e.file_name() == "SKILL.md" {
            out.push(e.path());
        }
    }
}

/// Turn off a skill folder for Codex: its `SKILL.md` files, named both as
/// they are found and where they really are (Codex has shown either).
fn codex_turn_off(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut found = vec![];
    skill_mds(dir, 0, &mut found);
    if let Ok(real) = std::fs::canonicalize(dir) {
        if real != dir {
            skill_mds(&real, 0, &mut found);
        }
    }
    out.extend(found);
}

/// Decide what the agent starting in `cwd` gets, and prepare it.
///
/// `stored` is the workspace as saved (its skill settings); `cwd` is where
/// the session works and `root` the top of its repository (or `cwd`).
/// `cfg_dir` is the session's folder for host-written configuration,
/// readable in the sandbox and not writable. A skill that can't be read is
/// left out and logged: it never stops a session from starting.
pub fn for_session(
    ctx: &Ctx,
    kind: AgentKind,
    codex_home: &Path,
    stored: &Workspace,
    cwd: &Path,
    root: &Path,
    cfg_dir: &Path,
) -> SessionSkills {
    let cfg = &ctx.cfg;
    let home = &cfg.home_dir;
    let mut out = SessionSkills::default();
    let shared = home.join(ROOTS[0].1);
    let rows: Vec<SkillRow> = ctx
        .store
        .skill_list()
        .unwrap_or_else(|e| {
            tracing::error!("read approved skills: {e:#}");
            vec![]
        })
        .into_iter()
        .filter(|r| r.everywhere || stored.skills.enabled.contains(&r.skill_id))
        .collect();
    let project = if stored.skills.project && stored.kind != WorkspaceKind::Scratch {
        project_skills(root, cwd)
    } else {
        vec![]
    };

    let plugins = cfg_dir.join("plugins");
    let _ = std::fs::remove_dir_all(&plugins);
    match kind {
        AgentKind::Claude => {
            out.deny_read.push(shared);
            let mut yours: Vec<(String, Tree)> = vec![];
            for r in &rows {
                let Some((_, name)) = split_id(&r.skill_id) else { continue };
                let tree = snapshot_dir(cfg, &r.skill_id)
                    .ok_or_else(|| anyhow!("no folder"))
                    .and_then(|d| read_installed(&d));
                match tree {
                    // The copy is the host's own; a hash that differs means it was damaged.
                    Ok(t) if t.hash() == r.hash && !yours.iter().any(|(n, _)| n == name) => yours.push((name.to_string(), t)),
                    Ok(_) => tracing::warn!(skill = %r.skill_id, "an approved skill is left out: its copy is not what was approved, or another skill has its name"),
                    Err(e) => tracing::warn!(skill = %r.skill_id, "an approved skill is left out: {e:#}"),
                }
            }
            let mut theirs: Vec<(String, Tree)> = vec![];
            if let Ok(real_root) = std::fs::canonicalize(root) {
                for f in &project {
                    match open_beneath(&real_root, &f.rel).and_then(read_tree) {
                        Ok(t) if t.skill_md().is_some() => theirs.push((f.name.clone(), t)),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(skill = %f.shown, "a project skill is left out: {e:#}"),
                    }
                }
            }
            for (name, what, skills) in [
                ("skills", "Skills you approved in AgentOS", &yours),
                ("project", "This project's own skills", &theirs),
            ] {
                if skills.is_empty() {
                    continue;
                }
                let dir = plugins.join(name);
                match write_plugin(&dir, name, what, skills) {
                    Ok(()) => {
                        out.names.extend(skills.iter().map(|(n, _)| format!("{name}:{n}")));
                        out.plugins.push(dir);
                    }
                    Err(e) => tracing::error!("write the session's {name} skills: {e:#}"),
                }
            }
        }
        AgentKind::Codex => {
            // On here: approved, turned on, installed where Codex looks, and
            // still what was approved.
            let current = |f: &Found| {
                rows.iter().any(|r| r.skill_id == f.skill_id)
                    && read_installed(&f.dir).is_ok_and(|t| rows.iter().any(|r| r.skill_id == f.skill_id && r.hash == t.hash()))
            };
            let on: Vec<Found> = discover(home).into_iter().filter(|f| f.root != "claude" && current(f)).collect();
            let mut places = vec![shared.clone(), home.join(".codex/skills")];
            if !places.contains(&codex_home.join("skills")) {
                places.push(codex_home.join("skills"));
            }
            for place in &places {
                let Ok(rd) = std::fs::read_dir(place) else { continue };
                for e in rd.flatten() {
                    let dir = e.path();
                    // Codex's own skills live in a dot folder of its home.
                    if e.file_name().to_string_lossy().starts_with('.') || on.iter().any(|f| f.dir == dir) {
                        continue;
                    }
                    codex_turn_off(&dir, &mut out.codex_off);
                    // A real folder can be hidden too; a link's target is somewhere else.
                    if place == &shared && e.file_type().is_ok_and(|t| t.is_dir()) {
                        out.deny_read.push(dir);
                    }
                }
            }
            out.names.extend(on.iter().map(|f| f.dir_name.clone()));
            if stored.skills.project {
                // Codex reads `.agents/skills`, not Claude Code's folder.
                out.names.extend(project.iter().filter(|f| f.rel.starts_with(".agents/skills")).map(|f| format!("project:{}", f.name)));
            } else if let (Ok(root), Ok(cwd)) = (std::fs::canonicalize(root), std::fs::canonicalize(cwd)) {
                for dir in cwd.ancestors().take_while(|d| d.starts_with(&root)) {
                    for rel in [".agents/skills", ".codex/skills"] {
                        codex_turn_off(&dir.join(rel), &mut out.codex_off);
                    }
                }
            }
            out.codex_off.sort();
            out.codex_off.dedup();
        }
        _ => out.deny_read.push(shared),
    }
    out
}
