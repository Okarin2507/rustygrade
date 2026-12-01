//! Folded search index, built off the UI thread when the Search tab is first shown.
//!
//! The old `rebuild_search` lowercased every title/artist/album name on each debounced query and
//! on every library refresh. The index stores those folded fields once per library version; a
//! query then only runs `contains` over them. Playlist rows are matched live (they are small).
//! The index is dropped when the Search tab is left so a 100k-track library does not keep the
//! extra strings alive.

use std::sync::Arc;
use std::time::Instant;

use iced::Task;
use rustygrade_core::{Album, ArtistSummary, CollectionsData};

use super::{App, Message, Tab};
use crate::PlaylistView;
use crate::library_view::fold;

#[derive(Debug, Clone)]
pub(crate) struct SearchTrack {
    pub album: u32,
    pub track: u32,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchName {
    pub index: usize,
    /// Album/artist name, folded.
    pub primary: String,
    /// Album artist, folded (albums only; empty for artists).
    pub secondary: String,
}

#[derive(Debug)]
pub struct SearchIndex {
    library_version: u64,
    tracks: Vec<SearchTrack>,
    albums: Vec<SearchName>,
    artists: Vec<SearchName>,
}

impl SearchIndex {
    pub(crate) fn matches(&self, library_version: u64) -> bool {
        self.library_version == library_version
    }

    /// Folds every searched field once; run in `spawn_blocking`.
    pub(crate) fn build(
        albums: &[Album],
        artists: &[ArtistSummary],
        library_version: u64,
    ) -> Self {
        let _span = tracing::debug_span!("search_index_build", albums = albums.len()).entered();
        let started = Instant::now();
        let track_count = albums.iter().map(|a| a.tracks.len()).sum();
        let mut tracks = Vec::with_capacity(track_count);
        let mut album_entries = Vec::with_capacity(albums.len());
        for (aidx, album) in albums.iter().enumerate() {
            album_entries.push(SearchName {
                index: aidx,
                primary: fold(&album.name),
                secondary: fold(&album.artist),
            });
            for (tidx, track) in album.tracks.iter().enumerate() {
                tracks.push(SearchTrack {
                    album: aidx as u32,
                    track: tidx as u32,
                    title: fold(&track.title),
                    artist: fold(&track.artist),
                });
            }
        }
        let mut artist_entries: Vec<SearchName> = artists
            .iter()
            .enumerate()
            .map(|(idx, artist)| SearchName {
                index: idx,
                primary: fold(&artist.name),
                secondary: String::new(),
            })
            .collect();
        // Stable, like the old `sort_by_cached_key` in `search_artists`.
        artist_entries.sort_by(|a, b| a.primary.cmp(&b.primary));

        let index = Self {
            library_version,
            tracks,
            albums: album_entries,
            artists: artist_entries,
        };
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros(),
            tracks = index.tracks.len(),
            "search index built"
        );
        index
    }
}

/// The result vectors living on `App`, cleared before a query writes them.
#[derive(Default)]
pub(crate) struct SearchResults {
    pub tracks: Vec<(usize, usize)>,
    pub albums: Vec<usize>,
    pub artists: Vec<usize>,
}

impl SearchIndex {
    /// Runs the folded `contains` query; `q` is already folded.
    pub(crate) fn query(&self, q: &str) -> SearchResults {
        let _span = tracing::debug_span!("search_query").entered();
        let mut out = SearchResults::default();
        for track in &self.tracks {
            if track.title.contains(q) || track.artist.contains(q) {
                out.tracks.push((track.album as usize, track.track as usize));
            }
        }
        for album in &self.albums {
            if album.primary.contains(q) || album.secondary.contains(q) {
                out.albums.push(album.index);
            }
        }
        for artist in &self.artists {
            if artist.primary.contains(q) {
                out.artists.push(artist.index);
            }
        }
        out
    }
}

/// Playlist rows are small and change independently of the library, so they are matched live
/// instead of being folded into the (large) track/album/artist index.
pub(crate) fn search_playlists(
    collections: &CollectionsData,
    smart_counts: &std::collections::HashMap<i64, usize>,
    q: &str,
) -> Vec<(PlaylistView, String, usize)> {
    let mut out = Vec::new();
    for playlist in &collections.playlists {
        if fold(&playlist.name).contains(q) {
            out.push((
                PlaylistView::Custom(playlist.id),
                playlist.name.clone(),
                playlist.track_ids.len(),
            ));
        }
    }
    for smart in collections.smart.as_deref().unwrap_or(&[]) {
        if fold(&smart.name).contains(q) {
            out.push((
                PlaylistView::Smart(smart.id),
                smart.name.clone(),
                smart_counts.get(&smart.id).copied().unwrap_or(0),
            ));
        }
    }
    out
}

/// Frees a replaced 100k-track index on a blocking thread when this handle is the sole owner.
fn drop_search_index(index: Option<Arc<SearchIndex>>) -> Task<Message> {
    let Some(index) = index else {
        return Task::none();
    };
    if index.tracks.len() <= 1024 || Arc::strong_count(&index) > 1 {
        return Task::none();
    }
    Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || drop(index)).await;
        },
        |_| Message::Noop,
    )
}

fn should_start_index_build(
    building: Option<u64>,
    failed: Option<u64>,
    library_version: u64,
) -> bool {
    building != Some(library_version) && failed != Some(library_version)
}

impl App {
    /// Builds the index in the background while the Search tab is shown; drops it on leave.
    /// Called once at the end of `App::update`, so opening Search or a version bump starts it.
    pub(crate) fn ensure_search_index(&mut self) -> Task<Message> {
        if self.shown_tab() != Tab::Search {
            if self.search_index.is_some()
                || self.search_index_building.is_some()
                || self.search_index_failed.is_some()
            {
                return self.invalidate_search_cache();
            }
            return Task::none();
        }
        let library_version = self.library_version;
        // The album list is installed before the derived `artists` snapshot. Building now would
        // fold the new albums with the old artist list under the new version; the install after
        // the swap invalidates and rebuilds it correctly.
        if self.library_view_swap {
            return Task::none();
        }
        if self
            .search_index
            .as_ref()
            .is_some_and(|index| index.matches(library_version))
        {
            return Task::none();
        }
        let stale = self.search_index.take();
        if stale.is_some() {
            // Stale index: do not keep showing results derived from it.
            self.clear_search_results();
        }
        let drop_old = drop_search_index(stale);
        if !should_start_index_build(
            self.search_index_building,
            self.search_index_failed,
            library_version,
        ) {
            return drop_old;
        }
        self.search_index_building = Some(library_version);
        let albums = Arc::clone(&self.albums);
        let artists = Arc::clone(&self.artists);
        let build = Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    SearchIndex::build(&albums, &artists, library_version)
                })
                .await
                .ok()
                .map(Arc::new)
            },
            move |index| Message::SearchIndexReady(library_version, index),
        );
        super::batch_tasks(vec![drop_old, build])
    }

    pub(crate) fn apply_search_index_ready(
        &mut self,
        library_version: u64,
        index: Option<Arc<SearchIndex>>,
    ) -> Task<Message> {
        if library_version != self.library_version || self.shown_tab() != Tab::Search {
            return drop_search_index(index);
        }
        self.search_index_building = None;
        match index {
            Some(index) => {
                self.search_index_failed = None;
                let drop_old = drop_search_index(self.search_index.replace(index));
                self.rebuild_search();
                drop_old
            }
            None => {
                // Record the failed version so opening Search does not respawn a failing build
                // every update tick until the library changes.
                self.search_index_failed = Some(library_version);
                Task::none()
            }
        }
    }

    /// Library/collections changed: the folded fields are stale.
    pub(super) fn invalidate_search_cache(&mut self) -> Task<Message> {
        let drop_old = drop_search_index(self.search_index.take());
        self.search_index_building = None;
        self.search_index_failed = None;
        self.clear_search_results();
        drop_old
    }

    fn clear_search_results(&mut self) {
        self.search_tracks.clear();
        self.search_albums.clear();
        self.search_artists.clear();
        self.search_playlists.clear();
    }

    /// Fills the result mirrors from the folded index; no per-query folding or Track clones.
    pub(crate) fn rebuild_search(&mut self) {
        self.clear_search_results();
        let q = fold(self.search_query.trim());
        if q.is_empty() {
            return;
        }
        let Some(index) = self
            .search_index
            .as_ref()
            .filter(|index| index.matches(self.library_version))
        else {
            return;
        };
        let results = index.query(&q);
        self.search_tracks = results.tracks;
        self.search_albums = results.albums;
        self.search_artists = results.artists;
        self.search_playlists = search_playlists(&self.collections, &self.smart_counts, &q);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustygrade_core::{SmartPlaylistData, Track};

    fn album(name: &str, artist: &str, track_titles: &[&str]) -> Album {
        Album {
            name: name.to_owned(),
            artist: artist.to_owned(),
            cover_thumb_path: None,
            cover_full_path: None,
            year: 2020,
            added_at: 1,
            tracks: track_titles
                .iter()
                .enumerate()
                .map(|(i, title)| Track {
                    id: format!("/m/{name}/{i}.flac"),
                    title: (*title).to_owned(),
                    artist: artist.to_owned(),
                    album: name.to_owned(),
                    duration: 180.0,
                    file_path: format!("/m/{name}/{i}.flac"),
                    track_number: i as i32 + 1,
                    disc_number: 1,
                    codec: "FLAC".to_owned(),
                    sample_rate: 44100,
                    bits_per_sample: 16,
                    channels: 2,
                    bitrate_kbps: 0,
                    cover_thumb_path: None,
                    cover_full_path: None,
                })
                .collect(),
        }
    }

    #[test]
    fn query_matches_folded_track_album_artist_and_playlist_fields() {
        let albums = vec![
            album("Élan", "Äther", &["Opening", "Second"]),
            album("Other", "Nobody", &["ÉLAN reprise"]),
        ];
        let artists = vec![ArtistSummary {
            name: "Élan Collective".to_owned(),
            album_indices: vec![0],
            track_count: 2,
            newest_added_at: 1,
        }];
        let collections = CollectionsData {
            playlists: vec![rustygrade_core::PlaylistData {
                id: 3,
                name: "Élan Mix".to_owned(),
                track_ids: vec!["/m/Élan/0.flac".to_owned()],
                ..Default::default()
            }],
            smart: Some(vec![SmartPlaylistData {
                id: 4,
                name: "Smart Élan".to_owned(),
                ..Default::default()
            }]),
            ..Default::default()
        };
        let index = SearchIndex::build(&albums, &artists, 1);
        let q = fold("éLAN");
        let results = index.query(&q);
        let mut smart_counts = std::collections::HashMap::new();
        smart_counts.insert(4, 7);
        let playlists = search_playlists(&collections, &smart_counts, &q);

        assert_eq!(results.tracks, vec![(1, 0)]);
        assert_eq!(results.albums, vec![0]);
        // Artists are returned in folded-name order; only "Élan Collective" matches.
        assert_eq!(results.artists, vec![0]);
        assert_eq!(
            playlists,
            vec![
                (PlaylistView::Custom(3), "Élan Mix".to_owned(), 1),
                (PlaylistView::Smart(4), "Smart Élan".to_owned(), 7),
            ]
        );
        assert!(index.matches(1) && !index.matches(2));
    }

    #[test]
    fn failed_version_is_not_retried_until_library_version_advances() {
        assert!(should_start_index_build(None, None, 5));
        assert!(!should_start_index_build(Some(5), None, 5));
        assert!(!should_start_index_build(None, Some(5), 5));
        assert!(should_start_index_build(None, Some(5), 6));
    }
}
