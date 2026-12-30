CREATE TABLE project (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    revision INTEGER NOT NULL,
    metadata TEXT NOT NULL CHECK(json_valid(metadata))
);
CREATE TABLE workflows (
    id TEXT PRIMARY KEY,
    position INTEGER NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body))
);
CREATE TABLE releases (
    workflow TEXT NOT NULL REFERENCES workflows(id),
    version INTEGER NOT NULL,
    source TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    body TEXT NOT NULL CHECK(json_valid(body)),
    PRIMARY KEY (workflow, version)
);
CREATE TABLE plan_revisions (
    workflow TEXT NOT NULL REFERENCES workflows(id),
    node TEXT NOT NULL,
    plan TEXT NOT NULL,
    revision INTEGER NOT NULL,
    content TEXT NOT NULL,
    PRIMARY KEY(workflow, node, plan, revision)
);
CREATE TABLE events (
    revision INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    workflow TEXT,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE legacy_backup (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    original TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
PRAGMA user_version = 1;
