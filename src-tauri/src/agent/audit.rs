//! Content-free compliance audit repository for Agent V3.
//!
//! Security invariants (`AGENT_ARCHITECTURE.md` §8.2, `SECURITY.md` §24.6):
//! - Stores only structured, content-free metadata (IDs, timestamps, primitive,
//!   SHA-256 digest of command/action, risk tier, policy decision, approval
//!   outcome, exit code, duration, error code).
//! - Never stores raw command strings, terminal outputs, remote file bodies,
//!   diffs, conversation text, model reasoning, or credentials.
//! - Strictly bounded (`MAX_AUDIT_RECORDS`) and supports listing, export, and
//!   one-click clear.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::domain::AppResult;
use crate::storage::JsonRepository;

const MAX_AUDIT_RECORDS: usize = 10_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuditRecord {
    pub audit_id: Uuid,
    pub timestamp_epoch_ms: u64,
    pub run_id: Uuid,
    pub target_profile_id: Uuid,
    pub environment: Option<String>,
    pub primitive: String,
    pub action_sha256: String,
    pub risk_tier: String,
    pub policy_version: u64,
    pub policy_decision: String,
    pub approval_outcome: Option<String>,
    pub exit_code: Option<u32>,
    pub duration_ms: u64,
    pub error_code: Option<String>,
}

#[derive(Clone)]
pub(crate) struct AgentAuditService {
    repository: JsonRepository<Vec<AgentAuditRecord>>,
    lock: Arc<Mutex<()>>,
}

impl AgentAuditService {
    pub(crate) fn at_path(path: impl Into<PathBuf>) -> Self {
        Self {
            repository: JsonRepository::new(path),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub(crate) async fn record(&self, entry: AgentAuditRecord) -> AppResult<()> {
        let _guard = self.lock.lock().await;
        let mut records = self.repository.load_or_default().await?;
        records.push(entry);
        if records.len() > MAX_AUDIT_RECORDS {
            let excess = records.len() - MAX_AUDIT_RECORDS;
            records.drain(..excess);
        }
        self.repository.save_atomic(&records).await
    }

    pub(crate) async fn list(&self, limit: usize) -> AppResult<Vec<AgentAuditRecord>> {
        let _guard = self.lock.lock().await;
        let mut records = self.repository.load_or_default().await?;
        records.reverse();
        records.truncate(limit.clamp(1, 500));
        Ok(records)
    }

    pub(crate) async fn clear(&self) -> AppResult<()> {
        let _guard = self.lock.lock().await;
        self.repository.save_atomic(&Vec::new()).await
    }
}

pub(crate) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_lists_and_clears_content_free_audit_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = AgentAuditService::at_path(dir.path().join("agent-v3-audit.json"));
        let entry = AgentAuditRecord {
            audit_id: Uuid::new_v4(),
            timestamp_epoch_ms: now_epoch_ms(),
            run_id: Uuid::new_v4(),
            target_profile_id: Uuid::new_v4(),
            environment: Some("production".into()),
            primitive: "exec.run".into(),
            action_sha256: "abc123".into(),
            risk_tier: "l0_safe_read".into(),
            policy_version: 1,
            policy_decision: "allow".into(),
            approval_outcome: None,
            exit_code: Some(0),
            duration_ms: 42,
            error_code: None,
        };
        service.record(entry.clone()).await.expect("record");
        let list = service.list(50).await.expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].audit_id, entry.audit_id);

        service.clear().await.expect("clear");
        assert!(service.list(50).await.expect("list after clear").is_empty());
    }
}
