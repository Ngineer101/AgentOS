//! A session's files and what it changed (`session.changes`,
//! `session.files`, `session.file_read`), read only.
//!
//! Git runs here as it does for worktrees: on the host, outside any sandbox,
//! with nothing from the repository run (see [`worktree::git_command`]), and
//! no external diff or text conversion programs either. Files are read only
//! from inside the session's folder: a path, or a link, that leaves it is
//! refused.

use crate::ctx::Ctx;
use crate::worktree;
use agenthost_proto::*;
use std::path::{Component, Path, PathBuf};

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError::internal(e.to_string())
}

/// Where a session's files are.
pub enum Source {
    /// A folder on disk; `git` when it is in a repository.
    Dir { root: PathBuf, git: bool },
    /// Commits of the repository at `repo`, without a folder: the session's
    /// branch (`refs/heads/…`) once its worktree was removed when it was
    /// archived, or what a new session starts from while its worktree is
    /// still being checked out.
    Rev { repo: PathBuf, rev: String },
}

/// `git -C dir args`, its output as it came.
async fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = worktree::git_command(dir, args).output().await.map_err(|e| format!("could not run git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("git {} failed", args.first().copied().unwrap_or("")) } else { err });
    }
    Ok(out.stdout)
}

async fn git_line(dir: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&git(dir, args).await?).trim().to_string())
}

fn session_and_workspace(ctx: &Ctx, session_id: &str) -> Result<(Session, Workspace), RpcError> {
    let s = ctx.store.session_get(session_id).map_err(internal)?.ok_or_else(|| RpcError::not_found("no such session"))?;
    let w = ctx.store.workspace_get(&s.workspace_id).map_err(internal)?.ok_or_else(|| RpcError::not_found("the session's workspace is gone"))?;
    Ok((s, w))
}

async fn source(ctx: &Ctx, s: &Session, w: &Workspace) -> Source {
    if w.kind == WorkspaceKind::Scratch {
        return Source::Dir { root: crate::session::scratch_folder(ctx, &s.session_id), git: false };
    }
    if let Some(wt) = &s.worktree {
        let root = PathBuf::from(&wt.path);
        if root.join(".git").exists() {
            return Source::Dir { root, git: true };
        }
        let repo = PathBuf::from(&w.path);
        if not_made_yet(&repo, s, wt).await {
            return Source::Rev { rev: start_point(&repo).await.0, repo };
        }
        return Source::Rev { repo, rev: format!("refs/heads/{}", wt.branch) };
    }
    let root = PathBuf::from(&w.path);
    let git = git_line(&root, &["rev-parse", "--is-inside-work-tree"]).await.is_ok_and(|v| v == "true");
    Source::Dir { root, git }
}

/// Whether a session without its folder is a new one whose worktree the
/// host has named but not made yet (see [`worktree::add`]): it has yet to
/// start, and its branch isn't there either. (A session coming back from
/// the archive is starting too, but has its branch.)
async fn not_made_yet(repo: &Path, s: &Session, wt: &SessionWorktree) -> bool {
    matches!(s.state, SessionState::Created | SessionState::Starting)
        && git_line(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}^{{commit}}", wt.branch)]).await.is_err()
}

/// What a session that is still starting will have in its folder: the
/// remote's main branch as it was fetched last (the rev, and its name as
/// `session.changes` gives it), else what the workspace has checked out.
async fn start_point(repo: &Path) -> (String, Option<String>) {
    match worktree::remote_main(repo, worktree::Fresh::AsIs).await {
        Some(m) => (m.reference.clone(), Some(m.reference.trim_start_matches("refs/remotes/").to_string())),
        None => ("HEAD".into(), None),
    }
}

pub async fn changes(ctx: &Ctx, session_id: &str) -> Result<SessionChanges, RpcError> {
    let (s, w) = session_and_workspace(ctx, session_id)?;
    let Some(wt) = &s.worktree else {
        return Err(RpcError::invalid_state("this session has no branch of its own to compare"));
    };
    let dir = PathBuf::from(&wt.path);
    let live = dir.join(".git").exists();
    let repo = Path::new(&w.path);
    if !live && not_made_yet(repo, &s, wt).await {
        // Nothing yet: its worktree is still being checked out.
        let (rev, against) = start_point(repo).await;
        let base = git_line(repo, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).await.map_err(|_| RpcError::invalid_state("the workspace has no commit to compare with"))?;
        return Ok(SessionChanges { branch: wt.branch.clone(), base, against, patch: String::new(), truncated: false });
    }
    changes_of(repo, live.then_some(dir.as_path()), &wt.branch).await.map_err(RpcError::invalid_state)
}

/// What `branch` changed since it left the remote's main branch (fetched
/// first, so a stale local `main` doesn't matter), which is what a pull
/// request from it shows. A repository without a remote compares with the
/// branch `repo` has checked out. With its `worktree`, uncommitted work and
/// untracked files count too.
pub async fn changes_of(repo: &Path, worktree: Option<&Path>, branch: &str) -> Result<SessionChanges, String> {
    let against = worktree::remote_main(repo, worktree::Fresh::Recent).await.map(|m| m.reference);
    let theirs = git_line(repo, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", against.as_deref().unwrap_or("HEAD"))]).await.map_err(|_| "the workspace has no commit to compare with".to_string())?;
    let against = against.map(|r| r.trim_start_matches("refs/remotes/").to_string());
    let (dir, head) = match worktree {
        Some(d) => (d, "HEAD".to_string()),
        None => (repo, format!("refs/heads/{branch}")),
    };
    let base = git_line(dir, &["merge-base", &head, &theirs]).await.map_err(|_| format!("{branch} shares no history with {}", against.as_deref().unwrap_or("the workspace's branch")))?;
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M", &base];
    if worktree.is_none() {
        args.push(&head);
    }
    args.push("--");
    let mut patch = String::from_utf8_lossy(&git(dir, &args).await?).into_owned();
    let mut truncated = false;
    if patch.len() > CHANGES_MAX_BYTES {
        // Whole files only: cut where the last one that fits ends.
        let mut cut = CHANGES_MAX_BYTES;
        while !patch.is_char_boundary(cut) {
            cut -= 1;
        }
        let end = patch[..cut].rfind("\ndiff --git ").map(|i| i + 1).unwrap_or(0);
        patch.truncate(end);
        truncated = true;
    }
    if let (Some(dir), false) = (worktree, truncated) {
        let out = git(dir, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
        for p in out.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            let Ok(p) = std::str::from_utf8(p) else { continue };
            let Some(one) = added_file_patch(dir, p) else { continue };
            if patch.len() + one.len() > CHANGES_MAX_BYTES {
                truncated = true;
                break;
            }
            patch.push_str(&one);
        }
    }
    Ok(SessionChanges { branch: branch.to_string(), base, against, patch, truncated })
}

/// A path as `git diff` writes it in a header: quoted when it must be.
fn quoted(prefix: &str, path: &str) -> String {
    if !path.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\' || b == 0x7f) {
        return format!("{prefix}{path}");
    }
    let mut s = format!("\"{prefix}");
    for c in path.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => s.push_str(&format!("\\{:03o}", c as u32)),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

/// A file git doesn't track yet, as the patch that adds it. `None` for
/// anything that isn't a plain file (links are not followed).
fn added_file_patch(root: &Path, path: &str) -> Option<String> {
    let full = root.join(path);
    let meta = std::fs::symlink_metadata(&full).ok()?;
    if !meta.is_file() {
        return None;
    }
    let (a, b) = (quoted("a/", path), quoted("b/", path));
    let mut out = format!("diff --git {a} {b}\nnew file mode 100644\n");
    let text = if meta.len() as usize > FILE_READ_MAX_BYTES { None } else { std::fs::read(&full).ok().and_then(|d| if d.contains(&0) { None } else { String::from_utf8(d).ok() }) };
    let Some(text) = text else {
        out.push_str(&format!("Binary files /dev/null and {b} differ\n"));
        return Some(out);
    };
    if text.is_empty() {
        return Some(out);
    }
    let lines = text.split_inclusive('\n').count();
    out.push_str(&format!("--- /dev/null\n+++ {b}\n@@ -0,0 +1{} @@\n", if lines == 1 { String::new() } else { format!(",{lines}") }));
    for line in text.split_inclusive('\n') {
        out.push('+');
        out.push_str(line);
    }
    if !text.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
    Some(out)
}

pub async fn list(ctx: &Ctx, session_id: &str) -> Result<SessionFiles, RpcError> {
    let (s, w) = session_and_workspace(ctx, session_id)?;
    list_of(source(ctx, &s, &w).await).await.map_err(RpcError::invalid_state)
}

pub async fn list_of(src: Source) -> Result<SessionFiles, String> {
    let out = match src {
        Source::Dir { root, git: true } => git(&root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).await?,
        Source::Rev { repo, rev } => git(&repo, &["ls-tree", "-r", "-z", "--name-only", &rev]).await.map_err(|_| "this session's folder and branch are gone".to_string())?,
        Source::Dir { root, git: false } => {
            return tokio::task::spawn_blocking(move || walk(&root)).await.map_err(|e| e.to_string());
        }
    };
    let mut files: Vec<String> = out.split(|b| *b == 0).filter(|p| !p.is_empty()).filter_map(|p| std::str::from_utf8(p).ok().map(str::to_string)).collect();
    files.sort();
    files.dedup();
    let truncated = files.len() > FILES_MAX;
    files.truncate(FILES_MAX);
    Ok(SessionFiles { files, truncated })
}

/// Every file under `root`, without `.git` and without following links.
fn walk(root: &Path) -> SessionFiles {
    let mut files = Vec::new();
    let mut truncated = false;
    let mut dirs = vec![PathBuf::new()];
    'all: while let Some(rel) = dirs.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            let Ok(ty) = e.file_type() else { continue };
            let path = if rel.as_os_str().is_empty() { PathBuf::from(name) } else { rel.join(name) };
            if ty.is_dir() {
                if name != ".git" {
                    dirs.push(path);
                }
            } else if ty.is_file() || ty.is_symlink() {
                if files.len() == FILES_MAX {
                    truncated = true;
                    break 'all;
                }
                files.push(path.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files.sort();
    SessionFiles { files, truncated }
}

pub async fn read(ctx: &Ctx, p: SessionFileReadParams) -> Result<SessionFile, RpcError> {
    let (s, w) = session_and_workspace(ctx, &p.session_id)?;
    read_of(source(ctx, &s, &w).await, &p.path).await
}

fn validate_rel_path(path: &str) -> Result<&Path, RpcError> {
    let rel = Path::new(path);
    if path.is_empty() || path.contains('\0') || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(RpcError::invalid_params("path must be a file inside the session's folder"));
    }
    Ok(rel)
}

async fn resolve_local_file(root: &Path, rel: &Path) -> Result<(PathBuf, std::fs::Metadata), RpcError> {
    let gone = || RpcError::not_found("no such file");
    let root = tokio::fs::canonicalize(root).await.map_err(|_| gone())?;
    // Links resolve first, so one that points out of the folder is refused.
    let full = tokio::fs::canonicalize(root.join(rel)).await.map_err(|_| gone())?;
    if !full.starts_with(&root) {
        return Err(RpcError::invalid_params("that path leads outside the session's folder"));
    }
    let meta = tokio::fs::metadata(&full).await.map_err(|_| gone())?;
    if !meta.is_file() {
        return Err(RpcError::invalid_params("not a file"));
    }
    Ok((full, meta))
}

pub async fn read_of(src: Source, path: &str) -> Result<SessionFile, RpcError> {
    let rel = validate_rel_path(path)?;
    let (size, mut data) = match src {
        Source::Dir { root, .. } => {
            let (full, meta) = resolve_local_file(&root, rel).await?;
            use tokio::io::AsyncReadExt;
            let f = tokio::fs::File::open(&full).await.map_err(|_| RpcError::not_found("no such file"))?;
            let mut data = Vec::new();
            f.take(FILE_READ_MAX_BYTES as u64 + 1).read_to_end(&mut data).await.map_err(internal)?;
            (meta.len().max(data.len() as u64), data)
        }
        Source::Rev { repo, rev } => {
            let data = git(&repo, &["cat-file", "blob", &format!("{rev}:{path}")]).await.map_err(|_| RpcError::not_found("no such file"))?;
            (data.len() as u64, data)
        }
    };
    let truncated = data.len() > FILE_READ_MAX_BYTES;
    data.truncate(FILE_READ_MAX_BYTES);
    let text = if data.contains(&0) {
        None
    } else {
        match String::from_utf8(data) {
            Ok(t) => Some(t),
            // The cut may have landed inside a character.
            Err(e) if truncated && e.utf8_error().valid_up_to() + 4 > e.as_bytes().len() => {
                let n = e.utf8_error().valid_up_to();
                let mut d = e.into_bytes();
                d.truncate(n);
                String::from_utf8(d).ok()
            }
            Err(_) => None,
        }
    };
    Ok(SessionFile {
        path: path.to_string(),
        size,
        text,
        truncated,
        mime: Some(guess_mime(path).to_string()),
    })
}

pub async fn read_bytes(ctx: &Ctx, p: SessionFileReadBytesParams) -> Result<SessionFileBytes, RpcError> {
    let (s, w) = session_and_workspace(ctx, &p.session_id)?;
    read_bytes_of(source(ctx, &s, &w).await, &p.path, p.offset, p.max_bytes).await
}

pub async fn read_bytes_of(
    src: Source,
    path: &str,
    offset: u64,
    max_bytes: Option<usize>,
) -> Result<SessionFileBytes, RpcError> {
    use base64::Engine as _;
    let rel = validate_rel_path(path)?;
    let chunk_len = max_bytes.unwrap_or(FILE_READ_BYTES_CHUNK).clamp(1, FILE_READ_BYTES_CHUNK);
    let (size, chunk) = match src {
        Source::Dir { root, .. } => {
            let (full, meta) = resolve_local_file(&root, rel).await?;
            let size = meta.len();
            if size > FILE_READ_BINARY_MAX_BYTES {
                return Err(RpcError::invalid_params(format!(
                    "file is larger than {} MB",
                    FILE_READ_BINARY_MAX_BYTES / (1024 * 1024)
                )));
            }
            if offset >= size {
                (size, Vec::new())
            } else {
                use tokio::io::{AsyncReadExt, AsyncSeekExt};
                let mut f = tokio::fs::File::open(&full).await.map_err(|_| RpcError::not_found("no such file"))?;
                f.seek(std::io::SeekFrom::Start(offset)).await.map_err(internal)?;
                let mut buf = Vec::with_capacity(chunk_len.min((size - offset) as usize));
                f.take(chunk_len as u64).read_to_end(&mut buf).await.map_err(internal)?;
                (size, buf)
            }
        }
        Source::Rev { repo, rev } => {
            let spec = format!("{rev}:{path}");
            let size: u64 = git_line(&repo, &["cat-file", "-s", &spec])
                .await
                .map_err(|_| RpcError::not_found("no such file"))?
                .parse()
                .map_err(internal)?;
            if size > FILE_READ_BINARY_MAX_BYTES {
                return Err(RpcError::invalid_params(format!(
                    "file is larger than {} MB",
                    FILE_READ_BINARY_MAX_BYTES / (1024 * 1024)
                )));
            }
            if offset >= size {
                (size, Vec::new())
            } else {
                let data = git(&repo, &["cat-file", "blob", &spec])
                    .await
                    .map_err(|_| RpcError::not_found("no such file"))?;
                let start = (offset as usize).min(data.len());
                let end = start.saturating_add(chunk_len).min(data.len());
                (data.len() as u64, data[start..end].to_vec())
            }
        }
    };
    Ok(SessionFileBytes {
        path: path.to_string(),
        mime: guess_mime(path).to_string(),
        size,
        offset,
        data: base64::engine::general_purpose::STANDARD.encode(chunk),
    })
}

// ---- Fast workspace code search (`session.file_search`, protocol 40) ---------------------

/// Maximum matches kept from any single file so one dense/minified file never
/// crowds out results from the rest of the repository.
const MAX_MATCHES_PER_FILE: usize = 30;
/// Maximum file size scanned by the Rust fallback (untracked & non-git dirs).
const SEARCH_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum query length accepted by `session.file_search`.
const MAX_SEARCH_QUERY_BYTES: usize = 1024;

#[derive(Clone)]
enum SearchMatcher {
    Literal { query: String, lower: String, ascii_only: bool, case_sensitive: bool },
    Regex(regex::Regex),
}

impl SearchMatcher {
    fn new(query: &str, case_sensitive: bool, is_regex: bool) -> Result<Self, RpcError> {
        if is_regex {
            let re = regex::RegexBuilder::new(query)
                .case_insensitive(!case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| RpcError::invalid_params(format!("invalid regex: {e}")))?;
            Ok(SearchMatcher::Regex(re))
        } else {
            Ok(SearchMatcher::Literal {
                query: query.to_string(),
                lower: if case_sensitive { String::new() } else { query.to_lowercase() },
                ascii_only: query.is_ascii(),
                case_sensitive,
            })
        }
    }

    /// Byte range `(start, end)` of the first match in `line`, if any.
    fn find(&self, line: &str) -> Option<(usize, usize)> {
        match self {
            SearchMatcher::Regex(re) => re.find(line).map(|m| (m.start(), m.end())),
            SearchMatcher::Literal { query, case_sensitive: true, .. } => {
                line.find(query.as_str()).map(|i| (i, i + query.len()))
            }
            SearchMatcher::Literal { query, lower, ascii_only, case_sensitive: false } => {
                if *ascii_only {
                    find_ascii_case_insensitive(line.as_bytes(), query.as_bytes())
                        .map(|i| (i, i + query.len()))
                } else {
                    // Unicode fallback: locate in lowercased string and map back safely.
                    let hay_lower = line.to_lowercase();
                    let at = hay_lower.find(lower.as_str())?;
                    if line.len() == hay_lower.len() && line.is_char_boundary(at) && line.is_char_boundary(at + lower.len()) {
                        Some((at, at + lower.len()))
                    } else {
                        // Char-count mapping when case-folding changes UTF-8 byte lengths.
                        let char_start = hay_lower[..at].chars().count();
                        let char_len = lower.chars().count();
                        let start = line.char_indices().nth(char_start).map(|(b, _)| b).unwrap_or(0);
                        let end = line.char_indices().nth(char_start + char_len).map(|(b, _)| b).unwrap_or(line.len());
                        Some((start, end))
                    }
                }
            }
        }
    }
}

fn find_ascii_case_insensitive(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let first = needle[0].to_ascii_lowercase();
    let end = hay.len() - needle.len();
    for i in 0..=end {
        if hay[i].to_ascii_lowercase() == first && hay[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(i);
        }
    }
    None
}

#[derive(Clone, Default)]
struct PathFilter {
    patterns: Vec<String>,
}

impl PathFilter {
    fn parse(raw: Option<&str>) -> Self {
        let patterns = raw
            .unwrap_or("")
            .split(',')
            .map(|s| s.trim().replace('\\', "/"))
            .filter(|s| !s.is_empty())
            .collect();
        PathFilter { patterns }
    }

    fn matches(&self, path: &str) -> bool {
        if self.patterns.is_empty() {
            return true;
        }
        let path_lower = path.to_ascii_lowercase();
        let file_name = path_lower.rsplit('/').next().unwrap_or(&path_lower);
        self.patterns.iter().any(|p| {
            let p_lower = p.to_ascii_lowercase();
            if p_lower.contains('*') || p_lower.contains('?') {
                if p_lower.contains('/') {
                    glob_match(&p_lower, &path_lower)
                } else {
                    glob_match(&p_lower, file_name) || glob_match(&p_lower, &path_lower)
                }
            } else {
                path_lower.contains(&p_lower)
            }
        })
    }

    /// Safe literal directory/file prefixes that can be passed to `git grep -- <prefixes>`
    /// to narrow scanning when every filter token is a simple normal relative path.
    fn git_pathspecs(&self) -> Option<Vec<String>> {
        if self.patterns.is_empty() {
            return Some(Vec::new());
        }
        let mut specs = Vec::with_capacity(self.patterns.len());
        for p in &self.patterns {
            let trimmed = p.trim_end_matches('/');
            if trimmed.is_empty()
                || trimmed.starts_with('-')
                || trimmed.starts_with(':')
                || trimmed.contains('*')
                || trimmed.contains('?')
                || trimmed.contains('[')
            {
                return None;
            }
            let rel = Path::new(trimmed);
            if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
                return None;
            }
            // Only narrow git grep when the pattern has a `/` (a real path prefix);
            // bare words like `files` match anywhere in the path via `contains`.
            if !trimmed.contains('/') {
                return None;
            }
            specs.push(trimmed.to_string());
        }
        Some(specs)
    }
}

/// Simple `*` / `?` glob matcher (case already normalized by caller).
fn glob_match(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Build a bounded, cleanly trimmed snippet for a matching line with exact highlight byte offsets.
fn build_search_match(
    path: String,
    line: u32,
    raw_line: &str,
    col_hint: u32,
    matcher: &SearchMatcher,
) -> Option<FileSearchMatch> {
    let clean = raw_line.strip_suffix('\n').unwrap_or(raw_line);
    let clean = clean.strip_suffix('\r').unwrap_or(clean);
    let (m_start, m_end) = matcher.find(clean).or_else(|| {
        if col_hint > 0 {
            let s = floor_char_boundary(clean, (col_hint - 1) as usize);
            Some((s, s))
        } else {
            None
        }
    })?;
    let column = if col_hint > 0 { col_hint } else { (m_start + 1) as u32 };

    let lead_trimmed = clean.len() - clean.trim_start_matches([' ', '\t']).len();
    let trimmed = &clean[lead_trimmed..];
    let trimmed = trimmed.trim_end();

    let (snippet, rel_start, rel_end) = if trimmed.len() <= FILE_SEARCH_MAX_LINE_BYTES {
        let rs = m_start.saturating_sub(lead_trimmed).min(trimmed.len());
        let re = m_end.saturating_sub(lead_trimmed).min(trimmed.len()).max(rs);
        (trimmed.to_string(), rs, re)
    } else {
        // Window around the match so long / minified lines stay readable and bounded.
        let win = FILE_SEARCH_MAX_LINE_BYTES.saturating_sub(6);
        let focus_start = m_start.saturating_sub(lead_trimmed).min(trimmed.len());
        let focus_end = m_end.saturating_sub(lead_trimmed).min(trimmed.len()).max(focus_start);
        let half = win / 3;
        let w_start = floor_char_boundary(trimmed, focus_start.saturating_sub(half));
        let w_end = ceil_char_boundary(trimmed, (w_start + win).min(trimmed.len()));
        let mut out = String::with_capacity(w_end - w_start + 6);
        let prefix_bytes = if w_start > 0 {
            out.push('…');
            '…'.len_utf8()
        } else {
            0
        };
        out.push_str(&trimmed[w_start..w_end]);
        if w_end < trimmed.len() {
            out.push('…');
        }
        let rs = prefix_bytes + focus_start.saturating_sub(w_start);
        let re = (prefix_bytes + focus_end.saturating_sub(w_start)).min(out.len()).max(rs);
        (out, rs, re)
    };

    Some(FileSearchMatch {
        path,
        line,
        column,
        match_start: rel_start as u32,
        match_end: rel_end as u32,
        text: snippet,
    })
}

fn scan_file_bytes(
    path: &str,
    data: &[u8],
    matcher: &SearchMatcher,
    out: &mut Vec<FileSearchMatch>,
    limit: usize,
) -> bool {
    // Skip binary files (NUL in first 8 KB).
    if data[..data.len().min(8192)].contains(&0) {
        return false;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let mut per_file = 0usize;
    for (idx, line) in text.lines().enumerate() {
        if let Some(m) = build_search_match(path.to_string(), (idx + 1) as u32, line, 0, matcher) {
            if out.len() >= limit {
                return true;
            }
            out.push(m);
            per_file += 1;
            if per_file >= MAX_MATCHES_PER_FILE {
                break;
            }
        }
    }
    false
}

/// Stream `git grep -n -I --column -z` and stop immediately once `limit` matches are gathered.
async fn run_git_grep(
    dir: &Path,
    rev: Option<&str>,
    p: &SessionFileSearchParams,
    matcher: &SearchMatcher,
    filter: &PathFilter,
    limit: usize,
    out: &mut Vec<FileSearchMatch>,
) -> Result<bool, RpcError> {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

    let max_per_file = format!("--max-count={MAX_MATCHES_PER_FILE}");
    let mut args: Vec<&str> = vec!["grep", "--no-color", "-n", "-I", "--column", "-z", &max_per_file];
    if p.regex {
        args.push("-E");
    } else {
        args.push("-F");
    }
    if !p.case_sensitive {
        args.push("-i");
    }
    args.push("-e");
    args.push(&p.query);
    if let Some(r) = rev {
        args.push(r);
    }
    let specs = filter.git_pathspecs().unwrap_or_default();
    args.push("--");
    for s in &specs {
        args.push(s);
    }

    let mut cmd = worktree::git_command(dir, &args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| internal(format!("could not run git grep: {e}")))?;
    let stdout = child.stdout.take().ok_or_else(|| internal("git grep missing stdout"))?;
    let mut stderr = child.stderr.take();
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut buf = Vec::with_capacity(512);
    let mut truncated = false;
    let rev_prefix = rev.map(|r| format!("{r}:"));

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).await.map_err(internal)?;
        if n == 0 {
            break;
        }
        // Format: `<path>\0<line>\0<col>\0<text>\n`
        let mut parts = buf.splitn(4, |&b| b == 0);
        let (Some(raw_path), Some(raw_line_no), Some(raw_col), Some(raw_text)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(mut path_str) = std::str::from_utf8(raw_path) else { continue };
        if let Some(pref) = &rev_prefix {
            path_str = path_str.strip_prefix(pref.as_str()).unwrap_or(path_str);
        }
        if !filter.matches(path_str) {
            continue;
        }
        let Ok(line_no) = std::str::from_utf8(raw_line_no).ok().and_then(|s| s.parse::<u32>().ok()).ok_or(()) else {
            continue;
        };
        let col_no = std::str::from_utf8(raw_col).ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let text_str = String::from_utf8_lossy(raw_text);
        let Some(m) = build_search_match(path_str.to_string(), line_no, &text_str, col_no, matcher) else {
            continue;
        };
        if out.len() >= limit {
            truncated = true;
            break;
        }
        out.push(m);
    }

    if truncated {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Ok(true);
    }

    let status = child.wait().await.map_err(internal)?;
    // git grep exits 0 on matches, 1 on no matches, >=2 on error.
    if !status.success() && status.code() != Some(1) {
        let mut err_buf = Vec::new();
        if let Some(ref mut se) = stderr {
            let _ = se.take(2048).read_to_end(&mut err_buf).await;
        }
        let msg = String::from_utf8_lossy(&err_buf).trim().to_string();
        if !msg.is_empty() {
            return Err(RpcError::invalid_params(msg));
        }
    }
    Ok(false)
}

pub async fn search(ctx: &Ctx, p: SessionFileSearchParams) -> Result<SessionFileSearchResult, RpcError> {
    let (s, w) = session_and_workspace(ctx, &p.session_id)?;
    search_of(source(ctx, &s, &w).await, p).await
}

pub async fn search_of(src: Source, p: SessionFileSearchParams) -> Result<SessionFileSearchResult, RpcError> {
    let started = std::time::Instant::now();
    if p.query.is_empty() {
        return Ok(SessionFileSearchResult {
            query: p.query,
            matches: Vec::new(),
            truncated: false,
            elapsed_ms: 0,
        });
    }
    if p.query.len() > MAX_SEARCH_QUERY_BYTES {
        return Err(RpcError::invalid_params("search query is too long"));
    }
    let limit = p.limit.unwrap_or(FILE_SEARCH_DEFAULT_LIMIT).clamp(1, FILE_SEARCH_MAX_LIMIT);
    let matcher = SearchMatcher::new(&p.query, p.case_sensitive, p.regex)?;
    let filter = PathFilter::parse(p.path_filter.as_deref());
    let mut matches = Vec::with_capacity(limit.min(64));
    let mut truncated;

    match src {
        Source::Dir { root, git: true } => {
            truncated = run_git_grep(&root, None, &p, &matcher, &filter, limit, &mut matches).await?;
            // Also scan untracked non-ignored files when we still have room.
            if !truncated {
                if let Ok(untracked) = git(&root, &["ls-files", "-z", "--others", "--exclude-standard"]).await {
                    let paths: Vec<String> = untracked
                        .split(|b| *b == 0)
                        .filter(|s| !s.is_empty())
                        .filter_map(|s| std::str::from_utf8(s).ok().map(str::to_string))
                        .filter(|s| filter.matches(s))
                        .collect();
                    if !paths.is_empty() {
                        let root_c = root.clone();
                        let matcher_c = matcher.clone();
                        let remaining = limit.saturating_sub(matches.len());
                        let (extra, extra_trunc) = tokio::task::spawn_blocking(move || {
                            let mut out = Vec::new();
                            let Ok(canon_root) = std::fs::canonicalize(&root_c) else {
                                return (out, false);
                            };
                            for rel in paths {
                                let Ok(full) = std::fs::canonicalize(canon_root.join(&rel)) else { continue };
                                if !full.starts_with(&canon_root) {
                                    continue;
                                }
                                let Ok(meta) = std::fs::metadata(&full) else { continue };
                                if !meta.is_file() || meta.len() > SEARCH_MAX_FILE_BYTES {
                                    continue;
                                }
                                let Ok(data) = std::fs::read(&full) else { continue };
                                if scan_file_bytes(&rel, &data, &matcher_c, &mut out, remaining) {
                                    return (out, true);
                                }
                            }
                            (out, false)
                        })
                        .await
                        .map_err(internal)?;
                        matches.extend(extra);
                        if extra_trunc {
                            truncated = true;
                        }
                    }
                }
            }
        }
        Source::Rev { repo, rev } => {
            truncated = run_git_grep(&repo, Some(&rev), &p, &matcher, &filter, limit, &mut matches).await?;
        }
        Source::Dir { root, git: false } => {
            let matcher_c = matcher.clone();
            let filter_c = filter.clone();
            let (found, trunc) = tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                let Ok(canon_root) = std::fs::canonicalize(&root) else {
                    return (out, false);
                };
                let listed = walk(&root);
                for rel in listed.files {
                    if !filter_c.matches(&rel) {
                        continue;
                    }
                    let Ok(full) = std::fs::canonicalize(canon_root.join(&rel)) else { continue };
                    if !full.starts_with(&canon_root) {
                        continue;
                    }
                    let Ok(meta) = std::fs::metadata(&full) else { continue };
                    if !meta.is_file() || meta.len() > SEARCH_MAX_FILE_BYTES {
                        continue;
                    }
                    let Ok(data) = std::fs::read(&full) else { continue };
                    if scan_file_bytes(&rel, &data, &matcher_c, &mut out, limit) {
                        return (out, true);
                    }
                }
                (out, false)
            })
            .await
            .map_err(internal)?;
            matches = found;
            truncated = trunc;
        }
    }

    Ok(SessionFileSearchResult {
        query: p.query,
        matches,
        truncated,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
