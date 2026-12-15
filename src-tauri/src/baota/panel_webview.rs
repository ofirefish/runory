use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use url::Url;
use uuid::Uuid;

use crate::domain::{AppError, AppResult};

use super::auth::{build_autofill_script, BaotaAutofillCredentials};
use super::ParsedBaotaUrl;

const BAOTA_PANEL_PREFIX: &str = "baota-panel-";
const JUMPSERVER_LUNA_PREFIX: &str = "jumpserver-luna-";

#[cfg(not(mobile))]
fn panel_webview_label(profile_id: Uuid) -> String {
    format!("{BAOTA_PANEL_PREFIX}{profile_id}")
}

#[cfg(not(mobile))]
fn jumpserver_luna_label(profile_id: Uuid) -> String {
    format!("{JUMPSERVER_LUNA_PREFIX}{profile_id}")
}

#[cfg(not(mobile))]
fn is_embedded_workspace_webview(label: &str) -> bool {
    label.starts_with(BAOTA_PANEL_PREFIX) || label.starts_with(JUMPSERVER_LUNA_PREFIX)
}

#[cfg(not(mobile))]
fn url_matches_origin(url: &Url, expected_origin: &str) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let Some(port) = url.port_or_known_default() else {
        return false;
    };
    let is_https = url.scheme() == "https";
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port_part = if (is_https && port == 443) || (!is_https && port == 80) {
        String::new()
    } else {
        format!(":{port}")
    };
    format!("{}://{host_part}{port_part}", url.scheme()) == expected_origin
}

pub fn build_jumpserver_luna_url(api_base_url: &str) -> AppResult<(Url, String)> {
    let parsed = super::parse_baota_panel_url(api_base_url)?;
    let path = parsed.login_url.path();
    let target = if path.contains("/luna") {
        parsed.login_url.clone()
    } else {
        Url::parse(&format!("{}/luna/", parsed.origin)).map_err(|_| AppError::InvalidProfile)?
    };
    Ok((target, parsed.origin))
}

#[cfg(not(mobile))]
pub fn show_panel_webview(
    app: &tauri::AppHandle,
    profile_id: Uuid,
    parsed: &ParsedBaotaUrl,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> AppResult<()> {
    use tauri::{LogicalPosition, LogicalSize, Manager, Rect, WebviewUrl};

    let safe_w = width.max(1.0);
    let safe_h = height.max(1.0);
    let target_label = panel_webview_label(profile_id);

    // Hide any other embedded workspace webviews first so only the active tab is visible.
    for (label, webview) in app.webviews() {
        if is_embedded_workspace_webview(&label) && label != target_label {
            let _ = webview.hide();
        }
    }

    if let Some(existing) = app.get_webview(&target_label) {
        let _ = existing.set_bounds(Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(safe_w, safe_h).into(),
        });
        existing.show().map_err(|_| AppError::ConnectionLost)?;
        return Ok(());
    }

    let main_window = app
        .get_window("main")
        .or_else(|| app.get_webview_window("main").map(|w| w.as_ref().window()))
        .ok_or_else(|| {
            tracing::warn!(profile_id = %profile_id, "Baota panel webview: main window not found");
            AppError::ConnectionLost
        })?;
    let builder = tauri::webview::WebviewBuilder::new(
        target_label,
        WebviewUrl::External(parsed.base_url.clone()),
    );
    main_window
        .add_child(
            builder,
            LogicalPosition::new(x, y),
            LogicalSize::new(safe_w, safe_h),
        )
        .map_err(|error| {
            tracing::warn!(profile_id = %profile_id, error = %error, "Baota panel add_child failed");
            AppError::ConnectionLost
        })?;
    tracing::info!(
        profile_id = %profile_id,
        x,
        y,
        width = safe_w,
        height = safe_h,
        "Baota embedded panel webview attached"
    );

    Ok(())
}

#[cfg(mobile)]
pub fn show_panel_webview(
    _app: &tauri::AppHandle,
    _profile_id: Uuid,
    _parsed: &ParsedBaotaUrl,
    _x: f64,
    _y: f64,
    _width: f64,
    _height: f64,
) -> AppResult<()> {
    Err(AppError::BaotaUnsupportedPlatform)
}

#[cfg(not(mobile))]
pub fn hide_panel_webviews(app: &tauri::AppHandle, profile_id: Option<Uuid>) {
    use tauri::Manager;
    match profile_id {
        Some(id) => {
            let label = panel_webview_label(id);
            if let Some(webview) = app.get_webview(&label) {
                let _ = webview.hide();
            }
        }
        None => {
            for (label, webview) in app.webviews() {
                if label.starts_with("baota-panel-") {
                    let _ = webview.hide();
                }
            }
        }
    }
}

#[cfg(mobile)]
pub fn hide_panel_webviews(_app: &tauri::AppHandle, _profile_id: Option<Uuid>) {}

#[cfg(not(mobile))]
pub fn close_panel_webview(app: &tauri::AppHandle, profile_id: Uuid) {
    use tauri::Manager;
    let label = panel_webview_label(profile_id);
    if let Some(webview) = app.get_webview(&label) {
        let _ = webview.close();
    }
}

#[cfg(mobile)]
pub fn close_panel_webview(_app: &tauri::AppHandle, _profile_id: Uuid) {}

#[cfg(not(mobile))]
#[allow(clippy::too_many_arguments)]
pub fn show_jumpserver_luna_webview(
    app: &tauri::AppHandle,
    profile_id: Uuid,
    luna_url: &Url,
    expected_origin: &str,
    autofill: Option<BaotaAutofillCredentials>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> AppResult<()> {
    use tauri::webview::PageLoadEvent;
    use tauri::{LogicalPosition, LogicalSize, Manager, Rect, WebviewUrl};

    let safe_w = width.max(1.0);
    let safe_h = height.max(1.0);
    let target_label = jumpserver_luna_label(profile_id);

    for (label, webview) in app.webviews() {
        if is_embedded_workspace_webview(&label) && label != target_label {
            let _ = webview.hide();
        }
    }

    if let Some(existing) = app.get_webview(&target_label) {
        let _ = existing.set_bounds(Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(safe_w, safe_h).into(),
        });
        existing.show().map_err(|_| AppError::ConnectionLost)?;
        return Ok(());
    }

    let main_window = app
        .get_window("main")
        .or_else(|| app.get_webview_window("main").map(|w| w.as_ref().window()))
        .ok_or_else(|| {
            tracing::warn!(profile_id = %profile_id, "JumpServer Luna webview: main window not found");
            AppError::ConnectionLost
        })?;

    let origin = expected_origin.to_owned();
    let autofill_slot = Arc::new(std::sync::Mutex::new(autofill));
    let autofill_done = Arc::new(AtomicBool::new(false));

    let builder = tauri::webview::WebviewBuilder::new(
        target_label,
        WebviewUrl::External(luna_url.clone()),
    )
    .on_page_load(move |webview, payload| {
        if !matches!(payload.event(), PageLoadEvent::Finished) {
            return;
        }
        if autofill_done.load(Ordering::Acquire) {
            return;
        }
        let current_url = payload.url();
        if !url_matches_origin(current_url, &origin) {
            return;
        }
        if !current_url.path().to_ascii_lowercase().contains("login") {
            return;
        }
        let maybe_creds = autofill_slot
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        let Some(creds) = maybe_creds else {
            return;
        };
        if let Some(script) = build_autofill_script(
            creds.username.as_deref(),
            creds.password.as_deref().map(String::as_str),
        ) {
            autofill_done.store(true, Ordering::Release);
            let _ = webview.eval(&script);
        }
    });

    main_window
        .add_child(
            builder,
            LogicalPosition::new(x, y),
            LogicalSize::new(safe_w, safe_h),
        )
        .map_err(|error| {
            tracing::warn!(profile_id = %profile_id, error = %error, "JumpServer Luna add_child failed");
            AppError::ConnectionLost
        })?;
    tracing::info!(
        profile_id = %profile_id,
        x,
        y,
        width = safe_w,
        height = safe_h,
        "JumpServer Luna embedded webview attached"
    );
    Ok(())
}

#[cfg(mobile)]
#[allow(clippy::too_many_arguments)]
pub fn show_jumpserver_luna_webview(
    _app: &tauri::AppHandle,
    _profile_id: Uuid,
    _luna_url: &Url,
    _expected_origin: &str,
    _autofill: Option<BaotaAutofillCredentials>,
    _x: f64,
    _y: f64,
    _width: f64,
    _height: f64,
) -> AppResult<()> {
    Err(AppError::BaotaUnsupportedPlatform)
}

#[cfg(not(mobile))]
pub fn hide_jumpserver_luna_webviews(app: &tauri::AppHandle, profile_id: Option<Uuid>) {
    use tauri::Manager;
    match profile_id {
        Some(id) => {
            let label = jumpserver_luna_label(id);
            if let Some(webview) = app.get_webview(&label) {
                let _ = webview.hide();
            }
        }
        None => {
            for (label, webview) in app.webviews() {
                if label.starts_with(JUMPSERVER_LUNA_PREFIX) {
                    let _ = webview.hide();
                }
            }
        }
    }
}

#[cfg(mobile)]
pub fn hide_jumpserver_luna_webviews(_app: &tauri::AppHandle, _profile_id: Option<Uuid>) {}

#[cfg(not(mobile))]
pub fn close_jumpserver_luna_webview(app: &tauri::AppHandle, profile_id: Uuid) {
    use tauri::Manager;
    let label = jumpserver_luna_label(profile_id);
    if let Some(webview) = app.get_webview(&label) {
        let _ = webview.close();
    }
}

#[cfg(mobile)]
pub fn close_jumpserver_luna_webview(_app: &tauri::AppHandle, _profile_id: Uuid) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_jumpserver_luna_url_with_and_without_luna_suffix() {
        let (url1, origin1) =
            build_jumpserver_luna_url("https://jms.example.com").expect("parse base");
        assert_eq!(url1.as_str(), "https://jms.example.com/luna/");
        assert_eq!(origin1, "https://jms.example.com");

        let (url2, origin2) =
            build_jumpserver_luna_url("http://10.0.0.5:8080/luna/").expect("parse luna");
        assert_eq!(url2.as_str(), "http://10.0.0.5:8080/luna/");
        assert_eq!(origin2, "http://10.0.0.5:8080");
    }
}
