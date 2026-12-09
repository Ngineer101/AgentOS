//! Per-model pricing table (USD per 1M tokens) and exact cache-savings math.
//!
//! Resolution order for any model:
//! 1. Exact billed USD reported directly by a model gateway (Vercel AI Gateway /
//!    OpenRouter) or ACP `usage_update.cost`.
//! 2. Dynamic per-model pricing cached from gateway `/v1/models` responses (if observed).
//! 3. Built-in per-model rate table (covering Claude 4.x/3.x, GPT-5/4.1/Codex/o3,
//!    Gemini 2.5/3, Kimi K2/K2.5, DeepSeek, Qwen, GLM).

use agenthost_proto::{AgentKind, TokenBreakdown};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Pricing rates in USD per 1,000,000 tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricing {
    pub input_per_m: f64,
    pub cache_read_per_m: f64,
    pub cache_write_5m_per_m: f64,
    pub cache_write_1h_per_m: f64,
    pub output_per_m: f64,
    pub context_window: u64,
}

static DYNAMIC_PRICING: OnceLock<Mutex<HashMap<String, ModelPricing>>> = OnceLock::new();

fn dynamic_map() -> &'static Mutex<HashMap<String, ModelPricing>> {
    DYNAMIC_PRICING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record per-model pricing parsed from a gateway `/v1/models` response.
pub fn record_dynamic_pricing(model_id: &str, pricing: ModelPricing) {
    if let Ok(mut map) = dynamic_map().lock() {
        map.insert(normalize_model_id(model_id), pricing);
    }
}

/// Strip provider prefix (`vercel/`, `anthropic/`, `openai/`, etc.) and lowercase.
pub fn normalize_model_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.rsplit_once('/') {
        Some((_, tail)) if !tail.is_empty() => tail.to_string(),
        _ => trimmed,
    }
}

/// Look up pricing for a specific model ID, with sensible per-agent fallback when
/// a session hasn't recorded its model ID yet.
pub fn pricing_for(model_id: Option<&str>, agent: AgentKind) -> ModelPricing {
    if let Some(raw) = model_id {
        let full = raw.trim().to_ascii_lowercase();
        let norm = normalize_model_id(raw);
        if let Ok(map) = dynamic_map().lock() {
            if let Some(&p) = map.get(&full).or_else(|| map.get(&norm)) {
                return p;
            }
        }
        if let Some(p) = builtin_pricing(&norm) {
            return p;
        }
    }
    match agent {
        AgentKind::Claude => CLAUDE_SONNET_4,
        AgentKind::Codex => GPT_5_CODEX,
        AgentKind::Antigravity => GEMINI_3_PRO,
        AgentKind::Opencode => KIMI_K2_5,
        AgentKind::Cursor => CLAUDE_SONNET_4,
        AgentKind::Fake => ModelPricing {
            input_per_m: 1.0,
            cache_read_per_m: 0.1,
            cache_write_5m_per_m: 1.25,
            cache_write_1h_per_m: 2.0,
            output_per_m: 3.0,
            context_window: 200_000,
        },
    }
}

const CLAUDE_OPUS_4_5_6: ModelPricing = ModelPricing {
    input_per_m: 5.0,
    cache_read_per_m: 0.50,
    cache_write_5m_per_m: 6.25,
    cache_write_1h_per_m: 10.0,
    output_per_m: 25.0,
    context_window: 200_000,
};

const CLAUDE_OPUS_4_0: ModelPricing = ModelPricing {
    input_per_m: 15.0,
    cache_read_per_m: 1.50,
    cache_write_5m_per_m: 18.75,
    cache_write_1h_per_m: 30.0,
    output_per_m: 75.0,
    context_window: 200_000,
};

const CLAUDE_SONNET_4: ModelPricing = ModelPricing {
    input_per_m: 3.0,
    cache_read_per_m: 0.30,
    cache_write_5m_per_m: 3.75,
    cache_write_1h_per_m: 6.0,
    output_per_m: 15.0,
    context_window: 200_000,
};

const CLAUDE_HAIKU_4_5: ModelPricing = ModelPricing {
    input_per_m: 1.0,
    cache_read_per_m: 0.10,
    cache_write_5m_per_m: 1.25,
    cache_write_1h_per_m: 2.0,
    output_per_m: 5.0,
    context_window: 200_000,
};

const GPT_5_CODEX: ModelPricing = ModelPricing {
    input_per_m: 1.50,
    cache_read_per_m: 0.15,
    cache_write_5m_per_m: 1.50,
    cache_write_1h_per_m: 1.50,
    output_per_m: 12.0,
    context_window: 272_000,
};

const GPT_5: ModelPricing = ModelPricing {
    input_per_m: 1.25,
    cache_read_per_m: 0.125,
    cache_write_5m_per_m: 1.25,
    cache_write_1h_per_m: 1.25,
    output_per_m: 10.0,
    context_window: 272_000,
};

const GPT_4_1: ModelPricing = ModelPricing {
    input_per_m: 2.0,
    cache_read_per_m: 0.50,
    cache_write_5m_per_m: 2.0,
    cache_write_1h_per_m: 2.0,
    output_per_m: 8.0,
    context_window: 1_000_000,
};

const GEMINI_3_PRO: ModelPricing = ModelPricing {
    input_per_m: 2.0,
    cache_read_per_m: 0.20,
    cache_write_5m_per_m: 2.0,
    cache_write_1h_per_m: 2.0,
    output_per_m: 12.0,
    context_window: 1_000_000,
};

const GEMINI_FLASH: ModelPricing = ModelPricing {
    input_per_m: 0.30,
    cache_read_per_m: 0.03,
    cache_write_5m_per_m: 0.30,
    cache_write_1h_per_m: 0.30,
    output_per_m: 2.50,
    context_window: 1_000_000,
};

const KIMI_K2_5: ModelPricing = ModelPricing {
    input_per_m: 0.60,
    cache_read_per_m: 0.15,
    cache_write_5m_per_m: 0.60,
    cache_write_1h_per_m: 0.60,
    output_per_m: 2.50,
    context_window: 256_000,
};

const DEEPSEEK_V3: ModelPricing = ModelPricing {
    input_per_m: 0.28,
    cache_read_per_m: 0.028,
    cache_write_5m_per_m: 0.28,
    cache_write_1h_per_m: 0.28,
    output_per_m: 0.42,
    context_window: 128_000,
};

const QWEN_CODER: ModelPricing = ModelPricing {
    input_per_m: 0.40,
    cache_read_per_m: 0.08,
    cache_write_5m_per_m: 0.40,
    cache_write_1h_per_m: 0.40,
    output_per_m: 1.60,
    context_window: 256_000,
};

const GLM_4: ModelPricing = ModelPricing {
    input_per_m: 0.50,
    cache_read_per_m: 0.10,
    cache_write_5m_per_m: 0.50,
    cache_write_1h_per_m: 0.50,
    output_per_m: 2.00,
    context_window: 128_000,
};

fn builtin_pricing(norm: &str) -> Option<ModelPricing> {
    if norm.contains("opus-4-6") || norm.contains("opus-4-5") || norm.contains("opus-4.6") || norm.contains("opus-4.5") {
        Some(CLAUDE_OPUS_4_5_6)
    } else if norm.contains("opus") {
        Some(CLAUDE_OPUS_4_0)
    } else if norm.contains("sonnet") {
        Some(CLAUDE_SONNET_4)
    } else if norm.contains("haiku") {
        Some(CLAUDE_HAIKU_4_5)
    } else if norm.contains("codex") || norm.contains("gpt-5.3") || norm.contains("gpt-5.2") {
        Some(GPT_5_CODEX)
    } else if norm.contains("gpt-5") || norm.contains("o3") || norm.contains("o4") {
        Some(GPT_5)
    } else if norm.contains("gpt-4") {
        Some(GPT_4_1)
    } else if norm.contains("gemini") && norm.contains("flash") {
        Some(GEMINI_FLASH)
    } else if norm.contains("gemini") {
        Some(GEMINI_3_PRO)
    } else if norm.contains("kimi") {
        Some(KIMI_K2_5)
    } else if norm.contains("deepseek") {
        Some(DEEPSEEK_V3)
    } else if norm.contains("qwen") {
        Some(QWEN_CODER)
    } else if norm.contains("glm") {
        Some(GLM_4)
    } else {
        None
    }
}

/// Compute `(cost_usd, net_cache_savings_usd)` for `tokens` using `pricing`.
///
/// Net cache savings accounts for both the cache-read discount AND any cache-write
/// premium (Anthropic 5m = 1.25×, 1h = 2×), so it reflects true net dollar savings.
pub fn compute_cost_and_savings(tokens: &TokenBreakdown, p: ModelPricing) -> (f64, f64) {
    let m = 1_000_000.0;
    let cw_5m = tokens.cache_write_5m;
    let cw_1h = tokens.cache_write_1h;
    let cw_rem = tokens.cache_write.saturating_sub(cw_5m.saturating_add(cw_1h));
    // Unclassified cache writes default to the 5m ephemeral rate.
    let cw_5m_total = cw_5m.saturating_add(cw_rem);

    let fresh_cost = (tokens.fresh_input as f64 / m) * p.input_per_m;
    let read_cost = (tokens.cache_read as f64 / m) * p.cache_read_per_m;
    let write_cost = (cw_5m_total as f64 / m) * p.cache_write_5m_per_m
        + (cw_1h as f64 / m) * p.cache_write_1h_per_m;
    let out_cost = (tokens.total_output() as f64 / m) * p.output_per_m;
    let total_cost = fresh_cost + read_cost + write_cost + out_cost;

    let without_cache_input_cost = (tokens.total_input() as f64 / m) * p.input_per_m;
    let actual_input_cost = fresh_cost + read_cost + write_cost;
    let net_saved = (without_cache_input_cost - actual_input_cost).max(0.0);

    (total_cost, net_saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_cache_ttl_pricing_and_net_savings() {
        let p = pricing_for(Some("claude-opus-4-6"), AgentKind::Claude);
        let t = TokenBreakdown {
            fresh_input: 1_000_000,
            cache_read: 10_000_000,
            cache_write: 1_000_000,
            cache_write_5m: 800_000,
            cache_write_1h: 200_000,
            output: 200_000,
            thought: 100_000,
        };
        let (cost, saved) = compute_cost_and_savings(&t, p);
        // Fresh: $5.00, Read: $5.00, Write: 0.8*6.25 ($5.00) + 0.2*10.0 ($2.00) = $7.00, Out+Think: 0.3*25 = $7.50 -> $24.50
        assert!((cost - 24.50).abs() < 0.001, "cost={cost}");
        // Without cache: 12M * $5 = $60; actual input = $17 -> net saved = $43.00
        assert!((saved - 43.00).abs() < 0.001, "saved={saved}");
    }

    #[test]
    fn provider_prefix_normalizes_for_gateway_models() {
        let p = pricing_for(Some("vercel/moonshotai/kimi-k2.5"), AgentKind::Opencode);
        assert_eq!(p.input_per_m, KIMI_K2_5.input_per_m);
    }
}
