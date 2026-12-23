#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Entry point for the native pure-Rust SoundCloud desktop client (`sc-ui`).

mod app;
mod artwork;
mod background;
mod canvas_widgets;
mod effects;
mod icons;
mod models;
mod motion;
mod native;
mod theme;
mod views;

use sc_core::{default_local_data_dir, redact_credentials_in_text};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
struct AppLogFile {
    inner: Arc<Mutex<(File, u64)>>,
}

struct AppLogWriter {
    file: Option<AppLogFile>,
    buf: Vec<u8>,
}

impl AppLogFile {
    fn open_rotating() -> Option<Self> {
        let dir = default_local_data_dir()?;
        fs::create_dir_all(&dir).ok()?;
        let path = dir.join("app.log");
        let existing_len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let truncate = existing_len >= MAX_LOG_BYTES;
        let mut opts = OpenOptions::new();
        opts.create(true).write(true);
        if truncate {
            opts.truncate(true);
        } else {
            opts.append(true);
        }
        let mut file = opts.open(&path).ok()?;
        let mut cur_len = if truncate { 0 } else { existing_len };
        let header = format!(
            "\n--- SoundCloud Desktop start (pid={}, truncated_prev={truncate}) ---\n",
            std::process::id()
        );
        if file.write_all(header.as_bytes()).is_ok() {
            cur_len = cur_len.saturating_add(header.len() as u64);
            let _ = file.flush();
        }
        Some(Self {
            inner: Arc::new(Mutex::new((file, cur_len))),
        })
    }

    fn write_sanitized(&self, line: &str) {
        let safe = sanitize_log_text(line);
        if let Ok(mut guard) = self.inner.lock() {
            let (ref mut file, ref mut len) = *guard;
            if *len >= MAX_LOG_BYTES {
                let _ = file.set_len(0);
                let _ = io::Seek::seek(file, io::SeekFrom::Start(0));
                *len = 0;
            }
            if file.write_all(safe.as_bytes()).is_ok() {
                *len = len.saturating_add(safe.len() as u64);
            }
        }
    }
}

/// Strips proxy credentials, OAuth/DataDome values, and URL query strings (signed CDN tokens).
fn sanitize_log_text(raw: &str) -> String {
    let cred_redacted = redact_credentials_in_text(raw);
    let mut out = String::with_capacity(cred_redacted.len());
    let mut rest = cred_redacted.as_str();

    while let Some(pos) = rest.find("http://").or_else(|| rest.find("https://")) {
        // Choose whichever scheme starts earliest.
        let http_pos = rest.find("http://");
        let https_pos = rest.find("https://");
        let start = match (http_pos, https_pos) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => pos,
        };
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}' | ','))
            .unwrap_or(after.len());
        let url_slice = &after[..end];
        if let Some(q) = url_slice.find('?') {
            out.push_str(&url_slice[..q]);
            out.push_str("?<redacted>");
        } else {
            out.push_str(url_slice);
        }
        rest = &after[end..];
    }
    out.push_str(rest);

    // Best-effort scrub for key=value secrets that may appear outside URLs.
    for key in ["oauth_token=", "datadome=", "track_authorization="] {
        if out.contains(key) {
            out = scrub_key_value(&out, key);
        }
    }
    out
}

fn scrub_key_value(text: &str, key: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find(key) {
        out.push_str(&rest[..idx + key.len()]);
        out.push_str("<redacted>");
        let after = &rest[idx + key.len()..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | '"' | '\'' | ')' | ','))
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

impl Write for AppLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&self.buf);
        if let Some(ref log_file) = self.file {
            log_file.write_sanitized(&text);
        }
        #[cfg(debug_assertions)]
        {
            let safe = sanitize_log_text(&text);
            let _ = io::stderr().write_all(safe.as_bytes());
        }
        self.buf.clear();
        Ok(())
    }
}

impl Drop for AppLogWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[derive(Clone)]
struct AppLogMakeWriter {
    file: Option<AppLogFile>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for AppLogMakeWriter {
    type Writer = AppLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        AppLogWriter {
            file: self.file.clone(),
            buf: Vec::with_capacity(256),
        }
    }
}

fn init_logging() {
    let file = AppLogFile::open_rotating();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("soundcloud_desktop=info,sc_core=info,sc_audio=info")
    });
    let writer = AppLogMakeWriter { file };
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(writer)
        .try_init();
}

use sc_core::RenderBackend;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackendSource {
    Saved,
    Fallback,
    Environment,
    OtherEnvironment,
}

static RESTART: AtomicBool = AtomicBool::new(false);

#[cfg(any(test, all(windows, feature = "renderer-wgpu")))]
fn resolve_backend(
    saved: RenderBackend,
    caller: Option<&str>,
    probe: impl FnOnce() -> bool,
) -> RenderBackend {
    if let Some(value) = caller {
        return match value.trim().to_ascii_lowercase().as_str() {
            "dx12" => RenderBackend::Dx12,
            "vulkan" => RenderBackend::Vulkan,
            _ => saved,
        };
    }
    if saved == RenderBackend::Vulkan && !probe() {
        tracing::warn!("No usable Vulkan adapter found, falling back to DX12");
        RenderBackend::Dx12
    } else {
        saved
    }
}

fn configure_backend(saved: RenderBackend, caller: Option<&str>) -> RenderBackend {
    #[cfg(all(windows, feature = "renderer-wgpu"))]
    {
        let active = resolve_backend(saved, caller, || {
            std::panic::catch_unwind(|| {
                let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
                    backends: wgpu::Backends::VULKAN,
                    ..Default::default()
                });
                !instance.enumerate_adapters(wgpu::Backends::VULKAN).is_empty()
            })
            .unwrap_or(false)
        });
        if caller.is_none() {
            native::set_renderer(active);
        }
        active
    }
    #[cfg(not(all(windows, feature = "renderer-wgpu")))]
    {
        let _ = caller;
        saved
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    let Some(_instance) = native::claim_instance()? else {
        return Ok(());
    };
    init_logging();
    tracing::info!("starting native SoundCloud desktop client");
    let caller = std::env::var_os("WGPU_BACKEND");
    let settings = sc_core::default_settings_path()
        .map(|path| sc_core::AppSettings::load_from_path(&path))
        .transpose();
    let saved = settings
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map(|s| s.render_backend)
        .unwrap_or_default();
    let active = configure_backend(saved, caller.as_ref().map(|s| s.to_str().unwrap_or("")));
    let source = match &caller {
        Some(value) => match value.to_string_lossy().trim().to_ascii_lowercase().as_str() {
            "dx12" | "vulkan" => BackendSource::Environment,
            _ => BackendSource::OtherEnvironment,
        },
        None if active != saved => BackendSource::Fallback,
        None => BackendSource::Saved,
    };
    app::run(settings, active, source)?;
    if RESTART.load(Ordering::Acquire) {
        #[cfg(windows)]
        drop(_instance);
        let mut child = std::process::Command::new(std::env::current_exe()?);
        if caller.is_none() {
            child.env_remove("WGPU_BACKEND");
        }
        child.spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_precedence() {
        use RenderBackend::*;
        assert_eq!(resolve_backend(Vulkan, None, || false), Dx12);
        assert_eq!(resolve_backend(Vulkan, None, || true), Vulkan);
        assert_eq!(resolve_backend(Dx12, Some("VULKAN"), || false), Vulkan);
        assert_eq!(resolve_backend(Vulkan, Some("dx12"), || true), Dx12);
    }

    #[test]
    fn sanitize_log_text_redacts_proxy_creds_queries_and_tokens() {
        let raw = "err socks5h://alice:s3cr3t@10.0.0.1:1080 https://cf-hls-media.sndcdn.com/seg.m4s?Policy=abc&Signature=xyz oauth_token=tok123 datadome=dd456";
        let clean = sanitize_log_text(raw);
        assert!(!clean.contains("s3cr3t"));
        assert!(!clean.contains("Policy=abc"));
        assert!(!clean.contains("Signature=xyz"));
        assert!(!clean.contains("tok123"));
        assert!(!clean.contains("dd456"));
        assert!(clean.contains("alice:***@10.0.0.1:1080"));
        assert!(clean.contains("https://cf-hls-media.sndcdn.com/seg.m4s?<redacted>"));
        assert!(clean.contains("oauth_token=<redacted>"));
        assert!(clean.contains("datadome=<redacted>"));
    }
}
