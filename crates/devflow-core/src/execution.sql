-- Blocked work retains the queued slot and its uniqueness constraint.
ALTER TABLE runs ADD COLUMN block_reason TEXT;
ALTER TABLE runs ADD COLUMN progress TEXT CHECK(json_valid(progress) OR progress IS NULL);
ALTER TABLE run_schedules ADD COLUMN waiting_for TEXT REFERENCES runs(id);
CREATE TABLE workflow_pauses (
    workflow TEXT PRIMARY KEY REFERENCES workflows(id),
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
PRAGMA user_version = 4;
