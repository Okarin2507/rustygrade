use iced::widget::{column, container, mouse_area, row, scrollable, space, stack, text, tooltip};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use super::widgets::{orbit_tooltip, title_block};
use super::{bold, flyout_menu, outline_button_style};
use crate::motion::button;
use crate::library_view::{SortField, SortOrder};
use crate::smooth_scroll::smooth_tracked;
use crate::{AlbumKey, App, LibraryMode, Message, Tab, context_menu, icons, motion, pages, theme};

/// The page header's row (action buttons, title) and its buttons' label size and padding.
const HEADER_HEIGHT: f32 = 40.0;
const BTN_TEXT: f32 = 13.0;
const BTN_PAD: [u16; 2] = [10, 18];

pub(super) fn view_header(app: &App) -> Element<'_, Message> {
    let tab = app.shown_tab();
    match tab {
        Tab::Library | Tab::NowPlaying => {
            let has_tracks = !app.library_tracks.is_empty();
            let asc = app.library_sort.order() == SortOrder::Asc;
            let order_icon = if asc { "arrowup" } else { "arrowdown" };
            let order_tip = if asc {
                "ORDER: ASCENDING — CLICK FOR DESCENDING"
            } else {
                "ORDER: DESCENDING — CLICK FOR ASCENDING"
            };

            let play_all = button(
                row![
                    icons::icon(
                        "play",
                        15.0,
                        if has_tracks {
                            theme::t().on_primary
                        } else {
                            theme::t().text_mute
                        },
                    ),
                    text(theme::hud("PLAY ALL"))
                        .size(BTN_TEXT)
                        .font(bold())
                        .color(if has_tracks {
                            theme::t().on_primary
                        } else {
                            theme::t().text_mute
                        }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(BTN_PAD)
            .style(move |_t, st| {
                let hot = has_tracks && matches!(st, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(if !has_tracks {
                        theme::t().line_soft
                    } else if hot {
                        theme::t().primary_hover
                    } else {
                        theme::t().primary
                    })),
                    text_color: if has_tracks {
                        theme::t().on_primary
                    } else {
                        theme::t().text_mute
                    },
                    border: Border {
                        radius: theme::t().radius.control.into(),
                        ..Border::default()
                    },
                    ..Default::default()
                }
            })
            .on_press_maybe(has_tracks.then_some(Message::PlayAllLibrary));

            let shuffle_btn = button(
                row![
                    icons::icon(
                        "shuffle",
                        16.0,
                        if has_tracks {
                            theme::t().positive
                        } else {
                            theme::t().text_mute
                        },
                    ),
                    text(theme::hud("SHUFFLE"))
                        .size(BTN_TEXT)
                        .font(bold())
                        .color(if has_tracks {
                            theme::t().text
                        } else {
                            theme::t().text_mute
                        }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(BTN_PAD)
            .style(outline_button_style(false))
            .on_press_maybe(has_tracks.then_some(Message::ShufflePlayLibrary));

            let sort_btn = button(
                row![
                    icons::icon("filter", 16.0, theme::t().text_dim),
                    text(theme::hud(format!(
                        "SORT: {}",
                        app.library_sort.field().label()
                    )))
                    .size(BTN_TEXT)
                    .color(theme::t().text),
                    icons::icon("chevrondown", 14.0, theme::t().text_dim),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(BTN_PAD)
            .style(outline_button_style(app.sort_menu_open))
            .on_press(Message::ToggleSortMenu);

            let order_btn = orbit_tooltip(
                button(
                    row![
                        icons::icon(order_icon, 16.0, theme::t().positive),
                        text(theme::hud(app.library_sort.order().label()))
                            .size(BTN_TEXT)
                            .font(bold())
                            .color(theme::t().text),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(BTN_PAD)
                .style(outline_button_style(false))
                .on_press(Message::ToggleSortOrder),
                order_tip.to_owned(),
                theme::t().positive,
                tooltip::Position::Bottom,
            );

            row![
                play_all,
                shuffle_btn,
                space::horizontal(),
                sort_btn,
                order_btn
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .height(HEADER_HEIGHT)
            .into()
        }
        Tab::Playlists => {
            let custom_n = app.collections.playlists.len();
            let smart_n = app.collections.smart.as_deref().map_or(0, |s| s.len());
            let new_btn = button(
                row![
                    icons::icon("plus", 16.0, theme::t().warm),
                    text(theme::hud("NEW PLAYLIST")).size(BTN_TEXT).font(bold()),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(BTN_PAD)
            .style(outline_button_style(false))
            .on_press(Message::ToggleCreatePlaylist(true));

            let smart_btn = button(
                row![
                    icons::icon("plus", 16.0, theme::t().positive),
                    text(theme::hud("NEW SMART PLAYLIST"))
                        .size(BTN_TEXT)
                        .font(bold()),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(BTN_PAD)
            .style(outline_button_style(false))
            .on_press(Message::NewSmartPlaylist);

            let import_btn = button(
                row![
                    icons::icon("download", 16.0, theme::t().text_dim),
                    text(theme::hud("IMPORT PLAYLIST"))
                        .size(BTN_TEXT)
                        .font(bold()),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(BTN_PAD)
            .style(outline_button_style(false))
            .on_press(Message::ImportPlaylistPick);

            let remote_import_btn = orbit_tooltip(
                button(
                    row![
                        icons::icon("music", 16.0, theme::t().active),
                        text(theme::hud("SPOTIFY / YT MUSIC"))
                            .size(BTN_TEXT)
                            .font(bold()),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(BTN_PAD)
                .style(outline_button_style(false))
                .on_press(Message::OpenRemotePlaylistImport),
                "Import a public Spotify or YouTube Music playlist and match tracks against your local library."
                    .to_owned(),
                theme::t().positive,
                tooltip::Position::Bottom,
            );

            row![
                new_btn,
                smart_btn,
                import_btn,
                remote_import_btn,
                space::horizontal(),
                text(theme::hud(format!("{custom_n} CUSTOM · {smart_n} SMART")))
                    .size(12)
                    .color(theme::t().text_mute),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .height(HEADER_HEIGHT)
            .into()
        }
        Tab::Search => row![title_block("SEARCH")]
            .align_y(Alignment::Center)
            .height(HEADER_HEIGHT)
            .into(),
        Tab::Settings => {
            let section = |label: &'static str, icon: &'static str, s: crate::SettingsSection| {
                let on = app.settings_section == s;
                button(
                    row![
                        icons::icon(
                            icon,
                            15.0,
                            if on { theme::t().on_active_container } else { theme::t().text_dim },
                        ),
                        text(theme::hud(label)).size(BTN_TEXT).font(bold()),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(BTN_PAD)
                .style(theme::chip_style(on))
                .on_press(Message::SetSettingsSection(s))
            };
            row![
                title_block("SYSTEM_SETTINGS"),
                space::horizontal(),
                section("GENERAL", "settings", crate::SettingsSection::General),
                section("EQUALIZER", "sliders", crate::SettingsSection::Equalizer),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .height(HEADER_HEIGHT)
            .into()
        }
    }
}

pub(super) fn view_library(app: &App, accent: Color) -> Element<'_, Message> {
    let on_browse = !(app.library_mode == LibraryMode::Albums && app.album_detail_open
        || app.library_mode == LibraryMode::Artists && app.artist_detail_open);
    let mut layers = stack![view_library_page(app, accent)]
        .width(Length::Fill)
        .height(Length::Fill);
    if app.sort_menu_open && on_browse {
        let active_field = app.library_sort.field();
        let items = SortField::ALL
            .iter()
            .map(|&f| (f.label(), f == active_field, Message::SelectSortField(f)))
            .collect();
        layers = layers
            .push(iced::widget::opaque(
                mouse_area(space::horizontal().width(Length::Fill).height(Length::Fill))
                    .on_press(Message::ToggleSortMenu),
            ))
            .push(
                container(flyout_menu(items, 188.0))
                    .width(Length::Fill)
                    .align_x(Alignment::End)
                    .padding(Padding::ZERO.right(100.0)),
            );
    }
    layers.into()
}

fn view_library_page(app: &App, accent: Color) -> Element<'_, Message> {
    match app.library_mode {
        LibraryMode::Albums => {
            if app.album_detail_open {
                if let Some(page) = pages::album_detail(app, accent) {
                    return page;
                }
                if app.library_view_swap {
                    return pages::detail_unavailable();
                }
            }
            albums_grid(app, accent)
        }
        LibraryMode::Tracks => tracks_list(app, accent),
        LibraryMode::Artists => {
            if app.artist_detail_open {
                if let Some(page) = pages::artist_detail(app, accent) {
                    return page;
                }
                if app.library_view_swap {
                    return pages::detail_unavailable();
                }
            }
            pages::artists_grid(app)
        }
    }
}

fn empty_hint(app: &App) -> &'static str {
    if app.graphics_report.effective_display.starts_with("Wayland") {
        "USE ADD MUSIC TO SCAN A FOLDER"
    } else {
        "USE ADD MUSIC OR DROP FOLDERS AND FILES ANYWHERE IN THE WINDOW"
    }
}

fn tracks_list(app: &App, accent: Color) -> Element<'_, Message> {
    let total = app.library_tracks.len();
    if total == 0 {
        return pages::empty_library_box(empty_hint(app));
    }

    const ROW_STRIDE: f32 = pages::TRACK_ROW_STRIDE;
    let viewport_h = (app.window_size.height - 220.0).max(200.0);
    let range = pages::visible_row_range(app.lib_scroll_y, viewport_h, ROW_STRIDE, total, 6);

    let head_cols = container(
        row![
            space::horizontal().width(2),
            container(text("#").size(12).color(theme::t().text_mute))
                .width(48)
                .align_x(Alignment::Center),
            space::horizontal().width(42),
            text(theme::hud("TRACK"))
                .size(12)
                .color(theme::t().text_mute)
                .width(Length::Fill),
            space::horizontal().width(58),
            container(
                text(theme::hud("DURATION"))
                    .size(12)
                    .color(theme::t().text_mute)
            )
            .width(76)
            .align_x(Alignment::Center),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 6.0,
        right: 14.0,
        bottom: 6.0,
        left: 0.0,
    })
    .style(|_t| container::Style {
        border: theme::surface_border(theme::t().line, 0.0),
        ..Default::default()
    });

    let mut row_elements: Vec<Element<'_, Message>> = Vec::with_capacity(range.len());
    for pos in range.clone() {
        let Some(&(aidx, tidx)) = app.library_tracks.get(pos) else {
            continue;
        };
        let Some(album) = app.albums.get(aidx as usize) else {
            continue;
        };
        let Some(track) = album.tracks.get(tidx as usize) else {
            continue;
        };
        row_elements.push(pages::track_row(
            app,
            track,
            pos + 1,
            Some(&album.artist),
            album.year,
            true,
            None,
            Message::PlayLibraryTrack(pos),
            accent,
        ));
    }

    let mut list_col = column![];
    if range.start > 0 {
        list_col = list_col.push(space::vertical().height(range.start as f32 * ROW_STRIDE));
    }
    list_col = list_col.push(column(row_elements).spacing(crate::reorder::SPACING));
    if range.end < total {
        list_col = list_col.push(
            space::vertical()
                .height(((total - range.end) as f32 * ROW_STRIDE - 2.0).max(0.0)),
        );
    }

    let list_scroll = motion::enter(
        "library",
        motion::EnterSpec::new(
            300,
            motion::Ease::CubicOut,
            8.0,
            motion::Fade::Cover(theme::t().background),
        ),
        smooth_tracked(
            scrollable(container(list_col).padding(Padding::ZERO.right(14.0)))
                .style(theme::scroll_style)
                .id(app.lib_scroll_id.clone())
                .height(Length::Fill),
            crate::pages::LIB_SCROLL_STEP,
            Message::LibScrolled,
        ),
    );

    column![head_cols, list_scroll]
        .spacing(6)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn albums_grid(app: &App, accent: Color) -> Element<'_, Message> {
    let total = app.library_albums.len();
    if total == 0 {
        return pages::empty_library_box(empty_hint(app));
    }
    let (columns, card_w, card_h) = app.grid_layout(pages::GridArea::Library);
    pages::virtual_card_grid(
        app.lib_scroll_id.clone(),
        app.lib_scroll_y,
        app.window_size.height,
        columns,
        card_h,
        total,
        |pos| {
            let idx = *app.library_albums.get(pos)?;
            let a = app.albums.get(idx)?;
            let key = AlbumKey::from_album(a);
            let cover = app
                .covers
                .get_first(&[a.cover_thumb_path.as_deref(), a.cover_full_path.as_deref()]);
            let card = pages::media_card_opts(
                a.name.clone(),
                theme::caps(&a.artist),
                cover,
                &a.name,
                card_w,
                card_h,
                accent,
                Message::SelectAlbum(key.clone()),
                Some(pages::CardMotion {
                    key: motion::key_of(&key),
                    play: Some(Message::PlayAlbum(key)),
                }),
            );
            // Built only when the menu opens, not for every card on every rebuild.
            Some(context_menu::trigger(card, move |pos| {
                Message::OpenAlbumMenu(AlbumKey::from_album(a), pos)
            }))
        },
    )
}
