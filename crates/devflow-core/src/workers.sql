-- Retain the workspace reservation while a cancelled CLI is shutting down.
CREATE TABLE runner_workers (
    attempt TEXT PRIMARY KEY,
    run TEXT NOT NULL REFERENCES runs(id),
    worker_pid INTEGER NOT NULL,
    supervisor_pid INTEGER NOT NULL,
    agent_pgid INTEGER,
    started_at INTEGER NOT NULL DEFAULT (unixepoch()),
    acquired INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX worker_run ON runner_workers(run);
PRAGMA user_version = 6;
