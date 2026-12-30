-- A single current assignment per run. Prior assignments stay in run_events.
CREATE TABLE IF NOT EXISTS run_delegations (
    run TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
    detail TEXT NOT NULL CHECK(json_valid(detail))
);

-- An inbox belongs to a workflow, not a provider session. Rebinding the
-- coordinator or restarting a listener must not discard unread deliveries.
CREATE TABLE IF NOT EXISTS agent_messages (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    workflow TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    run TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    recipient TEXT NOT NULL,
    recipient_run TEXT REFERENCES runs(id) ON DELETE CASCADE,
    body TEXT NOT NULL CHECK(json_valid(body)),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    acknowledged_at INTEGER
);
CREATE INDEX IF NOT EXISTS agent_inbox ON agent_messages(workflow,recipient,sequence);
CREATE INDEX IF NOT EXISTS run_inbox ON agent_messages(recipient_run,sequence);
CREATE INDEX IF NOT EXISTS message_source ON agent_messages(run);
PRAGMA user_version = 13;
