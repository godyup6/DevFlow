CREATE TABLE IF NOT EXISTS workflow_instances (
    id TEXT PRIMARY KEY,
    workflow TEXT NOT NULL REFERENCES workflows(id),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    settings TEXT NOT NULL CHECK(json_valid(settings)),
    definition TEXT NOT NULL CHECK(json_valid(definition))
);
CREATE INDEX IF NOT EXISTS instances_by_workflow ON workflow_instances(workflow);
CREATE TABLE IF NOT EXISTS instance_waits (
    run TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE
);
-- Retries are new attempts explicitly requested by the user.
CREATE UNIQUE INDEX IF NOT EXISTS instance_target ON runs(
    json_extract(input,'$.instanceId'), node, platform
) WHERE json_extract(input,'$.instanceId') IS NOT NULL AND json_extract(input,'$.retryOf') IS NULL;
PRAGMA user_version = 12;
