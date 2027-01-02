//! A session's files and what it changed (protocol 11), read only.
//!
//! `session.changes` is what the session's branch changed since it left the
//! remote's main branch, uncommitted work and new files included: what a
//! pull request from it would show. `session.files` lists the session's
//! folder and `session.file_read` reads one file of it.
//!
//! All three need the sessions capability: they show what the session's
//! agent can already read, and print, in the conversation.

use serde::{Deserialize, Serialize};

/// Most bytes of patch in one `session.changes`; the rest is left out, at a
/// file boundary, and `truncated` says so.
pub const CHANGES_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Most paths in one `session.files`.
pub const FILES_MAX: usize = 50_000;
/// Most bytes of a file in one `session.file_read`.
pub const FILE_READ_MAX_BYTES: usize = 1024 * 1024;
/// Largest raw piece in one `session.file_read_bytes` response (before base64).
pub const FILE_READ_BYTES_CHUNK: usize = 512 * 1024;
/// Largest file `session.file_read_bytes` will serve (16 MiB).
pub const FILE_READ_BINARY_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Default and maximum match caps for `session.file_search`.
pub const FILE_SEARCH_DEFAULT_LIMIT: usize = 200;
pub const FILE_SEARCH_MAX_LIMIT: usize = 500;
/// Maximum snippet length (in bytes) returned per matching line.
pub const FILE_SEARCH_MAX_LINE_BYTES: usize = 400;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionChanges {
    /// The session's branch.
    pub branch: String,
    /// The commit the changes are measured from: where the session's branch
    /// left the one in `against`.
    pub base: String,
    /// The branch the changes are measured against: the remote's main one
    /// ("origin/main"), fetched just before. `None` for a repository without
    /// a remote, which compares with the branch the workspace has checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<String>,
    /// `git diff` output (unified, three lines of context, renames found),
    /// then each new file git doesn't track yet as an added file.
    pub patch: String,
    /// Some files were left out: the patch passed [`CHANGES_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFiles {
    /// Paths under the session's folder, `/` separated, sorted: what git
    /// tracks plus new files it doesn't ignore; every file when the folder
    /// isn't in a repository (without `.git`).
    pub files: Vec<String>,
    /// There are more than [`FILES_MAX`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFileReadParams {
    pub session_id: String,
    /// A path as `session.files` lists it.
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFile {
    pub path: String,
    /// The whole file's size in bytes.
    pub size: u64,
    /// The file's text; `None` for a file that isn't UTF-8 text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// `text` is only the file's first [`FILE_READ_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Guessed MIME type of the file (protocol 40).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFileReadBytesParams {
    pub session_id: String,
    /// A path as `session.files` lists it.
    pub path: String,
    /// Byte offset of this chunk (defaults to 0).
    #[serde(default)]
    pub offset: u64,
    /// Optional byte cap for this chunk (clamped to [`FILE_READ_BYTES_CHUNK`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFileBytes {
    pub path: String,
    pub mime: String,
    /// The whole file's size in bytes.
    pub size: u64,
    /// Byte offset where `data` starts.
    pub offset: u64,
    /// Up to [`FILE_READ_BYTES_CHUNK`] raw bytes from `offset`, standard base64.
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFileSearchParams {
    pub session_id: String,
    /// Search query (literal unless `regex` is true).
    pub query: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub regex: bool,
    /// Optional comma-separated path or glob filter (e.g. `"*.rs, desktop/"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_filter: Option<String>,
    /// Maximum matches to return (defaults to [`FILE_SEARCH_DEFAULT_LIMIT`],
    /// clamped to [`FILE_SEARCH_MAX_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileSearchMatch {
    pub path: String,
    /// 1-indexed line number.
    pub line: u32,
    /// 1-indexed byte column in the original line (0 if unavailable).
    #[serde(default)]
    pub column: u32,
    /// Byte offset of the matched span start within `text`.
    #[serde(default)]
    pub match_start: u32,
    /// Byte offset of the matched span end within `text`.
    #[serde(default)]
    pub match_end: u32,
    /// Trimmed/bounded snippet of the matching line.
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFileSearchResult {
    pub query: String,
    pub matches: Vec<FileSearchMatch>,
    /// More matches existed beyond `limit`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Wall-clock search duration on the host, in milliseconds.
    #[serde(default)]
    pub elapsed_ms: u64,
}
