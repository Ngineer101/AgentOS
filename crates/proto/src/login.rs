//! Signing an agent in from any device (protocol 17).
//!
//! An agent's own login command wants a browser. The host runs that command
//! and hands its sign-in page to the client: you sign in there, in your own
//! browser, and (for agents that ask for one) paste the code the page ends
//! with back, which the host types into the waiting command. Started at the
//! computer itself, the page opens there and no code is needed.
//!
//! A phone may do this: the host runs only the agent's own login command, and
//! the account is the one you sign in to in your browser.

use crate::AgentKind;
use serde::{Deserialize, Serialize};

/// Longest code `agent.login_code` takes, in bytes.
pub const MAX_LOGIN_CODE: usize = 4096;
/// A sign-in nobody finishes is stopped after this long.
pub const LOGIN_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentLoginState {
    /// The login command is starting; no page yet.
    Starting,
    /// `url` is the page to sign in on; `wants_code` says whether to paste a code back.
    Waiting,
    /// The code was handed over; the agent is checking it.
    Checking,
    Done,
    /// `message` says why.
    Failed,
    Cancelled,
}

impl AgentLoginState {
    /// Over: nothing more will happen to this sign-in.
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// What a sign-in wants pasted back (protocol 25).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentLoginAnswer {
    /// The code the sign-in page ends with.
    #[default]
    Code,
    /// An API key: `url` is the dashboard where you make one. Show it as a
    /// secret (OpenCode).
    ApiKey,
}

impl AgentLoginAnswer {
    pub fn is_code(&self) -> bool {
        *self == Self::Code
    }
}

/// One sign-in of one login of an agent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentLogin {
    pub login_id: String,
    pub agent: AgentKind,
    /// As in [`crate::AgentStatus::profile_id`]: the agent's name for its default login.
    pub profile_id: String,
    pub state: AgentLoginState,
    /// The page to sign in on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The page ends with a code to send with `agent.login_code`.
    #[serde(default)]
    pub wants_code: bool,
    /// What to send with `agent.login_code`: a code, or an API key (protocol 25).
    #[serde(default, skip_serializing_if = "AgentLoginAnswer::is_code")]
    pub answer: AgentLoginAnswer,
    /// Why it failed, in the agent's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub started_at: i64,
}

/// `agent.login_start`: returns the [`AgentLogin`] once its page is known. A
/// sign-in of the same login that is still waiting is returned as it is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentLoginStartParams {
    pub agent: AgentKind,
    /// Omitted, or the agent's own name: its default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

/// `agent.login_code`: the code the sign-in page showed. Returns the [`AgentLogin`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentLoginCodeParams {
    pub login_id: String,
    pub code: String,
}

/// `agent.login_cancel`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentLoginRef {
    pub login_id: String,
}
