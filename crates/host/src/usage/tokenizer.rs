//! Exact BPE token counting (`tiktoken-rs` `o200k_base`) with a bounded
//! in-memory hash cache so repeated schema / skill / payload tokenization stays
//! instantaneous across `usage.get` calls.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tiktoken_rs::CoreBPE;

const CACHE_MAX_ENTRIES: usize = 4096;

static BPE: OnceLock<Option<CoreBPE>> = OnceLock::new();
static CACHE: OnceLock<Mutex<HashMap<[u8; 32], u64>>> = OnceLock::new();

fn bpe() -> Option<&'static CoreBPE> {
    BPE.get_or_init(|| tiktoken_rs::o200k_base().ok()).as_ref()
}

fn cache() -> &'static Mutex<HashMap<[u8; 32], u64>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Count tokens in `text` using `o200k_base` BPE (falling back to byte/4 only
/// if initialization unexpectedly fails). Results for strings >= 128 bytes are
/// memoized by SHA-256 digest.
pub fn count_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let use_cache = text.len() >= 128;
    let key = if use_cache {
        let mut h = Sha256::new();
        h.update(text.as_bytes());
        let digest: [u8; 32] = h.finalize().into();
        if let Ok(map) = cache().lock() {
            if let Some(&n) = map.get(&digest) {
                return n;
            }
        }
        Some(digest)
    } else {
        None
    };

    let count = match bpe() {
        Some(enc) => enc.encode_with_special_tokens(text).len() as u64,
        None => (text.len() as u64).div_ceil(4),
    };

    if let Some(digest) = key {
        if let Ok(mut map) = cache().lock() {
            if map.len() >= CACHE_MAX_ENTRIES {
                map.clear();
            }
            map.insert(digest, count);
        }
    }
    count
}

/// Measure a tool's exposed MCP JSON declaration (`name` + `description` + `inputSchema`)
/// in `(bytes, tokens)`.
pub fn tool_schema_size(name: &str, description: Option<&str>, definition: &Value) -> (u64, u64) {
    let mut payload = serde_json::json!({
        "name": name,
        "description": description.unwrap_or_default(),
    });
    if let Some(schema) = definition.get("inputSchema") {
        payload["inputSchema"] = schema.clone();
    } else {
        payload["inputSchema"] = serde_json::json!({"type": "object"});
    }
    let serialized = payload.to_string();
    (serialized.len() as u64, count_tokens(&serialized))
}

/// Measure a pre-built exposed MCP tool definition `Value` in `(bytes, tokens)`.
pub fn tool_value_size(def: &Value) -> (u64, u64) {
    let name = def["name"].as_str().unwrap_or_default();
    let desc = def["description"].as_str();
    tool_schema_size(name, desc, def)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_real_bpe_tokens_and_caches() {
        assert_eq!(count_tokens(""), 0);
        let sample = "Hello, world! This is a realistic JSON tool schema description for PostHog analytics.";
        let a = count_tokens(sample);
        assert!(a > 10 && a < 30, "unexpected token count {a}");

        let big = sample.repeat(10);
        let t1 = count_tokens(&big);
        let t2 = count_tokens(&big);
        assert_eq!(t1, t2);
        assert!(t1 > 100);
    }

    #[test]
    fn measures_tool_schema_bytes_and_tokens() {
        let def = serde_json::json!({
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "HogQL query to execute"}
                },
                "required": ["query"]
            }
        });
        let (bytes, tokens) = tool_schema_size("posthog__exec", Some("Execute PostHog query"), &def);
        assert!(bytes > 100);
        assert!(tokens > 20 && tokens < bytes);
    }
}
