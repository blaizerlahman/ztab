use serde_json::json;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const NATIVE_HOST_NAME: &str = "com.ztab.host";

/// Normalizes either a bare 32-character extension ID or a `chrome-extension://<id>/` origin.
pub fn normalize_extension_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("chrome-extension://")
        .unwrap_or(trimmed)
        .trim_end_matches('/');

    let is_valid = stripped.len() == 32
        && stripped
            .bytes()
            .all(|b| matches!(b, b'a'..=b'p'));

    if !is_valid {
        return Err(format!(
            "Invalid Chrome extension ID '{raw}'. Expected 32 characters in a-p (copy from chrome://extensions)."
        ));
    }

    Ok(stripped.to_string())
}

/// Builds the Chrome Native Messaging manifest JSON payload.
pub fn build_manifest(exe_path: &Path, extension_id: &str) -> serde_json::Value {
    json!({
        "name": NATIVE_HOST_NAME,
        "description": "ztab Chrome Native Messaging Host",
        "path": exe_path.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [
            format!("chrome-extension://{extension_id}/")
        ]
    })
}

/// Installs the Native Messaging host manifest for Chromium-based browsers on the current OS.
pub fn install_manifest(extension_id_raw: &str, custom_exe: Option<&Path>) -> io::Result<Vec<PathBuf>> {
    let extension_id = normalize_extension_id(extension_id_raw)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

    let exe_path = match custom_exe {
        Some(p) => p.to_path_buf(),
        None => std::env::current_exe()?.canonicalize()?,
    };

    let manifest = build_manifest(&exe_path, &extension_id);
    let serialized = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let mut written = Vec::new();

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        for dir in unix_manifest_dirs() {
            // Only install into browsers whose parent profile dir exists,
            // except Google Chrome which we always create if missing.
            let is_primary_chrome = dir
                .to_string_lossy()
                .contains("Google/Chrome/NativeMessagingHosts")
                || dir
                    .to_string_lossy()
                    .contains("google-chrome/NativeMessagingHosts");

            let parent_exists = dir.parent().is_some_and(|p| p.exists());
            if !is_primary_chrome && !parent_exists {
                continue;
            }

            fs::create_dir_all(&dir)?;
            let target = dir.join(format!("{NATIVE_HOST_NAME}.json"));
            fs::write(&target, &serialized)?;
            written.push(target);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let data_dir = dirs::data_local_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA not found"))?
            .join("ztab");
        fs::create_dir_all(&data_dir)?;
        let target = data_dir.join(format!("{NATIVE_HOST_NAME}.json"));
        fs::write(&target, &serialized)?;
        register_windows_native_host(&target)?;
        written.push(target);
    }

    Ok(written)
}

#[cfg(target_os = "macos")]
fn unix_manifest_dirs() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let app_support = home.join("Library/Application Support");
    vec![
        app_support.join("Google/Chrome/NativeMessagingHosts"),
        app_support.join("Google/Chrome Canary/NativeMessagingHosts"),
        app_support.join("Chromium/NativeMessagingHosts"),
        app_support.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
        app_support.join("Microsoft Edge/NativeMessagingHosts"),
        app_support.join("Arc/User Data/NativeMessagingHosts"),
    ]
}

#[cfg(target_os = "linux")]
fn unix_manifest_dirs() -> Vec<PathBuf> {
    let Some(config) = dirs::config_dir() else {
        return Vec::new();
    };
    vec![
        config.join("google-chrome/NativeMessagingHosts"),
        config.join("chromium/NativeMessagingHosts"),
        config.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
        config.join("microsoft-edge/NativeMessagingHosts"),
    ]
}

#[cfg(target_os = "windows")]
fn register_windows_native_host(manifest_path: &Path) -> io::Result<()> {
    let keys = [
        format!(r"HKCU\Software\Google\Chrome\NativeMessagingHosts\{NATIVE_HOST_NAME}"),
        format!(r"HKCU\Software\Chromium\NativeMessagingHosts\{NATIVE_HOST_NAME}"),
        format!(r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\{NATIVE_HOST_NAME}"),
        format!(r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts\{NATIVE_HOST_NAME}"),
    ];
    let value = manifest_path.to_string_lossy();
    for key in keys {
        let status = std::process::Command::new("reg")
            .args(["add", &key, "/ve", "/t", "REG_SZ", "/d", &value, "/f"])
            .status()?;
        if !status.success() && key.contains("Google\\Chrome") {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("Failed to write Windows registry key {key}"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bare_and_origin_extension_ids() {
        let bare = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let origin = "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/";
        assert_eq!(normalize_extension_id(bare).unwrap(), bare);
        assert_eq!(normalize_extension_id(origin).unwrap(), bare);
        assert!(normalize_extension_id("too-short").is_err());
        assert!(normalize_extension_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_err());
    }
}
