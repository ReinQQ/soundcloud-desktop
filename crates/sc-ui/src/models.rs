//! Lightweight UI models parsed from `sc-core` JSON payloads plus formatting utilities.

use sc_audio::TrackInfo;
use serde_json::Value;
use std::time::Duration;

/// Maximum raw local image file size accepted for profile avatar/banner uploads (5 MiB).
pub const MAX_PROFILE_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// Lightweight track DTO held in shelves, search results, library lists, and queue views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiTrack {
    /// SoundCloud numeric track ID.
    pub id: u64,
    /// Display title.
    pub title: String,
    /// Uploader or artist name.
    pub artist: String,
    /// Uploader numeric SoundCloud user ID if available.
    pub author_id: Option<u64>,
    /// Track duration in milliseconds.
    pub duration_ms: u64,
    /// High-res (`-t500x500`) artwork URL if available.
    pub artwork_url: Option<String>,
    /// SoundCloud permalink URL.
    pub permalink_url: Option<String>,
    /// Waveform JSON URL for interactive scrubbing.
    pub waveform_url: Option<String>,
}

impl UiTrack {
    /// Converts this UI DTO into an audio-engine [`TrackInfo`].
    #[must_use]
    pub fn to_track_info(&self) -> TrackInfo {
        TrackInfo {
            id: self.id,
            title: self.title.clone(),
            artist: self.artist.clone(),
            permalink_url: self.permalink_url.clone(),
            artwork_url: self.artwork_url.clone(),
            waveform_url: self.waveform_url.clone(),
            duration: (self.duration_ms > 0).then(|| Duration::from_millis(self.duration_ms)),
        }
    }

    /// Reconstructs a UI track DTO from a [`TrackInfo`].
    #[must_use]
    pub fn from_track_info(info: &TrackInfo) -> Self {
        Self {
            id: info.id,
            title: info.title.clone(),
            artist: info.artist.clone(),
            author_id: None,
            duration_ms: info
                .duration
                .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64),
            artwork_url: info.artwork_url.clone(),
            permalink_url: info.permalink_url.clone(),
            waveform_url: info.waveform_url.clone(),
        }
    }
}

/// Lightweight playlist DTO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiPlaylist {
    /// Numeric ID or system-playlist URN string.
    pub id_or_urn: String,
    /// Numeric ID if this is a user playlist (used for add-to-playlist).
    pub numeric_id: Option<i64>,
    /// Playlist title.
    pub title: String,
    /// Owner/creator display name.
    pub owner: String,
    /// Owner numeric SoundCloud user ID if available.
    pub owner_id: Option<u64>,
    /// Number of tracks.
    pub track_count: usize,
    /// Known track IDs embedded in the playlist response (used for membership badges).
    pub track_ids: Vec<u64>,
    /// False for compact responses with missing or partial membership.
    pub track_ids_complete: bool,
    /// High-res artwork URL if available.
    pub artwork_url: Option<String>,
}

impl UiPlaylist {
    /// Only ordinary numeric playlists owned by the current account are editable.
    pub fn editable_id(&self, user: Option<u64>) -> Option<i64> {
        self.numeric_id.filter(|id| {
            user.is_some() && self.owner_id == user && self.id_or_urn.parse::<i64>() == Ok(*id)
        })
    }
}

/// Track comment rendered in `TrackDetailView` and pinned on the interactive waveform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiComment {
    /// Numeric comment ID.
    pub id: u64,
    /// Comment text body.
    pub body: String,
    /// Track timestamp offset in milliseconds, when attached.
    pub timestamp_ms: Option<u64>,
    /// Optional raw creation timestamp string.
    pub created_at: Option<String>,
    /// Comment author numeric user ID.
    pub author_id: Option<u64>,
    /// Comment author display name.
    pub author_username: String,
    /// Comment author avatar URL.
    pub author_avatar_url: Option<String>,
}

/// Full track detail model rendered in `TrackDetailView`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiTrackDetail {
    /// Core track fields.
    pub track: UiTrack,
    /// Track description text.
    pub description: String,
    /// Formatted release/created date (`YYYY-MM-DD`).
    pub release_date: Option<String>,
    /// Play count.
    pub playback_count: u64,
    /// Like count.
    pub likes_count: u64,
    /// Repost count.
    pub reposts_count: u64,
    /// Total comment count reported by SoundCloud.
    pub comment_count: u64,
    /// Parsed genre + tag pills.
    pub tags: Vec<String>,
    /// Artist avatar URL.
    pub author_avatar_url: Option<String>,
    /// Loaded comments (sorted by newest or timestamp as returned).
    pub comments: Vec<UiComment>,
}

/// Full user profile model rendered in `ProfileView`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiUserProfileDetail {
    /// Numeric SoundCloud user ID.
    pub id: u64,
    /// Display username.
    pub username: String,
    /// Full name (`first_name last_name`).
    pub full_name: String,
    /// Editable first name.
    pub first_name: String,
    /// Editable last name.
    pub last_name: String,
    /// Editable city.
    pub city: String,
    /// Editable country.
    pub country: String,
    /// Bio/description.
    pub description: String,
    /// Avatar URL (`-t500x500`).
    pub avatar_url: Option<String>,
    /// Banner visual URL if configured.
    pub banner_url: Option<String>,
    /// Whether the account has a SoundCloud verified badge.
    pub verified: bool,
    /// Follower count.
    pub followers_count: u64,
    /// Following count.
    pub followings_count: u64,
    /// Uploaded track count.
    pub track_count: u64,
    /// Uploaded tracks.
    pub tracks: Vec<UiTrack>,
    /// Public/created playlists.
    pub playlists: Vec<UiPlaylist>,
    /// Liked tracks.
    pub likes: Vec<UiTrack>,
    /// Whether the signed-in user currently follows this profile.
    pub is_following: bool,
}

/// Lightweight artist/user DTO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiArtist {
    /// Numeric SoundCloud user ID.
    pub id: u64,
    /// Display username.
    pub username: String,
    /// Avatar URL (`-t500x500` when upgraded).
    pub avatar_url: Option<String>,
    /// Follower count.
    pub followers: u64,
}

/// Authenticated user summary rendered in the titlebar account pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserProfile {
    /// Numeric SoundCloud user ID.
    pub id: u64,
    /// Display username.
    pub username: String,
    /// Avatar URL.
    pub avatar_url: Option<String>,
}

/// Card item displayed inside a horizontal Discover shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfItem {
    /// Playable track card.
    Track(UiTrack),
    /// Openable playlist card.
    Playlist(UiPlaylist),
}

impl ShelfItem {
    /// Display title.
    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Track(t) => &t.title,
            Self::Playlist(p) => &p.title,
        }
    }

    /// Secondary subtitle (artist or owner).
    #[must_use]
    pub fn subtitle(&self) -> &str {
        match self {
            Self::Track(t) => &t.artist,
            Self::Playlist(p) => &p.owner,
        }
    }

    /// Artwork URL, if present.
    #[must_use]
    pub fn artwork_url(&self) -> Option<&str> {
        match self {
            Self::Track(t) => t.artwork_url.as_deref(),
            Self::Playlist(p) => p.artwork_url.as_deref(),
        }
    }
}

/// Named horizontal shelf on the Home/Discover screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverShelf {
    /// Shelf title.
    pub title: String,
    /// Cards rendered horizontally.
    pub items: Vec<ShelfItem>,
}

/// Categorized results returned by search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchResults {
    /// Matching tracks.
    pub tracks: Vec<UiTrack>,
    /// Matching playlists.
    pub playlists: Vec<UiPlaylist>,
    /// Matching artists/users.
    pub artists: Vec<UiArtist>,
}

/// Upgrades SoundCloud thumbnail URLs (`-large`, `-t67x67`, `-t120x120`, etc.) to crisp `-t500x500`.
#[must_use]
pub fn upgrade_artwork_url(url: &str) -> String {
    let mut out = url.to_string();
    for token in [
        "-large.",
        "-badge.",
        "-small.",
        "-tiny.",
        "-mini.",
        "-t67x67.",
        "-t120x120.",
        "-t200x200.",
        "-t300x300.",
    ] {
        if out.contains(token) {
            out = out.replace(token, "-t500x500.");
        }
    }
    out
}

/// Truncates `text` safely on UTF-8 character boundaries to at most `max_chars` characters,
/// appending an ellipsis (`…`) when shortened.
#[must_use]
pub fn truncate_ellipsis(text: &str, max_chars: usize) -> String {
    let clean = text.trim();
    if max_chars == 0 {
        return String::new();
    }
    let count = clean.chars().count();
    if count <= max_chars {
        return clean.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let kept: String = clean.chars().take(max_chars - 1).collect();
    format!("{}…", kept.trim_end())
}

fn non_empty_artwork(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.contains("default_avatar"))
        .map(upgrade_artwork_url)
}

/// Parses a [`UiTrack`] from a SoundCloud JSON track object.
#[must_use]
pub fn parse_track(val: &Value) -> Option<UiTrack> {
    let obj = val.get("track").filter(|v| v.is_object()).unwrap_or(val);
    let id = obj.get("id").and_then(Value::as_u64)?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Untitled")
        .to_string();
    let artist = obj
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .unwrap_or("SoundCloud")
        .to_string();
    let author_id = obj
        .get("user")
        .and_then(|u| u.get("id"))
        .and_then(Value::as_u64)
        .or_else(|| obj.get("user_id").and_then(Value::as_u64));
    let duration_ms = obj.get("duration").and_then(Value::as_u64).unwrap_or(0);
    let artwork_url = non_empty_artwork(obj, "artwork_url").or_else(|| {
        obj.get("user")
            .and_then(|u| non_empty_artwork(u, "avatar_url"))
    });
    let permalink_url = obj
        .get("permalink_url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let waveform_url = obj
        .get("waveform_url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Some(UiTrack {
        id,
        title,
        artist,
        author_id,
        duration_ms,
        artwork_url,
        permalink_url,
        waveform_url,
    })
}

/// Parses a [`UiPlaylist`] from a SoundCloud playlist or system-playlist object.
#[must_use]
pub fn parse_playlist(val: &Value) -> Option<UiPlaylist> {
    let obj = val.get("playlist").filter(|v| v.is_object()).unwrap_or(val);
    let numeric_id = obj
        .get("id")
        .and_then(Value::as_i64)
        .filter(|&n| n > 0 && obj["kind"] != "system-playlist");
    let id_or_urn = obj
        .get("urn")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("soundcloud:system-playlists:"))
        .map(str::to_owned)
        .or_else(|| numeric_id.map(|id| id.to_string()))
        .or_else(|| {
            obj.get("urn")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Playlist")
        .to_string();
    let owner = obj
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .unwrap_or("SoundCloud")
        .to_string();
    let owner_id = obj
        .get("user")
        .and_then(|u| u.get("id"))
        .and_then(Value::as_u64)
        .or_else(|| obj.get("user_id").and_then(Value::as_u64));
    let track_ids: Vec<u64> = obj
        .get("tracks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("id").and_then(Value::as_u64).or_else(|| t.as_u64()))
                .collect()
        })
        .unwrap_or_default();
    let track_count = obj
        .get("track_count")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
        .max(track_ids.len());
    let artwork_url = non_empty_artwork(obj, "artwork_url")
        .or_else(|| non_empty_artwork(obj, "computed_artwork_url"))
        .or_else(|| non_empty_artwork(obj, "calculated_artwork_url"))
        .or_else(|| {
            obj.get("tracks")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter().find_map(|t| {
                        non_empty_artwork(t, "artwork_url")
                            .or_else(|| t.get("user").and_then(|u| non_empty_artwork(u, "avatar_url")))
                    })
                })
        })
        .or_else(|| obj.get("user").and_then(|u| non_empty_artwork(u, "avatar_url")));

    Some(UiPlaylist {
        id_or_urn,
        numeric_id,
        title,
        owner,
        owner_id,
        track_count,
        track_ids_complete: obj["track_count"].as_u64() == Some(track_ids.len() as u64)
            && track_ids.iter().all(|id| *id != 0),
        track_ids,
        artwork_url,
    })
}

/// Parses a [`UiArtist`] from a SoundCloud user object.
#[must_use]
pub fn parse_artist(val: &Value) -> Option<UiArtist> {
    let id = val.get("id").and_then(Value::as_u64)?;
    let username = val
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("Artist")
        .to_string();
    let avatar_url = non_empty_artwork(val, "avatar_url");
    let followers = val
        .get("followers_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(UiArtist {
        id,
        username,
        avatar_url,
        followers,
    })
}

/// Parses a [`UserProfile`] from `/me`.
#[must_use]
pub fn parse_user_profile(val: &Value) -> Option<UserProfile> {
    let id = val.get("id").and_then(Value::as_u64)?;
    let username = val
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("User")
        .to_string();
    let avatar_url = non_empty_artwork(val, "avatar_url");
    Some(UserProfile {
        id,
        username,
        avatar_url,
    })
}

fn parse_discover_track(item: &Value) -> Option<UiTrack> {
    parse_track(item).filter(|t| {
        t.id != 0
            && !(t.title.trim().eq_ignore_ascii_case("Untitled")
                && (t.artist.trim().is_empty() || t.artist.trim().eq_ignore_ascii_case("SoundCloud"))
                && t.artwork_url.is_none())
    })
}

/// Parses SoundCloud `mixed-selections` (or fallback track search) into discover shelves.
#[must_use]
pub fn parse_discover_shelves(val: &Value) -> Vec<DiscoverShelf> {
    let Some(collection) = val.get("collection").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut shelves = Vec::new();
    let mut loose_tracks = Vec::new();

    for entry in collection {
        if let Some(items_arr) = entry
            .get("items")
            .and_then(|i| i.get("collection").or(Some(i)))
            .and_then(Value::as_array)
        {
            let title = entry
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Featured")
                .to_string();
            let mut items = Vec::new();
            let mut seen_tracks = std::collections::HashSet::new();
            let mut seen_playlists = std::collections::HashSet::new();
            for item in items_arr {
                let kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
                let is_playlist = kind == "playlist"
                    || kind == "system-playlist"
                    || item.get("tracks").is_some();
                if is_playlist {
                    if let Some(pl) = parse_playlist(item)
                        && seen_playlists.insert(pl.id_or_urn.clone())
                    {
                        items.push(ShelfItem::Playlist(pl));
                    }
                } else if let Some(track) = parse_discover_track(item)
                    && seen_tracks.insert(track.id)
                {
                    items.push(ShelfItem::Track(track));
                }
            }
            if !items.is_empty() {
                shelves.push(DiscoverShelf { title, items });
            }
        } else if let Some(track) = parse_discover_track(entry)
            && !loose_tracks.iter().any(|it| matches!(it, ShelfItem::Track(t) if t.id == track.id))
        {
            loose_tracks.push(ShelfItem::Track(track));
        }
    }

    if !loose_tracks.is_empty() {
        shelves.push(DiscoverShelf {
            title: "Top tracks".to_string(),
            items: loose_tracks,
        });
    }
    shelves
}

/// Returns `true` when `url` is missing or points to a SoundCloud owner avatar fallback
/// rather than a dedicated playlist/track cover artwork.
#[must_use]
pub fn is_avatar_or_missing_artwork(url: Option<&str>) -> bool {
    match url.map(str::trim) {
        None | Some("") => true,
        Some(u) => u.contains("/avatars-"),
    }
}

/// Cross-references playlist stubs in `shelves` against full `library_playlists` (by `id_or_urn`
/// or `numeric_id`) and replaces missing or avatar-fallback covers with real playlist artwork.
/// Returns any newly applied artwork URLs that should be fetched.
pub fn hydrate_shelf_playlist_artwork(
    shelves: &mut [DiscoverShelf],
    library_playlists: &[UiPlaylist],
) -> Vec<String> {
    if shelves.is_empty() || library_playlists.is_empty() {
        return Vec::new();
    }
    let mut updated_urls = Vec::new();
    for shelf in shelves.iter_mut() {
        for item in &mut shelf.items {
            let ShelfItem::Playlist(pl) = item else {
                continue;
            };
            let Some(lib_pl) = library_playlists.iter().find(|cand| {
                cand.id_or_urn == pl.id_or_urn
                    || (cand.numeric_id.is_some() && cand.numeric_id == pl.numeric_id)
            }) else {
                continue;
            };
            if pl.track_count == 0 && lib_pl.track_count > 0 {
                pl.track_count = lib_pl.track_count;
            }
            if let Some(ref lib_art) = lib_pl.artwork_url
                && !lib_art.trim().is_empty()
                && ((is_avatar_or_missing_artwork(pl.artwork_url.as_deref())
                    && !is_avatar_or_missing_artwork(Some(lib_art.as_str())))
                    || pl.artwork_url.is_none())
            {
                pl.artwork_url = Some(lib_art.clone());
                if !updated_urls.contains(lib_art) {
                    updated_urls.push(lib_art.clone());
                }
            }
        }
    }
    updated_urls
}

/// Parses a SoundCloud feed page into playable tracks and optional `next_href` cursor.
#[must_use]
pub fn parse_stream_page(val: &Value) -> (Vec<UiTrack>, Option<String>) {
    let tracks = val
        .get("collection")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_track).collect())
        .unwrap_or_default();
    let next_href = val
        .get("next_href")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    (tracks, next_href)
}

/// Parses a single [`UiComment`] from a SoundCloud comment object.
#[must_use]
pub fn parse_comment(val: &Value) -> Option<UiComment> {
    let id = val.get("id").and_then(Value::as_u64)?;
    let body = val
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if body.is_empty() {
        return None;
    }
    let timestamp_ms = val.get("timestamp").and_then(Value::as_u64);
    let created_at = val
        .get("created_at")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(10).collect());
    let user = val.get("user");
    let author_id = user.and_then(|u| u.get("id")).and_then(Value::as_u64);
    let author_username = user
        .and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .unwrap_or("Listener")
        .to_string();
    let author_avatar_url = user.and_then(|u| non_empty_artwork(u, "avatar_url"));
    Some(UiComment {
        id,
        body,
        timestamp_ms,
        created_at,
        author_id,
        author_username,
        author_avatar_url,
    })
}

/// Parses a collection of SoundCloud comments.
#[must_use]
pub fn parse_comments(val: &Value) -> Vec<UiComment> {
    val.get("collection")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_comment).collect())
        .unwrap_or_default()
}

/// Splits a SoundCloud `tag_list` string (handling quoted multi-word tags) into unique pills.
#[must_use]
pub fn parse_tag_list(raw: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                if !in_quotes && !current.trim().is_empty() {
                    tags.push(current.trim().to_string());
                    current.clear();
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.trim().is_empty() {
                    tags.push(current.trim().to_string());
                    current.clear();
                }
            }
            c => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        tags.push(current.trim().to_string());
    }
    tags
}

/// Parses a full [`UiTrackDetail`] from `/tracks/{id}` and optional `/tracks/{id}/comments`.
#[must_use]
pub fn parse_track_detail(track_json: &Value, comments_json: Option<&Value>) -> Option<UiTrackDetail> {
    let track = parse_track(track_json)?;
    let description = track_json
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let release_date = track_json
        .get("release_date")
        .or_else(|| track_json.get("display_date"))
        .or_else(|| track_json.get("created_at"))
        .and_then(Value::as_str)
        .filter(|s| s.len() >= 10)
        .map(|s| s.chars().take(10).collect());
    let playback_count = track_json
        .get("playback_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let likes_count = track_json
        .get("likes_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reposts_count = track_json
        .get("reposts_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let comment_count = track_json
        .get("comment_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut tags = Vec::new();
    if let Some(genre) = track_json
        .get("genre")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        tags.push(genre.to_string());
    }
    if let Some(raw_tags) = track_json.get("tag_list").and_then(Value::as_str) {
        for tag in parse_tag_list(raw_tags) {
            if !tags.iter().any(|existing| existing.eq_ignore_ascii_case(&tag)) {
                tags.push(tag);
            }
            if tags.len() >= 12 {
                break;
            }
        }
    }
    let author_avatar_url = track_json
        .get("user")
        .and_then(|u| non_empty_artwork(u, "avatar_url"));
    let comments = comments_json.map(parse_comments).unwrap_or_default();

    Some(UiTrackDetail {
        track,
        description,
        release_date,
        playback_count,
        likes_count,
        reposts_count,
        comment_count: comment_count.max(comments.len() as u64),
        tags,
        author_avatar_url,
        comments,
    })
}

/// Parses a full [`UiUserProfileDetail`] from `sc_core::SoundCloudClient::get_user_profile`.
#[must_use]
pub fn parse_user_profile_detail(val: &Value) -> Option<UiUserProfileDetail> {
    let user = val.get("user").filter(|v| v.is_object()).unwrap_or(val);
    let id = user.get("id").and_then(Value::as_u64)?;
    let username = user
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("Artist")
        .to_string();
    let first_name = user
        .get("first_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let last_name = user
        .get("last_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let full_name = user
        .get("full_name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{first_name} {last_name}").trim().to_string());
    let city = user
        .get("city")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let country = user
        .get("country")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let description = user
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let avatar_url = non_empty_artwork(user, "avatar_url");
    let banner_url = user
        .get("visuals")
        .and_then(|v| v.get("visuals"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("visual_url"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let verified = user
        .get("verified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let followers_count = user
        .get("followers_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let followings_count = user
        .get("followings_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let track_count = user
        .get("track_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let tracks = val
        .get("tracks")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_track).collect())
        .unwrap_or_default();
    let playlists = val
        .get("playlists")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_playlist).collect())
        .unwrap_or_default();
    let likes = val
        .get("likes")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_track).collect())
        .unwrap_or_default();
    let is_following = val
        .get("is_following")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Some(UiUserProfileDetail {
        id,
        username,
        full_name,
        first_name,
        last_name,
        city,
        country,
        description,
        avatar_url,
        banner_url,
        verified,
        followers_count,
        followings_count,
        track_count,
        tracks,
        playlists,
        likes,
        is_following,
    })
}

/// Formats large counters concisely (`42`, `1.2K`, `3.4M`).
#[must_use]
pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Rewrites or prepends the scheme on a draft proxy URL when the user clicks a protocol pill.
#[must_use]
pub fn rewrite_proxy_scheme(raw: &str, scheme: &str) -> String {
    let trimmed = raw.trim();
    let target = scheme.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return format!("{target}://");
    }
    if let Some((_old, rest)) = trimmed.split_once("://") {
        format!("{target}://{rest}")
    } else {
        format!("{target}://{trimmed}")
    }
}

/// Encodes bounded local image bytes into a `data:image/...;base64,...` payload for upload.
///
/// # Errors
///
/// Returns an error message if the file exceeds [`MAX_PROFILE_IMAGE_BYTES`] or is empty.
pub fn encode_image_data_url(bytes: &[u8], extension: &str) -> Result<String, String> {
    use base64::Engine;
    if bytes.is_empty() {
        return Err("Selected image file is empty.".to_string());
    }
    if bytes.len() > MAX_PROFILE_IMAGE_BYTES {
        return Err("Image exceeds the 5 MB upload limit.".to_string());
    }
    let mime = match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/jpeg",
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{encoded}"))
}

/// Parses combined search JSON into categorized [`SearchResults`].
#[must_use]
pub fn parse_search_results(val: &Value) -> SearchResults {
    let tracks = val
        .get("tracks")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_track).collect())
        .unwrap_or_default();
    let playlists = val
        .get("playlists")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_playlist).collect())
        .unwrap_or_default();
    let artists = val
        .get("users")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_artist).collect())
        .unwrap_or_default();
    SearchResults {
        tracks,
        playlists,
        artists,
    }
}

/// Formats a [`Duration`] as `MM:SS` (or `H:MM:SS` for long mixes).
#[must_use]
pub fn format_duration(dur: Duration) -> String {
    let total_secs = dur.as_secs();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Formats a byte count concisely (`0 B`, `420 KB`, `14.2 MB`, `1.25 GB`).
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Computes a muted dominant accent RGB color from decoded RGBA artwork pixels.
#[must_use]
pub fn extract_muted_accent_rgb(rgba: &[u8]) -> [f32; 3] {
    let mut r_sum = 0.0_f64;
    let mut g_sum = 0.0_f64;
    let mut b_sum = 0.0_f64;
    let mut weight_sum = 0.0_f64;

    // Sample every 16th pixel for negligible CPU cost.
    for px in rgba.as_chunks::<4>().0.iter().step_by(16) {
        let a = f64::from(px[3]) / 255.0;
        if a < 0.5 {
            continue;
        }
        let r = f64::from(px[0]) / 255.0;
        let g = f64::from(px[1]) / 255.0;
        let b = f64::from(px[2]) / 255.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = if max_c > 0.01 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // Favor moderately saturated mid-tones over harsh whites or flat blacks.
        let w = (0.15 + sat * 1.8) * (1.0 - (lum - 0.45).abs()).max(0.15);
        r_sum += r * w;
        g_sum += g * w;
        b_sum += b * w;
        weight_sum += w;
    }

    if weight_sum <= 0.0 {
        return [0.55, 0.14, 0.19];
    }
    let avg_r = (r_sum / weight_sum) as f32;
    let avg_g = (g_sum / weight_sum) as f32;
    let avg_b = (b_sum / weight_sum) as f32;
    // Soften toward neutral dark slate so ambient glow never overwhelms text contrast.
    [
        (avg_r * 0.72 + 0.08).clamp(0.05, 0.85),
        (avg_g * 0.72 + 0.06).clamp(0.05, 0.85),
        (avg_b * 0.72 + 0.09).clamp(0.05, 0.85),
    ]
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d <= 1e-5 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-5);
    let h = if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    ]
}

fn hue_distance_deg(a: f32, b: f32) -> f32 {
    let diff = (a - b).abs().rem_euclid(360.0);
    diff.min(360.0 - diff)
}

fn tune_cover_stop(rgb: [f32; 3], light_min: f32, light_max: f32, sat_min: f32) -> [f32; 3] {
    let (h, s, l) = rgb_to_hsl(rgb[0], rgb[1], rgb[2]);
    if s < 0.09 {
        return hsl_to_rgb(220.0, 0.14, l.clamp(0.62, 0.78));
    }
    hsl_to_rgb(h, s.clamp(sat_min, 0.90), l.clamp(light_min, light_max))
}

/// Extracts a high-contrast, tasteful 2-color gradient `(start_rgb, end_rgb)` from decoded RGBA
/// track artwork pixels using lightweight downsampled hue-bucket quantization.
///
/// Guarantees readable luminance/saturation against AMOLED (`#000000`) and Dark Gray (`#131316`).
#[must_use]
pub fn extract_cover_gradient(rgba: &[u8]) -> ([f32; 3], [f32; 3]) {
    const FALLBACK: ([f32; 3], [f32; 3]) = (
        [1.0, 55.0 / 255.0, 95.0 / 255.0],
        [224.0 / 255.0, 30.0 / 255.0, 55.0 / 255.0],
    );
    let pixels = rgba.as_chunks::<4>().0;
    if pixels.is_empty() {
        return FALLBACK;
    }

    // Target ~768 sampled pixels regardless of artwork dimensions.
    let stride = (pixels.len() / 768).max(1);
    let mut hue_bins = [(0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64); 12];
    let mut neutral_sum = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);

    for px in pixels.iter().step_by(stride) {
        if px[3] < 128 {
            continue;
        }
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        let (h, s, l) = rgb_to_hsl(r, g, b);
        if s < 0.12 || !(0.06..=0.95).contains(&l) {
            let nw = (1.0 - (l - 0.5).abs()).max(0.1) as f64;
            neutral_sum.0 += f64::from(r) * nw;
            neutral_sum.1 += f64::from(g) * nw;
            neutral_sum.2 += f64::from(b) * nw;
            neutral_sum.3 += nw;
            continue;
        }
        let bin = ((h / 30.0).floor() as usize).min(11);
        let mid_bonus = (1.0 - (l - 0.52).abs() * 1.4).max(0.18);
        let weight = f64::from((0.25 + s * 2.2) * mid_bonus);
        hue_bins[bin].0 += f64::from(r) * weight;
        hue_bins[bin].1 += f64::from(g) * weight;
        hue_bins[bin].2 += f64::from(b) * weight;
        hue_bins[bin].3 += weight;
    }

    let mut ranked: Vec<(f64, [f32; 3], f32)> = hue_bins
        .iter()
        .filter(|b| b.3 > 0.0)
        .map(|&(rs, gs, bs, w)| {
            let rgb = [(rs / w) as f32, (gs / w) as f32, (bs / w) as f32];
            let (h, _, _) = rgb_to_hsl(rgb[0], rgb[1], rgb[2]);
            (w, rgb, h)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));

    let Some(&(top_w, primary_raw, primary_h)) = ranked.first() else {
        if neutral_sum.3 > 0.0 {
            let avg = [
                (neutral_sum.0 / neutral_sum.3) as f32,
                (neutral_sum.1 / neutral_sum.3) as f32,
                (neutral_sum.2 / neutral_sum.3) as f32,
            ];
            let (_, _, l) = rgb_to_hsl(avg[0], avg[1], avg[2]);
            let base_l = l.clamp(0.58, 0.76);
            return (
                hsl_to_rgb(215.0, 0.16, (base_l + 0.08).min(0.84)),
                hsl_to_rgb(235.0, 0.22, (base_l - 0.10).max(0.46)),
            );
        }
        return FALLBACK;
    };

    let start = tune_cover_stop(primary_raw, 0.54, 0.70, 0.58);

    // Prefer a distinct secondary hue (>= 36 deg apart) with meaningful visual presence.
    let secondary_opt = ranked
        .iter()
        .skip(1)
        .find(|&&(w, _, h)| w >= top_w * 0.14 && hue_distance_deg(primary_h, h) >= 36.0)
        .map(|&(_, rgb, _)| tune_cover_stop(rgb, 0.46, 0.64, 0.54));

    let end = match secondary_opt {
        Some(sec) => sec,
        None => {
            let (h, s, l) = rgb_to_hsl(start[0], start[1], start[2]);
            hsl_to_rgb(
                (h + 28.0).rem_euclid(360.0),
                (s * 0.94).clamp(0.50, 0.88),
                (l - 0.10).clamp(0.44, 0.62),
            )
        }
    };

    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_handles_minutes_and_hours() {
        assert_eq!(format_duration(Duration::from_secs(0)), "00:00");
        assert_eq!(format_duration(Duration::from_secs(125)), "02:05");
        assert_eq!(format_duration(Duration::from_secs(3661)), "1:01:01");
    }

    #[test]
    fn extract_accent_stays_muted_and_bounded() {
        let pixels = [250u8, 36, 60, 255].repeat(256);
        let [r, g, b] = extract_muted_accent_rgb(&pixels);
        assert!(r > g && r > b);
        assert!((0.05..=0.85).contains(&r));
    }

    #[test]
    fn extract_cover_gradient_produces_distinct_contrast_safe_stops() {
        // Two-tone cover: electric blue + warm orange halves.
        let mut two_tone = Vec::with_capacity(512 * 4);
        for _ in 0..300 {
            two_tone.extend_from_slice(&[35, 130, 240, 255]);
        }
        for _ in 0..212 {
            two_tone.extend_from_slice(&[255, 110, 20, 255]);
        }
        let (start, end) = extract_cover_gradient(&two_tone);
        assert!(start[2] > start[0]); // blue dominant start
        assert!(end[0] > end[2]); // orange secondary end

        // Very dark monochromatic cover must still lift to legible lightness on AMOLED.
        let dark = [15u8, 12, 22, 255].repeat(256);
        let (ds, de) = extract_cover_gradient(&dark);
        let (_, _, ls) = rgb_to_hsl(ds[0], ds[1], ds[2]);
        let (_, _, le) = rgb_to_hsl(de[0], de[1], de[2]);
        assert!(ls >= 0.45 && le >= 0.42);

        // Empty artwork falls back cleanly without NaN.
        let (fs, fe) = extract_cover_gradient(&[]);
        assert!(fs.iter().all(|v| v.is_finite()));
        assert!(fe.iter().all(|v| v.is_finite()));

        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(15 * 1024 * 1024), "15.0 MB");
    }

    #[test]
    fn discover_filters_placeholder_stubs_but_keeps_real_untitled_tracks() {
        let shelves = parse_discover_shelves(&serde_json::json!({"collection": [
            {"title":"Recently Played","items":{"collection":[
                {"id": 1}, {"track":{"id":2,"title":"Untitled"}},
                {"id":3,"title":"Untitled","user":{"username":"Artist"}}
            ]}},
            {"id":4}
        ]}));
        assert_eq!(shelves.len(), 1);
        assert!(matches!(shelves[0].items.as_slice(), [ShelfItem::Track(t)] if t.id == 3));
    }

    #[test]
    fn membership_requires_owner_and_complete_track_ids() -> Result<(), &'static str> {
        let mut pl = parse_playlist(&serde_json::json!({
            "id":1, "user_id":9, "track_count":3, "tracks":[{"id":2}]
        }))
        .ok_or("missing playlist")?;
        assert!(!pl.track_ids_complete);
        assert_eq!(pl.editable_id(Some(9)), Some(1));
        assert_eq!(pl.editable_id(Some(8)), None);
        assert_eq!(pl.editable_id(None), None);
        pl.id_or_urn = "soundcloud:system-playlists:123".into();
        assert_eq!(pl.editable_id(Some(9)), None);
        Ok(())
    }

    #[test]
    fn parse_discover_handles_shelves_and_fallback_tracks() {
        let json = serde_json::json!({
            "collection": [{
                "title": "Trending",
                "items": {
                    "collection": [{
                        "kind": "track",
                        "id": 7,
                        "title": "Night Drive",
                        "duration": 180000,
                        "user": { "username": "Synth" },
                        "artwork_url": "https://i1.sndcdn.com/art-large.jpg"
                    }]
                }
            }]
        });
        let shelves = parse_discover_shelves(&json);
        assert_eq!(shelves.len(), 1);
        assert_eq!(shelves[0].title, "Trending");
        assert_eq!(
            shelves[0].items[0].artwork_url(),
            Some("https://i1.sndcdn.com/art-t500x500.jpg")
        );
    }

    #[test]
    fn parse_tag_list_handles_quotes_and_spaces() {
        let tags = parse_tag_list(r#"synthwave "night drive" ambient "deep house""#);
        assert_eq!(tags, vec!["synthwave", "night drive", "ambient", "deep house"]);
    }

    #[test]
    fn rewrite_proxy_scheme_preserves_credentials_and_host() {
        assert_eq!(
            rewrite_proxy_scheme("socks5://user:p@ss@127.0.0.1:1080", "http"),
            "http://user:p@ss@127.0.0.1:1080"
        );
        assert_eq!(
            rewrite_proxy_scheme("127.0.0.1:8080", "socks5"),
            "socks5://127.0.0.1:8080"
        );
        assert_eq!(rewrite_proxy_scheme("", "https"), "https://");
    }

    #[test]
    fn encode_image_data_url_enforces_size_limit() {
        assert!(encode_image_data_url(&[], "png").is_err());
        let ok = encode_image_data_url(b"\x89PNG", "png");
        assert!(ok.is_ok_and(|s| s.starts_with("data:image/png;base64,")));
        let oversized = vec![0u8; MAX_PROFILE_IMAGE_BYTES + 1];
        assert!(encode_image_data_url(&oversized, "jpg").is_err());
    }

    #[test]
    fn format_count_uses_compact_suffixes() {
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(1_500), "1.5K");
        assert_eq!(format_count(2_350_000), "2.4M");
    }

    #[test]
    fn upgrade_artwork_url_upgrades_all_small_soundcloud_variants() {
        assert_eq!(
            upgrade_artwork_url("https://i1.sndcdn.com/art-t120x120.jpg"),
            "https://i1.sndcdn.com/art-t500x500.jpg"
        );
        assert_eq!(
            upgrade_artwork_url("https://i1.sndcdn.com/art-t67x67.png"),
            "https://i1.sndcdn.com/art-t500x500.png"
        );
        assert_eq!(
            upgrade_artwork_url("https://i1.sndcdn.com/art-large.jpg"),
            "https://i1.sndcdn.com/art-t500x500.jpg"
        );
    }

    #[test]
    fn truncate_ellipsis_is_utf8_safe_for_cyrillic_and_emoji() {
        assert_eq!(truncate_ellipsis("Short", 10), "Short");
        assert_eq!(truncate_ellipsis("Tomorrow's Rap Hits: The Lookout", 22), "Tomorrow's Rap Hits:…");
        assert_eq!(truncate_ellipsis("Привет мир 🎵🎶 трек", 12), "Привет мир…");
        assert_eq!(truncate_ellipsis("你好世界音乐播放", 5), "你好世界…");
    }

    #[test]
    fn parse_discover_shelves_dedupes_duplicate_playlists_and_tracks() {
        let payload = serde_json::json!({
            "collection": [{
                "title": "Recently Played",
                "items": {
                    "collection": [
                        { "kind": "playlist", "id": 100, "title": "Pl A", "user": { "username": "u" } },
                        { "kind": "playlist", "id": 100, "title": "Pl A dup", "user": { "username": "u" } },
                        { "kind": "playlist", "id": 200, "title": "Pl B", "user": { "username": "u" } },
                        { "kind": "track", "id": 300, "title": "Tr A", "duration": 1000, "user": { "username": "u" } },
                        { "kind": "track", "id": 300, "title": "Tr A dup", "duration": 1000, "user": { "username": "u" } }
                    ]
                }
            }]
        });
        let shelves = parse_discover_shelves(&payload);
        assert_eq!(shelves.len(), 1);
        assert_eq!(shelves[0].items.len(), 3);
    }

    #[test]
    fn hydrate_shelf_playlist_artwork_replaces_avatar_fallback_with_real_cover() {
        let mut shelves = vec![DiscoverShelf {
            title: "Recently Played".to_string(),
            items: vec![
                ShelfItem::Playlist(UiPlaylist {
                    id_or_urn: "2343391569".to_string(),
                    numeric_id: Some(2343391569),
                    title: "temni prince".to_string(),
                    owner: "owner".to_string(),
                    owner_id: Some(1),
                    track_count: 0,
                    track_ids: Vec::new(),
                    track_ids_complete: false,
                    artwork_url: Some("https://i1.sndcdn.com/avatars-abc-t500x500.jpg".to_string()),
                }),
                ShelfItem::Playlist(UiPlaylist {
                    id_or_urn: "999".to_string(),
                    numeric_id: Some(999),
                    title: "Has Real Cover".to_string(),
                    owner: "owner".to_string(),
                    owner_id: Some(1),
                    track_count: 5,
                    track_ids: Vec::new(),
                    track_ids_complete: false,
                    artwork_url: Some("https://i1.sndcdn.com/artworks-keep-t500x500.jpg".to_string()),
                }),
            ],
        }];
        let library = vec![
            UiPlaylist {
                id_or_urn: "2343391569".to_string(),
                numeric_id: Some(2343391569),
                title: "temni prince".to_string(),
                owner: "owner".to_string(),
                owner_id: Some(1),
                track_count: 81,
                track_ids: Vec::new(),
                track_ids_complete: false,
                artwork_url: Some("https://i1.sndcdn.com/artworks-real-t500x500.jpg".to_string()),
            },
            UiPlaylist {
                id_or_urn: "999".to_string(),
                numeric_id: Some(999),
                title: "Has Real Cover".to_string(),
                owner: "owner".to_string(),
                owner_id: Some(1),
                track_count: 5,
                track_ids: Vec::new(),
                track_ids_complete: false,
                artwork_url: Some("https://i1.sndcdn.com/avatars-worse-t500x500.jpg".to_string()),
            },
        ];

        let updated = hydrate_shelf_playlist_artwork(&mut shelves, &library);
        assert_eq!(
            updated,
            vec!["https://i1.sndcdn.com/artworks-real-t500x500.jpg".to_string()]
        );
        match &shelves[0].items[0] {
            ShelfItem::Playlist(pl) => {
                assert_eq!(
                    pl.artwork_url.as_deref(),
                    Some("https://i1.sndcdn.com/artworks-real-t500x500.jpg")
                );
                assert_eq!(pl.track_count, 81);
            }
            ShelfItem::Track(_) => panic!("expected playlist"),
        }
        match &shelves[0].items[1] {
            ShelfItem::Playlist(pl) => {
                assert_eq!(
                    pl.artwork_url.as_deref(),
                    Some("https://i1.sndcdn.com/artworks-keep-t500x500.jpg")
                );
            }
            ShelfItem::Track(_) => panic!("expected playlist"),
        }
    }
}
