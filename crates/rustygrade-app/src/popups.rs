//! The popups of the player bar, like the original's: QUEUE SYSTEM (current process, next sequence),
//! quick add to playlist, and the sound popup (output, equalizer, ReplayGain, crossfade). They sit
//! above the bar at its right edge.

use iced::widget::{
    column, container, mouse_area, opaque, row, scrollable, space, stack, text, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Vector,
};

use crate::motion::button;
use crate::app::ReplayGainChoice;
use crate::covers_ui::render_cover;
use crate::pages::{fit, fit_owned};
use crate::smooth_scroll::smooth;
use crate::theme;
use crate::views::{bold, orbit_tooltip, orbit_tooltip_verbatim};
use crate::{App, Message};

const WIDTH: f32 = 320.0;
/// The sound popup's one width.
const SOUND_WIDTH: f32 = 380.0;
/// Upcoming queue rows built at most (popup and full screen): large playlists can hold many tracks.
pub const QUEUE_ROWS: usize = 50;

fn frame_style(_t: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(theme::t().surface)),
        border: theme::surface_border(theme::t().line, theme::t().radius.panel),
        shadow: Shadow {
            color: theme::with_alpha(theme::t().shadow, 0.6),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        ..Default::default()
    }
}

fn small_label<'a>(label: &'a str, color: Color) -> Element<'a, Message> {
    text(theme::hud(label))
        .size(theme::t().pick(10.0, 12.0))
        .font(bold())
        .color(color)
        .into()
}

/// Adds whichever popup is open over the window. A click outside closes it.
pub fn overlay<'a>(
    app: &'a App,
    base: Element<'a, Message>,
    accent: Color,
) -> Element<'a, Message> {
    if !(app.queue_open || app.audio_open || app.playlist_add_open) {
        return stack![base].width(Length::Fill).height(Length::Fill).into();
    }
    let (popup, close, right): (Element<'a, Message>, Message, f32) = if app.queue_open {
        // QueuePopup[IsVisible=True]: rises 16 px and fades in over 200 ms (cubic-out). What lies under
        // it varies, so the fade is of its content over its own background.
        (
            crate::motion::enter(
                "queue",
                crate::motion::EnterSpec::new(
                    200,
                    crate::motion::Ease::CubicOut,
                    16.0,
                    crate::motion::Fade::Cover(theme::t().surface),
                ),
                queue_popup(app, accent),
            ),
            Message::ToggleQueuePanel,
            32.0,
        )
    } else if app.playlist_add_open {
        (
            crate::motion::enter(
                "playlist-add",
                crate::motion::EnterSpec::new(
                    200,
                    crate::motion::Ease::CubicOut,
                    16.0,
                    crate::motion::Fade::Cover(theme::t().surface),
                ),
                playlist_add_popup(app, accent),
            ),
            Message::TogglePlaylistAddPanel,
            112.0,
        )
    } else {
        (audio_popup(app, accent), Message::ToggleAudioPanel, 16.0)
    };
    let dismiss = opaque(
        mouse_area(space::horizontal().width(Length::Fill).height(Length::Fill)).on_press(close),
    );
    // Above the player bar at the right (the queue as the original's: 32 px in, 112 px up)
    let placed = container(opaque(popup))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::End)
        .padding(Padding {
            top: 48.0,
            right,
            bottom: 112.0,
            left: 16.0,
        });
    stack![base, dismiss, placed]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The square HUD status dot of a popup title; Material has none.
fn status_dot<'a>(color: Color) -> Option<Element<'a, Message>> {
    (!theme::t().is_material()).then(|| {
        container(space::horizontal())
            .width(8)
            .height(8)
            .style(theme::fill_style(color))
            .into()
    })
}

fn playlist_add_popup<'a>(app: &'a App, accent: Color) -> Element<'a, Message> {
    let track = app.current_track.as_ref();
    let head = row(status_dot(theme::t().positive))
        .push(
            text(theme::hud("ADD TO PLAYLIST"))
                .size(12)
                .font(bold())
                .color(theme::t().text_soft),
        )
        .push(space::horizontal())
        .push(
            button(crate::icons::icon("x", 14.0, theme::t().text_dim))
                .padding(6)
                .style(theme::bare_button_style())
                .on_press(Message::TogglePlaylistAddPanel),
        )
    .spacing(10)
    .align_y(Alignment::Center)
    .padding([10, 14]);

    let mut list = column![].spacing(theme::t().pick(0.0, 2.0));
    if app.collections.playlists.is_empty() {
        list = list.push(
            container(
                text(theme::hud("NO PLAYLISTS YET"))
                    .size(theme::t().pick(11.0, 12.0))
                    .color(theme::t().text_mute),
            )
            .padding(24)
            .width(Length::Fill)
            .align_x(Alignment::Center),
        );
    } else {
        for p in &app.collections.playlists {
            let has_track = track.is_some_and(|t| p.track_ids.iter().any(|id| id == &t.id));
            let row_btn = button(
                row![
                    crate::icons::icon(
                        if has_track { "checksquare" } else { "square" },
                        14.0,
                        if has_track {
                            theme::t().positive
                        } else {
                            theme::t().text_mute
                        },
                    ),
                    text(fit(&p.name, 190.0, 12.0).into_owned())
                        .size(12)
                        .font(if has_track {
                            bold()
                        } else {
                            iced::Font::DEFAULT
                        })
                        .color(if has_track { theme::t().text_strong } else { theme::t().text })
                        .width(Length::Fill)
                        .wrapping(iced::widget::text::Wrapping::None),
                    text(format!("{}", p.track_ids.len()))
                        .size(theme::t().pick(10.0, 12.0))
                        .color(theme::t().text_mute),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([9.0, theme::t().pick(14.0, 10.0)])
            .style(theme::nav_item_style(has_track, accent))
            .on_press_maybe(track.map(|t| Message::TogglePlaylistTracks {
                playlist_id: p.id,
                track_ids: vec![t.id.clone()],
            }));
            list = list.push(row_btn);
        }
    }

    let footer = button(
        row![
            crate::icons::icon("plus", 12.0, theme::t().warm),
            text(theme::hud("NEW PLAYLIST"))
                .size(theme::t().pick(10.0, 12.0))
                .font(bold())
                .color(theme::t().text),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([10, 14])
    .style(|_t, st| button::Style {
        background: Some(Background::Color(if matches!(st, button::Status::Hovered) {
            theme::t().pick(theme::t().line_soft, theme::t().hover)
        } else {
            Color::TRANSPARENT
        })),
        text_color: theme::t().text,
        // The foot of the rounded panel: its hover fill follows the corners
        border: Border {
            radius: iced::border::bottom(theme::t().radius.panel),
            ..Border::default()
        },
        ..Default::default()
    })
    .on_press(Message::ToggleCreatePlaylist(true));

    let max_h = (app.window_size.height - 170.0)
        .min(app.window_size.height * 0.55)
        .clamp(200.0, 420.0);

    let mut content = column![head];
    if let Some(t) = track {
        content = content.push(
            container(
                text(fit(&t.title, 260.0, 10.0).into_owned())
                    .size(10)
                    .color(theme::t().text_mute)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .padding(Padding {
                top: 0.0,
                right: 14.0,
                bottom: 8.0,
                left: 14.0,
            })
            .width(Length::Fill),
        );
    }
    content = content
        .push(
            container(space::horizontal())
                .height(1)
                .width(Length::Fill)
                .style(theme::fill_style(theme::t().line)),
        )
        .push(smooth(
            scrollable(container(list).padding(if theme::t().is_material() {
                Padding {
                    top: 6.0,
                    right: 8.0,
                    bottom: 6.0,
                    left: 8.0,
                }
            } else {
                Padding::ZERO.right(8.0)
            }))
                .height(Length::Shrink)
                .style(theme::scroll_style),
        ))
        .push(
            container(space::horizontal())
                .height(1)
                .width(Length::Fill)
                .style(theme::fill_style(theme::t().line)),
        )
        .push(footer);

    container(content)
        .width(300.0)
        .height(Length::Shrink)
        .max_height(max_h)
        .style(frame_style)
        .into()
}

fn queue_row<'a>(
    app: &'a App,
    i: usize,
    accent: Color,
    current: bool,
    by_hand: bool,
) -> Element<'a, Message> {
    let t = &app.queue_tracks[i];
    let cover = app
        .covers
        .get_first(&[t.cover_thumb_path.as_deref(), t.cover_full_path.as_deref()]);
    let mut body_row = row![].spacing(12).align_y(Alignment::Center);
    if !current {
        body_row = body_row.push(
            container(
                text(format!("{}", i + 1))
                    .size(10)
                    .color(theme::t().pick(theme::t().line_strong, theme::t().text_mute)),
            )
            .width(20)
            .align_x(Alignment::Center),
        );
    }
    let title_size = if current { 14 } else { 13 };
    let body = body_row
        .push(render_cover(
            cover,
            32.0,
            theme::t().radius.cover,
            accent,
            &t.title,
        ))
        .push(
            column![
                text(fit(&t.title, 190.0, title_size as f32).into_owned())
                    .size(title_size)
                    .font(if current { bold() } else { iced::Font::DEFAULT })
                    .color(if current { theme::t().positive } else { theme::t().text })
                    .wrapping(iced::widget::text::Wrapping::None),
                text(fit_owned(theme::caps(&t.artist), 200.0, theme::t().pick(9.0, 11.0)))
                    .size(theme::t().pick(9.0, 11.0))
                    .color(if current {
                        theme::t().pick(theme::t().text_mute, theme::t().on_active_container)
                    } else {
                        theme::t().text_mute
                    })
                    .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
        );
    let main = button(body)
        .width(Length::Fill)
        .padding([8, 12])
        .style(theme::nav_item_style(current, theme::t().positive))
        .on_press(Message::JumpToQueueIndex(i));
    if current {
        main.into()
    } else {
        // Tracks queued by hand (ADD_TO_QUEUE / PLAY_NEXT) play first; a gold edge marks them
        let edge = container(space::horizontal())
            .width(2)
            .height(32)
            .style(theme::fill_style(if by_hand {
                theme::t().active
            } else {
                Color::TRANSPARENT
            }));
        row![
            edge,
            main,
            button(crate::icons::icon("x", 12.0, theme::t().text_mute))
                .padding(6)
                .style(theme::bare_button_style())
                .on_press(Message::RemoveQueueIndex(i)),
        ]
        .align_y(Alignment::Center)
        .into()
    }
}

fn queue_popup<'a>(app: &'a App, accent: Color) -> Element<'a, Message> {
    let has_tracks = !app.queue_tracks.is_empty();
    let head = row(status_dot(theme::t().active))
        .push(
            text(theme::hud("QUEUE SYSTEM"))
                .size(12)
                .font(bold())
                .color(theme::t().text_soft),
        )
        .push(space::horizontal())
        .push(
            button(
                text(theme::hud("CLEAR_ALL"))
                    .size(theme::t().pick(9.0, 11.0))
                    .color(if has_tracks {
                        theme::t().text_dim
                    } else {
                        theme::t().text_mute
                    }),
            )
            .padding([5, 8])
            .style(theme::chip_style(false))
            .on_press_maybe(has_tracks.then_some(Message::ClearQueue)),
        )
        .push(
            button(crate::icons::icon("x", 14.0, theme::t().text_dim))
                .padding(6)
                .style(theme::bare_button_style())
                .on_press(Message::ToggleQueuePanel),
        )
    .spacing(10)
    .align_y(Alignment::Center)
    .padding([10, 14]);

    let mut list = column![].spacing(theme::t().pick(0.0, 2.0));
    if app.queue_tracks.is_empty() {
        list = list.push(
            container(
                text(theme::hud("QUEUE_EMPTY"))
                    .size(12)
                    .font(iced::Font {
                        style: iced::font::Style::Italic,
                        ..iced::Font::DEFAULT
                    })
                    .color(theme::t().text_mute),
            )
            .padding(32)
            .width(Length::Fill)
            .align_x(Alignment::Center),
        );
    } else {
        if let Some(cur) = app.queue_index.filter(|&i| i < app.queue_tracks.len()) {
            list = list.push(section_band("CURRENT PROCESS", theme::t().positive, true));
            list = list.push(queue_row(app, cur, accent, true, false));
        }
        list = list.push(section_band("NEXT SEQUENCE", theme::t().active, false));
        let from = app
            .queue_index
            .map_or(0, |i| i + 1)
            .min(app.queue_tracks.len());
        // Only the next rows are built: large playlists can hold many tracks
        let to = (from + QUEUE_ROWS).min(app.queue_tracks.len());
        for i in from..to {
            list = list.push(queue_row(
                app,
                i,
                accent,
                false,
                i - from < app.queue_hand_len,
            ));
        }
        let rest = app.queue_tracks.len() - to;
        let end = if rest > 0 {
            format!("+{rest} MORE")
        } else {
            "END_OF_QUEUE".to_owned()
        };
        list = list.push(
            container(
                text(theme::hud(end))
                    .size(theme::t().pick(10.0, 12.0))
                    .color(theme::t().pick(theme::t().line_strong, theme::t().text_mute)),
            )
                .padding(16)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        );
    }

    // As tall as its rows, fitting cleanly inside the available window height.
    let max_h = (app.window_size.height - 170.0)
        .min(app.window_size.height * 0.6)
        .clamp(220.0, 520.0);
    container(column![
        head,
        container(space::horizontal())
            .height(1)
            .width(Length::Fill)
            .style(theme::fill_style(theme::t().line)),
        smooth(
            scrollable(container(list).padding(if theme::t().is_material() {
                Padding {
                    top: 4.0,
                    right: 8.0,
                    bottom: 4.0,
                    left: 8.0,
                }
            } else {
                Padding::ZERO.right(12.0)
            }))
                .height(Length::Shrink)
                .style(theme::scroll_style)
        ),
    ])
    .width(WIDTH + 2.0)
    .height(Length::Shrink)
    .max_height(max_h)
    .style(frame_style)
    .into()
}

/// A queue section title on its own band, like the original's CURRENT PROCESS / NEXT SEQUENCE.
fn section_band<'a>(label: &'a str, color: Color, tinted: bool) -> Element<'a, Message> {
    container(small_label(label, color))
        .padding([8.0, theme::t().pick(16.0, 8.0)])
        .width(Length::Fill)
        .style(move |_t| container::Style {
            background: (tinted && !theme::t().is_material())
                .then_some(Background::Color(theme::with_alpha(theme::t().positive, 0.05))),
            border: Border {
                color: theme::t().line,
                width: 0.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}

// ---------- Sound popup (C# MainWindow.axaml, AudioButton flyout) ----------

/// Crossfade choices in seconds (C# `CrossfadeChoices`).
pub const CROSSFADE_CHOICES: [i32; 7] = [0, 2, 4, 6, 8, 10, 12];

fn hline<'a>(color: Color) -> Element<'a, Message> {
    container(space::horizontal())
        .height(1)
        .width(Length::Fill)
        .style(theme::fill_style(color))
        .into()
}

fn effective_eq_enabled(saved: bool, direct_active: bool) -> bool {
    saved && !direct_active
}

/// ReplayGain is only locked off on a direct DAC without a hardware volume control; otherwise
/// direct mode applies it on the DAC's own control and the samples stay untouched.
fn effective_replay_gain(saved: ReplayGainChoice, locked: bool) -> ReplayGainChoice {
    if locked {
        ReplayGainChoice::Off
    } else {
        saved
    }
}

fn effective_crossfade_seconds(saved: i32, direct_active: bool) -> i32 {
    if direct_active { 0 } else { saved }
}

fn override_badge<'a>() -> Element<'a, Message> {
    text(theme::hud("BIT-PERFECT OVERRIDE"))
        .size(theme::t().pick(9.0, 11.0))
        .font(bold())
        .color(theme::t().caution)
        .into()
}

/// C# `Button.device.gain`: a flat cell, gold on a gold tint when selected.
fn gain_style(
    selected: bool,
    disabled: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, status| {
        let hovered =
            !disabled && matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if disabled {
                if selected {
                    theme::with_alpha(theme::t().text_mute, 0.14)
                } else {
                    Color::TRANSPARENT
                }
            } else if selected {
                theme::t().pick(
                    theme::with_alpha(theme::t().active, 0x22 as f32 / 255.0),
                    theme::t().active_container,
                )
            } else if hovered {
                theme::t().pick(theme::t().line_soft, theme::t().hover)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if disabled {
                if selected {
                    theme::t().text_dim
                } else {
                    theme::t().text_mute
                }
            } else if selected {
                theme::t().pick(theme::t().active, theme::t().on_active_container)
            } else {
                theme::t().text_soft
            },
            border: Border {
                radius: theme::t().radius.row.into(),
                ..Border::default()
            },
            ..Default::default()
        }
    }
}

/// C# `Button.device`: a full-width row, gold when it is the chosen output.
fn device_style(selected: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                theme::t().pick(theme::t().line_soft, theme::t().hover)
            } else if selected {
                theme::t().pick(Color::TRANSPARENT, theme::t().active_container)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if selected {
                theme::t().pick(theme::t().active, theme::t().on_active_container)
            } else {
                theme::t().text_soft
            },
            border: Border {
                radius: theme::t().radius.row.into(),
                ..Border::default()
            },
            ..Default::default()
        }
    }
}

/// C# `Button.wasapi`: the small ON / OFF switch, orange when on.
fn switch_style(
    on: bool,
    disabled: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, status| {
        let hovered =
            !disabled && matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if disabled {
                theme::with_alpha(theme::t().text_mute, 0.10)
            } else if on {
                theme::t().pick(
                    theme::with_alpha(theme::t().warm, 0x1A as f32 / 255.0),
                    theme::t().active_container,
                )
            } else {
                Color::TRANSPARENT
            })),
            text_color: if disabled {
                theme::t().text_mute
            } else if on {
                theme::t().pick(theme::t().warm, theme::t().on_active_container)
            } else if hovered {
                theme::t().text_dim
            } else {
                theme::t().text_mute
            },
            border: theme::control_border(
                if !disabled && on {
                    theme::t().pick(theme::t().warm, theme::t().active_border)
                } else {
                    theme::t().line
                },
                theme::t().pick(2.0, theme::t().radius.control),
            ),
            ..Default::default()
        }
    }
}

fn gain_cell_maybe<'a>(
    label: &'a str,
    selected: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    button(
        container(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)))
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([10, 4])
    .style(gain_style(selected, msg.is_none()))
    .on_press_maybe(msg)
    .into()
}

fn gain_cell_owned<'a>(label: String, selected: bool, msg: Option<Message>) -> Element<'a, Message> {
    button(
        container(
            text(theme::hud(label).into_owned())
                .size(theme::t().pick(10.0, 12.0))
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([9, 4])
    .style(gain_style(selected, msg.is_none()))
    .on_press_maybe(msg)
    .into()
}

/// A section title on its band (C#: teal title, "///" at the right, hairlines above and below).
fn header<'a>(label: &'a str, right: Option<Element<'a, Message>>) -> Element<'a, Message> {
    let right = right.unwrap_or_else(|| {
        text(theme::t().pick("///", ""))
            .size(theme::t().pick(9.0, 11.0))
            .font(bold())
            .color(theme::t().text_mute)
            .into()
    });
    column![
        hline(theme::t().line),
        row![
            text(theme::hud(label))
                .size(theme::t().pick(9.0, 11.0))
                .font(bold())
                .color(theme::t().positive),
            space::horizontal(),
            right
        ]
        .align_y(Alignment::Center)
        .padding([8, 12]),
        hline(theme::t().line),
    ]
    .into()
}

fn hint<'a>(
    s: impl Into<std::borrow::Cow<'a, str>>,
    color: Color,
    top: f32,
    bottom: f32,
) -> Element<'a, Message> {
    container(
        text(theme::hud(s))
            .size(theme::t().pick(9.0, 11.0))
            .color(color)
            .wrapping(text::Wrapping::Word),
    )
        .padding(Padding {
            top,
            right: 12.0,
            bottom,
            left: 12.0,
        })
        .width(Length::Fill)
        .into()
}

/// The sound popup: one fixed width for everything (output, equalizer, ReplayGain, crossfade), so
/// nothing jumps between sections. The full equalizer editor lives in Settings.
fn audio_popup<'a>(app: &'a App, _accent: Color) -> Element<'a, Message> {
    let body = column![
        output_section(app),
        eq_quick_section(app),
        replaygain_section(app),
        crossfade_section(app),
    ]
    .padding(Padding::ZERO.top(theme::t().pick(0.0, 6.0)));
    let max_h = (app.window_size.height - 150.0).clamp(320.0, 700.0);
    container(smooth(
        scrollable(body)
            .height(Length::Shrink)
            .style(theme::scroll_style),
    ))
    .width(SOUND_WIDTH)
    .height(Length::Shrink)
    .max_height(max_h)
    .style(frame_style)
    .into()
}

/// The equalizer at a glance: on/off, the profile and its curve, the built-in presets, and the way
/// to the full editor.
fn eq_quick_section<'a>(app: &'a App) -> Element<'a, Message> {
    let saved_on = app.settings.eq_enabled;
    let on = effective_eq_enabled(saved_on, app.direct_active);
    let locked = app.direct_active;
    let profile = &app.settings.peq_profile;
    let switch = button(
        container(
            text(theme::hud(if on { "ON" } else { "OFF" })).size(theme::t().pick(10.0, 12.0)),
        )
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .height(26)
    .padding([0, 10])
    .style(switch_style(on, locked))
    .on_press_maybe((!locked).then_some(Message::SetEqEnabled(!saved_on)));
    let state_right: Element<'a, Message> = if locked {
        row![override_badge(), switch]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    } else {
        switch.into()
    };
    let mut col = column![header("EQUALIZER", Some(state_right))];
    if locked {
        let banner = if saved_on {
            // The profile name is user metadata: it is worded here, not through `hud`
            let name = theme::caps(&profile.name);
            theme::t().pick(
                format!("BYPASSED BY BIT-PERFECT (SAVED: ON · {name})."),
                format!("Bypassed by bit-perfect (saved: on · {name})."),
            )
        } else {
            theme::hud("BYPASSED: DIRECT OUTPUT PLAYS THE FILE AS IT IS.").into_owned()
        };
        col = col.push(hint(banner, theme::t().caution, 8.0, 0.0));
    }

    let summary = text(theme::hud(format!(
        "{} FILTERS · PREAMP {:+.1} DB",
        profile.bands.iter().filter(|b| b.enabled).count(),
        profile.effective_preamp_db()
    )))
    .size(theme::t().pick(10.0, 12.0))
    .color(theme::t().text_mute);
    let edit = button(
        row![
            crate::icons::icon("sliders", 15.0, theme::t().pick(theme::t().warm, theme::t().accent)),
            text(theme::hud("EDIT")).size(theme::t().pick(11.0, 13.0)).font(bold()),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([7, 14])
    .style(crate::views::outline_button_style(false))
    .on_press(Message::OpenEqualizer);
    col = col.push(
        container(
            row![
                column![
                    text(crate::peq_ui::profile_display_name(&profile.name))
                        .size(14)
                        .font(bold())
                        .color(if on { theme::t().text } else { theme::t().text_dim })
                        .wrapping(text::Wrapping::None),
                    summary,
                ]
                .spacing(2)
                .width(Length::Fill),
                edit,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 10.0,
            right: 12.0,
            bottom: 6.0,
            left: 12.0,
        }),
    );
    col = col.push(
        container(crate::peq_ui::mini_graph(app, on))
            .padding([2, 12])
            .width(Length::Fill),
    );
    let presets = rustygrade_core::PeqProfile::builtin_presets();
    let mut grid = column![].spacing(4);
    for chunk in presets.chunks(3) {
        grid = grid.push(row(chunk.iter().map(|p| {
            let active = profile.name.eq_ignore_ascii_case(&p.name);
            gain_cell_owned(
                p.name.clone(),
                active,
                (!locked).then(|| Message::SelectPeqProfile(p.name.clone())),
            )
        }))
        .spacing(4));
    }
    col = col.push(container(grid).padding(Padding {
        top: 6.0,
        right: 12.0,
        bottom: 10.0,
        left: 12.0,
    }));
    col.into()
}

fn crossfade_section<'a>(app: &'a App) -> Element<'a, Message> {
    let mut col = column![];
    let saved_cf = app.settings.crossfade_seconds;
    let cf = effective_crossfade_seconds(saved_cf, app.direct_active);
    col = col.push(header("CROSSFADE", app.direct_active.then(override_badge)));
    col = col.push(row(CROSSFADE_CHOICES.iter().map(|&s| {
        let label = if s == 0 {
            "OFF".to_owned()
        } else {
            format!("{s}S")
        };
        Element::from(
            button(
                container(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([10, 4])
            .style(gain_style(cf == s, app.direct_active))
            .on_press_maybe((!app.direct_active).then_some(Message::SetCrossfadeSeconds(s))),
        )
    })));
    let (cf_hint, cf_hint_color) = if app.direct_active {
        if saved_cf > 0 {
            (
                format!(
                    "OVERRIDDEN BY BIT-PERFECT (SAVED: {saved_cf}S). RESTORED ON SHARED OUTPUT."
                ),
                theme::t().caution,
            )
        } else {
            (
                "LOCKED OFF WHILE DIRECT OUTPUT (BIT-PERFECT) IS ACTIVE.".to_owned(),
                theme::t().text_hint,
            )
        }
    } else if cf == 0 {
        (
            "OFF: TRACKS FOLLOW EACH OTHER WITHOUT A GAP.".to_owned(),
            theme::t().text_hint,
        )
    } else {
        (
            format!("TRACKS OVERLAP FOR {cf} S. AN ALBUM PLAYED IN ORDER STAYS GAPLESS."),
            theme::t().text_hint,
        )
    };
    col = col.push(hint(cf_hint, cf_hint_color, 6.0, 8.0));
    col.into()
}

fn device_row<'a>(d: &'a crate::controller::DeviceOption, selected: bool) -> Element<'a, Message> {
    let dot = container(space::horizontal())
        .width(8)
        .height(8)
        .style(move |_t| container::Style {
            background: Some(Background::Color(if selected {
                theme::t().active
            } else {
                theme::t().line
            })),
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            shadow: if selected {
                Shadow {
                    color: theme::t().active,
                    offset: Vector::ZERO,
                    blur_radius: 5.0,
                }
            } else {
                Shadow::default()
            },
            ..Default::default()
        });
    column![
        button(
            row![
                dot,
                text(fit(&d.label, 250.0, 12.0))
                    .size(12)
                    .font(iced::Font {
                        weight: iced::font::Weight::Medium,
                        ..iced::Font::DEFAULT
                    })
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(12)
        .style(device_style(selected))
        .on_press(Message::SelectDevice(d.clone())),
        hline(theme::t().line_soft),
    ]
    .into()
}

fn output_section<'a>(app: &'a App) -> Element<'a, Message> {
    let current = app.audio_device.as_str();
    let mut col = column![header("SHARED OUTPUT", None)];

    let shared: Vec<_> = app.devices.iter().filter(|d| !d.is_direct).collect();
    if shared.is_empty() {
        col = col.push(
            container(
                text("No devices found")
                    .size(12)
                    .font(iced::Font {
                        style: iced::font::Style::Italic,
                        ..iced::Font::DEFAULT
                    })
                    .color(theme::t().text_subtle),
            )
            .padding([8, 12]),
        );
    } else {
        // At most 240 px of shared devices, the rest scrolls (C# `MaxHeight="240"`)
        let list = column(shared.into_iter().map(|d| device_row(d, d.id == current)));
        col =
            col.push(container(smooth(scrollable(list).height(Length::Shrink))).max_height(240.0));
    }

    let direct: Vec<_> = app.devices.iter().filter(|d| d.is_direct).collect();
    if !direct.is_empty() {
        col = col.push(header("DIRECT OUTPUT // BIT-PERFECT", None));
        let mut rows = column![];
        for d in direct {
            rows = rows.push(device_row(d, d.id == current));
        }
        if app.bit_perfect_status.is_empty() && !app.direct_active {
            col = col.push(rows);
        } else {
            // The status and the explanatory lines stay hidden until the direct rows are hovered.
            let mut info = app.bit_perfect_status.clone();
            if app.direct_active {
                if !info.is_empty() {
                    info.push_str("\n\n");
                }
                info.push_str(&theme::hud(
                    "THE CARD IS TAKEN FROM PIPEWIRE WHILE SELECTED. EQ, REPLAYGAIN AND CROSSFADE ARE OFF.",
                ));
                if !app.direct_volume_hint.is_empty() {
                    info.push_str("\n\n");
                    info.push_str(&app.direct_volume_hint);
                }
            }
            // Sample formats and mixer control names: shown as the hardware spells them.
            col = col.push(orbit_tooltip_verbatim(
                rows,
                info,
                theme::t().positive,
                tooltip::Position::Top,
            ));
        }
    }

    col.into()
}

fn replaygain_section<'a>(app: &'a App) -> Element<'a, Message> {
    let mut col = column![];
    let saved_rg = ReplayGainChoice::parse(&app.settings.replay_gain);
    let rg_locked = app.direct_active && app.direct_mixer_control.is_none();
    let rg = effective_replay_gain(saved_rg, rg_locked);
    col = col.push(header("REPLAYGAIN", rg_locked.then(override_badge)));
    let rg_row = row![
        gain_cell_maybe(
            "OFF",
            rg == ReplayGainChoice::Off,
            (!rg_locked).then_some(Message::SelectReplayGain(ReplayGainChoice::Off)),
        ),
        gain_cell_maybe(
            "TRACK",
            rg == ReplayGainChoice::Track,
            (!rg_locked).then_some(Message::SelectReplayGain(ReplayGainChoice::Track)),
        ),
        gain_cell_maybe(
            "ALBUM",
            rg == ReplayGainChoice::Album,
            (!rg_locked).then_some(Message::SelectReplayGain(ReplayGainChoice::Album)),
        ),
    ];
    let rg_hint = if rg_locked {
        if saved_rg != ReplayGainChoice::Off {
            format!(
                "OVERRIDDEN BY BIT-PERFECT (SAVED: {}). RESTORED WHEN SWITCHING BACK TO A SHARED OUTPUT.",
                saved_rg.as_str().to_ascii_uppercase()
            )
        } else {
            "LOCKED OFF: THIS DIRECT DAC HAS NO HARDWARE VOLUME CONTROL TO APPLY IT ON.".to_owned()
        }
    } else if app.direct_active && rg != ReplayGainChoice::Off {
        format!(
            "{}: APPLIED ON THE DAC'S HARDWARE VOLUME, SO THE OUTPUT STAYS BIT-PERFECT. GAIN CHANGES AT A GAPLESS TRACK BOUNDARY CAN LAND A MOMENT EARLY.",
            rg.as_str().to_ascii_uppercase()
        )
    } else {
        match rg {
            ReplayGainChoice::Track => {
                "TRACK: EVERY SONG AT THE SAME LOUDNESS. BEST FOR SHUFFLE.".to_owned()
            }
            ReplayGainChoice::Album => {
                "ALBUM: EACH ALBUM AT THE SAME LOUDNESS, ITS OWN DYNAMICS KEPT.".to_owned()
            }
            ReplayGainChoice::Off => {
                "OFF: FILES PLAY AS MASTERED. TRACK / ALBUM EVEN OUT LOUDNESS USING REPLAYGAIN TAGS."
                    .to_owned()
            }
        }
    };
    col = col.push(orbit_tooltip(
        rg_row,
        rg_hint,
        if rg_locked {
            theme::t().caution
        } else {
            theme::t().positive
        },
        tooltip::Position::Top,
    ));
    if rg_locked {
        if saved_rg != ReplayGainChoice::Off {
            col = col.push(hint(
                format!(
                    "OVERRIDDEN BY BIT-PERFECT (SAVED: {}).",
                    saved_rg.as_str().to_ascii_uppercase()
                ),
                theme::t().caution,
                4.0,
                8.0,
            ));
        } else {
            col = col.push(hint(
                "LOCKED OFF: THIS DIRECT DAC HAS NO HARDWARE VOLUME CONTROL.",
                theme::t().text_hint,
                4.0,
                8.0,
            ));
        }
    }
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_dsp_state_overrides_to_off_only_while_direct_is_active() {
        // `effective_replay_gain`'s flag means "direct DAC without a hardware control".
        assert!(effective_eq_enabled(true, false));
        assert!(!effective_eq_enabled(false, false));
        assert!(!effective_eq_enabled(true, true));
        assert!(!effective_eq_enabled(false, true));

        assert_eq!(
            effective_replay_gain(ReplayGainChoice::Track, false),
            ReplayGainChoice::Track
        );
        assert_eq!(
            effective_replay_gain(ReplayGainChoice::Album, false),
            ReplayGainChoice::Album
        );
        assert_eq!(
            effective_replay_gain(ReplayGainChoice::Track, true),
            ReplayGainChoice::Off
        );
        assert_eq!(
            effective_replay_gain(ReplayGainChoice::Album, true),
            ReplayGainChoice::Off
        );

        assert_eq!(effective_crossfade_seconds(6, false), 6);
        assert_eq!(effective_crossfade_seconds(6, true), 0);
        assert_eq!(effective_crossfade_seconds(0, true), 0);
    }
}
