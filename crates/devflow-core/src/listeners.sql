-- An instance fences off older processes after a stop or restart. Keep the
-- attempt, not just the run ID, so a replacement owner never inherits a delivery.
CREATE TABLE agent_listeners (
    group_id TEXT NOT NULL REFERENCES project_groups(id),
    name TEXT NOT NULL,
    instance TEXT NOT NULL UNIQUE,
    config TEXT NOT NULL CHECK(json_valid(config)),
    pid INTEGER,
    last_seen INTEGER NOT NULL DEFAULT (unixepoch()),
    stopped_reason TEXT,
    attempt TEXT UNIQUE,
    session TEXT,
    PRIMARY KEY(group_id, name)
);
CREATE INDEX listener_queue ON runs(workflow, platform)
    WHERE status IN ('queued','claimed') AND block_reason IS NULL;
PRAGMA user_version = 5;
