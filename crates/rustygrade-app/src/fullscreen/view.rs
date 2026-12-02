use iced::widget::{
    column, container, image, responsive, row, scrollable, space, stack, text, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Length, Padding, Shadow, Size,
    Vector,
};
use rustygrade_audio::{AudioPath, BitPerfectKind};
use rustygrade_core::Track;

use super::lyrics::{lyrics_body, thin_scroll_style};
use crate::motion::button;
use crate::smooth_scroll::smooth;
use crate::{App, Message, format_mm_ss, icons, theme};

fn fs_icon_btn_style(_t: &iced::Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| Background::Color(theme::with_alpha(theme::t().on_media, 0.08))),
        text_color: theme::t().on_media_soft,
        border: Border {
            radius: theme::t().pick(0.0, theme::t().radius.icon).into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

/// Cover art over the artwork backdrop. The placeholder is drawn from media tokens: in Material light
/// the surface tokens are light and would clash with the dark backdrop.
fn media_cover<'a>(
    handle: Option<&image::Handle>,
    size: f32,
    radius: f32,
    accent: Color,
    monogram: &str,
) -> Element<'a, Message> {
    if handle.is_some() || !theme::t().is_material() {
        return crate::covers_ui::render_cover(handle, size, radius, accent, monogram);
    }
    let ch: String = monogram
        .trim()
        .chars()
        .next()
        .unwrap_or('♪')
        .to_uppercase()
        .collect();
    container(
        text(ch)
            .size((size * 0.36).clamp(11.0, 46.0))
            .color(theme::with_alpha(accent, 0.72)),
    )
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_t| container::Style {
        background: Some(Background::Color(theme::with_alpha(theme::t().on_media, 0.10))),
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..Default::default()
    })
    .into()
}

fn round_btn<'a>(icon: Element<'a, Message>, msg: Message) -> Element<'a, Message> {
    button(
        container(icon)
            .width(44)
            .height(44)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .padding(0)
    .style(|_t, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                theme::with_alpha(theme::t().on_media, 0.1)
            } else {
                Color::TRANSPARENT
            },
        )),
        // Also the color of the press ripple.
        text_color: theme::t().on_media,
        border: Border {
            radius: theme::t().pick(0.0, theme::t().radius.icon).into(),
            ..Border::default()
        },
        ..Default::default()
    })
    .on_press(msg)
    .into()
}

pub(super) fn content<'a>(app: &'a App, accent: Color) -> Element<'a, Message> {
    let fade = app.fs_blur_fade();
    let blur_layer = |h: &image::Handle, a: f32| -> Element<'a, Message> {
        image(h.clone())
            .content_fit(ContentFit::Cover)
            .width(Length::Fill)
            .height(Length::Fill)
            .opacity(a)
            .into()
    };
    let mut layers: Vec<Element<'a, Message>> = vec![
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::fill_style(theme::t().media_surface))
            .into(),
    ];
    if fade < 1.0
        && let Some(prev) = &app.fs_blur_prev
    {
        let a = if app.fs_blur.is_some() {
            1.0
        } else {
            1.0 - fade
        };
        layers.push(blur_layer(prev, a));
    }
    if let Some((_, h)) = &app.fs_blur {
        layers.push(blur_layer(h, fade));
    }
    if app.fs_blur.is_some() || (fade < 1.0 && app.fs_blur_prev.is_some()) {
        let shade = if app.fs_blur.is_some() {
            1.0
        } else {
            1.0 - fade
        };
        layers.push(
            container(space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::fill_style(theme::with_alpha(theme::t().scrim, 0.56 * shade)))
                .into(),
        );
    }
    let backdrop: Element<'a, Message> = stack(layers).into();

    let album_upper = app
        .current_track
        .as_ref()
        .map(|t| theme::caps(&t.album))
        .unwrap_or_default();
    let header = row![
        round_btn(
            icons::icon("chevrondown", 32.0, theme::t().on_media_dim),
            Message::SelectTab(app.previous_tab),
        ),
        container(
            column![
                text(theme::hud("NOW PLAYING"))
                    .size(12)
                    .font(crate::views::bold())
                    .color(theme::with_alpha(theme::t().on_media, 0.65)),
                text(crate::pages::fit(&album_upper, 420.0, 15.0).into_owned())
                    .size(15)
                    .font(crate::views::bold())
                    .color(theme::t().on_media),
            ]
            .spacing(3)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .align_x(Alignment::Center),
        space::horizontal().width(44),
    ]
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 20.0,
        right: 48.0,
        bottom: 0.0,
        left: 48.0,
    });

    let body = responsive(move |size| {
        let layout = compute_fs_layout(size);
        body_view(app, accent, layout)
    });

    stack![
        backdrop,
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 82.0,
                right: 40.0,
                bottom: 36.0,
                left: 40.0,
            }),
        header,
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FsLayout {
    compact: bool,
    gap: f32,
    block_h: f32,
    right_w: f32,
    frame_offset: f32,
    cover_size: f32,
}

fn compute_fs_layout(size: Size) -> FsLayout {
    let compact = size.height < 540.0 || size.width < 940.0;
    let gap = if compact { 24.0 } else { 36.0 };
    let max_total_w = size.width.min(1160.0);
    let max_by_width = ((max_total_w - gap) * 0.48).max(200.0);
    let max_by_height = (size.height - 16.0).clamp(240.0, 560.0);
    let block_h = max_by_height.min(max_by_width).max(240.0);
    let right_w = (max_total_w - block_h - gap).clamp(260.0, 580.0);
    let frame_offset = if compact { 6.0 } else { 8.0 };
    let cover_size = (block_h - frame_offset - 2.0).max(120.0);
    FsLayout {
        compact,
        gap,
        block_h,
        right_w,
        frame_offset,
        cover_size,
    }
}

fn glass_surface(glow: Color, alpha: f32) -> Color {
    let tinted = crate::motion::lerp_color(theme::t().media_base, glow, 0.32);
    Color { a: alpha, ..tinted }
}

fn glass_frame_style(glow: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_t| container::Style {
        background: Some(Background::Color(glass_surface(
            glow,
            theme::t().pick(0.24, 0.32),
        ))),
        border: theme::surface_border(
            theme::with_alpha(theme::t().on_media, 0.10),
            theme::t().radius.panel,
        ),
        shadow: Shadow {
            // Over artwork: the theme's shadow is gray in Material light and would glow here.
            color: theme::with_alpha(theme::t().scrim, 0.30),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        },
        ..Default::default()
    }
}

/// The `1001` binary mark UAPP uses for a bit-perfect path, as a plain 2x2 square glyph.
fn bit_perfect_mark<'a>(color: Color) -> Element<'a, Message> {
    let digit = |d: &'static str| {
        container(text(d).size(7).font(crate::views::bold()).color(color))
            .width(8)
            .height(8)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
    };
    column![row![digit("1"), digit("0")], row![digit("0"), digit("1")]].into()
}

#[derive(Debug, Clone, PartialEq)]
struct QualityInfo {
    spec: String,
    status_label: &'static str,
    status_color: Color,
    is_perfect: bool,
    tooltip: String,
}

fn build_quality_info(
    track: Option<&Track>,
    audio_path: &AudioPath,
    bit_perfect_kind: BitPerfectKind,
    direct_active: bool,
    bit_perfect_status: &str,
) -> Option<QualityInfo> {
    let track = track?;
    let rate = audio_path
        .output
        .as_ref()
        .map(|f| f.rate)
        .filter(|&r| r > 0)
        .or_else(|| (track.sample_rate > 0).then_some(track.sample_rate))
        .or_else(|| audio_path.input.as_ref().map(|f| f.rate).filter(|&r| r > 0));
    let bits = if track.bits_per_sample > 0 {
        track.bits_per_sample
    } else {
        audio_path
            .input
            .as_ref()
            .map(|f| f.integer_bits())
            .unwrap_or(0)
    };

    let mut fields = Vec::new();
    let codec = rustygrade_core::normalize_codec(&track.codec, &track.file_path);
    if !codec.is_empty() && codec != "AUDIO" {
        fields.push(codec);
    }
    if let Some(r) = rate {
        fields.push(crate::views::fmt_audio_rate(r));
    }
    if bits > 0 {
        fields.push(theme::hud(format!("{bits}-BIT")).into_owned());
    }
    if track.bitrate_kbps > 0 {
        fields.push(theme::hud(format!("{} KBPS", track.bitrate_kbps)).into_owned());
    }
    if fields.is_empty() && audio_path.output.is_none() {
        return None;
    }
    let spec = fields.join(" · ");

    let (status_label, status_color, is_perfect) = match bit_perfect_kind {
        BitPerfectKind::Perfect => ("BIT-PERFECT", theme::t().media_positive, true),
        BitPerfectKind::NotPerfect => ("NOT BIT-PERFECT", theme::t().media_caution, false),
        BitPerfectKind::Direct => ("DIRECT OUTPUT", theme::t().media_caution, false),
        BitPerfectKind::Unknown | BitPerfectKind::Inactive => {
            if direct_active {
                ("DIRECT OUTPUT", theme::t().media_caution, false)
            } else {
                ("SHARED OUTPUT", theme::with_alpha(theme::t().on_media, 0.80), false)
            }
        }
    };

    let tooltip = if !bit_perfect_status.is_empty() {
        bit_perfect_status.to_owned()
    } else if direct_active {
        "Direct Output — exclusive ALSA DAC access. EQ, ReplayGain, and crossfade are bypassed."
            .to_owned()
    } else {
        "Shared Output — audio passes through the system mixer (PipeWire/PulseAudio). EQ, ReplayGain, and crossfade are available."
            .to_owned()
    };

    Some(QualityInfo {
        spec,
        status_label,
        status_color,
        is_perfect,
        tooltip,
    })
}

/// Format, sample rate, bit depth, bitrate and the bit-perfect/shared output pill.
fn quality_badges<'a>(app: &App) -> Option<Element<'a, Message>> {
    let info = build_quality_info(
        app.current_track.as_ref(),
        &app.audio_path,
        app.bit_perfect_kind,
        app.direct_active,
        &app.bit_perfect_status,
    )?;

    let status_inner: Element<'a, Message> = if info.is_perfect {
        row![
            bit_perfect_mark(theme::t().media_positive),
            text(theme::hud(info.status_label))
                .size(theme::t().pick(9.0, 11.0))
                .font(crate::views::bold())
                .color(info.status_color),
        ]
        .spacing(5)
        .align_y(Alignment::Center)
        .into()
    } else {
        text(theme::hud(info.status_label))
            .size(theme::t().pick(9.0, 11.0))
            .font(crate::views::bold())
            .color(info.status_color)
            .into()
    };

    let (pill_bg, pill_border) = if info.status_label == "SHARED OUTPUT" {
        (
            theme::with_alpha(theme::t().on_media, 0.08),
            theme::with_alpha(theme::t().on_media, 0.16),
        )
    } else {
        (
            theme::with_alpha(info.status_color, 0.12),
            theme::with_alpha(info.status_color, 0.36),
        )
    };
    let pill = container(status_inner)
        .padding([2, 7])
        .style(move |_t| container::Style {
            background: Some(Background::Color(pill_bg)),
            border: theme::surface_border(pill_border, theme::t().radius.tag),
            ..Default::default()
        });

    let badge_row: Element<'a, Message> = if info.spec.is_empty() {
        row![pill].align_y(Alignment::Center).into()
    } else {
        row![
            text(info.spec)
                .size(theme::t().pick(10.0, 12.0))
                .font(crate::views::bold())
                .color(theme::with_alpha(theme::t().on_media, 0.62)),
            pill,
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    };

    let tip_accent = if info.status_label == "SHARED OUTPUT" {
        theme::t().media_positive
    } else {
        info.status_color
    };
    Some(crate::views::orbit_tooltip_verbatim(
        badge_row,
        info.tooltip,
        tip_accent,
        tooltip::Position::Top,
    ))
}

/// Fixed-height quality slot directly under Artist so nothing shifts when playback starts or stops.
fn quality_row<'a>(app: &App) -> Element<'a, Message> {
    let content: Element<'a, Message> = match quality_badges(app) {
        Some(badges) => badges,
        None => space::horizontal().width(0).height(0).into(),
    };
    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(22.0))
        .align_x(Alignment::Start)
        .align_y(Alignment::Center)
        .into()
}

fn body_view<'a>(app: &'a App, accent: Color, layout: FsLayout) -> Element<'a, Message> {
    let glow = theme::t().glow;
    let (title, artist) = app
        .current_track
        .as_ref()
        .map(|t| (t.title.as_str(), t.artist.as_str()))
        .unwrap_or(("", ""));
    let cover_handle = app.current_track.as_ref().and_then(|t| {
        app.fs_cover
            .as_ref()
            .filter(|(id, _)| *id == t.id)
            .map(|(_, h)| h)
            .or_else(|| {
                app.covers
                    .get_first(&[t.cover_full_path.as_deref(), t.cover_thumb_path.as_deref()])
            })
    });

    let material = theme::t().is_material();
    let offset = layout.frame_offset;
    // Lonetrail's picture leaves room for the frame shifted behind it. Material has no frame: the
    // picture takes that room, so its bottom lines up with the panel's.
    let inner = if material {
        layout.block_h
    } else {
        layout.cover_size
    };
    let rim = if material { 0.0 } else { 1.0 };
    let framed_side = inner + 2.0 * rim;
    let frame_offset = container(space::horizontal())
        .width(framed_side)
        .height(framed_side)
        .style(|_t| container::Style {
            border: Border {
                color: theme::with_alpha(theme::t().on_media, 0.24),
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });
    let dot4 = |ax: Alignment, ay: Alignment| {
        container(
            container(space::horizontal())
                .width(4)
                .height(4)
                .style(theme::fill_style(theme::with_alpha(theme::t().on_media, 0.55))),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(ax)
        .align_y(ay)
    };
    let cover_reticle = container(
        container(stack![
            dot4(Alignment::Start, Alignment::Start),
            dot4(Alignment::End, Alignment::Start),
            dot4(Alignment::Start, Alignment::End),
            dot4(Alignment::End, Alignment::End),
        ])
        .padding(4)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_t| container::Style {
            border: Border {
                color: theme::with_alpha(theme::t().on_media, 0.22),
                width: 0.5,
                radius: 0.0.into(),
            },
            ..Default::default()
        }),
    )
    .padding(if layout.compact { 8.0 } else { 10.0 })
    .width(inner)
    .height(inner);
    let cover_radius = theme::t().pick(0.0, theme::t().radius.panel);
    let cover_inner = media_cover(cover_handle, inner, cover_radius, accent, title);
    let cover_stack = if material {
        stack![cover_inner]
    } else {
        stack![cover_inner, cover_reticle]
    };
    let picture = container(cover_stack.width(inner).height(inner))
        .width(framed_side)
        .height(framed_side)
        .padding(rim)
        .style(move |_t| container::Style {
            background: (!material).then(|| Background::Color(theme::t().media_line)),
            border: theme::surface_border(
                theme::with_alpha(theme::t().on_media, 0.36),
                cover_radius,
            ),
            ..Default::default()
        });
    let side_room = if material { 0.0 } else { offset };
    let picture_slot = container(picture).padding(Padding {
        top: offset,
        left: 0.0,
        right: side_room,
        bottom: side_room,
    });
    let framed = if material {
        stack![picture_slot]
    } else {
        stack![
            container(frame_offset).padding(Padding {
                top: offset * 2.0,
                left: offset,
                right: 0.0,
                bottom: 0.0,
            }),
            picture_slot,
        ]
    }
    .width(layout.block_h)
    .height(layout.block_h + offset);

    let max_dur = app.duration_s.max(1.0);
    let pos = app
        .seeking_pos
        .unwrap_or(app.position_s)
        .clamp(0.0, max_dur);
    let seek = crate::views::seek_strip(
        pos,
        max_dur,
        crate::views::SeekStripSpec {
            height: 14.0,
            track_h: 4.0,
            fill: theme::t().pick(theme::t().on_media, theme::t().media_accent),
            track: theme::with_alpha(theme::t().on_media, 0.22),
            knob: Some(theme::t().pick(theme::t().on_media, theme::t().media_accent)),
        },
    );

    let mode_sz = if layout.compact { 19.0 } else { 21.0 };
    let skip_sz = if layout.compact { 26.0 } else { 30.0 };
    let hex_sz = if layout.compact { 64.0 } else { 76.0 };
    let ctrl_gap = if layout.compact { 18 } else { 22 };
    let mode = |name: &'static str, on: bool, msg: Message| {
        button(icons::icon(
            name,
            mode_sz,
            if on {
                theme::t().media_positive
            } else {
                theme::with_alpha(theme::t().on_media, 0.55)
            },
        ))
        .padding(6)
        .style(fs_icon_btn_style)
        .on_press(msg)
    };
    let skip = |name: &'static str, msg: Message| {
        button(icons::icon(name, skip_sz, theme::t().on_media_soft))
            .padding(6)
            .style(fs_icon_btn_style)
            .on_press(msg)
    };
    let controls = row![
        mode("shuffle", app.shuffle, Message::ToggleShuffle),
        skip("skipback", Message::Previous),
        crate::motion::hover_scope_slop(
            crate::motion::HEX_HOVER,
            10.0,
            button(icons::hex_play_media(app.is_playing, hex_sz))
                .padding(0)
                .style(fs_icon_btn_style)
                .on_press(Message::TogglePlayPause),
        ),
        skip("skipforward", Message::Next),
        mode(
            app.repeat_mode.icon_name(),
            app.repeat_mode.is_active(),
            Message::CycleRepeat,
        ),
    ]
    .spacing(ctrl_gap)
    .align_y(Alignment::Center);

    let title_size = if layout.compact { 26.0 } else { 32.0 };
    let artist_size = if layout.compact { 14.0 } else { 16.0 };
    let time_color = theme::with_alpha(theme::t().on_media, 0.65);
    let head = column![
        text(crate::pages::fit(title, layout.right_w * 1.8, title_size).into_owned())
            .size(title_size)
            .font(crate::views::bold())
            .color(theme::t().on_media),
        text(crate::pages::fit(artist, layout.right_w * 0.96, artist_size).into_owned())
            .size(artist_size)
            .color(theme::with_alpha(theme::t().on_media, 0.72))
            .wrapping(iced::widget::text::Wrapping::None),
        quality_row(app),
        space::vertical().height(if layout.compact { 4.0 } else { 8.0 }),
        column![
            seek,
            row![
                text(format_mm_ss(pos)).size(theme::t().pick(11.0, 12.0)).color(time_color),
                space::horizontal(),
                text(format_mm_ss(app.duration_s))
                    .size(theme::t().pick(11.0, 12.0))
                    .color(time_color),
            ],
        ]
        .spacing(2),
        container(controls)
            .width(Length::Fill)
            .align_x(Alignment::Center),
    ]
    .spacing(if layout.compact { 4 } else { 6 });

    let right = column![head, panel(app, accent, glow, layout.right_w)]
        .spacing(if layout.compact { 12 } else { 16 })
        .width(Length::Fixed(layout.right_w))
        .height(Length::Fixed(layout.block_h + offset));

    container(row![framed, right].spacing(layout.gap).align_y(Alignment::Start))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

fn tab_btn<'a>(
    label: &'static str,
    on: bool,
    accent: Color,
    msg: Message,
) -> Element<'a, Message> {
    let label_box = container(
        text(theme::hud(label))
            .size(theme::t().pick(11.0, 13.0))
            .font(crate::views::bold()),
    ).padding(Padding {
        top: 11.0,
        right: 0.0,
        bottom: 11.0,
        left: 0.0,
    });
    let bar = container(space::horizontal())
        .width(Length::Fill)
        .height(2)
        .style(move |_t| container::Style {
            background: Some(Background::Color(if on {
                accent
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                radius: theme::t().pick(0.0, 2.0).into(),
                ..Border::default()
            },
            ..Default::default()
        });
    button(stack![
        label_box,
        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([0, 1])
            .align_y(Alignment::End),
    ])
    .padding(0)
    .style(move |_t, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: None,
            text_color: if on {
                theme::t().on_media
            } else if hovered {
                theme::with_alpha(theme::t().on_media, 0.80)
            } else {
                theme::with_alpha(theme::t().on_media, 0.48)
            },
            ..Default::default()
        }
    })
    .on_press(msg)
    .into()
}

fn queue_row_style(
    _t: &iced::Theme,
    status: button::Status,
) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| Background::Color(theme::with_alpha(theme::t().on_media, 0.08))),
        text_color: theme::t().on_media,
        border: Border {
            radius: theme::t().radius.row.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

fn panel<'a>(
    app: &'a App,
    accent: Color,
    glow: Color,
    pane_w: f32,
) -> Element<'a, Message> {
    let upcoming_from = app
        .queue_index
        .map_or(0, |i| i + 1)
        .min(app.queue_tracks.len());
    let upcoming_total = app.queue_tracks.len() - upcoming_from;
    let shown_to = (upcoming_from + crate::popups::QUEUE_ROWS).min(app.queue_tracks.len());

    let right_meta: Element<'a, Message> = if app.fs_lyrics_tab {
        if let Some(doc) = &app.lyrics {
            let (src_label, src_col, src_tip) = match doc.source {
                "LRC" => ("LRC", theme::t().media_positive, "Loaded from sidecar .lrc file"),
                "TAG" => (
                    "METADATA",
                    theme::t().media_active,
                    "Loaded from embedded audio metadata",
                ),
                other => (
                    other,
                    theme::with_alpha(theme::t().on_media, 0.72),
                    "Lyrics source",
                ),
            };
            crate::views::orbit_tooltip(
                container(
                    {
                        let mut r = row![].spacing(5).align_y(Alignment::Center);
                        if !theme::t().is_material() {
                            r = r.push(
                                container(space::horizontal())
                                    .width(4)
                                    .height(4)
                                    .style(theme::fill_style(src_col)),
                            );
                        }
                        r.push(
                            text(theme::hud(src_label))
                                .size(theme::t().pick(9.0, 11.0))
                                .font(crate::views::bold())
                                .color(src_col),
                        )
                    },
                )
                .padding([2, 7])
                .style(move |_t| container::Style {
                    background: Some(Background::Color(theme::with_alpha(src_col, 0.12))),
                    border: theme::surface_border(
                        theme::with_alpha(src_col, 0.36),
                        theme::t().radius.tag,
                    ),
                    ..Default::default()
                }),
                src_tip.to_owned(),
                src_col,
                iced::widget::tooltip::Position::Top,
            )
        } else {
            space::horizontal().width(0).into()
        }
    } else {
        text(crate::views::fmt_tracks(upcoming_total))
            .size(theme::t().pick(10.0, 12.0))
            .color(theme::with_alpha(theme::t().on_media, 0.45))
            .into()
    };

    let head = container(
        row![
            tab_btn(
                "NEXT IN QUEUE",
                !app.fs_lyrics_tab,
                accent,
                Message::SetFsLyricsTab(false)
            ),
            container(tab_btn(
                "LYRICS",
                app.fs_lyrics_tab,
                accent,
                Message::SetFsLyricsTab(true)
            ))
            .padding(Padding {
                left: 20.0,
                ..Padding::ZERO
            }),
            space::horizontal(),
            right_meta,
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 16.0,
        bottom: 0.0,
        left: 16.0,
    })
    .width(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().pick(
            theme::with_alpha(theme::t().on_media, 0.035),
            Color::TRANSPARENT,
        ))),
        border: Border::default(),
        ..Default::default()
    });
    let divider = container(space::horizontal())
        .width(Length::Fill)
        .height(1)
        .style(theme::fill_style(theme::with_alpha(theme::t().on_media, 0.08)));

    let body: Element<'a, Message> = if app.fs_lyrics_tab {
        lyrics_body(app, accent, pane_w)
    } else if upcoming_from >= shown_to {
        container(
            text("End of queue")
                .size(12)
                .font(iced::Font {
                    style: iced::font::Style::Italic,
                    ..iced::Font::DEFAULT
                })
                .color(theme::with_alpha(theme::t().on_media, 0.45)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    } else {
        let text_max_w = (pane_w - 132.0).max(120.0);
        let rows: Vec<Element<'a, Message>> = app.queue_tracks[upcoming_from..shown_to]
            .iter()
            .enumerate()
            .map(|(rel, t)| {
                let qi = upcoming_from + rel;
                let cover = app
                    .covers
                    .get_first(&[t.cover_thumb_path.as_deref(), t.cover_full_path.as_deref()]);
                row![
                    button(
                        row![
                            container(
                                text(format!("{}", rel + 1))
                                    .size(10)
                                    .color(theme::with_alpha(theme::t().on_media, 0.40))
                            )
                            .width(18)
                            .align_x(Alignment::Center),
                            media_cover(cover, 32.0, theme::t().radius.cover, accent, &t.title),
                            column![
                                text(crate::pages::fit(&t.title, text_max_w, 12.0).into_owned())
                                    .size(12)
                                    .color(theme::t().on_media),
                                text(crate::pages::fit(&t.artist, text_max_w, 10.0).into_owned())
                                    .size(10)
                                    .color(theme::with_alpha(theme::t().on_media, 0.56)),
                            ]
                            .spacing(2),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(queue_row_style)
                    .on_press(Message::JumpToQueueIndex(qi)),
                    button(icons::icon(
                        "x",
                        14.0,
                        theme::with_alpha(theme::t().on_media, 0.45),
                    ))
                    .padding(8)
                    .style(fs_icon_btn_style)
                    .on_press(Message::RemoveQueueIndex(qi)),
                ]
                .align_y(Alignment::Center)
                .into()
            })
            .collect();
        let mut list = column(rows).spacing(2).padding(Padding::ZERO.right(10.0));
        if upcoming_total > crate::popups::QUEUE_ROWS {
            list = list.push(
                container(
                    text(theme::hud(format!(
                        "+{} MORE",
                        upcoming_total - crate::popups::QUEUE_ROWS
                    )))
                    .size(theme::t().pick(10.0, 12.0))
                    .color(theme::with_alpha(theme::t().on_media, 0.45)),
                )
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .padding(8),
            );
        }
        smooth(
            scrollable(list)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(4)
                        .scroller_width(4)
                        .margin(2),
                ))
                .style(thin_scroll_style)
                .height(Length::Fill),
        )
    };

    container(
        column![
            head,
            divider,
            container(body).padding(8).height(Length::Fill),
        ]
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(glass_frame_style(glow))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustygrade_audio::AudioFormat;

    fn sample_track() -> Track {
        Track {
            id: "/music/test.flac".to_owned(),
            title: "Test Track".to_owned(),
            artist: "Test Artist".to_owned(),
            album: "Test Album".to_owned(),
            duration: 210.0,
            file_path: "/music/test.flac".to_owned(),
            track_number: 1,
            disc_number: 1,
            codec: "FLAC".to_owned(),
            sample_rate: 96_000,
            bits_per_sample: 24,
            channels: 2,
            bitrate_kbps: 2816,
            cover_thumb_path: None,
            cover_full_path: None,
        }
    }

    #[test]
    fn quality_info_falls_back_to_track_metadata_at_cold_start() {
        let track = sample_track();
        let path = AudioPath {
            input: None,
            output: None,
        };
        let info = build_quality_info(Some(&track), &path, BitPerfectKind::Unknown, false, "")
            .expect("cold-start track should produce quality info");
        assert_eq!(info.spec, "FLAC · 96 KHZ · 24-BIT · 2816 KBPS");
        assert_eq!(info.status_label, "SHARED OUTPUT");
        assert!(!info.is_perfect);
        assert!(info.tooltip.contains("Shared Output"));
    }

    #[test]
    fn quality_info_maps_all_output_modes_explicitly() {
        let track = sample_track();
        let path = AudioPath {
            input: Some(AudioFormat {
                format: "s24".to_owned(),
                rate: 96_000,
                channels: 2,
            }),
            output: Some(AudioFormat {
                format: "s32".to_owned(),
                rate: 96_000,
                channels: 2,
            }),
        };

        let perfect = build_quality_info(
            Some(&track),
            &path,
            BitPerfectKind::Perfect,
            true,
            "BIT-PERFECT // 96 KHZ",
        )
        .unwrap();
        assert_eq!(perfect.status_label, "BIT-PERFECT");
        assert!(perfect.is_perfect);

        let not_perfect = build_quality_info(
            Some(&track),
            &path,
            BitPerfectKind::NotPerfect,
            true,
            "NOT BIT-PERFECT // RESAMPLED",
        )
        .unwrap();
        assert_eq!(not_perfect.status_label, "NOT BIT-PERFECT");

        let direct_lossy =
            build_quality_info(Some(&track), &path, BitPerfectKind::Direct, true, "").unwrap();
        assert_eq!(direct_lossy.status_label, "DIRECT OUTPUT");

        let shared =
            build_quality_info(Some(&track), &path, BitPerfectKind::Unknown, false, "").unwrap();
        assert_eq!(shared.status_label, "SHARED OUTPUT");
    }

    #[test]
    fn fs_layout_aligns_unified_block_heights_across_viewports() {
        for (w, h) in [(820.0, 488.0), (1120.0, 688.0), (1840.0, 968.0)] {
            let l = compute_fs_layout(Size::new(w, h));
            assert!(l.block_h >= 240.0);
            assert!(l.right_w >= 260.0);
            assert!(l.cover_size >= 120.0);
            assert!(l.block_h + l.gap + l.right_w <= w + 0.5);
        }
    }
}
