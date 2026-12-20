//! CLI smoke test for `sc-core` + `sc-audio`.
//!
//! Usage:
//!   cargo run -p sc-audio --example smoke_play -- <track_id_or_query> [--play-secs N] [--seek-secs N] [--list-devices]

use sc_audio::{list_output_devices, AudioEngine, PlayerCommand, PlayerEvent, TrackInfo};
use sc_core::{
    default_settings_path, probe_ytdlp, redact_proxy_url, AppSettings, ResolvedStream,
    SoundCloudClient, StreamUnavailableReason,
};
use std::sync::{Arc, RwLock};
use std::time::Duration;

fn parse_track_info(val: &serde_json::Value) -> Option<TrackInfo> {
    let id = val.get("id").and_then(|v| v.as_u64())?;
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Track")
        .to_string();
    let artist = val
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(|v| v.as_str())
        .unwrap_or("SoundCloud")
        .to_string();
    let permalink_url = val
        .get("permalink_url")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let artwork_url = val
        .get("artwork_url")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let waveform_url = val
        .get("waveform_url")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let duration = val
        .get("duration")
        .and_then(|v| v.as_u64())
        .map(Duration::from_millis);

    Some(TrackInfo {
        id,
        title,
        artist,
        permalink_url,
        artwork_url,
        waveform_url,
        duration,
    })
}

fn stream_variant_name(stream: &ResolvedStream) -> &'static str {
    match stream {
        ResolvedStream::ProgressiveMp3 { .. } => "ProgressiveMp3",
        ResolvedStream::HlsMp3 { .. } => "HlsMp3",
        ResolvedStream::HlsAacFmp4 { .. } => "HlsAacFmp4",
        ResolvedStream::DrmProtected { .. } => "DrmProtected",
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let mut query_parts = Vec::new();
    let mut play_secs: u64 = 5;
    let mut seek_secs: Option<u64> = None;
    let mut queue_ids: Option<Vec<u64>> = None;
    let mut force_fallback = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list-devices" => {
                for dev in list_output_devices() {
                    println!("device: {dev}");
                }
                return Ok(());
            }
            "--fallback" => {
                force_fallback = true;
            }
            "--play-secs" => {
                if let Some(v) = args.next() {
                    play_secs = v.parse::<u64>().unwrap_or(5);
                }
            }
            "--seek-secs" => {
                if let Some(v) = args.next() {
                    seek_secs = v.parse::<u64>().ok();
                }
            }
            "--queue" => {
                if let Some(v) = args.next() {
                    let ids: Vec<u64> = v
                        .split(',')
                        .filter_map(|s| s.trim().parse::<u64>().ok())
                        .collect();
                    if !ids.is_empty() {
                        queue_ids = Some(ids);
                    }
                }
            }
            other => query_parts.push(other.to_string()),
        }
    }

    if queue_ids.is_none() && query_parts.is_empty() {
        eprintln!(
            "Usage: cargo run -p sc-audio --example smoke_play -- (<track_id_or_query> | --queue id1,id2,...) [--play-secs N] [--seek-secs N] [--list-devices]"
        );
        std::process::exit(2);
    }

    let settings_path = default_settings_path();
    let mut settings = match settings_path.as_deref() {
        Some(path) => match AppSettings::load_from_path(path) {
            Ok(s) => {
                println!(
                    "Loaded settings from {} (proxy_enabled={}, has_token={}, ytdlp_fallback={})",
                    path.display(),
                    s.proxy_enabled,
                    s.oauth_token.is_some(),
                    s.ytdlp_fallback_enabled
                );
                let _ = redact_proxy_url(&s.proxy_url);
                s
            }
            Err(e) => {
                eprintln!("Warning: could not load {}: {e}; using defaults", path.display());
                AppSettings::default()
            }
        },
        None => AppSettings::default(),
    };
    if force_fallback {
        settings.ytdlp_fallback_enabled = true;
        let st = probe_ytdlp();
        println!(
            "yt-dlp probe: available={} version={:?}",
            st.available, st.version
        );
    }

    let token = settings.oauth_token.clone();
    let settings_arc = Arc::new(RwLock::new(settings));
    let sc_client = SoundCloudClient::new(Arc::clone(&settings_arc), settings_path)?;

    if let Some(ids) = queue_ids {
        let mut tracks = Vec::new();
        for id in ids {
            let json = sc_client.get_track(id, token.as_deref()).await?;
            let tr = parse_track_info(&json).ok_or("track metadata missing numeric id")?;
            println!("Queued: {} — {} (id={})", tr.artist, tr.title, tr.id);
            tracks.push(tr);
        }
        let engine = AudioEngine::start(sc_client, settings_arc)?;
        let mut events = engine.subscribe_events();
        engine.play_queue(tracks, 0).await?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(play_secs.max(8));
        let mut skips = 0u32;
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(250), events.recv()).await {
                Ok(Ok(PlayerEvent::Buffering { track })) => {
                    println!("Event::Buffering id={} title={}", track.id, track.title);
                }
                Ok(Ok(PlayerEvent::DrmBlocked {
                    track,
                    category,
                    reason,
                    ..
                })) => {
                    skips += 1;
                    println!("Event::DrmBlocked id={} ({category:?}): {reason} -> sending Next", track.id);
                    if skips >= 5 {
                        break;
                    }
                    engine.send(PlayerCommand::Next).await?;
                }
                Ok(Ok(PlayerEvent::Playing {
                    track,
                    position,
                    duration,
                    is_alt_source,
                    alt_label,
                })) => {
                    let tag = if is_alt_source {
                        format!(" [{}]", alt_label.as_deref().unwrap_or("ALT"))
                    } else {
                        String::new()
                    };
                    println!(
                        "Event::Playing{tag} id={} pos={:.1}s / {:.1}s",
                        track.id,
                        position.as_secs_f64(),
                        duration.as_secs_f64()
                    );
                }
                Ok(Ok(PlayerEvent::PositionTick {
                    position,
                    duration,
                    audio_level,
                })) => {
                    println!(
                        "Event::PositionTick pos={:.1}s / {:.1}s level={audio_level:.2}",
                        position.as_secs_f64(),
                        duration.as_secs_f64()
                    );
                }
                Ok(Ok(PlayerEvent::Error { track, message })) => {
                    eprintln!("Event::Error track={:?} msg={message}", track.map(|t| t.id));
                    break;
                }
                Ok(Ok(PlayerEvent::Stopped)) => {
                    println!("Event::Stopped");
                    break;
                }
                Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {}
            }
        }
        engine.send(PlayerCommand::Stop).await?;
        println!("Queue skip smoke test finished cleanly.");
        return Ok(());
    }

    let query = query_parts.join(" ").trim().to_string();

    let track_json = if let Ok(track_id) = query.parse::<u64>() {
        sc_client.get_track(track_id, token.as_deref()).await?
    } else {
        let search_res = sc_client
            .search(&query, Some("tracks"), token.as_deref())
            .await?;
        search_res
            .get("collection")
            .and_then(|c| c.as_array())
            .and_then(|arr| arr.first())
            .cloned()
            .ok_or("no tracks matched search query")?
    };

    let track = parse_track_info(&track_json).ok_or("track metadata missing numeric id")?;
    println!("Track: {} — {} (id={})", track.artist, track.title, track.id);

    let resolved = sc_client
        .resolve_stream(track.id, token.as_deref())
        .await?;
    println!("ResolvedStream: {}", stream_variant_name(&resolved));

    let allow_fallback_here = settings_arc
        .read()
        .ok()
        .is_some_and(|s| s.ytdlp_fallback_enabled);
    if let ResolvedStream::DrmProtected {
        permalink_url,
        category,
        reason,
        ..
    } = &resolved
    {
        println!("Unavailable ({category:?}): {reason}");
        if let Some(url) = permalink_url {
            println!("Open externally: {url}");
        }
        if !(*category == StreamUnavailableReason::WidevineDrm && allow_fallback_here) {
            return Ok(());
        }
        println!("Attempting opt-in yt-dlp audio fallback via AudioEngine...");
    }

    let engine = AudioEngine::start(sc_client, settings_arc)?;
    let mut events = engine.subscribe_events();
    engine.play(track.clone()).await?;

    let mut last_print = std::time::Instant::now();
    let buffering_deadline = tokio::time::Instant::now() + Duration::from_secs(50);
    let mut play_deadline: Option<tokio::time::Instant> = None;
    let mut seek_done = false;
    let mut finish_deadline: Option<tokio::time::Instant> = None;

    loop {
        if let Some(deadline) = finish_deadline
            && tokio::time::Instant::now() >= deadline
        {
            break;
        }
        if play_deadline.is_none() && tokio::time::Instant::now() >= buffering_deadline {
            eprintln!("Timed out waiting for playback to start (25s).");
            break;
        }
        if !seek_done
            && let Some(deadline) = play_deadline
            && tokio::time::Instant::now() >= deadline
        {
            let target = seek_secs
                .map(Duration::from_secs)
                .unwrap_or_else(|| {
                    track
                        .duration
                        .map(|d| d / 2)
                        .unwrap_or_else(|| Duration::from_secs(15))
                });
            println!("\nSeeking to {:.1}s...", target.as_secs_f64());
            engine.send(PlayerCommand::Seek(target)).await?;
            seek_done = true;
            finish_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(3));
        }

        match tokio::time::timeout(Duration::from_millis(250), events.recv()).await {
            Ok(Ok(PlayerEvent::PositionTick {
                position,
                duration,
                ..
            })) => {
                if play_deadline.is_none() {
                    play_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(play_secs));
                }
                if last_print.elapsed() >= Duration::from_millis(500) {
                    last_print = std::time::Instant::now();
                    println!(
                        "  pos={:.1}s / {:.1}s",
                        position.as_secs_f64(),
                        duration.as_secs_f64()
                    );
                }
            }
            Ok(Ok(PlayerEvent::Playing {
                position,
                duration,
                is_alt_source,
                alt_label,
                ..
            })) => {
                if play_deadline.is_none() {
                    play_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(play_secs));
                }
                let tag = if is_alt_source {
                    format!(" [{}]", alt_label.as_deref().unwrap_or("ALT"))
                } else {
                    String::new()
                };
                println!(
                    "Playing{tag} is_alt_source={is_alt_source} at {:.1}s / {:.1}s",
                    position.as_secs_f64(),
                    duration.as_secs_f64()
                );
            }
            Ok(Ok(PlayerEvent::DrmBlocked {
                permalink_url,
                category,
                reason,
                ..
            })) => {
                println!("Blocked during playback ({category:?}): {reason} ({permalink_url:?})");
                break;
            }
            Ok(Ok(PlayerEvent::Error { message, .. })) => {
                eprintln!("Playback error: {message}");
                break;
            }
            Ok(Ok(PlayerEvent::Ended { .. })) => {
                println!("Track ended.");
                break;
            }
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {}
        }
    }

    engine.send(PlayerCommand::Stop).await?;
    println!("Smoke test finished cleanly.");
    Ok(())
}
