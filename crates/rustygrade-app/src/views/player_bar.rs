use iced::widget::canvas::Canvas;
use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, slider, space, stack, text, tooltip};
use iced::{Alignment, Background, Color, Element, Length, Shadow, Vector};

use super::widgets::{SeekStripSpec, VolumeMeterCanvas, seek_strip};
use super::{bold, link_style};
use crate::motion::button;
use crate::covers_ui::render_cover;
use crate::{App, Message, Tab, format_mm_ss, icons, motion, pages, theme};

fn icon_btn<'a>(
    name: &str,
    size: f32,
    on: bool,
    accent: Color,
    msg: Message,
) -> Element<'a, Message> {
    button(icons::icon(
        name,
        size,
        if on { accent } else { theme::t().text_dim },
    ))
    .padding(6)
    .style(theme::bare_button_style())
    .on_press(msg)
    .into()
}

pub(super) fn view_transport(app: &App, accent: Color) -> Element<'_, Message> {
    let (title, artist, cover_path, liked_id) = match &app.current_track {
        Some(t) => (
            t.title.clone(),
            t.artist.clone(),
            app.covers
                .get_first(&[t.cover_thumb_path.as_deref(), t.cover_full_path.as_deref()]),
            Some(t.id.clone()),
        ),
        None => (
            theme::hud("NO TRACK LOADED").into_owned(),
            "Select an album to begin".to_owned(),
            None,
            None,
        ),
    };

    let max_dur = app.duration_s.max(1.0);
    let pos = app
        .seeking_pos
        .unwrap_or(app.position_s)
        .clamp(0.0, max_dur);

    let line = seek_strip(
        pos,
        max_dur,
        SeekStripSpec {
            height: 12.0,
            track_h: theme::t().pick(3.0, 4.0),
            fill: accent,
            track: theme::t().pick(theme::t().line_soft, theme::t().active_container),
            knob: Some(theme::t().pick(theme::t().text_strong, accent)),
        },
    );

    let cover_btn = button(render_cover(cover_path, 56.0, theme::t().radius.cover, accent, &title))
        .padding(0)
        .style(theme::bare_button_style())
        .on_press(Message::SelectTab(if app.active_tab == Tab::NowPlaying {
            app.previous_tab
        } else {
            Tab::NowPlaying
        }));
    let left = row![
        cover_btn,
        column![
            text(pages::fit(&theme::caps(&title), 300.0, 14.0).into_owned())
                .size(14)
                .font(bold())
                .color(theme::t().text)
                .wrapping(Wrapping::None),
            button(
                text(pages::fit(&artist, 300.0, 12.0).into_owned())
                    .size(12)
                    .wrapping(Wrapping::None),
            )
            .padding(0)
            .style(link_style(theme::t().text_dim))
            .on_press_maybe(
                app.current_track
                    .as_ref()
                    .map(|_| Message::OpenCurrentArtist)
            ),
        ]
        .spacing(4),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .width(Length::FillPortion(1));

    let center = column![
        row![
            icon_btn(
                "shuffle",
                18.0,
                app.shuffle,
                theme::t().positive,
                Message::ToggleShuffle
            ),
            icon_btn("skipback", 22.0, false, accent, Message::Previous),
            motion::hover_scope_slop(
                motion::HEX_HOVER,
                5.0,
                button(icons::hex_play(app.is_playing, 62.0))
                    .padding(0)
                    .style(theme::bare_button_style())
                    .on_press(Message::TogglePlayPause),
            ),
            icon_btn("skipforward", 22.0, false, accent, Message::Next),
            icon_btn(
                app.repeat_mode.icon_name(),
                18.0,
                app.repeat_mode.is_active(),
                theme::t().positive,
                Message::CycleRepeat,
            ),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        row![
            text(format_mm_ss(pos)).size(9).color(theme::t().text_mute),
            space::horizontal(),
            text(format_mm_ss(app.duration_s))
                .size(9)
                .color(theme::t().text_mute),
        ]
        .width(Length::Fixed(220.0)),
    ]
    .spacing(2)
    .align_x(Alignment::Center);

    let mixerless_direct = app.direct_active && app.direct_mixer_control.is_none();
    let (vol_label, vol_accent) = volume_tooltip_info(app.volume, app.muted, mixerless_direct);
    let meter = tooltip(
        stack![
            Canvas::new(VolumeMeterCanvas {
                volume: app.volume,
                muted: app.muted,
            })
            .width(Length::Fill)
            .height(Length::Fixed(24.0)),
            slider(0.0..=1.0, app.volume, Message::VolumeDragging)
                .on_release(Message::VolumeCommit)
                .step(1.0 / 15.0)
                .height(24)
                .style(theme::invisible_slider_style),
        ]
        .width(Length::Fixed(98.0))
        .height(24),
        container(text(theme::hud(vol_label)).size(10).font(bold()).color(theme::t().text))
            .padding([4, 8])
            .style(move |_t| container::Style {
                background: Some(Background::Color(theme::t().raised)),
                border: theme::surface_border(theme::with_alpha(vol_accent, 0.65), theme::t().radius.tag),
                shadow: Shadow {
                    color: theme::with_alpha(theme::t().shadow, 0.72),
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 12.0,
                },
                ..Default::default()
            }),
        tooltip::Position::Top,
    )
    .gap(6)
    .delay(std::time::Duration::ZERO)
    .snap_within_viewport(true);
    let vol_icon = if app.muted || app.volume <= 0.001 {
        "volumex"
    } else if app.volume < 0.5 {
        "volume1"
    } else {
        "volume2"
    };

    let liked = liked_id
        .as_ref()
        .is_some_and(|id| app.liked_set.contains(id));
    let heart: Element<'_, Message> = match &liked_id {
        Some(id) => icon_btn("heart", 18.0, liked, theme::t().warm, Message::ToggleLike(id.clone())),
        None => button(icons::icon("heart", 18.0, theme::t().text_mute))
            .padding(6)
            .style(theme::bare_button_style())
            .into(),
    };
    let add_to_pl: Element<'_, Message> = match &liked_id {
        Some(id) => {
            let in_playlist = app
                .collections
                .playlists
                .iter()
                .any(|p| p.track_ids.iter().any(|tid| tid == id));
            let col = if app.playlist_add_open {
                accent
            } else if in_playlist {
                theme::t().positive
            } else {
                theme::t().text_dim
            };
            button(icons::icon("listplus", 18.0, col))
                .padding(6)
                .style(theme::bare_button_style())
                .on_press(Message::TogglePlaylistAddPanel)
                .into()
        }
        None => button(icons::icon("listplus", 18.0, theme::t().text_mute))
            .padding(6)
            .style(theme::bare_button_style())
            .into(),
    };
    let toggle = |tab: Tab| {
        Message::SelectTab(if app.active_tab == tab {
            app.previous_tab
        } else {
            tab
        })
    };
    let right = row![
        space::horizontal(),
        button(icons::icon(vol_icon, 18.0, theme::t().text_dim))
            .padding(6)
            .style(theme::bare_button_style())
            .on_press(Message::ToggleMute),
        meter,
        container(space::horizontal())
            .width(1)
            .height(24)
            .style(theme::fill_style(theme::t().line)),
        heart,
        add_to_pl,
        icon_btn(
            "listmusic",
            18.0,
            app.queue_open,
            accent,
            Message::ToggleQueuePanel
        ),
        icon_btn(
            "sliders",
            18.0,
            app.audio_open,
            accent,
            Message::ToggleAudioPanel
        ),
        icon_btn("miniplayer", 18.0, false, accent, Message::ToggleMiniPlayer),
        icon_btn(
            "maximize2",
            18.0,
            app.active_tab == Tab::NowPlaying,
            accent,
            toggle(Tab::NowPlaying),
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .width(Length::FillPortion(1));

    container(column![
        line,
        row![left, center, right]
            .spacing(16)
            .padding([6, 20])
            .align_y(Alignment::Center),
    ])
    .width(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().surface)),
        border: theme::surface_border(theme::t().line_soft, 0.0),
        ..Default::default()
    })
    .into()
}

fn volume_tooltip_info(volume: f64, muted: bool, mixerless_direct: bool) -> (String, Color) {
    if mixerless_direct {
        return if muted {
            ("MUTED".to_owned(), theme::t().text_mute)
        } else {
            ("100% · DAC".to_owned(), theme::t().active)
        };
    }
    let clamped = volume.clamp(0.0, 1.0);
    let pct = (clamped * 100.0).round() as u8;
    if muted {
        return (format!("MUTED · {pct}%"), theme::t().text_mute);
    }
    let lit = (clamped * 15.0).round() as usize;
    let color = if lit == 0 {
        theme::t().text_dim
    } else if lit <= 5 {
        theme::t().positive
    } else if lit <= 10 {
        theme::t().active
    } else {
        theme::t().warm
    };
    (format!("{pct}%"), color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_tooltip_formats_levels_mute_and_mixerless_direct() {
        assert_eq!(
            volume_tooltip_info(0.0, false, false),
            ("0%".to_owned(), theme::t().text_dim)
        );
        assert_eq!(
            volume_tooltip_info(5.0 / 15.0, false, false),
            ("33%".to_owned(), theme::t().positive)
        );
        assert_eq!(
            volume_tooltip_info(0.5, false, false),
            ("50%".to_owned(), theme::t().active)
        );
        assert_eq!(
            volume_tooltip_info(1.0, false, false),
            ("100%".to_owned(), theme::t().warm)
        );
        assert_eq!(
            volume_tooltip_info(0.6, true, false),
            ("MUTED · 60%".to_owned(), theme::t().text_mute)
        );
        assert_eq!(
            volume_tooltip_info(0.4, false, true),
            ("100% · DAC".to_owned(), theme::t().active)
        );
        assert_eq!(
            volume_tooltip_info(0.4, true, true),
            ("MUTED".to_owned(), theme::t().text_mute)
        );
    }
}
