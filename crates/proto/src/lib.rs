//! Shared protocol for AgentOS.
//!
//! Both the desktop (over the host's Unix socket) and the phone (over the
//! encrypted relay tunnel) speak exactly this protocol. It is JSON-RPC 2.0
//! with one message per line on stream transports.

pub mod automation;
pub mod browser;
pub mod hookseal;
pub mod jsonrpc;
pub mod login;
pub mod memory;
pub mod message_pin;
pub mod methods;
pub mod model_gateway;
pub mod note;
pub mod review;
pub mod stats;
pub mod skill;
pub mod screen;
pub mod files;
pub mod terminal;
pub mod tunnel;
pub mod types;
pub mod update;
pub mod usage;

pub use jsonrpc::{Message, Notification, Request, Response, RpcError};
pub use automation::*;
pub use browser::*;
pub use login::*;
pub use memory::*;
pub use message_pin::*;
pub use model_gateway::*;
pub use note::*;
pub use review::*;
pub use stats::*;
pub use skill::*;
pub use files::*;
pub use terminal::*;
pub use types::*;
pub use update::*;
pub use usage::*;

/// Version of the client protocol. `hello` refuses clients on an older version.
///
/// 2: attachments (`upload.*`, `session.prompt` `attachments`) and voice input
/// (`voice.*`). Clients show those controls only for hosts on 2 or newer.
/// 3: screen sharing (`screen.*`).
/// 4: push notifications (`push.*`).
/// 5: automations (`automation.*`), `Session.automation_id`.
/// 6: notifications through a relay (`push.register` `gateway`), so the
/// host needs no APNs key.
/// 7: images sent with prompts can be read back (`attachment.read`).
/// 8: pinned sessions (`session.pin`, `Session.pinned_at`).
/// 9: notes (`note.*`, `session.create` `note_id`).
/// 10: terminals (`terminal.*`), admin only.
/// 11: a session's changes and files (`session.changes`, `session.files`,
/// `session.file_read`).
/// 12: a browser per workspace (`browser.*`), admin only.
/// 13: files agents send you (`agent.file` events, read with
/// `attachment.read`), such as recordings of the browser.
/// 14: a desktop app says when you are at it (`client.presence`); phones are
/// not notified meanwhile.
/// 15: messages sent while the agent works wait their turn, and the log says
/// what became of each (`prompt` events with `tracked`, `prompt.dropped`,
/// `Session::queue_paused`, `session.prompt_remove`, `session.queue_resume`).
/// 16: skills (`skill.*`, `Workspace::skills`).
/// 17: sign an agent in from any device (`agent.login_*`,
/// `AgentStatus.sign_in`).
/// 18: model gateways (`model_gateway.*`), whose models agents such as
/// OpenCode use with a key only the host holds.
/// 19: workspace memory (`memory.*`, `Workspace::memory`, `memory` in the
/// `session.state` event that starts a session's first turn).
/// 20: an ended, failed or archived session can be started again with its
/// conversation (`session.resume`).
/// 21: the slash commands a session's agent takes, skills included
/// (`Session::commands`).
/// 22: approval modes (`Session::approval_mode`, `session.set_approval_mode`,
/// `approval.settings`, `approval.set_still_ask`); a tool call that ran
/// without asking because of the mode says so (`ran_without_asking` on its
/// `tool.result`).
/// 23: usage numbers for a Home screen (`stats.get`).
/// 24: a session asks before reaching a host that is not allowed (an
/// approval with `tool` `network`, arguments `{host, port}`); answering yes
/// lets that session reach it (`Session::allowed_hosts`), as does
/// `session.allow_host` after a refusal.
/// 25: OpenCode signs in from any device with an API key
/// (`AgentLogin::answer`); a turn that failed for want of a login says
/// whether it can be signed in from the app (`sign_in` on its `turn.end`).
/// 26: an automation can ask a command first and start a run only when it
/// prints something (`Automation::check`, `Automation::check_status`); an
/// approval may be for the desktop only (`desktop_only` in its arguments),
/// as the one for an automation an agent asks to create is when it has a
/// check or pre-approved tools.
/// 27: workspace memory notebook (`memory.pages`, `memory.page_save`,
/// `memory.page_delete`, `memory.revisions`, `memory.revert`,
/// `memory.consolidate`), with Brief + Topic Pages, auto-consolidation, and
/// a reversible changelog.
/// 28: session forking (`session.fork`, `session.fork_preview`,
/// `Session::forked_from`, `session.cursor` events for earlier-message forks
/// and per-turn git checkpoints).
/// 29: expanded Home screen stats in `stats.get` (parallelism, autonomy,
/// remote activity, off-hours work, per-project breakdown and token usage).
/// 30: in-place prompt editing (`session.edit_preview`, `session.edit_prompt`,
/// `session.rewound` events) that rewinds conversation context and optionally
/// restores pre-turn workspace files.
/// 31: deep token usage, context overhead & session forensics (`usage.get`,
/// `usage.session`, `usage.set_deferral`), per-connector schema weights and
/// harness-aware MCP delivery mode (`Connector::delivery_mode`).
/// 32: provider quota and rate-limit windows (`usage.quotas`) across Claude,
/// Codex, Antigravity/Gemini and local daily/weekly activity.
/// 33: streaming text paced by the client (`delta_ack` in `hello`, the
/// `session.delta_ack` notification): one batch of `session.delta` in flight
/// per session, the rest merged, so a slow link never queues stale text.
/// 34: `usage.quotas` answers at once when asked with `progressive` and
/// sends each login's limits as `usage.quota_changed` when they arrive;
/// `ProviderQuota::refreshing` and `ProviderQuota::needs_sign_in`.
/// 35: a session can be handed to another agent or login in place
/// (`session.handoff`, `agent.changed` events): same files, branch and
/// queue, a new conversation that starts with the host's brief of the old one.
/// 36: runtime relay configuration (`relay.set`, admin only), persisted on the
/// host so setting or changing the relay needs no restart or reinstall.
/// 37: unified hybrid collaboration primitives — spatial review pins
/// (`review_pin.*`, `review_pin.changed`, `review_pin.applied`) and
/// structured untrusted agent decisions (`decision.*`, `decision.changed`,
/// `decision.requested`, `decision.resolved`, `agenthost__ask_decision`).
/// 38: signed self-updates and version visibility (`host.update_status`,
/// `host.update_check`, `host.update_apply`, `host.update_changed`). Paired
/// devices may trigger signed upgrades from the compiled-in repository; the
/// host verifies the Ed25519 release signature and never downgrades.
/// 39: rich session chat UI and message/section pins (`message_pin.*`,
/// `message_pin.changed`), plus upgraded structured agent choices supporting
/// multi-select, custom "Other", and multi-question cards (`AgentDecision` /
/// `DecisionAnswerParams`).
/// 40: richer file viewer and fast code search — chunked binary file reading
/// (`session.file_read_bytes`), MIME metadata on `SessionFile`, and fast
/// workspace content search (`session.file_search`).
pub const PROTOCOL_VERSION: u32 = 40;

/// Oldest client protocol version the host still accepts.
pub const MIN_PROTOCOL_VERSION: u32 = 1;
