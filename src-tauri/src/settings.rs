use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use tauri::{AppHandle, Manager, Runtime};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

pub const DISCORD_APP_ID: &str = "1572112482062045194";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub proxy_enabled: bool,
    pub proxy_url: String,
    pub discord_rpc_enabled: bool,
    pub discord_app_id: String,
    pub adblock_enabled: bool,
    pub dark_theme_enabled: bool,
    pub minimize_to_tray: bool,
    pub proxy_active: bool,
    pub oauth_token: Option<String>,
    #[serde(default)]
    pub cached_client_id: Option<String>,
    #[serde(default)]
    pub datadome_cookie: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            proxy_enabled: false,
            proxy_url: "socks5://127.0.0.1:10808".to_string(),
            discord_rpc_enabled: true,
            discord_app_id: DISCORD_APP_ID.to_string(),
            adblock_enabled: true,
            dark_theme_enabled: true,
            minimize_to_tray: true,
            proxy_active: false,
            oauth_token: None,
            cached_client_id: None,
            datadome_cookie: None,
        }
    }
}

pub fn is_valid_proxy_scheme(url: &str) -> bool {
    let lower = url.trim().to_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks4://")
        || lower.starts_with("socks4a://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
}

pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(mut parsed) = url::Url::parse(trimmed) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some("***"));
        }
        return parsed.to_string();
    }
    if let Some((creds, host)) = trimmed.split_once('@')
        && let Some((user, _pass)) = creds.split_once(':') {
            return format!("{user}:***@{host}");
        }
    trimmed.to_string()
}

pub fn redact_credentials_in_text(text: &str) -> String {
    static CRED_URL_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re = CRED_URL_RE
        .get_or_init(|| {
            Regex::new(r"(?i)\b((?:https?|socks(?:4a?|5h?))://[^/\s:@]+):([^@\s/]+)@").ok()
        })
        .as_ref();
    match re {
        Some(regex) => regex.replace_all(text, "$1:***@").into_owned(),
        None => text.to_string(),
    }
}

pub fn validate_proxy_url(raw: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Proxy URL cannot be empty".to_string());
    }

    let without_scheme = if let Some(idx) = trimmed.find("://") {
        &trimmed[idx + 3..]
    } else {
        trimmed
    };

    if let Some((creds, _host_port)) = without_scheme.split_once('@') {
        if !creds.contains(':') {
            return Err("Proxy credentials format invalid: missing colon ':' between username and password (expected format: username:password@host:port)".to_string());
        }
        let (user, _pass) = creds.split_once(':').unwrap_or(("", ""));
        if user.is_empty() {
            return Err("Proxy username cannot be empty".to_string());
        }
    }

    let full_url_str = if is_valid_proxy_scheme(trimmed) {
        trimmed.to_string()
    } else {
        format!("socks5://{trimmed}")
    };

    let parsed = url::Url::parse(&full_url_str)
        .map_err(|e| format!("Invalid proxy URL format: {e}"))?;
    if parsed.host().is_none() {
        return Err("Proxy URL must specify a host".to_string());
    }
    if parsed.port().is_none() {
        return Err("Proxy URL must specify a port (e.g. host:port)".to_string());
    }
    Ok(parsed)
}

impl AppSettings {
    pub fn get_settings_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
        let config_dir = app
            .path()
            .app_config_dir()
            .map_err(|e| format!("Failed to get app_config_dir: {e}"))?;
        Ok(config_dir.join("settings.json"))
    }

    pub fn load_or_default<R: Runtime>(app: &AppHandle<R>) -> Self {
        match Self::get_settings_path(app) {
            Ok(path) => Self::load_from_path(&path),
            Err(e) => {
                log::warn!("Could not resolve settings path: {e}, using defaults");
                Self::default()
            }
        }
    }

    pub fn load_from_path(path: &Path) -> Self {
        let mut last_err: Option<std::io::Error> = None;

        for attempt in 0..3 {
            match fs::read_to_string(path) {
                Ok(content) => {
                    let clean_content = content.trim_start_matches('\u{feff}');
                    return match serde_json::from_str::<AppSettings>(clean_content) {
                        Ok(mut settings) => {
                            settings.discord_app_id = DISCORD_APP_ID.to_string();
                            settings
                        }
                        Err(err) => {
                            log::warn!(
                                "Failed to parse {path:?}: {err}. Falling back to defaults without overwriting file."
                            );
                            Self::default()
                        }
                    };
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let defaults = Self::default();
                    let _ = Self::save_to_path(path, &defaults);
                    return defaults;
                }
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                }
            }
        }

        if let Some(err) = last_err {
            log::warn!(
                "Failed to read {path:?}: {err}. Falling back to defaults without overwriting file."
            );
        }
        Self::default()
    }

    pub fn save_to_path(path: &Path, settings: &AppSettings) -> Result<(), String> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;

        let mut to_save = settings.clone();
        to_save.discord_app_id = DISCORD_APP_ID.to_string();
        let json = serde_json::to_string_pretty(&to_save)
            .map_err(|e| format!("Failed to serialize settings: {e}"))?;

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.json");
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!("{file_name}.{}.{seq}.tmp", std::process::id()));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to write temporary settings file: {e}"));
        }

        let mut rename_err: Option<std::io::Error> = None;
        for attempt in 0..3 {
            match fs::rename(&tmp_path, path) {
                Ok(()) => return Ok(()),
                Err(err)
                    if attempt < 2
                        && matches!(
                            err.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::WouldBlock
                        ) =>
                {
                    rename_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => {
                    rename_err = Some(err);
                    break;
                }
            }
        }

        let _ = fs::remove_file(&tmp_path);
        let err_msg = rename_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown rename error".to_string());
        Err(format!("Failed to atomically persist settings to {path:?}: {err_msg}"))
    }

    pub fn save<R: Runtime>(&self, app: &AppHandle<R>) -> Result<(), String> {
        let path = Self::get_settings_path(app)?;
        Self::save_to_path(&path, self)
    }

    pub fn validate_and_sanitize(&mut self) {
        self.proxy_url = self.proxy_url.trim().to_string();
        if self.proxy_url.is_empty() {
            self.proxy_url = "socks5://127.0.0.1:10808".to_string();
        } else if !is_valid_proxy_scheme(&self.proxy_url) {
            self.proxy_url = format!("socks5://{}", self.proxy_url);
        }
        self.discord_app_id = DISCORD_APP_ID.to_string();
        if let Some(token) = &self.oauth_token {
            let trimmed = token.trim().to_string();
            if trimmed.is_empty() {
                self.oauth_token = None;
            } else {
                self.oauth_token = Some(trimmed);
            }
        }
        if let Some(id) = &self.cached_client_id {
            let trimmed = id.trim().to_string();
            if trimmed.is_empty() {
                self.cached_client_id = None;
            } else {
                self.cached_client_id = Some(trimmed);
            }
        }
        if let Some(dd) = &self.datadome_cookie {
            let trimmed = dd.trim().to_string();
            if trimmed.is_empty() {
                self.datadome_cookie = None;
            } else {
                self.datadome_cookie = Some(trimmed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_settings() {
        let s = AppSettings::default();
        assert!(!s.proxy_enabled);
        assert_eq!(s.proxy_url, "socks5://127.0.0.1:10808");
        assert!(s.discord_rpc_enabled);
        assert_eq!(s.discord_app_id, "1572112482062045194");
        assert!(s.adblock_enabled);
        assert!(s.dark_theme_enabled);
        assert!(s.minimize_to_tray);
        assert_eq!(s.oauth_token, None);
        assert_eq!(s.cached_client_id, None);
        assert_eq!(s.datadome_cookie, None);
    }

    #[test]
    fn test_proxy_url_validation() {
        assert!(validate_proxy_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_proxy_url("https://proxy.example.com:8443").is_ok());
        assert!(validate_proxy_url("socks4://10.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("socks4a://10.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("socks5://127.0.0.1:10808").is_ok());
        assert!(validate_proxy_url("socks5h://user:secret@127.0.0.1:10808").is_ok());

        let auto_prefixed = validate_proxy_url("user:pass@127.0.0.1:10808");
        assert!(auto_prefixed.is_ok());
        assert_eq!(auto_prefixed.unwrap().scheme(), "socks5");

        assert!(validate_proxy_url("").is_err());
        assert!(validate_proxy_url("reinqqrqqitzzz@64.188.92.231:44333").is_err());
        assert!(validate_proxy_url("http://reinqqrqqitzzz@64.188.92.231:44333").is_err());
        assert!(validate_proxy_url("http://reinqq:rqqitzzz@64.188.92.231:44333").is_ok());

        assert_eq!(
            redact_proxy_url("http://reinqq:rqqitzzz@64.188.92.231:44333"),
            "http://reinqq:***@64.188.92.231:44333/"
        );
    }

    #[test]
    fn test_redact_credentials_in_text() {
        let raw = "error sending request via proxy socks5h://alice:s3cr3t@10.0.0.1:1080 and http://bob:pw@proxy.local:8080/";
        let sanitized = redact_credentials_in_text(raw);
        assert!(!sanitized.contains("s3cr3t"));
        assert!(!sanitized.contains("bob:pw"));
        assert!(sanitized.contains("socks5h://alice:***@10.0.0.1:1080"));
        assert!(sanitized.contains("http://bob:***@proxy.local:8080/"));
    }

    #[test]
    fn test_atomic_save_and_load_settings() {
        let dir = std::env::temp_dir().join(format!("scdesktop_settings_test_{}", std::process::id()));
        let path = dir.join("settings.json");
        let s = AppSettings {
            oauth_token: Some("2-test-token-123".to_string()),
            ..Default::default()
        };
        AppSettings::save_to_path(&path, &s).expect("atomic save should succeed");
        let loaded = AppSettings::load_from_path(&path);
        assert_eq!(loaded.oauth_token.as_deref(), Some("2-test-token-123"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_from_path_does_not_overwrite_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("scdesktop_corrupt_test_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("settings.json");
        let raw_corrupt = "{not valid json, oauth_token: 2-keep-me";
        fs::write(&path, raw_corrupt).expect("write corrupt settings");

        let loaded = AppSettings::load_from_path(&path);
        assert_eq!(loaded.oauth_token, None);

        let after = fs::read_to_string(&path).expect("file should still exist untouched");
        assert_eq!(after, raw_corrupt);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_from_path_strips_utf8_bom_and_save_has_no_bom() {
        let dir = std::env::temp_dir().join(format!("scdesktop_bom_test_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("settings.json");
        let with_bom = "\u{feff}{\"oauth_token\":\"2-bom-token\"}";
        fs::write(&path, with_bom.as_bytes()).expect("write BOM settings");

        let loaded = AppSettings::load_from_path(&path);
        assert_eq!(loaded.oauth_token.as_deref(), Some("2-bom-token"));

        AppSettings::save_to_path(&path, &loaded).expect("save without BOM");
        let saved_bytes = fs::read(&path).expect("read saved bytes");
        assert!(!saved_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let _ = fs::remove_dir_all(&dir);
    }
}
