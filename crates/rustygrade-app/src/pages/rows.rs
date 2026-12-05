use iced::widget::text::Wrapping;
use iced::widget::{column, container, hover, row, space, text};
use iced::{Alignment, Color, Element, Length, Padding};
use rustygrade_core::Track;

use super::{fit, fit_owned};
use crate::motion::button;
use crate::covers_ui::render_cover;
use crate::views::bold;
use crate::{App, Message, context_menu, format_mm_ss, icons, reorder, theme};

fn mini_eq_glyph<'a>(color: Color) -> Element<'a, Message> {
    row![
        container(space::horizontal())
            .width(2)
            .height(7)
            .style(theme::fill_style(color)),
        container(space::horizontal())
            .width(2)
            .height(12)
            .style(theme::fill_style(color)),
        container(space::horizontal())
            .width(2)
            .height(9)
            .style(theme::fill_style(color)),
    ]
    .spacing(2)
    .align_y(Alignment::End)
    .into()
}

pub(super) fn disc_header<'a>(disc: i32) -> Element<'a, Message> {
    row![
        icons::icon("disc", 16.0, theme::t().text_subtle),
        text(theme::hud(format!("DISC {disc}")).into_owned())
            .size(13)
            .font(bold())
            .color(theme::t().text_soft),
        container(space::horizontal())
            .width(Length::Fill)
            .height(1)
            .style(theme::fill_style(theme::t().line_soft)),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 18.0,
        right: 0.0,
        bottom: 8.0,
        left: 0.0,
    })
    .into()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn track_row<'a>(
    app: &'a App,
    track: &'a Track,
    number: usize,
    album_artist: Option<&str>,
    album_year: i32,
    show_cover: bool,
    removable_playlist: Option<i64>,
    play: Message,
    accent: Color,
) -> Element<'a, Message> {
    let _span = tracing::trace_span!("track_row").entered();
    let active = app
        .current_track
        .as_ref()
        .is_some_and(|cur| cur.id == track.id);
    let is_liked = app.liked_set.contains(&track.id);

    let number_cell: Element<'a, Message> = if active {
        mini_eq_glyph(accent)
    } else {
        text(format!("{number:02}"))
            .size(15)
            .color(theme::t().text_mute)
            .into()
    };

    let edge = container(space::horizontal())
        .width(2)
        .height(42)
        .style(theme::fill_style(if active && !theme::t().is_material() {
            accent
        } else {
            Color::TRANSPARENT
        }));

    let mut body = row![
        edge,
        container(number_cell).width(48).align_x(Alignment::Center),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    if show_cover {
        let cover = app.covers.get_first(&[
            track.cover_thumb_path.as_deref(),
            track.cover_full_path.as_deref(),
        ]);
        body = body.push(render_cover(cover, 42.0, theme::t().radius.cover, accent, &track.title));
    }

    // Reserve a single aligned 58 px action zone (`heart` [26] + spacing [4] + `more` [28])
    // before the 76 px duration column so hover controls appear without shifting the heart.
    let static_heart: Element<'a, Message> = if is_liked {
        container(icons::icon("heartfilled", 16.0, theme::t().warm))
            .width(26)
            .align_x(Alignment::Center)
            .into()
    } else {
        space::horizontal().width(26).into()
    };

    // Secondary text of the active row sits on Material's container fill.
    let muted = if active {
        theme::t().pick(theme::t().text_mute, theme::t().on_active_container)
    } else {
        theme::t().text_mute
    };
    body = body
        .push(
            column![
                text(fit(&track.title, 760.0, 15.0).into_owned())
                    .size(15)
                    .font(bold())
                    .color(if active { accent } else { theme::t().text })
                    .wrapping(Wrapping::None),
                text(fit_owned(theme::caps(&track.artist), 760.0, 12.0))
                    .size(12)
                    .color(muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(3)
            .width(Length::Fill),
        )
        .push(container(static_heart).width(58).align_x(Alignment::Start))
        .push(
            container(
                text(format_mm_ss(track.duration))
                    .size(13)
                    .color(muted),
            )
            .width(76)
            .align_x(Alignment::Center),
        );

    let base_btn = button(container(body).padding([10, 0]))
        .width(Length::Fill)
        .padding(0)
        .style(theme::nav_item_style(active, accent))
        .on_press(play);

    let track_id_like = track.id.clone();
    // The menu closures borrow the track and clone it only when a menu actually opens: building
    // each visible row used to clone the whole `Track` twice.
    let album_artist: std::rc::Rc<str> = album_artist.unwrap_or_default().into();
    let aa_for_rclick = album_artist.clone();

    let heart_btn = reorder::no_drag(
        button(icons::icon(
            if is_liked { "heartfilled" } else { "heart" },
            16.0,
            if is_liked {
                theme::t().warm
            } else {
                theme::t().text_dim
            },
        ))
        .padding(5)
        .style(theme::bare_button_style())
        .on_press(Message::ToggleLike(track_id_like)),
    );
    let more_btn = reorder::no_drag(context_menu::left_trigger(
        button(icons::icon("more", 18.0, theme::t().text_dim))
            .padding(5)
            .style(theme::bare_button_style())
            .on_press(Message::Noop),
        move |pos| Message::OpenTrackMenu {
            track: track.clone(),
            album_artist: album_artist.to_string(),
            album_year,
            removable_playlist,
            pos,
        },
    ));

    let hover_controls = container(
        row![heart_btn, more_btn]
            .spacing(4)
            .width(58)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::End)
    .align_y(Alignment::Center)
    .padding(Padding::ZERO.right(88.0));

    let row_hovered = hover(base_btn, hover_controls);
    context_menu::trigger(row_hovered, move |pos| Message::OpenTrackMenu {
        track: track.clone(),
        album_artist: aa_for_rclick.to_string(),
        album_year,
        removable_playlist,
        pos,
    })
}
