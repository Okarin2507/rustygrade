//! Shared library/detail pages, virtualized card grids, track rows, and search views.

mod cards;
mod detail;
mod detail_views;
mod nav;
mod rows;
mod search;

pub use cards::{
    CardMotion, GridArea, LIB_SCROLL_STEP, artists_grid, char_width_px, empty_library_box, fit, fit_owned, media_card_opts,
    virtual_card_grid, visible_card_range, visible_row_range,
};
pub use detail::{DETAIL_SCROLL_STEP, NO_COVER_TINT};
pub use detail_views::{
    album_detail, artist_detail, detail_unavailable, playlist_page, playlists_overview,
};
pub(crate) use rows::track_row;
pub use search::search_page;

/// Virtualized vertical stride for `track_row` (row height + `reorder::SPACING`).
pub(crate) const TRACK_ROW_STRIDE: f32 = 64.0;

use crate::{AlbumKey, PlaylistView};

/// What a detail page lists. Messages carry this instead of tracks to avoid copying lists per row.
#[derive(Debug, Clone, PartialEq)]
pub enum DetailCtx {
    Album(AlbumKey),
    Artist(String),
    Playlist(PlaylistView),
}

/// A detail page remembered by navigation history (`BACK`).
#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Album(AlbumKey),
    Artist(String),
    Playlist(PlaylistView),
}
