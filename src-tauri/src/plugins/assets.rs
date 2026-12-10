//! Safe packaged plugin asset resolution (PP1.1).
//!
//! Never exposes arbitrary local filesystem paths to React.
//! Only returns mime + bytes for validated package-relative assets.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use serde::Serialize;

use crate::plugins::error::{PluginError, PluginResult};
use crate::plugins::installer::package::safe_join_existing;
use crate::plugins::manifest::logo::{
    has_valid_logo_magic_bytes, logo_mime_type, validate_logo_file, MAX_LOGO_BYTES,
};
use crate::plugins::registry::PluginRegistryService;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPluginAsset {
    pub mime_type: String,
    pub bytes: Vec<u8>,
    /// Safe data URL for frontend display. Never a filesystem path.
    pub data_url: String,
}

pub struct PluginAssetResolver {
    registry: Arc<PluginRegistryService>,
}

impl PluginAssetResolver {
    pub fn new(registry: Arc<PluginRegistryService>) -> Self {
        Self { registry }
    }

    pub fn resolve_logo(
        &self,
        plugin_id: &str,
        logo_path: &str,
    ) -> PluginResult<ResolvedPluginAsset> {
        let (record, manifest) = self.registry.require_enabled(plugin_id)?;
        if manifest.logo.as_deref() != Some(logo_path) {
            return Err(PluginError::InvalidManifest(
                "requested logo does not match manifest logo".into(),
            ));
        }
        Self::resolve_logo_from_install(Path::new(&record.install_path), logo_path)
    }

    /// Resolve a logo from an already-known install path.
    /// Callers must ensure the plugin is enabled / eligible before use.
    pub fn resolve_logo_from_install(
        install_path: &Path,
        logo_path: &str,
    ) -> PluginResult<ResolvedPluginAsset> {
        let trimmed = logo_path.trim();
        validate_logo_file(install_path, trimmed)?;
        let path = safe_join_existing(install_path, trimmed)?;
        let file = fs::File::open(&path).map_err(|_| PluginError::NotFound)?;
        let mut bytes = Vec::new();
        file.take(MAX_LOGO_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| PluginError::Storage)?;
        if bytes.len() as u64 > MAX_LOGO_BYTES || !has_valid_logo_magic_bytes(trimmed, &bytes) {
            return Err(PluginError::InvalidManifest("logo asset is invalid".into()));
        }
        let mime_type = logo_mime_type(trimmed).unwrap_or("image/png").to_owned();
        let data_url = format!(
            "data:{mime_type};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&bytes)
        );
        Ok(ResolvedPluginAsset {
            mime_type,
            bytes,
            data_url,
        })
    }
}
