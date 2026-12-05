use iced::widget::{column, container, row, scrollable, space, text, tooltip};
use iced::{Alignment, Background, Color, Element, Length, Padding};
use rustygrade_core::{CoverPaths, UNKNOWN_ARTIST, split_artists};

use super::DetailCtx;
use super::cards::{
    CardMotion, GridArea, card_grid, empty_state, liked_playlist_card, media_card,
    media_card_opts,
};
use super::detail::{DetailSpec, detail_page};
use super::rows::track_row;
use crate::motion::button;
use crate::app::DetailRows;
use crate::library_view::artist_key;
use crate::smooth_scroll::smooth;
use crate::views::{bold, orbit_section, orbit_tooltip};
use crate::{AlbumKey, App, Message, PlaylistView, context_menu, icons, motion, theme};

pub fn album_detail<'a>(app: &'a App, accent: Color) -> Option<Element<'a, Message>> {
    let key = app.selected_album.as_ref()?;
    let ctx = DetailCtx::Album(key.clone());
    let cache = app.detail_cache_current()?;
    let album = app.find_album(key)?;
    let cover = app.covers.get_first(&[
        album.cover_full_path.as_deref(),
        album.cover_thumb_path.as_deref(),
    ]);
    let all_liked = cache.all_liked;
    let k_menu = key.clone();
    let ctx_for_like = ctx.clone();
    let extra = row![
        button(icons::icon(
            if all_liked { "heartfilled" } else { "heart" },
            26.0,
            if all_liked {
                theme::t().warm
            } else {
                theme::t().text_dim
            }
        ))
        .padding(8)
        .style(theme::bare_button_style())
        .on_press(Message::ToggleLikeDetail(ctx_for_like)),
        context_menu::left_trigger(
            button(icons::icon("more", 26.0, theme::t().text_dim))
                .padding(8)
                .style(theme::bare_button_style())
                .on_press(Message::Noop),
            move |pos| Message::OpenDetailMenu(DetailCtx::Album(k_menu.clone()), pos),
        ),
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let split = split_artists(&album.artist);
    let artist_links: Vec<(String, String)> = if split.is_empty() {
        vec![(UNKNOWN_ARTIST.to_owned(), artist_key(UNKNOWN_ARTIST))]
    } else {
        split
            .into_iter()
            .map(|name| (name.to_owned(), artist_key(name)))
            .collect()
    };

    let spec = DetailSpec {
        ctx,
        chip: "ALBUM_DATA",
        title: album.name.clone(),
        artist: None,
        year: Some(album.year),
        quality: cache.quality.as_deref(),
        cover,
        tint: app.detail_tint.unwrap_or(theme::t().surface),
        show_cover_col: false,
        extra: Some(extra.into()),
        artist_links,
        body: None,
        meta_text: None,
        is_liked_cover: false,
        change_cover_artist: None,
        change_cover_playlist: None,
        rename_playlist_id: None,
        album_artist: Some(album.artist.clone()),
        album_year: album.year,
    };
    Some(detail_page(app, spec, DetailRows::new(cache), accent))
}

/// Renders the artist page: header, most played tracks, and album cards.
pub fn artist_detail<'a>(app: &'a App, accent: Color) -> Option<Element<'a, Message>> {
    let key = app.selected_artist.as_deref()?;
    let ctx = DetailCtx::Artist(key.to_owned());
    let cache = app.detail_cache_current()?;
    let artist = app.find_artist(key)?;
    let artist_albums: Vec<&rustygrade_core::Album> = cache
        .artist_albums
        .iter()
        .filter_map(|&idx| app.albums.get(idx as usize))
        .collect();
    let cover = app.artist_art.handle(key);

    let popular: Vec<&'a rustygrade_core::Track> = cache
        .popular
        .iter()
        .filter_map(|&(aidx, tidx)| app.track_at(aidx, tidx))
        .collect();

    let section = |label: String| -> Element<'a, Message> {
        container(
            text(theme::hud(label).into_owned())
                .size(14)
                .font(bold())
                .color(theme::t().text_dim),
        )
            .padding(Padding {
                top: 16.0,
                right: 0.0,
                bottom: 12.0,
                left: 0.0,
            })
            .into()
    };
    let mut body = column![].spacing(2);
    if !popular.is_empty() {
        body = body.push(section("MOST PLAYED".to_owned()));
        let owned: Vec<rustygrade_core::Track> = popular.iter().map(|&t| t.clone()).collect();
        for (i, &t) in popular.iter().enumerate() {
            let play = Message::PlayTrackFromList(owned.clone(), i);
            body = body.push(track_row(
                app,
                t,
                i + 1,
                None,
                0,
                true,
                None,
                play,
                accent,
            ));
        }
    }
    let n = artist_albums.len();
    body = body.push(section(format!("ALBUMS ({n})")));
    let (columns, card_w, card_h) = app.grid_layout(GridArea::Detail);
    let cards: Vec<Element<'a, Message>> = artist_albums
        .iter()
        .map(|a| {
            let k = AlbumKey::from_album(a);
            let k_menu = k.clone();
            let c = app
                .covers
                .get_first(&[a.cover_thumb_path.as_deref(), a.cover_full_path.as_deref()]);
            let sub = if a.year > 0 {
                a.year.to_string()
            } else {
                theme::caps(&a.artist)
            };
            let card = media_card(
                a.name.clone(),
                sub,
                c,
                &a.name,
                card_w,
                card_h,
                accent,
                Message::SelectAlbum(k),
            );
            context_menu::trigger(card, move |pos| Message::OpenAlbumMenu(k_menu.clone(), pos))
        })
        .collect();
    body = body.push(card_grid(cards, columns));

    let artist_extra: Option<Element<'a, Message>> = app.artist_art.is_custom(key).then(|| {
        let reset_key = key.to_owned();
        orbit_tooltip(
            button(
                row![
                    icons::icon("x", 14.0, theme::t().text_dim),
                    text(theme::hud("RESET IMAGE"))
                        .size(theme::t().pick(11.0, 13.0))
                        .font(bold()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .style(theme::ghost_button_style(false))
            .on_press(Message::ResetArtistCover(reset_key)),
            "Removes your custom picture and restores automatic artist image lookup.".to_owned(),
            theme::t().warm,
            tooltip::Position::Top,
        )
    });

    let spec = DetailSpec {
        ctx,
        chip: "ARTIST",
        title: artist.name.clone(),
        artist: None,
        year: None,
        quality: None,
        cover,
        tint: app.detail_tint.unwrap_or(theme::t().surface),
        show_cover_col: true,
        extra: artist_extra,
        artist_links: Vec::new(),
        body: Some(body.into()),
        meta_text: Some(if n == 1 {
            theme::hud("1 ALBUM").into_owned()
        } else {
            theme::hud(format!("{n} ALBUMS")).into_owned()
        }),
        is_liked_cover: false,
        change_cover_artist: Some(key.to_owned()),
        change_cover_playlist: None,
        rename_playlist_id: None,
        album_artist: None,
        album_year: 0,
    };
    Some(detail_page(app, spec, DetailRows::new(cache), accent))
}

/// Favorites, custom playlist, or smart playlist detail view.
pub fn playlist_page<'a>(app: &'a App, accent: Color) -> Element<'a, Message> {
    let view = app.playlist_view;
    let ctx = DetailCtx::Playlist(view);
    let liked_tint = Color::from_rgb8(0x50, 0x38, 0xA0);
    let Some(cache) = app.detail_cache_current() else {
        return detail_unavailable();
    };

    let (chip, title, tint, is_liked_cover, change_cover_playlist, extra): (
        &str,
        String,
        Color,
        bool,
        Option<i64>,
        Option<Element<'a, Message>>,
    ) = match view {
        PlaylistView::Liked => {
            let extra: Element<'a, Message> = context_menu::left_trigger(
                button(icons::icon("more", 26.0, theme::t().text_dim))
                    .padding(8)
                    .style(theme::bare_button_style())
                    .on_press(Message::Noop),
                move |pos| Message::OpenDetailMenu(DetailCtx::Playlist(PlaylistView::Liked), pos),
            );
            (
                "PLAYLIST_DATA",
                theme::hud("FAVORITES").into_owned(),
                liked_tint,
                true,
                None,
                Some(extra),
            )
        }
        PlaylistView::Custom(id) => {
            let name = app
                .collections
                .playlists
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            let all_liked = cache.all_liked;
            let can_like = !cache.indices.is_empty();
            let like_ctx = ctx.clone();
            let extra: Element<'a, Message> = button(icons::icon(
                if all_liked { "heartfilled" } else { "heart" },
                26.0,
                if all_liked {
                    theme::t().warm
                } else {
                    theme::t().text_dim
                },
            ))
            .padding(8)
            .style(theme::bare_button_style())
            .on_press_maybe(can_like.then_some(Message::ToggleLikeDetail(like_ctx)))
            .into();
            (
                "PLAYLIST_DATA",
                name,
                app.detail_tint.unwrap_or(theme::t().surface),
                false,
                Some(id),
                Some(extra),
            )
        }
        PlaylistView::Smart(id) => {
            let sp = app
                .collections
                .smart
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|s| s.id == id);
            let extra: Option<Element<'a, Message>> = sp.map(|_| {
                context_menu::left_trigger(
                    button(icons::icon("more", 26.0, theme::t().text_dim))
                        .padding(6)
                        .style(theme::bare_button_style())
                        .on_press(Message::Noop),
                    move |pos| {
                        Message::OpenDetailMenu(DetailCtx::Playlist(PlaylistView::Smart(id)), pos)
                    },
                )
            });
            (
                "SMART_DATA",
                sp.map(|s| s.name.clone()).unwrap_or_default(),
                app.detail_tint.unwrap_or(theme::t().surface),
                false,
                None,
                extra,
            )
        }
    };

    let custom_cover = if let PlaylistView::Custom(id) = view {
        app.collections
            .playlists
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| CoverPaths::to_local_path(p.cover_art.as_deref()))
    } else {
        None
    };
    let cover = custom_cover
        .as_deref()
        .and_then(|p| app.covers.get_playlist_cover(p, true))
        .or_else(|| {
            cache
                .indices
                .first()
                .and_then(|&(aidx, tidx)| app.track_at(aidx, tidx))
                .and_then(|t| {
                    app.covers
                        .get_first(&[t.cover_full_path.as_deref(), t.cover_thumb_path.as_deref()])
                })
        });
    let quality = cache.quality.as_deref();
    let spec = DetailSpec {
        ctx,
        chip,
        title,
        artist: if matches!(view, PlaylistView::Liked) {
            Some(theme::hud("USER DATA").into_owned())
        } else {
            None
        },
        year: None,
        quality,
        cover,
        tint,
        show_cover_col: true,
        extra,
        artist_links: Vec::new(),
        body: None,
        meta_text: None,
        is_liked_cover,
        change_cover_artist: None,
        change_cover_playlist,
        rename_playlist_id: match view {
            PlaylistView::Custom(id) => Some(id),
            _ => None,
        },
        album_artist: None,
        album_year: 0,
    };
    detail_page(app, spec, DetailRows::new(cache), accent)
}

/// Grid overview of built-in Favorites, custom playlists, and smart playlists shown when the `PLAYLISTS` top-bar tab is active.
pub fn playlists_overview<'a>(app: &'a App, accent: Color) -> Element<'a, Message> {
    let custom = &app.collections.playlists;
    let smart = app.collections.smart.as_deref().unwrap_or(&[]);

    let (columns, card_w, card_h) = app.grid_layout(GridArea::Library);
    let heading = |label: String, color: Color| -> Element<'a, Message> {
        let mut line = row![].spacing(8).align_y(Alignment::Center);
        if !theme::t().is_material() {
            line = line.push(
                container(space::horizontal())
                    .width(6)
                    .height(6)
                    .style(theme::fill_style(color)),
            );
        }
        line.push(
            text(theme::hud(label).into_owned())
                .size(12)
                .font(bold())
                .color(theme::t().text_dim),
        )
        .into()
    };

    let mut sections: Vec<Element<'a, Message>> = Vec::new();
    sections.push(heading(format!("PLAYLISTS ({})", 1 + custom.len()), theme::t().warm));

    let liked_count = app.collections.liked.len();
    let fav_card = liked_playlist_card(
        liked_count,
        card_w,
        card_h,
        Message::OpenPlaylistPage(PlaylistView::Liked),
        (liked_count > 0)
            .then_some(Message::PlayDetail(DetailCtx::Playlist(PlaylistView::Liked), None)),
    );
    let mut cards: Vec<Element<'a, Message>> = Vec::with_capacity(1 + custom.len());
    cards.push(context_menu::trigger(fav_card, |pos| {
        Message::OpenPlaylistMenu(PlaylistView::Liked, pos)
    }));
    cards.extend(custom.iter().map(|p| {
        let cover = CoverPaths::to_local_path(p.cover_art.as_deref())
            .and_then(|full| app.covers.get_playlist_cover(&full, false))
            .or_else(|| {
                p.track_ids
                    .first()
                    .and_then(|tid| app.lookup_track(tid))
                    .and_then(|t| {
                        app.covers.get_first(&[
                            t.cover_thumb_path.as_deref(),
                            t.cover_full_path.as_deref(),
                        ])
                    })
            });
        let view = PlaylistView::Custom(p.id);
        let card = media_card_opts(
            p.name.clone(),
            crate::views::fmt_tracks(p.track_ids.len()),
            cover,
            &p.name,
            card_w,
            card_h,
            accent,
            Message::OpenPlaylistPage(view),
            Some(CardMotion {
                key: motion::key_of(&("pl", p.id)),
                play: (!p.track_ids.is_empty())
                    .then_some(Message::PlayDetail(DetailCtx::Playlist(view), None)),
            }),
        );
        context_menu::trigger(card, move |pos| Message::OpenPlaylistMenu(view, pos))
    }));
    sections.push(card_grid(cards, columns));

    if !smart.is_empty() {
        sections.push(space::vertical().height(8).into());
        sections.push(heading(format!("SMART PLAYLISTS ({})", smart.len()), theme::t().positive));
        let cards: Vec<Element<'a, Message>> = smart
            .iter()
            .map(|sp| {
                let count = app.smart_counts.get(&sp.id).copied().unwrap_or(0);
                let view = PlaylistView::Smart(sp.id);
                let card = media_card_opts(
                    sp.name.clone(),
                    crate::views::fmt_tracks(count),
                    None,
                    &sp.name,
                    card_w,
                    card_h,
                    accent,
                    Message::OpenPlaylistPage(view),
                    Some(CardMotion {
                        key: motion::key_of(&("smart", sp.id)),
                        play: (count > 0)
                            .then_some(Message::PlayDetail(DetailCtx::Playlist(view), None)),
                    }),
                );
                context_menu::trigger(card, move |pos| Message::OpenPlaylistMenu(view, pos))
            })
            .collect();
        sections.push(card_grid(cards, columns));
    }

    let mode_chip = |label: &'static str, on: bool, msg: Message| {
        button(
            container(text(theme::hud(label)).size(11).font(bold()))
                .width(Length::Fill)
                .align_x(Alignment::Center),
        )
        .width(Length::Fixed(104.0))
        .padding([7, 12])
        .style(theme::chip_style(on))
        .on_press(msg)
    };
    let merge_chip = orbit_tooltip(
        mode_chip(
            "MERGE",
            !app.backup_import_replace,
            Message::SetBackupImportReplace(false),
        ),
        "Merges imported playlists, favorites & smart rules into existing collections without overwriting local IDs."
            .to_owned(),
        theme::t().positive,
        tooltip::Position::Top,
    );
    let replace_chip = orbit_tooltip(
        mode_chip(
            "REPLACE",
            app.backup_import_replace,
            Message::SetBackupImportReplace(true),
        ),
        "Replaces all local playlists, favorites & smart rules with the backup (confirms first)."
            .to_owned(),
        theme::t().warm,
        tooltip::Position::Top,
    );
    let zip_mode_label = orbit_tooltip(
        container(
            text(theme::hud("ZIP IMPORT MODE"))
                .size(theme::t().pick(13.0, 14.0))
                .color(theme::t().pick(theme::t().text_dim, theme::t().text)),
        )
        .width(Length::Fixed(240.0)),
        "Controls whether importing a .zip backup merges with local playlists and favorites or replaces them after confirmation."
            .to_owned(),
        theme::t().positive,
        tooltip::Position::Top,
    );
    let backup_section = orbit_section(
        "PLAYLISTS_&_BACKUP",
        theme::t().positive,
        column![
            row![
                zip_mode_label,
                row![merge_chip, replace_chip]
                    .spacing(8)
                    .align_y(Alignment::Center),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                orbit_tooltip(
                    button(
                        container(text(theme::hud("EXPORT COLLECTIONS (.ZIP)")).size(11).font(bold()))
                            .width(Length::Fill)
                            .align_x(Alignment::Center),
                    )
                    .width(Length::Fixed(240.0))
                    .padding([7, 12])
                    .style(theme::accent_button_style())
                    .on_press(Message::ExportCollectionsZipPick),
                    "Exports all playlists, favorites, smart playlists, and playlist covers into a portable .zip backup."
                        .to_owned(),
                    theme::t().positive,
                    tooltip::Position::Top,
                ),
                orbit_tooltip(
                    button(
                        container(text(theme::hud("IMPORT PLAYLIST / BACKUP")).size(11).font(bold()))
                            .width(Length::Fill)
                            .align_x(Alignment::Center),
                    )
                    .width(Length::Fixed(216.0))
                    .padding([7, 12])
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::ImportBackupFromSettingsPick),
                    "Imports a .zip collections backup (using the selected ZIP Import Mode) or an .m3u / .m3u8 playlist."
                        .to_owned(),
                    theme::t().positive,
                    tooltip::Position::Top,
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(8),
        ]
        .spacing(12)
        .into(),
    );
    sections.push(space::vertical().height(8).into());
    sections.push(backup_section);

    motion::enter(
        "playlists-overview",
        motion::EnterSpec::new(
            300,
            motion::Ease::CubicOut,
            8.0,
            motion::Fade::Cover(theme::t().background),
        ),
        smooth(
            scrollable(
                container(column(sections).spacing(12).width(Length::Fill))
                    .padding(Padding::ZERO.right(14.0)),
            )
            .height(Length::Fill)
            .style(theme::scroll_style),
        ),
    )
}

/// Shown for the one frame in which a page cache is being rebuilt (normally not visible).
pub fn detail_unavailable<'a>() -> Element<'a, Message> {
    container(empty_state("LOADING", "RESOLVING LIBRARY VIEW"))
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().surface)),
            ..Default::default()
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
