use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use tracing::debug;

use crate::artwork_lookup::normalize::{clean_album_title, is_generic_artist, primary_artist};

use super::{
    FetchLyricsError, LyricCandidate, LyricQuery, OnlineLyricsResolver, parse_retry_after,
    rank_candidates,
};

fn non_empty_text(v: Option<&Value>) -> Option<String> {
    let raw = v.and_then(Value::as_str)?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn parse_item(v: &Value) -> Option<LyricCandidate> {
    let instrumental = v
        .get("instrumental")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let synced_lyrics = non_empty_text(v.get("syncedLyrics"));
    let plain_lyrics = non_empty_text(v.get("plainLyrics"));
    if synced_lyrics.is_none() && plain_lyrics.is_none() {
        return None;
    }

    let id_num = v.get("id").and_then(Value::as_i64).unwrap_or(0);
    let title = v
        .get("trackName")
        .or_else(|| v.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let artist = v
        .get("artistName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let album = v
        .get("albumName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let duration_s = v
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0);

    Some(LyricCandidate {
        id: format!("lrclib:{id_num}"),
        title,
        artist,
        album,
        duration_s,
        synced_lyrics,
        plain_lyrics,
        instrumental,
        source: "LRCLIB",
        best: false,
    })
}

fn search_once(
    resolver: &OnlineLyricsResolver,
    title: &str,
    artist: Option<&str>,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Vec<LyricCandidate>, FetchLyricsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }
    resolver.lrclib_gate.acquire(cancel, wait_cooldown)?;

    let mut req = resolver
        .agent
        .get("https://lrclib.net/api/search")
        .query("track_name", title);
    if let Some(a) = artist
        && !a.trim().is_empty()
    {
        req = req.query("artist_name", a);
    }

    let mut resp = req.call().map_err(|err| {
        debug!(error = %err, "lrclib search transport error");
        FetchLyricsError::Network
    })?;
    match resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut resp)?;
            let arr = val.as_array().ok_or(FetchLyricsError::Network)?;
            resolver.lrclib_gate.record_success();
            Ok(arr.iter().filter_map(parse_item).collect())
        }
        400 | 404 => {
            resolver.lrclib_gate.record_success();
            Ok(Vec::new())
        }
        429 => {
            resolver.lrclib_gate.record_throttle(parse_retry_after(&resp));
            Err(FetchLyricsError::RateLimited)
        }
        status if status >= 500 => {
            resolver.lrclib_gate.record_overload();
            Err(FetchLyricsError::Network)
        }
        _ => Ok(Vec::new()),
    }
}

pub(super) fn search(
    resolver: &OnlineLyricsResolver,
    query: &LyricQuery,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Vec<LyricCandidate>, FetchLyricsError> {
    if !query.is_valid() {
        return Err(FetchLyricsError::InvalidQuery);
    }
    let artist_opt = (!is_generic_artist(&query.artist)).then_some(query.artist.as_str());
    let mut all = search_once(resolver, &query.title, artist_opt, cancel, wait_cooldown)?;

    if all.is_empty()
        && let Some(artist) = artist_opt
    {
        let primary = primary_artist(artist);
        if primary != artist {
            all = search_once(resolver, &query.title, Some(primary), cancel, wait_cooldown)?;
        }
    }

    if all.is_empty() {
        let cleaned = clean_album_title(&query.title);
        if !cleaned.is_empty() && cleaned != query.title {
            let fallback_artist = artist_opt.map(primary_artist);
            all = search_once(resolver, &cleaned, fallback_artist, cancel, wait_cooldown)?;
        }
    }

    Ok(rank_candidates(query, all))
}
