//! Domain types and method parameters shared by the host and clients.

pub mod agent;
pub mod connector;
pub mod device;
pub mod event;
pub mod host;
pub mod media;
pub mod push;
pub mod screen;
pub mod session;
pub mod workspace;

pub use agent::*;
pub use connector::*;
pub use device::*;
pub use event::*;
pub use host::*;
pub use media::*;
pub use push::*;
pub use screen::*;
pub use session::*;
pub use workspace::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn push_errors_say_whose_key_and_what_to_check() {
        let relay = push_error_text("InvalidProviderToken", true);
        assert!(relay.contains("relay's APNs key") && relay.contains("Keys on developer.apple.com"), "{relay}");
        assert!(push_error_text("InvalidProviderToken", false).contains("host's APNs key"));
        assert_eq!(push_error_text("could not reach the relay: timeout", true), "could not reach the relay: timeout");
        assert_eq!(push_error_text("Weird", true), "Not sent (Weird).");
        assert!(!push_error_text("BadDeviceToken", true).contains("  "), "no stray spaces from line breaks");
    }

    /// Gemini CLI sessions and profiles, stored and sent as `gemini`, load as Antigravity.
    #[test]
    fn gemini_is_antigravity() {
        assert_eq!(AgentKind::parse("gemini"), Some(AgentKind::Antigravity));
        assert_eq!(AgentKind::parse("agy"), Some(AgentKind::Antigravity));
        let k: AgentKind = serde_json::from_str("\"gemini\"").unwrap();
        assert_eq!(k, AgentKind::Antigravity);
        assert_eq!(serde_json::to_string(&k).unwrap(), "\"antigravity\"");
        assert_eq!(AgentKind::parse(k.as_str()), Some(k));
    }

    #[test]
    fn device_names_leave_out_the_id() {
        assert_eq!(device_display_name("iPhone (dev_1ff8d2a306a682421fd0)"), "iPhone");
        assert_eq!(device_display_name("Nico's iPhone"), "Nico's iPhone");
        assert_eq!(device_display_name("local"), "local");
    }

    #[test]
    fn connector_names_and_slugs() {
        assert_eq!(default_connector_name("mcp.sentry.dev", &[]), "Sentry");
        assert_eq!(
            default_connector_name("mcp.sentry.dev", &["sentry"]),
            "Sentry 2"
        );
        assert_eq!(
            default_connector_name("mcp.sentry.dev", &["Sentry", "Sentry 2"]),
            "Sentry 3"
        );
        assert_eq!(connector_slug("Sentry (work)"), "sentry_work");
        assert_eq!(connector_slug("GitHub Issues!"), "github_issues");
        assert_eq!(connector_slug("--"), "mcp");
    }

    #[test]
    fn state_machine() {
        use SessionState::*;
        assert!(Created.can_transition_to(Starting));
        assert!(Starting.can_transition_to(Idle));
        assert!(Idle.can_transition_to(Running));
        assert!(Running.can_transition_to(WaitingApproval));
        assert!(WaitingApproval.can_transition_to(Running));
        assert!(Running.can_transition_to(Idle));
        assert!(Idle.can_transition_to(Ended));
        for s in [Created, Starting, Idle, Running, WaitingApproval] {
            assert!(s.can_transition_to(Failed));
        }
        assert!(!Ended.can_transition_to(Idle));
        // Only `session.resume` leaves a terminal state, through `starting`.
        assert!(Ended.can_transition_to(Starting));
        assert!(Failed.can_transition_to(Starting));
        assert!(!Failed.can_transition_to(Running));
        assert!(!Ended.can_transition_to(Failed));
        assert!(!Created.can_transition_to(Running));
        assert!(!Idle.can_transition_to(WaitingApproval));
    }

    #[test]
    fn event_type_names() {
        assert_eq!(EventType::parse("net.denied"), Some(EventType::NetDenied));
        assert_eq!(EventType::parse("agent.file"), Some(EventType::AgentFile));
        assert_eq!(EventType::AgentFile.as_str(), "agent.file");
        assert_eq!(
            serde_json::to_value(EventType::TurnEnd).unwrap(),
            Value::String("turn.end".into())
        );
        assert_eq!(EventType::ToolResult.as_str(), "tool.result");
    }

    #[test]
    fn finds_pull_request_links() {
        let pr = |t: &str| SessionPullRequest::find_in(t).map(|p| (p.number, p.url));
        assert_eq!(pr("https://github.com/o/r/pull/48\n"), Some((48, "https://github.com/o/r/pull/48".into())));
        assert_eq!(
            pr("Creating pull request for a into main in o/r\n\nhttps://ghe.example.com/o/r/pull/48483"),
            Some((48483, "https://ghe.example.com/o/r/pull/48483".into()))
        );
        assert_eq!(
            pr("a pull request for branch \"x\" into branch \"main\" already exists:\nhttps://github.com/o/r/pull/7."),
            Some((7, "https://github.com/o/r/pull/7".into()))
        );
        assert_eq!(pr("see https://github.com/o/r/pull/1 then https://github.com/o/r/pull/2"), Some((2, "https://github.com/o/r/pull/2".into())));
        assert_eq!(pr("https://github.com/o/r/pull/48/files"), None);
        assert_eq!(pr("https://github.com/o/r/issues/48"), None);
        assert_eq!(pr("http://github.com/o/r/pull/48"), None);
        assert_eq!(pr("https://github.com/o/r/pull/abc"), None);
        assert_eq!(pr("error: no commits between main and x"), None);
    }
}
