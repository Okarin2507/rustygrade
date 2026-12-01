//! The track list of the detail page on screen, cached as album/track indices.
//!
//! `App::view` used to clone, sort and evaluate a whole playlist/album per frame
//! (`detail_tracks`). The page instead resolves its rows from `DetailCache`, rebuilt once at the
//! end of `App::update` when the page or one of its versions changed. Actions (play, enqueue,
//! menus) still use `detail_tracks`, which clones only when the user actually acts.

use std::cmp::Reverse;
use std::sync::Arc;
use std::time::Instant;

use iced::Task;
use rustygrade_core::{SmartPlaylists, Track};

use super::{
    App, DetailCache, DetailItem, Message, PlaylistView, SmartCacheKey, SmartRowsResult, Tab,
    build_detail_items,
};
use crate::pages::{DetailCtx, Page};

/// The background rows of the smart playlist on screen.
///
/// Evaluating a 100k-track list took ~33 ms on the UI thread. The rows are now built in
/// `spawn_blocking`; the previous rows stay on screen while the job runs, and a result is only
/// installed when its generation, page and key still match. A panicked job falls back to the
/// synchronous path so the page cannot stay empty forever.
#[derive(Debug, Default)]
pub(crate) struct SmartRows {
    pub(crate) rows: Arc<[(u32, u32)]>,
    /// Whether every row is currently liked; computed with the rows so the UI does not hash
    /// 100k track ids again when it builds the page cache.
    pub(crate) all_liked: bool,
    pub(crate) key: Option<SmartCacheKey>,
    pending: Option<SmartCacheKey>,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SmartRowsInstall {
    /// The rows were installed; the detail cache must be rebuilt from them.
    Installed,
    /// The blocking task panicked: evaluate synchronously on the UI thread.
    Fallback,
    /// A newer request, another page or a changed key superseded this result.
    Stale,
}

impl SmartRows {
    pub(crate) fn clear(&mut self) {
        self.rows = Arc::default();
        self.all_liked = false;
        self.key = None;
        if self.pending.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Starts a job unless these rows are already cached or one for the same key is in flight.
    fn begin(&mut self, key: SmartCacheKey) -> Option<(u64, SmartCacheKey)> {
        if self.key == Some(key) {
            if self.pending.take().is_some() {
                self.generation = self.generation.wrapping_add(1);
            }
            return None;
        }
        if self.pending == Some(key) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.pending = Some(key);
        Some((self.generation, key))
    }

    pub(crate) fn is_pending_for(&self, id: i64) -> bool {
        self.pending
            .is_some_and(|(pending_id, ..)| pending_id == id)
    }

    /// Whether the rows are valid for `key`.
    pub(crate) fn has_rows(&self, key: SmartCacheKey) -> bool {
        self.key == Some(key)
    }

    fn install(
        &mut self,
        generation: u64,
        job_key: SmartCacheKey,
        current_key: Option<SmartCacheKey>,
        rows: Option<SmartRowsResult>,
    ) -> SmartRowsInstall {
        if generation != self.generation {
            return SmartRowsInstall::Stale;
        }
        if current_key != Some(job_key) {
            if self.pending == Some(job_key) {
                self.pending = None;
            }
            return SmartRowsInstall::Stale;
        }
        match rows {
            Some((rows, all_liked)) => {
                self.rows = rows;
                self.all_liked = all_liked;
                self.key = Some(job_key);
                self.pending = None;
                SmartRowsInstall::Installed
            }
            None => {
                self.pending = None;
                SmartRowsInstall::Fallback
            }
        }
    }

    /// Synchronous fallback used only when the blocking job panicked.
    fn install_now(&mut self, key: SmartCacheKey, rows: Arc<[(u32, u32)]>, all_liked: bool) {
        self.rows = rows;
        self.all_liked = all_liked;
        self.key = Some(key);
        self.pending = None;
    }
}

impl App {
    /// The version tuple `smart_rows` was built for. Lists that never read stats key on `0`, so
    /// recording a play does not invalidate their cache.
    pub(crate) fn smart_cache_key(&self, id: i64) -> SmartCacheKey {
        let stats = if self.smart_list_uses_stats(id) {
            self.stats_version
        } else {
            0
        };
        (
            id,
            self.library_version,
            self.collections_version,
            stats,
            current_day_key(),
        )
    }

    /// Whether the given page's rows depend on play stats: the artist page always does, a smart
    /// list only when its rules or sort read them.
    fn ctx_needs_stats(&self, ctx: &DetailCtx) -> bool {
        match ctx {
            DetailCtx::Artist(_) => true,
            DetailCtx::Playlist(PlaylistView::Smart(id)) => self.smart_list_uses_stats(*id),
            _ => false,
        }
    }

    /// Cache validity at the current versions. A smart page that reads stats keeps its previous
    /// rows while the debounced refresh is pending, so a recorded play never evaluates the smart
    /// list on the UI thread before the debounce fires.
    fn cache_matches(&self, cache: &DetailCache, ctx: &DetailCtx) -> bool {
        let day = current_day_key();
        let smart = matches!(ctx, DetailCtx::Playlist(PlaylistView::Smart(_)));
        if smart && self.stats_debounce.is_some() {
            return cache.ctx == *ctx
                && cache.library_version == self.library_version
                && cache.collections_version == self.collections_version
                && cache.day_key == day;
        }
        cache.is_valid(
            ctx,
            self.library_version,
            self.collections_version,
            self.stats_version,
            day,
            self.ctx_needs_stats(ctx),
        )
    }

    /// The detail page on screen, if any: the same mapping as `current_page`, as a `DetailCtx`.
    pub(crate) fn current_detail_ctx(&self) -> Option<DetailCtx> {
        // The playlist cache is also kept while the smart editor is open, so the page behind the
        // modal still draws; navigation (`current_page`) deliberately treats the editor as a page.
        if self.shown_tab() == super::Tab::Playlists && self.playlist_detail_open {
            return Some(DetailCtx::Playlist(self.playlist_view));
        }
        self.current_page().map(|page| match page {
            Page::Album(key) => DetailCtx::Album(key),
            Page::Artist(key) => DetailCtx::Artist(key),
            Page::Playlist(view) => DetailCtx::Playlist(view),
        })
    }

    /// Whether `cache` belongs to the page on screen, compared without cloning its key.
    fn cache_is_for_current_page(&self, cache: &DetailCache) -> bool {
        use super::{LibraryMode, Tab};
        match self.shown_tab() {
            Tab::Library => match self.library_mode {
                LibraryMode::Albums if self.album_detail_open => {
                    matches!(
                        (&self.selected_album, &cache.ctx),
                        (Some(key), DetailCtx::Album(cached)) if cached == key
                    )
                }
                LibraryMode::Artists if self.artist_detail_open => {
                    matches!(
                        (&self.selected_artist, &cache.ctx),
                        (Some(key), DetailCtx::Artist(cached)) if cached == key
                    )
                }
                _ => false,
            },
            Tab::Playlists if self.playlist_detail_open => {
                matches!(&cache.ctx, DetailCtx::Playlist(view) if *view == self.playlist_view)
            }
            _ => false,
        }
    }

    /// The page cache for drawing, with no `DetailCtx`/`AlbumKey` allocation per frame.
    pub(crate) fn detail_cache_current(&self) -> Option<&DetailCache> {
        let cache = self.detail_cache.as_ref()?;
        if !self.cache_is_for_current_page(cache) {
            return None;
        }
        // Track indices always point into the current album list; a library swap must not draw
        // rows from the previous one.
        if cache.library_version != self.library_version {
            return None;
        }
        let smart_id = match cache.ctx {
            DetailCtx::Playlist(PlaylistView::Smart(id)) => Some(id),
            _ => None,
        };
        let debouncing_stats = smart_id.is_some()
            && self.stats_debounce.is_some()
            && self.ctx_needs_stats(&cache.ctx);
        // While the background rows job for this smart list or the stats debounce runs, keep the
        // previous rows of the same page on screen (no blank page, no synchronous re-evaluation).
        // A collections change during the debounce must not invalidate the rows before it fires.
        if let Some(id) = smart_id
            && (self.smart_rows.is_pending_for(id) || debouncing_stats)
        {
            return Some(cache);
        }
        if cache.collections_version != self.collections_version {
            return None;
        }
        if !debouncing_stats
            && self.ctx_needs_stats(&cache.ctx)
            && cache.stats_version != self.stats_version
        {
            return None;
        }
        if smart_id.is_some() && cache.day_key != current_day_key() {
            return None;
        }
        Some(cache)
    }

    /// Rebuilds the page cache only when the page or a version it depends on changed, and keeps
    /// the smart playlist rows job in step with the page (the only place that starts it).
    pub(crate) fn ensure_detail_cache(&mut self) -> Task<Message> {
        // `apply_library` has installed a new album list but the background snapshot with the new
        // index maps has not landed; building from the old maps could show/play the wrong rows.
        if self.library_view_swap {
            self.detail_cache = None;
            return Task::none();
        }
        let mut tasks = Vec::new();
        match (self.shown_tab(), self.playlist_detail_open, self.playlist_view) {
            (Tab::Playlists, true, PlaylistView::Smart(id)) => {
                tasks.push(self.request_smart_rows(id));
            }
            // Other pages do not draw smart rows; free them and drop any in-flight result.
            _ => self.smart_rows.clear(),
        }
        // Fast path first: no `DetailCtx`/key clone on ordinary ticks and mouse moves.
        if self.detail_cache_current().is_some() {
            return super::batch_tasks(tasks);
        }
        let Some(ctx) = self.current_detail_ctx() else {
            self.detail_cache = None;
            return super::batch_tasks(tasks);
        };
        let day = current_day_key();
        let _span = tracing::debug_span!("ensure_detail_cache", ?ctx).entered();
        let started = Instant::now();
        let mut cache = self.build_detail_cache(&ctx, day);
        cache.library_version = self.library_version;
        cache.collections_version = self.collections_version;
        cache.stats_version = self.stats_version;
        cache.day_key = day;
        self.detail_cache = Some(cache);
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            rows = self.detail_cache.as_ref().map_or(0, |c| c.indices.len()),
            "detail cache built"
        );
        super::batch_tasks(tasks)
    }

    /// The smart page's key, only while that page is the one on screen.
    fn current_smart_key(&self, id: i64) -> Option<SmartCacheKey> {
        (self.shown_tab() == Tab::Playlists
            && self.playlist_detail_open
            && self.playlist_view == PlaylistView::Smart(id))
            .then(|| self.smart_cache_key(id))
    }

    /// Starts a background evaluation of `id`'s rows unless they are cached or already running.
    /// While the 160 ms stats debounce is pending, the old rows stay (the refresh message asks
    /// again); the UI thread never evaluates a smart list here.
    fn request_smart_rows(&mut self, id: i64) -> Task<Message> {
        if self.stats_debounce.is_some() && self.smart_list_uses_stats(id) {
            return Task::none();
        }
        let Some(smart) = self
            .collections
            .smart
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|s| s.id == id)
            .cloned()
        else {
            self.smart_rows.clear();
            return Task::none();
        };
        let key = self.smart_cache_key(id);
        let Some((generation, key)) = self.smart_rows.begin(key) else {
            return Task::none();
        };
        let albums = Arc::clone(&self.albums);
        // Lists that never read stats get an empty snapshot instead of holding the real Arc.
        // Likes are always needed: the rows' `all_liked` flag decides the page header.
        let stats = if SmartPlaylists::uses_stats(&smart) {
            Arc::clone(&self.stats)
        } else {
            Arc::default()
        };
        let liked = Arc::clone(&self.liked_set);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let _span = tracing::debug_span!("smart_rows_build", smart = id).entered();
                    let started = Instant::now();
                    let now_ms = current_unix_ms();
                    let rows: Arc<[(u32, u32)]> = SmartPlaylists::evaluate_indices(
                        &smart,
                        albums.iter().enumerate().flat_map(|(aidx, album)| {
                            album.tracks.iter().enumerate().map(move |(tidx, track)| {
                                (track, album, (aidx as u32, tidx as u32))
                            })
                        }),
                        |tid| stats.get(tid),
                        |tid| liked.contains(tid),
                        now_ms,
                    )
                    .into();
                    let all_liked = !rows.is_empty()
                        && rows.iter().all(|&(aidx, tidx)| {
                            albums
                                .get(aidx as usize)
                                .and_then(|album| album.tracks.get(tidx as usize))
                                .is_some_and(|track| liked.contains(&track.id))
                        });
                    tracing::debug!(
                        elapsed_us = started.elapsed().as_micros(),
                        rows = rows.len(),
                        all_liked,
                        "smart rows built"
                    );
                    (rows, all_liked)
                })
                .await
                .ok()
            },
            move |rows| Message::SmartTracksReady(generation, id, key, rows),
        )
    }

    /// Installs a finished rows job if its generation, page and key all still match; otherwise the
    /// result is dropped. A panicked job falls back to the synchronous evaluation.
    pub(super) fn apply_smart_tracks(
        &mut self,
        generation: u64,
        id: i64,
        key: SmartCacheKey,
        rows: Option<SmartRowsResult>,
    ) -> Task<Message> {
        let current_key = self.current_smart_key(id);
        match self.smart_rows.install(generation, key, current_key, rows) {
            SmartRowsInstall::Installed => {
                self.detail_cache = None;
            }
            SmartRowsInstall::Fallback => {
                self.rebuild_smart_rows_now(id, key);
                self.detail_cache = None;
            }
            SmartRowsInstall::Stale => {}
        }
        Task::none()
    }

    /// Synchronous fallback for a panicked rows task (the only path that may block the UI).
    fn rebuild_smart_rows_now(&mut self, id: i64, key: SmartCacheKey) {
        let Some(smart) = self
            .collections
            .smart
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|s| s.id == id)
        else {
            self.smart_rows.clear();
            return;
        };
        let _span = tracing::debug_span!("rebuild_smart_rows_now").entered();
        let started = Instant::now();
        let rows: Arc<[(u32, u32)]> = SmartPlaylists::evaluate_indices(
            smart,
            self.albums.iter().enumerate().flat_map(|(aidx, album)| {
                album
                    .tracks
                    .iter()
                    .enumerate()
                    .map(move |(tidx, track)| (track, album, (aidx as u32, tidx as u32)))
            }),
            |tid| self.stats.get(tid),
            |tid| self.liked_set.contains(tid),
            current_unix_ms(),
        )
        .into();
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            rows = rows.len(),
            "smart rows rebuilt synchronously"
        );
        let all_liked = !rows.is_empty()
            && rows.iter().all(|&(aidx, tidx)| {
                self.albums
                    .get(aidx as usize)
                    .and_then(|album| album.tracks.get(tidx as usize))
                    .is_some_and(|track| self.liked_set.contains(&track.id))
            });
        self.smart_rows.install_now(key, rows, all_liked);
    }

    fn build_detail_cache(&self, ctx: &DetailCtx, day: i64) -> DetailCache {
        let mut indices: Vec<(u32, u32)> = Vec::new();
        let mut cached_indices: Option<Arc<[(u32, u32)]>> = None;
        let mut cached_all_liked: Option<bool> = None;
        let mut popular: Vec<(u32, u32)> = Vec::new();
        let mut artist_albums: Vec<u32> = Vec::new();
        let mut track_count = 0usize;
        let mut all_liked = false;
        let mut multi_disc = false;

        match ctx {
            DetailCtx::Album(key) => {
                if let Some(&aidx) = self.album_index.get(key)
                    && let Some(album) = self.albums.get(aidx)
                {
                    track_count = album.tracks.len();
                    indices.reserve(track_count);
                    indices.extend((0..track_count).map(|tidx| (aidx as u32, tidx as u32)));
                    multi_disc = album
                        .tracks
                        .first()
                        .is_some_and(|first| album.tracks.iter().any(|t| t.disc_number != first.disc_number));
                    cached_all_liked = Some(
                        !album.tracks.is_empty()
                            && album.tracks.iter().all(|t| self.liked_set.contains(&t.id)),
                    );
                }
            }
            DetailCtx::Artist(key) => {
                if let Some(&aridx) = self.artist_index.get(key)
                    && let Some(artist) = self.artists.get(aridx)
                {
                    artist_albums = artist.album_indices.iter().map(|&i| i as u32).collect();
                    let mut played: Vec<((u32, u32), i32, i64)> = Vec::new();
                    for &aidx in &artist.album_indices {
                        let Some(album) = self.albums.get(aidx) else {
                            continue;
                        };
                        track_count += album.tracks.len();
                        for (tidx, track) in album.tracks.iter().enumerate() {
                            if let Some(s) = self.stats.get(&track.id).filter(|s| s.count > 0) {
                                played.push(((aidx as u32, tidx as u32), s.count, s.last));
                            }
                        }
                    }
                    played.sort_by_key(|&(_, count, last)| (Reverse(count), Reverse(last)));
                    popular = played.into_iter().take(5).map(|(idx, _, _)| idx).collect();
                }
            }
            DetailCtx::Playlist(PlaylistView::Liked) => {
                indices.reserve(self.collections.liked.len());
                for id in &self.collections.liked {
                    if let Some(&(aidx, tidx)) = self.track_map.get(id) {
                        indices.push((aidx as u32, tidx as u32));
                    }
                }
                // Every row in this page came from `collections.liked`.
                cached_all_liked = Some(!indices.is_empty());
            }
            DetailCtx::Playlist(PlaylistView::Custom(id)) => {
                if let Some(playlist) = self.collections.playlists.iter().find(|p| p.id == *id) {
                    indices.reserve(playlist.track_ids.len());
                    for id in &playlist.track_ids {
                        if let Some(&(aidx, tidx)) = self.track_map.get(id) {
                            indices.push((aidx as u32, tidx as u32));
                        }
                    }
                }
            }
            DetailCtx::Playlist(PlaylistView::Smart(id)) => {
                if self.smart_rows.has_rows(self.smart_cache_key(*id)) {
                    cached_indices = Some(Arc::clone(&self.smart_rows.rows));
                    cached_all_liked = Some(self.smart_rows.all_liked);
                }
                // Otherwise the page's job is in flight (or just failed): draw the old rows from
                // `detail_cache_current`, or an empty list until `SmartTracksReady` arrives. Never
                // evaluate the whole library on the UI thread here.
            }
        }

        let index_slice: &[(u32, u32)] = cached_indices.as_deref().unwrap_or(&indices);
        let timed = Instant::now();
        if !matches!(ctx, DetailCtx::Artist(_)) {
            track_count = index_slice.len();
            all_liked = cached_all_liked.unwrap_or_else(|| {
                !index_slice.is_empty()
                    && index_slice
                        .iter()
                        .all(|&(aidx, tidx)| self.track_liked(aidx, tidx))
            });
        }
        let all_liked_us = timed.elapsed().as_micros();

        let timed = Instant::now();
        let quality = Track::album_quality_label_iter(
            index_slice
                .iter()
                .filter_map(|&(aidx, tidx)| self.track_at(aidx, tidx)),
        );
        let quality_us = timed.elapsed().as_micros();
        let timed = Instant::now();
        let items = if matches!(ctx, DetailCtx::Artist(_)) {
            Vec::new()
        } else {
            build_detail_items(
                index_slice
                    .iter()
                    .map(|&(aidx, tidx)| self.track_at(aidx, tidx).map_or(1, |t| t.disc_number)),
                multi_disc,
            )
        };
        let items_us = timed.elapsed().as_micros();
        tracing::debug!(
            rows = index_slice.len(),
            all_liked_us,
            quality_us,
            items_us,
            "detail cache parts"
        );

        DetailCache {
            ctx: ctx.clone(),
            indices: cached_indices.unwrap_or_else(|| Arc::from(indices)),
            popular: Arc::from(popular),
            artist_albums: Arc::from(artist_albums),
            track_count,
            all_liked,
            multi_disc,
            items: Arc::from(items),
            quality,
            library_version: self.library_version,
            collections_version: self.collections_version,
            stats_version: self.stats_version,
            day_key: day,
        }
    }

    /// A cache that still matches `ctx` and every current version, if any.
    pub(crate) fn detail_cache_for(&self, ctx: &DetailCtx) -> Option<&DetailCache> {
        self.detail_cache
            .as_ref()
            .filter(|cache| self.cache_matches(cache, ctx))
    }

    /// Resolves a page's rows through the cache; `detail_tracks` remains the action fallback.
    pub(crate) fn detail_track_ids(&self, ctx: &DetailCtx) -> Vec<String> {
        // Artist rows are drawn from a custom body (popular + album cards), so the page's
        // index list is empty by design; actions still need the full artist track list.
        if matches!(ctx, DetailCtx::Artist(_)) {
            return self
                .detail_tracks(ctx)
                .iter()
                .map(|track| track.id.clone())
                .collect();
        }
        // The action must target the rows on screen, including the previous list kept while a
        // background smart-rows job or the stats debounce is pending.
        if let Some(cache) = self
            .detail_cache_current()
            .filter(|cache| cache.ctx == *ctx)
        {
            return cache
                .indices
                .iter()
                .filter_map(|&(aidx, tidx)| self.track_at(aidx, tidx))
                .map(|track| track.id.clone())
                .collect();
        }
        match self.detail_cache_for(ctx) {
            Some(cache) => cache
                .indices
                .iter()
                .filter_map(|&(aidx, tidx)| self.track_at(aidx, tidx))
                .map(|track| track.id.clone())
                .collect(),
            None => self
                .detail_tracks(ctx)
                .iter()
                .map(|track| track.id.clone())
                .collect(),
        }
    }

    /// `(album_index, track_index)` into `self.albums`.
    #[inline]
    pub(crate) fn track_at(&self, aidx: u32, tidx: u32) -> Option<&Track> {
        self.albums
            .get(aidx as usize)
            .and_then(|album| album.tracks.get(tidx as usize))
    }

    fn track_liked(&self, aidx: u32, tidx: u32) -> bool {
        self.track_at(aidx, tidx)
            .is_some_and(|track| self.liked_set.contains(&track.id))
    }
}

/// Smart playlists can reference relative dates; one rebuild per day is enough for the cache.
pub(crate) fn current_day_key() -> i64 {
    current_unix_ms().div_euclid(86_400_000)
}

fn current_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The rows a detail page draws, borrowed from its cache.
pub(crate) struct DetailRows<'a> {
    pub indices: &'a [(u32, u32)],
    pub items: &'a [DetailItem],
    pub multi_disc: bool,
    pub track_count: usize,
}

impl<'a> DetailRows<'a> {
    pub(crate) fn new(cache: &'a DetailCache) -> Self {
        Self {
            indices: &cache.indices,
            items: &cache.items,
            multi_disc: cache.multi_disc,
            track_count: cache.track_count,
        }
    }
}

#[cfg(test)]
mod smart_rows_tests {
    use super::{SmartRows, SmartRowsInstall};
    use std::sync::Arc;

    fn key(id: i64, library: u64, collections: u64, stats: u64, day: i64) -> (i64, u64, u64, u64, i64) {
        (id, library, collections, stats, day)
    }

    fn rows(values: &[(u32, u32)]) -> (Arc<[(u32, u32)]>, bool) {
        (Arc::from(values.to_vec()), true)
    }

    #[test]
    fn cache_hit_and_in_flight_job_do_not_start_another() {
        let mut cache = SmartRows::default();
        let k = key(7, 1, 2, 3, 4);
        let (generation, job_key) = cache.begin(k).expect("first request starts a job");
        assert_eq!(job_key, k);
        assert!(cache.begin(k).is_none(), "same key while running");
        assert_eq!(
            cache.install(generation, k, Some(k), Some(rows(&[(0, 1)]))),
            SmartRowsInstall::Installed
        );
        assert!(cache.has_rows(k));
        assert!(cache.all_liked);
        assert!(cache.begin(k).is_none(), "installed rows are a cache hit");
    }

    #[test]
    fn stale_generation_is_dropped_and_latest_installs() {
        let mut cache = SmartRows::default();
        let a = key(1, 1, 1, 0, 1);
        let b = key(2, 2, 2, 0, 1);
        let (gen_a, _) = cache.begin(a).unwrap();
        let (gen_b, _) = cache.begin(b).unwrap();
        assert_ne!(gen_a, gen_b);
        assert_eq!(
            cache.install(gen_a, a, Some(a), Some(rows(&[(0, 0)]))),
            SmartRowsInstall::Stale
        );
        assert!(!cache.has_rows(a), "an old job never installs");
        assert_eq!(
            cache.install(gen_b, b, Some(b), Some(rows(&[(1, 1)]))),
            SmartRowsInstall::Installed
        );
        assert_eq!(cache.rows.as_ref(), &[(1, 1)]);
    }

    #[test]
    fn page_change_drops_the_result_and_keeps_the_old_rows() {
        let mut cache = SmartRows::default();
        let old = key(1, 1, 1, 0, 1);
        let (gen_old, _) = cache.begin(old).unwrap();
        assert_eq!(
            cache.install(gen_old, old, Some(old), Some(rows(&[(0, 0)]))),
            SmartRowsInstall::Installed
        );
        let next = key(2, 1, 1, 0, 1);
        let (gen_next, _) = cache.begin(next).unwrap();
        assert_eq!(
            cache.install(gen_next, next, None, Some(rows(&[(9, 9)]))),
            SmartRowsInstall::Stale
        );
        assert!(cache.has_rows(old), "the previous page's rows stay until replaced");
        assert_eq!(cache.rows.as_ref(), &[(0, 0)]);
    }

    #[test]
    fn every_key_component_change_drops_the_result() {
        let base = key(4, 10, 20, 30, 40);
        let variants = [
            key(5, 10, 20, 30, 40), // another smart list
            key(4, 11, 20, 30, 40), // library
            key(4, 10, 21, 30, 40), // collections / likes
            key(4, 10, 20, 31, 40), // stats
            key(4, 10, 20, 30, 41), // day rollover
        ];
        for current in variants {
            let mut cache = SmartRows::default();
            let (generation, _) = cache.begin(base).unwrap();
            assert_eq!(
                cache.install(generation, base, Some(current), Some(rows(&[(1, 2)]))),
                SmartRowsInstall::Stale,
                "current key {current:?} must supersede the job key"
            );
            assert!(!cache.has_rows(base));
        }
    }

    #[test]
    fn panicked_job_reports_fallback_only_while_current() {
        let mut cache = SmartRows::default();
        let k = key(3, 1, 1, 0, 1);
        let (generation, _) = cache.begin(k).unwrap();
        assert_eq!(
            cache.install(generation, k, Some(k), None),
            SmartRowsInstall::Fallback
        );
        assert!(!cache.has_rows(k));

        let (generation, _) = cache.begin(k).unwrap();
        assert_eq!(
            cache.install(generation, k, Some(key(3, 2, 1, 0, 1)), None),
            SmartRowsInstall::Stale,
            "a stale panic must not run the synchronous fallback"
        );
    }

    #[test]
    fn clear_drops_rows_key_and_pending_job() {
        let mut cache = SmartRows::default();
        let k = key(1, 1, 1, 0, 1);
        let (generation, _) = cache.begin(k).unwrap();
        let _ = cache.install(generation, k, Some(k), Some(rows(&[(0, 0)])));
        cache.clear();
        assert!(!cache.has_rows(k));
        let (next_generation, _) = cache.begin(k).unwrap();
        assert!(next_generation > generation);
    }

    #[test]
    fn cache_hit_clears_other_pending_job_and_bumps_generation() {
        let mut cache = SmartRows::default();
        let k1 = key(1, 1, 1, 0, 1);
        let k2 = key(2, 1, 1, 0, 1);

        let (gen1, _) = cache.begin(k1).unwrap();
        assert_eq!(
            cache.install(gen1, k1, Some(k1), Some(rows(&[(0, 0)]))),
            SmartRowsInstall::Installed
        );

        let (gen2, _) = cache.begin(k2).unwrap();
        assert!(cache.is_pending_for(2));
        assert!(!cache.is_pending_for(1));

        // Returning to k1 hits cached rows, clears k2's pending state, and bumps generation.
        assert!(cache.begin(k1).is_none());
        assert!(!cache.is_pending_for(2));
        assert_eq!(
            cache.install(gen2, k2, Some(k2), Some(rows(&[(1, 1)]))),
            SmartRowsInstall::Stale
        );
        assert!(cache.has_rows(k1));
    }
}
