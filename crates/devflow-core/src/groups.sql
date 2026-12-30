CREATE TABLE project_groups (
    id TEXT PRIMARY KEY,
    name_key TEXT NOT NULL,
    metadata TEXT NOT NULL CHECK(json_valid(metadata)),
    config TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(config)),
    archived_at INTEGER
);
CREATE UNIQUE INDEX active_group_name ON project_groups(name_key) WHERE archived_at IS NULL;

ALTER TABLE project RENAME TO single_project;
CREATE TABLE project (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    revision INTEGER NOT NULL,
    current_group TEXT REFERENCES project_groups(id)
);
ALTER TABLE workflows ADD COLUMN group_id TEXT REFERENCES project_groups(id);
CREATE INDEX group_workflows ON workflows(group_id,position);
PRAGMA user_version = 3;
