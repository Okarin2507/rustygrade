use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use tracing::debug;

use crate::artwork_lookup::normalize::{clean_album_title, is_generic_artist, primary_artist};

use super::{
    FetchLyricsError, LyricCandidate, LyricQuery, MIN_AUTO_SCORE, MIN_META_PREFILTER,
    OnlineLyricsResolver, has_lrc_timestamps, is_placeholder_lyrics, normalize_lyric_text,
    parse_retry_after, rank_candidates, score_candidate, score_metadata,
};

const MAX_SONG_LOOKUPS: usize = 3;
const MAX_AUTO_LOOKUPS: usize = 2;

#[derive(Debug, Clone)]
struct KugouSong {
    hash: String,
    title: String,
    artist: String,
    album: String,
    duration_s: Option<f64>,
}

pub(super) fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    let mut pad = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            vals.push(0u8);
            continue;
        }
        if pad > 0 {
            return None;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        vals.push(v);
    }
    if vals.is_empty() || !vals.len().is_multiple_of(4) || pad > 2 {
        return None;
    }
    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    let (chunks, _) = vals.as_chunks::<4>();
    for (idx, &[c0, c1, c2, c3]) in chunks.iter().enumerate() {
        let n = ((c0 as u32) << 18) | ((c1 as u32) << 12) | ((c2 as u32) << 6) | (c3 as u32);
        let is_last = (idx + 1) * 4 == vals.len();
        out.push((n >> 16) as u8);
        if !(is_last && pad >= 2) {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !(is_last && pad >= 1) {
            out.push((n & 0xFF) as u8);
        }
    }
    Some(out)
}

fn parse_song(v: &Value) -> Option<KugouSong> {
    let hash = v
        .get("hash")
        .or_else(|| v.get("320hash"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let title = v
        .get("songname_original")
        .or_else(|| v.get("songname"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if hash.is_empty() || title.is_empty() {
        return None;
    }
    let artist = v
        .get("singername")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let album = v
        .get("album_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let duration_s = v
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0);
    Some(KugouSong {
        hash,
        title,
        artist,
        album,
        duration_s,
    })
}

fn search_songs_once(
    resolver: &OnlineLyricsResolver,
    keyword: &str,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Vec<KugouSong>, FetchLyricsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }
    resolver.kugou_gate.acquire(cancel, wait_cooldown)?;

    let mut resp = resolver
        .agent
        .get("https://mobileservice.kugou.com/api/v3/search/song")
        .query("version", "9108")
        .query("plat", "0")
        .query("pagesize", "6")
        .query("keyword", keyword)
        .call()
        .map_err(|err| {
            debug!(error = %err, "kugou song search transport error");
            FetchLyricsError::Network
        })?;
    match resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut resp)?;
            resolver.kugou_gate.record_success();
            let Some(arr) = val
                .get("data")
                .and_then(|d| d.get("info"))
                .and_then(Value::as_array)
            else {
                return Ok(Vec::new());
            };
            Ok(arr.iter().filter_map(parse_song).collect())
        }
        400 | 404 => {
            resolver.kugou_gate.record_success();
            Ok(Vec::new())
        }
        429 => {
            resolver.kugou_gate.record_throttle(parse_retry_after(&resp));
            Err(FetchLyricsError::RateLimited)
        }
        status if status >= 500 => {
            resolver.kugou_gate.record_overload();
            Err(FetchLyricsError::Network)
        }
        _ => Ok(Vec::new()),
    }
}

fn search_ranked_songs(
    resolver: &OnlineLyricsResolver,
    query: &LyricQuery,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Vec<KugouSong>, FetchLyricsError> {
    if !query.is_valid() {
        return Err(FetchLyricsError::InvalidQuery);
    }
    let has_artist = !is_generic_artist(&query.artist);
    let primary = primary_artist(&query.artist);
    let primary_kw = if has_artist {
        format!("{} {}", query.artist.trim(), query.title.trim())
    } else {
        query.title.trim().to_owned()
    };
    let mut songs = search_songs_once(resolver, &primary_kw, cancel, wait_cooldown)?;

    if songs.is_empty() && has_artist && primary != query.artist.trim() {
        let kw = format!("{primary} {}", query.title.trim());
        songs = search_songs_once(resolver, &kw, cancel, wait_cooldown)?;
    }

    if songs.is_empty() {
        let cleaned = clean_album_title(&query.title);
        if !cleaned.is_empty() && cleaned != query.title {
            let kw = if has_artist {
                format!("{primary} {cleaned}")
            } else {
                cleaned
            };
            songs = search_songs_once(resolver, &kw, cancel, wait_cooldown)?;
        }
    }

    songs.sort_by_key(|s| {
        std::cmp::Reverse(score_metadata(
            query,
            &s.title,
            &s.artist,
            &s.album,
            s.duration_s,
        ))
    });
    songs.truncate(MAX_SONG_LOOKUPS);
    Ok(songs)
}

fn fetch_song_lyric(
    resolver: &OnlineLyricsResolver,
    song: &KugouSong,
    query_dur_s: Option<f64>,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Option<LyricCandidate>, FetchLyricsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }
    resolver.kugou_gate.acquire(cancel, wait_cooldown)?;

    let dur_ms = song
        .duration_s
        .or(query_dur_s)
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|s| (s * 1000.0).round() as u64);
    let mut req = resolver
        .agent
        .get("https://krcs.kugou.com/search")
        .query("ver", "1")
        .query("man", "yes")
        .query("client", "mobi")
        .query("hash", &song.hash);
    let dur_str = dur_ms.map(|m| m.to_string());
    if let Some(d) = dur_str.as_deref() {
        req = req.query("duration", d);
    }

    let mut resp = req.call().map_err(|err| {
        debug!(error = %err, "kugou krcs search transport error");
        FetchLyricsError::Network
    })?;
    let cand_meta = match resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut resp)?;
            resolver.kugou_gate.record_success();
            val.get("candidates")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| {
                    let id = c
                        .get("id")
                        .and_then(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .or_else(|| v.as_i64().map(|n| n.to_string()))
                        })?;
                    let accesskey = c.get("accesskey").and_then(Value::as_str)?.to_owned();
                    (!id.is_empty() && !accesskey.is_empty()).then_some((id, accesskey))
                })
        }
        400 | 404 => {
            resolver.kugou_gate.record_success();
            None
        }
        429 => {
            resolver.kugou_gate.record_throttle(parse_retry_after(&resp));
            return Err(FetchLyricsError::RateLimited);
        }
        status if status >= 500 => {
            resolver.kugou_gate.record_overload();
            return Err(FetchLyricsError::Network);
        }
        _ => None,
    };

    let Some((id, accesskey)) = cand_meta else {
        return Ok(None);
    };

    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }

    let mut dl_resp = resolver
        .agent
        .get("https://lyrics.kugou.com/download")
        .query("ver", "1")
        .query("client", "pc")
        .query("id", &id)
        .query("accesskey", &accesskey)
        .query("fmt", "lrc")
        .query("charset", "utf8")
        .call()
        .map_err(|err| {
            debug!(error = %err, "kugou download transport error");
            FetchLyricsError::Network
        })?;
    match dl_resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut dl_resp)?;
            resolver.kugou_gate.record_success();
            let Some(b64) = val.get("content").and_then(Value::as_str) else {
                return Ok(None);
            };
            let Some(bytes) = decode_base64(b64) else {
                return Ok(None);
            };
            let raw = String::from_utf8_lossy(&bytes);
            let normalized = normalize_lyric_text(&raw);
            if is_placeholder_lyrics(&normalized) {
                return Ok(None);
            }
            let (synced_lyrics, plain_lyrics) = if has_lrc_timestamps(&normalized) {
                (Some(normalized), None)
            } else {
                (None, Some(normalized))
            };
            Ok(Some(LyricCandidate {
                id: format!("kugou:{}:{id}", song.hash),
                title: song.title.clone(),
                artist: song.artist.clone(),
                album: song.album.clone(),
                duration_s: song.duration_s,
                synced_lyrics,
                plain_lyrics,
                instrumental: false,
                source: "KUGOU",
                best: false,
            }))
        }
        400 | 404 => {
            resolver.kugou_gate.record_success();
            Ok(None)
        }
        429 => {
            resolver
                .kugou_gate
                .record_throttle(parse_retry_after(&dl_resp));
            Err(FetchLyricsError::RateLimited)
        }
        status if status >= 500 => {
            resolver.kugou_gate.record_overload();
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
    let songs = search_ranked_songs(resolver, query, cancel, wait_cooldown)?;
    let results: Vec<Result<Option<LyricCandidate>, FetchLyricsError>> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = songs
                .iter()
                .map(|song| {
                    scope.spawn(|| fetch_song_lyric(resolver, song, query.duration_s, cancel, false))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(Err(FetchLyricsError::Network)))
                .collect()
        });
    let mut out = Vec::new();
    let mut first_err = None;
    for res in results {
        match res {
            Ok(Some(cand)) => out.push(cand),
            Ok(None) => {}
            Err(FetchLyricsError::Cancelled) => return Err(FetchLyricsError::Cancelled),
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if out.is_empty()
        && let Some(err) = first_err
    {
        return Err(err);
    }
    Ok(rank_candidates(query, out))
}

pub(super) fn fetch_best(
    resolver: &OnlineLyricsResolver,
    query: &LyricQuery,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<LyricCandidate, FetchLyricsError> {
    let mut songs = search_ranked_songs(resolver, query, cancel, wait_cooldown)?;
    songs.retain(|s| {
        score_metadata(query, &s.title, &s.artist, &s.album, s.duration_s) >= MIN_META_PREFILTER
    });
    songs.truncate(MAX_AUTO_LOOKUPS);
    let mut had_network = false;
    let mut had_rate_limit = false;
    let mut best_plain: Option<LyricCandidate> = None;
    for song in &songs {
        match fetch_song_lyric(resolver, song, query.duration_s, cancel, false) {
            Ok(Some(cand)) if score_candidate(query, &cand) >= MIN_AUTO_SCORE => {
                if cand.is_synced() {
                    return Ok(cand);
                }
                if best_plain.is_none() {
                    best_plain = Some(cand);
                }
            }
            Ok(_) => {}
            Err(FetchLyricsError::Cancelled) => return Err(FetchLyricsError::Cancelled),
            Err(FetchLyricsError::RateLimited) => {
                had_rate_limit = true;
                break;
            }
            Err(FetchLyricsError::Network) => had_network = true,
            Err(_) => {}
        }
    }
    if let Some(cand) = best_plain {
        Ok(cand)
    } else if had_network {
        Err(FetchLyricsError::Network)
    } else if had_rate_limit {
        Err(FetchLyricsError::RateLimited)
    } else {
        Err(FetchLyricsError::NotFound)
    }
}
