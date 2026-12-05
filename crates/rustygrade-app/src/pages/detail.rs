use iced::widget::{
    column, container, hover, responsive, row, scrollable, space, stack, text, text_input, tooltip,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Radians, Vector};
use std::time::Duration;

use super::DetailCtx;
use super::cards::{char_width_px, empty_state, fit, visible_row_range};
use super::rows::{disc_header, track_row};
use crate::motion::button;
use crate::covers_ui::{render_artist_cover, render_cover};
use crate::smooth_scroll::smooth_tracked;
use crate::views::{bold, orbit_tooltip};
use crate::app::DetailRows;
use crate::{App, DetailItem, Message, PlaylistView, icons, motion, theme};

/// Detail pages track their scroll offset in steps of this many px (`App::detail_scroll_y`).
pub const DETAIL_SCROLL_STEP: f32 = 32.0;

/// The header color of a page without a cover.
pub const NO_COVER_TINT: Color = Color::from_rgb(
    0x40 as f32 / 255.0,
    0x40 as f32 / 255.0,
    0x44 as f32 / 255.0,
);

/// Everything the detail page needs besides the track list.
pub struct DetailSpec<'a> {
    pub ctx: DetailCtx,
    pub chip: &'a str,
    pub title: String,
    pub artist: Option<String>,
    pub year: Option<i32>,
    pub quality: Option<&'a str>,
    pub cover: Option<&'a iced::widget::image::Handle>,
    pub tint: Color,
    pub show_cover_col: bool,
    pub extra: Option<Element<'a, Message>>,
    /// Clickable `(display_name, artist_key)` links shown in the album header.
    pub artist_links: Vec<(String, String)>,
    pub body: Option<Element<'a, Message>>,
    pub meta_text: Option<String>,
    pub is_liked_cover: bool,
    pub change_cover_artist: Option<String>,
    pub change_cover_playlist: Option<i64>,
    pub rename_playlist_id: Option<i64>,
    /// Album artist/year for the row menus, hoisted here so `track_row` does no per-row lookup.
    pub album_artist: Option<String>,
    pub album_year: i32,
}

pub fn detail_page<'a>(
    app: &'a App,
    spec: DetailSpec<'a>,
    detail_rows: DetailRows<'a>,
    accent: Color,
) -> Element<'a, Message> {
    let track_count = detail_rows.track_count;
    let tint = spec.tint;
    let tint_alpha = if spec.is_liked_cover {
        1.0
    } else {
        app.detail_tint_alpha()
    };
    let name_for_cover = spec.title.clone();
    let cover_radius = theme::t().radius.panel;

    let frame_offset = container(space::horizontal())
        .width(224)
        .height(224)
        .style(|_t| container::Style {
            border: Border {
                color: theme::t().line_strong,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });
    let cover_inner: Element<'a, Message> = if spec.is_liked_cover {
        container(icons::icon("heart", 72.0, theme::t().on_media))
            .width(222)
            .height(222)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_t| container::Style {
                border: Border {
                    radius: cover_radius.into(),
                    ..Border::default()
                },
                background: Some(Background::Gradient(
                    iced::gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_4 * 3.0))
                        .add_stop(0.0, Color::from_rgb8(0x45, 0x0A, 0xF5))
                        .add_stop(0.6, Color::from_rgb8(0x8E, 0x8E, 0xE5))
                        .add_stop(1.0, Color::from_rgb8(0xC4, 0xEF, 0xD9))
                        .into(),
                )),
                ..Default::default()
            })
            .into()
    } else if let Some(pid) = spec.change_cover_playlist {
        let base_cov = render_cover(spec.cover, 222.0, cover_radius, accent, &name_for_cover);
        let overlay_btn = button(
            container(
                column![
                    icons::icon("image", 32.0, theme::t().on_media),
                    text(theme::hud("CHANGE_IMG")).size(12).font(bold()).color(theme::t().on_media),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .width(222)
            .height(222)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .style(move |_t, _s| button::Style {
            background: Some(Background::Color(theme::with_alpha(theme::t().scrim, 0.6))),
            text_color: theme::t().on_media,
            border: Border {
                radius: cover_radius.into(),
                ..Border::default()
            },
            ..Default::default()
        })
        .on_press(Message::PickPlaylistCover(pid));
        match spec.cover {
            Some(c) => motion::hover_scope(
                Duration::from_millis(200),
                iced::widget::stack![base_cov, overlay_btn, motion::under_image(c.clone(), 222.0)],
            ),
            None => hover(base_cov, overlay_btn),
        }
    } else if let Some(artist_key) = spec.change_cover_artist {
        let base_cov = render_artist_cover(spec.cover, 222.0, cover_radius);
        let overlay_btn = button(
            container(
                column![
                    icons::icon("image", 32.0, theme::t().on_media),
                    text(theme::hud("CHANGE_IMG")).size(12).font(bold()).color(theme::t().on_media),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .width(222)
            .height(222)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .style(move |_t, _s| button::Style {
            background: Some(Background::Color(theme::with_alpha(theme::t().scrim, 0.6))),
            text_color: theme::t().on_media,
            border: Border {
                radius: cover_radius.into(),
                ..Border::default()
            },
            ..Default::default()
        })
        .on_press(Message::PickArtistCover(artist_key));
        match spec.cover {
            Some(c) => motion::hover_scope(
                Duration::from_millis(200),
                iced::widget::stack![base_cov, overlay_btn, motion::under_image(c.clone(), 222.0)],
            ),
            None => hover(base_cov, overlay_btn),
        }
    } else {
        render_cover(spec.cover, 222.0, cover_radius, accent, &name_for_cover)
    };

    let dot4 = |ax: Alignment, ay: Alignment| {
        container(
            container(space::horizontal())
                .width(4)
                .height(4)
                .style(theme::fill_style(theme::with_alpha(theme::t().on_media, 0.5))),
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
                color: theme::with_alpha(theme::t().on_media, 0.2),
                width: 0.5,
                radius: 0.0.into(),
            },
            ..Default::default()
        }),
    )
    .padding(8)
    .width(222)
    .height(222);

    let picture_border = Border {
        color: theme::t().text_subtle,
        width: theme::t().pick(1.0, 0.0),
        radius: cover_radius.into(),
    };
    let picture_inner: Element<'a, Message> = if theme::t().is_material() {
        cover_inner
    } else {
        stack![cover_inner, cover_reticle].width(222).height(222).into()
    };
    let picture = container(picture_inner).style(move |_t| container::Style {
        background: Some(Background::Color(theme::t().line_soft)),
        border: picture_border,
        ..Default::default()
    });
    let cover: Element<'a, Message> = if theme::t().is_material() {
        container(picture)
            .padding(Padding {
                top: 0.0,
                left: 0.0,
                right: 10.0,
                bottom: 10.0,
            })
            .width(232)
            .height(232)
            .into()
    } else {
        stack![
            container(frame_offset).padding(Padding {
                top: 8.0,
                left: 8.0,
                right: 0.0,
                bottom: 0.0
            }),
            container(picture).padding(Padding {
                top: 0.0,
                left: 0.0,
                right: 8.0,
                bottom: 8.0
            }),
        ]
        .width(232)
        .height(232)
        .into()
    };

    let title = theme::caps(&spec.title);
    let rename_pid = spec.rename_playlist_id;
    let title_el: Element<'a, Message> = if let Some(pid) = rename_pid
        && app.renaming_playlist == Some(pid)
    {
        container(
            row![
                container(
                    text_input(&theme::hud("PLAYLIST NAME..."), &app.rename_playlist_buf)
                        .id(app.rename_playlist_input_id.clone())
                        .style(theme::input_style)
                        .on_input(Message::RenamePlaylistInput)
                        .on_submit(Message::RenamePlaylistSubmit(pid))
                        .size(22)
                        .padding([10, 14])
                        .width(Length::Fill),
                )
                .width(Length::Fill)
                .max_width(340.0),
                button(text(theme::hud("SAVE")).size(theme::t().pick(12.0, 14.0)).font(bold()))
                    .padding([10, 18])
                    .style(theme::accent_button_style())
                    .on_press(Message::RenamePlaylistSubmit(pid)),
                button(icons::icon("x", 18.0, theme::t().text_dim))
                    .padding(10)
                    .style(theme::bare_button_style())
                    .on_press(Message::CancelRenamePlaylist),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(180.0))
        .align_y(Alignment::End)
        .into()
    } else {
        responsive(move |size| {
            let pencil_reserve = if rename_pid.is_some() { 46.0 } else { 0.0 };
            let avail_w = (size.width - pencil_reserve).max(120.0);
            let n = title.chars().count() as f32;
            let fits = |sz: f32, lines: f32| n * sz * 0.66 <= avail_w * lines;
            let (big, mid, small) = theme::t().pick((60.0, 46.0, 36.0), (45.0, 36.0, 28.0));
            let (sz, lines) = if fits(big, 2.0) {
                (big, 2.0)
            } else if fits(mid, 3.0) {
                (mid, 3.0)
            } else {
                (small, 3.0)
            };
            let heading = container(
                text(title.clone())
                    .size(sz)
                    .font(bold())
                    .color(theme::t().text_strong)
                    .line_height(iced::widget::text::LineHeight::Absolute((sz * 1.28).into())),
            )
            .max_height(sz * 1.28 * lines + 8.0)
            .clip(true);
            let content: Element<'_, Message> = if let Some(pid) = rename_pid {
                let edit_btn = orbit_tooltip(
                    button(icons::icon("pencil", 18.0, theme::t().text_dim))
                        .padding(8)
                        .style(theme::bare_button_style())
                        .on_press(Message::StartRenamePlaylist(pid)),
                    "RENAME PLAYLIST".to_owned(),
                    theme::t().warm,
                    tooltip::Position::Top,
                );
                row![heading, edit_btn]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            } else {
                heading.into()
            };
            container(content)
                .height(Length::Fill)
                .align_y(Alignment::End)
                .into()
        })
        .height(Length::Fixed(180.0))
        .into()
    };

    let dot = || {
        container(space::horizontal())
            .width(4)
            .height(4)
            .style(theme::fill_style(theme::t().text_mute))
    };
    let mut meta = row![].spacing(16).align_y(Alignment::Center);
    if !spec.artist_links.is_empty() {
        const BUDGET: f32 = 420.0;
        const SEP_W: f32 = 18.0;
        const MORE_W: f32 = 38.0;
        const MIN_ITEM_W: f32 = 72.0;

        let count = spec.artist_links.len();
        let widths: Vec<f32> = spec
            .artist_links
            .iter()
            .map(|(name, _)| name.chars().map(|c| char_width_px(c, 14.0)).sum::<f32>())
            .collect();
        let raw_total: f32 =
            widths.iter().sum::<f32>() + count.saturating_sub(1) as f32 * SEP_W;

        let mut links = row![icons::icon("user", 15.0, theme::t().text_strong)]
            .spacing(6)
            .align_y(Alignment::Center);
        if raw_total <= BUDGET {
            for (i, (name, key)) in spec.artist_links.into_iter().enumerate() {
                if i > 0 {
                    links = links.push(text("·").size(14).color(theme::t().text_mute));
                }
                links = links.push(
                    button(text(name).size(14))
                        .padding(0)
                        .style(crate::views::link_style(theme::t().text_strong))
                        .on_press(Message::OpenArtist(key)),
                );
            }
        } else {
            // Fit as many clickable artists as fit inside `BUDGET` without pushing year/quality off-screen.
            let max_shown = (((BUDGET - MORE_W + SEP_W) / (MIN_ITEM_W + SEP_W)).floor() as usize)
                .clamp(1, count);
            let show_all = max_shown == count
                && (count as f32 * MIN_ITEM_W + count.saturating_sub(1) as f32 * SEP_W) <= BUDGET;
            let shown = if show_all { count } else { max_shown.min(count.saturating_sub(1)).max(1) };
            let remaining = count - shown;
            let avail = (BUDGET
                - shown.saturating_sub(1) as f32 * SEP_W
                - if remaining > 0 { SEP_W + MORE_W } else { 0.0 })
            .max(MIN_ITEM_W);
            let per_max = avail / shown as f32;
            for (i, (name, key)) in spec.artist_links.into_iter().take(shown).enumerate() {
                if i > 0 {
                    links = links.push(text("·").size(14).color(theme::t().text_mute));
                }
                links = links.push(
                    button(text(fit(&name, per_max, 14.0).into_owned()).size(14))
                        .padding(0)
                        .style(crate::views::link_style(theme::t().text_strong))
                        .on_press(Message::OpenArtist(key)),
                );
            }
            if remaining > 0 {
                links = links
                    .push(text("·").size(14).color(theme::t().text_mute))
                    .push(text(format!("+{remaining}")).size(13).color(theme::t().text_mute));
            }
        }
        meta = meta.push(links);
    } else if let Some(a) = &spec.artist {
        let label = row![
            icons::icon("user", 15.0, theme::t().text_strong),
            text(fit(a, 420.0, 14.0).into_owned()).size(14),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        meta = meta.push(container(label).style(|_t| container::Style {
            text_color: Some(theme::t().text_strong),
            ..Default::default()
        }));
    }
    if let Some(y) = spec.year.filter(|y| *y > 0) {
        meta = meta
            .push(dot())
            .push(text(y.to_string()).size(14).color(theme::t().text_dim));
    }
    if let Some(q) = spec.quality {
        meta = meta
            .push(dot())
            .push(text(q).size(14).color(theme::t().text_dim));
    }
    if let Some(m) = &spec.meta_text {
        meta = meta.push(
            text(m.clone())
                .size(14)
                .font(bold())
                .color(theme::t().text_strong),
        );
    }

    let rule = container(space::horizontal())
        .width(192)
        .height(3)
        .style(theme::tricolor_stripe_style);
    let chip_row = row![
        container(
            text(theme::hud(spec.chip).into_owned())
                .size(theme::t().pick(11.0, 12.0))
                .font(bold())
                .color(theme::t().positive),
        )
        .padding(Padding {
            top: 4.0,
            right: 10.0,
            bottom: 2.0,
            left: 10.0
        })
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::with_alpha(theme::t().positive, 0.10))),
            border: theme::surface_border(theme::t().positive, theme::t().radius.tag),
            ..Default::default()
        }),
        container(
            container(space::horizontal())
                .height(1)
                .width(Length::Fill)
                .style(theme::fill_style(theme::t().line)),
        )
        .width(Length::Fill)
        .padding([0, 12]),
        text(crate::views::fmt_tracks(track_count))
            .size(theme::t().pick(12.0, 14.0))
            .color(theme::t().active),
    ]
    .align_y(Alignment::Center);
    let mut head_text = column![chip_row, title_el].spacing(10).width(Length::Fill);
    if !theme::t().is_material() {
        head_text = head_text.push(rule);
    }
    head_text = head_text.push(meta);

    let has_tracks = track_count > 0;
    let play = button(
        container(icons::icon("play", 24.0, theme::t().on_primary))
            .width(64)
            .height(52)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .padding(0)
    .style(|_t, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered => theme::t().primary_hover,
            button::Status::Pressed => {
                theme::t().pick(theme::t().primary, theme::t().primary_pressed)
            }
            _ => theme::t().primary,
        })),
        text_color: theme::t().on_primary,
        border: Border {
            radius: theme::t().radius.control.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .on_press_maybe(has_tracks.then(|| Message::PlayDetail(spec.ctx.clone(), None)));
    let mut actions = row![
        play,
        crate::views::orbit_tooltip(
            button(icons::icon("shuffle", 26.0, theme::t().text_dim))
                .padding(8)
                .style(theme::bare_button_style())
                .on_press_maybe(has_tracks.then(|| Message::ShuffleDetail(spec.ctx.clone()))),
            "SHUFFLE PLAY".to_owned(),
            theme::t().positive,
            iced::widget::tooltip::Position::Bottom,
        ),
        crate::views::orbit_tooltip(
            button(icons::icon("listmusic", 26.0, theme::t().text_dim))
                .padding(8)
                .style(theme::bare_button_style())
                .on_press_maybe(has_tracks.then(|| Message::QueueDetail(spec.ctx.clone()))),
            "ADD TO QUEUE".to_owned(),
            theme::t().positive,
            iced::widget::tooltip::Position::Bottom,
        ),
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    if let Some(extra) = spec.extra {
        actions = actions.push(extra);
    }

    let back_dim = theme::with_alpha(theme::t().text_strong, 0.65);
    let back = motion::hover_scope(
        Duration::from_millis(200),
        button(motion::scale_on(
            motion::Trigger::Press,
            0.96,
            100,
            row![
                motion::hover_icon(
                    icons::handle("arrowleft"),
                    17.0,
                    back_dim,
                    theme::t().text_strong,
                    150,
                    Vector::new(-3.0, 0.0)
                ),
                motion::hover_text_color(
                    back_dim,
                    theme::t().text_strong,
                    150,
                    text(theme::hud(app.back_label()))
                        .size(theme::t().pick(13.0, 14.0))
                        .font(bold())
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ))
        .padding([7, 10])
        .style(theme::bare_button_style())
        .on_press(Message::Back),
    );

    // A dark cover's tint at full strength would swallow dark text on a light page.
    let header_tint = if theme::t().dark { 0.55 } else { 0.22 };
    let header = container(
        column![
            container(back).padding([10, 24]),
            container(row![cover, head_text].spacing(32).align_y(Alignment::End)).padding([8, 32]),
            container(actions).padding([8, 32]),
        ]
        .spacing(8),
    )
    .width(Length::Fill)
    .style(move |_t| container::Style {
        background: Some(Background::Gradient(
            iced::gradient::Linear::new(Radians(std::f32::consts::PI))
                .add_stop(0.0, theme::with_alpha(tint, header_tint * tint_alpha))
                .add_stop(1.0, theme::t().surface)
                .into(),
        )),
        border: Border {
            radius: iced::border::top(theme::t().radius.panel),
            ..Border::default()
        },
        ..Default::default()
    });

    let mut head_cols = row![
        space::horizontal().width(2),
        container(
            text("#")
                .size(theme::t().pick(12.0, 13.0))
                .color(theme::t().text_mute)
        )
        .width(48)
        .align_x(Alignment::Center)
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if spec.show_cover_col {
        head_cols = head_cols.push(space::horizontal().width(42));
    }
    head_cols = head_cols
        .push(
            text(theme::t().pick(
                theme::hud("OPERATION_LOG"),
                std::borrow::Cow::Borrowed("Track"),
            ))
            .size(theme::t().pick(12.0, 13.0))
            .color(theme::t().text_mute)
            .width(Length::Fill),
        )
        .push(space::horizontal().width(58))
        .push(
            container(
                text(theme::hud("DURATION"))
                    .size(theme::t().pick(12.0, 13.0))
                    .color(theme::t().text_mute),
            )
            .width(76)
            .align_x(Alignment::Center),
        );
    let columns = container(head_cols)
        .padding([8, 0])
        .style(|_t| container::Style {
            border: theme::surface_border(theme::t().line, 0.0),
            ..Default::default()
        });

    let removable = match &spec.ctx {
        DetailCtx::Playlist(PlaylistView::Custom(id)) => Some(*id),
        _ => None,
    };
    // Only a virtualized list reads `detail_scroll_y` while it scrolls.
    let mut virtualized = false;
    let body: Element<'a, Message> = if let Some(body) = spec.body {
        body
    } else if track_count == 0 || detail_rows.indices.is_empty() {
        empty_state("NO DATA FOUND", "ADD TRACKS TO POPULATE")
    } else {
        let multi_disc = detail_rows.multi_disc;
        let items = detail_rows.items;

        const ROW_STRIDE: f32 = super::TRACK_ROW_STRIDE;
        let virtualize = detail_rows.indices.len() > 80;
        virtualized = virtualize;
        let range = if virtualize {
            let list_scroll = (app.detail_scroll_y - 320.0).max(0.0);
            visible_row_range(
                list_scroll,
                (app.window_size.height - 160.0).max(240.0),
                ROW_STRIDE,
                items.len(),
                6,
            )
        } else {
            0..items.len()
        };
        let mut row_elements: Vec<Element<'a, Message>> = Vec::with_capacity(range.len());
        for item in &items[range.clone()] {
            match *item {
                DetailItem::Disc(d) => row_elements.push(disc_header(d)),
                DetailItem::Track(i) => {
                    let Some(&(aidx, tidx)) = detail_rows.indices.get(i) else {
                        continue;
                    };
                    let Some(track) = app.track_at(aidx, tidx) else {
                        continue;
                    };
                    let play = Message::PlayDetail(spec.ctx.clone(), Some(i));
                    row_elements.push(track_row(
                        app,
                        track,
                        i + 1,
                        spec.album_artist.as_deref(),
                        spec.album_year,
                        spec.show_cover_col,
                        removable,
                        play,
                        accent,
                    ));
                }
            }
        }
        let mut list_col = column![];
        if virtualize && range.start > 0 {
            list_col = list_col.push(space::vertical().height(range.start as f32 * ROW_STRIDE));
        }
        if !multi_disc && app.can_reorder(&spec.ctx) {
            let ghost = app
                .reorder_lift
                .as_ref()
                .filter(|(ctx, from, _)| {
                    *ctx == spec.ctx && *from < detail_rows.indices.len()
                })
                .and_then(|(_, from, _)| {
                    let &(aidx, tidx) = detail_rows.indices.get(*from)?;
                    let track = app.track_at(aidx, tidx)?;
                    Some(track_row(
                        app,
                        track,
                        from + 1,
                        spec.album_artist.as_deref(),
                        spec.album_year,
                        spec.show_cover_col,
                        removable,
                        Message::Noop,
                        accent,
                    ))
                });
            let lift_ctx = spec.ctx.clone();
            list_col = list_col.push(crate::reorder::list(
                row_elements,
                range.start,
                items.len(),
                ghost,
                accent,
                crate::reorder::Callbacks {
                    on_lift: Box::new(move |i| Message::ReorderLift(lift_ctx.clone(), i)),
                    on_drop: Box::new(Message::ReorderDrop),
                    on_edge: Box::new(Message::ReorderEdge),
                },
            ));
        } else {
            list_col = list_col.push(column(row_elements).spacing(crate::reorder::SPACING));
        }
        if virtualize && range.end < items.len() {
            list_col = list_col.push(
                space::vertical()
                    .height(((items.len() - range.end) as f32 * ROW_STRIDE - 2.0).max(0.0)),
            );
        }
        column![columns, list_col].spacing(8).into()
    };

    let scroll = scrollable(
        column![
            header,
            container(body).padding(Padding {
                top: 16.0,
                right: 32.0,
                bottom: 40.0,
                left: 32.0,
            }),
        ]
        .width(Length::Fill),
    )
    .style(theme::scroll_style)
    .id(app.detail_scroll_id.clone());

    container(motion::enter(
        "detail",
        motion::EnterSpec::new(
            200,
            motion::Ease::Linear,
            0.0,
            motion::Fade::Cover(theme::t().surface),
        ),
        smooth_tracked(
            scroll,
            // A short list builds every row anyway: report only where the page came to rest.
            if virtualized { DETAIL_SCROLL_STEP } else { f32::MAX },
            Message::DetailScrolled,
        ),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().surface)),
        border: theme::surface_border(theme::t().line_soft, theme::t().radius.panel),
        ..Default::default()
    })
    .into()
}
