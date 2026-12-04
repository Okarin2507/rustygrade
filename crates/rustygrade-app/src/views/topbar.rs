use std::time::Duration;

use iced::widget::text::Wrapping;
use iced::widget::{
    column, container, mouse_area, responsive, row, space, stack, text, text_input, tooltip,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, mouse};

use super::widgets::orbit_tooltip;
use super::{bold, outline_button_style};
use crate::motion::button;
use crate::{App, LibraryMode, Message, Tab, icons, motion, theme};

/// Height of the top bar (the add-music menu opens right under it).
pub(super) const TOPBAR_HEIGHT: f32 = 60.0;

/// How much the bar gives up on a narrow window so the tabs and controls keep their size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Full,
    /// Add music and Settings show only their icons.
    IconButtons,
    /// The Lonetrail badge also shows only its logo.
    Narrow,
}

impl Fit {
    fn of(width: f32) -> Self {
        // Lonetrail's upper-case labels and badge take more room than Material's.
        let (icons, narrow) = theme::t().pick((1180.0, 1040.0), (1060.0, 0.0));
        if width < narrow {
            Fit::Narrow
        } else if width < icons {
            Fit::IconButtons
        } else {
            Fit::Full
        }
    }
}

fn terminal_badge<'a>(app: &'a App, fit: Fit) -> Element<'a, Message> {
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

    let logo_badge = container(icons::icon("terminal", 15.0, theme::t().warm))
        .padding(5)
        .style(|_t| container::Style {
            border: Border {
                color: theme::t().warm,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });

    let brand_text: Element<'a, Message> = if fit == Fit::Narrow {
        space::horizontal().width(0).into()
    } else {
        column![
            text(theme::hud("[PROJECT_LT] RL09"))
                .size(13)
                .font(bold())
                .color(theme::t().text_strong)
                .wrapping(Wrapping::None),
            text(theme::hud("TERMINAL"))
                .size(9)
                .color(theme::t().positive)
                .wrapping(Wrapping::None),
        ]
        .spacing(1)
        .into()
    };
    let brand_row = container(
        row![logo_badge, brand_text]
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
                .width(Length::Fixed(if fit == Fit::Narrow { 52.0 } else { 204.0 }))
                .height(Length::Fixed(42.0))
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
                icons::icon("music", 24.0, theme::t().accent),
                text("Rustygrade")
                    .size(19)
                    .font(bold())
                    .color(theme::t().text_strong),
                motion::pulse_dot(
                    if playing { theme::t().accent } else { Color::TRANSPARENT },
                    6.0,
                    playing,
                ),
            ]
            .spacing(10)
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
        // The active pill is the sliding indicator behind the tabs (see `view_topbar`).
        return button(text(theme::hud(label)).size(15).font(bold()))
            .padding([11, 22])
            .style(move |_t, status| {
                let t = theme::t();
                let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(if active {
                        Color::TRANSPARENT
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
                .width(5)
                .height(5)
                .style(theme::fill_style(if active {
                    theme::t().positive
                } else {
                    Color::TRANSPARENT
                })),
            text(label).size(15).font(bold()),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .height(Length::Fill)
    .align_y(Alignment::Center)
    .padding([0, 16]);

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

/// A top-bar button: its icon and, when there is room, its label (else the label is its tooltip).
fn bar_button<'a>(
    icon: &'static str,
    icon_color: Color,
    label: &'static str,
    fit: Fit,
) -> (Element<'a, Message>, bool) {
    if fit >= Fit::IconButtons {
        return (
            container(icons::icon(icon, 18.0, icon_color))
                .width(18)
                .height(Length::Fixed(20.0))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .into(),
            true,
        );
    }
    (
        row![
            icons::icon(icon, 18.0, icon_color),
            text(theme::hud(label)).size(14).font(bold()),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
        false,
    )
}

/// Adds the label as a tooltip to a button that shows only its icon.
fn with_tip<'a>(
    btn: Element<'a, Message>,
    label: &'static str,
    icon_only: bool,
) -> Element<'a, Message> {
    if icon_only {
        orbit_tooltip(
            btn,
            label.to_owned(),
            theme::t().positive,
            tooltip::Position::Bottom,
        )
    } else {
        btn
    }
}

/// The search field, `width` px wide.
fn search_box(app: &App, width: f32) -> Element<'_, Message> {
    let shown = app.shown_tab();
    let search_active = shown == Tab::Search || !app.search_query.trim().is_empty();
    let mut search_row = row![
        icons::icon(
            "search",
            18.0,
            if search_active {
                theme::t().positive
            } else {
                theme::t().text_dim
            },
        ),
        text_input(&theme::hud("SEARCH..."), &app.search_query)
            .id(app.search_input_id.clone())
            .on_input(Message::SearchChanged)
            .size(15)
            .padding([6, 2])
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
    .spacing(8)
    .align_y(Alignment::Center);

    if !app.search_query.is_empty() {
        search_row = search_row.push(
            button(icons::icon("x", 15.0, theme::t().text_dim))
                .padding(3)
                .style(theme::bare_button_style())
                .on_press(Message::ClearSearch),
        );
    }

    container(search_row)
        .padding([0, 12])
        .width(width)
        .height(Length::Fixed(42.0))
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
        })
        .into()
}

pub(super) fn view_topbar(app: &App) -> Element<'_, Message> {
    let fit = Fit::of(app.window_size.width);
    let shown = app.shown_tab();
    let albums_on = shown == Tab::Library && app.library_mode == LibraryMode::Albums;
    let tracks_on = shown == Tab::Library && app.library_mode == LibraryMode::Tracks;
    let artists_on = shown == Tab::Library && app.library_mode == LibraryMode::Artists;
    let playlist_on = shown == Tab::Playlists;

    let active_tab = [albums_on, tracks_on, artists_on, playlist_on]
        .iter()
        .position(|on| *on);
    let marker = if theme::t().is_material() {
        motion::Marker::Pill {
            color: theme::t().active_container,
            radius: theme::t().radius.control,
        }
    } else {
        motion::Marker::Bar {
            color: theme::t().positive,
            height: 2.0,
            inset: 12.0,
        }
    };
    let tabs = row![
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
    let left_nav = row![
        terminal_badge(app, fit),
        space::horizontal().width(10),
        motion::tab_indicator(active_tab, marker, tabs),
    ]
    .height(Length::Fill)
    .align_y(Alignment::Center);

    let (add_body, add_icon_only) = bar_button(
        "folderplus",
        if app.add_music_menu_open {
            theme::t().warm
        } else {
            theme::t().text_dim
        },
        "ADD MUSIC",
        fit,
    );
    let add_music_btn = with_tip(
        button(add_body)
            .padding(if add_icon_only { [11, 12] } else { [11, 16] })
            .style(outline_button_style(app.add_music_menu_open))
            .on_press(Message::ToggleAddMusicMenu)
            .into(),
        "ADD MUSIC",
        add_icon_only,
    );

    let settings_on = shown == Tab::Settings;
    let (settings_body, settings_icon_only) = bar_button(
        "settings",
        if settings_on {
            theme::t().on_active_container
        } else {
            theme::t().text_dim
        },
        "SETTINGS",
        fit,
    );
    let settings_btn = button(settings_body)
        .padding(if settings_icon_only {
            [11, 12]
        } else {
            [11, 16]
        })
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
    let settings_btn = with_tip(settings_btn.into(), "SETTINGS", settings_icon_only);

    let right_controls = row![add_music_btn, settings_btn]
        .spacing(10)
        .align_y(Alignment::Center);

    // The width the tabs and buttons leave: a drag handle (without the title bar), then the search
    // field at the right end, as wide as it can be up to its maximum.
    let drag = !app.settings.show_titlebar;
    let middle = responsive(move |size| {
        const GAP: f32 = 24.0;
        let field = (size.width - GAP).clamp(0.0, 300.0);
        let spacer = space::horizontal().width(Length::Fill).height(Length::Fill);
        let spacer: Element<'_, Message> = if drag {
            mouse_area(spacer)
                .interaction(mouse::Interaction::Grab)
                .on_press(Message::DragMainWindow)
                .into()
        } else {
            spacer.into()
        };
        row![spacer, search_box(app, field)]
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .into()
    })
    .width(Length::Fill)
    .height(Length::Fill);

    container(
        row![left_nav, middle, right_controls]
            .spacing(10)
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
    .height(TOPBAR_HEIGHT)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().pick(theme::t().surface, theme::t().background))),
        border: theme::surface_border(theme::t().line, 0.0),
        ..Default::default()
    })
    .into()
}
