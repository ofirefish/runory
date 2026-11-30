//! Agent V3 `verify.wait` primitive — delayed anti-resurrection and
//! condition-based health verification.
//!
//! Security invariants:
//! - Only AST-proven read-only commands (`L0SafeRead` / `L1SensitiveRead`) may
//!   be executed by `verify.wait`; any `L2+` mutating or unknown command is
//!   rejected Fail-Closed.
//! - Supports cancellation-aware sleeping so Stop aborts wait intervals
//!   immediately.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

use super::redaction::redact_text;
use super::shell_ast::{classify_shell_command, ShellRiskTier};
use super::transport::SessionTransport;
use crate::domain::{AppError, AppResult, SessionId};
use crate::ssh::RemoteCommand;

const MAX_DELAY_SECS: u64 = 120;
const MAX_POLL_INTERVAL_SECS: u64 = 30;
const MAX_VERIFY_ATTEMPTS: u32 = 20;
const PREVIEW_LIMIT_BYTES: usize = 4 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum VerifyCondition {
    ExitCodeZero,
    ExitCodeNonZero,
    OutputContains(String),
    OutputNotContains(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyWaitRequest {
    pub command: String,
    #[serde(default)]
    pub delay_secs: u64,
    #[serde(default = "default_poll_interval_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    pub condition: VerifyCondition,
}

fn default_poll_interval_secs() -> u64 {
    3
}

fn default_max_attempts() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyWaitResult {
    pub verified: bool,
    pub attempts: u32,
    pub elapsed_ms: u64,
    pub last_exit_code: u32,
    pub last_stdout_preview: String,
    pub last_stderr_preview: String,
    pub failure_reason: Option<String>,
}

/// Executes a delayed / polled read-only verification check over
/// `SessionTransport`. Rejects non-read-only commands Fail-Closed.
pub(crate) async fn verify_wait(
    transport: &dyn SessionTransport,
    session_id: SessionId,
    expected_target_id: Uuid,
    request: &VerifyWaitRequest,
    mut cancellation: watch::Receiver<bool>,
) -> AppResult<VerifyWaitResult> {
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let trimmed = request.command.trim();
    if trimmed.is_empty() || trimmed.len() > 8 * 1024 {
        return Err(AppError::InvalidOperation);
    }
    // Fail-closed: verify.wait is strictly read-only.
    let classification = classify_shell_command(trimmed);
    if !matches!(
        classification.tier,
        ShellRiskTier::L0SafeRead | ShellRiskTier::L1SensitiveRead
    ) {
        return Err(AppError::InvalidOperation);
    }

    let delay = Duration::from_secs(request.delay_secs.min(MAX_DELAY_SECS));
    let poll_interval = Duration::from_secs(request.poll_interval_secs.clamp(1, MAX_POLL_INTERVAL_SECS));
    let max_attempts = request.max_attempts.clamp(1, MAX_VERIFY_ATTEMPTS);

    let started = Instant::now();
    if !delay.is_zero() {
        cancellable_sleep(delay, &mut cancellation).await?;
    }

    let mut last_exit_code = 1;
    let mut last_stdout = String::new();
    let mut last_stderr = String::new();

    for attempt in 1..=max_attempts {
        if *cancellation.borrow() {
            return Err(AppError::TransferCancelled);
        }
        let remote_cmd = RemoteCommand::freeform(trimmed.to_owned())?
            .with_timeout(Duration::from_secs(30));
        let res = transport
            .exec_cancellable(session_id, remote_cmd, cancellation.clone())
            .await?;
        last_exit_code = res.exit_code;
        let (redacted_out, _) = redact_text(&res.stdout);
        let (redacted_err, _) = redact_text(&res.stderr);
        last_stdout = truncate_utf8(&redacted_out, PREVIEW_LIMIT_BYTES);
        last_stderr = truncate_utf8(&redacted_err, PREVIEW_LIMIT_BYTES / 2);

        if condition_satisfied(&request.condition, res.exit_code, &redacted_out, &redacted_err) {
            return Ok(VerifyWaitResult {
                verified: true,
                attempts: attempt,
                elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                last_exit_code,
                last_stdout_preview: last_stdout,
                last_stderr_preview: last_stderr,
                failure_reason: None,
            });
        }

        if attempt < max_attempts {
            cancellable_sleep(poll_interval, &mut cancellation).await?;
        }
    }

    Ok(VerifyWaitResult {
        verified: false,
        attempts: max_attempts,
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        last_exit_code,
        last_stdout_preview: last_stdout,
        last_stderr_preview: last_stderr,
        failure_reason: Some(format!(
            "Verification condition {:?} not met after {max_attempts} attempt(s) (last exit code {last_exit_code})",
            request.condition
        )),
    })
}

fn condition_satisfied(
    condition: &VerifyCondition,
    exit_code: u32,
    stdout: &str,
    stderr: &str,
) -> bool {
    match condition {
        VerifyCondition::ExitCodeZero => exit_code == 0,
        VerifyCondition::ExitCodeNonZero => exit_code != 0,
        VerifyCondition::OutputContains(needle) => {
            !needle.is_empty() && (stdout.contains(needle) || stderr.contains(needle))
        }
        VerifyCondition::OutputNotContains(needle) => {
            !needle.is_empty() && !stdout.contains(needle) && !stderr.contains(needle)
        }
    }
}

async fn cancellable_sleep(
    duration: Duration,
    cancellation: &mut watch::Receiver<bool>,
) -> AppResult<()> {
    if *cancellation.borrow() {
        return Err(AppError::TransferCancelled);
    }
    tokio::select! {
        biased;
        _ = async {
            while !*cancellation.borrow() {
                if cancellation.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => Err(AppError::TransferCancelled),
        _ = tokio::time::sleep(duration) => Ok(()),
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    out.push_str("\n...[truncated]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::transport::{SessionTransport, TransportCapabilities};
    use crate::ssh::{RemoteExecResult, SftpChannel};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct SequenceTransport {
        profile_id: Uuid,
        responses: Vec<(u32, String)>,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl SessionTransport for SequenceTransport {
        async fn capabilities(&self, _session_id: SessionId) -> AppResult<TransportCapabilities> {
            Ok(TransportCapabilities {
                supports_exec_channel: true,
                supports_sftp: false,
                supports_pty_fallback: true,
                max_concurrent_exec: 4,
            })
        }

        async fn profile_id(&self, _session_id: SessionId) -> AppResult<Uuid> {
            Ok(self.profile_id)
        }

        async fn exec_cancellable(
            &self,
            _session_id: SessionId,
            _command: RemoteCommand,
            _cancellation: watch::Receiver<bool>,
        ) -> AppResult<RemoteExecResult> {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let (exit_code, stdout) = self
                .responses
                .get(idx)
                .or_else(|| self.responses.last())
                .cloned()
                .unwrap_or((1, String::new()));
            Ok(RemoteExecResult {
                stdout,
                stderr: String::new(),
                exit_code,
            })
        }

        async fn sftp(&self, _session_id: SessionId) -> AppResult<Arc<SftpChannel>> {
            Err(AppError::InvalidOperation)
        }
    }

    #[tokio::test]
    async fn rejects_mutating_command_fail_closed() {
        let profile_id = Uuid::new_v4();
        let transport = SequenceTransport {
            profile_id,
            responses: vec![(0, "ok".into())],
            calls: AtomicUsize::new(0),
        };
        let (_tx, rx) = watch::channel(false);
        let req = VerifyWaitRequest {
            command: "systemctl restart nginx".into(),
            delay_secs: 0,
            poll_interval_secs: 1,
            max_attempts: 1,
            condition: VerifyCondition::ExitCodeZero,
        };
        let err = verify_wait(&transport, Uuid::new_v4(), profile_id, &req, rx)
            .await
            .expect_err("mutating command must be rejected in verify.wait");
        assert!(matches!(err, AppError::InvalidOperation));
    }

    #[tokio::test]
    async fn verifies_anti_resurrection_output_not_contains() {
        let profile_id = Uuid::new_v4();
        let transport = SequenceTransport {
            profile_id,
            responses: vec![(0, "root 1 systemd\n".into())],
            calls: AtomicUsize::new(0),
        };
        let (_tx, rx) = watch::channel(false);
        let req = VerifyWaitRequest {
            command: "ps -ef".into(),
            delay_secs: 0,
            poll_interval_secs: 1,
            max_attempts: 1,
            condition: VerifyCondition::OutputNotContains("xmrig".into()),
        };
        let res = verify_wait(&transport, Uuid::new_v4(), profile_id, &req, rx)
            .await
            .expect("verify_wait");
        assert!(res.verified);
        assert_eq!(res.attempts, 1);
    }

    #[tokio::test]
    async fn cancellation_aborts_delay_immediately() {
        let profile_id = Uuid::new_v4();
        let transport = SequenceTransport {
            profile_id,
            responses: vec![(0, "active".into())],
            calls: AtomicUsize::new(0),
        };
        let (tx, rx) = watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let _ = tx.send(true);
        });
        let req = VerifyWaitRequest {
            command: "systemctl is-active nginx".into(),
            delay_secs: 60,
            poll_interval_secs: 1,
            max_attempts: 1,
            condition: VerifyCondition::OutputContains("active".into()),
        };
        let err = tokio::time::timeout(
            Duration::from_secs(2),
            verify_wait(&transport, Uuid::new_v4(), profile_id, &req, rx),
        )
        .await
        .expect("cancel must wake sleep promptly")
        .expect_err("should be cancelled");
        assert!(matches!(err, AppError::TransferCancelled));
    }
}
