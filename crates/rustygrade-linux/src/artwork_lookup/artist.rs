//! Artist pictures for the Artists tab, from up to five services, in this order:
//!
//! | Service | Key | Limit used here | Lookup |
//! |---|---|---|---|
//! | NetEase Cloud Music | none (unofficial API, as for lyrics) | ~1.5 / s | `api/search/get?type=100`, first artist whose name, alias or translation matches: strong on CJK, anime/game OSTs, seiyuu, and indie/niche composers |
//! | TheAudioDB | free shared key `123`, or the user's | 30 / min (shared key), 100 / min (own key) | `search.php?s=`, first matching name; also supplies MusicBrainz id for fanart.tv |
//! | fanart.tv | the build's project key ([`fanart_builtin_key`]) and/or the user's free personal key | ~3 / s | `v3/music/{mbid}`: curated HD artist photos using the MusicBrainz id from TheAudioDB or MusicBrainz search |
//! | Discogs | the user's free Personal Access Token | 60 / min (shared with covers) | `database/search?type=artist`, first matching name |
//! | Deezer | none | as album covers | `search/artist`, first matching name ([`super::deezer`]) — last fallback because Deezer auto-substitutes release covers when an artist has no profile photo |
//!
//! Every service is asked only for the first result whose name matches the artist (after
//! [`normalize_for_match`]): a less relevant namesake is more likely someone else. A service
//! that errors doesn't stop the others; when none has a picture and one of them had network
//! trouble or was rate limited, the result is [`ArtistPicture::Transient`] (asked again later)
//! rather than [`ArtistPicture::NotFound`] (recorded as a miss). A rejected key counts as the
//! service having nothing: a wrong key must not stall the queue, and entering a new key asks
//! about the missed artists again anyway.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use tracing::debug;

use super::discogs::strip_discogs_disambig;
use super::normalize::{
    collapse_spaces, escape_lucene, is_generic_artist, is_valid_mbid, normalize_for_match,
    normalize_https, validate_download_url,
};
use super::{FetchCoverError, MAX_SEARCH_BODY_BYTES, OnlineArtworkResolver, sanitize_token};

/// TheAudioDB's free shared key, used when the user has none of their own.
pub const THEAUDIODB_FREE_KEY: &str = "123";
/// fanart.tv project key of this build, from `RUSTYGRADE_FANART_KEY` at compile time (a CI
/// secret, never in the repository). Empty when the build had none.
const FANART_PROJECT_KEY: &str = match option_env!("RUSTYGRADE_FANART_KEY") {
    Some(key) => key,
    None => "",
};

/// Whether this build carries a fanart.tv project key, so fanart.tv works without a personal key.
pub fn fanart_builtin_key() -> bool {
    clean_key(FANART_PROJECT_KEY).is_some()
}
const NETEASE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
/// NetEase's default avatar, served when an artist has no picture.
const NETEASE_PLACEHOLDER: &str = "5639395138885805";
const NETEASE_GAP: Duration = Duration::from_millis(650);
const AUDIODB_GAP_FREE: Duration = Duration::from_millis(2100);
const AUDIODB_GAP_OWN_KEY: Duration = Duration::from_millis(650);
const FANART_GAP: Duration = Duration::from_millis(300);
/// fanart.tv's API often takes 1–4 s to answer, past the 4 s shared by the other searches.
const FANART_TIMEOUT: Duration = Duration::from_secs(12);
const DISCOGS_GAP: Duration = Duration::from_millis(1050);
const MUSICBRAINZ_GAP: Duration = Duration::from_millis(1100);

/// Which services may be asked for artist pictures (Settings > Artist pictures).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtistSources {
    pub deezer: bool,
    pub netease: bool,
    pub theaudiodb: bool,
    /// The user's own TheAudioDB key; empty uses [`THEAUDIODB_FREE_KEY`].
    pub theaudiodb_key: String,
    pub fanart: bool,
    /// The user's personal fanart.tv key (optional with a project key).
    pub fanart_key: String,
    /// The build's fanart.tv project key (see [`fanart_builtin_key`]).
    pub fanart_project_key: String,
    pub discogs: bool,
    /// The Discogs token from the album artwork settings.
    pub discogs_token: String,
}

/// A key goes into a URL path or query: only letters and digits are sent.
fn clean_key(raw: &str) -> Option<String> {
    let key = sanitize_token(raw);
    (!key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(key)
}

impl ArtistSources {
    pub fn from_settings(s: &rustygrade_core::AppSettings) -> Self {
        Self {
            deezer: s.artist_deezer,
            netease: s.artist_netease,
            theaudiodb: s.artist_theaudiodb,
            theaudiodb_key: s.theaudiodb_key.clone(),
            fanart: s.artist_fanart,
            fanart_key: s.fanart_key.clone(),
            fanart_project_key: FANART_PROJECT_KEY.to_owned(),
            discogs: s.artist_discogs,
            discogs_token: s.discogs_token.clone(),
        }
    }

    /// The TheAudioDB key to use and whether it is the user's own.
    fn theaudiodb(&self) -> Option<(String, bool)> {
        if !self.theaudiodb {
            return None;
        }
        Some(match clean_key(&self.theaudiodb_key) {
            Some(own) => (own, true),
            None => (THEAUDIODB_FREE_KEY.to_owned(), false),
        })
    }

    /// fanart.tv's `api_key` and `client_key`: the project key with the personal one when both
    /// exist, else the personal key alone as `api_key`.
    fn fanart(&self) -> Option<(String, Option<String>)> {
        if !self.fanart {
            return None;
        }
        let personal = clean_key(&self.fanart_key);
        match clean_key(&self.fanart_project_key) {
            Some(project) => Some((project, personal)),
            None => personal.map(|p| (p, None)),
        }
    }

    fn discogs(&self) -> Option<String> {
        if !self.discogs {
            return None;
        }
        let token = sanitize_token(&self.discogs_token);
        (!token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic())).then_some(token)
    }

    /// Whether `self` can ask a service `prev` could not: one turned on, or a key that is new
    /// or changed. Turning a service off or clearing a key never widens. (Only when widening is
    /// it worth asking again about artists `prev` found nothing for.)
    pub fn widens(&self, prev: &Self) -> bool {
        fn gained<T: PartialEq>(now: Option<T>, before: Option<T>) -> bool {
            now.is_some() && now != before
        }
        let audiodb = match (self.theaudiodb(), prev.theaudiodb()) {
            (Some(_), None) => true,
            (Some((key, true)), Some((prev_key, _))) => key != prev_key,
            _ => false,
        };
        let fanart = match (self.fanart(), prev.fanart()) {
            (Some(_), None) => true,
            (Some((api, client)), Some((prev_api, prev_client))) => {
                api != prev_api || (client.is_some() && client != prev_client)
            }
            _ => false,
        };
        (self.deezer && !prev.deezer)
            || (self.netease && !prev.netease)
            || audiodb
            || fanart
            || gained(self.discogs(), prev.discogs())
    }

    /// Whether TheAudioDB is enabled with a valid user-supplied key (rather than the free key).
    pub fn theaudiodb_own_key(&self) -> bool {
        self.theaudiodb().is_some_and(|(_, own)| own)
    }

    /// Whether fanart.tv is enabled and has at least one valid key (built-in or personal).
    pub fn fanart_ready(&self) -> bool {
        self.fanart().is_some()
    }

    /// Whether the user has entered a valid personal fanart.tv key.
    pub fn fanart_has_personal_key(&self) -> bool {
        clean_key(&self.fanart_key).is_some()
    }

    /// Whether Discogs is enabled and has a valid token.
    pub fn discogs_ready(&self) -> bool {
        self.discogs().is_some()
    }

    /// Whether any service can be asked (a source that needs a key has one).
    pub fn any_ready(&self) -> bool {
        self.deezer
            || self.netease
            || self.theaudiodb
            || self.fanart().is_some()
            || self.discogs().is_some()
    }
}

/// The result of [`OnlineArtworkResolver::fetch_artist_picture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtistPicture {
    /// The downloaded picture, as served (not yet decoded).
    Found(Vec<u8>),
    /// Every enabled service answered and none has a picture of this artist.
    NotFound,
    /// No service is enabled (or ready: a missing key).
    Unavailable,
    /// Network trouble, rate limiting or cancellation: worth asking again later.
    Transient,
}

/// What one service said about one name.
struct Lookup {
    /// Picture URLs, best first.
    urls: Vec<String>,
    /// The artist's MusicBrainz id, when the service knows it (TheAudioDB).
    mbid: Option<String>,
}

fn same_name(candidate: &str, want: &str) -> bool {
    !want.is_empty() && normalize_for_match(candidate) == want
}

/// The first NetEase artist whose name, alias or translated name is `name`: its square
/// picture (600 px), then its cover.
fn pick_netease(body: &Value, name: &str) -> Option<Vec<String>> {
    let want = normalize_for_match(name);
    let item = body
        .get("result")
        .and_then(|r| r.get("artists"))
        .and_then(Value::as_array)?
        .iter()
        .find(|a| {
            let names = a
                .get("name")
                .and_then(Value::as_str)
                .into_iter()
                .chain(a.get("trans").and_then(Value::as_str))
                .chain(
                    a.get("alias")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                );
            names.into_iter().any(|n| same_name(n, &want))
        })?;
    let mut urls = Vec::new();
    for k in ["img1v1Url", "picUrl"] {
        let Some(raw) = item.get(k).and_then(Value::as_str) else {
            continue;
        };
        if raw.contains(NETEASE_PLACEHOLDER) {
            continue;
        }
        let u = format!("{}?param=600y600", normalize_https(raw.split('?').next().unwrap_or(raw)));
        if let Some(valid) = validate_download_url(&u)
            && !urls.contains(&valid)
        {
            urls.push(valid);
        }
    }
    (!urls.is_empty()).then_some(urls)
}

fn audiodb_matches_alternate(alt: &str, want: &str) -> bool {
    same_name(alt, want)
        || alt
            .split([',', '，', '、', ';', '；'])
            .any(|part| same_name(part, want))
}

/// The first TheAudioDB artist whose `strArtist` or `strArtistAlternate` matches `name`:
/// its thumb, and its MusicBrainz id.
fn pick_audiodb(body: &Value, name: &str) -> Option<Lookup> {
    let want = normalize_for_match(name);
    let artists = body.get("artists").and_then(Value::as_array)?;
    let item = artists
        .iter()
        .find(|a| a.get("strArtist").and_then(Value::as_str).is_some_and(|n| same_name(n, &want)))
        .or_else(|| {
            artists.iter().find(|a| {
                a.get("strArtistAlternate")
                    .and_then(Value::as_str)
                    .is_some_and(|alt| audiodb_matches_alternate(alt, &want))
            })
        })?;
    let urls = item
        .get("strArtistThumb")
        .and_then(Value::as_str)
        .map(normalize_https)
        .and_then(|u| validate_download_url(&u))
        .into_iter()
        .collect();
    let mbid = item
        .get("strMusicBrainzID")
        .and_then(Value::as_str)
        .filter(|id| is_valid_mbid(id))
        .map(str::to_owned);
    Some(Lookup { urls, mbid })
}

/// fanart.tv artist thumbs, most liked first.
fn pick_fanart(body: &Value) -> Vec<String> {
    let mut thumbs: Vec<(i64, String)> = body
        .get("artistthumb")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|t| {
                    let url = validate_download_url(&normalize_https(t.get("url")?.as_str()?))?;
                    let likes = match t.get("likes") {
                        Some(Value::String(s)) => s.parse().unwrap_or(0),
                        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
                        _ => 0,
                    };
                    Some((likes, url))
                })
                .collect()
        })
        .unwrap_or_default();
    thumbs.sort_by_key(|(likes, _)| std::cmp::Reverse(*likes));
    thumbs.into_iter().map(|(_, url)| url).take(3).collect()
}

/// The first Discogs artist named `name` (ignoring its `" (2)"` disambiguation).
fn pick_discogs(body: &Value, name: &str) -> Option<Vec<String>> {
    let want = normalize_for_match(name);
    let item = body.get("results").and_then(Value::as_array)?.iter().find(|r| {
        r.get("title")
            .and_then(Value::as_str)
            .is_some_and(|t| same_name(strip_discogs_disambig(t), &want))
    })?;
    let mut urls = Vec::new();
    for k in ["cover_image", "thumb"] {
        let Some(raw) = item.get(k).and_then(Value::as_str) else {
            continue;
        };
        let u = normalize_https(raw);
        if u.to_ascii_lowercase().contains("spacer.gif") {
            continue;
        }
        if let Some(valid) = validate_download_url(&u)
            && !urls.contains(&valid)
        {
            urls.push(valid);
        }
    }
    (!urls.is_empty()).then_some(urls)
}

/// The first MusicBrainz artist whose canonical name or alias matches `name` with a confident score.
fn pick_musicbrainz_artist(body: &Value, name: &str) -> Option<String> {
    let want = normalize_for_match(name);
    let artists = body.get("artists").and_then(Value::as_array)?;
    let confident = |a: &&Value| a.get("score").and_then(Value::as_i64).unwrap_or(0) >= 90;
    let exact = artists.iter().filter(confident).find(|a| {
        a.get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| same_name(n, &want))
    });
    let by_alias = || {
        artists.iter().filter(confident).find(|a| {
            a.get("aliases")
                .and_then(Value::as_array)
                .is_some_and(|aliases| {
                    aliases.iter().any(|al| {
                        al.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| same_name(n, &want))
                    })
                })
        })
    };
    exact
        .or_else(by_alias)
        .and_then(|a| a.get("id").and_then(Value::as_str))
        .filter(|id| is_valid_mbid(id))
        .map(str::to_owned)
}

/// Extracts the voice-actor credit inside `(CV:...)`, `（CV：...）`, or `[CV:...]` brackets.
fn extract_cv_inner(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open_idx) = rest.find(['(', '（', '[']) {
        let after_open = &rest[open_idx..];
        let mut chars = after_open.chars();
        let open = chars.next().unwrap();
        let close = match open {
            '(' => ')',
            '（' => '）',
            _ => ']',
        };
        let body = chars.as_str();
        let Some(close_idx) = body.find(close) else {
            break;
        };
        let inner = body[..close_idx].trim();
        let lower = inner.as_bytes();
        if lower.len() >= 3 && lower[..2].eq_ignore_ascii_case(b"cv") {
            let after_cv = inner[2..].trim_start();
            if let Some(val) = after_cv
                .strip_prefix(':')
                .or_else(|| after_cv.strip_prefix('：'))
                .or_else(|| after_cv.strip_prefix('.'))
            {
                let val = val.trim();
                if !val.is_empty() {
                    out.push(val);
                }
            }
        }
        rest = &body[close_idx + close.len_utf8()..];
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtistProvider {
    Netease,
    TheAudioDb,
    Fanart,
    Discogs,
    Deezer,
}

/// Query order for artist pictures: niche and human-curated artist photo sources first, with
/// Deezer last because Deezer frequently substitutes an album cover when an artist lacks a
/// profile picture.
const PROVIDER_ORDER: [ArtistProvider; 5] = [
    ArtistProvider::Netease,
    ArtistProvider::TheAudioDb,
    ArtistProvider::Fanart,
    ArtistProvider::Discogs,
    ArtistProvider::Deezer,
];

/// Individual non-generic artist names to look up for `name`, splitting multi-artist credits so
/// services are never queried with separator-joined strings. Also appends voice-actor fallbacks
/// from `(CV:...)` / `（CV：...）` character credits (e.g. `エミリア(CV:高橋李依)` -> `高橋李依`).
fn artist_lookup_names(name: &str) -> Vec<&str> {
    if is_generic_artist(name) {
        return Vec::new();
    }
    let mut out: Vec<&str> = rustygrade_core::split_artists(name)
        .into_iter()
        .filter(|part| !is_generic_artist(part))
        .collect();
    let mut extras: Vec<&str> = Vec::new();
    for part in &out {
        for raw_cv in extract_cv_inner(part) {
            for cv in rustygrade_core::split_artists(raw_cv) {
                if !is_generic_artist(cv)
                    && !out.iter().any(|existing| existing.eq_ignore_ascii_case(cv))
                    && !extras.iter().any(|existing| existing.eq_ignore_ascii_case(cv))
                {
                    extras.push(cv);
                }
            }
        }
    }
    out.extend(extras);
    out
}

impl OnlineArtworkResolver {
    /// Downloads a picture of `artist` from the enabled services, in [`PROVIDER_ORDER`] (NetEase,
    /// TheAudioDB, fanart.tv, Discogs, then Deezer as final fallback). Multi-artist credits are
    /// split into individual names (`;`, `,`, `/`, `&`, `feat.`, etc.) so services are asked for
    /// each artist cleanly without separators. Blocking.
    pub fn fetch_artist_picture(&self, artist: &str, cancel: &AtomicBool) -> ArtistPicture {
        let sources = self.artist_sources();
        if !sources.any_ready() {
            return ArtistPicture::Unavailable;
        }
        let name = collapse_spaces(artist);
        let names = artist_lookup_names(&name);
        if names.is_empty() {
            return ArtistPicture::NotFound;
        }

        let mut errored = false;
        let mut mbid: Option<String> = None;
        // Tries `urls`; `Some` ends the lookup.
        let take = |urls: &[String], errored: &mut bool| -> Option<ArtistPicture> {
            if urls.is_empty() {
                return None;
            }
            match self.download_first(urls, cancel) {
                Ok(bytes) => Some(ArtistPicture::Found(bytes)),
                Err(FetchCoverError::NotFound) => None,
                Err(_) => {
                    *errored = true;
                    None
                }
            }
        };
        let note = |r: Result<Option<Lookup>, FetchCoverError>, errored: &mut bool| match r {
            Ok(found) => found,
            Err(FetchCoverError::Cancelled) => {
                *errored = true;
                None
            }
            Err(FetchCoverError::Unauthorized) => {
                debug!("artist picture service rejected its key");
                None
            }
            Err(e) => {
                debug!(error = %e, "artist picture lookup failed");
                *errored = true;
                None
            }
        };

        for &provider in &PROVIDER_ORDER {
            match provider {
                ArtistProvider::Deezer if sources.deezer => {
                    for n in &names {
                        if cancel.load(Ordering::Relaxed) {
                            return ArtistPicture::Transient;
                        }
                        let r = self
                            .deezer_artist_picture_urls(n, cancel)
                            .map(|urls| urls.map(|urls| Lookup { urls, mbid: None }));
                        if let Some(found) = note(r, &mut errored) {
                            if let Some(pic) = take(&found.urls, &mut errored) {
                                return pic;
                            }
                            break;
                        }
                    }
                }
                ArtistProvider::Netease if sources.netease => {
                    for n in &names {
                        if cancel.load(Ordering::Relaxed) {
                            return ArtistPicture::Transient;
                        }
                        let r = self
                            .netease_artist(n, cancel)
                            .map(|urls| urls.map(|urls| Lookup { urls, mbid: None }));
                        if let Some(found) = note(r, &mut errored) {
                            if let Some(pic) = take(&found.urls, &mut errored) {
                                return pic;
                            }
                            break;
                        }
                    }
                }
                ArtistProvider::TheAudioDb => {
                    if let Some((key, own)) = sources.theaudiodb() {
                        for n in &names {
                            if cancel.load(Ordering::Relaxed) {
                                return ArtistPicture::Transient;
                            }
                            if let Some(found) =
                                note(self.audiodb_artist(n, &key, own, cancel), &mut errored)
                            {
                                mbid = mbid.or(found.mbid.clone());
                                if let Some(pic) = take(&found.urls, &mut errored) {
                                    return pic;
                                }
                                break;
                            }
                        }
                    }
                }
                ArtistProvider::Fanart => {
                    if let Some((api_key, client_key)) = sources.fanart() {
                        for n in &names {
                            if cancel.load(Ordering::Relaxed) {
                                return ArtistPicture::Transient;
                            }
                            if mbid.is_none() {
                                mbid = note(
                                    self.musicbrainz_artist_id(n, cancel).map(|id| {
                                        id.map(|id| Lookup {
                                            urls: Vec::new(),
                                            mbid: Some(id),
                                        })
                                    }),
                                    &mut errored,
                                )
                                .and_then(|l| l.mbid);
                            }
                            if cancel.load(Ordering::Relaxed) {
                                return ArtistPicture::Transient;
                            }
                            let Some(id) = mbid.as_deref() else {
                                continue;
                            };
                            if let Some(found) = note(
                                self.fanart_artist(id, &api_key, client_key.as_deref(), cancel),
                                &mut errored,
                            ) && let Some(pic) = take(&found.urls, &mut errored)
                            {
                                return pic;
                            }
                            break;
                        }
                    }
                }
                ArtistProvider::Discogs => {
                    if let Some(token) = sources.discogs() {
                        for n in &names {
                            if cancel.load(Ordering::Relaxed) {
                                return ArtistPicture::Transient;
                            }
                            if let Some(found) =
                                note(self.discogs_artist(n, &token, cancel), &mut errored)
                            {
                                if let Some(pic) = take(&found.urls, &mut errored) {
                                    return pic;
                                }
                                break;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if errored || cancel.load(Ordering::Relaxed) {
            ArtistPicture::Transient
        } else {
            ArtistPicture::NotFound
        }
    }

    fn get_json(
        &self,
        req: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    ) -> Result<Option<Value>, FetchCoverError> {
        let mut resp = req.call().map_err(|_| FetchCoverError::Network)?;
        match resp.status().as_u16() {
            200 => Self::read_json_body(&mut resp, MAX_SEARCH_BODY_BYTES).map(Some),
            404 => Ok(None),
            401 | 403 => Err(FetchCoverError::Unauthorized),
            429 | 503 => Err(FetchCoverError::Busy),
            _ => Err(FetchCoverError::Network),
        }
    }

    fn netease_artist(
        &self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<String>>, FetchCoverError> {
        if !Self::wait_rate_limit(&self.netease_last_call, NETEASE_GAP, cancel) {
            return Err(FetchCoverError::Cancelled);
        }
        // NetEase has no API key: 401/403 is a temporary anti-bot/WAF block, not a bad key.
        let body = self
            .get_json(
                self.agent
                    .get("https://music.163.com/api/search/get")
                    .header("Referer", "https://music.163.com/")
                    .header("User-Agent", NETEASE_UA)
                    .query("s", name)
                    .query("type", "100")
                    .query("limit", "10"),
            )
            .map_err(|e| match e {
                FetchCoverError::Unauthorized => FetchCoverError::Busy,
                other => other,
            })?;
        let Some(body) = body else {
            return Ok(None);
        };
        // Throttling comes back as HTTP 200 with its own code.
        match body.get("code").and_then(Value::as_i64) {
            Some(200) | None => Ok(pick_netease(&body, name)),
            Some(-460 | 405 | 406 | 429 | 509) => Err(FetchCoverError::Busy),
            Some(_) => Err(FetchCoverError::Network),
        }
    }

    fn audiodb_artist(
        &self,
        name: &str,
        key: &str,
        own_key: bool,
        cancel: &AtomicBool,
    ) -> Result<Option<Lookup>, FetchCoverError> {
        let gap = if own_key { AUDIODB_GAP_OWN_KEY } else { AUDIODB_GAP_FREE };
        if !Self::wait_rate_limit(&self.audiodb_last_call, gap, cancel) {
            return Err(FetchCoverError::Cancelled);
        }
        let url = format!("https://www.theaudiodb.com/api/v1/json/{key}/search.php");
        let body = self.get_json(self.agent.get(&url).query("s", name))?;
        Ok(body.and_then(|b| pick_audiodb(&b, name)))
    }

    /// MusicBrainz answers 503 when it is busy (or a second request came too soon): asked up
    /// to three times, the last after an extra 2 s, as for release groups.
    fn musicbrainz_artist_id(
        &self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<String>, FetchCoverError> {
        let escaped = escape_lucene(name);
        let query = format!("artist:\"{escaped}\" OR alias:\"{escaped}\"");
        let mut attempt = 0;
        let body = loop {
            if !Self::wait_rate_limit(&self.mb_last_call, MUSICBRAINZ_GAP, cancel) {
                return Err(FetchCoverError::Cancelled);
            }
            match self.get_json(
                self.agent
                    .get("https://musicbrainz.org/ws/2/artist/")
                    .query("query", &query)
                    .query("fmt", "json")
                    .query("limit", "5"),
            ) {
                Err(FetchCoverError::Busy) if attempt < 2 => {
                    attempt += 1;
                    if attempt == 2 && !sleep_unless_cancelled(Duration::from_secs(2), cancel) {
                        return Err(FetchCoverError::Cancelled);
                    }
                }
                // MusicBrainz has no API key: 401/403 is a temporary block, not a bad key.
                Err(FetchCoverError::Unauthorized) => return Err(FetchCoverError::Busy),
                other => break other?,
            }
        };
        Ok(body.and_then(|b| pick_musicbrainz_artist(&b, name)))
    }

    fn fanart_artist(
        &self,
        mbid: &str,
        api_key: &str,
        client_key: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Option<Lookup>, FetchCoverError> {
        if !is_valid_mbid(mbid) {
            return Ok(None);
        }
        if !Self::wait_rate_limit(&self.fanart_last_call, FANART_GAP, cancel) {
            return Err(FetchCoverError::Cancelled);
        }
        let url = format!("https://webservice.fanart.tv/v3/music/{mbid}");
        let mut req = self
            .agent
            .get(&url)
            .config()
            .timeout_global(Some(FANART_TIMEOUT))
            .build()
            .query("api_key", api_key);
        if let Some(client) = client_key {
            req = req.query("client_key", client);
        }
        let body = self.get_json(req)?;
        Ok(body.map(|b| Lookup { urls: pick_fanart(&b), mbid: None }))
    }

    fn discogs_artist(
        &self,
        name: &str,
        token: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<Lookup>, FetchCoverError> {
        if !Self::wait_rate_limit(&self.discogs_last_call, DISCOGS_GAP, cancel) {
            return Err(FetchCoverError::Cancelled);
        }
        let body = self.get_json(
            self.agent
                .get("https://api.discogs.com/database/search")
                .header("Authorization", &format!("Discogs token={token}"))
                .query("type", "artist")
                .query("q", name)
                .query("per_page", "10"),
        )?;
        Ok(body
            .and_then(|b| pick_discogs(&b, name))
            .map(|urls| Lookup { urls, mbid: None }))
    }
}

/// Sleeps `d` in short steps; false when `cancel` was raised meanwhile.
fn sleep_unless_cancelled(d: Duration, cancel: &AtomicBool) -> bool {
    let until = std::time::Instant::now() + d;
    while std::time::Instant::now() < until {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MBID: &str = "cc197bad-dc9c-440d-a5b5-d52ba2e14234";

    #[test]
    fn netease_matches_names_aliases_and_translations() {
        let pic = |id: &str| format!("http://p1.music.126.net/x==/{id}.jpg");
        let body = json!({ "code": 200, "result": { "artists": [
            { "name": "Revo & 梶浦由記", "alias": [], "img1v1Url": pic("1") },
            { "name": "梶浦由記", "alias": ["Yuki Kajiura"], "trans": null,
              "img1v1Url": pic("2"), "picUrl": pic("3") },
        ]}});
        let want = vec![
            "https://p1.music.126.net/x==/2.jpg?param=600y600".to_owned(),
            "https://p1.music.126.net/x==/3.jpg?param=600y600".to_owned(),
        ];
        assert_eq!(pick_netease(&body, "梶浦由記").as_ref(), Some(&want));
        assert_eq!(pick_netease(&body, "yuki  kajiura").as_ref(), Some(&want));
        let trans = json!({ "result": { "artists": [
            { "name": "米津玄師", "alias": [], "trans": "Kenshi Yonezu", "img1v1Url": pic("4") },
        ]}});
        assert!(pick_netease(&trans, "Kenshi Yonezu").is_some());
        let dup = json!({ "result": { "artists": [
            { "name": "Dup", "img1v1Url": pic("5"), "picUrl": pic("5") },
        ]}});
        assert_eq!(
            pick_netease(&dup, "Dup").as_deref(),
            Some(&["https://p1.music.126.net/x==/5.jpg?param=600y600".to_owned()][..])
        );
        // The default avatar is no picture.
        let none = json!({ "result": { "artists": [
            { "name": "Someone", "img1v1Url": pic(NETEASE_PLACEHOLDER), "picUrl": null },
        ]}});
        assert!(pick_netease(&none, "Someone").is_none());
        assert!(pick_netease(&json!({ "result": {} }), "Someone").is_none());
    }

    #[test]
    fn audiodb_takes_the_first_matching_artist_and_its_mbid() {
        let body = json!({ "artists": [
            { "strArtist": "Coldplay Tribute", "strArtistThumb": "https://r2.theaudiodb.com/a.jpg" },
            { "strArtist": "Coldplay", "strArtistThumb": "https://r2.theaudiodb.com/b.jpg",
              "strMusicBrainzID": MBID },
        ]});
        let found = pick_audiodb(&body, "coldplay").unwrap();
        assert_eq!(found.urls, ["https://r2.theaudiodb.com/b.jpg"]);
        assert_eq!(found.mbid.as_deref(), Some(MBID));
        // Known artist without a thumb: no URL, but the MBID still helps fanart.tv.
        let bare = json!({ "artists": [{ "strArtist": "Coldplay", "strArtistThumb": null,
                                         "strMusicBrainzID": MBID }] });
        let found = pick_audiodb(&bare, "Coldplay").unwrap();
        assert!(found.urls.is_empty());
        assert_eq!(found.mbid.as_deref(), Some(MBID));
        assert!(pick_audiodb(&json!({ "artists": null }), "Coldplay").is_none());
        // Alternate names (e.g. localized CJK / English names, comma or ideographic-comma separated).
        let alt = json!({ "artists": [
            { "strArtist": "鸣潮先约电台", "strArtistAlternate": "Wuthering Waves",
              "strArtistThumb": "https://r2.theaudiodb.com/wuwa.jpg", "strMusicBrainzID": MBID },
            { "strArtist": "Jay Chou", "strArtistAlternate": "周杰倫, 周杰伦",
              "strArtistThumb": "https://r2.theaudiodb.com/jay.jpg" },
            { "strArtist": "G.E.M.", "strArtistAlternate": "鄧紫棋、邓紫棋 ",
              "strArtistThumb": "https://r2.theaudiodb.com/gem.jpg" },
        ]});
        let wuwa = pick_audiodb(&alt, "Wuthering Waves").unwrap();
        assert_eq!(wuwa.urls, ["https://r2.theaudiodb.com/wuwa.jpg"]);
        assert_eq!(wuwa.mbid.as_deref(), Some(MBID));
        assert_eq!(
            pick_audiodb(&alt, "周杰伦").unwrap().urls,
            ["https://r2.theaudiodb.com/jay.jpg"]
        );
        assert_eq!(
            pick_audiodb(&alt, "鄧紫棋").unwrap().urls,
            ["https://r2.theaudiodb.com/gem.jpg"]
        );
        // Slash-separated band names like AC/DC must not split into unrelated short tokens.
        let slash = json!({ "artists": [
            { "strArtist": "ACDC", "strArtistAlternate": "AC/DC",
              "strArtistThumb": "https://r2.theaudiodb.com/acdc.jpg" },
        ]});
        assert!(pick_audiodb(&slash, "AC/DC").is_some());
        assert!(pick_audiodb(&slash, "AC").is_none());
        assert!(pick_audiodb(&slash, "DC").is_none());
        // Foreign hosts are never downloaded.
        let foreign = json!({ "artists": [{ "strArtist": "X", "strArtistThumb": "https://evil.example/x.jpg" }] });
        assert!(pick_audiodb(&foreign, "X").unwrap().urls.is_empty());
    }

    #[test]
    fn fanart_thumbs_are_ordered_by_likes() {
        let body = json!({ "artistthumb": [
            { "url": "https://assets.fanart.tv/fanart/music/x/artistthumb/a.jpg", "likes": "1" },
            { "url": "https://assets.fanart.tv/fanart/music/x/artistthumb/b.jpg", "likes": "7" },
            { "url": "https://elsewhere.example/c.jpg", "likes": "9" },
        ]});
        assert_eq!(
            pick_fanart(&body),
            [
                "https://assets.fanart.tv/fanart/music/x/artistthumb/b.jpg",
                "https://assets.fanart.tv/fanart/music/x/artistthumb/a.jpg",
            ]
        );
        assert!(pick_fanart(&json!({ "name": "Coldplay" })).is_empty());
    }

    #[test]
    fn discogs_artists_match_without_their_disambiguation() {
        let body = json!({ "results": [
            { "title": "Ado (3)", "cover_image": "https://i.discogs.com/ado3.jpg" },
            { "title": "Ado", "cover_image": "https://i.discogs.com/ado.jpg" },
        ]});
        assert_eq!(pick_discogs(&body, "ado").unwrap(), ["https://i.discogs.com/ado3.jpg"]);
        let spacer = json!({ "results": [
            { "title": "Nobody", "cover_image": "https://st.discogs.com/images/spacer.gif" },
        ]});
        assert!(pick_discogs(&spacer, "Nobody").is_none());
    }

    #[test]
    fn musicbrainz_needs_a_confident_exact_name_or_alias() {
        let body = json!({ "artists": [
            { "id": MBID, "name": "Coldplay", "score": 100 },
        ]});
        assert_eq!(pick_musicbrainz_artist(&body, "coldplay").as_deref(), Some(MBID));
        let alias = json!({ "artists": [
            { "id": MBID, "name": "鸣潮先约电台", "score": 100,
              "aliases": [{ "name": "鳴潮" }, { "name": "Wuthering Waves" }] },
        ]});
        assert_eq!(
            pick_musicbrainz_artist(&alias, "Wuthering Waves").as_deref(),
            Some(MBID)
        );
        let weak = json!({ "artists": [{ "id": MBID, "name": "Coldplay", "score": 60 }] });
        assert!(pick_musicbrainz_artist(&weak, "Coldplay").is_none());
        let other = json!({ "artists": [{ "id": MBID, "name": "Coldplayer", "score": 95 }] });
        assert!(pick_musicbrainz_artist(&other, "Coldplay").is_none());
    }

    #[test]
    fn sources_need_their_keys_and_only_send_safe_ones() {
        let mut s = ArtistSources::default();
        assert!(!s.any_ready());
        s.theaudiodb = true;
        assert_eq!(s.theaudiodb(), Some((THEAUDIODB_FREE_KEY.to_owned(), false)));
        s.theaudiodb_key = " abc123 ".to_owned();
        assert_eq!(s.theaudiodb(), Some(("abc123".to_owned(), true)));
        s.theaudiodb_key = "../x".to_owned();
        assert_eq!(s.theaudiodb(), Some((THEAUDIODB_FREE_KEY.to_owned(), false)));
        s.theaudiodb = false;
        s.fanart = true;
        assert!(!s.any_ready(), "fanart.tv without a key");
        s.fanart_key = "k3y".to_owned();
        assert!(s.any_ready());
        assert_eq!(s.fanart(), Some(("k3y".to_owned(), None)));
        // A build with a project key: it is the api_key, the personal key the client_key.
        s.fanart_project_key = "proj".to_owned();
        assert_eq!(s.fanart(), Some(("proj".to_owned(), Some("k3y".to_owned()))));
        s.fanart_key = String::new();
        assert_eq!(s.fanart(), Some(("proj".to_owned(), None)));
        s.fanart = false;
        assert_eq!(s.fanart(), None);
    }

    #[test]
    fn only_an_added_service_or_a_new_key_widens_the_sources() {
        let before = ArtistSources {
            deezer: true,
            fanart: true,
            fanart_key: "old".to_owned(),
            ..ArtistSources::default()
        };
        let mut after = before.clone();
        assert!(!after.widens(&before));
        after.deezer = false;
        assert!(!after.widens(&before), "turning one off");
        after.netease = true;
        assert!(after.widens(&before));
        let mut key = before.clone();
        key.fanart_key = "new".to_owned();
        assert!(key.widens(&before));
        key.fanart_key = String::new();
        assert!(!key.widens(&before), "clearing a key");
        let mut built_in = ArtistSources { fanart: true, ..ArtistSources::default() };
        built_in.fanart_project_key = "proj".to_owned();
        let off = ArtistSources { fanart: false, ..built_in.clone() };
        assert!(built_in.widens(&off), "turning on fanart.tv with a built-in key");
        let mut personal = built_in.clone();
        personal.fanart_key = "mine".to_owned();
        assert!(personal.widens(&built_in), "adding a personal key to the built-in one");
        assert!(
            !built_in.widens(&personal),
            "clearing a personal key when a built-in key remains"
        );
        let adb_free = ArtistSources { theaudiodb: true, ..ArtistSources::default() };
        let mut adb_own = adb_free.clone();
        adb_own.theaudiodb_key = "supporter".to_owned();
        assert!(adb_own.widens(&adb_free), "adding an own TheAudioDB key");
        assert!(
            !adb_free.widens(&adb_own),
            "clearing an own TheAudioDB key back to the free key"
        );
        let mut discogs = before.clone();
        discogs.discogs = true;
        assert!(!discogs.widens(&before), "Discogs without a token");
        discogs.discogs_token = "tok".to_owned();
        assert!(discogs.widens(&before));
    }

    #[test]
    fn artist_lookup_names_splits_credits_and_drops_generic_entries() {
        assert_eq!(
            artist_lookup_names("アトラスサウンドチーム; ATLUS GAME MUSIC"),
            vec!["アトラスサウンドチーム", "ATLUS GAME MUSIC"]
        );
        assert_eq!(
            artist_lookup_names("战双帕弥什/GhostFinal"),
            vec!["战双帕弥什", "GhostFinal"]
        );
        assert_eq!(
            artist_lookup_names("战双帕弥什/Kinoko蘑菇/GhostFinal/Vanguard Sound"),
            vec!["战双帕弥什", "Kinoko蘑菇", "GhostFinal", "Vanguard Sound"]
        );
        assert_eq!(artist_lookup_names("AC/DC"), vec!["AC/DC"]);
        assert_eq!(
            artist_lookup_names("Wuthering Waves, Aurora Sky & Laura Shigihara"),
            vec!["Wuthering Waves", "Aurora Sky", "Laura Shigihara"]
        );
        assert_eq!(
            artist_lookup_names("エミリア(CV:高橋李依)"),
            vec!["エミリア(CV:高橋李依)", "高橋李依"]
        );
        assert_eq!(
            artist_lookup_names("レム（CV：水瀬いのり）"),
            vec!["レム（CV：水瀬いのり）", "水瀬いのり"]
        );
        assert_eq!(artist_lookup_names("Various Artists feat. Ado"), vec!["Ado"]);
        assert!(artist_lookup_names("Various Artists").is_empty());
        assert!(artist_lookup_names("Unknown Artist").is_empty());
        assert_eq!(PROVIDER_ORDER[0], ArtistProvider::Netease);
        assert_eq!(PROVIDER_ORDER[PROVIDER_ORDER.len() - 1], ArtistProvider::Deezer);
    }
}


