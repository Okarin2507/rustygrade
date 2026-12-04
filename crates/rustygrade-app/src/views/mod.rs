mod cover_picker;
mod format;
mod library;
mod lyric_picker;
mod lyrics_batch;
mod mini_player;
mod player_bar;
mod settings;
pub use settings::SETTINGS_SCROLL;
mod shortcuts;
mod smart_modal;
mod tag_editor;
mod titlebar;
mod topbar;
mod widgets;

pub use mini_player::render_mini_player;
pub(crate) use format::{albums as fmt_albums, fmt_audio_rate, tracks as fmt_tracks};
pub(crate) use widgets::{
    SeekStripSpec, orbit_section, orbit_tooltip, orbit_tooltip_verbatim, seek_strip,
};

use iced::widget::{column, container, mouse_area, opaque, space, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::motion::button;
use crate::{App, Message, Tab, context_menu, dialogs, fullscreen, popups, theme, toasts};

pub(crate) use crate::theme::bold;

/// A text button that looks like plain text and lightens on hover (artist links).
pub(crate) fn link_style(color: Color) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, st| button::Style {
        background: None,
        text_color: if matches!(st, button::Status::Hovered) {
            theme::t().text_strong
        } else {
            color
        },
        border: Border::default(),
        ..Default::default()
    }
}

/// A retro flyout: a column of menu entries (label, selected, message) on a raised card.
pub(crate) fn flyout_menu<'a>(
    items: Vec<(&'a str, bool, Message)>,
    width: f32,
) -> Element<'a, Message> {
    let entries: Vec<Element<'a, Message>> = items
        .into_iter()
        .map(|(label, selected, msg)| {
            button(text(theme::hud(label)).size(theme::t().pick(10.0, 13.0)).color(if selected {
                theme::t().pick(theme::t().warm, theme::t().on_menu_selected)
            } else {
                theme::t().text_soft
            }))
            .width(Length::Fill)
            .padding([8, 12])
            .style(move |_t, st| button::Style {
                background: Some(Background::Color(
                    if matches!(st, button::Status::Hovered) {
                        theme::t().pick(theme::t().line_soft, theme::t().hover)
                    } else if selected {
                        theme::t().pick(theme::with_alpha(theme::t().warm, 0.08), theme::t().menu_selected)
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                text_color: theme::t().text,
                border: Border {
                    radius: theme::t().radius.row.into(),
                    ..Border::default()
                },
                ..Default::default()
            })
            .on_press(msg)
            .into()
        })
        .collect();
    crate::motion::enter(
        "flyout",
        crate::motion::MENU_OPEN,
        opaque(
            container(column(entries))
                .padding(4)
                .width(width)
                .style(|_t| container::Style {
                    background: Some(Background::Color(theme::t().raised)),
                    border: theme::surface_border(theme::t().line_strong, theme::t().radius.menu),
                    shadow: iced::Shadow {
                        color: theme::with_alpha(theme::t().shadow, 0.6),
                        offset: iced::Vector::new(0.0, 8.0),
                        blur_radius: 24.0,
                    },
                    ..Default::default()
                }),
        ),
    )
}

pub(crate) fn outline_button_style(
    open: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, st| {
        let hot = open || matches!(st, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hot {
                theme::t().pick(theme::t().line_soft, theme::t().hover)
            } else {
                Color::TRANSPARENT
            })),
            text_color: theme::t().text,
            border: theme::control_border(
                if hot { theme::t().text_mute } else { theme::t().line },
                theme::t().radius.control,
            ),
            ..Default::default()
        }
    }
}

fn view_drop_overlay<'a>(accent: Color) -> Element<'a, Message> {
    let overlay = container(
        container(
            column![
                text(theme::hud("DROP MUSIC TO IMPORT")).size(18).color(accent),
                text("Folders are added & scanned; single tracks are scanned directly.")
                    .size(13)
                    .color(theme::t().text_dim),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(28)
        .style(theme::modal_style),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::with_alpha(theme::t().background, 0.76))),
        ..Default::default()
    });
    opaque(overlay)
}

/// The place of the shown page in the top navigation, left to right (page switches slide by it).
fn nav_order(app: &App, shown: Tab) -> i32 {
    match shown {
        Tab::Library | Tab::NowPlaying => match app.library_mode {
            crate::LibraryMode::Albums => 0,
            crate::LibraryMode::Tracks => 1,
            crate::LibraryMode::Artists => 2,
        },
        Tab::Playlists => 3,
        Tab::Search => 4,
        Tab::Settings => match app.settings_section {
            crate::SettingsSection::General => 5,
            crate::SettingsSection::Equalizer => 6,
        },
    }
}

pub fn render_app(app: &App) -> Element<'_, Message> {
    let accent = theme::t().accent;
    let shown = app.shown_tab();
    let order = nav_order(app, shown);
    // The header only changes between tabs (the library's three views share one).
    let header_order = match shown {
        Tab::Library | Tab::NowPlaying => 0,
        Tab::Settings => 5,
        _ => order,
    };
    let body = match shown {
        Tab::Library | Tab::NowPlaying => library::view_library(app, accent),
        Tab::Playlists => {
            if app.playlist_detail_open {
                crate::pages::playlist_page(app, accent)
            } else {
                crate::pages::playlists_overview(app, accent)
            }
        }
        Tab::Search => crate::pages::search_page(app, accent),
        Tab::Settings => match app.settings_section {
            crate::SettingsSection::General => settings::view_settings(app),
            crate::SettingsSection::Equalizer => crate::peq_ui::eq_page(app),
        },
    };
    let body = crate::motion::page("page", order as u64, order, theme::t().background, body);

    let full_bleed = match shown {
        Tab::Library => {
            (app.library_mode == crate::LibraryMode::Albums && app.album_detail_open)
                || (app.library_mode == crate::LibraryMode::Artists && app.artist_detail_open)
        }
        Tab::Playlists => app.playlist_detail_open,
        _ => false,
    };
    let stripe = iced::widget::row![
        container(space::horizontal())
            .width(Length::FillPortion(1))
            .height(2)
            .style(theme::fill_style(theme::t().warm)),
        container(space::horizontal())
            .width(Length::FillPortion(1))
            .height(2)
            .style(theme::fill_style(theme::t().active)),
        container(space::horizontal())
            .width(Length::FillPortion(1))
            .height(2)
            .style(theme::fill_style(theme::t().positive)),
    ]
    .width(Length::Fill);

    let stripe: Element<'_, Message> = if theme::t().is_material() {
        space::vertical().height(2).into()
    } else {
        stripe.into()
    };
    let content = column![
        stripe,
        if full_bleed || shown == Tab::Search {
            Element::from(
                container(body)
                    .padding(if full_bleed {
                        Padding::ZERO
                    } else {
                        Padding {
                            top: 0.0,
                            right: 16.0,
                            bottom: 0.0,
                            left: 16.0,
                        }
                    })
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
        } else {
            column![
                crate::motion::page(
                    "page-header",
                    header_order as u64,
                    header_order,
                    theme::t().background,
                    container(library::view_header(app)).padding(Padding {
                        top: 16.0,
                        right: 16.0,
                        bottom: 0.0,
                        left: 16.0,
                    }),
                ),
                container(body)
                    .padding(Padding {
                        top: 0.0,
                        right: 16.0,
                        bottom: 14.0,
                        left: 16.0,
                    })
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .spacing(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        },
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let main_col: Element<'_, Message> = container(content)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 12.0,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    let mut workspace_rows: Vec<Element<'_, Message>> = Vec::with_capacity(4);
    if app.settings.show_titlebar {
        workspace_rows.push(titlebar::title_strip());
    }
    workspace_rows.push(topbar::view_topbar(app));
    workspace_rows.push(main_col);
    workspace_rows.push(player_bar::view_transport(app, accent));

    let workspace = container(
        column(workspace_rows)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().background)),
        border: Border {
            color: theme::t().line,
            width: 1.0,
            radius: 0.0.into(),
        },
        text_color: Some(theme::t().text),
        ..Default::default()
    });

    let workspace: Element<'_, Message> = fullscreen::view(app, workspace.into(), theme::t().media_accent);
    let workspace = popups::overlay(app, workspace, accent);
    // Keep resize handles above the main workspace/popups, but beneath modal dialogs and context menus.
    let mut layers: Vec<Element<'_, Message>> = vec![
        workspace,
        titlebar::resize_handles(app.settings.show_titlebar),
    ];
    if app.add_music_menu_open {
        let menu = flyout_menu(
            vec![
                ("SCAN_FOLDER", false, Message::PickFolders),
                ("SCAN_FILES", false, Message::PickFiles),
            ],
            190.0,
        );
        layers.push(opaque(
            mouse_area(space::horizontal().width(Length::Fill).height(Length::Fill))
                .on_press(Message::ToggleAddMusicMenu),
        ));
        layers.push(
            container(menu)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::End)
                .padding(Padding {
                    top: topbar::TOPBAR_HEIGHT
                        + if app.settings.show_titlebar {
                            32.0
                        } else {
                            0.0
                        },
                    right: 142.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .into(),
        );
    }
    if app.show_shortcuts_modal {
        layers.push(shortcuts::view_shortcuts_modal());
    }
    if app.create_playlist_open {
        layers.push(dialogs::create_playlist_modal(app));
    }
    if let Some(draft) = &app.smart_draft {
        layers.push(smart_modal::smart_editor_modal(app.window_size, draft));
    }
    if let Some(draft) = &app.tag_draft {
        match (&app.cover_picker, &app.lyric_picker) {
            (Some(picker), _) => layers.push(cover_picker::cover_picker_modal(app, picker)),
            (None, Some(picker)) => layers.push(lyric_picker::lyric_picker_modal(app, picker)),
            (None, None) => layers.push(tag_editor::tag_editor_modal(app, draft)),
        }
    }
    if let Some(batch) = &app.lyrics_batch
        && !batch.minimized
    {
        layers.push(lyrics_batch::lyrics_batch_modal(app, batch));
    }
    if let Some(d) = &app.confirm {
        layers.push(dialogs::confirm_view(d));
    }
    if app.bg_prompt {
        layers.push(dialogs::background_prompt(app.bg_remember));
    }
    if app.deleting_albums {
        let turn = if app.animations_enabled() {
            (app.anim_phase * 1.4).fract() as f32
        } else {
            0.0
        };
        layers.push(dialogs::deleting_overlay(turn));
    }
    if let Some(menu) = &app.context_menu {
        layers.push(context_menu::view(app, menu));
    }
    if app.hovered_files > 0 {
        layers.push(view_drop_overlay(accent));
    }
    if let Some(t) = toasts::layer(app) {
        layers.push(t);
    }
    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
