use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use thiserror::Error;

use crate::artwork_lookup::USER_AGENT;
use crate::artwork_lookup::normalize::{
    collapse_spaces, contains_cjk, is_generic_album, is_generic_artist, normalize_for_match,
    primary_artist,
};

mod kugou;
mod lrclib;
mod lyrics_ovh;
mod netease;

pub(super) const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const HTTP_TIMEOUT: Duration = Duration::from_secs(6);
pub(super) const OVH_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const OVH_TIMEOUT: Duration = Duration::from_secs(4);
pub(super) const MAX_BODY_BYTES: u64 = 1024 * 1024;
pub(super) const LRCLIB_BASE_GAP: Duration = Duration::from_millis(60);
pub(super) const LRCLIB_MAX_GAP: Duration = Duration::from_millis(1000);
pub(super) const NETEASE_BASE_GAP: Duration = Duration::from_millis(140);
pub(super) const NETEASE_MAX_GAP: Duration = Duration::from_millis(1500);
pub(super) const KUGOU_BASE_GAP: Duration = Duration::from_millis(110);
pub(super) const KUGOU_MAX_GAP: Duration = Duration::from_millis(1200);
pub(super) const OVH_BASE_GAP: Duration = Duration::from_millis(180);
pub(super) const OVH_MAX_GAP: Duration = Duration::from_millis(1500);
const THROTTLE_BACKOFF_SECS: [u64; 5] = [5, 12, 25, 45, 60];
pub(super) const MIN_AUTO_SCORE: i32 = 45;
pub(super) const SYNCED_SCORE_BONUS: i32 = 25;
pub(super) const MIN_META_PREFILTER: i32 = MIN_AUTO_SCORE - SYNCED_SCORE_BONUS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LyricProviders {
    pub lrclib: bool,
    pub netease: bool,
    pub kugou: bool,
    pub lyrics_ovh: bool,
}

impl Default for LyricProviders {
    fn default() -> Self {
        Self {
            lrclib: true,
            netease: true,
            kugou: true,
            lyrics_ovh: true,
        }
    }
}

impl LyricProviders {
    pub fn from_settings(s: &rustygrade_core::AppSettings) -> Self {
        Self {
            lrclib: s.lyrics_lrclib,
            netease: s.lyrics_netease,
            kugou: s.lyrics_kugou,
            lyrics_ovh: s.lyrics_ovh,
        }
    }

    pub fn any_enabled(&self) -> bool {
        self.lrclib || self.netease || self.kugou || self.lyrics_ovh
    }

    pub fn enabled_count(&self) -> usize {
        usize::from(self.lrclib)
            + usize::from(self.netease)
            + usize::from(self.kugou)
            + usize::from(self.lyrics_ovh)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: Option<f64>,
}

impl LyricQuery {
    pub fn normalized(
        title: &str,
        artist: &str,
        album: &str,
        duration_s: Option<f64>,
    ) -> Self {
        Self {
            title: collapse_spaces(title),
            artist: collapse_spaces(artist),
            album: collapse_spaces(album),
            duration_s: duration_s.filter(|d| d.is_finite() && *d > 0.0),
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.title.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricCandidate {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: Option<f64>,
    pub synced_lyrics: Option<String>,
    pub plain_lyrics: Option<String>,
    pub instrumental: bool,
    pub source: &'static str,
    pub best: bool,
}

impl LyricCandidate {
    pub fn is_synced(&self) -> bool {
        self.synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn best_text(&self) -> Option<&str> {
        if let Some(s) = self.synced_lyrics.as_deref()
            && !s.trim().is_empty()
        {
            return Some(s.trim());
        }
        if let Some(p) = self.plain_lyrics.as_deref()
            && !p.trim().is_empty()
        {
            return Some(p.trim());
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FetchLyricsError {
    #[error("Track title is required to look up lyrics.")]
    InvalidQuery,
    #[error("No lyrics API providers are enabled.")]
    Disabled,
    #[error("Lyrics lookup cancelled.")]
    Cancelled,
    #[error("No matching lyrics found.")]
    NotFound,
    #[error("Lyrics provider rate-limited; cooling down.")]
    RateLimited,
    #[error("Network error while fetching lyrics.")]
    Network,
}

struct GateState {
    next_slot: Option<Instant>,
    current_gap: Duration,
    cooldown_until: Option<Instant>,
    consecutive_throttles: u32,
    success_streak: u32,
}

/// Shared per-provider pacer with adaptive rate-limit backoff and cooldowns.
pub(super) struct ProviderGate {
    base_gap: Duration,
    max_gap: Duration,
    state: Mutex<GateState>,
}

impl ProviderGate {
    fn new(base_gap: Duration, max_gap: Duration) -> Self {
        Self {
            base_gap,
            max_gap,
            state: Mutex::new(GateState {
                next_slot: None,
                current_gap: base_gap,
                cooldown_until: None,
                consecutive_throttles: 0,
                success_streak: 0,
            }),
        }
    }

    pub(super) fn remaining_cooldown(&self) -> Option<Duration> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let until = guard.cooldown_until?;
        let now = Instant::now();
        (until > now).then(|| until.saturating_duration_since(now))
    }

    pub(super) fn acquire(
        &self,
        cancel: &AtomicBool,
        wait_cooldown: bool,
    ) -> Result<(), FetchLyricsError> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FetchLyricsError::Cancelled);
            }
            let (cooldown, wait_until) = {
                let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let now = Instant::now();
                if let Some(until) = guard.cooldown_until
                    && until > now
                {
                    (Some(until), None)
                } else {
                    let next = match guard.next_slot {
                        Some(prev) => (prev + guard.current_gap).max(now),
                        None => now,
                    };
                    guard.next_slot = Some(next);
                    (None, Some(next))
                }
            };

            if let Some(until) = cooldown {
                if !wait_cooldown {
                    return Err(FetchLyricsError::RateLimited);
                }
                if !sleep_cancellable(until, cancel) {
                    return Err(FetchLyricsError::Cancelled);
                }
                continue;
            }

            if let Some(until) = wait_until
                && !sleep_cancellable(until, cancel)
            {
                return Err(FetchLyricsError::Cancelled);
            }
            return Ok(());
        }
    }

    pub(super) fn record_success(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.consecutive_throttles = 0;
        guard.success_streak = guard.success_streak.saturating_add(1);
        if guard.current_gap > self.base_gap && guard.success_streak >= 4 {
            guard.current_gap = (guard.current_gap * 3 / 4).max(self.base_gap);
            guard.success_streak = 0;
        }
    }

    pub(super) fn record_throttle(&self, retry_after: Option<Duration>) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        if !guard.cooldown_until.is_some_and(|u| u > now) {
            guard.consecutive_throttles = (guard.consecutive_throttles + 1).min(5);
            guard.success_streak = 0;
            let doubled = guard.current_gap.saturating_mul(2).min(self.max_gap);
            guard.current_gap = doubled.max(self.base_gap);
        }
        let idx = (guard.consecutive_throttles.saturating_sub(1) as usize)
            .min(THROTTLE_BACKOFF_SECS.len() - 1);
        let wait = retry_after
            .map(|d| d.clamp(Duration::from_secs(2), Duration::from_secs(60)))
            .unwrap_or_else(|| Duration::from_secs(THROTTLE_BACKOFF_SECS[idx]));
        let target = now + wait;
        guard.cooldown_until = Some(match guard.cooldown_until {
            Some(prev) => prev.max(target),
            None => target,
        });
        guard.next_slot = Some(match guard.next_slot {
            Some(prev) => prev.max(target),
            None => target,
        });
    }

    pub(super) fn record_overload(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        if !guard.cooldown_until.is_some_and(|u| u > now) {
            let scaled = (guard.current_gap * 3 / 2)
                .min(self.max_gap)
                .max(self.base_gap);
            guard.current_gap = scaled;
            guard.success_streak = 0;
            let target = now + Duration::from_secs(3);
            guard.cooldown_until = Some(target);
            guard.next_slot = Some(match guard.next_slot {
                Some(prev) => prev.max(target),
                None => target,
            });
        }
    }
}

fn sleep_cancellable(until: Instant, cancel: &AtomicBool) -> bool {
    while Instant::now() < until {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let rem = until.saturating_duration_since(Instant::now());
        std::thread::sleep(rem.min(Duration::from_millis(50)));
    }
    !cancel.load(Ordering::Relaxed)
}

pub(super) fn parse_retry_after(resp: &ureq::http::Response<ureq::Body>) -> Option<Duration> {
    let raw = resp.headers().get("retry-after")?.to_str().ok()?.trim();
    let secs: u64 = raw.parse().ok()?;
    Some(Duration::from_secs(secs))
}

pub struct OnlineLyricsResolver {
    pub(super) agent: ureq::Agent,
    pub(super) ovh_agent: ureq::Agent,
    pub(super) lrclib_gate: ProviderGate,
    pub(super) netease_gate: ProviderGate,
    pub(super) kugou_gate: ProviderGate,
    pub(super) ovh_gate: ProviderGate,
}

impl Default for OnlineLyricsResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl OnlineLyricsResolver {
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(HTTP_CONNECT_TIMEOUT))
            .timeout_global(Some(HTTP_TIMEOUT))
            .https_only(true)
            .max_redirects(3)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .build();
        let ovh_config = ureq::Agent::config_builder()
            .timeout_connect(Some(OVH_CONNECT_TIMEOUT))
            .timeout_global(Some(OVH_TIMEOUT))
            .https_only(true)
            .max_redirects(3)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .build();
        Self {
            agent: config.new_agent(),
            ovh_agent: ovh_config.new_agent(),
            lrclib_gate: ProviderGate::new(LRCLIB_BASE_GAP, LRCLIB_MAX_GAP),
            netease_gate: ProviderGate::new(NETEASE_BASE_GAP, NETEASE_MAX_GAP),
            kugou_gate: ProviderGate::new(KUGOU_BASE_GAP, KUGOU_MAX_GAP),
            ovh_gate: ProviderGate::new(OVH_BASE_GAP, OVH_MAX_GAP),
        }
    }

    pub fn shared_resolver() -> &'static Self {
        static SHARED: OnceLock<OnlineLyricsResolver> = OnceLock::new();
        SHARED.get_or_init(Self::new)
    }

    pub(super) fn read_json(
        resp: &mut ureq::http::Response<ureq::Body>,
    ) -> Result<Value, FetchLyricsError> {
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES)
            .read_to_vec()
            .map_err(|_| FetchLyricsError::Network)?;
        serde_json::from_slice(&bytes).map_err(|_| FetchLyricsError::Network)
    }

    pub fn search_lrclib(
        &self,
        query: &LyricQuery,
        cancel: &AtomicBool,
    ) -> Result<Vec<LyricCandidate>, FetchLyricsError> {
        lrclib::search(self, query, cancel, false)
    }

    pub fn search_netease(
        &self,
        query: &LyricQuery,
        cancel: &AtomicBool,
    ) -> Result<Vec<LyricCandidate>, FetchLyricsError> {
        netease::search(self, query, cancel, false)
    }

    pub fn search_kugou(
        &self,
        query: &LyricQuery,
        cancel: &AtomicBool,
    ) -> Result<Vec<LyricCandidate>, FetchLyricsError> {
        kugou::search(self, query, cancel, false)
    }

    pub fn search_lyrics_ovh(
        &self,
        query: &LyricQuery,
        cancel: &AtomicBool,
    ) -> Result<Vec<LyricCandidate>, FetchLyricsError> {
        lyrics_ovh::search(self, query, cancel, false)
    }

    /// Automatic best-match resolver for batch fetching:
    /// 1) LRCLIB `/api/search` (returns early on synced hit);
    /// 2) NetEase + KuGou concurrently when enabled;
    /// 3) Lyrics.ovh fallback with tight timeout when no better match was found.
    ///
    /// Providers in cooldown are skipped immediately while another provider can still answer, or
    /// waited out once when every enabled provider is simultaneously cooling down.
    pub fn fetch_best(
        &self,
        query: &LyricQuery,
        providers: LyricProviders,
        cancel: &AtomicBool,
    ) -> Result<LyricCandidate, FetchLyricsError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(FetchLyricsError::Cancelled);
        }
        if !query.is_valid() {
            return Err(FetchLyricsError::InvalidQuery);
        }
        if !providers.any_enabled() {
            return Err(FetchLyricsError::Disabled);
        }

        let sole_provider = providers.enabled_count() == 1;
        let mut had_network_error = false;
        let mut had_rate_limit = false;
        let mut any_provider_ran = false;

        for attempt in 0..2 {
            let wait_cooldown = sole_provider || attempt > 0;
            let mut best_plain: Option<LyricCandidate> = None;

            if providers.lrclib {
                match lrclib::search(self, query, cancel, wait_cooldown) {
                    Ok(mut cands) => {
                        any_provider_ran = true;
                        if let Some(mut chosen) = cands.drain(..).find(|c| {
                            !c.instrumental
                                && c.best_text().is_some()
                                && score_candidate(query, c) >= MIN_AUTO_SCORE
                        }) {
                            if chosen.is_synced() || (!providers.netease && !providers.kugou) {
                                chosen.best = true;
                                return Ok(chosen);
                            }
                            best_plain = Some(chosen);
                        }
                    }
                    Err(FetchLyricsError::Cancelled) => return Err(FetchLyricsError::Cancelled),
                    Err(FetchLyricsError::RateLimited) => had_rate_limit = true,
                    Err(FetchLyricsError::Network) => {
                        any_provider_ran = true;
                        had_network_error = true;
                    }
                    Err(_) => any_provider_ran = true,
                }
            }

            if cancel.load(Ordering::Relaxed) {
                return Err(FetchLyricsError::Cancelled);
            }

            if providers.netease || providers.kugou {
                let (ne_res, kg_res) = if providers.netease && providers.kugou {
                    std::thread::scope(|scope| {
                        let ne =
                            scope.spawn(|| netease::fetch_best(self, query, cancel, wait_cooldown));
                        let kg =
                            scope.spawn(|| kugou::fetch_best(self, query, cancel, wait_cooldown));
                        (
                            ne.join().unwrap_or(Err(FetchLyricsError::Network)),
                            kg.join().unwrap_or(Err(FetchLyricsError::Network)),
                        )
                    })
                } else if providers.netease {
                    (
                        netease::fetch_best(self, query, cancel, wait_cooldown),
                        Err(FetchLyricsError::Disabled),
                    )
                } else {
                    (
                        Err(FetchLyricsError::Disabled),
                        kugou::fetch_best(self, query, cancel, wait_cooldown),
                    )
                };

                for (enabled, res) in [(providers.netease, &ne_res), (providers.kugou, &kg_res)] {
                    if !enabled {
                        continue;
                    }
                    match res {
                        Err(FetchLyricsError::Cancelled) => {
                            return Err(FetchLyricsError::Cancelled);
                        }
                        Err(FetchLyricsError::RateLimited) => had_rate_limit = true,
                        Err(FetchLyricsError::Network) => {
                            any_provider_ran = true;
                            had_network_error = true;
                        }
                        _ => any_provider_ran = true,
                    }
                }

                let ne_cand = ne_res.ok();
                let kg_cand = kg_res.ok();
                if let Some(mut synced) = ne_cand
                    .as_ref()
                    .filter(|c| c.is_synced())
                    .cloned()
                    .or_else(|| kg_cand.as_ref().filter(|c| c.is_synced()).cloned())
                {
                    synced.best = true;
                    return Ok(synced);
                }

                let plain_pool = [
                    ne_cand.map(|c| (3u8, c)),
                    kg_cand.map(|c| (2u8, c)),
                    best_plain.take().map(|c| (1u8, c)),
                ];
                if let Some((_, mut cand)) = plain_pool
                    .into_iter()
                    .flatten()
                    .max_by_key(|(prio, c)| (score_candidate(query, c), *prio))
                {
                    cand.best = true;
                    return Ok(cand);
                }
            } else if let Some(mut cand) = best_plain.take() {
                cand.best = true;
                return Ok(cand);
            }

            if cancel.load(Ordering::Relaxed) {
                return Err(FetchLyricsError::Cancelled);
            }

            if providers.lyrics_ovh && !should_skip_ovh(query, providers) {
                match lyrics_ovh::search(self, query, cancel, wait_cooldown) {
                    Ok(mut cands) => {
                        any_provider_ran = true;
                        if let Some(mut first) = cands.drain(..).find(|c| c.best_text().is_some()) {
                            first.best = true;
                            return Ok(first);
                        }
                    }
                    Err(FetchLyricsError::Cancelled) => return Err(FetchLyricsError::Cancelled),
                    Err(FetchLyricsError::RateLimited) => had_rate_limit = true,
                    Err(FetchLyricsError::Network) => {
                        any_provider_ran = true;
                        had_network_error = true;
                    }
                    Err(_) => any_provider_ran = true,
                }
            }

            if attempt == 0 && had_rate_limit && !any_provider_ran {
                let min_wait = [
                    providers.lrclib.then(|| self.lrclib_gate.remaining_cooldown()),
                    providers
                        .netease
                        .then(|| self.netease_gate.remaining_cooldown()),
                    providers.kugou.then(|| self.kugou_gate.remaining_cooldown()),
                    (providers.lyrics_ovh && !should_skip_ovh(query, providers))
                        .then(|| self.ovh_gate.remaining_cooldown()),
                ]
                .into_iter()
                .flatten()
                .flatten()
                .min();
                if let Some(wait) = min_wait
                    && !wait.is_zero()
                {
                    if !sleep_cancellable(Instant::now() + wait, cancel) {
                        return Err(FetchLyricsError::Cancelled);
                    }
                    continue;
                }
            }
            break;
        }

        if cancel.load(Ordering::Relaxed) {
            Err(FetchLyricsError::Cancelled)
        } else if had_network_error {
            Err(FetchLyricsError::Network)
        } else if had_rate_limit && !any_provider_ran {
            Err(FetchLyricsError::RateLimited)
        } else {
            Err(FetchLyricsError::NotFound)
        }
    }
}

pub(super) fn should_skip_ovh(query: &LyricQuery, providers: LyricProviders) -> bool {
    is_generic_artist(&query.artist)
        || (contains_cjk(&query.title) && (providers.lrclib || providers.netease || providers.kugou))
}

pub(super) fn has_lrc_timestamps(text: &str) -> bool {
    text.lines().any(|raw| {
        let line = raw.trim_start();
        let Some(rest) = line.strip_prefix('[') else {
            return false;
        };
        let mut chars = rest.chars();
        let d1 = chars.next().is_some_and(|c| c.is_ascii_digit());
        let d2 = chars.next().is_some_and(|c| c.is_ascii_digit());
        let colon = chars.next() == Some(':');
        d1 && d2 && colon && chars.next().is_some_and(|c| c.is_ascii_digit())
    })
}

pub(super) fn normalize_lyric_text(raw: &str) -> String {
    raw.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

pub(super) fn is_placeholder_lyrics(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let non_empty_lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    non_empty_lines.len() <= 2
        && non_empty_lines.iter().any(|l| {
            l.contains("暂无歌词")
                || l.contains("纯音乐，请欣赏")
                || l.contains("纯音乐,请欣赏")
                || l.contains("此歌曲为没有填词的纯音乐")
                || l.contains("该歌曲为没有填词的纯音乐")
        })
}

pub(super) fn score_metadata(
    query: &LyricQuery,
    cand_title: &str,
    cand_artist: &str,
    cand_album: &str,
    cand_duration_s: Option<f64>,
) -> i32 {
    let mut score = 0i32;

    let q_title = normalize_for_match(&query.title);
    let c_title = normalize_for_match(cand_title);
    if !q_title.is_empty() && !c_title.is_empty() {
        if q_title == c_title {
            score += 45;
        } else if c_title.contains(&q_title) || q_title.contains(&c_title) {
            score += 20;
        } else if contains_cjk(cand_title) && !contains_cjk(&query.title) {
            // Romaji/localized title searching an original CJK entry on NetEase/KuGou.
            score -= 5;
        } else {
            score -= 25;
        }
    }

    if !is_generic_artist(&query.artist) {
        let q_artist = normalize_for_match(&query.artist);
        let q_primary = normalize_for_match(primary_artist(&query.artist));
        let c_artist = normalize_for_match(cand_artist);
        let c_primary = normalize_for_match(primary_artist(cand_artist));
        if !c_artist.is_empty() {
            if q_artist == c_artist || (!q_primary.is_empty() && q_primary == c_primary) {
                score += 35;
            } else if c_artist.contains(&q_primary)
                || q_artist.contains(&c_primary)
                || c_artist.contains(&q_artist)
            {
                score += 18;
            } else if !(contains_cjk(cand_artist) && !contains_cjk(&query.artist)) {
                score -= 30;
            }
        }
    }

    let q_album = normalize_for_match(&query.album);
    let c_album = normalize_for_match(cand_album);
    if !q_album.is_empty() && !is_generic_album(&query.album) && !c_album.is_empty() {
        if q_album == c_album {
            score += 12;
        } else if c_album.contains(&q_album) || q_album.contains(&c_album) {
            score += 6;
        }
    }

    if let (Some(qd), Some(cd)) = (query.duration_s, cand_duration_s)
        && qd > 0.0
        && cd > 0.0
    {
        let diff = (qd - cd).abs();
        if diff <= 2.0 {
            score += 20;
        } else if diff <= 5.0 {
            score += 12;
        } else if diff <= 12.0 {
            score += 5;
        } else if diff > 25.0 {
            score -= 15;
        }
    }

    score
}

pub(super) fn score_candidate(query: &LyricQuery, cand: &LyricCandidate) -> i32 {
    let mut score = score_metadata(
        query,
        &cand.title,
        &cand.artist,
        &cand.album,
        cand.duration_s,
    );
    if cand.is_synced() {
        score += SYNCED_SCORE_BONUS;
    }
    score
}

pub(super) fn rank_candidates(
    query: &LyricQuery,
    candidates: Vec<LyricCandidate>,
) -> Vec<LyricCandidate> {
    let mut seen = std::collections::HashSet::new();
    let mut scored: Vec<(i32, LyricCandidate)> = candidates
        .into_iter()
        .filter(|c| seen.insert(c.id.clone()))
        .map(|c| (score_candidate(query, &c), c))
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out: Vec<LyricCandidate> = scored.into_iter().map(|(_, c)| c).collect();
    if let Some(first) = out.first_mut()
        && score_candidate(query, first) >= MIN_AUTO_SCORE
    {
        first.best = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrclib_ranking_prefers_synced_and_close_duration() {
        let q = LyricQuery::normalized("Usseewa", "Ado", "Kyougen", Some(206.0));
        let plain = lrclib::parse_item(&serde_json::json!({
            "id": 10,
            "trackName": "Usseewa",
            "artistName": "Ado",
            "albumName": "Kyougen",
            "duration": 206.0,
            "instrumental": false,
            "plainLyrics": "plain",
            "syncedLyrics": null
        }))
        .unwrap();
        let synced = lrclib::parse_item(&serde_json::json!({
            "id": 11,
            "trackName": "Usseewa",
            "artistName": "Ado",
            "albumName": "Kyougen",
            "duration": 206.5,
            "instrumental": false,
            "plainLyrics": "plain",
            "syncedLyrics": "[00:01.00] synced"
        }))
        .unwrap();
        let wrong_artist = lrclib::parse_item(&serde_json::json!({
            "id": 12,
            "trackName": "Usseewa",
            "artistName": "Someone Else",
            "albumName": "Cover",
            "duration": 240.0,
            "instrumental": false,
            "plainLyrics": "cover",
            "syncedLyrics": null
        }))
        .unwrap();

        let ranked = rank_candidates(&q, vec![plain, wrong_artist, synced]);
        assert_eq!(ranked.len(), 3);
        assert_eq!(ranked[0].id, "lrclib:11");
        assert!(ranked[0].best);
        assert!(score_candidate(&q, &ranked[0]) >= MIN_AUTO_SCORE);
        assert!(score_candidate(&q, &ranked[2]) < MIN_AUTO_SCORE);
    }

    #[test]
    fn cross_script_ost_matching_accepts_cjk_title_with_matching_artist_and_duration() {
        let q = LyricQuery::normalized("Usseewa", "Ado", "Kyougen", Some(206.0));
        let cjk_synced = LyricCandidate {
            id: "netease:1".to_owned(),
            title: "うっせぇわ".to_owned(),
            artist: "Ado".to_owned(),
            album: "狂言".to_owned(),
            duration_s: Some(206.0),
            synced_lyrics: Some("[00:16.41] ちっちゃな頃から優等生".to_owned()),
            plain_lyrics: None,
            instrumental: false,
            source: "NETEASE",
            best: false,
        };
        assert!(score_candidate(&q, &cjk_synced) >= MIN_AUTO_SCORE);
    }

    #[test]
    fn netease_placeholder_and_kugou_base64_and_timestamps_work() {
        assert!(has_lrc_timestamps("[00:12.34] hello"));
        assert!(!has_lrc_timestamps("hello\nworld"));
        assert!(is_placeholder_lyrics("[00:00.00]暂无歌词"));
        assert!(is_placeholder_lyrics("纯音乐，请欣赏"));
        assert!(!is_placeholder_lyrics("[00:01.00] Real lyrics line"));

        let b64 = "W2lkOiQwMDAwMDAwMF0NClswMDowMC4wMF3jgYbjgaPjgZvjgYfjgo8=";
        let decoded = kugou::decode_base64(b64).unwrap();
        let text = String::from_utf8(decoded).unwrap();
        assert!(text.contains("[00:00.00]"));

        let parsed = netease::parse_song(&serde_json::json!({
            "id": 1489143949i64,
            "name": "Usseewa",
            "artists": [{"name": "Ado"}],
            "album": {"name": "Usseewa"},
            "duration": 206000
        }))
        .unwrap();
        assert_eq!(parsed.id, 1489143949);
        assert_eq!(parsed.artist, "Ado");
        assert_eq!(parsed.duration_s, Some(206.0));
    }

    #[test]
    fn clean_lyrics_ovh_text_strips_french_header_and_outer_blanks() {
        let raw = "Paroles de la chanson Test by Artist\r\n\r\nLine 1\r\nLine 2\r\n\r\n";
        assert_eq!(lyrics_ovh::clean_ovh_lyrics(raw).as_deref(), Some("Line 1\nLine 2"));
        assert!(lyrics_ovh::clean_ovh_lyrics("   \n  ").is_none());
    }

    #[test]
    fn encodes_lyrics_ovh_path_segments_safely() {
        assert_eq!(
            lyrics_ovh::encode_path_segment("Aimer & Co / 2024"),
            "Aimer%20%26%20Co%20%2F%202024"
        );
    }

    #[test]
    fn ovh_skip_and_prefilter_respect_cjk_and_provider_flags() {
        assert_eq!(MIN_META_PREFILTER, 20);
        let all = LyricProviders::default();
        let ovh_only = LyricProviders {
            lrclib: false,
            netease: false,
            kugou: false,
            lyrics_ovh: true,
        };
        let jp = LyricQuery::normalized("うっせぇわ", "Ado", "", Some(206.0));
        assert!(should_skip_ovh(&jp, all));
        assert!(!should_skip_ovh(&jp, ovh_only));

        let unknown_artist = LyricQuery::normalized("Track", "Unknown Artist", "", None);
        assert!(should_skip_ovh(&unknown_artist, all));
        assert!(should_skip_ovh(&unknown_artist, ovh_only));

        let en = LyricQuery::normalized("Usseewa", "Ado", "", Some(206.0));
        assert!(!should_skip_ovh(&en, all));
    }

    #[test]
    fn provider_gate_backs_off_dedups_burst_and_eases_after_successes() {
        let base = Duration::from_millis(100);
        let max = Duration::from_millis(1000);
        let gate = ProviderGate::new(base, max);
        let cancel = AtomicBool::new(false);

        gate.record_throttle(Some(Duration::from_secs(10)));
        {
            let g = gate.state.lock().unwrap();
            assert_eq!(g.consecutive_throttles, 1);
            assert_eq!(g.current_gap, Duration::from_millis(200));
            assert!(g.cooldown_until.is_some());
        }
        // Concurrent worker burst while already cooling down must not escalate again.
        gate.record_throttle(Some(Duration::from_secs(10)));
        {
            let g = gate.state.lock().unwrap();
            assert_eq!(g.consecutive_throttles, 1);
            assert_eq!(g.current_gap, Duration::from_millis(200));
        }

        assert_eq!(gate.acquire(&cancel, false), Err(FetchLyricsError::RateLimited));

        // Clear cooldown manually and verify 4 consecutive successes ease current_gap toward base.
        gate.state.lock().unwrap().cooldown_until = None;
        for _ in 0..4 {
            gate.record_success();
        }
        {
            let g = gate.state.lock().unwrap();
            assert_eq!(g.consecutive_throttles, 0);
            assert_eq!(g.current_gap, Duration::from_millis(150));
        }
    }

    #[test]
    fn netease_throttle_code_detection_matches_anti_bot_codes() {
        assert!(netease::is_netease_throttled(&serde_json::json!({"code": -460})));
        assert!(netease::is_netease_throttled(&serde_json::json!({"code": 406})));
        assert!(netease::is_netease_throttled(&serde_json::json!({"code": 429})));
        assert!(!netease::is_netease_throttled(&serde_json::json!({"code": 200})));
    }
}
