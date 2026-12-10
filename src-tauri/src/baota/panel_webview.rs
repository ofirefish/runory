use uuid::Uuid;

use crate::domain::{AppError, AppResult};

use super::ParsedBaotaUrl;

#[cfg(not(mobile))]
fn panel_webview_label(profile_id: Uuid) -> String {
    format!("baota-panel-{profile_id}")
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

    // Hide any other embedded Baota panel webviews first so only the active tab is visible.
    for (label, webview) in app.webviews() {
        if label.starts_with("baota-panel-") && label != target_label {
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
