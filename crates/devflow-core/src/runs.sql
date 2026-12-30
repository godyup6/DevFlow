-- Each platform advances independently. Only one attempt can own a slot.
CREATE TABLE run_schedules (
    id TEXT PRIMARY KEY,
    definition TEXT NOT NULL CHECK(json_valid(definition))
);
CREATE TABLE runs (
    id TEXT PRIMARY KEY,
    workflow TEXT NOT NULL REFERENCES workflows(id),
    node TEXT NOT NULL,
    plan TEXT NOT NULL,
    platform TEXT NOT NULL CHECK(platform IN ('android','ios','ohos')),
    input TEXT NOT NULL CHECK(json_valid(input)),
    schedule TEXT REFERENCES run_schedules(id),
    status TEXT NOT NULL CHECK(status IN ('queued','claimed','review','failed','cancelled','stale','accepted','rejected')),
    agent TEXT,
    attempt TEXT UNIQUE,
    generation INTEGER NOT NULL DEFAULT 0,
    lease_until INTEGER,
    handoff TEXT CHECK(handoff IS NULL OR json_valid(handoff)),
    result TEXT CHECK(result IS NULL OR json_valid(result)),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK((status='claimed') = (lease_until IS NOT NULL))
);
CREATE UNIQUE INDEX active_run ON runs(workflow,node,platform)
    WHERE status IN ('queued','claimed','review');
CREATE INDEX workflow_runs ON runs(workflow);
CREATE TABLE run_events (
    sequence INTEGER PRIMARY KEY,
    run TEXT NOT NULL REFERENCES runs(id),
    kind TEXT NOT NULL,
    agent TEXT,
    attempt TEXT,
    generation INTEGER NOT NULL,
    detail TEXT NOT NULL CHECK(json_valid(detail)),
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX run_history ON run_events(run,sequence);
CREATE TABLE run_requests (
    id TEXT PRIMARY KEY,
    request TEXT NOT NULL,
    response TEXT NOT NULL CHECK(json_valid(response))
);
PRAGMA user_version = 2;
