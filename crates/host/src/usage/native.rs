//! Agent-native local transcript enrichment (Claude Code JSONL & Codex rollout logs).
//!
//! All parsing is strictly read-only, defensive against schema drift, and bounded
//! so a missing or changed native file silently falls back to host-recorded ACP
//! events without ever breaking `usage.get` or `usage.session`.

use agenthost_proto::TokenBreakdown;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// Max bytes read from a single native JSONL file (guards against runaway logs).
const MAX_JSONL_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct NativeApiCall {
    pub ts_ms: Option<i64>,
    pub model: Option<String>,
    pub tokens: TokenBreakdown,
    /// Total prompt context size for this single API call (`fresh + cache_read + cache_write`).
    pub context_tokens: u64,
    pub is_subagent: bool,
    pub subagent_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NativeSessionData {
    pub primary_model: Option<String>,
    pub total_tokens: TokenBreakdown,
    pub by_model: HashMap<String, TokenBreakdown>,
    pub api_calls: Vec<NativeApiCall>,
    pub subagent_runs: u32,
    pub subagent_tokens: u64,
    pub subagent_by_id: HashMap<String, (Option<String>, u64)>,
    pub peak_context_tokens: u64,
    pub context_window_size: Option<u64>,
    pub compactions: u32,
    pub compaction_drops: Vec<(Option<i64>, u64)>,
    pub native_tool_search_active: Option<bool>,
}

/// Locate and parse a Claude Code native JSONL transcript (plus any subagent
/// transcripts in `<session_dir>/subagents/`) for `acp_session_id`.
pub fn load_claude_session(claude_config_dir: &Path, acp_session_id: &str) -> Option<NativeSessionData> {
    if acp_session_id.is_empty() || acp_session_id.contains(['/', '\\']) || acp_session_id.contains("..") {
        return None;
    }
    let projects_dir = claude_config_dir.join("projects");
    let target_file = format!("{acp_session_id}.jsonl");
    let main_path = find_file_in_subdirs(&projects_dir, &target_file, 2)?;
    let mut data = NativeSessionData::default();
    parse_claude_jsonl_file(&main_path, false, None, &mut data);

    // Check for subagent JSONL transcripts alongside `<acp_session_id>/subagents/*.jsonl`.
    let sub_dir = main_path
        .parent()
        .map(|p| p.join(acp_session_id).join("subagents"));
    if let Some(dir) = sub_dir {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    let sub_id = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("subagent")
                        .to_string();
                    let before_calls = data.api_calls.len();
                    parse_claude_jsonl_file(&path, true, Some(sub_id.clone()), &mut data);
                    if data.api_calls.len() > before_calls {
                        data.subagent_runs += 1;
                    }
                }
            }
        }
    }

    if data.api_calls.is_empty() {
        return None;
    }
    finalize_native_stats(&mut data);
    Some(data)
}

fn parse_claude_jsonl_file(
    path: &Path,
    is_subagent: bool,
    subagent_id: Option<String>,
    out: &mut NativeSessionData,
) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    if meta.len() > MAX_JSONL_BYTES {
        return;
    }
    let Ok(file) = File::open(path) else { return };
    let reader = BufReader::new(file);
    // Claude JSONL can emit multiple assistant lines sharing one message.id as
    // streaming blocks arrive; deduplicate by message.id keeping the latest usage.
    let mut seen_msg_idx: HashMap<String, usize> = HashMap::new();

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // Detect Claude Code's native Tool Search (`ToolSearch` / `tool_search`) usage.
        if let Some(content) = v["message"]["content"].as_array() {
            for block in content {
                if block["type"].as_str() == Some("tool_use") {
                    let name = block["name"].as_str().unwrap_or_default();
                    if name == "ToolSearch" || name == "tool_search" {
                        out.native_tool_search_active = Some(true);
                    }
                }
            }
        }
        // Detect explicit compact_boundary system markers when present.
        if v["type"].as_str() == Some("system") && v["subtype"].as_str() == Some("compact_boundary") {
            out.compactions += 1;
        }

        let usage = v.get("message").and_then(|m| m.get("usage")).filter(|u| u.is_object());
        let Some(usage) = usage else { continue };

        let model = v["message"]["model"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "<synthetic>")
            .map(str::to_string);
        let ts_ms = parse_ts_ms(&v["timestamp"]);
        let tokens = parse_anthropic_usage(usage);
        if tokens.is_empty() {
            continue;
        }
        let context_tokens = tokens.total_input();
        let call = NativeApiCall {
            ts_ms,
            model,
            tokens,
            context_tokens,
            is_subagent,
            subagent_id: subagent_id.clone(),
        };

        if let Some(msg_id) = v["message"]["id"].as_str().filter(|s| !s.is_empty()) {
            if let Some(&idx) = seen_msg_idx.get(msg_id) {
                out.api_calls[idx] = call;
                continue;
            }
            seen_msg_idx.insert(msg_id.to_string(), out.api_calls.len());
        }
        out.api_calls.push(call);
    }
}

fn parse_anthropic_usage(u: &Value) -> TokenBreakdown {
    let get = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let fresh_input = get("input_tokens");
    let cache_read = get("cache_read_input_tokens");
    let cache_write = get("cache_creation_input_tokens");
    let cache_write_5m = u["cache_creation"]["ephemeral_5m_input_tokens"]
        .as_u64()
        .unwrap_or(0);
    let cache_write_1h = u["cache_creation"]["ephemeral_1h_input_tokens"]
        .as_u64()
        .unwrap_or(0);
    let output = get("output_tokens");
    let thought = get("thinking_tokens").max(get("reasoning_tokens"));
    TokenBreakdown {
        fresh_input,
        cache_read,
        cache_write: cache_write.max(cache_write_5m.saturating_add(cache_write_1h)),
        cache_write_5m,
        cache_write_1h,
        output,
        thought,
    }
}

/// Locate and parse a Codex rollout JSONL log (`~/.codex/sessions/.../*<acp_session_id>*.jsonl`).
pub fn load_codex_session(codex_home: &Path, acp_session_id: &str) -> Option<NativeSessionData> {
    if acp_session_id.is_empty() || acp_session_id.contains(['/', '\\']) || acp_session_id.contains("..") {
        return None;
    }
    let sessions_dir = codex_home.join("sessions");
    let path = find_matching_jsonl(&sessions_dir, acp_session_id, 4)?;
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > MAX_JSONL_BYTES {
        return None;
    }
    let file = File::open(&path).ok()?;
    let reader = BufReader::new(file);
    let mut out = NativeSessionData::default();
    let mut current_model: Option<String> = None;

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let payload = v.get("payload").unwrap_or(&v);
        if let Some(m) = payload["model"]
            .as_str()
            .or_else(|| payload["info"]["model"].as_str())
            .filter(|s| !s.is_empty())
        {
            current_model = Some(m.to_string());
        }
        if let Some(win) = payload["info"]["model_context_window"].as_u64() {
            out.context_window_size = Some(win);
        }
        // Codex emits `event_msg` with `payload.type == "token_count"` and `info.last_token_usage`.
        if payload["type"].as_str() == Some("token_count") {
            let last = &payload["info"]["last_token_usage"];
            if last.is_object() {
                let raw_in = last["input_tokens"].as_u64().unwrap_or(0);
                let cached = last["cached_input_tokens"].as_u64().unwrap_or(0);
                let raw_out = last["output_tokens"].as_u64().unwrap_or(0);
                let reasoning = last["reasoning_output_tokens"].as_u64().unwrap_or(0);
                let fresh = raw_in.saturating_sub(cached);
                let vis_out = raw_out.saturating_sub(reasoning);
                let tokens = TokenBreakdown {
                    fresh_input: fresh,
                    cache_read: cached,
                    cache_write: 0,
                    cache_write_5m: 0,
                    cache_write_1h: 0,
                    output: vis_out,
                    thought: reasoning,
                };
                if !tokens.is_empty() {
                    let context_tokens = tokens.total_input();
                    out.api_calls.push(NativeApiCall {
                        ts_ms: parse_ts_ms(&v["timestamp"]),
                        model: current_model.clone(),
                        tokens,
                        context_tokens,
                        is_subagent: false,
                        subagent_id: None,
                    });
                }
            }
        }
    }

    if out.api_calls.is_empty() {
        return None;
    }
    finalize_native_stats(&mut out);
    Some(out)
}

fn finalize_native_stats(data: &mut NativeSessionData) {
    let mut prev_main_ctx: u64 = 0;
    let mut implicit_compactions: u32 = 0;
    for c in &data.api_calls {
        data.total_tokens.add(&c.tokens);
        if let Some(m) = &c.model {
            data.by_model.entry(m.clone()).or_default().add(&c.tokens);
            if !c.is_subagent {
                data.primary_model = Some(m.clone());
            }
        }
        if c.is_subagent {
            data.subagent_tokens = data.subagent_tokens.saturating_add(c.tokens.total());
            if let Some(id) = &c.subagent_id {
                let entry = data.subagent_by_id.entry(id.clone()).or_insert((None, 0));
                if c.model.is_some() {
                    entry.0 = c.model.clone();
                }
                entry.1 = entry.1.saturating_add(c.tokens.total());
            }
        } else {
            data.peak_context_tokens = data.peak_context_tokens.max(c.context_tokens);
            // Detect a significant context drop (>40% from >=40K) as an auto-compaction.
            if prev_main_ctx >= 40_000 && c.context_tokens > 0 && c.context_tokens * 100 < prev_main_ctx * 60 {
                let drop = prev_main_ctx.saturating_sub(c.context_tokens);
                data.compaction_drops.push((c.ts_ms, drop));
                implicit_compactions += 1;
            }
            if c.context_tokens > 0 {
                prev_main_ctx = c.context_tokens;
            }
        }
    }
    if data.compactions == 0 {
        data.compactions = implicit_compactions;
    }
}

fn find_file_in_subdirs(root: &Path, filename: &str, max_depth: usize) -> Option<PathBuf> {
    let candidate = root.join(filename);
    if candidate.is_file() {
        return Some(candidate);
    }
    if max_depth == 0 {
        return None;
    }
    let rd = std::fs::read_dir(root).ok()?;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file_in_subdirs(&path, filename, max_depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

fn find_matching_jsonl(root: &Path, needle: &str, max_depth: usize) -> Option<PathBuf> {
    let rd = std::fs::read_dir(root).ok()?;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if name.ends_with(".jsonl") && name.contains(needle) {
                    return Some(path);
                }
            }
        } else if path.is_dir() && max_depth > 0 {
            if let Some(found) = find_matching_jsonl(&path, needle, max_depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

fn parse_ts_ms(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        return Some(if n < 10_000_000_000 { n * 1000 } else { n });
    }
    let s = v.as_str()?;
    // Minimal RFC3339 parser (`YYYY-MM-DDTHH:MM:SS[.fff]Z`) without pulling chrono.
    if s.len() < 19 || &s[4..5] != "-" || &s[7..8] != "-" {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + min * 60 + sec) * 1000)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_claude_jsonl_with_ttl_tool_search_compaction_and_subagents() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("projects/myproj");
        let sub_dir = proj.join("sess-123/subagents");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let main_path = proj.join("sess-123.jsonl");
        let mut f = File::create(&main_path).unwrap();
        writeln!(f, r#"{{"timestamp":"2026-12-08T10:00:00Z","message":{{"id":"m1","model":"claude-opus-4-6","content":[{{"type":"tool_use","name":"ToolSearch","input":{{"query":"posthog"}}}}],"usage":{{"input_tokens":1000,"cache_read_input_tokens":50000,"cache_creation_input_tokens":5000,"cache_creation":{{"ephemeral_5m_input_tokens":4000,"ephemeral_1h_input_tokens":1000}},"output_tokens":500}}}}}}"#).unwrap();
        // Streaming duplicate of m1 with updated output_tokens should replace, not double-count.
        writeln!(f, r#"{{"timestamp":"2026-12-08T10:00:05Z","message":{{"id":"m1","model":"claude-opus-4-6","content":[],"usage":{{"input_tokens":1000,"cache_read_input_tokens":50000,"cache_creation_input_tokens":5000,"cache_creation":{{"ephemeral_5m_input_tokens":4000,"ephemeral_1h_input_tokens":1000}},"output_tokens":800}}}}}}"#).unwrap();
        // Compaction drop: 56K -> 20K
        writeln!(f, r#"{{"timestamp":"2026-12-08T10:05:00Z","message":{{"id":"m2","model":"claude-opus-4-6","content":[],"usage":{{"input_tokens":2000,"cache_read_input_tokens":18000,"cache_creation_input_tokens":0,"output_tokens":400}}}}}}"#).unwrap();

        let sub_path = sub_dir.join("agent-a1.jsonl");
        let mut sf = File::create(&sub_path).unwrap();
        writeln!(sf, r#"{{"timestamp":"2026-12-08T10:01:00Z","message":{{"id":"sm1","model":"claude-haiku-4-5","content":[],"usage":{{"input_tokens":500,"cache_read_input_tokens":4000,"cache_creation_input_tokens":0,"output_tokens":300}}}}}}"#).unwrap();

        let parsed = load_claude_session(dir.path(), "sess-123").unwrap();
        assert_eq!(parsed.primary_model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(parsed.native_tool_search_active, Some(true));
        assert_eq!(parsed.compactions, 1);
        assert_eq!(parsed.peak_context_tokens, 56_000);
        assert_eq!(parsed.total_tokens.cache_write_5m, 4_000);
        assert_eq!(parsed.total_tokens.cache_write_1h, 1_000);
        assert_eq!(parsed.total_tokens.output, 1_500);
        assert_eq!(parsed.subagent_runs, 1);
        assert_eq!(parsed.subagent_tokens, 4_800);
        assert!(parsed.by_model.contains_key("claude-haiku-4-5"));
    }

    #[test]
    fn parses_codex_rollout_jsonl() {
        let dir = tempfile::tempdir().unwrap();
        let sess = dir.path().join("sessions/2026/12/08");
        std::fs::create_dir_all(&sess).unwrap();
        let path = sess.join("rollout-2026-12-08-codex-abc.jsonl");
        let mut f = File::create(&path).unwrap();
        writeln!(f, r#"{{"timestamp":"2026-12-08T11:00:00Z","payload":{{"type":"turn_context","model":"gpt-5.3-codex"}}}}"#).unwrap();
        writeln!(f, r#"{{"timestamp":"2026-12-08T11:00:10Z","payload":{{"type":"token_count","info":{{"model_context_window":272000,"last_token_usage":{{"input_tokens":10000,"cached_input_tokens":7500,"output_tokens":1200,"reasoning_output_tokens":400}}}}}}}}"#).unwrap();

        let parsed = load_codex_session(dir.path(), "codex-abc").unwrap();
        assert_eq!(parsed.primary_model.as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(parsed.context_window_size, Some(272_000));
        assert_eq!(parsed.total_tokens.fresh_input, 2_500);
        assert_eq!(parsed.total_tokens.cache_read, 7_500);
        assert_eq!(parsed.total_tokens.output, 800);
        assert_eq!(parsed.total_tokens.thought, 400);
    }
}
