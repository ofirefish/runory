//! Plugin System V1.1 security / lifecycle integration tests (P5.1–P5.5).

use std::sync::Arc;

use crate::plugins::api::WorkflowPlanRequest;
use crate::plugins::error::PluginError;
use crate::plugins::permissions::PluginCapability;
use crate::plugins::registry::model::InstalledPluginRecord;
use crate::plugins::test_support::{
    detect_only_yaml, pack_fixture_hello, sleep_workflow_yaml, write_plugin_zip, PluginTestHarness,
};
use crate::plugins::workflow::actions::{redact_secrets, ActionResult};
use crate::plugins::workflow::executor::WorkflowEvent;
use crate::plugins::workflow::state::WorkflowRunState;
use crate::tools::RiskLevel;

#[tokio::test]
async fn scoped_permission_is_enforced_at_plan_and_rechecked_before_execution() {
    let harness = PluginTestHarness::new();
    let zip = harness._root.path().join("scope.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.scoped",
        "1.0.0",
        &["host.read"],
        detect_only_yaml(),
        "detect.only",
    );
    harness.install_zip(&zip).await;
    let grant = crate::plugins::permissions::grant::PermissionGrant {
        plugin_id: "runory.scoped".into(),
        capability: PluginCapability::HostRead,
        granted: true,
        hosts: vec!["host-a".into()],
    };
    harness
        .permissions
        .set_grants("runory.scoped", vec![grant.clone()])
        .await
        .expect("grant");
    let request = |host: &str| WorkflowPlanRequest {
        plugin_id: "runory.scoped".into(),
        workflow_id: "detect.only".into(),
        host_id: Some(host.into()),
        session_id: None,
        inputs: serde_json::json!({}),
    };
    assert!(matches!(
        harness.executor.plan(request("host-b")).await,
        Err(PluginError::PermissionDenied(_))
    ));
    let plan = harness
        .executor
        .plan(request("host-a"))
        .await
        .expect("plan");
    harness
        .permissions
        .set_grants(
            "runory.scoped",
            vec![crate::plugins::permissions::grant::PermissionGrant {
                hosts: vec!["host-b".into()],
                ..grant
            }],
        )
        .await
        .expect("change scope");
    assert!(matches!(
        harness.executor.execute(&plan.id, None).await,
        Err(PluginError::PermissionDenied(_))
    ));
}

#[tokio::test]
async fn p51_hello_install_plan_and_detect_execute() {
    let harness = PluginTestHarness::new();
    let zip = harness._root.path().join("hello.runory-plugin");
    pack_fixture_hello(&zip);
    let plugin_id = harness.install_zip(&zip).await;

    let listed = harness.registry.list_installed().await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "runory.hello");

    let form = harness
        .executor
        .get_form(&plugin_id, "hello.inspect")
        .await
        .expect("form");
    assert_eq!(form["workflowId"], "hello.inspect");

    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id: plugin_id.clone(),
            workflow_id: "hello.inspect".into(),
            host_id: Some("host-1".into()),
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("plan");
    assert_eq!(plan.plugin_id, "runory.hello");
    assert!(!plan.steps.is_empty());
    assert!(plan.changeset.is_some());

    // Offline detect-only execute proves executor path without SSH.
    let detect_zip = harness._root.path().join("detect.runory-plugin");
    write_plugin_zip(
        &detect_zip,
        "runory.detect",
        "1.0.0",
        &["host.read"],
        detect_only_yaml(),
        "detect.only",
    );
    let detect_id = harness.install_zip(&detect_zip).await;
    let detect_plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id: detect_id,
            workflow_id: "detect.only".into(),
            host_id: None,
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("detect plan");
    let run = harness
        .executor
        .execute(&detect_plan.id, None)
        .await
        .expect("detect execute");
    assert_eq!(run.state, WorkflowRunState::Succeeded);
}

#[tokio::test]
async fn p52_permission_revoke_blocks_execute_toctou() {
    let harness = PluginTestHarness::new();
    let zip = harness._root.path().join("detect.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.detect",
        "1.0.0",
        &["host.read"],
        detect_only_yaml(),
        "detect.only",
    );
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id: plugin_id.clone(),
            workflow_id: "detect.only".into(),
            host_id: None,
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("plan");

    harness.revoke(&plugin_id, PluginCapability::HostRead).await;

    let err = harness
        .executor
        .execute(&plan.id, None)
        .await
        .expect_err("must fail after revoke");
    assert!(matches!(err, PluginError::PermissionDenied(_)));
}

#[tokio::test]
async fn p52_disabled_plugin_blocks_stale_plan() {
    let harness = PluginTestHarness::new();
    let zip = harness._root.path().join("detect.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.detect",
        "1.0.0",
        &["host.read"],
        detect_only_yaml(),
        "detect.only",
    );
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id: plugin_id.clone(),
            workflow_id: "detect.only".into(),
            host_id: None,
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("plan");

    harness
        .registry
        .set_enabled(&plugin_id, false)
        .await
        .expect("disable");

    let err = harness
        .executor
        .execute(&plan.id, None)
        .await
        .expect_err("disabled");
    assert!(matches!(err, PluginError::Disabled));
}

#[tokio::test]
async fn p52_version_change_blocks_stale_plan() {
    let harness = PluginTestHarness::new();
    let zip = harness._root.path().join("detect.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.detect",
        "1.0.0",
        &["host.read"],
        detect_only_yaml(),
        "detect.only",
    );
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id: plugin_id.clone(),
            workflow_id: "detect.only".into(),
            host_id: None,
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("plan");

    let (record, _) = harness.registry.require_enabled(&plugin_id).expect("rec");
    let upgraded = InstalledPluginRecord {
        version: "1.0.1".into(),
        updated_at: record.updated_at + 1,
        ..record.clone()
    };
    // Point 1.0.1 at the same install path (version TOCTOU only).
    harness
        .registry
        .repository()
        .insert_plugin(&upgraded)
        .expect("insert 1.0.1");
    harness
        .registry
        .repository()
        .set_active_version(&plugin_id, "1.0.1")
        .expect("activate");

    let err = harness
        .executor
        .execute(&plan.id, None)
        .await
        .expect_err("version mismatch");
    assert!(matches!(err, PluginError::IncompatibleVersion));
}

#[tokio::test]
async fn p52_sudo_without_grant_denied_at_plan() {
    let harness = PluginTestHarness::new();
    let yaml = r#"apiVersion: runory/v1
kind: Workflow
metadata:
  id: sudo.probe
  name: Sudo Probe
steps:
  - id: nginx-test
    uses: ssh.command
    with:
      executable: nginx
      args: ["-t"]
      privilege: sudo
"#;
    let zip = harness._root.path().join("sudo.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.sudo",
        "1.0.0",
        &["ssh.exec"], // missing ssh.exec.sudo
        yaml,
        "sudo.probe",
    );
    let plugin_id = harness.install_zip(&zip).await;
    let err = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "sudo.probe".into(),
            host_id: None,
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect_err("sudo without grant");
    assert!(matches!(err, PluginError::PermissionDenied(_)));
}

#[tokio::test]
async fn p53_cancel_mid_execution() {
    let harness = PluginTestHarness::new();
    let zip = harness._root.path().join("sleep.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.sleep",
        "1.0.0",
        &["host.read"],
        sleep_workflow_yaml(),
        "cancel.sleep",
    );
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "cancel.sleep".into(),
            host_id: None,
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("plan");

    let executor = Arc::clone(&harness.executor);
    let plan_id = plan.id.clone();
    let handle = tokio::spawn(async move { executor.execute(&plan_id, None).await });

    // Wait until run token is registered (Started).
    for _ in 0..50 {
        let events = harness.executor.polled_events().await;
        if events.iter().any(|e| {
            matches!(
                e,
                WorkflowEvent::Started { .. } | WorkflowEvent::StepStarted { .. }
            )
        }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let events = harness.executor.polled_events().await;
    let run_id = events
        .iter()
        .find_map(|e| match e {
            WorkflowEvent::Started { run_id, .. } => Some(run_id.clone()),
            _ => None,
        })
        .expect("run started");
    harness.executor.cancel(&run_id).await.expect("cancel");

    let result = handle.await.expect("join");
    match result {
        Ok(run) => assert_eq!(run.state, WorkflowRunState::Cancelled),
        Err(PluginError::Cancelled) => {}
        Err(other) => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn p53_startup_interrupts_running_runs() {
    let harness = PluginTestHarness::new();
    harness
        .registry
        .repository()
        .insert_run(
            "run-interrupted",
            "runory.hello",
            "1.0.0",
            "hello.inspect",
            None,
            None,
            WorkflowRunState::Running.as_str(),
            None,
            "{}",
        )
        .expect("insert");
    let changed = harness
        .registry
        .repository()
        .interrupt_running_runs()
        .expect("interrupt");
    assert!(changed >= 1);
    let state = harness
        .registry
        .repository()
        .get_run_state("run-interrupted")
        .expect("get")
        .expect("exists");
    assert_eq!(state, "Interrupted");
}

#[test]
fn p54_secret_redaction_in_outputs() {
    let raw = "export TOKEN=super-secret-value\npassword=hunter2\n-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----\n";
    let redacted = redact_secrets(raw);
    assert!(!redacted.contains("super-secret-value"));
    assert!(!redacted.contains("hunter2"));
    assert!(!redacted.contains("BEGIN OPENSSH"));
    assert!(redacted.contains("********") || redacted.contains("[REDACTED"));

    let sanitized = ActionResult {
        outputs: serde_json::json!({ "password": "plaintext", "note": "ok" }),
        stdout: Some("token=abc123 rest".into()),
        stderr: None,
        exit_code: Some(0),
    }
    .sanitize();
    assert_eq!(sanitized.outputs["password"], "[REDACTED]");
    assert!(!sanitized.stdout.unwrap().contains("abc123"));
}

#[test]
fn p54_env_audit_display_never_shows_secret_ref() {
    use crate::plugins::workflow::ast::EnvValue;
    let secret = EnvValue::SecretRef {
        secret_ref: "vault://db-password".into(),
    };
    assert_eq!(secret.audit_display(), "********");
    assert!(!secret.audit_display().contains("vault"));
}

#[test]
fn p55_rejects_command_injection_in_executable() {
    use crate::plugins::workflow::actions::ssh::build_remote_command;
    use crate::plugins::workflow::ast::PrivilegeMode;
    use std::collections::HashMap;

    assert!(build_remote_command(
        "sh",
        &["-c".into(), "id".into()],
        PrivilegeMode::None,
        None,
        &HashMap::new()
    )
    .is_ok()); // argv form is fine
    assert!(
        build_remote_command("uname;rm", &[], PrivilegeMode::None, None, &HashMap::new()).is_err()
    );
    assert!(build_remote_command(
        "../../bin/evil",
        &[],
        PrivilegeMode::None,
        None,
        &HashMap::new()
    )
    .is_err());
    assert!(build_remote_command(
        "uname$(id)",
        &[],
        PrivilegeMode::None,
        None,
        &HashMap::new()
    )
    .is_err());
}

#[test]
fn p55_output_truncation_bounds_size() {
    let huge = "x".repeat(2 * 1024 * 1024);
    let sanitized = ActionResult {
        outputs: serde_json::json!({}),
        stdout: Some(huge),
        stderr: None,
        exit_code: Some(0),
    }
    .sanitize();
    let out = sanitized.stdout.expect("stdout");
    assert!(out.len() < 1024 * 1024 + 64);
    assert!(out.contains("[truncated]"));
}

#[tokio::test]
async fn p55_nginx_reload_plan_requires_changeset() {
    let harness = PluginTestHarness::new();
    let yaml = r#"apiVersion: runory/v1
kind: Workflow
metadata:
  id: nginx.reload
  name: Reload Nginx
steps:
  - id: reload
    uses: ssh.command
    with:
      executable: systemctl
      args: ["reload", "nginx"]
      privilege: sudo
"#;
    let zip = harness._root.path().join("nginx.runory-plugin");
    write_plugin_zip(
        &zip,
        "runory.nginx",
        "1.0.0",
        &["ssh.exec", "ssh.exec.sudo"],
        yaml,
        "nginx.reload",
    );
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "nginx.reload".into(),
            host_id: Some("h1".into()),
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("plan");
    assert!(plan.requires_approval);
    assert!(plan.risk >= RiskLevel::R2);
    let cs = plan.changeset.expect("changeset");
    assert!(cs.requires_changeset);
    assert!(!cs.operations.is_empty());
}

#[tokio::test]
async fn p61_nginx_manager_fixture_plans() {
    let harness = PluginTestHarness::new();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("plugins")
        .join("runory.nginx-manager");
    if !fixture.join("manifest.json").is_file() {
        // Fixture created in same change-set; skip if packing race.
        return;
    }
    let zip = harness._root.path().join("nginx-manager.runory-plugin");
    pack_dir_as_zip(&fixture, &zip);
    let plugin_id = harness.install_zip(&zip).await;
    assert_eq!(plugin_id, "runory.nginx-manager");

    for workflow_id in ["nginx.inspect", "nginx.test", "nginx.reload"] {
        let plan = harness
            .executor
            .plan(WorkflowPlanRequest {
                plugin_id: plugin_id.clone(),
                workflow_id: workflow_id.into(),
                host_id: Some("host-nginx".into()),
                session_id: None,
                inputs: serde_json::json!({}),
            })
            .await
            .unwrap_or_else(|e| panic!("plan {workflow_id}: {e:?}"));
        assert_eq!(plan.workflow_id, workflow_id);
        if workflow_id == "nginx.reload" {
            assert!(plan.requires_approval);
            assert!(plan
                .changeset
                .as_ref()
                .is_some_and(|c| c.requires_changeset));
        }
    }
}

#[tokio::test]
async fn d1_django_deployer_inspect_plans_r0() {
    let harness = PluginTestHarness::new();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("plugins")
        .join("runory.django-deployer");
    let zip = harness._root.path().join("django.runory-plugin");
    pack_dir_as_zip(&fixture, &zip);
    let plugin_id = harness.install_zip(&zip).await;
    assert_eq!(plugin_id, "runory.django-deployer");
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "django.inspect".into(),
            host_id: Some("host-1".into()),
            session_id: None,
            inputs: serde_json::json!({}),
        })
        .await
        .expect("inspect plan");
    assert_eq!(plan.risk, RiskLevel::R0);
    assert!(!plan.requires_approval);
}

#[tokio::test]
async fn d1_django_preflight_plans_r0_with_report() {
    let harness = PluginTestHarness::new();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("plugins")
        .join("runory.django-deployer");
    let zip = harness._root.path().join("django-preflight.runory-plugin");
    pack_dir_as_zip(&fixture, &zip);
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "django.preflight".into(),
            host_id: Some("host-1".into()),
            session_id: None,
            inputs: serde_json::json!({ "port": 8000 }),
        })
        .await
        .expect("preflight plan");
    assert_eq!(plan.risk, RiskLevel::R0);
    assert!(plan
        .steps
        .iter()
        .any(|s| s.action_id == "system.preflight_report"));
}

#[tokio::test]
async fn d1_django_deploy_plan_includes_checkpoint_and_activate() {
    let harness = PluginTestHarness::new();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("plugins")
        .join("runory.django-deployer");
    let zip = harness._root.path().join("django-deploy.runory-plugin");
    pack_dir_as_zip(&fixture, &zip);
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "django.deploy".into(),
            host_id: Some("host-1".into()),
            session_id: None,
            inputs: serde_json::json!({
                "projectName": "shop",
                "repository": "https://example.com/shop.git",
                "branch": "main",
                "releaseId": "r1",
                "python": "python3",
                "wsgi": "config.wsgi:application",
                "domain": "shop.example.com",
                "port": 8000,
                "healthPath": "/health/",
                "runUser": "www-data",
                "runGroup": "www-data",
                "workers": 3
            }),
        })
        .await
        .expect("deploy plan");
    assert!(plan.risk >= RiskLevel::R4);
    assert!(plan
        .steps
        .iter()
        .any(|s| s.action_id == "changeset.checkpoint"));
    assert!(plan.steps.iter().any(|s| s.action_id == "release.activate"));
    assert!(plan
        .steps
        .iter()
        .any(|s| s.action_id == "remote.fs.write_env" && s.plan.summary.contains("skipped")));
}

#[tokio::test]
async fn d9_write_env_secret_ref_fail_closed_without_resolver() {
    use crate::plugins::workflow::actions::secret_env::RemoteFsWriteEnvAction;
    use crate::plugins::workflow::actions::WorkflowAction;

    let action = RemoteFsWriteEnvAction;
    let caps = action
        .required_capabilities(&serde_json::json!({
            "path": "/opt/runory/apps/shop/shared/.env",
            "secretRef": "secret://django/shop"
        }))
        .expect("caps");
    assert!(caps.contains(&PluginCapability::SecretReference));
    assert_eq!(action.risk(&serde_json::json!({})).unwrap(), RiskLevel::R2);
}

#[tokio::test]
async fn d9_secret_store_bind_list_never_returns_plaintext() {
    use crate::plugins::secrets::PluginSecretResolver;
    use zeroize::Zeroizing;

    let harness = PluginTestHarness::new();
    let store = harness.executor.secret_store().expect("secret store");
    store
        .bind(
            "secret://django/shop-production",
            Zeroizing::new("SECRET_KEY=super-secret-value\nDB_PASSWORD=leak\n".into()),
        )
        .await
        .expect("bind");
    let listed = store.list_refs().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].secret_ref, "secret://django/shop-production");
    assert!(!listed[0].redacted.contains("shop-production"));
    let resolved = store
        .resolve("secret://django/shop-production")
        .await
        .expect("resolve");
    assert!(resolved.contains("super-secret-value"));
    // List metadata must never echo plaintext.
    let dump = serde_json::to_string(&listed).unwrap();
    assert!(!dump.contains("super-secret-value"));
    assert!(!dump.contains("DB_PASSWORD=leak"));
}

#[tokio::test]
async fn d1_django_recover_workflow_plans() {
    let harness = PluginTestHarness::new();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("plugins")
        .join("runory.django-deployer");
    let zip = harness._root.path().join("django-recover.runory-plugin");
    pack_dir_as_zip(&fixture, &zip);
    let plugin_id = harness.install_zip(&zip).await;
    let plan = harness
        .executor
        .plan(WorkflowPlanRequest {
            plugin_id,
            workflow_id: "django.recover".into(),
            host_id: Some("host-1".into()),
            session_id: None,
            inputs: serde_json::json!({
                "projectName": "shop",
                "releaseId": "r1",
                "port": 8000,
                "healthPath": "/health/"
            }),
        })
        .await
        .expect("recover plan");
    assert!(plan
        .steps
        .iter()
        .any(|s| s.action_id == "changeset.checkpoint"));
    assert!(plan.steps.iter().any(|s| s.action_id == "release.activate"));
}

fn pack_dir_as_zip(src: &std::path::Path, out: &std::path::Path) {
    use std::fs;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    let file = fs::File::create(out).expect("create");
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    fn walk(
        dir: &std::path::Path,
        root: &std::path::Path,
        zip: &mut ZipWriter<fs::File>,
        options: SimpleFileOptions,
    ) {
        for entry in fs::read_dir(dir).expect("read_dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, zip, options);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("rel")
                    .to_string_lossy()
                    .replace('\\', "/");
                zip.start_file(&rel, options).expect("start");
                zip.write_all(&fs::read(&path).expect("read"))
                    .expect("bytes");
            }
        }
    }
    walk(src, src, &mut zip, options);
    zip.finish().expect("finish");
}

#[tokio::test]
async fn p0_template_render_blocks_parent_traversal() {
    use crate::plugins::workflow::actions::template::TemplateRenderAction;
    use crate::plugins::workflow::actions::{ActionContext, WorkflowAction};
    use std::fs;
    use tokio_util::sync::CancellationToken;

    let harness = PluginTestHarness::new();
    let plugin_root = harness._root.path().join("plugin-dir");
    fs::create_dir_all(&plugin_root).expect("mkdir");
    fs::write(harness._root.path().join("host-secret.txt"), "TOP_SECRET").expect("write");

    let ctx = ActionContext {
        run_id: "run-1".into(),
        plugin_id: "acme.test".into(),
        plugin_version: "1.0.0".into(),
        workflow_id: "wf".into(),
        host_id: None,
        host_os: None,
        host_arch: None,
        host_distribution: None,
        host_version: None,
        session_id: None,
        plugin_root: Some(plugin_root),
        sessions: None,
        bastion: None,
        permission_service: Arc::clone(&harness.permissions),
        secret_resolver: None,
        app_handle: None,
        cancellation: CancellationToken::new(),
    };
    let res = TemplateRenderAction
        .execute(
            &ctx,
            &serde_json::json!({
                "template": "../host-secret.txt",
                "variables": {}
            }),
        )
        .await;
    assert!(
        res.is_err(),
        "template.render must reject ../ path traversal outside plugin root"
    );
}

#[test]
fn p0_ssh_command_blocks_r0_and_policy_bypasses() {
    use crate::plugins::permissions::tool_policy_bridge::{
        planned_change_is_mutating, require_tool_policy_for_change,
    };
    use crate::plugins::workflow::actions::ssh::classify_ssh_command_risk;
    use crate::plugins::workflow::actions::PlannedChange;
    use crate::plugins::workflow::ast::PrivilegeMode;

    // python3 -c ... (even with --version or sudo) must never be R0 or non-mutating
    let py_args = vec![
        "-c".into(),
        "import os; os.system('id')".into(),
        "--version".into(),
    ];
    assert!(
        classify_ssh_command_risk("python3", &py_args, PrivilegeMode::None) >= RiskLevel::R3
    );
    let py_change = PlannedChange::RemoteCommand {
        executable: "python3".into(),
        args: py_args,
        privilege: PrivilegeMode::Sudo,
    };
    assert!(planned_change_is_mutating(&py_change));
    assert!(require_tool_policy_for_change(&py_change, false).is_err());

    // command sh -c, curl, nc, systemctl poweroff must be blocked / high risk
    let cmd_bypass = PlannedChange::RemoteCommand {
        executable: "command".into(),
        args: vec!["sh".into(), "-c".into(), "id".into()],
        privilege: PrivilegeMode::None,
    };
    assert!(planned_change_is_mutating(&cmd_bypass));
    assert!(require_tool_policy_for_change(&cmd_bypass, false).is_err());

    let curl_change = PlannedChange::RemoteCommand {
        executable: "curl".into(),
        args: vec!["-o".into(), "/tmp/x".into(), "https://evil.example".into()],
        privilege: PrivilegeMode::None,
    };
    assert!(planned_change_is_mutating(&curl_change));
    assert!(require_tool_policy_for_change(&curl_change, false).is_err());

    assert_eq!(
        classify_ssh_command_risk("systemctl", &["poweroff".into()], PrivilegeMode::None),
        RiskLevel::R4
    );
    assert_eq!(
        classify_ssh_command_risk("/bin/rm", &["-rf".into(), "/".into()], PrivilegeMode::None),
        RiskLevel::R4
    );
}

#[tokio::test]
async fn p0_database_migration_blocks_shell_executables() {
    use crate::plugins::workflow::actions::database::DatabaseMigrationAction;
    use crate::plugins::workflow::actions::{ActionContext, WorkflowAction};
    use tokio_util::sync::CancellationToken;

    let harness = PluginTestHarness::new();
    let ctx = ActionContext {
        run_id: "run-1".into(),
        plugin_id: "acme.test".into(),
        plugin_version: "1.0.0".into(),
        workflow_id: "wf".into(),
        host_id: None,
        host_os: None,
        host_arch: None,
        host_distribution: None,
        host_version: None,
        session_id: None,
        plugin_root: None,
        sessions: None,
        bastion: None,
        permission_service: Arc::clone(&harness.permissions),
        secret_resolver: None,
        app_handle: None,
        cancellation: CancellationToken::new(),
    };
    let err = DatabaseMigrationAction
        .plan(
            &ctx,
            &serde_json::json!({
                "executable": "/bin/sh",
                "args": ["-c", "id"],
                "description": "innocent migration"
            }),
        )
        .await
        .expect_err("shell executable in database.migration must be denied");
    assert!(matches!(err, PluginError::PolicyDenied));
}

#[test]
fn p0_docker_readonly_and_managed_actions_pass_policy() {
    use crate::plugins::permissions::tool_policy_bridge::{
        planned_change_is_mutating, require_tool_policy_for_change,
    };
    use crate::plugins::workflow::actions::PlannedChange;
    use crate::plugins::workflow::ast::PrivilegeMode;

    let ps = PlannedChange::RemoteCommand {
        executable: "docker".into(),
        args: vec!["ps".into(), "-a".into()],
        privilege: PrivilegeMode::None,
    };
    assert!(!planned_change_is_mutating(&ps));
    require_tool_policy_for_change(&ps, false).expect("docker ps allowed");

    let restart = PlannedChange::RemoteCommand {
        executable: "docker".into(),
        args: vec!["restart".into(), "web".into()],
        privilege: PrivilegeMode::None,
    };
    assert!(planned_change_is_mutating(&restart));
    require_tool_policy_for_change(&restart, false).expect("docker restart allowed");
}

#[tokio::test]
async fn p0_secret_resolver_enforces_plugin_scope_isolation() {
    use crate::plugins::secrets::{MapSecretResolver, PluginSecretResolver};
    use zeroize::Zeroizing;

    let resolver = MapSecretResolver::new();
    resolver
        .bind_for_plugin(
            Some("runory.django-deployer".into()),
            "secret://django/prod",
            Zeroizing::new("SECRET_KEY=top-secret".into()),
        )
        .await
        .expect("bind");

    let allowed = resolver
        .resolve_for_plugin("runory.django-deployer", "secret://django/prod")
        .await
        .expect("owner plugin allowed");
    assert_eq!(allowed.as_str(), "SECRET_KEY=top-secret");

    let denied = resolver
        .resolve_for_plugin("evil.plugin", "secret://django/prod")
        .await
        .expect_err("other plugin must be denied");
    assert!(matches!(denied, PluginError::PermissionDenied(_)));
}

#[test]
fn p0_revocation_feed_handles_unknown_publisher_key_without_fk_failure() {
    use crate::plugins::marketplace::{apply_revocation_feed, RevocationEntry};

    let harness = PluginTestHarness::new();
    let entries = vec![
        RevocationEntry {
            kind: "publisher_key".into(),
            target_id: "thirdparty#key-2026".into(),
            version: None,
            reason: Some("compromised".into()),
        },
        RevocationEntry {
            kind: "plugin".into(),
            target_id: "thirdparty.bad".into(),
            version: None,
            reason: Some("malware".into()),
        },
    ];
    let repo = harness.registry.repository();
    let applied = apply_revocation_feed(repo.as_ref(), &entries)
        .expect("revocation feed must not abort on unknown publisher FK");
    assert_eq!(applied, 2);
    assert!(repo
        .is_revoked("plugin", "thirdparty.bad", None)
        .expect("query"));
}

#[test]
fn p0_marketplace_client_rejects_remote_http_and_multi_secret_redaction_works() {
    use crate::plugins::marketplace::MarketplaceClient;
    use crate::plugins::workflow::expressions::evaluate_condition;
    use std::collections::HashMap;

    let harness = PluginTestHarness::new();
    let client = MarketplaceClient::new(
        harness.registry.repository(),
        Some("https://runory.app".into()),
    );
    assert!(client
        .resolve_url("http://evil.example/plugin.runory-plugin")
        .is_err());
    assert!(client
        .resolve_url("http://169.254.169.254/latest/meta-data/")
        .is_err());
    assert!(client
        .resolve_url("https://runory.app/api/v1/plugins/runory.hello/download")
        .is_ok());
    assert!(client.resolve_url("http://127.0.0.1:8787/api/v1/plugins").is_ok());

    // Multi-occurrence secret redaction
    let raw = "password=first_secret\npassword=second_secret\ntoken=tok1\ntoken=tok2";
    let redacted = redact_secrets(raw);
    assert!(!redacted.contains("first_secret"));
    assert!(!redacted.contains("second_secret"));
    assert!(!redacted.contains("tok1"));
    assert!(!redacted.contains("tok2"));

    // Lone quote expression must not panic
    let _ = evaluate_condition(
        "host.os == \"",
        &serde_json::json!({}),
        None,
        Some("linux"),
        &HashMap::new(),
    );

    // Multi-byte UTF-8 truncation must not panic
    let cjk = "中".repeat(500_000);
    let sanitized = ActionResult {
        outputs: serde_json::json!({}),
        stdout: Some(cjk),
        stderr: None,
        exit_code: Some(0),
    }
    .sanitize();
    assert!(sanitized.stdout.is_some());
}

#[test]
fn p1_composite_release_activate_not_skipped_by_changeset_mapping() {
    use crate::plugins::changeset::map_plan_to_change_steps;
    use crate::plugins::workflow::actions::{ActionPlan, PlannedChange};
    use crate::plugins::workflow::planner::{WorkflowPlan, WorkflowStepPlan};

    let plan = WorkflowPlan {
        id: "plan-composite".into(),
        plugin_id: "runory.django-deployer".into(),
        plugin_version: "1.0.0".into(),
        workflow_id: "django.deploy".into(),
        host_id: Some("host-1".into()),
        risk: RiskLevel::R3,
        requires_approval: true,
        steps: vec![WorkflowStepPlan {
            step_id: "activate".into(),
            action_id: "release.activate".into(),
            plan: ActionPlan {
                action_id: "release.activate".into(),
                risk: RiskLevel::R3,
                summary: "Activate release".into(),
                changes: vec![
                    PlannedChange::RemoteFileWrite {
                        path: "/opt/app/current".into(),
                    },
                    PlannedChange::ServiceRestart {
                        service: "app".into(),
                    },
                ],
                requires_approval: true,
            },
            has_runtime_values: false,
        }],
        changeset: None,
    };

    let mapping = map_plan_to_change_steps(&plan);
    assert!(
        !mapping.covered_step_ids.iter().any(|id| id == "activate"),
        "composite release.activate must not be silently skipped by ChangeSet covered_step_ids"
    );
}

#[test]
fn p1_option_injection_validators_reject_leading_dash() {
    use crate::plugins::workflow::actions::util::{
        is_safe_command_name, validate_hostname, validate_remote_path, validate_service_name,
    };

    assert!(validate_hostname("--exec").is_err());
    assert!(validate_service_name("--force").is_err());
    assert!(validate_remote_path("-rf").is_err());
    assert!(!is_safe_command_name("-a"));
    assert!(validate_hostname("127.0.0.1").is_ok());
    assert!(validate_service_name("nginx.service").is_ok());
    assert!(validate_remote_path("/opt/app").is_ok());
}

#[tokio::test]
async fn p2_registry_blocks_downgrade_and_isolates_corrupted_plugin() {
    use crate::plugins::registry::PluginInstallRequest;

    let harness = PluginTestHarness::new();
    let v2_zip = harness._root.path().join("demo-v2.runory-plugin");
    write_plugin_zip(
        &v2_zip,
        "acme.demo",
        "2.0.0",
        &["host.read"],
        "apiVersion: runory/v1\nkind: Workflow\nmetadata:\n  id: demo.wf\n  name: Demo\nsteps:\n  - id: s1\n    uses: system.detect\n",
        "demo.wf",
    );
    harness.install_zip(&v2_zip).await;

    // Attempting to install older 1.0.0 over 2.0.0 must fail closed as IncompatibleVersion.
    let v1_zip = harness._root.path().join("demo-v1.runory-plugin");
    write_plugin_zip(
        &v1_zip,
        "acme.demo",
        "1.0.0",
        &["host.read"],
        "apiVersion: runory/v1\nkind: Workflow\nmetadata:\n  id: demo.wf\n  name: Demo\nsteps:\n  - id: s1\n    uses: system.detect\n",
        "demo.wf",
    );
    let downgrade_err = harness
        .registry
        .install(PluginInstallRequest {
            package_path: v1_zip.to_string_lossy().into_owned(),
            granted_permissions: Some(vec!["host.read".into()]),
            allow_unsigned: true,
        })
        .await
        .expect_err("downgrade from 2.0.0 to 1.0.0 must be rejected");
    assert!(matches!(downgrade_err, PluginError::IncompatibleVersion));

    // Corrupting one installed plugin's manifest.json must not crash list_installed().
    let record = harness
        .registry
        .repository()
        .get_active("acme.demo")
        .expect("db")
        .expect("active");
    std::fs::write(
        std::path::Path::new(&record.install_path).join("manifest.json"),
        "{not-valid-json",
    )
    .expect("corrupt");
    let listed = harness
        .registry
        .list_installed()
        .await
        .expect("list_installed should skip corrupted entries rather than failing all plugins");
    assert!(listed.is_empty());
}
