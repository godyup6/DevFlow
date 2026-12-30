-- Delivery to a coordinator and acknowledgement of a decision are separate.
-- The empty target is the workflow mailbox. Other targets are supervisor runs.
CREATE TABLE IF NOT EXISTS wake_state (
    workflow TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    target TEXT NOT NULL,
    cursor INTEGER NOT NULL DEFAULT 0,
    token TEXT,
    lease_until INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    retry_at INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    result TEXT CHECK(json_valid(result)),
    PRIMARY KEY(workflow,target)
);

CREATE TABLE IF NOT EXISTS coordinator_hosts (
    provider TEXT NOT NULL,
    session TEXT NOT NULL,
    expires INTEGER NOT NULL,
    PRIMARY KEY(provider,session)
);

CREATE INDEX IF NOT EXISTS unread_agent_messages
ON agent_messages(workflow,recipient_run,sequence) WHERE acknowledged_at IS NULL;
PRAGMA user_version = 14;
