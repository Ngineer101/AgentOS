//! SQLite schema and additive column migrations for [`super::Store`].

pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS host (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    host_id TEXT NOT NULL,
    public_key TEXT,
    os TEXT NOT NULL,
    version TEXT NOT NULL,
    secret_backend TEXT,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS devices (
    device_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    public_key TEXT NOT NULL UNIQUE,
    relay_key TEXT NOT NULL,
    capabilities TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER,
    revoked_at INTEGER
);
CREATE TABLE IF NOT EXISTS workspaces (
    workspace_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    kind TEXT NOT NULL,
    network TEXT NOT NULL,
    connectors TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL,
    removed_at INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS workspaces_path ON workspaces(path) WHERE removed_at IS NULL;
CREATE TABLE IF NOT EXISTS sessions (
    session_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    agent TEXT NOT NULL,
    state TEXT NOT NULL,
    state_reason TEXT,
    acp_session_id TEXT,
    title TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    last_seq INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS events (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    seq INTEGER NOT NULL,
    type TEXT NOT NULL,
    payload TEXT NOT NULL,
    ts INTEGER NOT NULL,
    PRIMARY KEY (session_id, seq)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER IF NOT EXISTS events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TABLE IF NOT EXISTS prompt_ids (
    session_id TEXT NOT NULL,
    prompt_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (session_id, prompt_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS connectors (
    connector_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    auth TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL DEFAULT 'unknown',
    status_detail TEXT,
    read_policy TEXT NOT NULL DEFAULT 'auto',
    write_policy TEXT NOT NULL DEFAULT 'ask',
    tools TEXT NOT NULL DEFAULT '[]',
    oauth_meta TEXT,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS agent_profiles (
    profile_id TEXT PRIMARY KEY,
    agent TEXT NOT NULL,
    name TEXT NOT NULL,
    config_dir TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS agent_profiles_name ON agent_profiles(agent, name COLLATE NOCASE);
CREATE UNIQUE INDEX IF NOT EXISTS agent_profiles_dir ON agent_profiles(config_dir);
CREATE TABLE IF NOT EXISTS push_devices (
    device_id TEXT PRIMARY KEY REFERENCES devices(device_id) ON DELETE CASCADE,
    token TEXT NOT NULL,
    topic TEXT NOT NULL,
    environment TEXT NOT NULL,
    content_key BLOB NOT NULL,
    prefs TEXT NOT NULL,
    registered_at INTEGER NOT NULL,
    last_error TEXT
);
CREATE TABLE IF NOT EXISTS connector_tool_policy (
    connector_id TEXT NOT NULL REFERENCES connectors(connector_id) ON DELETE CASCADE,
    tool TEXT NOT NULL,
    policy TEXT NOT NULL,
    PRIMARY KEY (connector_id, tool)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS automations (
    automation_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    workspace_id TEXT NOT NULL,
    agent TEXT NOT NULL,
    profile_id TEXT,
    prompt TEXT NOT NULL,
    trigger TEXT NOT NULL,
    auto_approve TEXT NOT NULL DEFAULT '[]',
    max_minutes INTEGER NOT NULL,
    hook_id TEXT UNIQUE,
    next_run_at INTEGER,
    last_delivery TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS automation_runs (
    run_id TEXT PRIMARY KEY,
    automation_id TEXT NOT NULL REFERENCES automations(automation_id) ON DELETE CASCADE,
    session_id TEXT,
    trigger TEXT NOT NULL,
    scheduled_for INTEGER,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    outcome TEXT NOT NULL,
    summary TEXT,
    detail TEXT,
    dedupe_key TEXT
);
CREATE INDEX IF NOT EXISTS automation_runs_by ON automation_runs(automation_id, started_at);
CREATE TABLE IF NOT EXISTS hook_deliveries (
    delivery_id TEXT PRIMARY KEY,
    received_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS skills (
    skill_id TEXT PRIMARY KEY,
    hash TEXT NOT NULL,
    approved_at INTEGER NOT NULL,
    everywhere INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS notes (
    note_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    text TEXT NOT NULL,
    done_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS notes_by_workspace ON notes(workspace_id);
CREATE TABLE IF NOT EXISTS note_sessions (
    note_id TEXT NOT NULL REFERENCES notes(note_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    linked_at INTEGER NOT NULL,
    PRIMARY KEY (note_id, session_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS note_sessions_by_session ON note_sessions(session_id);
CREATE TABLE IF NOT EXISTS memory_pages (
    page_id TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL,
    slug TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT '',
    version INTEGER NOT NULL DEFAULT 1,
    updated_by TEXT NOT NULL DEFAULT 'user',
    agent TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(workspace_id, slug)
);
CREATE INDEX IF NOT EXISTS memory_pages_by_workspace ON memory_pages(workspace_id);
CREATE VIRTUAL TABLE IF NOT EXISTS memory_pages_fts USING fts5(
    title, summary, body, content='memory_pages', content_rowid='rowid',
    tokenize='porter unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS memory_pages_fts_insert AFTER INSERT ON memory_pages BEGIN
    INSERT INTO memory_pages_fts(rowid, title, summary, body) VALUES (new.rowid, new.title, new.summary, new.body);
END;
CREATE TRIGGER IF NOT EXISTS memory_pages_fts_delete AFTER DELETE ON memory_pages BEGIN
    INSERT INTO memory_pages_fts(memory_pages_fts, rowid, title, summary, body) VALUES ('delete', old.rowid, old.title, old.summary, old.body);
END;
CREATE TRIGGER IF NOT EXISTS memory_pages_fts_update AFTER UPDATE OF title, summary, body ON memory_pages BEGIN
    INSERT INTO memory_pages_fts(memory_pages_fts, rowid, title, summary, body) VALUES ('delete', old.rowid, old.title, old.summary, old.body);
    INSERT INTO memory_pages_fts(rowid, title, summary, body) VALUES (new.rowid, new.title, new.summary, new.body);
END;
CREATE TABLE IF NOT EXISTS memory_revisions (
    revision_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    agent TEXT,
    summary TEXT NOT NULL DEFAULT '',
    source_session_ids TEXT NOT NULL DEFAULT '[]',
    changes TEXT NOT NULL DEFAULT '[]',
    reverted_by TEXT,
    reverts TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS memory_revisions_by_workspace
    ON memory_revisions(workspace_id, created_at DESC);
CREATE TABLE IF NOT EXISTS memory_pending_sessions (
    session_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    ended_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS memory_pending_by_workspace
    ON memory_pending_sessions(workspace_id, ended_at);
CREATE TABLE IF NOT EXISTS memory_state (
    workspace_id TEXT PRIMARY KEY,
    last_consolidated_at INTEGER,
    last_error TEXT
);
CREATE INDEX IF NOT EXISTS events_by_ts ON events(ts);
CREATE TABLE IF NOT EXISTS session_checkpoints (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    cursor_id TEXT NOT NULL,
    cutoff_seq INTEGER NOT NULL,
    prompt_seq INTEGER,
    acp_session_id TEXT,
    head_commit TEXT,
    tree_sha TEXT,
    ref_name TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, cursor_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS session_turn_checkpoints (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    prompt_seq INTEGER NOT NULL,
    cutoff_seq INTEGER NOT NULL,
    head_commit TEXT,
    tree_sha TEXT,
    ref_name TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, prompt_seq)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS gateway_requests (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    gateway TEXT NOT NULL,
    model TEXT,
    ts INTEGER NOT NULL,
    ttft_ms INTEGER,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    cached_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL,
    cost_exact INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS gateway_requests_by_session ON gateway_requests(session_id, ts);
CREATE INDEX IF NOT EXISTS gateway_requests_by_ts ON gateway_requests(ts);
CREATE TABLE IF NOT EXISTS review_pins (
    pin_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    snippet TEXT,
    note TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    applied_seq INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS review_pins_by_session ON review_pins(session_id, created_at);
CREATE TABLE IF NOT EXISTS message_pins (
    pin_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    event_seq INTEGER NOT NULL,
    block_anchor TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'reply',
    title TEXT NOT NULL,
    excerpt TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(session_id, event_seq, block_anchor)
);
CREATE INDEX IF NOT EXISTS message_pins_by_session ON message_pins(session_id, created_at);
"#;

/// Columns added after the first release, for databases created before them.
pub(super) const ADDED_COLUMNS: &[(&str, &str, &str)] = &[
    ("sessions", "profile_id", "TEXT"),
    ("sessions", "archived_at", "INTEGER"),
    ("workspaces", "default_agent", "TEXT"),
    ("workspaces", "default_profile_id", "TEXT"),
    ("sessions", "worktree_path", "TEXT"),
    ("sessions", "worktree_branch", "TEXT"),
    // The workspace's folder inside the repository ("" at its top), which is
    // where in the worktree the session works.
    ("sessions", "worktree_subdir", "TEXT"),
    ("sessions", "config_options", "TEXT"),
    ("sessions", "side_questions", "INTEGER"),
    ("sessions", "pr_number", "INTEGER"),
    ("sessions", "pr_url", "TEXT"),
    ("connectors", "icon", "TEXT"),
    ("sessions", "automation_id", "TEXT"),
    // The host's title for a session the user hasn't named (`title` is the
    // user's), and where it came from (`title::TitleSource`).
    ("sessions", "auto_title", "TEXT"),
    ("sessions", "auto_title_source", "TEXT"),
    // A phone whose notifications a relay sends: its URL and the handle the
    // relay gave the phone (`token` is then empty).
    ("push_devices", "gateway_url", "TEXT"),
    ("push_devices", "gateway_handle", "TEXT"),
    // When the user pinned the session (`session.pin`).
    ("sessions", "pinned_at", "INTEGER"),
    // Whether the session's pull request is open, merged or closed (`PullRequestState`).
    ("sessions", "pr_state", "TEXT"),
    // What became of a prompt: `queued` (waiting for the agent), `started`
    // or `dropped`. Null on prompts from before the host kept track, which
    // are never sent again.
    ("prompt_ids", "status", "TEXT"),
    ("sessions", "queue_paused", "INTEGER"),
    ("sessions", "commands", "TEXT"),
    // Which skills a workspace's sessions get (`WorkspaceSkills`); null is the default.
    ("workspaces", "skills", "TEXT"),
    // Workspace memory on or off (`WorkspaceMemory`); null is the default.
    ("workspaces", "memory", "TEXT"),
    // How much the session asks first (`ApprovalMode`); null is `ask`.
    ("sessions", "approval_mode", "TEXT"),
    // An automation's check (`AutomationCheck`), what became of the latest
    // one (`CheckStatus`), and the hash of the output that last started a run.
    ("automations", "check_cmd", "TEXT"),
    ("automations", "check_status", "TEXT"),
    ("automations", "check_hash", "TEXT"),
    // Hosts you let this session reach (`Session::allowed_hosts`), JSON.
    ("sessions", "allowed_hosts", "TEXT"),
    // Where a forked session branched from (`Session::forked_from`, protocol 28),
    // and the seq of its fork boundary event so stats/memory skip inherited history.
    ("sessions", "forked_from_session_id", "TEXT"),
    ("sessions", "forked_from_title", "TEXT"),
    ("sessions", "forked_from_branch", "TEXT"),
    ("sessions", "forked_base_seq", "INTEGER"),
    // Which ACP session emitted a forkable cursor, so earlier cursors stay
    // usable even after an in-place prompt edit swaps `sessions.acp_session_id`.
    ("session_checkpoints", "acp_session_id", "TEXT"),
    // Harness-aware MCP schema delivery mode (`auto`, `force_lazy`, `always_eager`, protocol 31).
    ("connectors", "delivery_mode", "TEXT"),
    // The agent's conversation lacks what the log says up to this seq: the
    // session was handed to it (`session.handoff`, protocol 35), or an edit
    // rewound to a message another agent answered. Its next turn starts with
    // a brief of it (`crate::handoff`); null once a turn has got through.
    ("sessions", "brief_seq", "INTEGER"),
];
