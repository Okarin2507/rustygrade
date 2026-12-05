use std::cmp::Reverse;
use std::collections::HashMap;

use rustygrade_core::{
    Album, ArtistSummary, CollectionsData, PlayStats, SmartPlaylists, UNKNOWN_ARTIST,
    canonical_library_sort, split_artists,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortField {
    #[default]
    Added,
    Name,
    Artist,
    Year,
    Played,
    Plays,
}

impl SortField {
    pub const ALL: [Self; 6] = [
        Self::Added,
        Self::Name,
        Self::Artist,
        Self::Year,
        Self::Played,
        Self::Plays,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Added => "DATE ADDED",
            Self::Name => "NAME",
            Self::Artist => "ARTIST",
            Self::Year => "YEAR",
            Self::Played => "LAST PLAYED",
            Self::Plays => "PLAY COUNT",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    Asc,
    #[default]
    Desc,
}

impl SortOrder {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// The library sort of the original (`MainViewModel.SortOptions`), extended with ascending played/plays
/// variants for the orthogonal Sort + Order sub-bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibrarySort {
    #[default]
    AddedDesc,
    AddedAsc,
    NameAsc,
    NameDesc,
    ArtistAsc,
    ArtistDesc,
    YearDesc,
    YearAsc,
    PlayedDesc,
    PlayedAsc,
    PlaysDesc,
    PlaysAsc,
}

impl LibrarySort {
    /// Menu order, as the C# build lists them (plus ascending played/plays).
    pub const ALL: [Self; 12] = [
        Self::AddedDesc,
        Self::AddedAsc,
        Self::NameAsc,
        Self::NameDesc,
        Self::ArtistAsc,
        Self::ArtistDesc,
        Self::YearDesc,
        Self::YearAsc,
        Self::PlayedDesc,
        Self::PlayedAsc,
        Self::PlaysDesc,
        Self::PlaysAsc,
    ];

    /// One table for the stored key and the menu label, in menu order.
    pub const SPECS: [(Self, &'static str, &'static str); 12] = [
        (Self::AddedDesc, "added_desc", "RECENTLY ADDED"),
        (Self::AddedAsc, "added_asc", "OLDEST ADDED"),
        (Self::NameAsc, "name_asc", "NAME [A-Z]"),
        (Self::NameDesc, "name_desc", "NAME [Z-A]"),
        (Self::ArtistAsc, "artist_asc", "ARTIST [A-Z]"),
        (Self::ArtistDesc, "artist_desc", "ARTIST [Z-A]"),
        (Self::YearDesc, "year_desc", "NEWEST"),
        (Self::YearAsc, "year_asc", "OLDEST"),
        (Self::PlayedDesc, "played_desc", "RECENTLY PLAYED"),
        (Self::PlayedAsc, "played_asc", "LEAST RECENTLY PLAYED"),
        (Self::PlaysDesc, "plays_desc", "MOST PLAYED"),
        (Self::PlaysAsc, "plays_asc", "LEAST PLAYED"),
    ];

    pub fn as_str(self) -> &'static str {
        Self::SPECS
            .iter()
            .find(|(variant, _, _)| *variant == self)
            .map_or("added_desc", |(_, key, _)| key)
    }

    /// Reads a stored key (old Rust keys and unknown values included, see `canonical_library_sort`).
    pub fn from_key(s: &str) -> Self {
        let key = canonical_library_sort(s);
        Self::ALL
            .iter()
            .copied()
            .find(|v| v.as_str() == key)
            .unwrap_or_default()
    }

    pub const fn field(self) -> SortField {
        match self {
            Self::AddedDesc | Self::AddedAsc => SortField::Added,
            Self::NameAsc | Self::NameDesc => SortField::Name,
            Self::ArtistAsc | Self::ArtistDesc => SortField::Artist,
            Self::YearDesc | Self::YearAsc => SortField::Year,
            Self::PlayedDesc | Self::PlayedAsc => SortField::Played,
            Self::PlaysDesc | Self::PlaysAsc => SortField::Plays,
        }
    }

    pub const fn order(self) -> SortOrder {
        match self {
            Self::AddedAsc
            | Self::NameAsc
            | Self::ArtistAsc
            | Self::YearAsc
            | Self::PlayedAsc
            | Self::PlaysAsc => SortOrder::Asc,
            Self::AddedDesc
            | Self::NameDesc
            | Self::ArtistDesc
            | Self::YearDesc
            | Self::PlayedDesc
            | Self::PlaysDesc => SortOrder::Desc,
        }
    }

    pub const fn from_parts(field: SortField, order: SortOrder) -> Self {
        match (field, order) {
            (SortField::Added, SortOrder::Desc) => Self::AddedDesc,
            (SortField::Added, SortOrder::Asc) => Self::AddedAsc,
            (SortField::Name, SortOrder::Asc) => Self::NameAsc,
            (SortField::Name, SortOrder::Desc) => Self::NameDesc,
            (SortField::Artist, SortOrder::Asc) => Self::ArtistAsc,
            (SortField::Artist, SortOrder::Desc) => Self::ArtistDesc,
            (SortField::Year, SortOrder::Desc) => Self::YearDesc,
            (SortField::Year, SortOrder::Asc) => Self::YearAsc,
            (SortField::Played, SortOrder::Desc) => Self::PlayedDesc,
            (SortField::Played, SortOrder::Asc) => Self::PlayedAsc,
            (SortField::Plays, SortOrder::Desc) => Self::PlaysDesc,
            (SortField::Plays, SortOrder::Asc) => Self::PlaysAsc,
        }
    }

    pub const fn with_field(self, field: SortField) -> Self {
        Self::from_parts(field, self.order())
    }

    pub const fn toggle_order(self) -> Self {
        Self::from_parts(self.field(), self.order().toggle())
    }

    pub fn label(self) -> &'static str {
        Self::SPECS
            .iter()
            .find(|(variant, _, _)| *variant == self)
            .map_or("", |(_, _, label)| label)
    }

    pub fn uses_stats(self) -> bool {
        matches!(
            self,
            Self::PlayedDesc | Self::PlayedAsc | Self::PlaysDesc | Self::PlaysAsc
        )
    }
}

/// Case-insensitive text key (Unicode lowercase), used for every comparison and match in the library.
pub fn fold(s: &str) -> String {
    s.to_lowercase()
}

/// The artist key an artist page is opened with.
pub fn artist_key(name: &str) -> String {
    let trimmed = name.trim();
    fold(if trimmed.is_empty() {
        UNKNOWN_ARTIST
    } else {
        trimmed
    })
}

/// Last play time and total plays of an album's tracks.
fn album_plays(album: &Album, stats: &PlayStats) -> (i64, i64) {
    let mut last = 0;
    let mut count = 0;
    for t in &album.tracks {
        if let Some(s) = stats.get(&t.id) {
            last = last.max(s.last);
            count += i64::from(s.count);
        }
    }
    (last, count)
}

/// The library grid order: every album, sorted like the original's `RebuildLibrary`. The sort is stable, so
/// albums that tie keep the order they were loaded in.
pub fn sort_albums(albums: &[Album], sort: LibrarySort, stats: &PlayStats) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..albums.len()).collect();
    match sort {
        LibrarySort::AddedDesc => idx.sort_by_key(|&i| Reverse(albums[i].added_at)),
        LibrarySort::AddedAsc => idx.sort_by_key(|&i| albums[i].added_at),
        LibrarySort::NameAsc => idx.sort_by_cached_key(|&i| fold(&albums[i].name)),
        LibrarySort::NameDesc => idx.sort_by_cached_key(|&i| Reverse(fold(&albums[i].name))),
        LibrarySort::ArtistAsc => idx.sort_by_cached_key(|&i| fold(&albums[i].artist)),
        LibrarySort::ArtistDesc => idx.sort_by_cached_key(|&i| Reverse(fold(&albums[i].artist))),
        LibrarySort::YearDesc => idx.sort_by_key(|&i| Reverse(albums[i].year)),
        LibrarySort::YearAsc => idx.sort_by_key(|&i| {
            if albums[i].year > 0 {
                albums[i].year
            } else {
                i32::MAX
            }
        }),
        // Albums never played keep their added order at the end
        LibrarySort::PlayedDesc => idx.sort_by_cached_key(|&i| {
            let (last, _) = album_plays(&albums[i], stats);
            (Reverse(last), Reverse(albums[i].added_at))
        }),
        LibrarySort::PlayedAsc => idx.sort_by_cached_key(|&i| {
            let (last, _) = album_plays(&albums[i], stats);
            (
                if last > 0 { last } else { i64::MAX },
                albums[i].added_at,
            )
        }),
        LibrarySort::PlaysDesc => idx.sort_by_cached_key(|&i| {
            let (last, count) = album_plays(&albums[i], stats);
            (Reverse(count), Reverse(last), Reverse(albums[i].added_at))
        }),
        LibrarySort::PlaysAsc => idx.sort_by_cached_key(|&i| {
            let (last, count) = album_plays(&albums[i], stats);
            (count, last, albums[i].added_at)
        }),
    }
    idx
}

/// The artists in the library sort (`SortedArtists` of the original): names alphabetically, dates by the
/// artist's newest album.
pub fn sort_artists(
    artists: &[ArtistSummary],
    albums: &[Album],
    sort: LibrarySort,
    stats: &PlayStats,
) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..artists.len()).collect();
    fn artist_albums<'a>(
        a: &'a ArtistSummary,
        albums: &'a [Album],
    ) -> impl Iterator<Item = &'a Album> {
        a.album_indices.iter().filter_map(|&ai| albums.get(ai))
    }
    let plays = |a: &ArtistSummary| {
        artist_albums(a, albums)
            .map(|al| album_plays(al, stats))
            .fold((0i64, 0i64), |(l, c), (al, ac)| (l.max(al), c + ac))
    };
    match sort {
        LibrarySort::NameAsc | LibrarySort::ArtistAsc => {
            idx.sort_by_cached_key(|&i| fold(&artists[i].name))
        }
        LibrarySort::NameDesc | LibrarySort::ArtistDesc => {
            idx.sort_by_cached_key(|&i| Reverse(fold(&artists[i].name)))
        }
        LibrarySort::AddedAsc => idx.sort_by_cached_key(|&i| {
            artist_albums(&artists[i], albums)
                .map(|a| a.added_at)
                .min()
                .unwrap_or(0)
        }),
        LibrarySort::YearDesc => idx.sort_by_cached_key(|&i| {
            Reverse(
                artist_albums(&artists[i], albums)
                    .map(|a| a.year)
                    .max()
                    .unwrap_or(0),
            )
        }),
        LibrarySort::YearAsc => idx.sort_by_cached_key(|&i| {
            artist_albums(&artists[i], albums)
                .map(|a| a.year)
                .filter(|y| *y > 0)
                .min()
                .unwrap_or(i32::MAX)
        }),
        LibrarySort::PlayedDesc => {
            idx.sort_by_cached_key(|&i| (Reverse(plays(&artists[i]).0), fold(&artists[i].name)))
        }
        LibrarySort::PlayedAsc => idx.sort_by_cached_key(|&i| {
            let last = plays(&artists[i]).0;
            (
                if last > 0 { last } else { i64::MAX },
                fold(&artists[i].name),
            )
        }),
        LibrarySort::PlaysDesc => {
            idx.sort_by_cached_key(|&i| (Reverse(plays(&artists[i]).1), fold(&artists[i].name)))
        }
        LibrarySort::PlaysAsc => idx.sort_by_cached_key(|&i| {
            let (last, count) = plays(&artists[i]);
            (count, last, fold(&artists[i].name))
        }),
        LibrarySort::AddedDesc => idx.sort_by_key(|&i| Reverse(artists[i].newest_added_at)),
    }
    idx
}

/// Flattens every library track as `(album_idx, track_idx)` sorted according to `sort`.
pub fn sort_tracks(albums: &[Album], sort: LibrarySort, stats: &PlayStats) -> Vec<(u32, u32)> {
    let total: usize = albums.iter().map(|a| a.tracks.len()).sum();
    let mut idx: Vec<(u32, u32)> = Vec::with_capacity(total);
    for (aidx, album) in albums.iter().enumerate() {
        for tidx in 0..album.tracks.len() {
            idx.push((aidx as u32, tidx as u32));
        }
    }
    let track_artist = |aidx: u32, tidx: u32| -> String {
        let album = &albums[aidx as usize];
        let track = &album.tracks[tidx as usize];
        let raw = if track.artist.trim().is_empty() {
            &album.artist
        } else {
            &track.artist
        };
        fold(raw)
    };
    let track_stat = |aidx: u32, tidx: u32| -> (i64, i32) {
        let tid = &albums[aidx as usize].tracks[tidx as usize].id;
        stats.get(tid).map_or((0, 0), |s| (s.last, s.count))
    };
    match sort {
        LibrarySort::AddedDesc => idx.sort_by_key(|&(a, _)| Reverse(albums[a as usize].added_at)),
        LibrarySort::AddedAsc => idx.sort_by_key(|&(a, _)| albums[a as usize].added_at),
        LibrarySort::NameAsc => {
            idx.sort_by_cached_key(|&(a, t)| fold(&albums[a as usize].tracks[t as usize].title))
        }
        LibrarySort::NameDesc => idx.sort_by_cached_key(|&(a, t)| {
            Reverse(fold(&albums[a as usize].tracks[t as usize].title))
        }),
        LibrarySort::ArtistAsc => idx.sort_by_cached_key(|&(a, t)| track_artist(a, t)),
        LibrarySort::ArtistDesc => idx.sort_by_cached_key(|&(a, t)| Reverse(track_artist(a, t))),
        LibrarySort::YearDesc => idx.sort_by_key(|&(a, _)| Reverse(albums[a as usize].year)),
        LibrarySort::YearAsc => idx.sort_by_key(|&(a, _)| {
            let y = albums[a as usize].year;
            if y > 0 { y } else { i32::MAX }
        }),
        LibrarySort::PlayedDesc => idx.sort_by_cached_key(|&(a, t)| {
            let (last, _) = track_stat(a, t);
            (Reverse(last), Reverse(albums[a as usize].added_at))
        }),
        LibrarySort::PlayedAsc => idx.sort_by_cached_key(|&(a, t)| {
            let (last, _) = track_stat(a, t);
            (
                if last > 0 { last } else { i64::MAX },
                albums[a as usize].added_at,
            )
        }),
        LibrarySort::PlaysDesc => idx.sort_by_cached_key(|&(a, t)| {
            let (last, count) = track_stat(a, t);
            (
                Reverse(count),
                Reverse(last),
                Reverse(albums[a as usize].added_at),
            )
        }),
        LibrarySort::PlaysAsc => idx.sort_by_cached_key(|&(a, t)| {
            let (last, count) = track_stat(a, t);
            (
                count,
                if last > 0 { last } else { i64::MAX },
                albums[a as usize].added_at,
            )
        }),
    }
    idx
}

/// Groups the albums by individual album artist (splitting multi-artist credits on separators
/// such as `;`, `/`, `、`, `feat.`, ` × `), in the order the artists first appear in the library.
/// Each artist's albums are newest first (year, then added).
pub fn group_artists(albums: &[Album]) -> Vec<ArtistSummary> {
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut artists: Vec<ArtistSummary> = Vec::new();
    for (album_idx, album) in albums.iter().enumerate() {
        let split = split_artists(&album.artist);
        let names: Vec<&str> = if split.is_empty() {
            vec![UNKNOWN_ARTIST]
        } else {
            split
        };
        for name in names {
            let i = *by_key.entry(fold(name)).or_insert_with(|| {
                artists.push(ArtistSummary {
                    name: name.to_owned(),
                    album_indices: Vec::new(),
                    track_count: 0,
                    newest_added_at: 0,
                });
                artists.len() - 1
            });
            let entry = &mut artists[i];
            entry.track_count += album.tracks.len();
            entry.newest_added_at = entry.newest_added_at.max(album.added_at);
            entry.album_indices.push(album_idx);
        }
    }
    for artist in &mut artists {
        artist
            .album_indices
            .sort_by_key(|&i| (Reverse(albums[i].year), Reverse(albums[i].added_at)));
    }
    artists
}

pub fn ensure_default_smart_playlists(collections: &mut CollectionsData) -> bool {
    if collections.smart.is_none() {
        collections.smart = Some(SmartPlaylists::examples());
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustygrade_core::Track;

    fn mk_album(name: &str, artist: &str, year: i32, added_at: i64, track_title: &str) -> Album {
        Album {
            name: name.to_owned(),
            artist: artist.to_owned(),
            cover_thumb_path: None,
            cover_full_path: None,
            year,
            added_at,
            tracks: vec![Track {
                id: format!("/m/{name}/01.flac"),
                title: track_title.to_owned(),
                artist: artist.to_owned(),
                album: name.to_owned(),
                duration: 180.0,
                file_path: format!("/m/{name}/01.flac"),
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
    fn sorts_searches_and_groups_artists() {
        let albums = vec![
            mk_album("Zebra", "Ado", 2024, 10, "Show"),
            mk_album("alpha", "ado", 2022, 30, "Usseewa"),
            mk_album("Jazz", "Miles", 1959, 20, "So What"),
        ];
        let stats = PlayStats::default();

        assert_eq!(
            sort_albums(&albums, LibrarySort::AddedDesc, &stats),
            vec![1, 2, 0]
        );
        assert_eq!(
            sort_albums(&albums, LibrarySort::NameAsc, &stats),
            vec![1, 2, 0]
        );
        assert_eq!(
            sort_albums(&albums, LibrarySort::NameDesc, &stats),
            vec![0, 2, 1]
        );

        let artists = group_artists(&albums);
        assert_eq!(artists.len(), 2);
        assert_eq!(artists[0].name, "Ado");
        assert_eq!(artists[0].album_indices, vec![0, 1]);
        assert_eq!(artists[0].track_count, 2);
        assert_eq!(artists[0].newest_added_at, 30);
        assert_eq!(
            sort_artists(&artists, &albums, LibrarySort::NameDesc, &stats),
            vec![1, 0]
        );
        assert_eq!(
            sort_artists(&artists, &albums, LibrarySort::YearAsc, &stats),
            vec![1, 0]
        );
    }

    #[test]
    fn ties_keep_load_order_and_year_zero_sorts_last() {
        let albums = vec![
            mk_album("C", "X", 2000, 5, "a"),
            mk_album("A", "Y", 2000, 5, "b"),
            mk_album("B", "Z", 2000, 5, "c"),
        ];
        let stats = PlayStats::default();
        for sort in LibrarySort::ALL {
            if matches!(
                sort,
                LibrarySort::NameAsc
                    | LibrarySort::NameDesc
                    | LibrarySort::ArtistAsc
                    | LibrarySort::ArtistDesc
            ) {
                continue;
            }
            assert_eq!(
                sort_albums(&albums, sort, &stats),
                vec![0, 1, 2],
                "{sort:?}"
            );
        }
        let with_zero = vec![
            mk_album("Unk", "X", 0, 1, "a"),
            mk_album("Known", "Y", 1995, 2, "b"),
        ];
        assert_eq!(
            sort_albums(&with_zero, LibrarySort::YearAsc, &stats),
            vec![1, 0]
        );
    }

    #[test]
    fn unicode_case_folds_and_sort_keys_roundtrip() {
        let albums = vec![
            mk_album("Élan", "Äther", 2001, 1, "x"),
            mk_album("b", "äther", 2002, 2, "y"),
        ];
        assert_eq!(group_artists(&albums).len(), 1);
        assert!(fold("Élan").contains(&fold("ÉLAN")));
        for s in LibrarySort::ALL {
            assert_eq!(LibrarySort::from_key(s.as_str()), s);
        }
        assert_eq!(LibrarySort::from_key("title_asc"), LibrarySort::NameAsc);
        assert_eq!(LibrarySort::from_key("bogus"), LibrarySort::AddedDesc);
    }

    #[test]
    fn sort_specs_match_the_menu_and_are_unique() {
        assert_eq!(
            LibrarySort::SPECS.map(|(variant, _, _)| variant),
            LibrarySort::ALL
        );
        let keys: std::collections::HashSet<&str> =
            LibrarySort::SPECS.iter().map(|(_, key, _)| *key).collect();
        assert_eq!(keys.len(), LibrarySort::SPECS.len());
        for (variant, key, label) in LibrarySort::SPECS {
            assert_eq!(variant.as_str(), key);
            assert_eq!(variant.label(), label);
        }
    }

    #[test]
    fn initializes_default_smart_playlists_only_once() {
        let mut c = CollectionsData::default();
        assert!(ensure_default_smart_playlists(&mut c));
        assert_eq!(c.smart.as_ref().unwrap().len(), 4);
        assert!(!ensure_default_smart_playlists(&mut c));
    }

    #[test]
    fn sort_field_and_order_roundtrip_all_variants() {
        for sort in LibrarySort::ALL {
            assert_eq!(LibrarySort::from_parts(sort.field(), sort.order()), sort);
            assert_eq!(sort.toggle_order().toggle_order(), sort);
            assert_ne!(sort.toggle_order().order(), sort.order());
        }
        assert_eq!(
            LibrarySort::AddedDesc.with_field(SortField::Name),
            LibrarySort::NameDesc
        );
        assert_eq!(
            LibrarySort::NameAsc.with_field(SortField::Plays),
            LibrarySort::PlaysAsc
        );
    }

    #[test]
    fn sort_tracks_handles_title_artist_year_and_stats() {
        let mut albums = vec![
            mk_album("Zebra", "Ado", 2024, 10, "Show"),
            mk_album("alpha", "Zed", 2022, 30, "Alpha"),
            mk_album("ZeroYear", "Miles", 0, 20, "Middle"),
        ];
        let base = albums[0].tracks[0].clone();
        albums[0].tracks.push(Track {
            id: "/m/Zebra/02.flac".to_owned(),
            title: "Bells".to_owned(),
            artist: "Beta".to_owned(),
            ..base
        });
        let mut stats = PlayStats::default();
        stats.tracks.insert(
            "/m/Zebra/02.flac".to_owned(),
            rustygrade_core::PlayStat { count: 5, last: 200 },
        );
        stats.tracks.insert(
            "/m/alpha/01.flac".to_owned(),
            rustygrade_core::PlayStat { count: 1, last: 100 },
        );

        assert_eq!(
            sort_tracks(&albums, LibrarySort::NameAsc, &stats),
            vec![(1, 0), (0, 1), (2, 0), (0, 0)]
        );
        assert_eq!(
            sort_tracks(&albums, LibrarySort::NameDesc, &stats),
            vec![(0, 0), (2, 0), (0, 1), (1, 0)]
        );
        assert_eq!(
            sort_tracks(&albums, LibrarySort::YearAsc, &stats),
            vec![(1, 0), (0, 0), (0, 1), (2, 0)]
        );
        assert_eq!(
            sort_tracks(&albums, LibrarySort::PlaysDesc, &stats)[..2],
            [(0, 1), (1, 0)]
        );
        assert_eq!(
            sort_tracks(&albums, LibrarySort::PlayedAsc, &stats)[..2],
            [(1, 0), (0, 1)]
        );
        // Album/artist ascending played puts unplayed last as well.
        assert_eq!(
            sort_albums(&albums, LibrarySort::PlayedAsc, &stats),
            vec![1, 0, 2]
        );
        let artists = group_artists(&albums);
        assert_eq!(
            sort_artists(&artists, &albums, LibrarySort::PlaysDesc, &stats)[0],
            0
        );
    }

    #[test]
    fn group_artists_splits_collaborations_and_merges_shared_artists() {
        let albums = vec![
            mk_album(
                "SMT III",
                "アトラスサウンドチーム; ATLUS GAME MUSIC",
                2003,
                10,
                "Fierce Battle",
            ),
            mk_album("PGR 1", "战双帕弥什/GhostFinal", 2022, 20, "Lamia"),
            mk_album(
                "PGR 2",
                "战双帕弥什/Kinoko蘑菇/GhostFinal/Vanguard Sound",
                2023,
                30,
                "Hikari",
            ),
            mk_album("Back in Black", "AC/DC", 1980, 5, "Hells Bells"),
            mk_album("Empty", "   ", 0, 1, "Track"),
        ];
        let artists = group_artists(&albums);
        let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "アトラスサウンドチーム",
                "ATLUS GAME MUSIC",
                "战双帕弥什",
                "GhostFinal",
                "Kinoko蘑菇",
                "Vanguard Sound",
                "AC/DC",
                UNKNOWN_ARTIST,
            ]
        );
        // Shared artists collect both albums, newest first.
        let pgr = artists.iter().find(|a| a.name == "战双帕弥什").unwrap();
        assert_eq!(pgr.album_indices, vec![2, 1]);
        assert_eq!(pgr.track_count, 2);
        assert_eq!(pgr.newest_added_at, 30);

        let gf = artists.iter().find(|a| a.name == "GhostFinal").unwrap();
        assert_eq!(gf.album_indices, vec![2, 1]);
        assert_eq!(gf.track_count, 2);
    }
}
