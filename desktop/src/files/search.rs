//! Fast search engines for the desktop file viewer:
//! - Pre-indexed fuzzy path matcher (handles 50,000 paths in a couple milliseconds)
//! - Quick Open `:line` query parser
//! - In-file Find (Unicode case/accent folding via `rune_kit::search::FoldSearcher`,
//!   exact case-sensitive, and regex mode)
//! - Workspace code search (`session.file_search`) state and per-file result grouping

use crate::files::{Change, Load};
use agenthost_proto::FileSearchMatch;
use rune::TextEdit;
use rune_kit::search::{Fold, FoldScratch, FoldSearcher};
use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

/// Debounce delay before firing live workspace `session.file_search` while typing.
pub const WORKSPACE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(120);

// ---- Pre-indexed fast fuzzy path matcher -------------------------------------------------

#[derive(Clone, Debug)]
pub struct PathEntry {
    pub path: String,
    pub lower: String,
    /// Byte offset where the basename starts inside `lower`.
    pub lower_name_start: usize,
}

impl PathEntry {
    pub fn new(path: String) -> Self {
        let lower = path.to_lowercase();
        let lower_name_start = lower.rfind('/').map(|i| i + 1).unwrap_or(0);
        PathEntry { path, lower, lower_name_start }
    }
}

#[derive(Clone, Debug)]
pub struct FuzzyHit {
    pub path_idx: usize,
    pub score: i32,
    /// Byte ranges in `entry.path` that matched the query (for accent highlighting).
    pub ranges: Vec<Range<usize>>,
}

/// Build the pre-lowercased path index once when `session.files` arrives.
pub fn build_path_index(paths: &[String]) -> Vec<PathEntry> {
    paths.iter().cloned().map(PathEntry::new).collect()
}

fn is_boundary(b: u8) -> bool {
    matches!(b, b'/' | b'_' | b'-' | b'.' | b' ')
}

/// Score a single ASCII/UTF-8 query token against a lowercased path.
/// Returns `(score, matched_byte_ranges_in_lower)`.
fn score_token(token: &str, entry: &PathEntry) -> Option<(i32, Vec<Range<usize>>)> {
    let lower = entry.lower.as_str();
    let name = &lower[entry.lower_name_start..];
    let name_off = entry.lower_name_start;

    // Fast path 1: exact prefix / substring match in filename (highest priority).
    if let Some(at) = name.find(token) {
        let start = name_off + at;
        let end = start + token.len();
        let mut sc = if at == 0 {
            if token.len() == name.len() { 400 } else { 320 }
        } else if name.as_bytes().get(at.wrapping_sub(1)).is_some_and(|&b| is_boundary(b)) {
            270
        } else {
            220
        };
        sc -= (name.len() as i32).min(80) / 4;
        return Some((sc, vec![start..end]));
    }

    // Fast path 2: substring match anywhere in the full path.
    if let Some(at) = lower.find(token) {
        let end = at + token.len();
        let boundary = at == 0 || lower.as_bytes().get(at.wrapping_sub(1)).is_some_and(|&b| is_boundary(b));
        let sc = if boundary { 180 } else { 140 } - (lower.len() as i32).min(120) / 6;
        return Some((sc, vec![at..end]));
    }

    // Fast path 3: ordered fuzzy subsequence with boundary & consecutive-run bonuses.
    // ASCII fast path avoids char decoding on 99.9% of repository paths.
    if token.is_ascii() && lower.is_ascii() {
        let t = token.as_bytes();
        let h = lower.as_bytes();
        // Prefer matching inside the filename first if all bytes exist there.
        if let Some((sc, ranges)) = fuzzy_subseq_ascii(t, &h[name_off..], name_off) {
            return Some((sc + 55, ranges));
        }
        return fuzzy_subseq_ascii(t, h, 0);
    }

    // Unicode fallback subsequence.
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut chars = token.chars();
    let mut want = chars.next()?;
    let mut score = 40i32;
    let mut prev_end = usize::MAX;
    for (idx, ch) in lower.char_indices() {
        if ch == want {
            let end = idx + ch.len_utf8();
            if idx == prev_end {
                score += 14;
                if let Some(last) = ranges.last_mut() {
                    last.end = end;
                }
            } else {
                if idx == 0 || lower.as_bytes().get(idx.wrapping_sub(1)).is_some_and(|&b| is_boundary(b)) {
                    score += 18;
                }
                if idx >= name_off {
                    score += 8;
                }
                ranges.push(idx..end);
            }
            prev_end = end;
            match chars.next() {
                Some(n) => want = n,
                None => return Some((score - (lower.len() as i32).min(120) / 8, ranges)),
            }
        }
    }
    None
}

fn fuzzy_subseq_ascii(needle: &[u8], hay: &[u8], base_off: usize) -> Option<(i32, Vec<Range<usize>>)> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut ni = 0usize;
    let mut score = 40i32;
    let mut prev_idx = usize::MAX;
    for (hi, &b) in hay.iter().enumerate() {
        if b == needle[ni] {
            let abs = base_off + hi;
            if hi == prev_idx.wrapping_add(1) {
                score += 15;
                if let Some(last) = ranges.last_mut() {
                    last.end = abs + 1;
                }
            } else {
                if hi == 0 || is_boundary(hay[hi - 1]) {
                    score += 20;
                } else {
                    // Penalize wide gaps slightly so tight matches win.
                    if prev_idx != usize::MAX {
                        score -= ((hi - prev_idx) as i32).min(12);
                    }
                }
                ranges.push(abs..abs + 1);
            }
            prev_idx = hi;
            ni += 1;
            if ni == needle.len() {
                score -= (hay.len() as i32).min(120) / 6;
                return Some((score, ranges));
            }
        }
    }
    None
}

/// Score a multi-token query against a `PathEntry`. Every whitespace-separated token must match.
pub fn fuzzy_score_entry(query_lower: &str, entry: &PathEntry) -> Option<(i32, Vec<Range<usize>>)> {
    let mut total = 0i32;
    let mut all_ranges: Vec<Range<usize>> = Vec::new();
    let mut had_token = false;
    for tok in query_lower.split_whitespace() {
        had_token = true;
        let (sc, ranges) = score_token(tok, entry)?;
        total += sc;
        // Only copy byte ranges when lowercasing preserved byte lengths (true for ASCII paths).
        if entry.path.len() == entry.lower.len() {
            all_ranges.extend(ranges);
        }
    }
    if !had_token {
        return None;
    }
    if !all_ranges.is_empty() {
        all_ranges.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(all_ranges.len());
        for r in all_ranges {
            if let Some(last) = merged.last_mut().filter(|l| r.start <= l.end) {
                last.end = last.end.max(r.end);
            } else {
                merged.push(r);
            }
        }
        all_ranges = merged;
    }
    Some((total, all_ranges))
}

/// Rank up to `limit` files matching `query`, breaking ties by recent history and git changes.
pub fn rank_files(
    query: &str,
    index: &[PathEntry],
    recent: &[String],
    counts: &HashMap<String, Change>,
    limit: usize,
) -> Vec<FuzzyHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || index.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut hits: Vec<FuzzyHit> = Vec::new();
    for (idx, entry) in index.iter().enumerate() {
        let Some((mut sc, ranges)) = fuzzy_score_entry(&q, entry) else {
            continue;
        };
        if let Some(pos) = recent.iter().position(|r| r == &entry.path) {
            sc += (24 - (pos as i32 * 2)).max(4);
        }
        if counts.contains_key(&entry.path) {
            sc += 12;
        }
        hits.push(FuzzyHit { path_idx: idx, score: sc, ranges });
    }
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit, |a, b| b.score.cmp(&a.score).then(a.path_idx.cmp(&b.path_idx)));
        hits.truncate(limit);
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.path_idx.cmp(&b.path_idx)));
    hits
}

/// Parse Quick Open `"path:line"` syntax (`"files.rs:120"` -> `("files.rs", Some(120))`,
/// `":42"` -> `("", Some(42))`).
pub fn parse_quick_open_query(raw: &str) -> (&str, Option<usize>) {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix(':') {
        let line = rest.trim().parse::<usize>().ok().filter(|&n| n > 0);
        return ("", line);
    }
    if let Some((head, tail)) = trimmed.rsplit_once(':') {
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(line) = tail.parse::<usize>() {
                if line > 0 {
                    return (head.trim(), Some(line));
                }
            }
        }
    }
    (trimmed, None)
}

// ---- In-file Find ------------------------------------------------------------------------

/// One match inside an open file's currently displayed lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFindMatch {
    /// 0-indexed line index into `lines`.
    pub line: usize,
    /// Byte offset start within that line slice.
    pub start: u32,
    /// Byte offset end within that line slice.
    pub end: u32,
}

pub struct FileFindState {
    pub open: bool,
    pub query: TextEdit,
    pub case_sensitive: bool,
    pub regex: bool,
    pub matches: Vec<FileFindMatch>,
    pub current: usize,
    pub error: Option<String>,
}

impl Default for FileFindState {
    fn default() -> Self {
        FileFindState {
            open: false,
            query: TextEdit::new(""),
            case_sensitive: false,
            regex: false,
            matches: Vec::new(),
            current: 0,
            error: None,
        }
    }
}

/// Cap matches stored per open file so pathological single-letter queries on 1 MB files stay instant.
const IN_FILE_MAX_MATCHES: usize = 10_000;

impl FileFindState {
    /// Recompute matches across `(text, lines)`. Preserves selection near the previous line when possible.
    pub fn recompute(&mut self, text: &str, lines: &[(u32, u32)]) {
        let prev_line = self.matches.get(self.current).map(|m| m.line);
        self.matches.clear();
        self.error = None;
        let q = self.query.text.as_str();
        if q.is_empty() || lines.is_empty() {
            self.current = 0;
            return;
        }

        if self.regex {
            let re = match regex::RegexBuilder::new(q)
                .case_insensitive(!self.case_sensitive)
                .size_limit(1 << 20)
                .build()
            {
                Ok(re) => re,
                Err(e) => {
                    self.error = Some(format!("Invalid regex: {e}"));
                    self.current = 0;
                    return;
                }
            };
            're_lines: for (line_idx, &(a, b)) in lines.iter().enumerate() {
                let line = &text[a as usize..b as usize];
                for m in re.find_iter(line) {
                    if m.start() < m.end() {
                        self.matches.push(FileFindMatch {
                            line: line_idx,
                            start: m.start() as u32,
                            end: m.end() as u32,
                        });
                        if self.matches.len() >= IN_FILE_MAX_MATCHES {
                            break 're_lines;
                        }
                    }
                }
            }
        } else if self.case_sensitive {
            'cs_lines: for (line_idx, &(a, b)) in lines.iter().enumerate() {
                let line = &text[a as usize..b as usize];
                for (at, m) in line.match_indices(q) {
                    self.matches.push(FileFindMatch {
                        line: line_idx,
                        start: at as u32,
                        end: (at + m.len()) as u32,
                    });
                    if self.matches.len() >= IN_FILE_MAX_MATCHES {
                        break 'cs_lines;
                    }
                }
            }
        } else {
            // Unicode/ASCII folded search with zero per-line allocations via `FoldSearcher`.
            let searcher = FoldSearcher::new(Fold::default(), q);
            let mut scratch = FoldScratch::default();
            'ci_lines: for (line_idx, &(a, b)) in lines.iter().enumerate() {
                let line = &text[a as usize..b as usize];
                for r in searcher.find(line, &mut scratch) {
                    if r.start < r.end {
                        self.matches.push(FileFindMatch {
                            line: line_idx,
                            start: r.start as u32,
                            end: r.end as u32,
                        });
                        if self.matches.len() >= IN_FILE_MAX_MATCHES {
                            break 'ci_lines;
                        }
                    }
                }
            }
        }

        self.current = if self.matches.is_empty() {
            0
        } else if let Some(pl) = prev_line {
            let idx = self.matches.partition_point(|m| m.line < pl);
            idx.min(self.matches.len() - 1)
        } else {
            0
        };
    }

    /// Move to the next match (wrapping around) and return its 0-indexed line.
    pub fn next(&mut self) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        self.current = (self.current + 1) % self.matches.len();
        Some(self.matches[self.current].line)
    }

    /// Move to the previous match (wrapping around) and return its 0-indexed line.
    pub fn prev(&mut self) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        self.current = (self.current + self.matches.len() - 1) % self.matches.len();
        Some(self.matches[self.current].line)
    }

    /// Slice of matches on `line_idx` and their starting index in `self.matches`, in O(log N).
    pub fn line_matches(&self, line_idx: usize) -> (usize, &[FileFindMatch]) {
        if self.matches.is_empty() {
            return (0, &[]);
        }
        let start = self.matches.partition_point(|m| m.line < line_idx);
        let mut end = start;
        while end < self.matches.len() && self.matches[end].line == line_idx {
            end += 1;
        }
        (start, &self.matches[start..end])
    }
}

// ---- Workspace code search (`session.file_search`) ---------------------------------------

#[derive(Clone, Debug)]
pub struct SearchFileGroup {
    pub path: String,
    /// Indices into `WorkspaceSearchState::matches`.
    pub match_indices: Vec<usize>,
}

pub struct WorkspaceSearchState {
    pub query: TextEdit,
    pub path_filter: TextEdit,
    pub case_sensitive: bool,
    pub regex: bool,
    pub load: Load,
    pub matches: Vec<FileSearchMatch>,
    pub groups: Vec<SearchFileGroup>,
    pub truncated: bool,
    pub elapsed_ms: u64,
    /// Monotonic request generation to drop out-of-order responses.
    pub gen: u64,
    /// Debounce timestamp for live search while typing.
    pub due: Option<Instant>,
    /// Key of the last search actually sent (query + flags + path_filter).
    pub last_sent: String,
}

impl Default for WorkspaceSearchState {
    fn default() -> Self {
        WorkspaceSearchState {
            query: TextEdit::new(""),
            path_filter: TextEdit::new(""),
            case_sensitive: false,
            regex: false,
            load: Load::Idle,
            matches: Vec::new(),
            groups: Vec::new(),
            truncated: false,
            elapsed_ms: 0,
            gen: 0,
            due: None,
            last_sent: String::new(),
        }
    }
}

impl WorkspaceSearchState {
    pub fn request_key(&self) -> String {
        format!(
            "{}\0{}\0{}\0{}",
            self.query.text,
            self.path_filter.text.trim(),
            self.case_sensitive as u8,
            self.regex as u8,
        )
    }

    pub fn set_results(&mut self, matches: Vec<FileSearchMatch>, truncated: bool, elapsed_ms: u64) {
        let mut groups: Vec<SearchFileGroup> = Vec::new();
        let mut by_path: HashMap<String, usize> = HashMap::new();
        for (idx, m) in matches.iter().enumerate() {
            if let Some(&g_idx) = by_path.get(&m.path) {
                groups[g_idx].match_indices.push(idx);
            } else {
                let g_idx = groups.len();
                by_path.insert(m.path.clone(), g_idx);
                groups.push(SearchFileGroup {
                    path: m.path.clone(),
                    match_indices: vec![idx],
                });
            }
        }
        self.matches = matches;
        self.groups = groups;
        self.truncated = truncated;
        self.elapsed_ms = elapsed_ms;
        self.load = Load::Ready;
    }

    pub fn clear_results(&mut self) {
        self.matches.clear();
        self.groups.clear();
        self.truncated = false;
        self.elapsed_ms = 0;
        self.load = Load::Idle;
        self.last_sent.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matcher_ranks_filename_and_subsequence_matches() {
        let paths: Vec<String> = vec![
            "crates/host/src/files.rs".into(),
            "desktop/src/files/mod.rs".into(),
            "desktop/src/files/search.rs".into(),
            "desktop/src/session.rs".into(),
            "README.md".into(),
        ];
        let idx = build_path_index(&paths);
        let hits = rank_files("files", &idx, &[], &HashMap::new(), 10);
        assert!(!hits.is_empty());
        assert_eq!(paths[hits[0].path_idx], "crates/host/src/files.rs");

        // Subsequence / acronym match across segments.
        let hits = rank_files("d/s/fs", &idx, &[], &HashMap::new(), 10);
        assert!(hits.iter().any(|h| paths[h.path_idx] == "desktop/src/files/search.rs"));

        // Multi-token match.
        let hits = rank_files("desk search", &idx, &[], &HashMap::new(), 10);
        assert_eq!(paths[hits[0].path_idx], "desktop/src/files/search.rs");
    }

    #[test]
    fn parses_quick_open_line_numbers() {
        assert_eq!(parse_quick_open_query("files.rs:42"), ("files.rs", Some(42)));
        assert_eq!(parse_quick_open_query(":15"), ("", Some(15)));
        assert_eq!(parse_quick_open_query("backoff.rs"), ("backoff.rs", None));
        assert_eq!(parse_quick_open_query("foo:0"), ("foo:0", None));
    }

    #[test]
    fn in_file_find_supports_folded_case_and_regex() {
        let text = "fn Alpha() {}\nlet alpha_two = 2;\n// café\n";
        let lines = [(0, 13), (14, 32), (33, 41)];
        let mut f = FileFindState::default();
        f.query.replace_text("alpha");
        f.recompute(text, &lines);
        assert_eq!(f.matches.len(), 2);
        assert_eq!(f.matches[0].line, 0);
        assert_eq!(f.matches[1].line, 1);

        f.case_sensitive = true;
        f.recompute(text, &lines);
        assert_eq!(f.matches.len(), 1);
        assert_eq!(f.matches[0].line, 1);

        f.case_sensitive = false;
        f.query.replace_text("cafe");
        f.recompute(text, &lines);
        assert_eq!(f.matches.len(), 1, "Unicode accent folding matches café");
        assert_eq!(f.matches[0].line, 2);

        f.regex = true;
        f.query.replace_text(r"alpha_\w+");
        f.recompute(text, &lines);
        assert_eq!(f.matches.len(), 1);
        assert_eq!(f.matches[0].line, 1);

        f.query.replace_text("[unclosed");
        f.recompute(text, &lines);
        assert!(f.error.is_some());
        assert!(f.matches.is_empty());
    }
}
