use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use iced::Task;
use rustygrade_core::{
    Album, CollectionsData, CoverPalette, ExtraMap, SmartPlaylistData, SmartPlaylists,
};

use super::{AlbumKey, App, Message, PlaylistView, Tab};
use crate::controller::{ControllerEvent, WindowAction};
use crate::pages;

impl App {
    pub(super) fn handle_controller_event(&mut self, evt: ControllerEvent) -> Task<Message> {
        match evt {
            ControllerEvent::LibraryLoaded(albums) => return self.apply_library(albums),
            ControllerEvent::CollectionsUpdated(col) => return self.apply_collections(col),
            ControllerEvent::LikedChanged { added, removed } => {
                let _span = tracing::debug_span!("liked_changed").entered();
                let started = Instant::now();
                self.apply_liked_delta(&added, &removed);
                tracing::debug!(
                    elapsed_us = started.elapsed().as_micros(),
                    added = added.len(),
                    removed = removed.len(),
                    "liked delta handled"
                );
            }
            ControllerEvent::StatsUpdated(stats) => {
                let _span = tracing::debug_span!("stats_updated").entered();
                self.stats = stats;
                self.stats_version = self.stats_version.wrapping_add(1);
                let mut tasks = Vec::new();
                if !self.stats_seen {
                    self.stats_seen = true;
                    if self.library_sort.uses_stats() {
                        tasks.push(self.request_library_snapshot());
                    }
                    // The startup counts were skipped until the real stats arrived. When they
                    // read stats, the debounce below issues the one build; otherwise do it now.
                    if self.smart_counts_deferred {
                        self.smart_counts_deferred = false;
                        if self.smart_uses_stats {
                            tasks.push(self.schedule_smart_refresh());
                        } else {
                            tasks.push(self.request_smart_counts());
                        }
                    }
                }
                // Album/Liked/Custom pages ignore stats, and so do smart lists whose rules never
                // read them: do not re-evaluate the library on every play for those. An open
                // smart editor counts too, since its draft is evaluated live.
                let draft_uses_stats = self.smart_draft.as_ref().is_some_and(|draft| {
                    SmartPlaylists::rules_use_stats(&draft.rules, &draft.sort)
                });
                if self.smart_uses_stats || draft_uses_stats {
                    tasks.push(self.schedule_smart_refresh());
                }
                if !tasks.is_empty() {
                    return Task::batch(tasks);
                }
            }
            ControllerEvent::QueueUpdated {
                tracks,
                index,
                shuffle,
                repeat,
                hand_len,
            } => {
                self.queue_tracks = tracks;
                self.queue_index = index;
                self.shuffle = shuffle;
                self.repeat_mode = repeat;
                self.queue_hand_len = hand_len;
            }
            ControllerEvent::DevicesUpdated(devs) => {
                self.devices = devs;
            }
            ControllerEvent::TrackChanged(track) => {
                let prev_id = self.current_track.as_ref().map(|t| t.id.as_str());
                let next_id = track.as_ref().map(|t| t.id.as_str());
                let same_track = prev_id.is_some() && prev_id == next_id;
                let cover_changed = same_track
                    && self
                        .current_track
                        .as_ref()
                        .zip(track.as_ref())
                        .is_some_and(|(a, b)| {
                            a.cover_thumb_path != b.cover_thumb_path
                                || a.cover_full_path != b.cover_full_path
                        });
                if prev_id != next_id {
                    self.lyrics = None;
                    self.seeking_pos = None;
                    self.lyrics_vp = None;
                    self.fs_last_lyric = None;
                    self.fs_lyric_prev = None;
                    self.fs_lyric_step_at = None;
                    self.lyric_anim = None;
                }
                if let Some(t) = &track {
                    if let Some(p) = t.cover_thumb_path.as_deref() {
                        self.covers.ensure_thumb(p);
                    }
                    if let Some(p) = t.cover_full_path.as_deref() {
                        self.covers.ensure_full(p);
                    }
                }
                if track.is_none() {
                    self.playlist_add_open = false;
                }
                self.current_track = track;
                if cover_changed {
                    self.fs_blur_gen = self.fs_blur_gen.wrapping_add(1);
                    self.fs_blur_tried = None;
                    self.fs_cover = None;
                    self.fs_blur = None;
                }
            }
            ControllerEvent::AccentPaletteChanged { palette, track_id } => {
                if let Some(id) = track_id
                    && self
                        .current_track
                        .as_ref()
                        .is_none_or(|track| track.id != id)
                {
                    // A palette for a track that was skipped before this event arrived.
                    return Task::none();
                }
                self.cover_palette = palette.unwrap_or(CoverPalette::ORBIT_DEFAULT);
                self.refresh_theme();
            }
            ControllerEvent::LyricsUpdated { track_id, lyrics } => {
                if track_id.as_ref() == self.current_track.as_ref().map(|t| &t.id) {
                    self.lyrics = lyrics;
                }
            }
            ControllerEvent::PlaybackState {
                is_playing,
                position_s,
                duration_s,
            } => {
                let was_playing = self.is_playing;
                self.is_playing = is_playing;
                self.position_s = position_s;
                self.duration_s = duration_s;

                if self.is_unfocused_open_main() && was_playing && is_playing {
                    self.arm_watchdog_on_tick();
                }
            }
            ControllerEvent::VolumeState { volume, muted } => {
                self.muted = muted;
                if self.dragging_volume.is_none() {
                    self.volume = volume;
                    self.settings.volume = volume;
                }
            }
            ControllerEvent::DirectStatus {
                audio_device,
                bit_perfect_status,
                bit_perfect_kind,
                direct_active,
                direct_volume_hint,
                audio_path,
                pw_bridge_node_id,
                direct_mixer_control,
            } => {
                self.audio_device = audio_device;
                self.bit_perfect_status = bit_perfect_status;
                self.bit_perfect_kind = bit_perfect_kind;
                self.direct_active = direct_active;
                self.direct_volume_hint = direct_volume_hint;
                self.audio_path = audio_path;
                self.pw_bridge_node_id = pw_bridge_node_id;
                self.direct_mixer_control = direct_mixer_control;
            }
            ControllerEvent::PowerTierChanged { profile, tier } => {
                self.power_profile = profile;
                self.render_tier = tier;
                return self.sync_animations();
            }
            ControllerEvent::SystemColorScheme { dark } => {
                self.system_dark = dark;
                self.refresh_theme();
            }
            ControllerEvent::SettingsSaved(s) => {
                let (mini_x, mini_y) = (self.settings.mini_x, self.settings.mini_y);
                // Keys typed but not yet saved win over the echo of an older save.
                let keys = self.artwork_keys_dirty.then(|| {
                    (
                        self.settings.discogs_token.clone(),
                        self.settings.theaudiodb_key.clone(),
                        self.settings.fanart_key.clone(),
                    )
                });
                let peq_changed = self.settings.peq_profile != s.peq_profile;
                self.settings = *s;
                if peq_changed {
                    self.peq_ui.sync_from_profile(&self.settings.peq_profile);
                }
                if self.mini_pos_dirty {
                    self.settings.mini_x = mini_x;
                    self.settings.mini_y = mini_y;
                }
                if let Some((discogs, audiodb, fanart)) = keys {
                    self.settings.discogs_token = discogs;
                    self.settings.theaudiodb_key = audiodb;
                    self.settings.fanart_key = fanart;
                }
                self.refresh_theme();
                // A key still being typed is applied by its commit, not by an unrelated save.
                let artists = if self.artwork_keys_dirty {
                    Task::none()
                } else {
                    self.sync_artwork_providers();
                    self.apply_artist_sources()
                };
                return Task::batch([artists, self.sync_animations()]);
            }
            ControllerEvent::Notice { kind, text } => {
                return self.toasts.push(kind, text);
            }
            ControllerEvent::ScanProgress {
                phase,
                scanned,
                total,
            } => {
                let started = self
                    .scan
                    .as_ref()
                    .map_or_else(std::time::Instant::now, |s| s.started);
                self.scan = Some(crate::toasts::ScanState {
                    phase,
                    scanned,
                    total,
                    started,
                });
            }
            ControllerEvent::ScanFinished => {
                self.scan = None;
            }
            ControllerEvent::MissingTracks { count, roots } => {
                self.confirm = Some(crate::dialogs::ConfirmDialog {
                    title: "WARNING: MISSING_FILES",
                    target_label: "TARGETS: ",
                    target: format!("{count} TRACK{}", if count == 1 { "" } else { "S" }),
                    target_orange: true,
                    detail: None,
                    note: "NOT ON DISK. REMOVE FROM LIBRARY?",
                    confirm: "REMOVE",
                    action: crate::dialogs::ConfirmAction::PruneMissing(roots),
                });
            }
            ControllerEvent::AlbumsDeleteFinished => {
                self.deleting_albums = false;
                prune_after_album_delete(
                    &mut self.selected_album,
                    &mut self.album_detail_open,
                    &mut self.page_stack,
                    &self.albums,
                    &self.album_index,
                    &self.artist_index,
                    self.library_view_swap,
                );
            }
            ControllerEvent::CoversInvalidated(paths) => {
                let (generation, reload) = self.covers.invalidate_paths(&paths);
                self.clear_tint_for_paths(&paths);
                self.refresh_backdrop_if_current_cover(&paths);
                return cover_reload_task(generation, reload);
            }
            ControllerEvent::CoversResynced(paths) => {
                let (generation, reload) = self.covers.refresh_loaded(&paths);
                self.tint_cache.clear();
                self.tint_for = None;
                self.refresh_backdrop_if_current_cover(&paths);
                return cover_reload_task(generation, reload);
            }
            ControllerEvent::TagsSaved {
                first_path,
                written,
                failed,
            } => {
                if let Some(draft) = &mut self.tag_draft
                    && (draft.saving || draft.paths.first() == first_path.as_ref())
                {
                    if !failed.is_empty() {
                        draft.saving = false;
                        self.tag_status = Some(Err(failed.join("; ")));
                    } else if written > 0 {
                        self.tag_draft = None;
                        self.tag_status = None;
                        self.end_cover_fetches();
                        self.end_lyric_fetches();
                    } else {
                        draft.saving = false;
                    }
                }
            }
            ControllerEvent::LyricsBatchProgress(p) => {
                if let Some(batch) = &mut self.lyrics_batch {
                    batch.apply_progress(p);
                }
            }
            ControllerEvent::LyricsBatchFinished(s) => {
                if let Some(batch) = &mut self.lyrics_batch {
                    if batch.minimized {
                        self.lyrics_batch = None;
                    } else {
                        batch.apply_finished(s);
                    }
                }
            }
            ControllerEvent::TrayAvailable(available) => {
                self.tray_available = available;
            }
            ControllerEvent::ReplayGainToolStatus(ver) => {
                self.rsgain_version = ver;
            }
            ControllerEvent::DiscordRpcStatus(status) => {
                self.discord_rpc_status = status;
            }
            ControllerEvent::WindowCommand(action) => match action {
                WindowAction::Raise => {
                    if self.mini_window.is_some() {
                        return self.restore_main_from_mini();
                    }
                    return self.open_or_focus_main_window();
                }
                WindowAction::Toggle => {
                    if self.window_visible && self.main_window.is_some() {
                        return self.hide_main_window();
                    } else if self.mini_window.is_some() {
                        return self.restore_main_from_mini();
                    } else {
                        return self.open_or_focus_main_window();
                    }
                }
                WindowAction::ToggleMiniPlayer => return self.toggle_mini_player(),
                WindowAction::Quit => return self.begin_shutdown(),
            },
            ControllerEvent::ShutdownComplete => return iced::exit(),
        }
        Task::none()
    }

    pub(super) fn apply_library(&mut self, albums: Arc<[Album]>) -> Task<Message> {
        let _span = tracing::debug_span!("apply_library", albums = albums.len()).entered();
        let started = Instant::now();
        self.reorder_lift = None;
        self.warm_unchanged_visible_covers(&albums);
        // The cover slots are built with the background library snapshot; registering 10k handles
        // here cost ~17 ms on the UI thread before the snapshot existed.
        // The album data is needed right away (player, detail pages, queue restore); the derived
        // mirrors are heavy at 100k tracks and arrive with the background snapshot.
        let drop_old = self.replace_albums(albums);
        self.library_version = self.library_version.wrapping_add(1);
        self.library_view_swap = true;
        self.detail_cache = None;
        // The rows hold indices into the old album list; the next smart page requests fresh ones.
        self.smart_rows.clear();
        // Folded search fields are stale; the index is rebuilt off-thread if Search is shown.
        let drop_search = self.invalidate_search_cache();
        if let Some(t) = &self.current_track {
            if let Some(p) = t.cover_thumb_path.as_deref() {
                self.covers.ensure_thumb(p);
            }
            if let Some(p) = t.cover_full_path.as_deref() {
                self.covers.ensure_full(p);
            }
        }
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            "apply_library done"
        );
        let view = self.request_library_snapshot();
        let counts = self.request_smart_counts_when_ready();
        super::batch_tasks(vec![view, counts, drop_old, drop_search])
    }

    /// Replaces the album Arc and drops the old one off the UI thread. On a rescan the old
    /// `Arc<[Album]>` can be 100k tracks; freeing it synchronously stalls `update` for ~17 ms.
    fn replace_albums(&mut self, albums: Arc<[Album]>) -> Task<Message> {
        let old = std::mem::replace(&mut self.albums, albums);
        if old.is_empty() || Arc::strong_count(&old) > 1 {
            return Task::none();
        }
        Task::perform(
            async move {
                let _ = tokio::task::spawn_blocking(move || drop(old)).await;
            },
            |_| Message::Noop,
        )
    }

    /// Before `apply_library` replaces `self.albums`, pre-warms visible grid cards whose slot
    /// index still points to the same `(name, artist)` in `new_albums`. That avoids a monogram
    /// flash during a cover-migration reload without indexing stale mirrors after shifts/deletes.
    fn warm_unchanged_visible_covers(&mut self, new_albums: &[Album]) {
        if self.library_view_swap || self.shown_tab() != Tab::Library {
            return;
        }
        let (columns, _, card_h) = self.grid_layout(pages::GridArea::Library);
        match self.library_mode {
            crate::LibraryMode::Albums if !self.album_detail_open => {
                let range = pages::visible_card_range(
                    self.lib_scroll_y,
                    self.window_size.height,
                    columns,
                    card_h,
                    self.library_albums.len(),
                );
                let (indices, old_albums, covers) =
                    (&self.library_albums, &self.albums, &mut self.covers);
                for pos in range {
                    if let Some(&idx) = indices.get(pos)
                        && let (Some(old), Some(new)) = (old_albums.get(idx), new_albums.get(idx))
                        && old.name == new.name
                        && old.artist == new.artist
                    {
                        covers.ensure_album(new);
                    }
                }
            }
            crate::LibraryMode::Tracks => {
                let range = pages::visible_row_range(
                    self.lib_scroll_y,
                    (self.window_size.height - 200.0).max(200.0),
                    54.0,
                    self.library_tracks.len(),
                    6,
                );
                let (indices, old_albums, covers) =
                    (&self.library_tracks, &self.albums, &mut self.covers);
                for pos in range {
                    if let Some(&(aidx, _)) = indices.get(pos)
                        && let (Some(old), Some(new)) =
                            (old_albums.get(aidx as usize), new_albums.get(aidx as usize))
                        && old.name == new.name
                        && old.artist == new.artist
                    {
                        covers.ensure_album(new);
                    }
                }
            }
            crate::LibraryMode::Artists if !self.artist_detail_open => {
                let range = pages::visible_card_range(
                    self.lib_scroll_y,
                    self.window_size.height,
                    columns,
                    card_h,
                    self.library_artists.len(),
                );
                let (indices, artists, old_albums, covers) = (
                    &self.library_artists,
                    &self.artists,
                    &self.albums,
                    &mut self.covers,
                );
                for pos in range {
                    let Some(&idx) = indices.get(pos) else {
                        continue;
                    };
                    let Some(artist) = artists.get(idx) else {
                        continue;
                    };
                    if let Some(album) = artist
                        .album_indices
                        .iter()
                        .filter_map(|&ai| old_albums.get(ai).zip(new_albums.get(ai)))
                        .filter(|(old, new)| old.name == new.name && old.artist == new.artist)
                        .map(|(_, new)| new)
                        .find(|a| a.cover_thumb_path.is_some() || a.cover_full_path.is_some())
                    {
                        covers.ensure_album(album);
                    }
                }
            }
            _ => {}
        }
    }

    /// Warms visible covers and any open album/artist detail header against the freshly installed
    /// library mirrors after `install_library_view`. No disk work happens here.
    pub(super) fn ensure_visible_covers(&mut self) {
        let (columns, _, card_h) = self.grid_layout(pages::GridArea::Library);
        match self.library_mode {
            crate::LibraryMode::Albums => {
                let range = pages::visible_card_range(
                    self.lib_scroll_y,
                    self.window_size.height,
                    columns,
                    card_h,
                    self.library_albums.len(),
                );
                let (indices, albums, covers) =
                    (&self.library_albums, &self.albums, &mut self.covers);
                for pos in range {
                    if let Some(&idx) = indices.get(pos)
                        && let Some(album) = albums.get(idx)
                    {
                        covers.ensure_album(album);
                    }
                }
            }
            crate::LibraryMode::Tracks => {
                let range = pages::visible_row_range(
                    self.lib_scroll_y,
                    (self.window_size.height - 200.0).max(200.0),
                    54.0,
                    self.library_tracks.len(),
                    6,
                );
                let (indices, albums, covers) =
                    (&self.library_tracks, &self.albums, &mut self.covers);
                for pos in range {
                    if let Some(&(aidx, _)) = indices.get(pos)
                        && let Some(album) = albums.get(aidx as usize)
                    {
                        covers.ensure_album(album);
                    }
                }
            }
            crate::LibraryMode::Artists => {
                let range = pages::visible_card_range(
                    self.lib_scroll_y,
                    self.window_size.height,
                    columns,
                    card_h,
                    self.library_artists.len(),
                );
                let (indices, artists, albums, covers) = (
                    &self.library_artists,
                    &self.artists,
                    &self.albums,
                    &mut self.covers,
                );
                for pos in range {
                    let Some(&idx) = indices.get(pos) else {
                        continue;
                    };
                    let Some(artist) = artists.get(idx) else {
                        continue;
                    };
                    if let Some(album) = artist
                        .album_indices
                        .iter()
                        .filter_map(|&ai| albums.get(ai))
                        .find(|a| {
                            a.cover_thumb_path.is_some() || a.cover_full_path.is_some()
                        })
                    {
                        covers.ensure_album(album);
                    }
                }
            }
        }
        // A detail page can stay open across a rescan; warm its single header cover too.
        if let Some(key) = self.selected_album.clone()
            && let Some(path) = self.find_album(&key).and_then(|album| {
                album
                    .cover_full_path
                    .clone()
                    .or_else(|| album.cover_thumb_path.clone())
            })
        {
            self.covers.ensure_full(&path);
        }
        if let Some(key) = self.selected_artist.clone()
            && let Some(path) = self.find_artist(&key).and_then(|artist| {
                artist
                    .album_indices
                    .iter()
                    .filter_map(|&ai| self.albums.get(ai))
                    .find_map(|album| {
                        album
                            .cover_full_path
                            .clone()
                            .or_else(|| album.cover_thumb_path.clone())
                    })
            })
        {
            self.covers.ensure_full(&path);
        }
    }

    /// A reorder only changes the track order inside one album: album order, artists, covers and
    /// smart counts are unchanged, so this skips the full `apply_library` rebuild and only
    /// refreshes `library_tracks` in the background.
    pub(super) fn apply_album_reorder(
        &mut self,
        albums: Arc<[Album]>,
        name: &str,
        artist: &str,
    ) -> Task<Message> {
        let _span = tracing::debug_span!("apply_album_reorder").entered();
        self.reorder_lift = None;
        let drop_old = self.replace_albums(albums);
        self.library_version = self.library_version.wrapping_add(1);
        // Only this album's track indices moved; ids (and therefore map keys) are unchanged.
        if let Some(aidx) = self
            .albums
            .iter()
            .position(|a| a.name == name && (artist.is_empty() || a.artist == artist))
            && let Some(album) = self.albums.get(aidx)
        {
            for (tidx, track) in album.tracks.iter().enumerate() {
                if let Some(slot) = self.track_map.get_mut(&track.id) {
                    *slot = (aidx, tidx);
                } else {
                    self.track_map.insert(track.id.clone(), (aidx, tidx));
                }
            }
        }
        // Search results hold (album, track) indices; a row reorder invalidates them.
        let drop_search = self.invalidate_search_cache();
        let snapshot = self.request_library_snapshot();
        super::batch_tasks(vec![drop_old, drop_search, snapshot])
    }

    pub(super) fn apply_collections(&mut self, col: CollectionsData) -> Task<Message> {
        let _span = tracing::debug_span!("apply_collections").entered();
        let started = Instant::now();
        let cover_arts_changed = self
            .collections
            .playlists
            .iter()
            .map(|p| &p.cover_art)
            .ne(col.playlists.iter().map(|p| &p.cover_art));
        let liked_cmp = Instant::now();
        let liked_changed = self.collections.liked != col.liked;
        let liked_cmp_us = liked_cmp.elapsed().as_micros();
        // Only playlist existence matters for history/deleted-page checks; comparing every
        // `track_ids` list on a like toggle would scan the whole playlist for nothing.
        let playlist_ids_changed = self.collections.playlists.len() != col.playlists.len()
            || self
                .collections
                .playlists
                .iter()
                .zip(&col.playlists)
                .any(|(old, new)| old.id != new.id);
        let smart_changed = self.collections.smart != col.smart;
        // Playlist rows are matched live from `collections` and `smart_counts`; likes, cover
        // edits and row reorders refresh Search only when playlist names, counts or smart lists change.
        let playlist_meta_changed = self
            .collections
            .playlists
            .iter()
            .map(|p| (p.id, &p.name, p.track_ids.len()))
            .ne(col.playlists.iter().map(|p| (p.id, &p.name, p.track_ids.len())));
        let smart_meta_changed = self
            .collections
            .smart
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|s| (s.id, &s.name))
            .ne(col.smart.as_deref().unwrap_or(&[]).iter().map(|s| (s.id, &s.name)));
        let sniff_covers = if cover_arts_changed {
            let to_sniff = self.covers.sync_collections(&col);
            self.playlist_cover_sniff_task(to_sniff)
        } else {
            Task::none()
        };
        // Taken before the assignment so the set can be reconciled positionally; dropping the
        // old 100k-string list after moving the new one in is the same as before.
        let old_liked = std::mem::take(&mut self.collections.liked);
        self.collections = col;
        self.collections_version = self.collections_version.wrapping_add(1);
        if playlist_ids_changed || smart_changed {
            self.page_stack.retain(|p| match p {
                pages::Page::Playlist(PlaylistView::Custom(id)) => {
                    self.collections.playlists.iter().any(|pl| pl.id == *id)
                }
                pages::Page::Playlist(PlaylistView::Smart(id)) => self
                    .collections
                    .smart
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .any(|sp| sp.id == *id),
                _ => true,
            });
            match self.playlist_view {
                PlaylistView::Custom(id)
                    if !self.collections.playlists.iter().any(|pl| pl.id == id) =>
                {
                    self.leave_deleted_page(PlaylistView::Custom(id));
                }
                PlaylistView::Smart(id)
                    if !self
                        .collections
                        .smart
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .any(|sp| sp.id == id) =>
                {
                    self.leave_deleted_page(PlaylistView::Smart(id));
                }
                _ => {}
            }
        }
        let mut liked_sync_us = 0;
        if liked_changed {
            let sync = Instant::now();
            self.sync_liked_set_from_lists(&old_liked);
            liked_sync_us = sync.elapsed().as_micros();
        }
        if smart_changed {
            self.recompute_smart_flags();
        }
        // Only the liked set can change smart membership when the rules themselves did not change.
        let mut smart_counts = Task::none();
        if smart_changed || (liked_changed && self.smart_uses_liked) {
            smart_counts = self.request_smart_counts_when_ready();
        }
        let draft_uses_liked = self
            .smart_draft
            .as_ref()
            .is_some_and(|draft| SmartPlaylists::rules_use_liked(&draft.rules));
        if should_recompute_smart_draft(
            self.smart_draft.is_some(),
            smart_changed,
            liked_changed,
            draft_uses_liked,
        ) {
            self.recompute_smart_draft_count();
        }
        // Track/album/artist rows come from the index; playlist rows (names and counts) are
        // matched live. Only a visible Search page needs its result mirrors refreshed here.
        if self.shown_tab() == Tab::Search
            && (playlist_meta_changed || smart_meta_changed || liked_changed || smart_changed)
        {
            self.rebuild_search();
        }
        // Freeing 100k old path strings is not part of the handler cost; a background drop keeps
        // the span comparable to the old one (which dropped the previous collections in place).
        let drop_liked = drop_liked_list(old_liked);
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            liked_cmp_us,
            liked_sync_us,
            "apply_collections done"
        );
        super::batch_tasks(vec![smart_counts, drop_liked, sniff_covers])
    }

    fn playlist_cover_sniff_task(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        self.playlist_cover_sniff_gen = self.playlist_cover_sniff_gen.wrapping_add(1);
        if paths.is_empty() {
            return Task::none();
        }
        let generation = self.playlist_cover_sniff_gen;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    paths
                        .into_iter()
                        .filter_map(|p| {
                            crate::covers_ui::sniff_mismatched_bytes(&p).map(|bytes| (p, bytes))
                        })
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default()
            },
            move |items| Message::PlaylistCoversSniffed(generation, items),
        )
    }

    pub(super) fn rebuild_smart_counts(&mut self) {
        let _span = tracing::debug_span!("rebuild_smart_counts").entered();
        self.smart_counts.clear();
        let now_ms = current_unix_ms();
        for sp in self.collections.smart.iter().flatten() {
            let count = SmartPlaylists::count(
                sp,
                self.albums
                    .iter()
                    .flat_map(|a| a.tracks.iter().map(move |t| (t, a))),
                |tid| self.stats.get(tid),
                |tid| self.liked_set.contains(tid),
                now_ms,
            );
            self.smart_counts.insert(sp.id, count);
        }
    }

    pub(super) fn recompute_smart_draft_count(&mut self) {
        let _span = tracing::debug_span!("recompute_smart_draft_count").entered();
        let Some(d) = &mut self.smart_draft else {
            return;
        };
        let now_ms = current_unix_ms();
        let sp = SmartPlaylistData {
            id: d.id,
            name: d.name.clone(),
            match_all: d.match_all,
            rules: d.rules.clone(),
            sort: d.sort.clone(),
            limit: d.limit.trim().parse::<usize>().unwrap_or(0),
            extra: ExtraMap::new(),
        };
        d.match_count = SmartPlaylists::count(
            &sp,
            self.albums
                .iter()
                .flat_map(|a| a.tracks.iter().map(move |t| (t, a))),
            |tid| self.stats.get(tid),
            |tid| self.liked_set.contains(tid),
            now_ms,
        );
    }

    /// Which kinds of smart rules exist, so `StatsUpdated`/likes can skip work that cannot change
    /// any smart list.
    fn recompute_smart_flags(&mut self) {
        let lists = self.collections.smart.as_deref().unwrap_or(&[]);
        self.smart_uses_stats = lists.iter().any(SmartPlaylists::uses_stats);
        self.smart_uses_liked = lists.iter().any(SmartPlaylists::uses_liked);
    }

    /// Whether one saved smart list reads play stats (rules or plays/played sort).
    pub(super) fn smart_list_uses_stats(&self, id: i64) -> bool {
        self.collections
            .smart
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|sp| sp.id == id)
            .is_some_and(SmartPlaylists::uses_stats)
    }

    fn schedule_smart_refresh(&mut self) -> Task<Message> {
        if self.stats_debounce.is_some() {
            return Task::none();
        }
        self.stats_debounce = Some(Instant::now());
        Task::perform(
            tokio::time::sleep(Duration::from_millis(160)),
            |_| Message::StatsSmartRefresh,
        )
    }

    pub(super) fn refresh_smart_after_stats(&mut self) -> Task<Message> {
        self.stats_debounce = None;
        let counts = if self.smart_uses_stats {
            self.request_smart_counts()
        } else {
            Task::none()
        };
        let draft_uses_stats = self.smart_draft.as_ref().is_some_and(|draft| {
            SmartPlaylists::rules_use_stats(&draft.rules, &draft.sort)
        });
        if draft_uses_stats {
            self.recompute_smart_draft_count();
        }
        counts
    }

    pub(crate) fn leave_deleted_page(&mut self, view: PlaylistView) {
        self.page_stack
            .retain(|p| *p != pages::Page::Playlist(view));
        if self.playlist_view == view {
            self.playlist_view = PlaylistView::Liked;
            if self.shown_tab() == Tab::Playlists {
                self.album_detail_open = false;
                self.artist_detail_open = false;
                self.playlist_detail_open = false;
                self.page_stack.clear();
            }
        }
    }
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Drops a replaced liked list off the UI thread when it is large enough to matter.
fn drop_liked_list(list: Vec<String>) -> Task<Message> {
    if list.len() <= 1024 {
        return Task::none();
    }
    Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || drop(list)).await;
        },
        |_| Message::Noop,
    )
}

/// Re-reads legacy cover bytes off the UI thread; content-addressed covers never reach here.
fn cover_reload_task(
    generation: u64,
    targets: Vec<crate::covers_ui::ReloadTarget>,
) -> Task<Message> {
    if targets.is_empty() {
        return Task::none();
    }
    let _span = tracing::debug_span!("covers_reload_task", n = targets.len()).entered();
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                targets
                    .into_iter()
                    .map(|target| {
                        let bytes = std::fs::read(&target.path).ok();
                        (target, bytes)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default()
        },
        move |items| Message::CoversReloaded(generation, items),
    )
}

fn should_recompute_smart_draft(
    has_draft: bool,
    smart_changed: bool,
    liked_changed: bool,
    draft_uses_liked: bool,
) -> bool {
    has_draft && (smart_changed || (liked_changed && draft_uses_liked))
}

fn prune_after_album_delete(
    selected_album: &mut Option<AlbumKey>,
    album_detail_open: &mut bool,
    page_stack: &mut Vec<pages::Page>,
    albums: &[Album],
    album_index: &HashMap<AlbumKey, usize>,
    artist_index: &HashMap<String, usize>,
    library_view_swap: bool,
) {
    // When `LibraryLoaded` just preceded this event, `album_index`/`artist_index` still hold
    // pre-swap offsets; `install_library_view` prunes against the fresh indices once they land.
    if library_view_swap {
        return;
    }
    let missing_selected = selected_album.as_ref().is_some_and(|sel| {
        album_index
            .get(sel)
            .and_then(|&idx| albums.get(idx))
            .is_none_or(|a| a.name != sel.name || a.artist != sel.artist)
    });
    if missing_selected {
        *selected_album = None;
        *album_detail_open = false;
    }
    page_stack.retain(|p| match p {
        pages::Page::Album(k) => album_index.contains_key(k),
        pages::Page::Artist(k) => artist_index.contains_key(k),
        pages::Page::Playlist(_) => true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(name: &str, artist: &str) -> Album {
        Album {
            name: name.to_owned(),
            artist: artist.to_owned(),
            cover_thumb_path: None,
            cover_full_path: None,
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        }
    }

    #[test]
    fn album_delete_skips_stale_pruning_during_library_view_swap() {
        let deleted = AlbumKey {
            name: "Deleted".to_owned(),
            artist: "A".to_owned(),
        };
        let kept = AlbumKey {
            name: "Kept".to_owned(),
            artist: "B".to_owned(),
        };
        // `LibraryLoaded` already replaced `albums` (so `Kept` shifted to index 0), while the
        // pre-swap `album_index` still points `Deleted -> 0, Kept -> 1`.
        let new_albums = vec![album("Kept", "B")];
        let old_album_index = HashMap::from([(deleted.clone(), 0), (kept.clone(), 1)]);
        let old_artist_index = HashMap::from([("a".to_owned(), 0), ("b".to_owned(), 1)]);

        let mut selected = Some(kept.clone());
        let mut detail_open = true;
        let mut stack = vec![pages::Page::Album(kept.clone())];

        prune_after_album_delete(
            &mut selected,
            &mut detail_open,
            &mut stack,
            &new_albums,
            &old_album_index,
            &old_artist_index,
            true,
        );
        assert_eq!(selected.as_ref(), Some(&kept));
        assert!(detail_open);
        assert_eq!(stack, vec![pages::Page::Album(kept.clone())]);

        // When no swap is pending (`library_view_swap == false`), missing entries are pruned.
        let fresh_album_index = HashMap::from([(kept.clone(), 0)]);
        let mut missing_selected = Some(deleted);
        let mut missing_open = true;
        let mut mixed_stack = vec![
            pages::Page::Album(AlbumKey {
                name: "Deleted".to_owned(),
                artist: "A".to_owned(),
            }),
            pages::Page::Album(kept.clone()),
        ];
        prune_after_album_delete(
            &mut missing_selected,
            &mut missing_open,
            &mut mixed_stack,
            &new_albums,
            &fresh_album_index,
            &old_artist_index,
            false,
        );
        assert!(missing_selected.is_none());
        assert!(!missing_open);
        assert_eq!(mixed_stack, vec![pages::Page::Album(kept)]);
    }

    #[test]
    fn smart_draft_recomputes_when_liked_changes_and_draft_uses_liked() {
        assert!(should_recompute_smart_draft(true, false, true, true));
        assert!(!should_recompute_smart_draft(true, false, true, false));
        assert!(should_recompute_smart_draft(true, true, false, false));
        assert!(!should_recompute_smart_draft(false, true, true, true));
    }
}
