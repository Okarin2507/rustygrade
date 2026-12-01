use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use tracing::debug;

use crate::artwork_lookup::normalize::{clean_album_title, is_generic_artist, primary_artist};

use super::{
    FetchLyricsError, LyricCandidate, LyricQuery, MIN_AUTO_SCORE, MIN_META_PREFILTER,
    OnlineLyricsResolver, has_lrc_timestamps, is_placeholder_lyrics, normalize_lyric_text,
    parse_retry_after, rank_candidates, score_candidate, score_metadata,
};

const NETEASE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const NETEASE_REFERER: &str = "https://music.163.com/";
const MAX_LYRIC_FETCHES: usize = 3;
const MAX_AUTO_FETCHES: usize = 2;

#[derive(Debug, Clone)]
pub(super) struct NeteaseSong {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: Option<f64>,
}

pub(super) fn parse_song(v: &Value) -> Option<NeteaseSong> {
    let id = v.get("id").and_then(Value::as_i64).filter(|&i| i > 0)?;
    let title = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if title.is_empty() {
        return None;
    }
    let artist = v
        .get("artists")
        .or_else(|| v.get("ar"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let album = v
        .get("album")
        .or_else(|| v.get("al"))
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let duration_s = v
        .get("duration")
        .or_else(|| v.get("dt"))
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|ms| ms / 1000.0);

    Some(NeteaseSong {
        id,
        title,
        artist,
        album,
        duration_s,
    })
}

pub(super) fn is_netease_throttled(val: &Value) -> bool {
    matches!(
        val.get("code").and_then(Value::as_i64),
        Some(-460 | 405 | 406 | 429 | 509)
    )
}

fn search_songs_once(
    resolver: &OnlineLyricsResolver,
    keyword: &str,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Vec<NeteaseSong>, FetchLyricsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }
    resolver.netease_gate.acquire(cancel, wait_cooldown)?;

    let mut resp = resolver
        .agent
        .get("https://music.163.com/api/search/get")
        .header("Referer", NETEASE_REFERER)
        .header("User-Agent", NETEASE_UA)
        .query("s", keyword)
        .query("type", "1")
        .query("limit", "6")
        .call()
        .map_err(|err| {
            debug!(error = %err, "netease search transport error");
            FetchLyricsError::Network
        })?;

    match resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut resp)?;
            if is_netease_throttled(&val) {
                resolver.netease_gate.record_throttle(None);
                return Err(FetchLyricsError::RateLimited);
            }
            resolver.netease_gate.record_success();
            let Some(songs) = val
                .get("result")
                .and_then(|r| r.get("songs"))
                .and_then(Value::as_array)
            else {
                return Ok(Vec::new());
            };
            Ok(songs.iter().filter_map(parse_song).collect())
        }
        403 | 406 | 429 => {
            resolver
                .netease_gate
                .record_throttle(parse_retry_after(&resp));
            Err(FetchLyricsError::RateLimited)
        }
        status if status >= 500 => {
            resolver.netease_gate.record_overload();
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
) -> Result<Vec<NeteaseSong>, FetchLyricsError> {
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
    songs.truncate(MAX_LYRIC_FETCHES);
    Ok(songs)
}

fn fetch_song_lyric(
    resolver: &OnlineLyricsResolver,
    song: &NeteaseSong,
    cancel: &AtomicBool,
    wait_cooldown: bool,
) -> Result<Option<LyricCandidate>, FetchLyricsError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FetchLyricsError::Cancelled);
    }
    resolver.netease_gate.acquire(cancel, wait_cooldown)?;

    let id_str = song.id.to_string();
    let mut resp = resolver
        .agent
        .get("https://music.163.com/api/song/lyric")
        .header("Referer", NETEASE_REFERER)
        .header("User-Agent", NETEASE_UA)
        .query("id", &id_str)
        .query("lv", "-1")
        .query("tv", "-1")
        .query("kv", "-1")
        .call()
        .map_err(|err| {
            debug!(error = %err, "netease lyric transport error");
            FetchLyricsError::Network
        })?;

    match resp.status().as_u16() {
        200 => {
            let val = OnlineLyricsResolver::read_json(&mut resp)?;
            if is_netease_throttled(&val) {
                resolver.netease_gate.record_throttle(None);
                return Err(FetchLyricsError::RateLimited);
            }
            resolver.netease_gate.record_success();
            if val.get("nolyric").and_then(Value::as_bool) == Some(true)
                || val.get("uncollected").and_then(Value::as_bool) == Some(true)
            {
                return Ok(None);
            }
            let Some(raw) = val
                .get("lrc")
                .and_then(|l| l.get("lyric"))
                .and_then(Value::as_str)
            else {
                return Ok(None);
            };
            let normalized = normalize_lyric_text(raw);
            if is_placeholder_lyrics(&normalized) {
                return Ok(None);
            }
            let (synced_lyrics, plain_lyrics) = if has_lrc_timestamps(&normalized) {
                (Some(normalized), None)
            } else {
                (None, Some(normalized))
            };
            Ok(Some(LyricCandidate {
                id: format!("netease:{}", song.id),
                title: song.title.clone(),
                artist: song.artist.clone(),
                album: song.album.clone(),
                duration_s: song.duration_s,
                synced_lyrics,
                plain_lyrics,
                instrumental: false,
                source: "NETEASE",
                best: false,
            }))
        }
        403 | 406 | 429 => {
            resolver
                .netease_gate
                .record_throttle(parse_retry_after(&resp));
            Err(FetchLyricsError::RateLimited)
        }
        status if status >= 500 => {
            resolver.netease_gate.record_overload();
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
                .map(|song| scope.spawn(|| fetch_song_lyric(resolver, song, cancel, false)))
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
    songs.truncate(MAX_AUTO_FETCHES);
    let mut had_network = false;
    let mut had_rate_limit = false;
    let mut best_plain: Option<LyricCandidate> = None;
    for song in &songs {
        match fetch_song_lyric(resolver, song, cancel, false) {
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
