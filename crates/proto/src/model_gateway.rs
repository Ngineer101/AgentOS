//! Model gateways (protocol 18): a service such as Vercel AI Gateway that
//! serves many providers' models behind one API key. Agents that can use one
//! (OpenCode) get its models; the key stays on the host, which adds it to
//! each request on the way out, so no agent ever sees it.

use crate::AgentKind;
use serde::{Deserialize, Serialize};

/// A gateway service the host knows how to reach. One of each can be set up.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ModelGatewayKind {
    Vercel,
}

impl ModelGatewayKind {
    pub const ALL: [ModelGatewayKind; 1] = [ModelGatewayKind::Vercel];

    pub fn as_str(&self) -> &'static str {
        match self {
            ModelGatewayKind::Vercel => "vercel",
        }
    }

    pub fn parse(s: &str) -> Option<ModelGatewayKind> {
        ModelGatewayKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            ModelGatewayKind::Vercel => "Vercel AI Gateway",
        }
    }

    /// Where you create the key.
    pub fn key_page(&self) -> &'static str {
        match self {
            ModelGatewayKind::Vercel => "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai%2Fapi-keys",
        }
    }

    /// The agents that get this gateway's models.
    pub fn agents(&self) -> &'static [AgentKind] {
        match self {
            ModelGatewayKind::Vercel => &[AgentKind::Opencode],
        }
    }
}

/// A gateway that is set up. Never carries the key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelGateway {
    pub kind: ModelGatewayKind,
    pub display_name: String,
    /// The key's last four characters, to tell keys apart.
    pub key_hint: String,
    /// The agents that get its models.
    pub agents: Vec<AgentKind>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// `model_gateway.set`: set a gateway up, or replace its key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelGatewaySetParams {
    pub kind: ModelGatewayKind,
    pub api_key: String,
}

/// `model_gateway.remove`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelGatewayRef {
    pub kind: ModelGatewayKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for k in ModelGatewayKind::ALL {
            assert_eq!(ModelGatewayKind::parse(k.as_str()), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), serde_json::json!(k.as_str()));
        }
    }
}
