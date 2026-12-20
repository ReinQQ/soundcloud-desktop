# SoundCloud Desktop (`v0.3.0`)

Pure native Rust desktop client for SoundCloud built with `iced 0.14.0` (`wgpu`), `symphonia`, `cpal`, and `reqwest` — **zero WebView2** and **zero Node.js runtime**.

## Architecture

- **`crates/sc-core`**: SoundCloud API v2 client (`client_id` extraction, single-flight stream resolution, DataDome detection, `get_me_checked`), atomic `settings.json` persistence, multi-protocol proxy validation & credential redaction, bounded LRU + disk media/waveform cache, Discord Rich Presence IPC worker, opt-in `yt-dlp` fallback resolver & SHA-256-verified updater, safe legacy artifact cleanup, and GitHub Releases update checker.
- **`crates/sc-audio`**: Low-latency pure-Rust audio engine using `symphonia` (`mp3`, `aac`, `isomp4`, `opt-simd`), `cpal`, and lock-free `ringbuf`. Supports Progressive MP3, HLS MP3, and HLS fMP4/AAC with bounded `.m3u8` parsing, lookahead prefetch, accurate seeking, expired signed-URL recovery, `AltBufferedSource` instant in-memory seeking for `ALT` tracks, and zero-CPU pause gating.
- **`crates/sc-ui`**: Frameless native desktop GUI (`soundcloud-desktop.exe`) using `iced 0.14.0` (`wgpu` default, optional `renderer-tiny-skia`), embedded `Unbounded` + `JetBrains Mono` fonts, tiered LRU artwork caching (`96` / `256` / `500` px), GPU `canvas` waveform scrubber with comment pins, ambient cover glow, native Windows 11 DWM rounded corners & themed border, Windows SMTC (`souvlaki`), and system tray (`tray-icon`).

## Features (`v0.3.0`)

- **Themes, Typography & Motion:** True `#000000` **`AMOLED`** (including modals, popovers, toasts, and queue drawer) and **`Dark Gray`** themes, `Unbounded` + `JetBrains Mono` typography, smooth gated motion animations that drop to **0 Hz / ~0% idle CPU** when paused, settled, or hidden in tray, and native Windows 11 DWM rounded corners with a theme-matched border.
- **Playback & Queue:** Progressive MP3, HLS MP3, and HLS fMP4/AAC playback, shuffle/repeat, volume & mute, output device selection (`cpal`), interactive audio-reactive waveform scrubber, and clipped slide-out Queue Drawer.
- **Navigation & Views:** `Home` discover shelves (with cover hydration for stub playlists), paginated `Feed`, `Library` (`Likes` / `Playlists`), `Search` (`Ctrl+K`) with `Tracks` / `Playlists` / `Artists` tabs, `CollectionDetailView` (`Play All` / `Shuffle`), `TrackDetailView` (stats, tags, waveform comment pins, comment composer), and `ProfileView` (`Follow / Following`, inline `Edit Profile` with local avatar/banner picker).
- **Navigation History & Shortcuts:** `Back`/`Forward` (`XButton1`/`XButton2`, `Alt+Left`/`Alt+Right`), `Ctrl+K` (Search), `Ctrl+,` (Settings), `Space` (Play/Pause when unfocused), `Left`/`Right` (seek ±5s), `Up`/`Down` (volume ±5%), `Esc` (close overlay).
- **Playlists:** Add tracks from any view, queue, or player dock; search filter, already-included checkmarks, and inline `+ New Playlist` creation.
- **Multi-Protocol Proxy & Privacy:** `HTTP`, `HTTPS`, `SOCKS4`/`SOCKS4A`, `SOCKS5`/`SOCKS5H` proxy routing (including special characters in passwords) with live 3-step `Test Proxy` verification, hot reload without restart, credential redaction across UI/logs, and a capped rotating redacted log file at `%LOCALAPPDATA%\io.github.reinqq.soundcloud\app.log`.
- **Desktop Integrations & Upgrade Cleanup:** Discord Rich Presence (`ActivityType::Listening`, clears immediately on pause/stop/exit), Windows SMTC media keys, minimize-to-tray close interception with clean `Quit` teardown, GitHub Releases update indicator, and automatic safe cleanup of legacy v0.1.x–v0.2.x WebView2/Widevine/staging files on startup (preserving `settings.json`, `yt-dlp.exe`, `app.log`, and `.v2.json` caches).

## Authentication (`oauth_token`)

1. Sign in to `https://soundcloud.com` in your desktop browser.
2. Open Developer Tools (`F12`) → **Application** (or **Storage**) → **Cookies** → `https://soundcloud.com`.
3. Copy the `oauth_token` cookie value (`HttpOnly`).
4. Click **Sign In** in the titlebar, paste `oauth_token`, and click **Connect**.

Tokens are verified against `/me`, persisted atomically to `settings.json`, and cleared only on a confirmed explicit HTTP 401 after refreshing `client_id` — never on proxy, network, 403/DataDome, 407, 429, or 5xx errors.

### Optional `datadome` Cookie (Playlist Edits Over Datacenter Proxies)

If likes, comments, or playlist edits return `HTTP 403 DataDome` (common on datacenter proxy exit IPs), copy the `datadome` cookie value from your browser (`F12` → **Cookies** → `https://soundcloud.com`) and paste it into **Settings → Advanced (DataDome cookie)**. Prefixes like `datadome=`, quotes, and trailing `;` attributes are normalized automatically.

## Widevine DRM & Optional `yt-dlp` Fallback

SoundCloud Go+ / Widevine DRM-encrypted tracks (`SAMPLE-AES` / `ctr-encrypted-hls` / `cbc-encrypted-hls`) cannot be decrypted natively. By default, they are skipped cleanly with a `DRM` badge and one-click **Open in browser**.

For confirmed `WidevineDrm` tracks only (never `RegionBlocked` or `Go+`), Windows builds include an opt-in audio-only fallback powered by official [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) (Unlicense). Release archives bundle SHA-256-verified `yt-dlp.exe` alongside `soundcloud-desktop.exe` (never committed to git), and you can toggle, download, or update it anytime inside **Settings → PLAYBACK** (verified via official GitHub `SHA2-256SUMS` before atomic install). When active, playback routes through your configured proxy, shows a muted **`ALT`** badge, and caches the track in memory for instant seeking.

## Build & Verify

Requirements: Rust 1.92+ (Windows x64 recommended; no Node.js or WebView2 required).

```powershell
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p sc-ui --locked
```

Output binary: `target/release/soundcloud-desktop.exe`.

Tagging `v*` (e.g. `v0.3.0`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to lint, test, build the Windows x64 binary, fetch and SHA-256-verify official `yt-dlp.exe`, package the portable `.zip` archive, generate `SHA256SUMS.txt`, and publish the GitHub Release.

## License

Licensed under the [MIT License](LICENSE).
