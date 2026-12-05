//! Public Spotify and YouTube / YouTube Music playlist importer (no API keys required),
//! plus fuzzy matching of remote tracks against the user's local library.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rustygrade_core::split_artists;
use serde_json::{Value, json};
use thiserror::Error;

use crate::artwork_lookup::normalize::{collapse_spaces, normalize_for_match};

const REMOTE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REMOTE_BODY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONTINUATION_PAGES: usize = 10;
const MAX_REMOTE_TRACKS: usize = 1000;
const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePlaylistSource {
    Spotify,
    YouTubeMusic,
}

impl RemotePlaylistSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spotify => "SPOTIFY",
            Self::YouTubeMusic => "YOUTUBE MUSIC",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPlaylistUrl {
    pub source: RemotePlaylistSource,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemotePlaylist {
    pub source: RemotePlaylistSource,
    pub name: String,
    pub tracks: Vec<RemoteTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalTrackRef {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchedRemoteTrack {
    pub remote_title: String,
    pub remote_artist: String,
    pub local_track_id: String,
    pub local_title: String,
    pub local_artist: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteMatchReport {
    pub matched: Vec<MatchedRemoteTrack>,
    pub unmatched: Vec<RemoteTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlaylistImportError {
    #[error("Paste a public Spotify or YouTube / YouTube Music playlist URL.")]
    InvalidUrl,
    #[error("Playlist not found or is private. Make sure it is set to Public.")]
    NotFoundOrPrivate,
    #[error("No tracks were found in this playlist.")]
    EmptyPlaylist,
    #[error("Network error while fetching playlist.")]
    Network,
    #[error("Could not parse the playlist response.")]
    Parse,
}

fn is_valid_spotify_id(id: &str) -> bool {
    (10..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn is_valid_youtube_list_id(id: &str) -> bool {
    (8..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Parses a Spotify or YouTube / YouTube Music playlist URL (or `spotify:playlist:<id>` URI).
/// Only allows official Spotify and YouTube hosts.
pub fn parse_playlist_url(raw: &str) -> Result<ParsedPlaylistUrl, PlaylistImportError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PlaylistImportError::InvalidUrl);
    }
    if let Some(rest) = trimmed.strip_prefix("spotify:playlist:") {
        let id = rest.split(['?', '#', ':']).next().unwrap_or("").trim();
        if is_valid_spotify_id(id) {
            return Ok(ParsedPlaylistUrl {
                source: RemotePlaylistSource::Spotify,
                id: id.to_owned(),
            });
        }
        return Err(PlaylistImportError::InvalidUrl);
    }

    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or(PlaylistImportError::InvalidUrl)?;
    let (authority, path_and_query) = match without_scheme.find(['/', '?', '#']) {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, ""),
    };
    let host = authority
        .split('@')
        .next_back()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    let (path, query) = match path_and_query.split_once('#') {
        Some((before_frag, _)) => before_frag,
        None => path_and_query,
    }
    .split_once('?')
    .unwrap_or((
        path_and_query.split('#').next().unwrap_or(""),
        "",
    ));

    if host == "open.spotify.com" || host == "play.spotify.com" {
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if let Some(pos) = segments.iter().position(|&s| s == "playlist")
            && let Some(&id) = segments.get(pos + 1)
            && is_valid_spotify_id(id)
        {
            return Ok(ParsedPlaylistUrl {
                source: RemotePlaylistSource::Spotify,
                id: id.to_owned(),
            });
        }
        return Err(PlaylistImportError::InvalidUrl);
    }

    if matches!(
        host.as_str(),
        "music.youtube.com" | "www.youtube.com" | "youtube.com" | "m.youtube.com" | "youtu.be"
    ) {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("list=") {
                let id = val.trim();
                if is_valid_youtube_list_id(id) {
                    return Ok(ParsedPlaylistUrl {
                        source: RemotePlaylistSource::YouTubeMusic,
                        id: id.to_owned(),
                    });
                }
            }
        }
        return Err(PlaylistImportError::InvalidUrl);
    }

    Err(PlaylistImportError::InvalidUrl)
}

fn build_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(REMOTE_TIMEOUT))
        .https_only(true)
        .max_redirects(3)
        .http_status_as_error(false)
        .user_agent(BROWSER_UA)
        .build()
        .new_agent()
}

/// Fetches a public Spotify or YouTube / YouTube Music playlist. Blocking.
pub fn fetch_remote_playlist(raw_url: &str) -> Result<RemotePlaylist, PlaylistImportError> {
    let parsed = parse_playlist_url(raw_url)?;
    let agent = build_agent();
    match parsed.source {
        RemotePlaylistSource::Spotify => fetch_spotify_playlist(&agent, &parsed.id),
        RemotePlaylistSource::YouTubeMusic => fetch_youtube_playlist(&agent, &parsed.id),
    }
}

fn fetch_spotify_playlist(
    agent: &ureq::Agent,
    id: &str,
) -> Result<RemotePlaylist, PlaylistImportError> {
    let url = format!("https://open.spotify.com/embed/playlist/{id}");
    let mut resp = agent
        .get(&url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .call()
        .map_err(|_| PlaylistImportError::Network)?;
    match resp.status().as_u16() {
        200 => {}
        401 | 403 | 404 => return Err(PlaylistImportError::NotFoundOrPrivate),
        _ => return Err(PlaylistImportError::Network),
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_REMOTE_BODY_BYTES)
        .read_to_vec()
        .map_err(|_| PlaylistImportError::Network)?;
    let html = String::from_utf8_lossy(&bytes);
    parse_spotify_embed_html(&html)
}

pub(crate) fn parse_spotify_embed_html(html: &str) -> Result<RemotePlaylist, PlaylistImportError> {
    let id_pos = html
        .find(r#"id="__NEXT_DATA__""#)
        .or_else(|| html.find("id='__NEXT_DATA__'"))
        .ok_or(PlaylistImportError::Parse)?;
    let after_id = &html[id_pos..];
    let gt = after_id.find('>').ok_or(PlaylistImportError::Parse)?;
    let rest = &after_id[gt + 1..];
    let end = rest.find("</script>").ok_or(PlaylistImportError::Parse)?;
    let data: Value = serde_json::from_str(rest[..end].trim()).map_err(|_| PlaylistImportError::Parse)?;

    let entity = data
        .pointer("/props/pageProps/state/data/entity")
        .ok_or(PlaylistImportError::NotFoundOrPrivate)?;
    let name = entity
        .get("name")
        .or_else(|| entity.get("title"))
        .and_then(Value::as_str)
        .map(clean_remote_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Spotify Playlist".to_owned());

    let list = entity
        .get("trackList")
        .and_then(Value::as_array)
        .ok_or(PlaylistImportError::NotFoundOrPrivate)?;

    let mut tracks = Vec::with_capacity(list.len().min(MAX_REMOTE_TRACKS));
    for item in list.iter().take(MAX_REMOTE_TRACKS) {
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .map(clean_remote_text)
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let artist = item
            .get("subtitle")
            .and_then(Value::as_str)
            .map(clean_remote_text)
            .unwrap_or_default();
        let duration_s = item
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|&ms| ms > 0.0)
            .map(|ms| ms / 1000.0);
        tracks.push(RemoteTrack {
            title,
            artist,
            album: String::new(),
            duration_s,
        });
    }

    if tracks.is_empty() {
        return Err(PlaylistImportError::EmptyPlaylist);
    }

    Ok(RemotePlaylist {
        source: RemotePlaylistSource::Spotify,
        name,
        tracks,
    })
}

fn post_innertube(
    agent: &ureq::Agent,
    host: &str,
    client_name: &str,
    client_version: &str,
    extra: Value,
) -> Result<Value, PlaylistImportError> {
    let url = format!("https://{host}/youtubei/v1/browse?prettyPrint=false");
    let mut body = json!({
        "context": {
            "client": {
                "clientName": client_name,
                "clientVersion": client_version,
                "hl": "en",
                "gl": "US"
            }
        }
    });
    if let (Some(dst), Some(src)) = (body.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let payload = serde_json::to_vec(&body).map_err(|_| PlaylistImportError::Parse)?;
    let mut resp = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Origin", &format!("https://{host}"))
        .header("Referer", &format!("https://{host}/"))
        .header("Accept-Language", "en-US,en;q=0.9")
        .send(&payload)
        .map_err(|_| PlaylistImportError::Network)?;
    match resp.status().as_u16() {
        200 => {}
        401 | 403 | 404 => return Err(PlaylistImportError::NotFoundOrPrivate),
        _ => return Err(PlaylistImportError::Network),
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_REMOTE_BODY_BYTES)
        .read_to_vec()
        .map_err(|_| PlaylistImportError::Network)?;
    serde_json::from_slice(&bytes).map_err(|_| PlaylistImportError::Parse)
}

fn fetch_youtube_playlist(
    agent: &ureq::Agent,
    list_id: &str,
) -> Result<RemotePlaylist, PlaylistImportError> {
    let browse_id = if list_id.starts_with("VL") {
        list_id.to_owned()
    } else {
        format!("VL{list_id}")
    };
    let first = post_innertube(
        agent,
        "music.youtube.com",
        "WEB_REMIX",
        "1.20240724.00.00",
        json!({ "browseId": browse_id }),
    )?;
    let (mut name, mut tracks, mut next_cont) = parse_ytm_browse_response(&first);
    let mut pages = 0usize;
    let mut seen_conts = HashSet::new();
    while let Some(token) = next_cont
        && pages < MAX_CONTINUATION_PAGES
        && tracks.len() < MAX_REMOTE_TRACKS
        && seen_conts.insert(token.clone())
    {
        pages += 1;
        let Ok(page) = post_innertube(
            agent,
            "music.youtube.com",
            "WEB_REMIX",
            "1.20240724.00.00",
            json!({ "continuation": token }),
        ) else {
            break;
        };
        let (_, more, cont) = parse_ytm_browse_response(&page);
        tracks.extend(more.into_iter().take(MAX_REMOTE_TRACKS - tracks.len()));
        next_cont = cont;
    }

    if tracks.is_empty() {
        // Fallback to standard YouTube browse for non-music YouTube playlists.
        let web = post_innertube(
            agent,
            "www.youtube.com",
            "WEB",
            "2.20240724.00.00",
            json!({ "browseId": browse_id }),
        )?;
        let (web_name, web_tracks) = parse_yt_web_browse_response(&web);
        if name.is_none() {
            name = web_name;
        }
        tracks = web_tracks;
    }

    if tracks.is_empty() {
        return Err(PlaylistImportError::NotFoundOrPrivate);
    }

    Ok(RemotePlaylist {
        source: RemotePlaylistSource::YouTubeMusic,
        name: name.unwrap_or_else(|| "YouTube Music Playlist".to_owned()),
        tracks,
    })
}

fn runs_text(val: &Value) -> String {
    if let Some(simple) = val.get("simpleText").and_then(Value::as_str) {
        return clean_remote_text(simple);
    }
    let Some(runs) = val.get("runs").and_then(Value::as_array) else {
        return String::new();
    };
    let mut out = String::new();
    for r in runs {
        if let Some(t) = r.get("text").and_then(Value::as_str) {
            out.push_str(t);
        }
    }
    clean_remote_text(&out)
}

fn parse_mm_ss_duration(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    match parts.as_slice() {
        [m, sec] => {
            let m: u64 = m.parse().ok()?;
            let sec: u64 = sec.parse().ok()?;
            (sec < 60).then_some((m * 60 + sec) as f64)
        }
        [h, m, sec] => {
            let h: u64 = h.parse().ok()?;
            let m: u64 = m.parse().ok()?;
            let sec: u64 = sec.parse().ok()?;
            (m < 60 && sec < 60).then_some((h * 3600 + m * 60 + sec) as f64)
        }
        _ => None,
    }
}

fn clean_youtube_artist(raw: &str) -> String {
    let trimmed = clean_remote_text(raw);
    let stripped = trimmed
        .strip_suffix(" - Topic")
        .or_else(|| trimmed.strip_suffix(" – Topic"))
        .unwrap_or(&trimmed);
    stripped.trim().to_owned()
}

pub(crate) fn parse_ytm_browse_response(
    root: &Value,
) -> (Option<String>, Vec<RemoteTrack>, Option<String>) {
    fn walk(
        val: &Value,
        title: &mut Option<String>,
        tracks: &mut Vec<RemoteTrack>,
        cont: &mut Option<String>,
    ) {
        match val {
            Value::Object(map) => {
                if title.is_none() {
                    for hdr_key in [
                        "musicResponsiveHeaderRenderer",
                        "musicDetailHeaderRenderer",
                        "musicEditablePlaylistDetailHeaderRenderer",
                    ] {
                        if let Some(hdr) = map.get(hdr_key)
                            && let Some(t) = hdr.get("title")
                        {
                            let txt = runs_text(t);
                            if !txt.is_empty() {
                                *title = Some(txt);
                            }
                        }
                    }
                }
                if let Some(item) = map.get("musicResponsiveListItemRenderer")
                    && let Some(track) = parse_ytm_item(item)
                {
                    tracks.push(track);
                }
                if cont.is_none() {
                    if let Some(token) = map
                        .get("nextContinuationData")
                        .and_then(|d| d.get("continuation"))
                        .and_then(Value::as_str)
                    {
                        *cont = Some(token.to_owned());
                    } else if let Some(token) = map
                        .get("continuationCommand")
                        .and_then(|d| d.get("token"))
                        .and_then(Value::as_str)
                    {
                        *cont = Some(token.to_owned());
                    }
                }
                for v in map.values() {
                    walk(v, title, tracks, cont);
                }
            }
            Value::Array(arr) => {
                for v in arr {
                    walk(v, title, tracks, cont);
                }
            }
            _ => {}
        }
    }

    let mut title = None;
    let mut tracks = Vec::new();
    let mut cont = None;
    walk(root, &mut title, &mut tracks, &mut cont);
    (title, tracks, cont)
}

fn parse_ytm_item(item: &Value) -> Option<RemoteTrack> {
    let cols = item.get("flexColumns").and_then(Value::as_array)?;
    let col_text = |idx: usize| -> String {
        cols.get(idx)
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|r| r.get("text"))
            .map(runs_text)
            .unwrap_or_default()
    };
    let title = col_text(0);
    if title.is_empty() {
        return None;
    }
    let raw_artist = col_text(1);
    let mut duration_s = None;
    let mut artist_parts = Vec::new();
    for seg in raw_artist.split('•') {
        let s = seg.trim();
        if s.is_empty() {
            continue;
        }
        if let Some(d) = parse_mm_ss_duration(s) {
            duration_s = Some(d);
            continue;
        }
        let lower = s.to_ascii_lowercase();
        if lower.ends_with("views") || lower.ends_with("plays") {
            continue;
        }
        artist_parts.push(clean_youtube_artist(s));
    }
    let artist = artist_parts.into_iter().next().unwrap_or_default();
    let album = col_text(2);
    if duration_s.is_none()
        && let Some(fixed) = item.get("fixedColumns").and_then(Value::as_array)
    {
        for fc in fixed {
            if let Some(t) = fc
                .get("musicResponsiveListItemFixedColumnRenderer")
                .and_then(|r| r.get("text"))
                && let Some(d) = parse_mm_ss_duration(&runs_text(t))
            {
                duration_s = Some(d);
                break;
            }
        }
    }
    Some(RemoteTrack {
        title,
        artist,
        album,
        duration_s,
    })
}

pub(crate) fn parse_yt_web_browse_response(root: &Value) -> (Option<String>, Vec<RemoteTrack>) {
    fn walk(val: &Value, title: &mut Option<String>, tracks: &mut Vec<RemoteTrack>) {
        match val {
            Value::Object(map) => {
                if title.is_none()
                    && let Some(meta) = map.get("playlistMetadataRenderer")
                    && let Some(t) = meta.get("title").and_then(Value::as_str)
                {
                    let cleaned = clean_remote_text(t);
                    if !cleaned.is_empty() {
                        *title = Some(cleaned);
                    }
                }
                if let Some(vid) = map.get("playlistVideoRenderer") {
                    let t = vid.get("title").map(runs_text).unwrap_or_default();
                    if !t.is_empty() {
                        let artist = vid
                            .get("shortBylineText")
                            .map(runs_text)
                            .map(|s| clean_youtube_artist(&s))
                            .unwrap_or_default();
                        let duration_s = vid
                            .get("lengthSeconds")
                            .and_then(Value::as_str)
                            .and_then(|s| s.parse::<f64>().ok())
                            .filter(|&d| d > 0.0);
                        tracks.push(RemoteTrack {
                            title: t,
                            artist,
                            album: String::new(),
                            duration_s,
                        });
                    }
                }
                for v in map.values() {
                    walk(v, title, tracks);
                }
            }
            Value::Array(arr) => {
                for v in arr {
                    walk(v, title, tracks);
                }
            }
            _ => {}
        }
    }
    let mut title = None;
    let mut tracks = Vec::new();
    walk(root, &mut title, &mut tracks);
    (title, tracks)
}

fn clean_remote_text(s: &str) -> String {
    let replaced = s.replace('\u{00a0}', " ");
    collapse_spaces(&replaced)
}

/// Strips trailing `(feat. ...)`, `[Official Video]`, `(Remastered ...)`, etc., for matching.
/// Tokenizes bracket contents on word boundaries so words like `(Left Hand)` or `(Clean Bandit)`
/// are never stripped.
fn strip_track_noise(s: &str) -> String {
    const SINGLE_WORDS: &[&str] = &[
        "feat",
        "featuring",
        "ft",
        "official",
        "video",
        "audio",
        "lyric",
        "lyrics",
        "mv",
        "remaster",
        "remastered",
        "hd",
        "hq",
        "4k",
        "topic",
        "visualizer",
        "explicit",
    ];
    let mut out = s.trim().to_owned();
    loop {
        let before = out.clone();
        for (open, close) in [('(', ')'), ('[', ']'), ('（', '）'), ('【', '】')] {
            if out.ends_with(close)
                && let Some(idx) = out.rfind(open)
            {
                let inner = out[idx + open.len_utf8()..out.len() - close.len_utf8()]
                    .to_ascii_lowercase();
                let words: Vec<&str> = inner
                    .split(|ch: char| !ch.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .collect();
                let is_noise = words.iter().any(|w| SINGLE_WORDS.contains(w))
                    || words.windows(2).any(|w| {
                        matches!(
                            w,
                            ["m", "v"]
                                | ["radio", "edit"]
                                | ["single", "version"]
                                | ["album", "version"]
                                | ["clean", "version"]
                                | ["clean", "edit"]
                        )
                    });
                if is_noise {
                    out = out[..idx].trim().to_owned();
                }
            }
        }
        if out == before {
            break;
        }
    }
    out
}

/// Splits `"Artist - Title"` YouTube video titles into `(artist, title)` when unambiguous.
fn split_dash_title(title: &str) -> Option<(&str, &str)> {
    for sep in [" - ", " – ", " — "] {
        if let Some((left, right)) = title.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if !l.is_empty() && !r.is_empty() {
                return Some((l, r));
            }
        }
    }
    None
}

/// True when `needle` appears in `haystack` on space-separated word boundaries.
fn contains_whole_phrase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    if haystack == needle {
        return true;
    }
    let bytes = haystack.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = haystack[search_from..].find(needle) {
        let start = search_from + rel;
        let end = start + needle.len();
        let left_ok = start == 0 || bytes[start - 1] == b' ';
        let right_ok = end == bytes.len() || bytes[end] == b' ';
        if left_ok && right_ok {
            return true;
        }
        search_from = start + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

struct PreparedLocal<'a> {
    track: &'a LocalTrackRef,
    title_norm: String,
    title_clean: String,
    title_clean_len: usize,
    artist_norm: String,
    artist_parts: Vec<String>,
    album_norm: String,
}

fn artist_overlap_score(remote_parts: &[String], local: &PreparedLocal<'_>) -> i32 {
    if remote_parts.is_empty() || local.artist_parts.is_empty() {
        return 0;
    }
    for rp in remote_parts {
        if local.artist_parts.iter().any(|lp| lp == rp) {
            return 45;
        }
    }
    for rp in remote_parts {
        if rp.chars().count() >= 3
            && local.artist_parts.iter().any(|lp| {
                lp.chars().count() >= 3
                    && (contains_whole_phrase(lp, rp) || contains_whole_phrase(rp, lp))
            })
        {
            return 30;
        }
    }
    if !local.artist_norm.is_empty()
        && remote_parts
            .iter()
            .any(|rp| rp.chars().count() >= 3 && contains_whole_phrase(&local.artist_norm, rp))
    {
        return 25;
    }
    0
}

fn score_title(
    remote_raw: &str,
    remote_clean: &str,
    remote_clean_len: usize,
    local: &PreparedLocal<'_>,
) -> (i32, bool) {
    if remote_raw.is_empty() || local.title_norm.is_empty() {
        return (0, false);
    }
    if remote_raw == local.title_norm {
        return (60, false);
    }
    if !remote_clean.is_empty() && !local.title_clean.is_empty() && remote_clean == local.title_clean
    {
        return (54, false);
    }
    let min_len = remote_clean_len.min(local.title_clean_len);
    if min_len >= 5
        && (contains_whole_phrase(&local.title_clean, remote_clean)
            || contains_whole_phrase(remote_clean, &local.title_clean))
    {
        return (34, true);
    }
    (0, false)
}

/// Matches remote tracks against the user's local library tracks.
pub fn match_remote_tracks(
    remote_tracks: &[RemoteTrack],
    local_tracks: &[LocalTrackRef],
) -> RemoteMatchReport {
    let prepared: Vec<PreparedLocal<'_>> = local_tracks
        .iter()
        .map(|track| {
            let title_norm = normalize_for_match(&track.title);
            let title_clean = normalize_for_match(&strip_track_noise(&track.title));
            let title_clean_len = title_clean.chars().count();
            let artist_norm = normalize_for_match(&track.artist);
            let artist_parts = split_artists(&track.artist)
                .into_iter()
                .map(normalize_for_match)
                .filter(|s| !s.is_empty())
                .collect();
            let album_norm = normalize_for_match(&track.album);
            PreparedLocal {
                track,
                title_norm,
                title_clean,
                title_clean_len,
                artist_norm,
                artist_parts,
                album_norm,
            }
        })
        .collect();

    let mut exact_index: HashMap<&str, Vec<usize>> = HashMap::with_capacity(prepared.len());
    for (idx, item) in prepared.iter().enumerate() {
        if !item.title_clean.is_empty() {
            exact_index
                .entry(item.title_clean.as_str())
                .or_default()
                .push(idx);
        }
    }

    let mut matched = Vec::new();
    let mut unmatched = Vec::new();
    let mut used_ids: HashSet<String> = HashSet::new();

    for remote in remote_tracks {
        let r_title_norm = normalize_for_match(&remote.title);
        let r_title_clean = normalize_for_match(&strip_track_noise(&remote.title));
        let r_title_clean_len = r_title_clean.chars().count();
        let mut r_artist_parts: Vec<String> = split_artists(&remote.artist)
            .into_iter()
            .map(normalize_for_match)
            .filter(|s| !s.is_empty())
            .collect();
        let dash = split_dash_title(&remote.title).map(|(a, t)| {
            let dt_clean = normalize_for_match(&strip_track_noise(t));
            let dt_clean_len = dt_clean.chars().count();
            (
                normalize_for_match(a),
                normalize_for_match(t),
                dt_clean,
                dt_clean_len,
            )
        });
        if let Some((dash_artist, _, _, _)) = &dash
            && !dash_artist.is_empty()
            && !r_artist_parts.contains(dash_artist)
        {
            r_artist_parts.push(dash_artist.clone());
        }
        let r_album_norm = normalize_for_match(&remote.album);
        let has_remote_artist = !r_artist_parts.is_empty();

        let evaluate = |cand: &PreparedLocal<'_>| -> Option<i32> {
            if used_ids.contains(&cand.track.id) {
                return None;
            }
            let (mut t_score, mut is_containment) =
                score_title(&r_title_norm, &r_title_clean, r_title_clean_len, cand);
            if let Some((_, dt_raw, dt_clean, dt_clean_len)) = &dash {
                let (ds, dc) = score_title(dt_raw, dt_clean, *dt_clean_len, cand);
                if ds > t_score {
                    t_score = ds;
                    is_containment = dc;
                }
            }
            if t_score == 0 {
                return None;
            }
            let a_score = artist_overlap_score(&r_artist_parts, cand);
            let dur_bonus = match remote.duration_s {
                Some(rd) if cand.track.duration_s > 0.0 => {
                    let diff = (rd - cand.track.duration_s).abs();
                    if diff <= 3.5 {
                        12
                    } else if diff <= 8.0 {
                        6
                    } else if diff >= 45.0 {
                        -20
                    } else {
                        0
                    }
                }
                _ => 0,
            };
            // Containment-only matches (e.g. "Heart" vs "Heart of Glass") require a close duration
            // match so distinct songs by the same artist are never conflated.
            if is_containment && dur_bonus < 6 {
                return None;
            }
            if has_remote_artist && !cand.artist_parts.is_empty() && a_score == 0 {
                // Only allow title-only match if exact long title + tight duration match (e.g. CJK vs romanized artist).
                if !(t_score >= 54 && r_title_clean_len >= 6 && dur_bonus >= 12) {
                    return None;
                }
            }
            let alb_bonus = if !r_album_norm.is_empty() && r_album_norm == cand.album_norm {
                15
            } else {
                0
            };
            let total = t_score + a_score + alb_bonus + dur_bonus;
            (total >= 70).then_some(total)
        };

        let mut best: Option<(i32, &LocalTrackRef)> = None;
        // Fast O(1) lookup on exact cleaned title first.
        for key in std::iter::once(r_title_clean.as_str())
            .chain(dash.as_ref().map(|(_, _, dc, _)| dc.as_str()))
        {
            if let Some(indices) = exact_index.get(key) {
                for &idx in indices {
                    let cand = &prepared[idx];
                    if let Some(total) = evaluate(cand)
                        && best.is_none_or(|(s, _)| total > s)
                    {
                        best = Some((total, cand.track));
                    }
                }
            }
        }
        // Only fall back to linear scan for containment matches when no exact title match succeeded.
        if best.is_none() {
            for cand in &prepared {
                if let Some(total) = evaluate(cand)
                    && best.is_none_or(|(s, _)| total > s)
                {
                    best = Some((total, cand.track));
                }
            }
        }

        if let Some((_, local)) = best {
            used_ids.insert(local.id.clone());
            matched.push(MatchedRemoteTrack {
                remote_title: remote.title.clone(),
                remote_artist: remote.artist.clone(),
                local_track_id: local.id.clone(),
                local_title: local.title.clone(),
                local_artist: local.artist.clone(),
            });
        } else {
            unmatched.push(remote.clone());
        }
    }

    RemoteMatchReport { matched, unmatched }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spotify_and_youtube_urls_and_rejects_other_hosts() {
        assert_eq!(
            parse_playlist_url("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc")
                .unwrap(),
            ParsedPlaylistUrl {
                source: RemotePlaylistSource::Spotify,
                id: "37i9dQZF1DXcBWIGoYBM5M".to_owned(),
            }
        );
        assert_eq!(
            parse_playlist_url("https://open.spotify.com/intl-vi/playlist/37i9dQZF1DXcBWIGoYBM5M")
                .unwrap()
                .id,
            "37i9dQZF1DXcBWIGoYBM5M"
        );
        assert_eq!(
            parse_playlist_url("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M")
                .unwrap()
                .id,
            "37i9dQZF1DXcBWIGoYBM5M"
        );
        assert_eq!(
            parse_playlist_url(
                "https://music.youtube.com/playlist?list=PL4fGSI1pDJn6puJdseH2Rt9sMvt9E2M4i"
            )
            .unwrap(),
            ParsedPlaylistUrl {
                source: RemotePlaylistSource::YouTubeMusic,
                id: "PL4fGSI1pDJn6puJdseH2Rt9sMvt9E2M4i".to_owned(),
            }
        );
        assert_eq!(
            parse_playlist_url(
                "https://www.youtube.com/watch?v=abc123&list=OLAK5uy_n1234567890&index=2"
            )
            .unwrap()
            .id,
            "OLAK5uy_n1234567890"
        );
        assert!(parse_playlist_url("https://evil.example.com/playlist/37i9dQZF1DXcBWIGoYBM5M").is_err());
        assert!(parse_playlist_url("https://open.spotify.com/track/37i9dQZF1DXcBWIGoYBM5M").is_err());
    }

    #[test]
    fn parses_spotify_embed_next_data_and_ytm_browse_json() {
        let html = r#"<html><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"My Anime Mix","trackList":[{"title":"Last Surprise","subtitle":"Lyn","duration":236000},{"title":"Idol","subtitle":"YOASOBI\u00a0","duration":213000}]}}}}}}</script></html>"#;
        let sp = parse_spotify_embed_html(html).unwrap();
        assert_eq!(sp.name, "My Anime Mix");
        assert_eq!(sp.tracks.len(), 2);
        assert_eq!(sp.tracks[0].title, "Last Surprise");
        assert_eq!(sp.tracks[0].artist, "Lyn");
        assert_eq!(sp.tracks[0].duration_s, Some(236.0));
        assert_eq!(sp.tracks[1].artist, "YOASOBI");

        let ytm = json!({
            "header": {
                "musicResponsiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "WuWa OST" }] }
                }
            },
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Saving Light" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Wuthering Waves - Topic" }, { "text": " • " }, { "text": "3:45" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Vol. 1" }] } } }
                    ]
                }
            }]
        });
        let (title, tracks, _) = parse_ytm_browse_response(&ytm);
        assert_eq!(title.as_deref(), Some("WuWa OST"));
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Saving Light");
        assert_eq!(tracks[0].artist, "Wuthering Waves");
        assert_eq!(tracks[0].album, "Vol. 1");
        assert_eq!(tracks[0].duration_s, Some(225.0));
    }

    #[test]
    fn matches_remote_tracks_against_local_library_cleanly() {
        let local = vec![
            LocalTrackRef {
                id: "/music/p5/last_surprise.flac".into(),
                title: "Last Surprise".into(),
                artist: "Lyn; ATLUS Sound Team".into(),
                album: "Persona 5 OST".into(),
                duration_s: 236.0,
            },
            LocalTrackRef {
                id: "/music/ado/usseewa.flac".into(),
                title: "うっせぇわ".into(),
                artist: "Ado".into(),
                album: "狂言".into(),
                duration_s: 206.0,
            },
        ];
        let remote = vec![
            RemoteTrack {
                title: "Last Surprise (Official Audio)".into(),
                artist: "Lyn".into(),
                album: String::new(),
                duration_s: Some(236.0),
            },
            RemoteTrack {
                title: "Ado - うっせぇわ (Official Music Video)".into(),
                artist: "AdoVEVO".into(),
                album: String::new(),
                duration_s: Some(206.0),
            },
            RemoteTrack {
                title: "Nonexistent Track".into(),
                artist: "Nobody".into(),
                album: String::new(),
                duration_s: Some(180.0),
            },
        ];
        let report = match_remote_tracks(&remote, &local);
        assert_eq!(report.matched.len(), 2);
        assert_eq!(report.matched[0].local_track_id, "/music/p5/last_surprise.flac");
        assert_eq!(report.matched[1].local_track_id, "/music/ado/usseewa.flac");
        assert_eq!(report.unmatched.len(), 1);
        assert_eq!(report.unmatched[0].title, "Nonexistent Track");

        // Regression tests for word-boundary noise stripping and false-positive guards:
        assert_eq!(strip_track_noise("Song (Left Hand)"), "Song (Left Hand)");
        assert_eq!(strip_track_noise("Song (Clean Bandit)"), "Song (Clean Bandit)");
        assert_eq!(
            strip_track_noise("Song (Dancing With Myself)"),
            "Song (Dancing With Myself)"
        );
        let guard_local = vec![
            LocalTrackRef {
                id: "/music/shadow.flac".into(),
                title: "Echo".into(),
                artist: "Shadow".into(),
                album: String::new(),
                duration_s: 200.0,
            },
            LocalTrackRef {
                id: "/music/heart_of_glass.flac".into(),
                title: "Heart of Glass".into(),
                artist: "Blondie".into(),
                album: String::new(),
                duration_s: 250.0,
            },
        ];
        let guard_remote = vec![
            // "Ado" must not match "Shadow" via bare substring.
            RemoteTrack {
                title: "Echo".into(),
                artist: "Ado".into(),
                album: String::new(),
                duration_s: Some(200.0),
            },
            // "Heart" must not match "Heart of Glass" without a close duration.
            RemoteTrack {
                title: "Heart".into(),
                artist: "Blondie".into(),
                album: String::new(),
                duration_s: None,
            },
        ];
        let guard_report = match_remote_tracks(&guard_remote, &guard_local);
        assert!(guard_report.matched.is_empty());
        assert_eq!(guard_report.unmatched.len(), 2);

        // Spotify embed parser tolerates extra attributes on the __NEXT_DATA__ script tag.
        let html_with_nonce = r#"<html><script nonce="abc" type="application/json" id="__NEXT_DATA__">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Nonce Mix","trackList":[{"title":"Track 1","subtitle":"Artist 1","duration":120000}]}}}}}}</script></html>"#;
        assert_eq!(parse_spotify_embed_html(html_with_nonce).unwrap().name, "Nonce Mix");
        assert_eq!(
            parse_spotify_embed_html("<html>no script</html>"),
            Err(PlaylistImportError::Parse)
        );
    }
}
