use iced::widget::{column, container, row, scrollable, space, stack, text};
use iced::{Alignment, Background, Color, Element, Length, Padding};
use rustygrade_core::CoverPaths;

use super::cards::{GridArea, artist_caption, card_grid, empty_state, media_card};
use crate::motion::button;
use crate::library_view::artist_key;
use crate::smooth_scroll::smooth;
use crate::views::bold;
use crate::{AlbumKey, App, Message, PlaylistView, SearchTab, context_menu, motion, theme};

const SEARCH_CARDS: usize = 120;

fn tab_btn<'a>(label: &'a str, on: bool, msg: Message) -> Element<'a, Message> {
    let label_box = container(
        text(theme::hud(label))
            .size(theme::t().pick(11.0, 12.0))
            .font(bold())
            .color(if on {
                theme::t().pick(theme::t().warm, theme::t().accent)
            } else {
                theme::t().text_mute
            }),
    )
    .padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 8.0,
        left: 0.0,
    });
    let bar = container(space::horizontal())
        .width(Length::Fill)
        .height(2)
        .style(theme::fill_style(if on {
            theme::t().pick(theme::t().warm, theme::t().accent)
        } else {
            Color::TRANSPARENT
        }));
    button(stack![
        label_box,
        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::End),
    ])
    .padding([4, 0])
    .style(|_t, _s| button::Style {
        background: None,
        text_color: theme::t().text,
        ..Default::default()
    })
    .on_press(msg)
    .into()
}

pub fn search_page<'a>(app: &'a App, accent: Color) -> Element<'a, Message> {
    let has_query = !app.search_query.trim().is_empty();
    let tabs = row![
        tab_btn(
            "ALL",
            app.search_tab == SearchTab::All,
            Message::SetSearchTab(SearchTab::All)
        ),
        tab_btn(
            "TRACKS",
            app.search_tab == SearchTab::Tracks,
            Message::SetSearchTab(SearchTab::Tracks)
        ),
        tab_btn(
            "ALBUMS",
            app.search_tab == SearchTab::Albums,
            Message::SetSearchTab(SearchTab::Albums)
        ),
        tab_btn(
            "ARTISTS",
            app.search_tab == SearchTab::Artists,
            Message::SetSearchTab(SearchTab::Artists)
        ),
        tab_btn(
            "PLAYLISTS",
            app.search_tab == SearchTab::Playlists,
            Message::SetSearchTab(SearchTab::Playlists)
        ),
    ]
    .spacing(24);

    let mut sections: Vec<Element<'a, Message>> = Vec::new();
    let heading = |label: String| -> Element<'a, Message> {
        container(
            text(theme::hud(label).into_owned())
                .size(14)
                .font(bold())
                .color(theme::t().text_dim),
        )
            .padding(Padding {
                top: 20.0,
                right: 0.0,
                bottom: 8.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into()
    };

    let want = |t: SearchTab| app.search_tab == SearchTab::All || app.search_tab == t;
    let (columns, card_w, card_h) = app.grid_layout(GridArea::Search);
    let more = |shown: usize, total: usize| -> Option<Element<'a, Message>> {
        (total > shown).then(|| {
            container(
                text(theme::hud(format!("SHOWING {shown} OF {total} // REFINE THE SEARCH")).into_owned())
                    .size(theme::t().pick(10.0, 12.0))
                    .color(theme::t().text_mute),
            )
            .padding([12, 0])
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .into()
        })
    };

    if !has_query {
        sections.push(empty_state("SEARCH_READY", "TYPE TO SEARCH THE LIBRARY"));
    } else {
        if want(SearchTab::Tracks) && !app.search_tracks.is_empty() {
            let total = app.search_tracks.len();
            sections.push(heading(format!("TRACKS ({total})")));
            let cards: Vec<Element<'a, Message>> = app
                .search_tracks
                .iter()
                .take(SEARCH_CARDS)
                .enumerate()
                .filter_map(|(i, &(aidx, tidx))| {
                    let a = app.albums.get(aidx)?;
                    let t = a.tracks.get(tidx)?;
                    let cover = app
                        .covers
                        .get_first(&[t.cover_thumb_path.as_deref(), t.cover_full_path.as_deref()]);
                    let card = media_card(
                        t.title.clone(),
                        theme::caps(&t.artist),
                        cover,
                        &t.title,
                        card_w,
                        card_h,
                        accent,
                        Message::PlaySearchTrack(i),
                    );
                    let t_clone = t.clone();
                    let album_artist = a.artist.clone();
                    let album_year = a.year;
                    Some(context_menu::trigger(card, move |pos| {
                        Message::OpenTrackMenu {
                            track: t_clone.clone(),
                            album_artist: album_artist.clone(),
                            album_year,
                            removable_playlist: None,
                            pos,
                        }
                    }))
                })
                .collect();
            sections.push(card_grid(cards, columns));
            sections.extend(more(SEARCH_CARDS, total));
        }
        if want(SearchTab::Albums) && !app.search_albums.is_empty() {
            let total = app.search_albums.len();
            sections.push(heading(format!("ALBUMS ({total})")));
            let cards: Vec<Element<'a, Message>> = app
                .search_albums
                .iter()
                .take(SEARCH_CARDS)
                .filter_map(|&i| app.albums.get(i))
                .map(|a| {
                    let key = AlbumKey::from_album(a);
                    let k_menu = key.clone();
                    let cover = app
                        .covers
                        .get_first(&[a.cover_thumb_path.as_deref(), a.cover_full_path.as_deref()]);
                    let card = media_card(
                        a.name.clone(),
                        theme::caps(&a.artist),
                        cover,
                        &a.name,
                        card_w,
                        card_h,
                        accent,
                        Message::SelectAlbum(key),
                    );
                    context_menu::trigger(card, move |pos| {
                        Message::OpenAlbumMenu(k_menu.clone(), pos)
                    })
                })
                .collect();
            sections.push(card_grid(cards, columns));
            sections.extend(more(SEARCH_CARDS, total));
        }
        if want(SearchTab::Artists) && !app.search_artists.is_empty() {
            let total = app.search_artists.len();
            sections.push(heading(format!("ARTISTS ({total})")));
            let cards: Vec<Element<'a, Message>> = app
                .search_artists
                .iter()
                .take(SEARCH_CARDS)
                .filter_map(|&i| app.artists.get(i))
                .map(|ar| {
                    let cover = ar
                        .album_indices
                        .iter()
                        .filter_map(|&ai| app.albums.get(ai))
                        .find_map(|a| {
                            app.covers.get_first(&[
                                a.cover_thumb_path.as_deref(),
                                a.cover_full_path.as_deref(),
                            ])
                        });
                    media_card(
                        ar.name.clone(),
                        artist_caption(ar),
                        cover,
                        &ar.name,
                        card_w,
                        card_h,
                        accent,
                        Message::OpenArtist(artist_key(&ar.name)),
                    )
                })
                .collect();
            sections.push(card_grid(cards, columns));
            sections.extend(more(SEARCH_CARDS, total));
        }
        if want(SearchTab::Playlists) && !app.search_playlists.is_empty() {
            sections.push(heading(format!(
                "PLAYLISTS ({})",
                app.search_playlists.len()
            )));
            let cards: Vec<Element<'a, Message>> = app
                .search_playlists
                .iter()
                .map(|(view, name, n)| {
                    let cover = if let PlaylistView::Custom(pid) = *view {
                        app.collections
                            .playlists
                            .iter()
                            .find(|p| p.id == pid)
                            .and_then(|p| {
                                CoverPaths::to_local_path(p.cover_art.as_deref())
                                    .and_then(|full| {
                                        app.covers.get_playlist_cover(&full, false)
                                    })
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
                                    })
                            })
                    } else {
                        None
                    };
                    let card = media_card(
                        name.clone(),
                        crate::views::fmt_tracks(*n),
                        cover,
                        name,
                        card_w,
                        card_h,
                        accent,
                        Message::OpenPlaylistPage(*view),
                    );
                    let target = *view;
                    context_menu::trigger(card, move |pos| Message::OpenPlaylistMenu(target, pos))
                })
                .collect();
            sections.push(card_grid(cards, columns));
        }
        if sections.is_empty() {
            sections.push(empty_state("NO DATA FOUND", "NOTHING MATCHES THE SEARCH"));
        }
    }

    let query_info = if has_query {
        format!(
            "{}{}",
            theme::t().pick("QUERY // ", "Query · "),
            app.search_query.trim()
        )
    } else {
        theme::hud("SEARCH_DATABASE").into_owned()
    };
    let header_strip = container(
        row![
            tabs,
            space::horizontal(),
            text(query_info).size(theme::t().pick(10.0, 12.0)).color(theme::t().text_mute),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([12, 24])
    .width(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().surface)),
        ..Default::default()
    });

    let search_in = |bg: Color| {
        motion::EnterSpec::new(300, motion::Ease::CubicOut, 8.0, motion::Fade::Cover(bg))
    };
    column![
        motion::enter("search", search_in(theme::t().surface), header_strip),
        container(space::horizontal())
            .width(Length::Fill)
            .height(1)
            .style(theme::fill_style(theme::t().line)),
        motion::enter(
            "search",
            search_in(theme::t().background),
            smooth(
                scrollable(
                    container(column(sections).width(Length::Fill)).padding(Padding {
                        top: 8.0,
                        right: 24.0,
                        bottom: 24.0,
                        left: 24.0,
                    }),
                )
                .height(Length::Fill)
                .style(theme::scroll_style),
            ),
        ),
    ]
    .spacing(0)
    .height(Length::Fill)
    .into()
}
