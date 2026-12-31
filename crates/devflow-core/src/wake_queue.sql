-- Only schedule work caused by this connection. Startup recovery scans all groups.
CREATE TEMP TABLE wake_changes(workflow TEXT PRIMARY KEY);
CREATE TEMP TRIGGER new_mail AFTER INSERT ON main.agent_messages
BEGIN INSERT INTO wake_changes VALUES(NEW.workflow) ON CONFLICT DO NOTHING; END;
CREATE TEMP TRIGGER resumed_mail AFTER DELETE ON main.workflow_pauses
BEGIN INSERT INTO wake_changes VALUES(OLD.workflow) ON CONFLICT DO NOTHING; END;
CREATE TEMP TRIGGER bound_mail AFTER UPDATE OF body ON main.workflows
WHEN OLD.body->'$.mainAgent' IS NOT NEW.body->'$.mainAgent'
BEGIN
    INSERT INTO wake_changes SELECT id FROM workflows WHERE group_id=NEW.group_id ON CONFLICT DO NOTHING;
    UPDATE wake_state SET token=NULL,lease_until=0,retry_at=0,failures=0,error=NULL
    WHERE workflow=NEW.id AND target='';
END;
CREATE TEMP TRIGGER supervisor_session AFTER INSERT ON main.run_events WHEN NEW.kind='session'
BEGIN
    INSERT INTO wake_changes SELECT workflow FROM runs WHERE id=NEW.run ON CONFLICT DO NOTHING;
END;

CREATE TEMP VIEW wake_queue AS
SELECT m.*,coalesce(m.recipient_run,'') AS target
FROM agent_messages m JOIN runs r ON r.id=m.run
LEFT JOIN wake_state s ON s.workflow=m.workflow AND s.target=coalesce(m.recipient_run,'')
WHERE m.acknowledged_at IS NULL AND m.sequence>coalesce(s.cursor,0)
  AND r.status NOT IN ('cancelled','stale')
  AND (m.recipient='main' OR m.recipient_run IS NOT NULL)
  AND CASE m.body->>'$.kind'
    WHEN 'recovery' THEN r.status='claimed' AND r.lease_until>unixepoch()
        AND r.generation=m.body->>'$.generation' AND r.progress->>'$.recovery.stage'='coordinating'
        AND r.progress->>'$.recovery.deadline'>unixepoch()
        AND r.progress->>'$.recovery.requestId'=m.id
        AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases l WHERE l.run=r.id)
    WHEN 'decision' THEN r.status IN ('claimed','queued','review')
    WHEN 'conflict' THEN r.status IN ('claimed','queued','review')
    WHEN 'blocked' THEN r.block_reason IS NOT NULL AND r.status='queued'
    WHEN 'checks_failed' THEN m.body->>'$.consecutive'>=2 AND r.status IN ('queued','claimed')
    WHEN 'auto_paused' THEN r.status='review'
    WHEN 'git_interrupted' THEN r.status='review'
    WHEN 'failed' THEN r.status='failed' AND NOT EXISTS(
        SELECT 1 FROM runs newer WHERE newer.workflow=r.workflow AND newer.node=r.node
        AND newer.platform=r.platform AND newer.rowid>r.rowid)
    WHEN 'subflow_complete' THEN coalesce(m.body->>'$.automatic',0)=0 AND NOT EXISTS(
        SELECT 1 FROM runs parent WHERE parent.workflow=m.workflow
        AND parent.node=m.body->>'$.parent.node' AND parent.plan=m.body->>'$.parent.plan'
        AND parent.input->>'$.context.subflow.workflow'=r.workflow
        AND parent.status IN ('queued','claimed','review','accepted')
        AND EXISTS(SELECT 1 FROM json_each(parent.input,'$.context.subflow.tasks') t
                    WHERE t.value->>'$.run'=m.run))
    WHEN 'swarm_complete' THEN r.status='accepted' AND coalesce(m.body->>'$.superseded',0)=0 AND NOT EXISTS(
        SELECT 1 FROM agent_messages later WHERE later.workflow=m.workflow
        AND later.sequence>m.sequence AND later.body->>'$.kind'='swarm_complete')
    WHEN 'paused' THEN r.status='accepted'
    ELSE 0 END;
