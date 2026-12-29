// Agent Runtime V2 domain contracts (AR2-A). Public library API with no
// production caller yet; the legacy Agent paths run unchanged until AR2-B+.
pub mod agent;
// The legacy typed Agent/ChangeSet runtime remains available to Incident and
// Operations workflows while Runtime V2 replaces its former UI entry points.
#[allow(dead_code)]
mod agentic;
#[cfg(not(mobile))]
mod app_update;
mod baota;
mod cloud;
mod commands;
// BastionProvider Phase A/B: route resolution, providers, flow + terminal bridge.
// Public surface is wired incrementally; keep the framework compiled without dead-code noise.
#[allow(dead_code)]
mod connection;
mod credentials;
mod dashboard;
mod deployment;
mod domain;
mod groups;
// External helper process framework (tsh / boundary); callers land with provider wiring.
#[allow(dead_code)]
mod helper;
mod import;
mod known_hosts;
// MCP stays behind the typed gateway and is currently consumed only by the
// retained legacy Agent runtime; keep the guarded implementation compiled.
#[allow(dead_code)]
mod mcp;
mod operations;
// Plugin System V1: manifest/registry/permissions plus workflow action runtime.
/// Developer CLI / SDK surface (`runory-plugin` binary).
pub mod plugin_sdk;
#[allow(dead_code)]
mod plugins;
mod policy;
mod profiles;
mod settings;
// Skills remain policy-bound data for the typed Agent runtime while the V2
// conversation path is integrated incrementally.
#[allow(dead_code)]
mod skills;
mod ssh;
mod storage;
// Native tools intentionally have no runtime/UI caller until a later Agent Runtime phase.
#[allow(dead_code)]
mod tools;
mod transfers;
mod tunnels;

use ssh::{JumpConnectionManager, ServerSessionManager};
use std::path::Path;
use std::sync::Arc;
use tauri::{DragDropEvent, Manager, WindowEvent};
#[cfg(any(target_os = "linux", windows))]
use tauri_plugin_deep_link::DeepLinkExt;
use tokio::sync::Mutex;

use crate::plugins::permissions::service::PermissionService;
use crate::plugins::registry::{PluginRegistryRepository, PluginRegistryService};
use crate::plugins::workflow::WorkflowExecutor;
use agent::AgentRuntimeV2Service;
use agentic::{
    AgentRuntimeService, ChangeSetService, FleetExecutionService, IncidentService, ModelGateway,
    ObservationCache,
};
#[cfg(not(mobile))]
use app_update::AppUpdateService;
#[cfg(not(mobile))]
use cloud::NativeCloudSyncKeyStore;
#[cfg(mobile)]
use cloud::UnavailableCloudSyncKeyStore;
use cloud::{
    CloudAuthSessionStore, CloudPolicyService, CloudSyncKeyStore, CloudSyncService,
    CloudSyncStateRepository,
};
use deployment::{DeploymentAppsRepository, DeploymentHistoryRepository, DeploymentService};
use groups::{GroupRepository, GroupService};
use known_hosts::{KnownHostRepository, KnownHostService};
use mcp::{McpConfigRepository, McpGateway, ServerMcpService};
use operations::DockerRegistriesRepository;
use policy::AgentPolicyService;
use profiles::{ProfileRepository, ProfileService};
use settings::{SettingsRepository, SettingsService};
use skills::SkillRegistry;
use storage::{CatalogDatabase, JsonRepository};
use tools::{NativeToolExecutionService, ToolAuditRepository};
use transfers::{LocalFileGrantService, UploadDirectoryHistoryService};

use credentials::{CredentialService, CredentialVault, PlatformKeyStore};
#[cfg(not(mobile))]
use credentials::{NativePlatformKeyStore, StrongholdCredentialVault};
#[cfg(mobile)]
use credentials::{PortableCredentialVault, UnavailablePlatformKeyStore};

fn credential_service(data_directory: &Path) -> CredentialService {
    #[cfg(not(mobile))]
    let vault: Arc<dyn CredentialVault> = Arc::new(StrongholdCredentialVault::new(
        data_directory.join("credentials.hold"),
        data_directory.join("credentials.salt"),
    ));
    #[cfg(mobile)]
    let vault: Arc<dyn CredentialVault> = Arc::new(PortableCredentialVault::new(
        data_directory.join("credentials.mobile.vault"),
    ));

    #[cfg(not(mobile))]
    let platform_key_store: Arc<dyn PlatformKeyStore> = Arc::new(NativePlatformKeyStore::new());
    #[cfg(mobile)]
    let platform_key_store: Arc<dyn PlatformKeyStore> = Arc::new(UnavailablePlatformKeyStore);

    CredentialService::with_platform_key_store(vault, platform_key_store)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        // Default: surface bastion/SSH diagnostics in `pnpm tauri dev` without requiring RUST_LOG.
        tracing_subscriber::EnvFilter::new("runory_lib=info,runory=info,warn")
    });
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .init();
    let mut builder = tauri::Builder::default();
    #[cfg(not(mobile))]
    {
        // Desktop deep links launch a second process; forward them to the existing window.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
        }));
        // Empty plugins.updater.pubkey panics packaged apps at PluginInitialization.
        // Only register the plugin when a release pubkey was baked in at compile time.
        let updater_pubkey = option_env!("RUNORY_UPDATER_PUBKEY")
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if updater_pubkey.is_some() {
            builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
        } else {
            tracing::warn!(
                "desktop updater plugin skipped: RUNORY_UPDATER_PUBKEY was not set at compile time"
            );
        }
        builder = builder.manage(AppUpdateService::default());
    }
    builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(ServerSessionManager::default())
        .manage(JumpConnectionManager::default())
        .manage(baota::BaotaAuthManager::default())
        .manage(baota::BaotaSessionManager::default())
        .manage({
            use connection::{default_bastion_registry, BastionFlowService};
            BastionFlowService::new(std::sync::Arc::new(default_bastion_registry()))
        })
        .manage(connection::BastionSessionBridge::new())
        .manage(CloudAuthSessionStore)
        // The assistant panel is LLM-backed: the provider talks to the
        // configured model through ModelGateway and only classifies its
        // output. Registration happens in `setup` once the gateway exists.
        .manage(LocalFileGrantService::default())
        .on_window_event(|window, event| match event {
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
                let paths = paths.clone();
                window
                    .state::<LocalFileGrantService>()
                    .stage_upload_drop(paths);
            }
            WindowEvent::Destroyed if window.label() == "main" => {
                let app_handle = window.app_handle().clone();
                for (label, child) in app_handle.webview_windows() {
                    if label.starts_with("baota-login-") {
                        let _ = child.close();
                    }
                }
                for (label, child) in app_handle.webviews() {
                    if label.starts_with("baota-panel-") || label.starts_with("jumpserver-luna-") {
                        let _ = child.close();
                    }
                }
                let auth = window.state::<baota::BaotaAuthManager>().inner().clone();
                let sessions = window.state::<baota::BaotaSessionManager>().inner().clone();
                let server_mcp = window.state::<ServerMcpService>().inner().clone();
                tauri::async_runtime::spawn(async move {
                    auth.clear_all().await;
                    sessions.disconnect_all().await;
                    server_mcp.shutdown().await;
                });
            }
            _ => {}
        })
        .setup(|app| {
            #[cfg(any(target_os = "linux", windows))]
            {
                if let Err(error) = app.deep_link().register_all() {
                    tracing::warn!(error = %error, "desktop deep-link registration failed");
                }
            }
            #[cfg(mobile)]
            app.handle().plugin(tauri_plugin_biometric::init())?;
            let data_directory = app.path().app_data_dir()?;
            app.manage(tunnels::TunnelService::at_path(
                data_directory.join("ssh-tunnels.json"),
            ));
            let credentials = credential_service(&data_directory);
            if let Err(error) = tauri::async_runtime::block_on(credentials.auto_unlock()) {
                tracing::warn!(
                    error_code = error.code(),
                    "credential Vault automatic unlock was unavailable"
                );
            }
            let write_lock = Arc::new(Mutex::new(()));
            let settings = SettingsService::new(
                SettingsRepository::new(JsonRepository::new(data_directory.join("settings.json"))),
                Arc::clone(&write_lock),
            );
            let models = Arc::new(
                ModelGateway::at_path(data_directory.join("agent-model.json"))?
                    .with_credentials(credentials.clone())
                    .with_cloud_auth_sessions(CloudAuthSessionStore)
                    .with_settings(settings.clone()),
            );
            match tauri::async_runtime::block_on(models.migrate_legacy_configuration()) {
                Ok(true) => tracing::info!("legacy model credentials migrated to the Vault"),
                Ok(false) => {}
                Err(domain::AppError::VaultLocked) => tracing::warn!(
                    error_code = domain::AppError::VaultLocked.code(),
                    "legacy model credential migration is waiting for Vault unlock"
                ),
                Err(error) => return Err(error.into()),
            }
            tauri::async_runtime::block_on(models.load())?;
            app.manage(models);
            let agent_policy = AgentPolicyService::at_path(
                data_directory.join("agent-policy.json"),
                data_directory.join("agent-policy-audit.json"),
            );
            tauri::async_runtime::block_on(agent_policy.load())?;
            // Rust-only Policy → Risk → Approval → Audit → Registry service; no generic IPC.
            app.manage(
                NativeToolExecutionService::approved_repair_with_agent_policy(
                    ToolAuditRepository::new(JsonRepository::new(
                        data_directory.join("tool-audit.json"),
                    )),
                    agent_policy.clone(),
                ),
            );
            app.manage(AgentRuntimeService::default());
            app.manage(AgentRuntimeV2Service::open(&data_directory)?);
            let agent_audit = agent::audit::AgentAuditService::at_path(
                data_directory.join("agent-v3-audit.json"),
            );
            app.manage(agent_audit.clone());
            app.manage(agent::remediation_plan::RemediationPlanService::default());
            app.manage(ObservationCache::default());
            let agent_policy_for_plugins = agent_policy.clone();
            let agent_policy_for_server_mcp = agent_policy.clone();
            app.manage(agent_policy);
            let incidents = IncidentService::at_path(data_directory.join("agentic-incidents.json"));
            tauri::async_runtime::block_on(incidents.load())?;
            app.manage(incidents);
            let change_sets =
                ChangeSetService::at_path(data_directory.join("agentic-change-sets.json"));
            tauri::async_runtime::block_on(change_sets.load())?;
            app.manage(change_sets.clone());
            let fleet_runs =
                FleetExecutionService::at_path(data_directory.join("agentic-fleet-runs.json"));
            tauri::async_runtime::block_on(fleet_runs.load())?;
            app.manage(fleet_runs);
            app.manage(SkillRegistry::at_path(data_directory.join("skills"))?);
            let plugin_repository = Arc::new(
                PluginRegistryRepository::open(data_directory.join("plugins.db")).map_err(
                    |error| -> Box<dyn std::error::Error> {
                        Box::new(std::io::Error::other(error.to_string()))
                    },
                )?,
            );
            let plugin_permissions =
                Arc::new(PermissionService::new(Arc::clone(&plugin_repository)));
            let plugin_registry = Arc::new(PluginRegistryService::new(
                data_directory.join("plugins"),
                Arc::clone(&plugin_repository),
                Arc::clone(&plugin_permissions),
                env!("CARGO_PKG_VERSION"),
            ));
            plugin_registry
                .startup_recovery()
                .map_err(|error| -> Box<dyn std::error::Error> {
                    Box::new(std::io::Error::other(error.to_string()))
                })?;
            let sessions = app.state::<ServerSessionManager>().inner().clone();
            let bastion = app
                .state::<connection::BastionSessionBridge>()
                .inner()
                .clone();
            let sessions_for_server_mcp = sessions.clone();
            let bastion_for_server_mcp = bastion.clone();
            app.manage(Arc::new(
                WorkflowExecutor::with_services(
                    Arc::clone(&plugin_registry),
                    Arc::new(sessions),
                    Some(change_sets),
                    Some(agent_policy_for_plugins),
                )
                .with_bastion(Arc::new(bastion)),
            ));
            app.manage(plugin_registry);
            let mcp_gateway = McpGateway::new(
                McpConfigRepository::new(JsonRepository::new(
                    data_directory.join("mcp-config.json"),
                )),
                JsonRepository::new(data_directory.join("mcp-audit.json")),
            );
            tauri::async_runtime::block_on(mcp_gateway.load())?;
            app.manage(mcp_gateway);
            // SSH metadata is intentionally separate from the credential Vault and Agent runtime.
            // No legacy JSON import occurs: a new catalog starts with an empty `runory.db`.
            let catalog_database = CatalogDatabase::open(data_directory.join("runory.db"))?;
            let group_repository = GroupRepository::new(catalog_database.clone());
            let profile_repository = ProfileRepository::new(catalog_database.clone());
            let known_host_repository = KnownHostRepository::new(catalog_database);
            app.manage(GroupService::new(
                group_repository.clone(),
                profile_repository.clone(),
                Arc::clone(&write_lock),
            ));
            #[cfg(not(mobile))]
            let cloud_key_store: Arc<dyn CloudSyncKeyStore> =
                Arc::new(NativeCloudSyncKeyStore::new());
            #[cfg(mobile)]
            let cloud_key_store: Arc<dyn CloudSyncKeyStore> =
                Arc::new(UnavailableCloudSyncKeyStore);
            let deployment_apps = DeploymentAppsRepository::open(
                data_directory.join("deployment.db"),
                data_directory.join("deployment-apps.json"),
            )?;
            app.manage(CloudSyncService::with_key_store(
                profile_repository.clone(),
                group_repository.clone(),
                deployment_apps.clone(),
                Arc::clone(&write_lock),
                CloudSyncStateRepository::at_path(data_directory.join("cloud-sync-state.json")),
                cloud_key_store,
            ));
            let cloud_policy =
                CloudPolicyService::at_path(data_directory.join("cloud-policy-bindings.json"))?;
            tauri::async_runtime::block_on(cloud_policy.load())?;
            let cloud_policy_for_server_mcp = cloud_policy.clone();
            app.manage(cloud_policy);
            app.manage(settings);
            let profile_service = ProfileService::new(
                profile_repository,
                group_repository,
                write_lock,
            );
            let profile_service_for_server_mcp = profile_service.clone();
            app.manage(profile_service);
            app.manage(KnownHostService::new(
                known_host_repository,
                Arc::new(Mutex::new(())),
            ));
            let baota_auth_for_server_mcp = app.state::<baota::BaotaAuthManager>().inner().clone();
            let baota_sessions_for_server_mcp = app.state::<baota::BaotaSessionManager>().inner().clone();
            let server_mcp = ServerMcpService::new(
                data_directory.join("server-mcp.json"),
                credentials.clone(),
                profile_service_for_server_mcp,
                sessions_for_server_mcp,
                bastion_for_server_mcp,
                baota_auth_for_server_mcp,
                baota_sessions_for_server_mcp,
                agent_policy_for_server_mcp,
                cloud_policy_for_server_mcp,
                agent_audit,
            );
            tauri::async_runtime::block_on(server_mcp.load_and_start())?;
            app.manage(server_mcp);
            app.manage(credentials);
            app.manage(UploadDirectoryHistoryService::at_path(
                data_directory.join("upload-directory-history.json"),
            ));
            app.manage(DeploymentService::new(DeploymentHistoryRepository::new(
                JsonRepository::new(data_directory.join("deployment-history.json")),
            )));
            app.manage(deployment_apps);
            app.manage(DockerRegistriesRepository::new(JsonRepository::new(
                data_directory.join("docker-registries.json"),
            )));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(not(mobile))]
            commands::app_update::app_update_status,
            #[cfg(not(mobile))]
            commands::app_update::app_update_check,
            #[cfg(not(mobile))]
            commands::app_update::app_update_download,
            #[cfg(not(mobile))]
            commands::app_update::app_update_install,
            commands::tunnels::tunnel_list,
            commands::tunnels::tunnel_session_impact,
            commands::tunnels::tunnel_save,
            commands::tunnels::tunnel_delete,
            commands::tunnels::tunnel_start,
            commands::tunnels::tunnel_connect_start,
            commands::tunnels::tunnel_stop,
            commands::tunnels::tunnel_check,
            commands::agentic::agent_model_get,
            commands::agentic::agent_model_profiles,
            commands::agentic::agent_model_profile_save,
            commands::agentic::agent_model_profile_activate,
            commands::agentic::agent_model_profile_remove,
            commands::agentic::agent_model_configure,
            commands::agentic::agent_model_clear_api_key,
            commands::agentic::agent_model_test,
            commands::agentic::agent_model_oauth_start,
            commands::agentic::agent_model_oauth_cancel,
            commands::agentic::agent_model_disconnect,
            commands::agentic::agent_incident_run,
            commands::agentic::agent_incident_get,
            commands::agentic::agent_incident_list,
            commands::agentic::agent_incident_attach_changeset,
            commands::agentic::agent_incident_refresh,
            commands::agentic::agent_incident_handoff,
            commands::agentic::agent_incident_close,
            commands::agentic::agent_incident_export,
            commands::agent_v2::agent_v2_run_start,
            commands::agent_v2::agent_v2_run_subscribe,
            commands::agent_v2::agent_v2_run_approve,
            commands::agent_v2::agent_v2_run_reject,
            commands::agent_v2::agent_v2_run_reply,
            commands::agent_v2::agent_v2_run_retry,
            commands::agent_v2::agent_v2_run_cancel,
            commands::agent_v2::agent_v2_run_pause,
            commands::agent_v2::agent_v2_run_resume,
            commands::agent_v2::agent_v2_list_resumable_runs,
            commands::agent_v2::agent_v2_history_list,
            commands::agent_v2::agent_v2_history_get,
            commands::agent_v2::agent_v2_bind_resumable_run,
            commands::agent_v2::agent_v3_session_purge,
            commands::agent_v2::agent_v3_audit_list,
            commands::agent_v2::agent_v3_audit_clear,
            commands::agent_v2::agent_v3_elevation_probe,
            commands::agent_v2::agent_v3_remediation_plan_get,
            commands::agent_v2::agent_v3_remediation_plan_list,
            commands::agent_v2::agent_v3_remediation_plan_toggle_step,
            commands::agent_v2::agent_v3_remediation_plan_approve,
            commands::agent_v2::agent_v3_remediation_plan_reject,
            commands::agent_v2::agent_v3_remediation_plan_rollback,
            commands::agent_v2::agent_v3_fleet_pending_approvals,
            commands::agent_v2::agent_v2_fleet_validate_targets,
            commands::agent_v2::agent_v2_fleet_plan_draft,
            commands::agent_v2::agent_v2_fleet_prompt_draft,
            commands::agent_v2::agent_v2_fleet_plan_get,
            commands::agent_v2::agent_v2_fleet_investigation_get,
            commands::agent_v2::agent_v2_fleet_changeset_draft,
            commands::agent_v2::agent_v2_fleet_changeset_latest,
            commands::agent_v2::agent_v2_fleet_changeset_approve,
            commands::agent_v2::agent_v2_fleet_changeset_execute,
            commands::agent_v2::agent_v2_fleet_changeset_rollback,
            commands::agent_v2::agent_v2_fleet_plan_list,
            commands::agent_v2::agent_v2_fleet_plan_request_approval,
            commands::agent_v2::agent_v2_fleet_plan_approve,
            commands::agent_v2::agent_v2_fleet_plan_reject,
            commands::agent_v2::agent_v2_fleet_events_after,
            commands::agent_v2::agent_v2_fleet_plan_start,
            commands::agent_v2::agent_v2_fleet_plan_pause,
            commands::agent_v2::agent_v2_fleet_plan_continue,
            commands::agent_v2::agent_v2_fleet_plan_cancel,
            commands::agentic::agent_policy_effective,
            commands::agentic::agent_skills_list,
            commands::agentic::agent_skills_refresh,
            commands::agentic::agent_skill_set_enabled,
            commands::agentic::agent_mcp_configure,
            commands::agentic::agent_mcp_list,
            commands::agentic::agent_mcp_set_tool_enabled,
            commands::agentic::agent_mcp_set_enabled,
            commands::agentic::agent_mcp_remove,
            commands::server_mcp::server_mcp_list,
            commands::server_mcp::server_mcp_status,
            commands::server_mcp::server_mcp_configure,
            commands::server_mcp::server_mcp_rotate_token,
            commands::server_mcp::server_mcp_reveal_token,
            commands::server_mcp::server_mcp_update_port,
            commands::cloud_avatar::cloud_avatar_cache_get,
            commands::cloud_avatar::cloud_avatar_cache_store,
            commands::cloud_avatar::cloud_avatar_cache_remove,
            commands::catalog::group_list,
            commands::catalog::group_create,
            commands::catalog::group_update,
            commands::catalog::group_delete,
            commands::catalog::group_reorder,
            commands::catalog::profile_list,
            commands::catalog::profile_create,
            commands::catalog::profile_update,
            commands::catalog::profile_delete,
            commands::catalog::profile_reorder,
            commands::import::catalog_import_preview,
            commands::import::catalog_import_apply,
            commands::cloud::cloud_sync_export,
            commands::cloud::cloud_sync_preview,
            commands::cloud::cloud_sync_key_status,
            commands::cloud::cloud_sync_forget_key,
            commands::cloud::cloud_sync_rotate_recovery_passphrase,
            commands::cloud::cloud_sync_apply,
            commands::cloud::cloud_sync_discard,
            commands::cloud_auth::cloud_auth_session_load,
            commands::cloud_auth::cloud_auth_session_save,
            commands::cloud_auth::cloud_auth_session_clear,
            commands::cloud_policy::cloud_policy_bind,
            commands::cloud_policy::cloud_policy_refresh,
            commands::cloud_policy::cloud_policy_lock,
            commands::cloud_policy::cloud_policy_unbind,
            commands::cloud_policy::cloud_policy_status,
            commands::known_hosts::known_host_prepare,
            commands::known_hosts::known_host_trust,
            commands::known_hosts::known_host_cancel,
            commands::known_hosts::known_host_list,
            commands::known_hosts::known_host_remove,
            commands::credentials::vault_unlock,
            commands::credentials::vault_initialize,
            commands::credentials::vault_unlock_with_platform,
            commands::credentials::vault_lock,
            commands::credentials::credential_status,
            commands::credentials::credential_forget,
            commands::credentials::private_key_import,
            commands::credentials::private_key_forget,
            commands::ssh::ssh_connect,
            commands::ssh::ssh_reconnect,
            commands::ssh::ssh_test,
            commands::ssh::ssh_jump_prepare,
            commands::ssh::ssh_jump_cancel,
            commands::ssh::ssh_write,
            commands::ssh::ssh_resize,
            commands::ssh::ssh_disconnect,
            commands::bastion::bastion_prepare_host,
            commands::bastion::bastion_start,
            commands::bastion::bastion_continue_auth,
            commands::bastion::bastion_open_external_browser,
            commands::bastion::bastion_list_assets,
            commands::bastion::bastion_select_asset,
            commands::bastion::bastion_list_accounts,
            commands::bastion::bastion_select_account,
            commands::bastion::bastion_connect_flow,
            commands::bastion::bastion_cancel_flow,
            commands::sftp::sftp_open,
            commands::sftp::list_directory,
            commands::sftp::stat,
            commands::sftp::sftp_preview_image,
            commands::sftp::sftp_preview_text,
            commands::sftp::change_directory,
            commands::sftp::refresh,
            commands::sftp::create_directory,
            commands::sftp::rename,
            commands::sftp::delete,
            commands::sftp::sftp_select_upload_files,
            commands::sftp::sftp_list_upload_directories,
            commands::sftp::sftp_accept_latest_upload_drop,
            commands::sftp::sftp_select_download_target,
            commands::sftp::sftp_start_upload,
            commands::sftp::sftp_start_download,
            commands::sftp::sftp_transfer_list,
            commands::sftp::sftp_transfer_subscribe,
            commands::sftp::sftp_transfer_cancel,
            commands::sftp::sftp_transfer_retry,
            commands::dashboard::dashboard_overview,
            commands::dashboard::dashboard_processes,
            commands::dashboard::dashboard_service_health,
            commands::operations::docker_list,
            commands::operations::docker_action,
            commands::operations::docker_images_list,
            commands::operations::docker_images_search,
            commands::operations::docker_image_action,
            commands::operations::docker_networks_list,
            commands::operations::docker_network_action,
            commands::operations::docker_volumes_list,
            commands::operations::docker_volume_action,
            commands::operations::docker_settings_get,
            commands::operations::docker_settings_apply,
            commands::operations::docker_registries_list,
            commands::operations::docker_registries_upsert,
            commands::operations::docker_registries_delete,
            commands::operations::pm2_list,
            commands::operations::pm2_action,
            commands::operations::nginx_action,
            commands::operations::logs_read,
            commands::settings::settings_get,
            commands::settings::settings_update,
            commands::plugins::plugin_list_installed,
            commands::plugins::plugin_inspect_package,
            commands::plugins::plugin_install,
            commands::plugins::plugin_set_enabled,
            commands::plugins::plugin_uninstall,
            commands::plugins::plugin_host_menus,
            commands::plugins::plugin_workspace_entries,
            commands::plugins::plugin_workflow_get_form,
            commands::plugins::plugin_workflow_plan,
            commands::plugins::plugin_workflow_execute,
            commands::plugins::plugin_workflow_cancel,
            commands::plugins::plugin_secret_bind,
            commands::plugins::plugin_secret_unbind,
            commands::plugins::plugin_secret_list,
            commands::plugins::plugin_marketplace_list,
            commands::plugins::plugin_marketplace_sync_revocations,
            commands::plugins::plugin_marketplace_prepare_install,
            commands::plugins::plugin_discard_install_review,
            commands::plugins::plugin_agent_tools,
            commands::plugins::plugin_activate_version,
            commands::plugins::plugin_check_update,
            commands::deployment::deployment_git_setup,
            commands::deployment::deployment_run,
            commands::deployment::deployment_environment_write,
            commands::deployment::deployment_ssl_inspect,
            commands::deployment::deployment_ssl_issue,
            commands::deployment::deployment_backup,
            commands::deployment::deployment_cron_list,
            commands::deployment::deployment_cron_add,
            commands::deployment::deployment_cron_remove,
            commands::deployment::deployment_history,
            commands::deployment::deployment_apps_list,
            commands::deployment::deployment_apps_upsert,
            commands::deployment::deployment_apps_delete,
            commands::deployment::deployment_python_provision,
            commands::deployment::deployment_python_status,
            commands::deployment::deployment_python_control,
            commands::deployment::deployment_list_system_users,
            commands::deployment::deployment_list_python_runtimes,
            commands::deployment::deployment_python_prepare_env,
            commands::deployment::deployment_php_provision,
            commands::deployment::deployment_php_control,
            commands::deployment::deployment_list_php_runtimes,
            commands::deployment::deployment_java_provision,
            commands::deployment::deployment_java_control,
            commands::deployment::deployment_list_java_runtimes,
            commands::deployment::deployment_java_install_jdk,
            commands::deployment::deployment_java_set_default_jdk,
            commands::deployment::deployment_node_provision,
            commands::deployment::deployment_node_control,
            commands::deployment::deployment_list_node_runtimes,
            commands::deployment::deployment_go_provision,
            commands::deployment::deployment_go_control,
            commands::deployment::deployment_list_go_runtimes,
            commands::deployment::deployment_html_provision,
            commands::deployment::deployment_proxy_provision,
            commands::baota::prepare_baota_connection,
            commands::baota::trust_baota_tls_certificate,
            commands::baota::connect_baota_profile,
            commands::baota::cancel_baota_auth,
            commands::baota::save_baota_panel_password,
            commands::baota::baota_panel_webview_show,
            commands::baota::baota_panel_webview_hide,
            commands::baota::baota_panel_webview_close,
            commands::baota::save_jumpserver_web_password,
            commands::baota::jumpserver_luna_webview_show,
            commands::baota::jumpserver_luna_webview_hide,
            commands::baota::jumpserver_luna_webview_close
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|error| eprintln!("failed to run Runory: {error}"));
}
