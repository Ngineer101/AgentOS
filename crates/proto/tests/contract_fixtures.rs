//! Golden JSON contract fixtures shared with the iOS test suite.
#![recursion_limit = "256"]
//!
//! `ios/AgentHostTests/Fixtures/ios_contract.json` is produced directly from
//! the live Rust protocol types and constants in `agenthost-proto`. Swift's
//! `CoreTests` decodes every fixture into its hand-maintained `Codable` models
//! and asserts constant parity, catching Rust ↔ Swift drift in CI.
//!
//! To regenerate after an intentional protocol change:
//!
//!     UPDATE_CONTRACT_FIXTURES=1 cargo test -p agenthost-proto --test contract_fixtures

use agenthost_proto::jsonrpc::codes;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::{json, Value};
use std::path::PathBuf;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ios/AgentHostTests/Fixtures/ios_contract.json")
}

fn build_contract() -> Value {
    let host_info = HostInfo {
        host_id: "host_1".into(),
        version: "0.1.0".into(),
        os: "linux".into(),
        protocol_version: PROTOCOL_VERSION,
        agents: vec![AgentStatus {
            agent: AgentKind::Claude,
            display_name: "Claude Code".into(),
            installed: true,
            version: Some("1.0.0".into()),
            logged_in: true,
            available: true,
            problem: None,
            fix: None,
            sign_in: true,
            profile_id: Some("claude".into()),
            profile_name: None,
            config_dir: None,
        }],
        sandbox: SandboxHealth {
            backend: "bubblewrap".into(),
            ok: true,
            prerequisites: vec![Prerequisite {
                name: "bwrap".into(),
                present: true,
                install: None,
            }],
            runtime_version: Some("0.9.0".into()),
            problem: None,
        },
        relay: RelayStatus {
            configured: true,
            connected: true,
            url: Some("wss://relay.example.com".into()),
            error: None,
        },
    };

    let workspace = Workspace {
        workspace_id: "ws_1".into(),
        name: "AgentOS".into(),
        path: "/home/user/AgentOS".into(),
        kind: WorkspaceKind::Repo,
        network: NetworkProfile {
            presets: vec![NetworkPreset::Packages],
            custom_hosts: vec!["api.example.com".into()],
        },
        connectors: vec!["conn_1".into()],
        skills: WorkspaceSkills::default(),
        memory: WorkspaceMemory::default(),
        created_at: 1_700_000_000_000,
        default_agent: Some(AgentKind::Claude),
        default_profile_id: Some("claude".into()),
    };

    let session = Session {
        session_id: "ses_1".into(),
        workspace_id: "ws_1".into(),
        agent: AgentKind::Claude,
        profile_id: Some("claude".into()),
        state: SessionState::Idle,
        state_reason: None,
        acp_session_id: Some("acp_1".into()),
        title: Some("Refactor protocol".into()),
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_001_000,
        last_seq: 4,
        archived_at: None,
        pinned_at: Some(1_700_000_000_500),
        worktree: Some(SessionWorktree {
            path: "/tmp/wt".into(),
            branch: "agenthost/ses_1".into(),
        }),
        config_options: vec![SessionConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: Some("Model to run".into()),
            category: Some("model".into()),
            current_value: "claude-sonnet".into(),
            options: vec![SessionConfigValue {
                value: "claude-sonnet".into(),
                name: "Sonnet".into(),
                description: Some("Balanced".into()),
            }],
        }],
        side_questions: true,
        pull_request: Some(SessionPullRequest {
            number: 42,
            url: "https://github.com/org/repo/pull/42".into(),
            state: Some(PullRequestState::Open),
        }),
        automation_id: Some("auto_1".into()),
        queue_paused: false,
        commands: vec![SessionCommand {
            name: "review".into(),
            description: "Review changes".into(),
            hint: Some("branch".into()),
        }],
        approval_mode: ApprovalMode::AskLess,
        allowed_hosts: vec!["api.example.com".into()],
        forked_from: Some(SessionForkOrigin {
            session_id: "ses_0".into(),
            title: Some("Original task".into()),
            branch: Some("agenthost/ses_0".into()),
        }),
    };

    let event = Event {
        session_id: "ses_1".into(),
        seq: 1,
        kind: EventType::Prompt,
        payload: json!({"text": "hi", "prompt_id": "p1", "tracked": true}),
        ts: 1_700_000_000_100,
    };

    let session_delta = SessionDelta {
        session_id: "ses_1".into(),
        kind: EventType::AgentMessage,
        text: "Hello".into(),
        side_id: Some("side_1".into()),
    };

    let connector = Connector {
        connector_id: "conn_1".into(),
        name: "GitHub".into(),
        url: "https://mcp.github.example".into(),
        auth: ConnectorAuth::Oauth,
        enabled: true,
        status: "ready".into(),
        status_detail: None,
        read_policy: ToolPolicy::Auto,
        write_policy: ToolPolicy::Ask,
        tools: vec![ConnectorTool {
            name: "list_prs".into(),
            description: Some("List PRs".into()),
            kind: ToolKind::Read,
            policy: ToolPolicy::Auto,
            policy_override: None,
            schema_bytes: 0,
            schema_tokens: 0,
        }],
        icon: None,
        delivery_mode: McpDeliveryMode::Auto,
        schema_bytes: 0,
        schema_tokens: 0,
        created_at: 1_700_000_000_000,
    };

    let pending_approval = PendingApproval {
        approval_id: "apr_1".into(),
        session_id: "ses_1".into(),
        connector_id: BUILTIN_CONNECTOR_ID.into(),
        connector_name: "AgentOS".into(),
        tool: "git_push".into(),
        arguments: json!({"branch": "main", "desktop_only": false}),
        requested_at: 1_700_000_000_200,
        expires_at: 1_700_000_600_200,
        summary: Some("Push main to origin".into()),
    };

    let device = Device {
        device_id: "dev_1".into(),
        name: "iPhone".into(),
        capabilities: m::Capability::phone(),
        created_at: 1_700_000_000_000,
        last_seen_at: Some(1_700_000_005_000),
        revoked_at: None,
    };

    let prompt_result = SessionPromptResult {
        seq: 5,
        accepted: true,
    };

    let attachment = Attachment {
        attachment_id: "att_1".into(),
        name: "screenshot.png".into(),
        mime: "image/png".into(),
        size: 1024,
    };

    let agent_file = AgentFile {
        attachment: Attachment {
            attachment_id: "att_2".into(),
            name: "demo.mp4".into(),
            mime: "video/mp4".into(),
            size: 4096,
        },
        kind: AgentFileKind::Recording,
        caption: Some("Browser recording".into()),
        poster: Some(attachment.clone()),
        duration_ms: Some(12_500),
        width: Some(1280),
        height: Some(720),
        tool_call_id: Some("call_1".into()),
    };

    let attachment_read_result = AttachmentReadResult {
        name: "screenshot.png".into(),
        mime: "image/png".into(),
        size: 4,
        offset: 0,
        data: "AQIDBA==".into(),
    };

    let subscribe_result = EventsSubscribeResult {
        subscription_id: "sub_1".into(),
        replayed: 4,
    };

    let side_ask_result = SessionSideAskResult {
        side_id: "side_1".into(),
    };

    let fork_preview = SessionForkPreview {
        has_worktree: true,
        branch: Some("agenthost/ses_1".into()),
        uncommitted_files: 2,
        untracked_files: 1,
        has_checkpoint: true,
    };

    let edit_preview = SessionEditPreview {
        can_edit: true,
        reason: None,
        has_checkpoint: true,
        files_changed: true,
        changed_files: 3,
    };

    let project_browse = ProjectBrowse {
        roots: vec!["/home/user/code".into()],
        path: Some("/home/user/code".into()),
        parent: None,
        folders: vec![ProjectFolder {
            name: "AgentOS".into(),
            path: "/home/user/code/AgentOS".into(),
            workspace_id: Some("ws_1".into()),
        }],
    };

    let agent_login = AgentLogin {
        login_id: "login_1".into(),
        agent: AgentKind::Opencode,
        profile_id: "opencode".into(),
        state: AgentLoginState::Waiting,
        url: Some("https://provider.example/keys".into()),
        wants_code: true,
        answer: AgentLoginAnswer::ApiKey,
        message: None,
        started_at: 1_700_000_000_000,
    };

    let automation_run = AutomationRun {
        run_id: "run_1".into(),
        automation_id: "auto_1".into(),
        session_id: Some("ses_1".into()),
        trigger: RunTrigger::Schedule,
        scheduled_for: Some(1_700_000_000_000),
        started_at: 1_700_000_000_000,
        finished_at: Some(1_700_000_060_000),
        outcome: RunOutcome::Succeeded,
        summary: Some("All green".into()),
        detail: None,
    };

    let automation = Automation {
        automation_id: "auto_1".into(),
        name: "CI watcher".into(),
        enabled: true,
        workspace_id: "ws_1".into(),
        agent: AgentKind::Claude,
        profile_id: None,
        prompt: "Check CI: {{check.output}}".into(),
        trigger: AutomationTrigger::Schedule {
            cron: "0 9 * * 1-5".into(),
        },
        auto_approve: vec!["create_pull_request".into()],
        max_minutes: 30,
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_000_000,
        schedule_text: Some("Weekdays at 09:00".into()),
        next_run_at: Some(1_700_086_400_000),
        last_run: Some(automation_run.clone()),
        webhook: Some(WebhookInfo {
            url: Some("https://relay.example/v1/hook/abc/def".into()),
            has_secret: true,
            last_delivery: Some(WebhookDelivery {
                at: 1_700_000_000_000,
                result: "started".into(),
                detail: "push".into(),
            }),
        }),
        check: Some(AutomationCheck {
            command: "gh run list --limit 1".into(),
            timeout_seconds: DEFAULT_CHECK_SECONDS,
            only_when_changed: true,
        }),
        check_status: Some(CheckStatus {
            at: 1_700_000_000_000,
            result: "quiet".into(),
            detail: String::new(),
            quiet_count: 3,
            quiet_since: Some(1_699_990_000_000),
        }),
    };

    let automation_webhook = Automation {
        automation_id: "auto_2".into(),
        trigger: AutomationTrigger::Webhook {
            source: WebhookSource::Github,
            filter: vec![WebhookMatch {
                path: "payload.action".into(),
                equals: "opened".into(),
            }],
            dedupe_key: Some("{{payload.pull_request.id}}".into()),
            cooldown_minutes: 60,
        },
        check: None,
        check_status: None,
        ..automation.clone()
    };

    let automation_changed = AutomationChanged {
        automation_id: "auto_1".into(),
        automation: Some(automation.clone()),
        removed: false,
    };

    let schedule_check = ScheduleCheck {
        text: Some("Weekdays at 09:00".into()),
        next: vec![1_700_086_400_000],
        error: None,
    };

    let memory_brief = MemoryPage {
        page_id: "mp_brief".into(),
        workspace_id: "ws_1".into(),
        slug: BRIEF_SLUG.into(),
        title: "Brief".into(),
        summary: String::new(),
        body: "- Use cargo nextest for host tests".into(),
        version: 2,
        updated_by: MemoryActor::User,
        agent: None,
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_001_000,
    };

    let memory_topic = MemoryPage {
        page_id: "mp_ci".into(),
        workspace_id: "ws_1".into(),
        slug: "testing-ci".into(),
        title: "Testing & CI".into(),
        summary: "Test commands and sandbox flags".into(),
        body: "Run `scripts/ci.sh --all`.".into(),
        version: 1,
        updated_by: MemoryActor::Agent,
        agent: Some("claude".into()),
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_001_500,
    };

    let memory_pages_result = MemoryPagesResult {
        brief: Some(memory_brief.clone()),
        topics: vec![memory_topic.clone()],
        pending_sessions: 2,
        consolidating: false,
        last_consolidated_at: Some(1_700_000_000_500),
        last_error: None,
    };

    let memory_revision = MemoryRevision {
        revision_id: "mrev_1".into(),
        workspace_id: "ws_1".into(),
        actor: MemoryActor::Consolidation,
        agent: Some("claude".into()),
        summary: "Consolidated 2 sessions".into(),
        source_session_ids: vec!["ses_1".into()],
        changes: vec![MemoryPageChange {
            slug: "testing-ci".into(),
            action: MemoryPageChangeKind::Created,
            before: None,
            after: Some(MemoryPageSnapshot {
                title: "Testing & CI".into(),
                summary: "Test commands and sandbox flags".into(),
                body: "Run `scripts/ci.sh --all`.".into(),
            }),
        }],
        reverted_by: None,
        reverts: None,
        created_at: 1_700_000_002_000,
    };

    let memory_page_save_result = MemoryPageSaveResult {
        page: memory_topic,
        revision: memory_revision.clone(),
    };

    let memory_consolidate_result = MemoryConsolidateResult {
        started: true,
        pending_sessions: 2,
    };

    let memory_changed = MemoryChanged {
        workspace_id: "ws_1".into(),
        revision_id: Some("mrev_1".into()),
        consolidating: false,
    };

    let note = Note {
        note_id: "note_1".into(),
        workspace_id: "ws_1".into(),
        text: "Improve architecture\nSplit large files".into(),
        done_at: None,
        session_ids: vec!["ses_1".into()],
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_001_000,
    };

    let note_changed = NoteChanged {
        note_id: "note_1".into(),
        note: Some(note.clone()),
        removed: false,
    };

    let push_device = PushDevice {
        device_id: "dev_1".into(),
        name: "iPhone".into(),
        environment: PushEnvironment::Production,
        prefs: PushPrefs::default(),
        registered_at: 1_700_000_000_000,
        last_error: None,
        last_error_text: None,
        gateway: Some("https://relay.example.com".into()),
    };

    let push_status = PushStatus {
        configured: true,
        key_id: Some("ABC1234567".into()),
        team_id: Some("TEAM123456".into()),
        this_device: Some(push_device.clone()),
        devices: vec![push_device],
    };

    let push_test_result = PushTestResult {
        sent: 1,
        errors: vec![],
    };

    let screen_status = ScreenStatus {
        policy: ScreenPolicy {
            enabled: true,
            allow_control: false,
        },
        installed: true,
        modes: vec![ScreenModeInfo {
            mode: ScreenMode::Desktop,
            available: true,
            detail: "Ready".into(),
        }],
        outputs: vec![ScreenOutput {
            name: "DP-1".into(),
            description: "DELL U2720Q".into(),
            width: 3840,
            height: 2160,
            focused: true,
        }],
        running: Some(ScreenRunning {
            mode: ScreenMode::Desktop,
            control: false,
            started_at: 1_700_000_000_000,
            started_by: "iPhone".into(),
            viewers: 1,
            output: Some("DP-1".into()),
        }),
        error: None,
    };

    let screen_start_result = ScreenStartResult {
        ticket: "tkt_123".into(),
        expires_in_ms: 30_000,
        mode: ScreenMode::Desktop,
        control: false,
        output: Some("DP-1".into()),
    };

    let usage_quotas_report = UsageQuotasReport {
        providers: vec![ProviderQuota {
            id: "claude".into(),
            agent: AgentKind::Claude,
            display_name: "Claude Code".into(),
            profile_id: None,
            profile_name: None,
            plan: Some("Max 5x".into()),
            source: QuotaSource::Live,
            stale: false,
            windows: vec![
                QuotaWindow {
                    id: "five_hour".into(),
                    label: "5-hour".into(),
                    group: None,
                    window_minutes: Some(300),
                    used_pct: 37.5,
                    resets_at: Some(1_700_018_000_000),
                },
                QuotaWindow {
                    id: "seven_day".into(),
                    label: "Weekly".into(),
                    group: None,
                    window_minutes: Some(10_080),
                    used_pct: 62.0,
                    resets_at: Some(1_700_600_000_000),
                },
            ],
            credits: Some(QuotaCredits {
                enabled: true,
                used_usd: Some(12.5),
                limit_usd: Some(50.0),
                remaining_usd: Some(37.5),
                used_pct: Some(25.0),
                resets_at: None,
            }),
            local: LocalQuotaActivity {
                daily_tokens: 120_000,
                weekly_tokens: 940_000,
                daily_cost_usd: 1.45,
                weekly_cost_usd: 11.2,
                billing: BillingKind::SubEquiv,
            },
            fetched_at: 1_700_000_000_000,
            error: None,
            refreshing: false,
            needs_sign_in: false,
        }],
        fetched_at: 1_700_000_000_000,
        cached: false,
    };

    let review_pin = ReviewPin {
        pin_id: "pin_1".into(),
        session_id: "ses_1".into(),
        path: "ios/Sync/EventStore.swift".into(),
        start_line: 42,
        end_line: 44,
        snippet: Some("+ current.replaceEvents(incoming.events)".into()),
        note: "Append delta events beyond current.lastSeq".into(),
        status: ReviewPinStatus::Queued,
        applied_seq: None,
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_000_500,
    };

    let review_pin_changed = ReviewPinChanged {
        session_id: "ses_1".into(),
        pin_id: "pin_1".into(),
        pin: Some(review_pin.clone()),
        removed: false,
    };

    let agent_decision = AgentDecision {
        decision_id: "dec_1".into(),
        session_id: "ses_1".into(),
        title: "Pick Noise key-rotation strategy".into(),
        summary: "Choose how to transition transport keys during Wi-Fi to 5G handoff.".into(),
        options: vec![
            DecisionOption {
                id: "dual_key".into(),
                label: "Dual-key 60s overlap".into(),
                summary: "Accept both current and next keys for 60s.".into(),
                impact: vec!["0ms drop".into(), "Proto v14".into()],
                recommended: true,
                files: vec!["crates/relay/src/noise.rs".into()],
            },
            DecisionOption {
                id: "fast_0rtt".into(),
                label: "Fast 0-RTT reconnect".into(),
                summary: "Buffer frames client-side during reconnect.".into(),
                impact: vec!["~180ms pause".into(), "+42 LOC".into()],
                recommended: false,
                files: vec!["crates/relay/src/noise.rs".into()],
            },
        ],
        created_at: 1_700_000_000_000,
        multi_select: false,
        allow_other: true,
        questions: vec![DecisionQuestion {
            id: "rollout".into(),
            prompt: "Target rollout platforms".into(),
            multi_select: true,
            allow_other: false,
            options: vec![
                DecisionOption {
                    id: "desktop".into(),
                    label: "Desktop".into(),
                    summary: "macOS & GNOME".into(),
                    impact: vec![],
                    recommended: true,
                    files: vec![],
                },
                DecisionOption {
                    id: "ios".into(),
                    label: "iOS".into(),
                    summary: "iPhone app".into(),
                    impact: vec![],
                    recommended: true,
                    files: vec![],
                },
            ],
        }],
    };

    let decision_changed = DecisionChanged {
        session_id: "ses_1".into(),
        decision_id: "dec_1".into(),
        decision: Some(agent_decision.clone()),
        resolved: false,
    };

    let message_pin = MessagePin {
        pin_id: "mpin_1".into(),
        session_id: "ses_1".into(),
        event_seq: 12,
        block_anchor: Some("section:0".into()),
        kind: MessagePinKind::Section,
        title: "Deployment Steps".into(),
        excerpt: "## Deployment Steps\n\n1. Run migrations\n2. Restart host".into(),
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_000_000,
    };

    let message_pin_changed = MessagePinChanged {
        session_id: "ses_1".into(),
        pin_id: "mpin_1".into(),
        pin: Some(message_pin.clone()),
        removed: false,
    };

    let methods: std::collections::BTreeMap<&str, &str> = [
        ("host_info", m::HOST_INFO),
        ("workspace_list", m::WORKSPACE_LIST),
        ("workspace_set_default_agent", m::WORKSPACE_SET_DEFAULT_AGENT),
        ("session_list", m::SESSION_LIST),
        ("session_get", m::SESSION_GET),
        ("session_create", m::SESSION_CREATE),
        ("session_prompt", m::SESSION_PROMPT),
        ("session_cancel", m::SESSION_CANCEL),
        ("session_prompt_remove", m::SESSION_PROMPT_REMOVE),
        ("session_queue_resume", m::SESSION_QUEUE_RESUME),
        ("session_end", m::SESSION_END),
        ("session_archive", m::SESSION_ARCHIVE),
        ("session_unarchive", m::SESSION_UNARCHIVE),
        ("session_resume", m::SESSION_RESUME),
        ("session_handoff", m::SESSION_HANDOFF),
        ("session_rename", m::SESSION_RENAME),
        ("session_set_config", m::SESSION_SET_CONFIG),
        ("session_side_ask", m::SESSION_SIDE_ASK),
        ("session_fork", m::SESSION_FORK),
        ("session_fork_preview", m::SESSION_FORK_PREVIEW),
        ("session_edit_preview", m::SESSION_EDIT_PREVIEW),
        ("session_edit_prompt", m::SESSION_EDIT_PROMPT),
        ("session_set_approval_mode", m::SESSION_SET_APPROVAL_MODE),
        ("session_allow_host", m::SESSION_ALLOW_HOST),
        ("connector_list", m::CONNECTOR_LIST),
        ("events_subscribe", m::EVENTS_SUBSCRIBE),
        ("events_unsubscribe", m::EVENTS_UNSUBSCRIBE),
        ("approval_list", m::APPROVAL_LIST),
        ("approval_respond", m::APPROVAL_RESPOND),
        ("device_list", m::DEVICE_LIST),
        ("project_browse", m::PROJECT_BROWSE),
        ("project_create", m::PROJECT_CREATE),
        ("attachment_read", m::ATTACHMENT_READ),
        ("agent_login_start", m::AGENT_LOGIN_START),
        ("agent_login_code", m::AGENT_LOGIN_CODE),
        ("agent_login_cancel", m::AGENT_LOGIN_CANCEL),
        ("automation_list", m::AUTOMATION_LIST),
        ("automation_get", m::AUTOMATION_GET),
        ("automation_create", m::AUTOMATION_CREATE),
        ("automation_update", m::AUTOMATION_UPDATE),
        ("automation_delete", m::AUTOMATION_DELETE),
        ("automation_run_now", m::AUTOMATION_RUN_NOW),
        ("automation_runs", m::AUTOMATION_RUNS),
        ("automation_check_schedule", m::AUTOMATION_CHECK_SCHEDULE),
        ("memory_pages", m::MEMORY_PAGES),
        ("memory_page_save", m::MEMORY_PAGE_SAVE),
        ("memory_page_delete", m::MEMORY_PAGE_DELETE),
        ("memory_revisions", m::MEMORY_REVISIONS),
        ("memory_revert", m::MEMORY_REVERT),
        ("memory_consolidate", m::MEMORY_CONSOLIDATE),
        ("note_list", m::NOTE_LIST),
        ("note_create", m::NOTE_CREATE),
        ("note_update", m::NOTE_UPDATE),
        ("note_delete", m::NOTE_DELETE),
        ("review_pin_list", m::REVIEW_PIN_LIST),
        ("review_pin_add", m::REVIEW_PIN_ADD),
        ("review_pin_update", m::REVIEW_PIN_UPDATE),
        ("review_pin_remove", m::REVIEW_PIN_REMOVE),
        ("review_pin_apply", m::REVIEW_PIN_APPLY),
        ("message_pin_list", m::MESSAGE_PIN_LIST),
        ("message_pin_add", m::MESSAGE_PIN_ADD),
        ("message_pin_update", m::MESSAGE_PIN_UPDATE),
        ("message_pin_remove", m::MESSAGE_PIN_REMOVE),
        ("decision_list", m::DECISION_LIST),
        ("decision_answer", m::DECISION_ANSWER),
        ("push_status", m::PUSH_STATUS),
        ("push_set_key", m::PUSH_SET_KEY),
        ("push_register", m::PUSH_REGISTER),
        ("push_unregister", m::PUSH_UNREGISTER),
        ("push_set_prefs", m::PUSH_SET_PREFS),
        ("push_test", m::PUSH_TEST),
        ("screen_status", m::SCREEN_STATUS),
        ("screen_start", m::SCREEN_START),
        ("screen_stop", m::SCREEN_STOP),
        ("usage_quotas", m::USAGE_QUOTAS),
        ("host_update_status", m::HOST_UPDATE_STATUS),
        ("host_update_check", m::HOST_UPDATE_CHECK),
        ("host_update_apply", m::HOST_UPDATE_APPLY),
    ]
    .into_iter()
    .collect();

    let notifications = json!({
        "event": m::N_EVENT,
        "session_delta": m::N_SESSION_DELTA,
        "session_changed": m::N_SESSION_CHANGED,
        "device_revoked": m::N_DEVICE_REVOKED,
        "agent_login_changed": m::N_AGENT_LOGIN_CHANGED,
        "automation_changed": m::N_AUTOMATION_CHANGED,
        "memory_changed": m::N_MEMORY_CHANGED,
        "note_changed": m::N_NOTE_CHANGED,
        "screen_changed": m::N_SCREEN_CHANGED,
        "usage_quota_changed": m::N_USAGE_QUOTA_CHANGED,
        "review_pin_changed": m::N_REVIEW_PIN_CHANGED,
        "message_pin_changed": m::N_MESSAGE_PIN_CHANGED,
        "decision_changed": m::N_DECISION_CHANGED,
        "host_update_changed": m::N_HOST_UPDATE_CHANGED,
    });

    let event_types = json!({
        "session_state": EventType::SessionState.as_str(),
        "prompt": EventType::Prompt.as_str(),
        "agent_message": EventType::AgentMessage.as_str(),
        "agent_thought": EventType::AgentThought.as_str(),
        "tool_call": EventType::ToolCall.as_str(),
        "tool_result": EventType::ToolResult.as_str(),
        "approval_requested": EventType::ApprovalRequested.as_str(),
        "approval_resolved": EventType::ApprovalResolved.as_str(),
        "net_denied": EventType::NetDenied.as_str(),
        "turn_end": EventType::TurnEnd.as_str(),
        "side_question": EventType::SideQuestion.as_str(),
        "side_message": EventType::SideMessage.as_str(),
        "side_end": EventType::SideEnd.as_str(),
        "subagent_message": EventType::SubagentMessage.as_str(),
        "agent_file": EventType::AgentFile.as_str(),
        "prompt_dropped": EventType::PromptDropped.as_str(),
        "session_cursor": EventType::SessionCursor.as_str(),
        "session_rewound": EventType::SessionRewound.as_str(),
        "agent_changed": EventType::AgentChanged.as_str(),
        "decision_requested": EventType::DecisionRequested.as_str(),
        "decision_resolved": EventType::DecisionResolved.as_str(),
        "review_pin_applied": EventType::PinBatchApplied.as_str(),
    });

    let session_states = json!({
        "created": SessionState::Created.as_str(),
        "starting": SessionState::Starting.as_str(),
        "idle": SessionState::Idle.as_str(),
        "running": SessionState::Running.as_str(),
        "waiting_approval": SessionState::WaitingApproval.as_str(),
        "ended": SessionState::Ended.as_str(),
        "failed": SessionState::Failed.as_str(),
    });

    let constants = json!({
        "protocol_version": PROTOCOL_VERSION,
        "error_confirmation_required": codes::CONFIRMATION_REQUIRED,
        "max_session_title": MAX_SESSION_TITLE,
        "max_attachments": MAX_ATTACHMENTS_PER_PROMPT,
        "max_upload_bytes": MAX_ATTACHMENT_BYTES,
        "max_note_text": MAX_NOTE_TEXT,
        "brief_slug": BRIEF_SLUG,
        "max_brief_text": MAX_BRIEF_TEXT,
        "max_topic_text": MAX_TOPIC_TEXT,
        "max_page_title": MAX_PAGE_TITLE,
        "max_page_summary": MAX_PAGE_SUMMARY,
        "max_topics_per_workspace": MAX_TOPICS_PER_WORKSPACE,
        "consolidate_threshold": CONSOLIDATE_THRESHOLD,
        "max_login_code": MAX_LOGIN_CODE,
        "max_automation_prompt": MAX_AUTOMATION_PROMPT,
        "methods": methods,
        "notifications": notifications,
        "event_types": event_types,
        "session_states": session_states,
    });

    let host_update_status = HostUpdateStatus {
        current_version: "0.1.0".into(),
        latest_version: Some("0.2.0".into()),
        update_available: true,
        release_url: Some("https://github.com/Ngineer101/AgentOS/releases/tag/v0.2.0".into()),
        can_update: true,
        cannot_update_reason: None,
        phase: UpdatePhase::Downloading,
        progress: Some(UpdateProgress {
            downloaded_bytes: 5_000_000,
            total_bytes: Some(10_000_000),
        }),
        error: None,
        checked_at: Some(1_700_000_000_000),
        active_sessions: 2,
        active_terminals: 1,
        active_browsers: 0,
        cli_version: Some("0.1.0".into()),
        tools_revision: Some(1),
    };

    let models = json!({
        "host_info": host_info,
        "host_update_status": host_update_status,
        "workspace": workspace,
        "session": session,
        "event": event,
        "session_delta": session_delta,
        "connector": connector,
        "pending_approval": pending_approval,
        "device": device,
        "prompt_result": prompt_result,
        "attachment": attachment,
        "agent_file": agent_file,
        "attachment_read_result": attachment_read_result,
        "subscribe_result": subscribe_result,
        "side_ask_result": side_ask_result,
        "fork_preview": fork_preview,
        "edit_preview": edit_preview,
        "project_browse": project_browse,
        "agent_login": agent_login,
        "automation": automation,
        "automation_webhook": automation_webhook,
        "automation_run": automation_run,
        "automation_changed": automation_changed,
        "schedule_check": schedule_check,
        "memory_page": memory_brief,
        "memory_pages_result": memory_pages_result,
        "memory_revision": memory_revision,
        "memory_page_save_result": memory_page_save_result,
        "memory_consolidate_result": memory_consolidate_result,
        "memory_changed": memory_changed,
        "note": note,
        "note_changed": note_changed,
        "push_status": push_status,
        "push_test_result": push_test_result,
        "screen_status": screen_status,
        "screen_start_result": screen_start_result,
        "usage_quotas_report": usage_quotas_report,
        "review_pin": review_pin,
        "review_pin_changed": review_pin_changed,
        "message_pin": message_pin,
        "message_pin_changed": message_pin_changed,
        "agent_decision": agent_decision,
        "decision_changed": decision_changed,
    });

    json!({
        "constants": constants,
        "models": models,
    })
}

#[test]
fn ios_contract_fixture_matches_proto() {
    let generated = format!("{}\n", serde_json::to_string_pretty(&build_contract()).unwrap());
    let path = fixture_path();
    if std::env::var_os("UPDATE_CONTRACT_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &generated).unwrap();
        return;
    }
    let existing = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "could not read {}: {e}. Run `UPDATE_CONTRACT_FIXTURES=1 cargo test -p agenthost-proto --test contract_fixtures` to generate it.",
            path.display()
        )
    });
    assert_eq!(
        existing, generated,
        "{} is out of date with agenthost-proto; run `UPDATE_CONTRACT_FIXTURES=1 cargo test -p agenthost-proto --test contract_fixtures` and verify iOS models match",
        path.display()
    );
}
