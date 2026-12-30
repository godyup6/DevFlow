use super::AgentSession;
use crate::{Error, Result, Store};
use rusqlite::params;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionIdentity {
    pub provider: String,
    pub id: String,
    pub scope: String,
}

// v16 Rust callers supply a bare Codex thread ID.
impl From<&str> for SessionIdentity {
    fn from(id: &str) -> Self {
        Self {
            provider: "codex".into(),
            id: id.into(),
            scope: "local".into(),
        }
    }
}

impl SessionIdentity {
    pub(super) fn verify(&self, item: &Value) -> Result<()> {
        if item["threadId"] != self.id
            || item["provider"] != self.provider
            || item["hostScope"] != self.scope
        {
            return Err(Error::invalid("当前宿主、环境或原会话与请求不符"));
        }
        Ok(())
    }
}

impl Store {
    // A conflicting runtime must never overwrite an existing binding or its permissions.
    pub fn register_session(&self, session: &AgentSession, scope: &str, title: &str) -> Result<()> {
        // Discovery can identify an Antigravity project without a local directory.
        // Actual workflow bindings and task dispatch still require an absolute cwd.
        if !(session.provider == "antigravity"
            && session.source == "desktop"
            && session.cwd.is_empty()
            && super::session::valid_conversation(&session.session_id))
        {
            session.resume_command()?;
        }
        if scope.is_empty()
            || scope.len() > 1024
            || !matches!(
                session.provider.as_str(),
                "codex" | "claude" | "antigravity"
            )
        {
            return Err(Error::invalid("请核对原会话宿主"));
        }
        let title: String = title.chars().take(200).collect();
        let changed = self.0.execute("INSERT INTO session_registry(group_id,provider,thread,host_scope,title,cwd,source,expires)
            SELECT id,?1,?2,?3,?4,?5,?6,unixepoch()+90 FROM selected_group WHERE true
            ON CONFLICT(group_id,provider,thread) DO UPDATE SET last_seen=unixepoch(),expires=excluded.expires,
                title=CASE WHEN excluded.title='' THEN session_registry.title ELSE excluded.title END,
                cwd=coalesce(nullif(excluded.cwd,''),session_registry.cwd),source=excluded.source
            WHERE session_registry.host_scope=excluded.host_scope",
            params![session.provider,session.session_id,scope,title,session.cwd,session.source])?;
        if changed != 1 {
            return Err(Error::invalid("项目组或会话环境已变化，请重新核对绑定"));
        }
        Ok(())
    }

    pub fn registered_sessions(&self, provider: &str) -> Result<Vec<Value>> {
        let mut query=self.0.prepare("SELECT thread,host_scope,title,cwd,source,last_seen,expires,as_user,expires>unixepoch()
            FROM session_registry WHERE group_id=(SELECT id FROM selected_group) AND provider=? ORDER BY last_seen DESC")?;
        let rows=query.query_map([provider], |r| Ok(json!({
            "provider":provider,"sessionId":r.get::<_,String>(0)?,"hostScope":r.get::<_,String>(1)?,
            "title":r.get::<_,String>(2)?,"cwd":r.get::<_,String>(3)?,"source":r.get::<_,String>(4)?,
            "lastSeen":r.get::<_,i64>(5)?,"expiresAt":r.get::<_,i64>(6)?,"asUser":r.get::<_,bool>(7)?,
            "recent":r.get::<_,bool>(8)?,"status":"unknown"
        })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Count actual Skill receipts for this group. Liveness and native queue
    /// acknowledgments are separate and cannot establish that a turn ran.
    pub fn session_receipts(&self, provider: &str) -> Result<Value> {
        Ok(self.0.query_row(
            "SELECT count(received_at),max(received_at),
            count(*) FILTER(WHERE status='completed' AND received_at IS NOT NULL),
            count(*) FILTER(WHERE received_at IS NULL AND ended IS NULL AND status IN ('waiting','queued','sending','reconcile'))
            FROM session_requests WHERE provider=? AND response_mode='skill'
            AND workflow IN (SELECT id FROM group_workflows_view)",
            [provider],|row|Ok(json!({"received":row.get::<_,u64>(0)?,
                "lastReceivedAt":row.get::<_,Option<i64>>(1)?,"completed":row.get::<_,u64>(2)?,
                "awaitingReceipt":row.get::<_,u64>(3)?})))?)
    }

    pub fn reserve_sidecar_send(&self, id: &str) -> Result<bool> {
        Ok(self.0.execute("UPDATE session_requests SET delivery=json_set(delivery,'$.sidecarSentAt',unixepoch())
            WHERE id=? AND ended IS NULL AND status='sending' AND transport='antigravity_sidecar'
            AND delivery->>'$.sidecarSentAt' IS NULL AND workflow IN (SELECT id FROM group_workflows_view)
            AND EXISTS (SELECT 1 FROM session_registry s WHERE s.group_id=(SELECT id FROM selected_group)
              AND s.provider='antigravity' AND s.thread=session_requests.thread
              AND s.host_scope=session_requests.host_scope
              AND (coalesce(session_requests.delivery->>'$.asUser',0)=0 OR s.as_user=1))",[id])?==1)
    }

    pub fn authorize_user_message(&self, id: &str, scope: &str, allow: bool) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE session_registry SET as_user=?1
           WHERE group_id=(SELECT id FROM selected_group) AND provider='antigravity'
           AND thread=?2 AND host_scope=?3",
            params![allow, id, scope],
        )?;
        if changed != 1 {
            return Err(Error::invalid("请先检测并核对目标会话及项目"));
        }
        Ok(())
    }

    // Only a previously unsent request can acquire its first observed host scope.
    pub fn pin_session_scope(&self, id: &str, identity: &SessionIdentity) -> Result<()> {
        let changed=self.0.execute("UPDATE session_requests SET host_scope=?1
            WHERE id=?2 AND provider=?3 AND thread=?4 AND host_scope IN ('local',?1)
            AND ended IS NULL AND status='created' AND workflow IN (SELECT id FROM group_workflows_view)
            AND EXISTS(SELECT 1 FROM session_registry WHERE group_id=(SELECT id FROM selected_group)
                AND provider=?3 AND thread=?4 AND host_scope=?1)",
            params![identity.scope,id,identity.provider,identity.id])?;
        if changed != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
