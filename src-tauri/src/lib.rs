pub mod commands;
mod discord_rpc;
pub mod media_relay;
pub mod proxy_bridge;
pub mod settings;
pub mod soundcloud;

use commands::{
    check_update, clear_discord_rpc, get_discord_rpc_status, get_settings, install_update,
    log_frontend_error, open_external_url, restart_app, save_settings, sc_add_track_to_playlist,
    sc_clear_stream_cache, sc_create_playlist, sc_frontend_ready, sc_get_discover,
    sc_get_library, sc_get_me, sc_get_playlist, sc_get_stream, sc_get_track,
    sc_get_track_comments, sc_get_track_detail, sc_get_user_profile, sc_get_user_tracks,
    sc_login, sc_login_with_token, sc_logout, sc_post_track_comment, sc_resolve_stream,
    sc_search, sc_toggle_follow, sc_toggle_like, sc_update_profile, sc_upload_profile_image,
    test_proxy, update_discord_rpc, window_action,
};
use discord_rpc::DiscordRpcHandle;
use settings::AppSettings;
use soundcloud::SoundCloudClient;
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, WebviewUrl, WebviewWindowBuilder,
};

#[derive(Clone, Debug, Default)]
pub struct WebviewProxyEndpoint(pub Arc<std::sync::RwLock<Option<String>>>);

#[derive(Clone)]
pub struct ProxyBridgeState(pub Arc<tokio::sync::RwLock<Option<Arc<proxy_bridge::ProxyBridge>>>>);

#[cfg(any(windows, test))]
fn parse_version_tuple(name: &str) -> Option<Vec<u64>> {
    if name.is_empty() {
        return None;
    }
    let parts: Result<Vec<u64>, _> = name.split('.').map(str::parse::<u64>).collect();
    parts.ok().filter(|v| !v.is_empty())
}

#[cfg(any(windows, test))]
fn find_widevine_cdm_in_roots(roots: &[PathBuf]) -> Option<PathBuf> {
    let mut best: Option<(Vec<u64>, PathBuf)> = None;

    for root in roots {
        let entries = match std::fs::read_dir(root) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(version) = parse_version_tuple(&name) else {
                continue;
            };

            let widevine_root = path.join("WidevineCdm");
            let manifest = widevine_root.join("manifest.json");
            let dll = widevine_root
                .join("_platform_specific")
                .join("win_x64")
                .join("widevinecdm.dll");

            if dll.is_file() && manifest.is_file() {
                let is_newer = match best {
                    Some((ref best_ver, _)) => version > *best_ver,
                    None => true,
                };
                if is_newer {
                    best = Some((version, dll));
                }
            }
        }
    }

    best.map(|(_, dll)| dll)
}

#[cfg(windows)]
fn find_system_widevine_cdm() -> Option<PathBuf> {
    let mut roots = Vec::new();
    for env_key in ["ProgramFiles(x86)", "ProgramFiles", "LocalAppData"] {
        if let Some(base) = std::env::var_os(env_key) {
            roots.push(
                PathBuf::from(base)
                    .join("Microsoft")
                    .join("EdgeWebView")
                    .join("Application"),
            );
        }
    }
    find_widevine_cdm_in_roots(&roots)
}

#[cfg(any(windows, test))]
fn copy_file_if_changed(src: &Path, dst: &Path) -> std::io::Result<()> {
    let needs_copy = match (std::fs::metadata(src), std::fs::metadata(dst)) {
        (Ok(src_meta), Ok(dst_meta)) => {
            src_meta.len() != dst_meta.len()
                || src_meta.modified().ok() != dst_meta.modified().ok()
        }
        _ => true,
    };
    if needs_copy {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn stage_widevine_if_needed(dll_path: &Path, app_local_data_dir: Option<&Path>) -> Option<PathBuf> {
    let raw = dll_path.to_string_lossy();
    if !raw.chars().any(char::is_whitespace) {
        return Some(dll_path.to_path_buf());
    }

    // Chromium splits WebView2 additional_browser_args on spaces, so stage outside "Program Files (x86)".
    let local_dir = app_local_data_dir?;
    let target_dir = local_dir.join("widevine");
    let target_dll = target_dir.join("widevinecdm.dll");

    if target_dll.to_string_lossy().chars().any(char::is_whitespace) {
        log::warn!(
            "Skipping --widevine-path: staged path still contains whitespace ({})",
            target_dll.display()
        );
        return None;
    }

    if let Err(e) = std::fs::create_dir_all(&target_dir) {
        log::warn!("Failed to create Widevine staging dir {}: {e}", target_dir.display());
        return None;
    }

    if let Err(e) = copy_file_if_changed(dll_path, &target_dll) {
        log::warn!("Failed to stage widevinecdm.dll: {e}");
        return None;
    }

    if let Some(src_sig) = dll_path.parent().map(|p| p.join("widevinecdm.dll.sig"))
        && src_sig.is_file()
    {
        let _ = copy_file_if_changed(&src_sig, &target_dir.join("widevinecdm.dll.sig"));
    }

    if let Some(src_manifest) = dll_path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(|p| p.join("manifest.json"))
        && src_manifest.is_file()
    {
        let _ = copy_file_if_changed(&src_manifest, &target_dir.join("manifest.json"));
    }

    Some(target_dll)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .setup(|app| {
            let _ = app.handle().plugin(
                tauri_plugin_log::Builder::default()
                    .targets([
                        tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                        tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                            file_name: None,
                        }),
                    ])
                    .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(5))
                    .max_file_size(1_000_000)
                    .level(log::LevelFilter::Info)
                    .build(),
            );

            let _ = app.handle().plugin(tauri_plugin_process::init());
            let _ = app.handle().plugin(tauri_plugin_updater::Builder::new().build());

            let mut initial_settings = AppSettings::load_or_default(app.handle());
            let mut proxy_bridge_handle: Option<Arc<proxy_bridge::ProxyBridge>> = None;
            let mut is_proxy_active = false;

            let rpc_handle = DiscordRpcHandle::new(
                initial_settings.discord_app_id.clone(),
                initial_settings.discord_rpc_enabled,
            );
            app.manage(rpc_handle);

            let app_local_data_dir = app.path().app_local_data_dir().ok();
            let webview2_dir = app_local_data_dir.as_ref().map(|d| {
                let dir = d.join("webview2");
                let _ = std::fs::create_dir_all(&dir);
                dir
            });

            #[cfg(windows)]
            let mut browser_args: Vec<String> = vec![
                "--disable-popup-blocking".to_string(),
                "--disable-blink-features=AutomationControlled".to_string(),
                "--unsafely-treat-insecure-origin-as-secure=http://localhost:5173,http://127.0.0.1".to_string(),
                "--enable-features=WidevineCdms".to_string(),
                "--disable-features=AutofillServerCommunication".to_string(),
                "--disk-cache-size=33554432".to_string(),
                "--media-cache-size=16777216".to_string(),
                "--js-flags=--max-old-space-size=128".to_string(),
                "--disable-background-networking".to_string(),
                "--disable-domain-reliability".to_string(),
                "--disable-sync".to_string(),
            ];

            #[cfg(windows)]
            if let Some(found_dll) = find_system_widevine_cdm() {
                log::info!("Found EdgeWebView Widevine CDM: {}", found_dll.display());
                if let Some(usable_dll) =
                    stage_widevine_if_needed(&found_dll, app_local_data_dir.as_deref())
                {
                    let flag = format!("--widevine-path={}", usable_dll.display());
                    log::info!("Configured Widevine CDM flag: {flag}");
                    browser_args.push(flag);
                }
            } else {
                log::info!("No EdgeWebView Widevine CDM found on disk; relying on WebView2 component loader");
            }

            let mut webview_proxy_endpoint: Option<String> = None;

            if initial_settings.proxy_enabled {
                match settings::validate_proxy_url(&initial_settings.proxy_url) {
                    Ok(parsed_url) => {
                        if proxy_bridge::needs_proxy_bridge(&parsed_url) {
                            match tauri::async_runtime::block_on(proxy_bridge::ProxyBridge::start(parsed_url.clone())) {
                                Ok(bridge) => {
                                    let proxy_server = bridge.local_http_str();
                                    webview_proxy_endpoint = Some(proxy_server);
                                    proxy_bridge_handle = Some(bridge);
                                    is_proxy_active = true;
                                }
                                Err(e) => {
                                    log::warn!("Failed to start proxy bridge: {e}");
                                }
                            }
                        } else {
                            let proxy_str = parsed_url.as_str().trim_end_matches('/');
                            webview_proxy_endpoint = Some(proxy_str.to_string());
                            is_proxy_active = true;
                        }
                    }
                    Err(e) => {
                        log::warn!("Proxy enabled but URL invalid: {e}");
                    }
                }
            }

            #[cfg(windows)]
            let browser_args_str = browser_args.join(" ");
            #[cfg(windows)]
            log::info!("Creating main WebView2 window with browser args: {browser_args_str}");

            initial_settings.proxy_active = is_proxy_active;
            let settings_state = Arc::new(RwLock::new(initial_settings.clone()));
            app.manage(settings_state.clone());
            app.manage(WebviewProxyEndpoint(Arc::new(std::sync::RwLock::new(webview_proxy_endpoint))));
            app.manage(ProxyBridgeState(Arc::new(tokio::sync::RwLock::new(proxy_bridge_handle))));

            let raw_client = soundcloud::build_http_client(initial_settings.proxy_enabled, &initial_settings.proxy_url)
                .unwrap_or_else(|e| {
                    log::error!("Failed to build initial proxy client: {e}");
                    reqwest::Client::builder()
                        .user_agent(soundcloud::CHROME_USER_AGENT)
                        .timeout(std::time::Duration::from_secs(20))
                        .build()
                        .unwrap_or_default()
                });
            let client_arc = Arc::new(tokio::sync::RwLock::new(raw_client));
            let media_relay_instance = tauri::async_runtime::block_on(media_relay::MediaRelay::start(client_arc.clone(), Some(settings_state.clone()))).ok();

            let sc_client = SoundCloudClient::new(
                app.handle().clone(),
                settings_state.clone(),
                client_arc,
                media_relay_instance,
                initial_settings.cached_client_id.clone(),
            );
            app.manage(sc_client);

            let mut window_builder = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App("index.html".into()),
            )
            .title("SoundCloud")
            .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/128x128@2x.png"))?)?
            .user_agent(soundcloud::CHROME_USER_AGENT)
            .inner_size(1280.0, 800.0)
            .min_inner_size(860.0, 540.0)
            .decorations(false);

            if let Some(ref dir) = webview2_dir {
                window_builder = window_builder.data_directory(dir.clone());
            }

            #[cfg(windows)]
            {
                window_builder = window_builder.additional_browser_args(&browser_args_str);
            }
            #[cfg(not(windows))]
            if let Some(ref url) = non_windows_proxy_url {
                window_builder = window_builder.proxy_url(url.clone());
            }

            let window = window_builder.build()?;

            let settings_for_close = settings_state.clone();
            let win_for_close = window.clone();
            window.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let minimize = settings_for_close
                        .read()
                        .map(|s| s.minimize_to_tray)
                        .unwrap_or(true);
                    if minimize {
                        api.prevent_close();
                        let _ = win_for_close.hide();
                    }
                }
            });

            let toggle_item =
                MenuItem::with_id(app, "toggle_window", "Show / Hide", true, None::<&str>)?;
            let play_pause_item =
                MenuItem::with_id(app, "play_pause", "Play / Pause", true, None::<&str>)?;
            let next_item = MenuItem::with_id(app, "next_track", "Next Track", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

            let tray_menu = Menu::with_items(
                app,
                &[&toggle_item, &play_pause_item, &next_item, &quit_item],
            )?;

            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;
            let tray_builder = TrayIconBuilder::new()
                .icon(tray_icon)
                .icon_as_template(false)
                .menu(&tray_menu)
                .show_menu_on_left_click(false);

            let _tray = tray_builder
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "toggle_window" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let is_vis = w.is_visible().unwrap_or(false);
                            let is_foc = w.is_focused().unwrap_or(false);
                            if is_vis && is_foc {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                                let _ = w.unminimize();
                                let _ = w.set_focus();
                            }
                        }
                    }
                    "play_pause" => {
                        let _ = app.emit_to("main", "tray-play-pause", ());
                    }
                    "next_track" => {
                        let _ = app.emit_to("main", "tray-next-track", ());
                    }
                    "quit" => {
                        let app_handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(bridge_state) = app_handle.try_state::<ProxyBridgeState>() {
                                let mut bridge = bridge_state.0.write().await;
                                if let Some(b) = bridge.take() {
                                    b.shutdown();
                                }
                            }
                            if let Some(client) = app_handle.try_state::<SoundCloudClient>() {
                                client.shutdown().await;
                            }
                            app_handle.exit(0);
                        });
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(w) = app.get_webview_window("main") {
                            let is_vis = w.is_visible().unwrap_or(false);
                            let is_foc = w.is_focused().unwrap_or(false);
                            if is_vis && is_foc {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                                let _ = w.unminimize();
                                let _ = w.set_focus();
                            }
                        }
                    }
                })
                .build(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            update_discord_rpc,
            clear_discord_rpc,
            get_discord_rpc_status,
            window_action,
            restart_app,
            check_update,
            install_update,
            sc_get_discover,
            sc_get_stream,
            sc_search,
            sc_get_library,
            sc_get_playlist,
            sc_get_track,
            sc_toggle_like,
            sc_resolve_stream,
            sc_clear_stream_cache,
            sc_login,
            sc_login_with_token,
            sc_logout,
            sc_get_me,
            sc_get_user_tracks,
            sc_add_track_to_playlist,
            sc_create_playlist,
            sc_get_track_detail,
            sc_get_track_comments,
            sc_post_track_comment,
            sc_update_profile,
            sc_upload_profile_image,
            sc_get_user_profile,
            sc_toggle_follow,
            test_proxy,
            log_frontend_error,
            sc_frontend_ready,
            open_external_url,
        ])
        .run(tauri::generate_context!())
        .expect("error while running soundcloud-desktop application");
}

#[cfg(test)]
mod tests {
    use super::{find_widevine_cdm_in_roots, parse_version_tuple, stage_widevine_if_needed};
    use std::fs;

    #[test]
    fn test_parse_version_tuple() {
        assert_eq!(parse_version_tuple("158.0.4370.45"), Some(vec![158, 0, 4370, 45]));
        assert!(parse_version_tuple("158.0.1000.0") > parse_version_tuple("158.0.900.0"));
        assert_eq!(parse_version_tuple("SetupMetrics"), None);
        assert_eq!(parse_version_tuple(""), None);
    }

    #[test]
    fn test_find_and_stage_newest_widevine_cdm() {
        let base = std::env::temp_dir().join(format!("scdesktop_wv_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);

        let spaced_root = base.join("Program Files (x86)").join("EdgeWebView");
        for (ver, valid) in [("157.0.999.1", true), ("158.0.4370.45", true), ("159.0.1.0", false)] {
            let wv_dir = spaced_root.join(ver).join("WidevineCdm");
            let dll_dir = wv_dir.join("_platform_specific").join("win_x64");
            fs::create_dir_all(&dll_dir).expect("create dll dir");
            fs::write(dll_dir.join("widevinecdm.dll"), ver.as_bytes()).expect("write dll");
            fs::write(dll_dir.join("widevinecdm.dll.sig"), b"sig").expect("write sig");
            if valid {
                fs::write(wv_dir.join("manifest.json"), b"{}").expect("write manifest");
            }
        }

        let found = find_widevine_cdm_in_roots(&[spaced_root]).expect("should find newest valid dll");
        assert!(found.to_string_lossy().contains("158.0.4370.45"));

        let stage_base = base.join("appdata_no_spaces");
        let staged = stage_widevine_if_needed(&found, Some(&stage_base))
            .expect("should stage spaced path into app_local_data_dir/widevine");
        assert!(staged.ends_with(std::path::Path::new("widevine").join("widevinecdm.dll")));
        assert!(staged.is_file());
        assert!(staged.parent().expect("parent").join("widevinecdm.dll.sig").is_file());
        assert!(staged.parent().expect("parent").join("manifest.json").is_file());
        assert!(!staged.to_string_lossy().chars().any(char::is_whitespace));

        let _ = fs::remove_dir_all(&base);
    }
}

