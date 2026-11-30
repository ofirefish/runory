//! Agent V3 approved-command execution boundary.
//!
//! Uses `SessionTransport` (Direct SSH, JumpHost, or Bastion) to execute
//! non-interactive commands on an isolated SSH `ExecChannel`, returning exact
//! `exit_code`, separated `stdout`/`stderr`, deterministic cancellation, and
//! field-level secret redaction — eliminating interactive PTY prompt guessing,
//! line-wrap 60s timeouts, and user-typing concatenation hazards.

use std::time::{Duration, Instant};

use tokio::sync::watch;
use uuid::Uuid;

use super::decision::PreparedCommandProposal;
use super::redaction::redact_text;
use super::transport::{SessionTransport, UnifiedSessionTransport};
use crate::connection::BastionSessionBridge;
use crate::domain::{AppError, SessionId};
use crate::ssh::{RemoteCommand, ServerSessionManager};

pub const COMMAND_EXIT_NON_ZERO: &str = "COMMAND_EXIT_NON_ZERO";
pub const COMMAND_CANCELLED: &str = "COMMAND_CANCELLED";
pub const COMMAND_TARGET_MISMATCH: &str = "COMMAND_TARGET_MISMATCH";
const OBSERVATION_TEXT_LIMIT: usize = 64 * 1024;
const DEFAULT_COMMAND_TIMEOUT_SECS: u64 = 60;

#[derive(Clone, Debug)]
pub struct CommandOutcome {
    pub command_id: Uuid,
    pub success: bool,
    pub exit_code: Option<u32>,
    pub stdout: String,
    pub stderr: String,
    pub error_code: Option<String>,
    pub duration_ms: u64,
    pub cancelled: bool,
}

impl CommandOutcome {
    pub fn failure(command_id: Uuid, error_code: impl Into<String>) -> Self {
        Self {
            command_id,
            success: false,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            error_code: Some(error_code.into()),
            duration_ms: 0,
            cancelled: false,
        }
    }
}

pub struct AgentCommandExecutionService<'a> {
    sessions: &'a ServerSessionManager,
    bastion: Option<&'a BastionSessionBridge>,
}

impl<'a> AgentCommandExecutionService<'a> {
    pub fn new(sessions: &'a ServerSessionManager) -> Self {
        Self {
            sessions,
            bastion: None,
        }
    }

    pub fn with_bastion(
        sessions: &'a ServerSessionManager,
        bastion: &'a BastionSessionBridge,
    ) -> Self {
        Self {
            sessions,
            bastion: Some(bastion),
        }
    }

    pub async fn execute(
        &self,
        session_id: SessionId,
        target_id: Uuid,
        command: &PreparedCommandProposal,
        cancellation: watch::Receiver<bool>,
    ) -> CommandOutcome {
        if *cancellation.borrow() {
            let mut outcome = CommandOutcome::failure(command.command_id, COMMAND_CANCELLED);
            outcome.cancelled = true;
            return outcome;
        }
        let transport = UnifiedSessionTransport::new(self.sessions, self.bastion);
        match transport.profile_id(session_id).await {
            Ok(bound_target) if bound_target == target_id => {}
            Err(AppError::SessionNotFound) => {
                return CommandOutcome::failure(command.command_id, AppError::SessionNotFound.code());
            }
            _ => return CommandOutcome::failure(command.command_id, COMMAND_TARGET_MISMATCH),
        }

        let remote_cmd = match RemoteCommand::freeform(command.command.clone()) {
            Ok(cmd) => cmd.with_timeout(Duration::from_secs(DEFAULT_COMMAND_TIMEOUT_SECS)),
            Err(err) => return CommandOutcome::failure(command.command_id, err.code()),
        };

        let started = Instant::now();
        let result = transport
            .exec_cancellable(session_id, remote_cmd, cancellation)
            .await;
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        match result {
            Ok(exec_res) => {
                let (stdout, _) = redact_text(&exec_res.stdout);
                let (stderr, _) = redact_text(&exec_res.stderr);
                let success = exec_res.exit_code == 0;
                CommandOutcome {
                    command_id: command.command_id,
                    success,
                    exit_code: Some(exec_res.exit_code),
                    stdout: bounded(&stdout),
                    stderr: bounded(&stderr),
                    error_code: (!success).then(|| COMMAND_EXIT_NON_ZERO.into()),
                    duration_ms,
                    cancelled: false,
                }
            }
            Err(AppError::TransferCancelled) => {
                let mut outcome = CommandOutcome::failure(command.command_id, COMMAND_CANCELLED);
                outcome.duration_ms = duration_ms;
                outcome.cancelled = true;
                outcome
            }
            Err(error) => {
                let mut outcome = CommandOutcome::failure(command.command_id, error.code());
                outcome.duration_ms = duration_ms;
                outcome
            }
        }
    }
}

fn bounded(value: &str) -> String {
    value.chars().take(OBSERVATION_TEXT_LIMIT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_failures_are_content_free() {
        let outcome = CommandOutcome::failure(Uuid::new_v4(), COMMAND_TARGET_MISMATCH);
        assert!(outcome.stdout.is_empty());
        assert!(outcome.stderr.is_empty());
        assert_eq!(outcome.error_code.as_deref(), Some(COMMAND_TARGET_MISMATCH));
    }
}
