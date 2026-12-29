use serde::Deserialize;
use tauri::{ipc::Channel, AppHandle, State};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::baota::{
    build_jumpserver_luna_url, close_jumpserver_luna_webview, close_panel_webview,
    hide_jumpserver_luna_webviews, hide_panel_webviews, parse_baota_panel_url,
    probe_tls_certificate, show_jumpserver_luna_webview, show_panel_webview, BaotaAuthManager,
    BaotaAutofillCredentials, BaotaSessionManager, BaotaTlsStatus, CancelBaotaAuthRequest,
    ConnectBaotaRequest, PrepareBaotaRequest, PrepareBaotaResponse, TrustBaotaTlsRequest,
};
use crate::cloud::{CloudPolicyAction, CloudPolicyService};
use crate::credentials::CredentialService;
use crate::domain::{
    AppError, AppResult, ConnectResponse, ConnectionRoute, CredentialInput, CredentialKind,
    TerminalEvent,
};
use crate::profiles::ProfileService;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveBaotaPanelPasswordRequest {
    pub profile_id: Uuid,
    /// When `Some` and non-empty, persist in CredentialVault; when `None` or empty, forget stored password.
    pub password: Option<String>,
}

#[tauri::command]
pub async fn prepare_baota_connection(
    app: AppHandle,
    request: PrepareBaotaRequest,
    profiles: State<'_, ProfileService>,
    credentials: State<'_, CredentialService>,
    policies: State<'_, CloudPolicyService>,
    baota_auth: State<'_, BaotaAuthManager>,
) -> AppResult<PrepareBaotaResponse> {
    policies
        .authorize(request.profile_id, CloudPolicyAction::Connect)
        .await?;
    let profile = profiles.get(request.profile_id).await?;
    let ConnectionRoute::BaotaPanel {
        panel_url,
        panel_username,
        tls_fingerprint,
    } = profile.connection_route
    else {
        return Err(AppError::InvalidProfile);
    };

    let parsed = parse_baota_panel_url(&panel_url)?;
    let effective_pin = baota_auth
        .effective_tls_pin(request.profile_id, tls_fingerprint.as_deref())
        .await;

    let active_pin = if parsed.is_https {
        match probe_tls_certificate(&parsed.host, parsed.port, effective_pin.as_deref()).await? {
            BaotaTlsStatus::Trusted => None,
            BaotaTlsStatus::Pinned { fingerprint } => Some(fingerprint),
            BaotaTlsStatus::Untrusted { fingerprint } => {
                return Ok(PrepareBaotaResponse::UntrustedTls { fingerprint });
            }
            BaotaTlsStatus::Changed {
                expected_fingerprint,
                actual_fingerprint,
            } => {
                return Ok(PrepareBaotaResponse::ChangedTls {
                    expected_fingerprint,
                    actual_fingerprint,
                });
            }
        }
    } else {
        None
    };

    let saved_password = credentials
        .resolve_for_profile(
            request.profile_id,
            CredentialKind::BaotaPanelPassword,
            CredentialInput::Stored,
            true,
        )
        .await
        .ok()
        .map(|resolved| resolved.secret);

    let autofill = if panel_username
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
        || saved_password.is_some()
    {
        Some(BaotaAutofillCredentials {
            username: panel_username,
            password: saved_password,
        })
    } else {
        None
    };

    baota_auth
        .ensure_authenticated(
            &app,
            request.profile_id,
            &profile.name,
            &parsed,
            active_pin.as_deref(),
            autofill,
        )
        .await?;

    Ok(PrepareBaotaResponse::Ready)
}

#[tauri::command]
pub async fn trust_baota_tls_certificate(
    request: TrustBaotaTlsRequest,
    profiles: State<'_, ProfileService>,
    baota_auth: State<'_, BaotaAuthManager>,
) -> AppResult<()> {
    let fp = request.fingerprint.trim();
    if fp.is_empty() || !fp.starts_with("SHA256:") || fp.len() > 128 {
        return Err(AppError::InvalidProfile);
    }
    if request.remember {
        profiles
            .remember_baota_tls_fingerprint(request.profile_id, fp.to_owned())
            .await?;
    } else {
        baota_auth
            .set_session_tls_pin(request.profile_id, fp.to_owned())
            .await;
    }
    Ok(())
}

#[tauri::command]
pub async fn connect_baota_profile(
    request: ConnectBaotaRequest,
    on_event: Channel<TerminalEvent>,
    profiles: State<'_, ProfileService>,
    policies: State<'_, CloudPolicyService>,
    baota_auth: State<'_, BaotaAuthManager>,
    baota_sessions: State<'_, BaotaSessionManager>,
) -> AppResult<ConnectResponse> {
    policies
        .authorize(request.profile_id, CloudPolicyAction::Connect)
        .await?;
    let profile = profiles.get(request.profile_id).await?;
    let ConnectionRoute::BaotaPanel {
        panel_url,
        tls_fingerprint,
        ..
    } = profile.connection_route
    else {
        return Err(AppError::InvalidProfile);
    };

    let parsed = parse_baota_panel_url(&panel_url)?;
    let effective_pin = baota_auth
        .effective_tls_pin(request.profile_id, tls_fingerprint.as_deref())
        .await;
    let auth = baota_auth
        .get_cached(request.profile_id)
        .await
        .ok_or(AppError::BaotaAuthExpired)?;

    tracing::info!(profile_id = %request.profile_id, "connecting Baota WebSSH terminal");
    let session_id = match baota_sessions
        .connect(
            request.profile_id,
            &parsed,
            &auth,
            effective_pin.as_deref(),
            request.cols,
            request.rows,
            on_event,
        )
        .await
    {
        Ok(id) => id,
        Err(error) => {
            if matches!(error, AppError::BaotaAuthExpired | AppError::ConnectionLost) {
                baota_auth.invalidate_cached(request.profile_id).await;
            }
            return Err(error);
        }
    };

    if let Err(error) = profiles.mark_connected(request.profile_id, None).await {
        tracing::warn!(
            profile_id = %request.profile_id,
            error_code = error.code(),
            "failed to update last connected time for Baota profile"
        );
    }

    Ok(ConnectResponse {
        session_id,
        credential_saved: false,
    })
}

#[tauri::command]
pub async fn cancel_baota_auth(
    app: AppHandle,
    request: CancelBaotaAuthRequest,
    baota_auth: State<'_, BaotaAuthManager>,
) -> AppResult<()> {
    baota_auth.cancel_login(&app, request.profile_id).await;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowBaotaPanelWebviewRequest {
    pub profile_id: Uuid,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HideBaotaPanelWebviewRequest {
    pub profile_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseBaotaPanelWebviewRequest {
    pub profile_id: Uuid,
}

#[tauri::command]
pub async fn save_baota_panel_password(
    request: SaveBaotaPanelPasswordRequest,
    credentials: State<'_, CredentialService>,
) -> AppResult<()> {
    match request.password.filter(|value| !value.is_empty()) {
        Some(secret) => {
            credentials
                .remember(
                    request.profile_id,
                    CredentialKind::BaotaPanelPassword,
                    Zeroizing::new(secret),
                )
                .await
        }
        None => {
            credentials
                .forget(request.profile_id, CredentialKind::BaotaPanelPassword)
                .await
        }
    }
}

#[tauri::command]
pub async fn baota_panel_webview_show(
    app: AppHandle,
    request: ShowBaotaPanelWebviewRequest,
    profiles: State<'_, ProfileService>,
    policies: State<'_, CloudPolicyService>,
) -> AppResult<()> {
    policies
        .authorize(request.profile_id, CloudPolicyAction::Connect)
        .await?;
    let profile = profiles.get(request.profile_id).await?;
    let ConnectionRoute::BaotaPanel { panel_url, .. } = profile.connection_route else {
        return Err(AppError::InvalidProfile);
    };
    let parsed = parse_baota_panel_url(&panel_url)?;
    show_panel_webview(
        &app,
        request.profile_id,
        &parsed,
        request.x,
        request.y,
        request.width,
        request.height,
    )
}

#[tauri::command]
pub async fn baota_panel_webview_hide(
    app: AppHandle,
    request: HideBaotaPanelWebviewRequest,
) -> AppResult<()> {
    hide_panel_webviews(&app, request.profile_id);
    Ok(())
}

#[tauri::command]
pub async fn baota_panel_webview_close(
    app: AppHandle,
    request: CloseBaotaPanelWebviewRequest,
) -> AppResult<()> {
    close_panel_webview(&app, request.profile_id);
    Ok(())
}

#[tauri::command]
pub async fn save_jumpserver_web_password(
    request: SaveBaotaPanelPasswordRequest,
    credentials: State<'_, CredentialService>,
) -> AppResult<()> {
    match request.password.filter(|value| !value.is_empty()) {
        Some(secret) => {
            credentials
                .remember(
                    request.profile_id,
                    CredentialKind::JumpServerWebPassword,
                    Zeroizing::new(secret),
                )
                .await
        }
        None => {
            credentials
                .forget(request.profile_id, CredentialKind::JumpServerWebPassword)
                .await
        }
    }
}

#[tauri::command]
pub async fn jumpserver_luna_webview_show(
    app: AppHandle,
    request: ShowBaotaPanelWebviewRequest,
    profiles: State<'_, ProfileService>,
    credentials: State<'_, CredentialService>,
    policies: State<'_, CloudPolicyService>,
) -> AppResult<()> {
    policies
        .authorize(request.profile_id, CloudPolicyAction::Connect)
        .await?;
    let profile = profiles.get(request.profile_id).await?;
    let ConnectionRoute::Bastion {
        provider,
        api_base_url,
        web_luna,
        web_username,
        ..
    } = profile.connection_route
    else {
        return Err(AppError::InvalidProfile);
    };
    if provider != "jumpserver" || !web_luna {
        return Err(AppError::InvalidProfile);
    }
    let base_url = api_base_url.as_deref().ok_or(AppError::InvalidProfile)?;
    let (luna_url, expected_origin) = build_jumpserver_luna_url(base_url)?;

    let saved_password = credentials
        .resolve_for_profile(
            request.profile_id,
            CredentialKind::JumpServerWebPassword,
            CredentialInput::Stored,
            true,
        )
        .await
        .ok()
        .map(|resolved| resolved.secret);

    let autofill = if web_username
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
        || saved_password.is_some()
    {
        Some(BaotaAutofillCredentials {
            username: web_username,
            password: saved_password,
        })
    } else {
        None
    };

    show_jumpserver_luna_webview(
        &app,
        request.profile_id,
        &luna_url,
        &expected_origin,
        autofill,
        request.x,
        request.y,
        request.width,
        request.height,
    )?;

    if let Err(error) = profiles.mark_connected(request.profile_id, None).await {
        tracing::warn!(
            profile_id = %request.profile_id,
            error_code = error.code(),
            "failed to update last connected time for JumpServer Luna profile"
        );
    }

    Ok(())
}

#[tauri::command]
pub async fn jumpserver_luna_webview_hide(
    app: AppHandle,
    request: HideBaotaPanelWebviewRequest,
) -> AppResult<()> {
    hide_jumpserver_luna_webviews(&app, request.profile_id);
    Ok(())
}

#[tauri::command]
pub async fn jumpserver_luna_webview_close(
    app: AppHandle,
    request: CloseBaotaPanelWebviewRequest,
) -> AppResult<()> {
    close_jumpserver_luna_webview(&app, request.profile_id);
    Ok(())
}
