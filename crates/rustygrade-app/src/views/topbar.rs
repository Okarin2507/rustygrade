use std::time::Duration;

use iced::widget::text::Wrapping;
use iced::widget::{
    column, container, mouse_area, row, space, stack, text, text_input, tooltip,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, mouse};

use super::widgets::orbit_tooltip;
use super::{bold, outline_button_style};
use crate::motion::button;
use crate::{App, LibraryMode, Message, Tab, icons, motion, theme};

fn terminal_badge<'a>(app: &'a App) -> Element<'a, Message> {
    let dot_active = app.is_playing
        && app.animations_enabled()
        && app.window_visible
        && !app.main_window_minimized
        && app.main_window_focused
        && !app.watchdog.is_suspended()
        && app.active_tab != Tab::NowPlaying;

    if theme::t().is_material() {
        return material_brand(dot_active);
    }

    let logo_badge = container(icons::icon("terminal", 12.0, theme::t().warm))
        .padding(4)
        .style(|_t| container::Style {
            border: Border {
                color: theme::t().warm,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });

    let brand_row = container(
        row![
            logo_badge,
            column![
                text(theme::hud("[PROJECT_LT] RL09"))
                    .size(11)
                    .font(bold())
                    .color(theme::t().text_strong)
                    .wrapping(Wrapping::None),
                text(theme::hud("TERMINAL"))
                    .size(8)
                    .color(theme::t().positive)
                    .wrapping(Wrapping::None),
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_y(Alignment::Center)
    .padding([0, 8]);

    let brand_content = stack![
        brand_row,
        container(motion::pulse_dot(theme::t().warm, 6.0, dot_active))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::Start)
            .padding(Padding {
                top: 4.0,
                right: 5.0,
                bottom: 0.0,
                left: 0.0,
            }),
        container(motion::hover_bar(theme::t().warm, 2.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::End),
    ];

    orbit_tooltip(
        motion::hover_scope(
            Duration::from_millis(500),
            button(brand_content)
                .padding(0)
                .width(Length::Fixed(184.0))
                .height(Length::Fixed(34.0))
                .style(|_t, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            theme::t().raised
                        } else {
                            theme::t().card
                        },
                    )),
                    text_color: theme::t().text,
                    border: Border {
                        color: theme::t().line,
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                })
                .on_press(Message::ToggleShortcutsModal),
        ),
        "SYSTEM_MANUAL (?)".to_owned(),
        theme::t().warm,
        tooltip::Position::Bottom,
    )
}

/// Material's app title: the play mark and the app name. Opens the same manual as the badge.
fn material_brand<'a>(playing: bool) -> Element<'a, Message> {
    orbit_tooltip(
        button(
            row![
                icons::icon("music", 20.0, theme::t().accent),
                text("Rustygrade").size(16).font(bold()).color(theme::t().text_strong),
                motion::pulse_dot(
                    if playing { theme::t().accent } else { Color::TRANSPARENT },
                    6.0,
                    playing,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .style(theme::bare_button_style())
        .on_press(Message::ToggleShortcutsModal),
        "Keyboard shortcuts (?)".to_owned(),
        theme::t().accent,
        tooltip::Position::Bottom,
    )
}

fn nav_tab<'a>(label: &'static str, active: bool, msg: Message) -> Element<'a, Message> {
    if theme::t().is_material() {
        return button(text(theme::hud(label)).size(13).font(bold()))
            .padding([8, 16])
            .style(move |_t, status| {
                let t = theme::t();
                let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(if active {
                        t.active_container
                    } else if hot {
                        theme::with_alpha(t.state_layer, 0.08)
                    } else {
                        Color::TRANSPARENT
                    })),
                    text_color: if active {
                        t.on_active_container
                    } else {
                        t.text_dim
                    },
                    border: Border {
                        radius: t.radius.control.into(),
                        ..Border::default()
                    },
                    ..Default::default()
                }
            })
            .on_press(msg)
            .into();
    }
    let body = container(
        row![
            container(space::horizontal())
                .width(4)
                .height(4)
                .style(theme::fill_style(if active {
                    theme::t().positive
                } else {
                    Color::TRANSPARENT
                })),
            text(label).size(13).font(bold()),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .height(Length::Fill)
    .align_y(Alignment::Center)
    .padding([0, 14]);

    button(body)
        .padding(0)
        .height(Length::Fill)
        .style(move |_t, status| {
            let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: None,
                text_color: if active {
                    theme::t().text_strong
                } else if hot {
                    theme::t().text
                } else {
                    theme::t().text_dim
                },
                border: Border::default(),
                ..Default::default()
            }
        })
        .on_press(msg)
        .into()
}

pub(super) fn view_topbar(app: &App) -> Element<'_, Message> {
    let shown = app.shown_tab();
    let albums_on = shown == Tab::Library && app.library_mode == LibraryMode::Albums;
    let tracks_on = shown == Tab::Library && app.library_mode == LibraryMode::Tracks;
    let artists_on = shown == Tab::Library && app.library_mode == LibraryMode::Artists;
    let playlist_on = shown == Tab::Playlists;

    let left_nav = row![
        terminal_badge(app),
        space::horizontal().width(6),
        nav_tab(
            "ALBUMS",
            albums_on,
            Message::OpenLibraryMode(LibraryMode::Albums),
        ),
        nav_tab(
            "TRACKS",
            tracks_on,
            Message::OpenLibraryMode(LibraryMode::Tracks),
        ),
        nav_tab(
            "ARTISTS",
            artists_on,
            Message::OpenLibraryMode(LibraryMode::Artists),
        ),
        nav_tab("PLAYLISTS", playlist_on, Message::OpenPlaylistsOverview),
    ]
    .spacing(4)
    .height(Length::Fill)
    .align_y(Alignment::Center);

    let search_active = shown == Tab::Search || !app.search_query.trim().is_empty();
    let mut search_row = row![
        icons::icon(
            "search",
            15.0,
            if search_active {
                theme::t().positive
            } else {
                theme::t().text_dim
            },
        ),
        text_input(&theme::hud("SEARCH..."), &app.search_query)
            .id(app.search_input_id.clone())
            .on_input(Message::SearchChanged)
            .size(13)
            .padding([5, 2])
            .width(Length::Fill)
            .style(|_t, _s| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: theme::t().text_dim,
                placeholder: theme::t().text_mute,
                value: theme::t().text,
                selection: theme::with_alpha(theme::t().positive, 0.3),
            }),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if !app.search_query.is_empty() {
        search_row = search_row.push(
            button(icons::icon("x", 13.0, theme::t().text_dim))
                .padding(2)
                .style(theme::bare_button_style())
                .on_press(Message::ClearSearch),
        );
    }

    let search_box = container(search_row)
        .padding([0, 10])
        .width(Length::Fixed(220.0))
        .height(Length::Fixed(34.0))
        .align_y(Alignment::Center)
        .style(move |_t| container::Style {
            background: Some(Background::Color(theme::t().field)),
            border: theme::control_border(
                if search_active {
                    theme::t().positive
                } else {
                    theme::t().pick(theme::t().line, Color::TRANSPARENT)
                },
                theme::t().radius.control,
            ),
            ..Default::default()
        });

    let add_music_btn = button(
        row![
            icons::icon(
                "folderplus",
                15.0,
                if app.add_music_menu_open {
                    theme::t().warm
                } else {
                    theme::t().text_dim
                },
            ),
            text(theme::hud("ADD MUSIC")).size(12).font(bold()),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([8, 12])
    .style(outline_button_style(app.add_music_menu_open))
    .on_press(Message::ToggleAddMusicMenu);

    let settings_on = shown == Tab::Settings;
    let settings_btn = button(
        row![
            icons::icon(
                "settings",
                15.0,
                if settings_on {
                    theme::t().on_active_container
                } else {
                    theme::t().text_dim
                },
            ),
            text(theme::hud("SETTINGS")).size(12).font(bold()),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([8, 12])
    .style(move |_t, status| {
        let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if settings_on {
                theme::t().active_container
            } else if hot {
                theme::t().raised
            } else {
                Color::TRANSPARENT
            })),
            text_color: if settings_on {
                theme::t().on_active_container
            } else if hot {
                theme::t().text
            } else {
                theme::t().text_dim
            },
            border: theme::control_border(
                if settings_on {
                    theme::t().active_border
                } else if hot {
                    theme::t().line_strong
                } else {
                    theme::t().line
                },
                theme::t().radius.control,
            ),
            ..Default::default()
        }
    })
    .on_press(Message::SelectTab(Tab::Settings));

    let right_controls = row![search_box, add_music_btn, settings_btn]
        .spacing(8)
        .align_y(Alignment::Center);

    let middle: Element<'_, Message> = if app.settings.show_titlebar {
        space::horizontal().into()
    } else {
        mouse_area(space::horizontal().width(Length::Fill).height(Length::Fill))
            .interaction(mouse::Interaction::Grab)
            .on_press(Message::DragMainWindow)
            .into()
    };

    container(
        row![left_nav, middle, right_controls]
            .padding(Padding {
                top: 0.0,
                right: 16.0,
                bottom: 0.0,
                left: 12.0,
            })
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(52)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().pick(theme::t().surface, theme::t().background))),
        border: theme::surface_border(theme::t().line, 0.0),
        ..Default::default()
    })
    .into()
}
