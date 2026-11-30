//! Agent V3 `privilege.elevate` primitive — zero-trace transient `sudo -S`
//! elevation over `SessionTransport`.
//!
//! Security invariants:
//! - Never places passwords in shell argv, command history, logs, events,
//!   observations, audit records, or model context.
//! - Pipes transient password bytes exclusively through SSH ExecChannel stdin
//!   (`sudo -S -p "" sh -c <cmd>`) and zeroizes buffers immediately on drop.
//! - Hard-blocks `L3DestructiveCritical` commands before any elevation occurs.

use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::artifact::{artifact_reference, store_large_output, ArtifactReference, ArtifactStore};
use super::audit::now_epoch_ms;
use super::redaction::redact_text;
use super::shell_ast::{classify_shell_command, ShellRiskTier};
use super::transport::SessionTransport;
use crate::domain::{AppError, AppResult, SessionId};
use crate::ssh::RemoteCommand;

const INLINE_OUTPUT_LIMIT_BYTES: usize = 8 * 1024;
const DEFAULT_ELEVATE_TIMEOUT_SECS: u64 = 60;
const MAX_ELEVATE_TIMEOUT_SECS: u64 = 300;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ElevationCapability {
    AlreadyRoot,
    PasswordlessSudo,
    PasswordRequired,
    SudoUnavailable,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevationProbeResult {
    pub uid: Option<u32>,
    pub capability: ElevationCapability,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElevatedExecResult {
    pub exit_code: u32,
    pub stdout_preview: String,
    pub stderr_preview: String,
    pub duration_ms: u64,
    pub used_password: bool,
    pub artifact: Option<ArtifactReference>,
}

/// Probes whether the remote session is already root, has passwordless sudo,
/// requires a sudo password, or lacks sudo altogether.
pub(crate) async fn probe_elevation(
    transport: &dyn SessionTransport,
    session_id: SessionId,
    expected_target_id: Uuid,
    cancellation: watch::Receiver<bool>,
) -> AppResult<ElevationProbeResult> {
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let script = "uid=$(id -u 2>/dev/null || echo ''); echo \"UID:$uid\"; \
        if [ \"$uid\" = \"0\" ]; then echo 'CAP:root'; \
        elif ! command -v sudo >/dev/null 2>&1; then echo 'CAP:unavailable'; \
        elif sudo -n true >/dev/null 2>&1; then echo 'CAP:passwordless'; \
        else echo 'CAP:password_required'; fi";
    let cmd = RemoteCommand::freeform(script.to_owned())?.with_timeout(Duration::from_secs(15));
    let res = transport
        .exec_cancellable(session_id, cmd, cancellation)
        .await?;
    Ok(parse_elevation_probe(&res.stdout))
}

pub(crate) fn parse_elevation_probe(stdout: &str) -> ElevationProbeResult {
    let mut uid = None;
    let mut capability = ElevationCapability::SudoUnavailable;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(raw_uid) = trimmed.strip_prefix("UID:") {
            uid = raw_uid.trim().parse::<u32>().ok();
        } else if let Some(cap) = trimmed.strip_prefix("CAP:") {
            capability = match cap.trim() {
                "root" => ElevationCapability::AlreadyRoot,
                "passwordless" => ElevationCapability::PasswordlessSudo,
                "password_required" => ElevationCapability::PasswordRequired,
                _ => ElevationCapability::SudoUnavailable,
            };
        }
    }
    ElevationProbeResult { uid, capability }
}

/// Executes a command with elevated privileges (`sudo -n` or transient `sudo -S`).
/// `transient_password` is consumed, piped via SSH ExecChannel stdin, and zeroized
/// immediately after execution.
pub(crate) async fn exec_elevated(
    transport: &dyn SessionTransport,
    artifacts: &dyn ArtifactStore,
    run_id: Uuid,
    session_id: SessionId,
    expected_target_id: Uuid,
    command: &str,
    transient_password: Option<Zeroizing<String>>,
    timeout_secs: Option<u64>,
    cancellation: watch::Receiver<bool>,
) -> AppResult<ElevatedExecResult> {
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let trimmed = command.trim();
    if trimmed.is_empty() || trimmed.len() > 16 * 1024 || trimmed.as_bytes().contains(&0) {
        return Err(AppError::InvalidOperation);
    }
    // Fail-closed: never elevate L3 destructive critical commands.
    let classification = classify_shell_command(trimmed);
    if classification.tier == ShellRiskTier::L3DestructiveCritical {
        return Err(AppError::InvalidOperation);
    }

    let timeout = Duration::from_secs(
        timeout_secs
            .unwrap_or(DEFAULT_ELEVATE_TIMEOUT_SECS)
            .clamp(1, MAX_ELEVATE_TIMEOUT_SECS),
    );

    let (remote_cmd, used_password) = match transient_password.as_ref() {
        Some(secret) if !secret.is_empty() => {
            // Pipe password exclusively over SSH ExecChannel stdin; never in argv.
            let mut stdin_buf = Zeroizing::new(Vec::with_capacity(secret.len() + 1));
            stdin_buf.extend_from_slice(secret.as_bytes());
            stdin_buf.push(b'\n');
            let cmd = RemoteCommand::program(
                "sudo",
                vec![
                    "-S".to_owned(),
                    "-p".to_owned(),
                    String::new(),
                    "sh".to_owned(),
                    "-c".to_owned(),
                    trimmed.to_owned(),
                ],
            )
            .with_stdin(stdin_buf.to_vec())?
            .with_timeout(timeout);
            (cmd, true)
        }
        _ => {
            let cmd = RemoteCommand::program(
                "sudo",
                vec![
                    "-n".to_owned(),
                    "sh".to_owned(),
                    "-c".to_owned(),
                    trimmed.to_owned(),
                ],
            )
            .with_timeout(timeout);
            (cmd, false)
        }
    };

    let started = Instant::now();
    let result = transport
        .exec_cancellable(session_id, remote_cmd, cancellation)
        .await?;
    let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

    // Scrub transient password in case a misconfigured remote PAM/sudo echoed it,
    // then apply semantic field-level secret redaction.
    let raw_stdout = scrub_secret(&result.stdout, transient_password.as_deref());
    let raw_stderr = scrub_secret(&result.stderr, transient_password.as_deref());
    drop(transient_password);

    let (stdout, _) = redact_text(&raw_stdout);
    let (stderr, _) = redact_text(&raw_stderr);

    let artifact = if stdout.len() + stderr.len() > INLINE_OUTPUT_LIMIT_BYTES {
        let full = if stderr.is_empty() {
            stdout.clone()
        } else {
            format!("--- STDOUT ---\n{stdout}\n--- STDERR ---\n{stderr}")
        };
        store_large_output(
            artifacts,
            run_id,
            Uuid::new_v4(),
            "privilege.elevate",
            "Elevated command output offloaded to ephemeral artifact",
            &full,
            now_epoch_ms(),
        )
        .ok()
        .map(|stored| artifact_reference(&stored))
    } else {
        None
    };

    Ok(ElevatedExecResult {
        exit_code: result.exit_code,
        stdout_preview: truncate_utf8(&stdout, INLINE_OUTPUT_LIMIT_BYTES),
        stderr_preview: truncate_utf8(&stderr, INLINE_OUTPUT_LIMIT_BYTES / 2),
        duration_ms,
        used_password,
        artifact,
    })
}

fn scrub_secret(text: &str, secret: Option<&String>) -> String {
    match secret {
        Some(secret) if !secret.is_empty() => text.replace(secret.as_str(), "[REDACTED]"),
        _ => text.to_owned(),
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
    use crate::agent::artifact::InMemoryArtifactStore;
    use crate::agent::transport::{SessionTransport, TransportCapabilities};
    use crate::ssh::{RemoteExecResult, SftpChannel};
    use std::sync::Arc;

    struct FakeTransport {
        profile_id: Uuid,
        stdout: String,
        stderr: String,
        exit_code: u32,
    }

    #[async_trait::async_trait]
    impl SessionTransport for FakeTransport {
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
            Ok(RemoteExecResult {
                stdout: self.stdout.clone(),
                stderr: self.stderr.clone(),
                exit_code: self.exit_code,
            })
        }

        async fn sftp(&self, _session_id: SessionId) -> AppResult<Arc<SftpChannel>> {
            Err(AppError::InvalidOperation)
        }
    }

    #[test]
    fn parses_elevation_probe_capabilities() {
        let root = parse_elevation_probe("UID:0\nCAP:root\n");
        assert_eq!(root.uid, Some(0));
        assert_eq!(root.capability, ElevationCapability::AlreadyRoot);

        let pwless = parse_elevation_probe("UID:1000\nCAP:passwordless\n");
        assert_eq!(pwless.uid, Some(1000));
        assert_eq!(pwless.capability, ElevationCapability::PasswordlessSudo);

        let required = parse_elevation_probe("UID:1000\nCAP:password_required\n");
        assert_eq!(required.capability, ElevationCapability::PasswordRequired);

        let missing = parse_elevation_probe("UID:1000\nCAP:unavailable\n");
        assert_eq!(missing.capability, ElevationCapability::SudoUnavailable);
    }

    #[tokio::test]
    async fn blocks_l3_destructive_commands_even_with_sudo() {
        let profile_id = Uuid::new_v4();
        let transport = FakeTransport {
            profile_id,
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 0,
        };
        let artifacts = InMemoryArtifactStore::default();
        let (_tx, rx) = watch::channel(false);
        let err = exec_elevated(
            &transport,
            &artifacts,
            Uuid::new_v4(),
            Uuid::new_v4(),
            profile_id,
            "rm -rf /",
            Some(Zeroizing::new("secret-pass".into())),
            Some(10),
            rx,
        )
        .await
        .expect_err("L3 command must be blocked before elevation");
        assert!(matches!(err, AppError::InvalidOperation));
    }

    #[tokio::test]
    async fn scrubs_echoed_transient_password_from_output() {
        let profile_id = Uuid::new_v4();
        let transport = FakeTransport {
            profile_id,
            stdout: "echoed super-secret-sudo-pw ok".into(),
            stderr: "pam error near super-secret-sudo-pw".into(),
            exit_code: 0,
        };
        let artifacts = InMemoryArtifactStore::default();
        let (_tx, rx) = watch::channel(false);
        let res = exec_elevated(
            &transport,
            &artifacts,
            Uuid::new_v4(),
            Uuid::new_v4(),
            profile_id,
            "systemctl restart nginx",
            Some(Zeroizing::new("super-secret-sudo-pw".into())),
            Some(10),
            rx,
        )
        .await
        .expect("elevated exec");
        assert!(res.used_password);
        assert!(!res.stdout_preview.contains("super-secret-sudo-pw"));
        assert!(!res.stderr_preview.contains("super-secret-sudo-pw"));
        assert!(res.stdout_preview.contains("[REDACTED]"));
    }
}
