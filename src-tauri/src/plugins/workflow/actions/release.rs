//! Activate a release with health check; on failure restore previous symlink target.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;

use super::util::{
    dynamic_program, parse_input, require_caps, require_session, sudo_program, validate_http_url,
    validate_remote_path, validate_service_name,
};
use super::{
    risk_requires_approval, ActionContext, ActionPlan, ActionResult, PlannedChange, WorkflowAction,
};
use crate::plugins::error::{PluginError, PluginResult};
use crate::plugins::permissions::PluginCapability;
use crate::tools::RiskLevel;

pub struct ReleaseActivateAction;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivateInput {
    current_link: String,
    release_dir: String,
    /// Previous symlink target from changeset.checkpoint (may be empty on first deploy).
    #[serde(default)]
    previous_target: String,
    service: String,
    health_url: String,
    #[serde(default)]
    migration_ran: bool,
}

#[async_trait]
impl WorkflowAction for ReleaseActivateAction {
    fn id(&self) -> &'static str {
        "release.activate"
    }

    fn required_capabilities(
        &self,
        _input: &serde_json::Value,
    ) -> PluginResult<Vec<PluginCapability>> {
        Ok(vec![
            PluginCapability::RemoteFsWrite,
            PluginCapability::SshExec,
            PluginCapability::SshExecSudo,
            PluginCapability::HostRead,
        ])
    }

    fn risk(&self, _input: &serde_json::Value) -> PluginResult<RiskLevel> {
        Ok(RiskLevel::R3)
    }

    async fn plan(
        &self,
        ctx: &ActionContext,
        input: &serde_json::Value,
    ) -> PluginResult<ActionPlan> {
        let parsed: ActivateInput = parse_input(input, self.id())?;
        validate_inputs(&parsed)?;
        require_caps(
            ctx,
            &[
                PluginCapability::RemoteFsWrite,
                PluginCapability::SshExec,
                PluginCapability::SshExecSudo,
                PluginCapability::HostRead,
            ],
        )
        .await?;
        let risk = RiskLevel::R3;
        Ok(ActionPlan {
            action_id: self.id().into(),
            risk,
            summary: format!(
                "Activate {} → {} (rollback to previous on health failure)",
                parsed.release_dir, parsed.current_link
            ),
            changes: vec![
                PlannedChange::RemoteFileWrite {
                    path: parsed.current_link.clone(),
                },
                PlannedChange::ServiceRestart {
                    service: parsed.service.clone(),
                },
            ],
            requires_approval: risk_requires_approval(risk),
        })
    }

    async fn execute(
        &self,
        ctx: &ActionContext,
        input: &serde_json::Value,
    ) -> PluginResult<ActionResult> {
        ctx.check_cancelled()?;
        let parsed: ActivateInput = parse_input(input, self.id())?;
        validate_inputs(&parsed)?;
        require_caps(
            ctx,
            &[
                PluginCapability::RemoteFsWrite,
                PluginCapability::SshExec,
                PluginCapability::SshExecSudo,
                PluginCapability::HostRead,
            ],
        )
        .await?;
        let (sessions, session_id) = require_session(ctx, self.id())?;

        switch_current(
            &sessions,
            session_id,
            &parsed.release_dir,
            &parsed.current_link,
        )
        .await?;

        let activation_outcome = async {
            reload_and_restart(&sessions, session_id, &parsed.service).await?;
            health_ok(&sessions, session_id, &parsed.health_url).await
        }
        .await;

        if matches!(activation_outcome, Ok(true)) {
            return Ok(ActionResult::outputs_only(json!({
                "activated": true,
                "rolledBack": false,
                "currentTarget": parsed.release_dir,
                "migrationWarning": parsed.migration_ran,
            }))
            .sanitize());
        }

        let failure_reason = match activation_outcome {
            Ok(false) => "health check returned non-2xx/3xx".to_owned(),
            Err(err) => err.to_string(),
            Ok(true) => unreachable!(),
        };

        // Restart or health check failed after switch — restore previous release if known.
        if !parsed.previous_target.is_empty() && parsed.previous_target != parsed.current_link {
            switch_current(
                &sessions,
                session_id,
                &parsed.previous_target,
                &parsed.current_link,
            )
            .await?;
            let rollback_restart_ok = reload_and_restart(&sessions, session_id, &parsed.service)
                .await
                .is_ok();
            let rollback_healthy = if rollback_restart_ok {
                health_ok(&sessions, session_id, &parsed.health_url)
                    .await
                    .unwrap_or(false)
            } else {
                false
            };
            let rollback_status = if rollback_restart_ok && rollback_healthy {
                "restored previous release and verified healthy"
            } else {
                "restored previous symlink, but rollback restart/health verification failed"
            };
            return Err(PluginError::RemoteExecution(format!(
                "activation failed ({failure_reason}); {rollback_status}; database migration was not reversed"
            )));
        }

        Err(PluginError::RemoteExecution(format!(
            "activation failed ({failure_reason}); no previous target to restore; database migration was not reversed"
        )))
    }
}

fn validate_inputs(parsed: &ActivateInput) -> PluginResult<()> {
    validate_remote_path(&parsed.current_link)?;
    validate_remote_path(&parsed.release_dir)?;
    if !parsed.previous_target.is_empty() {
        validate_remote_path(&parsed.previous_target)?;
    }
    validate_service_name(&parsed.service)?;
    validate_http_url(&parsed.health_url)?;
    Ok(())
}

async fn switch_current(
    sessions: &std::sync::Arc<crate::ssh::ServerSessionManager>,
    session_id: crate::domain::SessionId,
    target: &str,
    link: &str,
) -> PluginResult<()> {
    // Atomic symlink replacement: create a sibling temp symlink and rename(2) via `mv -Tf`.
    let tmp_link = format!("{link}.tmp.{}", uuid::Uuid::new_v4().simple());
    let mk_tmp = dynamic_program(
        "ln".into(),
        vec!["-s".into(), "--".into(), target.to_owned(), tmp_link.clone()],
    )?;
    let res = sessions
        .exec(session_id, mk_tmp)
        .await
        .map_err(|err| PluginError::RemoteExecution(format!("{err:?}")))?;
    if res.exit_code != 0 {
        return Err(PluginError::RemoteExecution(format!(
            "temp symlink failed with exit {}",
            res.exit_code
        )));
    }
    let swap = dynamic_program(
        "mv".into(),
        vec!["-Tf".into(), "--".into(), tmp_link.clone(), link.to_owned()],
    )?;
    let swap_res = sessions
        .exec(session_id, swap)
        .await
        .map_err(|err| PluginError::RemoteExecution(format!("{err:?}")))?;
    if swap_res.exit_code != 0 {
        // Clean up temp symlink on failure.
        if let Ok(rm) = dynamic_program("rm".into(), vec!["-f".into(), "--".into(), tmp_link]) {
            let _ = sessions.exec(session_id, rm).await;
        }
        return Err(PluginError::RemoteExecution(format!(
            "atomic symlink swap failed with exit {}",
            swap_res.exit_code
        )));
    }
    Ok(())
}

async fn reload_and_restart(
    sessions: &std::sync::Arc<crate::ssh::ServerSessionManager>,
    session_id: crate::domain::SessionId,
    service: &str,
) -> PluginResult<()> {
    for args in [
        vec!["daemon-reload".into()],
        vec!["enable".into(), "--".into(), service.to_owned()],
        vec!["restart".into(), "--".into(), service.to_owned()],
    ] {
        let command = sudo_program("systemctl", args)?;
        let result = sessions
            .exec(session_id, command)
            .await
            .map_err(|err| PluginError::RemoteExecution(format!("{err:?}")))?;
        if result.exit_code != 0 {
            return Err(PluginError::RemoteExecution(format!(
                "systemctl failed with exit {}",
                result.exit_code
            )));
        }
    }
    // Best-effort nginx reload after successful service restart.
    let nginx = sudo_program(
        "systemctl",
        vec!["reload".into(), "--".into(), "nginx".into()],
    )?;
    let _ = sessions.exec(session_id, nginx).await;
    Ok(())
}

async fn health_ok(
    sessions: &std::sync::Arc<crate::ssh::ServerSessionManager>,
    session_id: crate::domain::SessionId,
    url: &str,
) -> PluginResult<bool> {
    let command = dynamic_program(
        "curl".into(),
        vec![
            "-sf".into(),
            "-o".into(),
            "/dev/null".into(),
            "-w".into(),
            "%{http_code}".into(),
            "--".into(),
            url.to_owned(),
        ],
    )?;
    let result = sessions
        .exec(session_id, command)
        .await
        .map_err(|err| PluginError::RemoteExecution(format!("{err:?}")))?;
    let code: u16 = result.stdout.trim().parse().unwrap_or(0);
    Ok(result.exit_code == 0 && (200..400).contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activate_is_r3() {
        assert_eq!(
            ReleaseActivateAction
                .risk(&json!({
                    "currentLink": "/opt/a/current",
                    "releaseDir": "/opt/a/releases/1",
                    "service": "a",
                    "healthUrl": "http://127.0.0.1:8000/health/"
                }))
                .unwrap(),
            RiskLevel::R3
        );
    }
}
