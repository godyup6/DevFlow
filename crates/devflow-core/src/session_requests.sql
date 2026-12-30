CREATE TABLE IF NOT EXISTS session_requests (
    id TEXT PRIMARY KEY,
    workflow TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    run TEXT REFERENCES runs(id) ON DELETE CASCADE,
    node TEXT,
    kind TEXT NOT NULL CHECK(kind IN ('compose','develop','verify','coordinate','failure','notice','permission')),
    provider TEXT NOT NULL CHECK(provider IN ('codex','claude','antigravity')),
    thread TEXT NOT NULL,
    host_scope TEXT NOT NULL DEFAULT 'local',
    transport TEXT NOT NULL CHECK(transport IN ('codex_queue','cli_resume','claude_socket','antigravity_sidecar','manual')),
    response_mode TEXT GENERATED ALWAYS AS (CASE transport WHEN 'cli_resume' THEN 'process' ELSE 'skill' END) VIRTUAL,
    received_at INTEGER,
    revision INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload)),
    status TEXT NOT NULL DEFAULT 'created',
    delivery TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(delivery)),
    turn TEXT,
    answer TEXT CHECK(json_valid(answer)),
    result TEXT CHECK(json_valid(result)),
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    updated INTEGER NOT NULL DEFAULT (unixepoch()),
    ended INTEGER,
    dismissed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS session_inbox ON session_requests(provider,thread,host_scope,created) WHERE ended IS NULL;
CREATE INDEX IF NOT EXISTS session_workflow ON session_requests(workflow, kind, created);
CREATE UNIQUE INDEX IF NOT EXISTS active_assistance ON session_requests(run)
    WHERE kind='permission' AND ended IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS session_task ON session_requests(run) WHERE ended IS NULL AND kind IN ('develop','verify');
CREATE UNIQUE INDEX IF NOT EXISTS session_failure ON session_requests(run) WHERE kind='failure';
CREATE UNIQUE INDEX IF NOT EXISTS session_notice ON session_requests(run,payload->>'$.notice.event',payload->>'$.notice.generation') WHERE kind='notice';
CREATE UNIQUE INDEX IF NOT EXISTS session_wake ON session_requests(workflow,payload->>'$.wake.target')
    WHERE kind='coordinate' AND ended IS NULL;

CREATE TRIGGER IF NOT EXISTS composer_superseded AFTER UPDATE OF request_id ON composer_replies
WHEN OLD.request_id <> NEW.request_id
BEGIN
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE id=OLD.request_id AND workflow=OLD.workflow AND kind='compose' AND ended IS NULL;
END;

CREATE TRIGGER IF NOT EXISTS session_binding_changed AFTER UPDATE OF body ON workflows
WHEN OLD.body->'$.mainAgent' IS NOT NEW.body->'$.mainAgent' OR NEW.body->>'$.archivedAt' IS NOT NULL
BEGIN
    UPDATE composer_replies SET request_id='' WHERE workflow=NEW.id;
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE kind='permission' AND ended IS NULL
          AND (workflow=NEW.id OR payload->>'$.binding'=NEW.id);
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE kind IN ('failure','notice') AND ended IS NULL AND workflow=NEW.id;
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE kind='coordinate' AND ended IS NULL AND (workflow=NEW.id OR payload->>'$.wake.binding'=NEW.id);
END;

-- A dispatch belongs to one phase and one assignment, even when the run ID survives a repair.
CREATE TRIGGER IF NOT EXISTS session_run_event AFTER INSERT ON run_events
WHEN NEW.kind IN ('claimed','implemented','checks_failed','review','failed','cancelled','stale',
                  'handoff','blocked','dispatch','queued','released')
BEGIN
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE kind='notice' AND run=NEW.run AND ended IS NULL AND NEW.kind IN ('queued','cancelled','stale');
    UPDATE session_requests SET
        status=CASE NEW.kind WHEN 'claimed' THEN 'running'
            WHEN 'implemented' THEN 'completed' WHEN 'review' THEN 'completed'
            WHEN 'checks_failed' THEN 'failed' WHEN 'failed' THEN 'failed' ELSE 'cancelled' END,
        updated=unixepoch(),ended=CASE WHEN NEW.kind<>'claimed' THEN unixepoch() END,
        result=json_object('runId',NEW.run,'generation',NEW.generation,'event',NEW.kind,
                           'summary',CASE WHEN kind='verify' THEN coalesce(NEW.detail->>'$.verification.summary',
                              NEW.detail->>'$.summary') ELSE NEW.detail->>'$.summary' END)
        WHERE run=NEW.run AND ended IS NULL AND kind IN ('develop','verify');
END;

CREATE TRIGGER IF NOT EXISTS notice_resolved AFTER INSERT ON run_events
WHEN NEW.kind IN ('accepted','rejected','unblocked')
BEGIN
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE run=NEW.run AND kind='notice' AND ended IS NULL
        AND payload->>'$.notice.event' IN ('review','auto_paused','blocked');
END;

-- Delivery changes must reach run_updates even after the worker has exited.
CREATE TRIGGER IF NOT EXISTS failure_delivery_changed AFTER UPDATE OF status,delivery ON session_requests
WHEN NEW.kind IN ('failure','notice') AND (NEW.status<>OLD.status OR NEW.delivery IS NOT OLD.delivery)
BEGIN
    INSERT INTO run_events(run,kind,generation,detail)
      SELECT run,CASE NEW.kind WHEN 'failure' THEN 'failure_notice' ELSE 'task_notice' END,generation,json_object('status',NEW.status,'requestId',NEW.id)
      FROM run_events WHERE run=NEW.run AND kind IN ('failed','review','auto_paused','accepted','blocked','rejected') ORDER BY sequence DESC LIMIT 1;
END;
-- Endpoint paths and credentials belong to the live host, never the registry.
CREATE TABLE IF NOT EXISTS session_registry (
    group_id TEXT NOT NULL REFERENCES project_groups(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    thread TEXT NOT NULL,
    host_scope TEXT NOT NULL,
    title TEXT NOT NULL,
    cwd TEXT NOT NULL,
    source TEXT NOT NULL,
    last_seen INTEGER NOT NULL DEFAULT (unixepoch()),
    expires INTEGER NOT NULL,
    as_user INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(group_id,provider,thread)
);
-- Invalidate a foreground ticket in the same transaction as lease loss.
CREATE TRIGGER IF NOT EXISTS assistance_invalidated AFTER UPDATE OF status,attempt,generation ON runs
WHEN NEW.status<>'claimed' OR OLD.attempt IS NOT NEW.attempt OR OLD.generation<>NEW.generation
BEGIN
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE run=NEW.id AND kind='permission' AND ended IS NULL;
END;
CREATE TRIGGER IF NOT EXISTS assistance_policy_changed AFTER UPDATE OF body ON workflows
WHEN OLD.body->'$.assistance' IS NOT NEW.body->'$.assistance'
BEGIN
    UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
        WHERE kind='permission' AND ended IS NULL
          AND (workflow=NEW.id OR payload->>'$.binding'=NEW.id);
END;
CREATE TRIGGER IF NOT EXISTS assistance_closed AFTER UPDATE OF status ON session_requests
WHEN NEW.kind='permission' AND NEW.status IN ('expired','cancelled') AND OLD.ended IS NULL
BEGIN
    INSERT INTO run_events(run,kind,generation,attempt,detail)
        VALUES (NEW.run,'assistance_result',NEW.payload->>'$.owner.generation',NEW.payload->>'$.owner.attempt',
        json_object('requestId',NEW.id,'status',NEW.status,'summary',coalesce(NEW.result->>'$.summary','协助已取消')));
END;
PRAGMA user_version=20;
