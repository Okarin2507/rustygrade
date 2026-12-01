use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use tracing::debug;

use crate::artwork_lookup::normalize::{is_generic_artist, primary_artist};

use super::{
    FetchLyricsError, LyricCandidate, LyricQuery, OnlineLyricsResolver, parse_retry_after,
};

pub(super) fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0F));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'A' + (nibble - 10)) as char,
    }
}

pub(super) fn clean_ovh_lyrics(raw: &str) -> Option<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = normalized.lines().collect();
    if lines
        .first()
        .is_some_and(|l| l.trim_start().starts_with("Paroles de la chanson "))
    {
        lines.remove(0);
    }
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn query_once(
    resolver: &OnlineLyricsResolver,
    artist: &str,
    title: &str,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Option<String>, FetchLyricsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }
    resolver.ovh_gate.acquire(cancel, wait_cooldown)?;

    let url = format!(
        "https://api.lyrics.ovh/v1/{}/{}",
        encode_path_segment(artist.trim()),
        encode_path_segment(title.trim())
    );
    let mut resp = resolver.ovh_agent.get(&url).call().map_err(|err| {
        debug!(error = %err, "lyrics.ovh transport error");
        FetchLyricsError::Network
    })?;
    match resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut resp)?;
            resolver.ovh_gate.record_success();
            let text = val.get("lyrics").and_then(Value::as_str).unwrap_or("");
            Ok(clean_ovh_lyrics(text))
        }
        400 | 404 => {
            resolver.ovh_gate.record_success();
            Ok(None)
        }
        429 => {
            resolver.ovh_gate.record_throttle(parse_retry_after(&resp));
            Err(FetchLyricsError::RateLimited)
        }
        status if status >= 500 => {
            resolver.ovh_gate.record_overload();
            Err(FetchLyricsError::Network)
        }
        _ => Ok(None),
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
    if is_generic_artist(&query.artist) {
        return Ok(Vec::new());
    }

    let mut artist_used = query.artist.as_str();
    let mut found = query_once(resolver, artist_used, &query.title, cancel, wait_cooldown)?;
    if found.is_none() {
        let primary = primary_artist(&query.artist);
        if primary != query.artist.as_str() && !is_generic_artist(primary) {
            artist_used = primary;
            found = query_once(resolver, primary, &query.title, cancel, wait_cooldown)?;
        }
    }

    Ok(match found {
        Some(plain) => vec![LyricCandidate {
            id: format!("ovh:{}::{}", artist_used, query.title),
            title: query.title.clone(),
            artist: artist_used.to_owned(),
            album: query.album.clone(),
            duration_s: query.duration_s,
            synced_lyrics: None,
            plain_lyrics: Some(plain),
            instrumental: false,
            source: "LYRICS.OVH",
            best: true,
        }],
        None => Vec::new(),
    })
}
