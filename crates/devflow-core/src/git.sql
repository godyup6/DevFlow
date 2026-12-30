CREATE TABLE git_operations (
    seq INTEGER PRIMARY KEY,
    request_id TEXT NOT NULL,
    request TEXT NOT NULL CHECK(json_valid(request)),
    workflow TEXT NOT NULL REFERENCES workflows(id),
    node TEXT NOT NULL,
    platform TEXT NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body)),
    phase TEXT NOT NULL CHECK(phase IN ('pending','applied','aborted')),
    progress INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX git_history ON git_operations(workflow,node,platform,phase,seq);
CREATE UNIQUE INDEX git_pending ON git_operations(phase) WHERE phase='pending';

-- Keep the short durable interval between the two commits free of edits to
-- the decision's inputs. Other agents can still renew leases and report.
CREATE TRIGGER git_revision BEFORE UPDATE OF revision ON project
WHEN EXISTS(SELECT 1 FROM git_operations WHERE phase='pending')
BEGIN SELECT RAISE(ABORT,'Git 应用待完成，请查看 git status'); END;
CREATE TRIGGER git_run BEFORE UPDATE OF status ON runs
WHEN EXISTS(SELECT 1 FROM git_operations WHERE phase='pending'
    AND workflow=OLD.workflow AND node=OLD.node AND platform=OLD.platform)
BEGIN SELECT RAISE(ABORT,'该节点正在应用 Git 变更，请查看 git status'); END;
CREATE TRIGGER git_enqueue BEFORE INSERT ON runs
WHEN EXISTS(SELECT 1 FROM git_operations WHERE phase='pending'
    AND workflow=NEW.workflow AND node=NEW.node AND platform=NEW.platform)
BEGIN SELECT RAISE(ABORT,'该节点正在应用 Git 变更，请查看 git status'); END;
CREATE TRIGGER git_request BEFORE INSERT ON run_requests
WHEN EXISTS(SELECT 1 FROM git_operations WHERE phase='pending' AND request_id=NEW.id)
BEGIN SELECT RAISE(ABORT,'该请求正在应用 Git 变更'); END;

-- Never move a pre-upgrade Agent out of a directory it has already edited.
UPDATE runs SET input=json_set(input,'$.gitManaged',json('true'))
WHERE status='queued' AND generation=0 AND EXISTS(
    SELECT 1 FROM json_each(runs.input,'$.context.development.bindings') AS binding
    WHERE json_extract(binding.value,'$.role') IN ('开发','公共')
      AND json_type(binding.value,'$.repository')='text'
);
PRAGMA user_version = 7;
