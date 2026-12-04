//! Library mirrors built off the UI thread.
//!
//! `apply_library` used to group artists, rebuild the album/artist/track maps, sort the grid and
//! the sidebar, and recount smart playlists on the UI thread: ~25 ms for 10k albums / 100k tracks.
//! The structure depends only on the album list; the grid order also reads the library sort and
//! (for two sorts) play stats. Smart counts read stats and likes as well. Both jobs therefore take
//! `Arc`s of the current inputs, run in `spawn_blocking`, and apply only when their generation is
//! still the latest one requested.
//!
//! The album list itself is installed immediately by `apply_library` so playback and detail pages
//! keep working; the derived mirrors arrive with the snapshot. A failed blocking task falls back
//! to the old synchronous rebuild, so this cannot leave the UI without a library view.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use iced::Task;
use rustygrade_core::{Album, ArtistSummary, PlayStats, SmartPlaylistData, SmartPlaylists};

use super::{AlbumKey, App, Message, Tab};
use crate::covers_ui::AlbumCovers;
use crate::library_view::{artist_key, group_artists, sort_albums, sort_artists, sort_tracks};

/// Everything `App` needs to draw the library/track/artist views and resolve track ids.
#[derive(Debug, Clone)]
pub struct LibraryView {
    pub(crate) albums: Arc<[Album]>,
    pub(crate) album_covers: Arc<AlbumCovers>,
    pub(crate) artists: Arc<[ArtistSummary]>,
    pub(crate) album_index: HashMap<AlbumKey, usize>,
    pub(crate) artist_index: HashMap<String, usize>,
    pub(crate) track_map: HashMap<String, (usize, usize)>,
    pub(crate) library_albums: Vec<usize>,
    pub(crate) library_tracks: Vec<(u32, u32)>,
    pub(crate) library_artists: Vec<usize>,
}

impl LibraryView {
    /// Groups artists, builds the lookup maps and sorts the three index lists. Cover slots are
    /// built here too; that reads only legacy (non-`c_*`) cover headers, so it must run off the UI
    /// thread except in the panicked-task fallback (`rebuild_library_view_now`).
    pub(crate) fn build(
        albums: Arc<[Album]>,
        sort: crate::library_view::LibrarySort,
        stats: &PlayStats,
    ) -> Self {
        let _span = tracing::debug_span!("library_view_build", albums = albums.len()).entered();
        let started = std::time::Instant::now();
        let album_covers = Arc::new(AlbumCovers::build(&albums));
        let artists: Arc<[ArtistSummary]> = Arc::from(group_artists(&albums));

        let mut album_index: HashMap<AlbumKey, usize> = HashMap::with_capacity(albums.len());
        for (idx, album) in albums.iter().enumerate() {
            album_index
                .entry(AlbumKey {
                    name: album.name.clone(),
                    artist: album.artist.clone(),
                })
                .or_insert(idx);
        }
        let mut artist_index: HashMap<String, usize> = HashMap::with_capacity(artists.len());
        for (idx, artist) in artists.iter().enumerate() {
            artist_index.entry(artist_key(&artist.name)).or_insert(idx);
        }

        let mut track_map: HashMap<String, (usize, usize)> =
            HashMap::with_capacity(albums.iter().map(|a| a.tracks.len()).sum());
        for (aidx, album) in albums.iter().enumerate() {
            for (tidx, track) in album.tracks.iter().enumerate() {
                track_map.insert(track.id.clone(), (aidx, tidx));
            }
        }

        let library_albums = sort_albums(&albums, sort, stats);
        let library_tracks = sort_tracks(&albums, sort, stats);
        let library_artists = sort_artists(&artists, &albums, sort, stats);

        let view = Self {
            albums,
            album_covers,
            artists,
            album_index,
            artist_index,
            track_map,
            library_albums,
            library_tracks,
            library_artists,
        };
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            tracks = view.track_map.len(),
            covers = view.album_covers.len(),
            "library view snapshot built"
        );
        view
    }
}

// Fields are only moved and dropped; nothing reads them after the swap.
#[allow(dead_code)]
struct OldMirrors {
    albums: Arc<[Album]>,
    album_covers: Option<Arc<AlbumCovers>>,
    artists: Arc<[ArtistSummary]>,
    album_index: HashMap<AlbumKey, usize>,
    artist_index: HashMap<String, usize>,
    track_map: HashMap<String, (usize, usize)>,
    library_albums: Vec<usize>,
    library_tracks: Vec<(u32, u32)>,
    library_artists: Vec<usize>,
}

impl OldMirrors {
    fn is_large(&self) -> bool {
        self.albums.len() > 1024
            || self.track_map.len() > 1024
            || self
                .album_covers
                .as_ref()
                .is_some_and(|covers| covers.len() > 1024)
    }
}

/// Frees the previous library mirrors on a blocking thread when they are big enough to matter.
fn drop_old_mirrors(old: OldMirrors) -> Task<Message> {
    if !old.is_large() {
        return Task::none();
    }
    Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || drop(old)).await;
        },
        |_| Message::Noop,
    )
}

/// Drops a superseded snapshot off the UI thread; the track map and album list can be 100k entries.
fn drop_library_view(view: Option<Arc<LibraryView>>) -> Task<Message> {
    let Some(view) = view else {
        return Task::none();
    };
    if view.albums.len() <= 1024 && view.track_map.len() <= 1024 && view.album_covers.len() <= 1024
    {
        return Task::none();
    }
    if Arc::strong_count(&view) > 1 {
        return Task::none();
    }
    Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || drop(view)).await;
        },
        |_| Message::Noop,
    )
}

impl App {
    /// Starts a full library-view snapshot for the current albums/sort/stats. Older tasks are
    /// dropped by generation when they finish.
    pub(super) fn request_library_snapshot(&mut self) -> Task<Message> {
        self.library_view_gen = self.library_view_gen.wrapping_add(1);
        let generation = self.library_view_gen;
        let albums = Arc::clone(&self.albums);
        let sort = self.library_sort;
        let stats = Arc::clone(&self.stats);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || Arc::new(LibraryView::build(albums, sort, &stats)))
                    .await
                    .ok()
            },
            move |view| Message::LibraryViewReady(generation, view),
        )
    }

    pub(super) fn apply_library_view(
        &mut self,
        generation: u64,
        view: Option<Arc<LibraryView>>,
    ) -> Task<Message> {
        if generation != self.library_view_gen {
            return drop_library_view(view);
        }
        match view {
            Some(view) => {
                // A reorder can replace the album list while this snapshot is in flight. The
                // snapshot's album list is older, so installing it would undo the reorder in the
                // UI (the controller does not send another `LibraryLoaded` after a successful
                // one); request a fresh snapshot of the current albums instead.
                if !Arc::ptr_eq(&view.albums, &self.albums) {
                    let drop = drop_library_view(Some(view));
                    return Task::batch([self.request_library_snapshot(), drop]);
                }
                match Arc::try_unwrap(view) {
                    Ok(view) => self.install_library_view(view),
                    Err(view) => {
                        // A shared snapshot would clone the whole track map on the UI thread.
                        let drop = drop_library_view(Some(view));
                        Task::batch([self.request_library_snapshot(), drop])
                    }
                }
            }
            // A panicked blocking task must not leave the old mirrors in place forever.
            None => self.rebuild_library_view_now(),
        }
    }

    /// Synchronous fallback for a failed background task (also used when no stats sort is in play).
    pub(super) fn rebuild_library_view_now(&mut self) -> Task<Message> {
        let view = LibraryView::build(Arc::clone(&self.albums), self.library_sort, &self.stats);
        self.install_library_view(view)
    }

    fn install_library_view(&mut self, view: LibraryView) -> Task<Message> {
        let _span = tracing::debug_span!("install_library_view").entered();
        let started = Instant::now();
        let swapped = std::mem::take(&mut self.library_view_swap);
        let LibraryView {
            albums,
            album_covers,
            artists,
            album_index,
            artist_index,
            track_map,
            library_albums,
            library_tracks,
            library_artists,
        } = view;
        let old = OldMirrors {
            albums: std::mem::replace(&mut self.albums, albums),
            album_covers: self.covers.install_album_covers(album_covers),
            artists: std::mem::replace(&mut self.artists, artists),
            album_index: std::mem::replace(&mut self.album_index, album_index),
            artist_index: std::mem::replace(&mut self.artist_index, artist_index),
            track_map: std::mem::replace(&mut self.track_map, track_map),
            library_albums: std::mem::replace(&mut self.library_albums, library_albums),
            library_tracks: std::mem::replace(&mut self.library_tracks, library_tracks),
            library_artists: std::mem::replace(&mut self.library_artists, library_artists),
        };
        // The album list may have been installed while these mirrors were still the old ones; a
        // search index or detail cache built in that window must not survive the swap.
        let drop_search = if swapped {
            self.detail_cache = None;
            if self.smart_draft.is_some() {
                // The editor shows a live match count; the library change invalidated it.
                self.recompute_smart_draft_count();
            }
            self.invalidate_search_cache()
        } else {
            Task::none()
        };
        self.page_stack.retain(|p| match p {
            crate::pages::Page::Album(k) => self.album_index.contains_key(k),
            crate::pages::Page::Artist(k) => self.artist_index.contains_key(k),
            crate::pages::Page::Playlist(_) => true,
        });
        if self
            .selected_album
            .as_ref()
            .is_some_and(|key| self.find_album(key).is_none())
        {
            self.selected_album = None;
            self.album_detail_open = false;
        }
        if self
            .selected_artist
            .as_deref()
            .is_some_and(|key| self.find_artist(key).is_none())
        {
            self.selected_artist = None;
            self.artist_detail_open = false;
        }
        self.ensure_visible_covers();
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            "install_library_view done"
        );
        self.artist_art.library_changed();
        super::batch_tasks(vec![drop_old_mirrors(old), drop_search])
    }

    /// Requests smart counts once the startup stats have arrived. `LibraryLoaded` and the first
    /// `CollectionsUpdated` both land before `StatsUpdated`; counting there would run the whole
    /// library with empty stats and then again after the debounce.
    pub(super) fn request_smart_counts_when_ready(&mut self) -> Task<Message> {
        if !self.stats_seen {
            self.smart_counts_deferred = true;
            return Task::none();
        }
        self.request_smart_counts()
    }

    /// Counts every smart list in the background; results are keyed by request generation.
    pub(super) fn request_smart_counts(&mut self) -> Task<Message> {
        self.smart_counts_gen = self.smart_counts_gen.wrapping_add(1);
        let generation = self.smart_counts_gen;
        let lists: Vec<SmartPlaylistData> = self
            .collections
            .smart
            .as_deref()
            .unwrap_or(&[])
            .to_vec();
        if lists.is_empty() {
            self.smart_counts.clear();
            return Task::none();
        }
        let albums = Arc::clone(&self.albums);
        let stats = Arc::clone(&self.stats);
        let liked = Arc::clone(&self.liked_set);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let _span = tracing::debug_span!("smart_counts_build", lists = lists.len())
                        .entered();
                    let started = std::time::Instant::now();
                    let now_ms = current_unix_ms();
                    let mut counts = HashMap::with_capacity(lists.len());
                    for sp in &lists {
                        let count = SmartPlaylists::count(
                            sp,
                            albums
                                .iter()
                                .flat_map(|a| a.tracks.iter().map(move |t| (t, a))),
                            |tid| stats.get(tid),
                            |tid| liked.contains(tid),
                            now_ms,
                        );
                        counts.insert(sp.id, count);
                    }
                    tracing::debug!(
                        elapsed_us = started.elapsed().as_micros(),
                        "smart counts built"
                    );
                    counts
                })
                .await
                .ok()
            },
            move |counts| Message::SmartCountsReady(generation, counts),
        )
    }

    pub(super) fn apply_smart_counts(
        &mut self,
        generation: u64,
        counts: Option<HashMap<i64, usize>>,
    ) -> Task<Message> {
        if generation != self.smart_counts_gen {
            return Task::none();
        }
        match counts {
            Some(counts) => self.smart_counts = counts,
            None => self.rebuild_smart_counts(),
        }
        if self.shown_tab() == Tab::Search {
            self.rebuild_search();
        }
        Task::none()
    }
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustygrade_core::Track;
    use crate::library_view::LibrarySort;

    fn album(name: &str, artist: &str, added: i64, track: &str) -> Album {
        Album {
            name: name.to_owned(),
            artist: artist.to_owned(),
            cover_thumb_path: None,
            cover_full_path: None,
            year: 2020,
            added_at: added,
            tracks: vec![Track {
                id: format!("/m/{name}/{track}.flac"),
                title: track.to_owned(),
                artist: artist.to_owned(),
                album: name.to_owned(),
                duration: 100.0,
                file_path: format!("/m/{name}/{track}.flac"),
                track_number: 1,
                disc_number: 1,
                codec: "FLAC".to_owned(),
                sample_rate: 44100,
                bits_per_sample: 16,
                channels: 2,
                bitrate_kbps: 0,
                cover_thumb_path: None,
                cover_full_path: None,
            }],
        }
    }

    #[test]
    fn snapshot_matches_the_synchronous_mirrors() {
        let albums: Arc<[Album]> = Arc::from(vec![
            album("Zebra", "Ado", 10, "a"),
            album("alpha", "ado", 30, "b"),
            album("Jazz", "Miles", 20, "c"),
        ]);
        let stats = PlayStats::default();
        let view = LibraryView::build(Arc::clone(&albums), LibrarySort::AddedDesc, &stats);

        assert_eq!(view.artists.len(), 2);
        assert_eq!(view.artists[0].album_indices, vec![1, 0]);
        assert_eq!(view.library_albums, vec![1, 2, 0]);
        assert_eq!(view.library_tracks, vec![(1, 0), (2, 0), (0, 0)]);
        assert_eq!(view.library_artists.len(), 2);
        assert_eq!(view.track_map.len(), 3);
        assert_eq!(view.track_map["/m/alpha/b.flac"], (1, 0));
        assert_eq!(
            view.album_index.get(&AlbumKey {
                name: "Jazz".to_owned(),
                artist: "Miles".to_owned(),
            }),
            Some(&2)
        );
        assert_eq!(view.artist_index.get("ado"), Some(&0));
        assert_eq!(view.albums.len(), albums.len());
    }

    #[test]
    fn empty_library_builds_empty_mirrors() {
        let view = LibraryView::build(
            Arc::from(Vec::new()),
            LibrarySort::NameAsc,
            &PlayStats::default(),
        );
        assert!(view.artists.is_empty());
        assert!(view.library_albums.is_empty());
        assert!(view.library_tracks.is_empty());
        assert!(view.library_artists.is_empty());
        assert!(view.track_map.is_empty());
        assert!(view.album_covers.is_empty());
    }

    #[test]
    fn snapshot_carries_album_cover_slots() {
        let cover = std::path::PathBuf::from("/tmp/c_0123456789abcdef.jpg");
        let mut a = album("Covered", "Artist", 1, "t");
        a.cover_thumb_path = Some(cover.clone());
        a.cover_full_path = Some(cover);
        let view = LibraryView::build(
            Arc::from(vec![a]),
            LibrarySort::AddedDesc,
            &PlayStats::default(),
        );
        assert_eq!(view.album_covers.len(), 1);
    }
}
