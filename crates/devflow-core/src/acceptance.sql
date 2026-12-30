ALTER TABLE runs ADD COLUMN phase TEXT NOT NULL DEFAULT 'develop'
    CHECK(phase IN ('develop','verify','repair'));
ALTER TABLE runs ADD COLUMN repairs INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runs ADD COLUMN auto_submit TEXT;

-- Keep binary evidence out of run lists, snapshots and Git worktrees.
CREATE TABLE run_artifacts (
    id TEXT PRIMARY KEY,
    run TEXT NOT NULL REFERENCES runs(id),
    generation INTEGER NOT NULL,
    name TEXT NOT NULL,
    mime TEXT NOT NULL,
    content BLOB NOT NULL,
    UNIQUE(run,generation,name)
);
PRAGMA user_version = 8;
