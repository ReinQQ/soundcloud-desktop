//! Safe, allowlisted, idempotent cleanup of legacy Tauri v0.1.x–v0.2.x / WebView2 / staging files.
//!
//! Strictly guards every directory against broad user/system folders, refuses to traverse or delete
//! symlinks or Windows reparse points (`FILE_ATTRIBUTE_REPARSE_POINT`), skips recently modified
//! temp/staging files (less than 2 minutes old), ignores locked/missing entries cleanly, and never
//! touches `settings.json`, `yt-dlp.exe`, `app.log`, `soundcloud-desktop.exe`, or `.v2.json` caches.

use crate::settings::APP_IDENTIFIER;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(target_os = "windows")]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Minimum age required before deleting `.tmp`, `.old`, `.bak`, or updater staging files.
pub const STALE_TEMP_MIN_AGE: Duration = Duration::from_secs(120);

/// Maximum directory recursion depth when removing legacy `EBWebView` / `widevine` folders.
const MAX_DIR_DEPTH: usize = 24;

/// Summary of a [`cleanup_legacy_artifacts`] run.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    /// Number of files deleted.
    pub removed_files: usize,
    /// Number of empty/legacy directories deleted.
    pub removed_dirs: usize,
    /// Approximate bytes reclaimed from deleted files.
    pub reclaimed_bytes: u64,
    /// Entries skipped because they were locked, recent, symlinks/reparse points, or access-denied.
    pub skipped_locked: usize,
}

impl CleanupReport {
    /// Returns `true` when at least one file or directory was removed.
    #[must_use]
    pub const fn removed_any(&self) -> bool {
        self.removed_files > 0 || self.removed_dirs > 0
    }

    /// Formats a concise diagnostic summary suitable for `app.log`.
    #[must_use]
    pub fn log_summary(&self) -> String {
        let kib = self.reclaimed_bytes / 1024;
        format!(
            "cleaned legacy artifacts: files={} dirs={} reclaimed={} KiB skipped={}",
            self.removed_files, self.removed_dirs, kib, self.skipped_locked
        )
    }
}

fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn ends_with_app_identifier(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(APP_IDENTIFIER))
}

fn is_stale_enough(meta: &Metadata, min_age: Duration, now: SystemTime) -> bool {
    let Ok(modified) = meta.modified() else {
        return false;
    };
    match now.duration_since(modified) {
        Ok(age) => age >= min_age,
        Err(_) => false,
    }
}

fn is_broad_or_system_dir(path: &Path) -> bool {
    let mut non_root_count = 0usize;
    for comp in path.components() {
        if matches!(comp, Component::Normal(_)) {
            non_root_count += 1;
        }
    }
    if non_root_count == 0 {
        return true;
    }

    let normalized = normalize_cmp(path);
    for env_key in [
        "USERPROFILE",
        "HOME",
        "LOCALAPPDATA",
        "APPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
    ] {
        if let Some(val) = std::env::var_os(env_key) {
            let env_p = PathBuf::from(val);
            if normalize_cmp(&env_p) == normalized {
                return true;
            }
            if matches!(env_key, "USERPROFILE" | "HOME") {
                for protected in [
                    "Desktop",
                    "Downloads",
                    "Documents",
                    "Pictures",
                    "Music",
                    "Videos",
                    "OneDrive",
                ] {
                    if normalize_cmp(&env_p.join(protected)) == normalized {
                        return true;
                    }
                }
            }
            if matches!(env_key, "SystemRoot" | "WINDIR") {
                for sys_sub in ["System32", "SysWOW64", "Temp"] {
                    if normalize_cmp(&env_p.join(sys_sub)) == normalized {
                        return true;
                    }
                }
            }
        }
    }

    // Also guard literal top-level/profile folder names regardless of env vars (useful in tests).
    if let Some(name) = path.file_name().and_then(OsStr::to_str) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "desktop" | "downloads" | "documents" | "system32" | "syswow64" | "windows"
        ) && non_root_count <= 3
        {
            return true;
        }
        if matches!(
            lower.as_str(),
            "program files" | "program files (x86)" | "users"
        ) && non_root_count <= 1
        {
            return true;
        }
    }
    false
}

fn normalize_cmp(path: &Path) -> String {
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['/', '\\']);
    if cfg!(target_os = "windows") {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn remove_file_safe(path: &Path, require_stale: bool, now: SystemTime, report: &mut CleanupReport) {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(_) => {
            report.skipped_locked += 1;
            return;
        }
    };
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        report.skipped_locked += 1;
        return;
    }
    if require_stale && !is_stale_enough(&meta, STALE_TEMP_MIN_AGE, now) {
        report.skipped_locked += 1;
        return;
    }
    let size = meta.len();
    match fs::remove_file(path) {
        Ok(()) => {
            report.removed_files += 1;
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(size);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            report.skipped_locked += 1;
        }
    }
}

fn remove_dir_safe(dir: &Path, depth: usize, report: &mut CleanupReport) -> bool {
    if depth > MAX_DIR_DEPTH {
        report.skipped_locked += 1;
        return false;
    }
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => {
            report.skipped_locked += 1;
            return false;
        }
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        report.skipped_locked += 1;
        return false;
    }

    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => {
            report.skipped_locked += 1;
            return false;
        }
    };

    let mut all_clear = true;
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            all_clear = false;
            report.skipped_locked += 1;
            continue;
        };
        let child = entry.path();
        let child_meta = match fs::symlink_metadata(&child) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                all_clear = false;
                report.skipped_locked += 1;
                continue;
            }
        };
        if is_symlink_or_reparse(&child_meta) {
            all_clear = false;
            report.skipped_locked += 1;
            continue;
        }
        if child_meta.is_dir() {
            if !remove_dir_safe(&child, depth + 1, report) {
                all_clear = false;
            }
        } else if child_meta.is_file() {
            let size = child_meta.len();
            match fs::remove_file(&child) {
                Ok(()) => {
                    report.removed_files += 1;
                    report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(size);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    all_clear = false;
                    report.skipped_locked += 1;
                }
            }
        } else {
            all_clear = false;
            report.skipped_locked += 1;
        }
    }

    if all_clear {
        match fs::remove_dir(dir) {
            Ok(()) => {
                report.removed_dirs += 1;
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => {
                report.skipped_locked += 1;
                false
            }
        }
    } else {
        false
    }
}

fn is_legacy_local_data_file(name_lower: &str) -> bool {
    // Never touch active app.log or settings.json or yt-dlp.exe.
    if matches!(name_lower, "app.log" | "settings.json" | "yt-dlp.exe") {
        return false;
    }
    let is_legacy_log =
        name_lower.starts_with("soundcloud-desktop") && name_lower.ends_with(".log");
    let is_stale_staging = (name_lower.starts_with("update-")
        && (name_lower.ends_with(".exe") || name_lower.ends_with(".zip")))
        || (name_lower.starts_with("soundcloud-desktop_") && name_lower.ends_with("-setup.exe"))
        || name_lower.ends_with(".old")
        || name_lower.ends_with(".bak")
        || name_lower.ends_with(".tmp");
    is_legacy_log || is_stale_staging
}

fn is_legacy_exe_dir_file(name_lower: &str) -> bool {
    if matches!(
        name_lower,
        "soundcloud-desktop.exe" | "yt-dlp.exe" | "settings.json" | "app.log"
    ) {
        return false;
    }
    matches!(
        name_lower,
        "soundcloud-desktop.exe.old"
            | "soundcloud-desktop.exe.bak"
            | "soundcloud-desktop.exe.tmp"
            | "webview2loader.dll"
            | "injected.js"
    ) || (name_lower.starts_with("soundcloud-desktop") && name_lower.ends_with(".sig"))
        || name_lower.ends_with(".tmp")
}

fn cleanup_local_data_dir(local_data_dir: &Path, now: SystemTime, report: &mut CleanupReport) {
    if !ends_with_app_identifier(local_data_dir) || is_broad_or_system_dir(local_data_dir) {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(local_data_dir) else {
        return;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        report.skipped_locked += 1;
        return;
    }

    for legacy_dir in ["EBWebView", "widevine"] {
        let p = local_data_dir.join(legacy_dir);
        let _ = remove_dir_safe(&p, 0, report);
    }

    if let Ok(entries) = fs::read_dir(local_data_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if is_legacy_local_data_file(&name_lower) {
                let require_stale = !(name_lower.starts_with("soundcloud-desktop")
                    && name_lower.ends_with(".log"));
                remove_file_safe(&p, require_stale, now, report);
            }
        }
    }

    let yt_tmp = local_data_dir.join("bin").join("yt-dlp.exe.tmp");
    if yt_tmp.exists() || fs::symlink_metadata(&yt_tmp).is_ok() {
        remove_file_safe(&yt_tmp, true, now, report);
    }

    let staging_root = local_data_dir.join("update-staging");
    if let Ok(st_meta) = fs::symlink_metadata(&staging_root)
        && !is_symlink_or_reparse(&st_meta)
        && st_meta.is_dir()
        && let Ok(entries) = fs::read_dir(&staging_root)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p)
                && !is_symlink_or_reparse(&m)
                && is_stale_enough(&m, STALE_TEMP_MIN_AGE, now)
            {
                if m.is_dir() {
                    let _ = remove_dir_safe(&p, 0, report);
                } else {
                    remove_file_safe(&p, true, now, report);
                }
            }
        }
    }

    let wf_dir = local_data_dir.join("cache").join("waveforms");
    if let Ok(wf_meta) = fs::symlink_metadata(&wf_dir)
        && !is_symlink_or_reparse(&wf_meta)
        && wf_meta.is_dir()
        && let Ok(entries) = fs::read_dir(&wf_dir)
    {
        for entry in entries.flatten() {
            let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name_lower.ends_with(".json") && !name_lower.ends_with(".v2.json") {
                remove_file_safe(&entry.path(), false, now, report);
            }
        }
    }
}

fn cleanup_config_dir(config_dir: &Path, now: SystemTime, report: &mut CleanupReport) {
    if !ends_with_app_identifier(config_dir) || is_broad_or_system_dir(config_dir) {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(config_dir) else {
        return;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        report.skipped_locked += 1;
        return;
    }

    let _ = remove_dir_safe(&config_dir.join("EBWebView"), 0, report);

    if let Ok(entries) = fs::read_dir(config_dir) {
        for entry in entries.flatten() {
            let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name_lower != "settings.json"
                && (name_lower.ends_with(".tmp") || name_lower.ends_with(".bak"))
            {
                remove_file_safe(&entry.path(), true, now, report);
            }
        }
    }
}

fn cleanup_exe_dir(exe_dir: &Path, now: SystemTime, report: &mut CleanupReport) {
    if is_broad_or_system_dir(exe_dir) {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(exe_dir) else {
        return;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        report.skipped_locked += 1;
        return;
    }

    if let Ok(entries) = fs::read_dir(exe_dir) {
        for entry in entries.flatten() {
            let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if is_legacy_exe_dir_file(&name_lower) {
                let require_stale = name_lower.ends_with(".old")
                    || name_lower.ends_with(".bak")
                    || name_lower.ends_with(".tmp");
                remove_file_safe(&entry.path(), require_stale, now, report);
            }
        }
    }
}

/// Safely removes allowlisted legacy Tauri v0.1.x–v0.2.x, WebView2, Widevine, and stale updater
/// staging files from app-owned directories.
///
/// Idempotent and non-fatal: missing, locked, recent, or symlink/reparse entries are skipped cleanly.
#[must_use]
pub fn cleanup_legacy_artifacts(
    exe_dir: Option<&Path>,
    local_data_dir: Option<&Path>,
    config_dir: Option<&Path>,
) -> CleanupReport {
    cleanup_legacy_artifacts_at(exe_dir, local_data_dir, config_dir, SystemTime::now())
}

fn cleanup_legacy_artifacts_at(
    exe_dir: Option<&Path>,
    local_data_dir: Option<&Path>,
    config_dir: Option<&Path>,
    now: SystemTime,
) -> CleanupReport {
    let mut report = CleanupReport::default();
    if let Some(local) = local_data_dir {
        cleanup_local_data_dir(local, now, &mut report);
    }
    if let Some(cfg) = config_dir {
        cleanup_config_dir(cfg, now, &mut report);
    }
    if let Some(exe) = exe_dir {
        cleanup_exe_dir(exe, now, &mut report);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn make_temp_root(prefix: &str) -> PathBuf {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn write_file(path: &Path, content: &[u8]) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, content);
    }

    #[test]
    fn cleans_allowlisted_legacy_files_and_preserves_active_data() {
        let root = make_temp_root("sc_core_cleanup_allowlist");
        let local_dir = root.join("local").join(APP_IDENTIFIER);
        let config_dir = root.join("config").join(APP_IDENTIFIER);
        let exe_dir = root.join("app_install");

        // Legacy entries to delete
        let eb_file = local_dir.join("EBWebView").join("Default").join("Cache");
        let wv_dll = local_dir.join("widevine").join("widevinecdm.dll");
        let old_log = local_dir.join("soundcloud-desktop.log");
        let old_log_rot = local_dir.join("soundcloud-desktop.2026-01-01.log");
        let stale_upd = local_dir.join("update-0.2.9.exe");
        let stale_setup = local_dir.join("soundcloud-desktop_0.2.0-setup.exe");
        let stale_yt_tmp = local_dir.join("bin").join("yt-dlp.exe.tmp");
        let old_wf = local_dir.join("cache").join("waveforms").join("12345.json");
        let cfg_eb = config_dir.join("EBWebView").join("prefs");
        let cfg_bak = config_dir.join("settings.json.bak");
        let exe_old = exe_dir.join("soundcloud-desktop.exe.old");
        let exe_wv = exe_dir.join("WebView2Loader.dll");
        let exe_inj = exe_dir.join("injected.js");
        let exe_sig = exe_dir.join("soundcloud-desktop.exe.sig");
        let exe_tmp = exe_dir.join("download.tmp");

        for p in [
            &eb_file,
            &wv_dll,
            &old_log,
            &old_log_rot,
            &stale_upd,
            &stale_setup,
            &stale_yt_tmp,
            &old_wf,
            &cfg_eb,
            &cfg_bak,
            &exe_old,
            &exe_wv,
            &exe_inj,
            &exe_sig,
            &exe_tmp,
        ] {
            write_file(p, b"legacy");
        }

        // Active / user entries that MUST be preserved
        let settings = config_dir.join("settings.json");
        let app_log = local_dir.join("app.log");
        let yt_local = local_dir.join("bin").join("yt-dlp.exe");
        let wf_v2 = local_dir.join("cache").join("waveforms").join("12345.v2.json");
        let exe_active = exe_dir.join("soundcloud-desktop.exe");
        let yt_exe = exe_dir.join("yt-dlp.exe");
        let user_note = exe_dir.join("notes.txt");

        for p in [
            &settings,
            &app_log,
            &yt_local,
            &wf_v2,
            &exe_active,
            &yt_exe,
            &user_note,
        ] {
            write_file(p, b"keep");
        }

        // Advance clock by 5 minutes so stale temp files satisfy STALE_TEMP_MIN_AGE.
        let future_now = SystemTime::now() + Duration::from_secs(300);
        let report = cleanup_legacy_artifacts_at(
            Some(&exe_dir),
            Some(&local_dir),
            Some(&config_dir),
            future_now,
        );
        assert!(report.removed_any());
        assert!(report.removed_files >= 15);
        assert!(report.removed_dirs >= 3);

        for deleted in [
            &eb_file,
            &wv_dll,
            &old_log,
            &old_log_rot,
            &stale_upd,
            &stale_setup,
            &stale_yt_tmp,
            &old_wf,
            &cfg_eb,
            &cfg_bak,
            &exe_old,
            &exe_wv,
            &exe_inj,
            &exe_sig,
            &exe_tmp,
        ] {
            assert!(!deleted.exists(), "expected deleted: {}", deleted.display());
        }
        for kept in [
            &settings,
            &app_log,
            &yt_local,
            &wf_v2,
            &exe_active,
            &yt_exe,
            &user_note,
        ] {
            assert!(kept.exists(), "expected preserved: {}", kept.display());
        }

        // Idempotent second run removes nothing.
        let second = cleanup_legacy_artifacts_at(
            Some(&exe_dir),
            Some(&local_dir),
            Some(&config_dir),
            future_now,
        );
        assert!(!second.removed_any());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_recent_temp_files_and_broad_user_or_root_dirs() {
        let root = make_temp_root("sc_core_cleanup_guards");
        let exe_dir = root.join("app_install");
        let fresh_tmp = exe_dir.join("active.tmp");
        write_file(&fresh_tmp, b"in-flight");

        // Fresh .tmp (<2 min old) MUST be skipped.
        let report = cleanup_legacy_artifacts_at(Some(&exe_dir), None, None, SystemTime::now());
        assert!(fresh_tmp.exists());
        assert_eq!(report.removed_files, 0);
        assert!(report.skipped_locked >= 1);

        // Broad dirs must be refused outright.
        assert!(is_broad_or_system_dir(Path::new(r"C:\")));
        assert!(is_broad_or_system_dir(Path::new(r"C:\Users\alice\Desktop")));
        assert!(is_broad_or_system_dir(Path::new(r"C:\Users\alice\Downloads")));
        assert!(is_broad_or_system_dir(Path::new(r"C:\Users\alice\Documents")));
        assert!(is_broad_or_system_dir(Path::new(r"C:\Windows\System32")));
        assert!(!is_broad_or_system_dir(Path::new(
            r"C:\Users\alice\Downloads\SoundCloudDesktop"
        )));

        // Non-matching app identifier directory is skipped completely.
        let wrong_local = root.join("wrong-app");
        let wrong_eb = wrong_local.join("EBWebView").join("data");
        write_file(&wrong_eb, b"untouched");
        let _ = cleanup_legacy_artifacts_at(
            None,
            Some(&wrong_local),
            None,
            SystemTime::now() + Duration::from_secs(300),
        );
        assert!(wrong_eb.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn skips_directory_junction_without_deleting_external_target() {
        let root = make_temp_root("sc_core_cleanup_junction");
        let local_dir = root.join("local").join(APP_IDENTIFIER);
        let outside_dir = root.join("outside_secret");
        let secret_file = outside_dir.join("keep_me.txt");
        write_file(&local_dir.join("app.log"), b"ok");
        write_file(&secret_file, b"important");

        let link_path = local_dir.join("EBWebView");
        // Create NTFS junction using mklink only inside test fixture to verify reparse-point safety.
        let created = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_path.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .status()
            .is_ok_and(|s| s.success());
        if created {
            let report = cleanup_legacy_artifacts_at(
                None,
                Some(&local_dir),
                None,
                SystemTime::now() + Duration::from_secs(300),
            );
            assert!(secret_file.exists(), "junction target must never be deleted");
            assert!(report.skipped_locked >= 1);
            let _ = fs::remove_dir(&link_path);
        }

        let _ = fs::remove_dir_all(&root);
    }
}
