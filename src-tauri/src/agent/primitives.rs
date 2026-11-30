//! Universal execution primitives for Agent V3 (`exec.run`, `fs.read`,
//! `fs.patch`, `fs.write`).
//!
//! All remote I/O passes through `SessionTransport` (Direct / JumpHost / Bastion),
//! applies semantic field-level secret redaction, offloads large outputs into the
//! ephemeral `ArtifactStore`, and enforces SHA-256 preconditions + Unified Diff +
//! truthful snapshot rollback for file mutations.

use std::time::{Duration, Instant};

use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

use super::artifact::{artifact_reference, store_large_output, ArtifactReference, ArtifactStore};
use super::audit::now_epoch_ms;
use super::redaction::redact_text;
use super::transport::SessionTransport;
use crate::domain::{AppError, AppResult, SessionId};
use crate::ssh::RemoteCommand;

const INLINE_OUTPUT_LIMIT_BYTES: usize = 8 * 1024;
const DEFAULT_EXEC_TIMEOUT_SECS: u64 = 60;
const MAX_EXEC_TIMEOUT_SECS: u64 = 300;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecRunResult {
    pub exit_code: u32,
    pub stdout_preview: String,
    pub stderr_preview: String,
    pub duration_ms: u64,
    pub artifact: Option<ArtifactReference>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsReadResult {
    pub resolved_path: String,
    pub sha256: String,
    pub total_lines: usize,
    pub total_bytes: usize,
    pub content_preview: String,
    pub artifact: Option<ArtifactReference>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsMutationResult {
    pub resolved_path: String,
    pub before_sha256: String,
    pub after_sha256: String,
    pub unified_diff: String,
    /// Original content captured right before mutation for truthful rollback.
    /// Kept ephemeral in-memory only; never persisted to audit logs.
    #[serde(skip_serializing)]
    pub rollback_snapshot: String,
}

/// Computes lowercase hex SHA-256 digest using `ring`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let d = digest(&SHA256, bytes);
    let mut out = String::with_capacity(d.as_ref().len() * 2);
    for b in d.as_ref() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Executes a non-interactive command via an isolated SSH `ExecChannel`.
pub(crate) async fn exec_run(
    transport: &dyn SessionTransport,
    artifacts: &dyn ArtifactStore,
    run_id: Uuid,
    session_id: SessionId,
    expected_target_id: Uuid,
    command: &str,
    timeout_secs: Option<u64>,
    cancellation: watch::Receiver<bool>,
) -> AppResult<ExecRunResult> {
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let timeout = Duration::from_secs(
        timeout_secs
            .unwrap_or(DEFAULT_EXEC_TIMEOUT_SECS)
            .clamp(1, MAX_EXEC_TIMEOUT_SECS),
    );
    let remote_cmd = RemoteCommand::freeform(command.to_owned())?.with_timeout(timeout);
    let started = Instant::now();
    let result = transport
        .exec_cancellable(session_id, remote_cmd, cancellation)
        .await?;
    let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

    let (stdout, _) = redact_text(&result.stdout);
    let (stderr, _) = redact_text(&result.stderr);

    let combined_len = stdout.len() + stderr.len();
    let artifact = if combined_len > INLINE_OUTPUT_LIMIT_BYTES {
        let full = if stderr.is_empty() {
            stdout.clone()
        } else {
            format!("--- STDOUT ---\n{stdout}\n--- STDERR ---\n{stderr}")
        };
        store_large_output(
            artifacts,
            run_id,
            Uuid::new_v4(),
            "exec.run",
            "Large command output offloaded to ephemeral artifact",
            &full,
            now_epoch_ms(),
        )
        .ok()
        .map(|stored| artifact_reference(&stored))
    } else {
        None
    };

    Ok(ExecRunResult {
        exit_code: result.exit_code,
        stdout_preview: truncate_utf8(&stdout, INLINE_OUTPUT_LIMIT_BYTES),
        stderr_preview: truncate_utf8(&stderr, INLINE_OUTPUT_LIMIT_BYTES / 2),
        duration_ms,
        artifact,
    })
}

/// Reads a remote UTF-8 file via SFTP, returning content hash, bounded preview,
/// and optional ephemeral `ArtifactReference` for large files.
pub(crate) async fn fs_read(
    transport: &dyn SessionTransport,
    artifacts: &dyn ArtifactStore,
    run_id: Uuid,
    session_id: SessionId,
    expected_target_id: Uuid,
    path: &str,
) -> AppResult<FsReadResult> {
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let sftp = transport.sftp(session_id).await?;
    let (resolved_path, raw) = sftp.read_text(path).await?;
    let sha256 = sha256_hex(raw.as_bytes());
    let total_lines = raw.lines().count();
    let total_bytes = raw.len();
    let (redacted, _) = redact_text(&raw);

    let artifact = if redacted.len() > INLINE_OUTPUT_LIMIT_BYTES {
        store_large_output(
            artifacts,
            run_id,
            Uuid::new_v4(),
            "fs.read",
            &format!("File content for {resolved_path}"),
            &redacted,
            now_epoch_ms(),
        )
        .ok()
        .map(|stored| artifact_reference(&stored))
    } else {
        None
    };

    Ok(FsReadResult {
        resolved_path,
        sha256,
        total_lines,
        total_bytes,
        content_preview: truncate_utf8(&redacted, INLINE_OUTPUT_LIMIT_BYTES),
        artifact,
    })
}

/// Applies an exact single-occurrence patch with SHA-256 precondition check,
/// Unified Diff generation, and read-back verification.
pub(crate) async fn fs_patch(
    transport: &dyn SessionTransport,
    session_id: SessionId,
    expected_target_id: Uuid,
    path: &str,
    expected_sha256: Option<&str>,
    old_text: &str,
    new_text: &str,
) -> AppResult<FsMutationResult> {
    if old_text.is_empty() {
        return Err(AppError::InvalidOperation);
    }
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let sftp = transport.sftp(session_id).await?;
    let (resolved_path, current) = sftp.read_text(path).await?;
    let before_sha256 = sha256_hex(current.as_bytes());
    if let Some(expected) = expected_sha256 {
        if expected != before_sha256 {
            return Err(AppError::InvalidOperation);
        }
    }
    let match_count = current.matches(old_text).count();
    if match_count != 1 {
        return Err(AppError::InvalidOperation);
    }
    let updated = current.replacen(old_text, new_text, 1);
    let unified_diff = build_unified_diff(&resolved_path, &current, &updated);

    sftp.write_text(&resolved_path, &updated).await?;
    let (_, readback) = sftp.read_text(&resolved_path).await?;
    let after_sha256 = sha256_hex(readback.as_bytes());
    if readback != updated {
        return Err(AppError::SftpOperationFailed);
    }

    Ok(FsMutationResult {
        resolved_path,
        before_sha256,
        after_sha256,
        unified_diff: redact_text(&unified_diff).0,
        rollback_snapshot: current,
    })
}

/// Writes full file contents with optional SHA-256 precondition check, Unified
/// Diff generation, and snapshot capture for rollback.
pub(crate) async fn fs_write(
    transport: &dyn SessionTransport,
    session_id: SessionId,
    expected_target_id: Uuid,
    path: &str,
    expected_sha256: Option<&str>,
    new_content: &str,
) -> AppResult<FsMutationResult> {
    if transport.profile_id(session_id).await? != expected_target_id {
        return Err(AppError::AgentFleetTargetMismatch);
    }
    let sftp = transport.sftp(session_id).await?;
    let (resolved_path, current) = match sftp.read_text(path).await {
        Ok(pair) => pair,
        Err(AppError::SftpNotFound) if expected_sha256.is_none() => {
            (path.to_owned(), String::new())
        }
        Err(err) => return Err(err),
    };
    let before_sha256 = sha256_hex(current.as_bytes());
    if let Some(expected) = expected_sha256 {
        if expected != before_sha256 {
            return Err(AppError::InvalidOperation);
        }
    }
    let unified_diff = build_unified_diff(&resolved_path, &current, new_content);
    let (written_path, _) = sftp.write_text(&resolved_path, new_content).await?;
    let (_, readback) = sftp.read_text(&written_path).await?;
    let after_sha256 = sha256_hex(readback.as_bytes());
    if readback != new_content {
        return Err(AppError::SftpOperationFailed);
    }

    Ok(FsMutationResult {
        resolved_path: written_path,
        before_sha256,
        after_sha256,
        unified_diff: redact_text(&unified_diff).0,
        rollback_snapshot: current,
    })
}

/// Builds a compact Unified Diff showing changed lines with 2 lines of context.
pub(crate) fn build_unified_diff(path: &str, before: &str, after: &str) -> String {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_end = old_lines.len() - suffix;
    let new_end = new_lines.len() - suffix;
    if prefix == old_end && prefix == new_end {
        return String::new();
    }

    let ctx_start = prefix.saturating_sub(2);
    let old_ctx_end = (old_end + 2).min(old_lines.len());
    let new_ctx_end = (new_end + 2).min(new_lines.len());

    let mut diff = format!(
        "--- a/{path}\n+++ b/{path}\n@@ -{},{} +{},{} @@\n",
        ctx_start + 1,
        old_ctx_end - ctx_start,
        ctx_start + 1,
        new_ctx_end - ctx_start,
    );
    for line in &old_lines[ctx_start..prefix] {
        diff.push(' ');
        diff.push_str(line);
        diff.push('\n');
    }
    for line in &old_lines[prefix..old_end] {
        diff.push('-');
        diff.push_str(line);
        diff.push('\n');
    }
    for line in &new_lines[prefix..new_end] {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    for line in &old_lines[old_end..old_ctx_end] {
        diff.push(' ');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...[truncated]", &value[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_accurate_unified_diff() {
        let before = "listen 80;\nproxy_pass http://127.0.0.1:8080;\nserver_name example.com;\n";
        let after = "listen 80;\nproxy_pass http://127.0.0.1:8000;\nserver_name example.com;\n";
        let diff = build_unified_diff("/etc/nginx/conf.d/app.conf", before, after);
        assert!(diff.contains("--- a//etc/nginx/conf.d/app.conf"));
        assert!(diff.contains("-proxy_pass http://127.0.0.1:8080;"));
        assert!(diff.contains("+proxy_pass http://127.0.0.1:8000;"));
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
