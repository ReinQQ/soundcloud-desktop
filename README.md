# SoundCloud Desktop (`v0.3.3`)

Pure native Rust desktop client for SoundCloud built with `iced 0.14.0` (`wgpu`), `symphonia`, `cpal`, and `reqwest` — **zero WebView2** and **zero Node.js runtime**.

## Architecture

- **`crates/sc-core`**: SoundCloud API v2 client (`client_id` extraction, single-flight stream resolution, DataDome detection, `get_me_checked`), atomic `settings.json` persistence, multi-protocol proxy validation & credential redaction, bounded LRU + disk media/waveform cache, Discord Rich Presence IPC worker, opt-in `yt-dlp` fallback resolver & SHA-256-verified updater, safe legacy artifact cleanup, and GitHub Releases update checker.
- **`crates/sc-audio`**: Low-latency pure-Rust audio engine using `symphonia` (`mp3`, `aac`, `isomp4`, `opt-simd`), `cpal`, and lock-free `ringbuf`. Supports Progressive MP3, HLS MP3, and HLS fMP4/AAC with bounded `.m3u8` parsing, lookahead prefetch, accurate seeking, expired signed-URL recovery, `AltBufferedSource` instant in-memory seeking for `ALT` tracks, and zero-CPU pause gating.
- **`crates/sc-ui`**: Frameless native desktop GUI (`soundcloud-desktop.exe`) using `iced 0.14.0` (`wgpu` default, optional `renderer-tiny-skia`), embedded `Unbounded` + `JetBrains Mono` fonts, tiered LRU artwork caching (`96` / `256` / `500` px), GPU `canvas` waveform scrubber with comment pins, ambient cover glow, native Windows 11 DWM rounded corners & themed border, Windows SMTC (`souvlaki`), and system tray (`tray-icon`).

## Features (`v0.3.3`)

- **Single instance on Windows** — Launching the app again restores the existing window, including from the tray.
- **Playlist editing** — Use the track’s plus button to toggle membership in your own playlists. Unchecking removes all copies. The trash button in an owned playlist removes only the selected row.
- **Themes, Gradient Palettes & Custom Backgrounds:** True `#000000` **`AMOLED`** and **`Dark Gray`** base surfaces with unified 2-color **`AccentGradient`** themes (**SoundCloud Media Kit** palettes, Coral-Red default, and **`Adaptive Cover Glow`** extracted from track artwork), dynamic header logo + Windows taskbar/window/tray icons matching the active gradient, custom `PNG`/`JPG`/`WebP` and animated `GIF`/`WebP` backgrounds (bounded memory/frame caps, one-shot blur, dim scrim, panel opacity, and optional ambient glow), and a passthrough 6-pointed crystalline **Snow** overlay defaulting to **`Light`**.
- **Motion & Mini-Player:** Smooth eased route, modal, drawer, popover, toggle, and card-hover transitions plus a compact always-on-top **`Mini-Player`** (`Ctrl+M`, smooth animated window bounds with work-area clamping and full restoration) — all keeping strict **0 Hz / ~0% idle CPU** when paused, settled, minimized, or hidden in tray.
- **Playback, Equalizer, Visualizer & Queue:** Progressive MP3, HLS MP3, and HLS fMP4/AAC playback, lock-free post-DSP **5-band biquad EQ** popover (`E` in the player dock) with presets & **Volume Normalization**, live PCM audio visualizer (`Minimal Bars` / `Player Glow`), shuffle/repeat, output device selection (`cpal`), interactive waveform scrubber, and upgraded **Queue & History** drawer (`Up Next` reordering, `History`, and **Save Queue as Playlist**).
- **Navigation & Views:** `Home` discover shelves (with cover hydration for stub playlists), paginated `Feed`, `Library` (`Likes` / `Playlists`), `Search` (`Ctrl+K`) with `Tracks` / `Playlists` / `Artists` tabs, `CollectionDetailView` (`Play All` / `Shuffle`), `TrackDetailView` (stats, tags, waveform comment pins, comment composer), and `ProfileView` (`Follow / Following`, inline `Edit Profile` with local avatar/banner picker).
- **Shortcuts & Global Hotkeys:** `?` shortcuts cheatsheet, `Back`/`Forward` (`XButton1`/`XButton2`, `Alt+Left`/`Alt+Right`), `Ctrl+K` (Search), `Ctrl+,` (Settings with search filter & Cache Manager), `Ctrl+M` (Mini-Player), `Q` (Queue), `E` (Equalizer popover), `Space` (Play/Pause), `Left`/`Right` (seek ±5s), `Up`/`Down` (volume ±5%), `Esc` (close overlay), plus toggleable Windows **Global Hotkeys** (`Ctrl+Alt+Space`/`←`/`→`/`L`).
- **Playlists:** Add tracks from any view, queue, or player dock; search filter, already-included checkmarks, and inline `+ New Playlist` creation.
- **Multi-Protocol Proxy & Privacy:** `HTTP`, `HTTPS`, `SOCKS4`/`SOCKS4A`, `SOCKS5`/`SOCKS5H` proxy routing (including special characters in passwords) with live 3-step `Test Proxy` verification, automatic `datadome` `Set-Cookie` rotation, proxy-scoped fast `ALT` (`yt-dlp`) start, hot reload without restart, credential redaction across UI/logs, and a capped rotating redacted log file at `%LOCALAPPDATA%\io.github.reinqq.soundcloud\app.log`.
- **Desktop Integrations & Verified Self-Updater:** Discord Rich Presence (`ActivityType::Listening`, clears immediately on pause/stop/exit), Windows SMTC media keys, minimize-to-tray close interception with clean `Quit` teardown, **1-click SHA-256-verified self-updater** (`Update Now` verifying GitHub Release `SHA256SUMS.txt` before atomic swap-and-relaunch), and automatic safe cleanup of legacy v0.1.x–v0.2.x files on startup.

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

For confirmed `WidevineDrm` tracks only (never `RegionBlocked` or `Go+`), Windows builds include an opt-in audio-only fallback powered by official [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) (Unlicense). Release archives bundle SHA-256-verified `yt-dlp.exe` alongside `soundcloud-desktop.exe` (never committed to git), and you can toggle, download, or update it anytime inside **Settings → PLAYBACK** (verified via official GitHub `SHA2-256SUMS` before atomic install). The installer and update checker try GitHub directly before falling back to the active proxy. An in-app install takes priority over the bundled copy. When active, playback routes through your configured proxy, shows a muted **`ALT`** badge, and caches the track in memory for instant seeking.

## Build & Verify

Requirements: Rust 1.92+ (Windows x64 recommended; no Node.js or WebView2 required).

```powershell
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p sc-ui --locked
```

Output binary: `target/release/soundcloud-desktop.exe`.

Tagging `v*` (e.g. `v0.3.3`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to lint, test, build the Windows x64 binary, fetch and SHA-256-verify official `yt-dlp.exe`, package the portable `.zip` archive, generate `SHA256SUMS.txt`, and publish the GitHub Release.

## License

Licensed under the [MIT License](LICENSE).
