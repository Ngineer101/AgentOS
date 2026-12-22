//! Shared host state handed to every component.

use crate::bus::{Bus, BusMsg};
use crate::config::HostConfig;
use crate::store::Store;
use agenthost_proto::{Event, EventType, Session, SessionState};
use anyhow::Result;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Implemented by the MCP gateway; sessions register with it.
pub trait GatewayApi: Send + Sync {
    /// Register a session; returns the URL the agent should use.
    fn register_session(&self, session_id: &str, workspace_id: &str) -> Option<String>;
    fn unregister_session(&self, session_id: &str);
    /// Unix socket the egress proxy forwards the internal gateway name to.
    fn socket_path(&self) -> PathBuf;
    /// Ask you, like any other approval, whether a session may reach a host
    /// it is not allowed to. Dropping the future withdraws the question.
    fn ask_network<'a>(
        &'a self,
        session_id: &'a str,
        host: &'a str,
        port: u16,
    ) -> futures::future::BoxFuture<'a, crate::proxy::Asked>;
}

pub struct Ctx {
    pub cfg: HostConfig,
    pub store: Arc<Store>,
    pub bus: Bus,
    pub host_id: String,
    pub gateway: OnceLock<Arc<dyn GatewayApi>>,
    pub audit: crate::audit::Audit,
    pub uploads: crate::uploads::Uploads,
    pub voice: Arc<crate::voice::Voice>,
    /// Set the moment the host is told to stop. A service manager may signal
    /// the agents at the same time as the host; an agent that exits then is
    /// the host stopping, not the session failing.
    pub stopping: AtomicBool,
    /// Whether you are at a desktop app, which keeps notifications off phones.
    pub presence: crate::presence::Presence,
    /// Model gateways and their keys (see [`crate::model_gateways`]).
    pub models: Arc<crate::model_gateways::ModelGateways>,
    /// Workspaces currently running a background memory consolidation pass.
    pub memory_consolidator: crate::memory_consolidate::Consolidator,
    /// Short-TTL cache for provider quota snapshots (`usage.quotas`).
    pub quota_cache: crate::usage::quotas::QuotaCache,
}

impl Ctx {
    pub fn set_stopping(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Append an event and publish it.
    pub fn append(&self, session_id: &str, kind: EventType, payload: Value) -> Result<Event> {
        let ev = self.store.append_event(session_id, kind, payload)?;
        self.bus.publish(BusMsg::Event(ev.clone()));
        if kind == EventType::TurnEnd {
            if let Ok(done) = self.store.review_pin_complete_applying(session_id) {
                for pin in done {
                    self.bus.publish(BusMsg::ReviewPinChanged(
                        agenthost_proto::ReviewPinChanged {
                            session_id: session_id.to_string(),
                            pin_id: pin.pin_id.clone(),
                            pin: Some(pin),
                            removed: false,
                        },
                    ));
                }
            }
        }
        Ok(ev)
    }

    /// Waiting prompts that will not be sent: recorded and published.
    pub fn drop_prompts(&self, session_id: &str, seqs: &[i64], reason: &str) {
        match self.store.drop_prompts(session_id, seqs, reason) {
            Ok(events) => {
                for ev in events {
                    self.bus.publish(BusMsg::Event(ev));
                }
            }
            Err(e) => tracing::error!(session = %session_id, "drop waiting prompts: {e:#}"),
        }
    }

    /// Every prompt still waiting in a session will not be sent, and nothing
    /// is held back there any more (the session ended or failed).
    pub fn drop_queued(&self, session_id: &str, reason: &str) {
        let seqs: Vec<i64> = match self.store.queued_prompts(session_id) {
            Ok(q) => q.iter().map(|e| e.seq).collect(),
            Err(e) => {
                tracing::error!(session = %session_id, "read waiting prompts: {e:#}");
                return;
            }
        };
        if !seqs.is_empty() {
            self.drop_prompts(session_id, &seqs, reason);
        }
        if let Ok(true) = self.store.session_set_queue_paused(session_id, false) {
            self.publish_session(session_id);
        }
    }

    /// Change state, record it, publish both the event and the session.
    pub fn set_state(
        &self,
        session_id: &str,
        state: SessionState,
        reason: Option<&str>,
        extra: Option<Value>,
    ) -> Result<Session> {
        let (s, ev) = self.store.set_state(session_id, state, reason, extra)?;
        self.bus.publish(BusMsg::Event(ev));
        self.bus.publish(BusMsg::SessionChanged(s.clone()));
        Ok(s)
    }

    pub fn publish_session(&self, session_id: &str) {
        if let Ok(Some(s)) = self.store.session_get(session_id) {
            self.bus.publish(BusMsg::SessionChanged(s));
        }
    }
}
