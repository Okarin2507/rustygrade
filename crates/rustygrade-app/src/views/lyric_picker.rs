use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Background, Element, Length, Padding};

use super::bold;
use super::widgets::{orbit_tooltip, tag_chip};
use crate::motion::button;
use crate::lyrics_fetch::{LyricPicker, Service, SourceState};
use crate::smooth_scroll::smooth;
use crate::{App, Message, dialogs, pages, theme};

pub(super) fn lyric_picker_modal<'a>(app: &'a App, p: &'a LyricPicker) -> Element<'a, Message> {
    let field_label =
        |label: &'static str| {
        text(theme::hud(label))
            .size(theme::t().pick(9.0, 11.0))
            .font(bold())
            .color(theme::t().text_mute)
    };
    let busy = p.saving_lrc;
    let searching = p.is_searching();

    let input = |value: &str, on: fn(String) -> Message| {
        let t = text_input(&theme::hud(""), value)
            .size(12)
            .padding([8, 10])
            .style(theme::input_style)
            .width(Length::Fill);
        if busy {
            t
        } else {
            t.on_input(on).on_submit(Message::LyricPickerSearch)
        }
    };

    let search_btn = button(text(theme::hud("SEARCH")).size(10).font(bold()).color(theme::t().text))
        .padding(Padding {
            top: 9.5,
            right: 14.0,
            bottom: 8.5,
            left: 14.0,
        })
        .style(|_t, st| button::Style {
            background: Some(Background::Color(
                if matches!(st, button::Status::Hovered) {
                    theme::t().hover
                } else {
                    theme::t().surface_deep
                },
            )),
            border: theme::control_border(theme::t().line, theme::t().radius.control),
            text_color: theme::t().text,
            ..Default::default()
        })
        .on_press_maybe((!busy && !searching).then_some(Message::LyricPickerSearch));

    let query_row = row![
        column![field_label("TITLE"), input(&p.title, Message::LyricPickerTitle)]
            .spacing(4)
            .width(Length::FillPortion(3)),
        column![field_label("ARTIST"), input(&p.artist, Message::LyricPickerArtist)]
            .spacing(4)
            .width(Length::FillPortion(2)),
        column![field_label("ALBUM"), input(&p.album, Message::LyricPickerAlbum)]
            .spacing(4)
            .width(Length::FillPortion(2)),
        search_btn,
    ]
    .spacing(10)
    .align_y(Alignment::End);

    let mut status_items: Vec<Element<'_, Message>> = Vec::new();
    for (idx, (service, color)) in [
        (Service::Lrclib, theme::t().positive),
        (Service::Netease, theme::t().warm),
        (Service::Kugou, theme::t().active),
        (Service::LyricsOvh, theme::t().starlight),
    ]
    .into_iter()
    .enumerate()
    {
        let tag = if idx == 0 {
            format!("> {}", service.label())
        } else {
            format!("// {}", service.label())
        };
        let state_txt = match p.source_state(service) {
            Some(SourceState::Searching) => theme::hud("SEARCHING...").into_owned(),
            Some(SourceState::Done(n)) => theme::hud(format!("{n} FOUND")).into_owned(),
            Some(SourceState::Failed(err)) => err.clone(),
            None => theme::hud("IDLE").into_owned(),
        };
        status_items.push(
            text(tag)
                .size(theme::t().pick(9.0, 11.0))
                .font(bold())
                .color(color)
                .into(),
        );
        status_items.push(
            text(state_txt)
                .size(theme::t().pick(9.0, 11.0))
                .color(theme::t().text_dim)
                .into(),
        );
    }
    let status = row(status_items)
        .spacing(6)
        .align_y(Alignment::Center)
        .wrap()
        .vertical_spacing(4);

    let body_h = (app.window_size.height - 270.0).clamp(240.0, 360.0);

    let left_list: Element<'_, Message> = if p.items.is_empty() {
        let (title, sub): (String, String) = if searching {
            (
                theme::hud("QUERYING_LYRICS_APIS...").into_owned(),
                theme::t()
                    .pick("LRCLIB // NETEASE // KUGOU // LYRICS.OVH", "LRCLIB · NetEase · KuGou · Lyrics.ovh")
                    .to_owned(),
            )
        } else if let Some(err) = &p.error {
            (err.clone(), theme::hud("EDIT THE QUERY AND SEARCH AGAIN").into_owned())
        } else {
            (
                theme::hud("NO LYRICS FOUND").into_owned(),
                theme::hud("EDIT TITLE / ARTIST AND SEARCH AGAIN").into_owned(),
            )
        };
        container(
            column![
                text(title)
                    .size(11)
                    .font(bold())
                    .color(if searching { theme::t().positive } else { theme::t().text_dim }),
                text(sub)
                    .size(theme::t().pick(9.0, 11.0))
                    .color(theme::t().text_mute),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    } else {
        let cards: Vec<Element<'_, Message>> = p
            .items
            .iter()
            .map(|c| {
                let selected = p.selected_id.as_deref() == Some(c.id.as_str());
                let synced = c.is_synced();
                let mut chips = row![
                    tag_chip(
                        if synced { "SYNCED" } else { "PLAIN" },
                        if synced { theme::t().positive } else { theme::t().active },
                    ),
                    tag_chip(
                        c.source,
                        match c.source {
                            "LRCLIB" => theme::t().positive,
                            "NETEASE" => theme::t().warm,
                            "KUGOU" => theme::t().active,
                            _ => theme::t().starlight,
                        },
                    ),
                ]
                .spacing(4)
                .align_y(Alignment::Center);
                if c.best {
                    chips = chips.push(tag_chip("BEST MATCH", theme::t().warm));
                }
                if let Some(dur) = c.duration_s {
                    chips = chips
                        .push(space::horizontal())
                        .push(text(crate::format_mm_ss(dur)).size(9).color(theme::t().text_dim));
                }
                let sub = if c.album.is_empty() {
                    c.artist.clone()
                } else if c.artist.is_empty() {
                    c.album.clone()
                } else {
                    format!("{} · {}", c.artist, c.album)
                };
                let content = column![
                    chips,
                    text(pages::fit(&c.title, 240.0, 11.0).into_owned())
                        .size(11)
                        .font(bold())
                        .color(theme::t().text)
                        .wrapping(Wrapping::None),
                    text(pages::fit(&sub, 240.0, 9.5).into_owned())
                        .size(9)
                        .color(theme::t().text_mute)
                        .wrapping(Wrapping::None),
                ]
                .spacing(4);

                button(content)
                    .padding([8, 10])
                    .width(Length::Fill)
                    .style(theme::album_card_style(selected))
                    .on_press_maybe((!busy).then(|| Message::LyricPickerSelect(c.id.clone())))
                    .into()
            })
            .collect();

        smooth(
            scrollable(column(cards).spacing(6))
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(6)
                        .scroller_width(6)
                        .spacing(4),
                ))
                .height(Length::Fill)
                .style(theme::scroll_style),
        )
    };

    let left_box = container(left_list)
        .width(Length::Fixed(276.0))
        .height(Length::Fixed(body_h))
        .padding(8)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().surface_deep)),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        });

    let right_preview: Element<'_, Message> = if let Some(cand) = p.selected() {
        let txt = cand.best_text().unwrap_or("");
        smooth(
            scrollable(
                container(
                    text(txt)
                        .size(12)
                        .color(theme::t().text_soft)
                        .wrapping(Wrapping::WordOrGlyph),
                )
                .width(Length::Fill)
                .padding([2, 6]),
            )
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(6)
                    .scroller_width(6)
                    .spacing(4),
            ))
            .height(Length::Fill)
            .style(theme::scroll_style),
        )
    } else {
        container(
            text(theme::hud(if searching {
                "WAITING FOR LYRIC PREVIEW..."
            } else {
                "SELECT A CANDIDATE TO PREVIEW LYRICS"
            }))
            .size(11)
            .color(theme::t().text_mute),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    };

    let right_box = container(right_preview)
        .width(Length::Fill)
        .height(Length::Fixed(body_h))
        .padding(10)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().surface_deep)),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        });

    let body = column![query_row, status, row![left_box, right_box].spacing(10)]
        .spacing(12)
        .width(Length::Fill)
        .into();

    let selected_cand = p.selected();
    let can_apply = !busy && selected_cand.and_then(|c| c.best_text()).is_some();

    let left_status: Element<'_, Message> = if busy {
        text(theme::hud("WRITING_.LRC..."))
            .size(10)
            .font(bold())
            .color(theme::t().positive)
            .into()
    } else if let Some(c) = selected_cand {
        let kind = theme::hud(if c.is_synced() { "SYNCED" } else { "PLAIN" });
        let line_count = c.best_text().map_or(0, |t| t.lines().count());
        text(format!("{} // {} ({} LINES)", c.source, kind, line_count))
            .size(10)
            .color(theme::t().text_dim)
            .into()
    } else if let Some(err) = &p.error {
        text(err.as_str()).size(10).color(theme::t().warm).into()
    } else {
        space::horizontal().into()
    };

    let cancel_btn = button(text(theme::hud("CANCEL")).size(12).color(theme::t().text_dim))
        .padding([8, 12])
        .style(theme::bare_button_style())
        .on_press_maybe((!busy).then_some(Message::LyricPickerClose));

    let save_lrc_btn = orbit_tooltip(
        button(text(theme::hud("SAVE .LRC")).size(11).font(bold()))
            .padding([8, 14])
            .style(theme::ghost_button_style(false))
            .on_press_maybe(can_apply.then_some(Message::LyricPickerSaveLrc)),
        "Writes a sidecar .lrc file right next to the audio file immediately.".to_owned(),
        theme::t().positive,
        iced::widget::tooltip::Position::Top,
    );

    let embed_btn = orbit_tooltip(
        button(text(theme::hud("EMBED ON SAVE")).size(11).font(bold()))
            .padding([8, 16])
            .style(theme::accent_button_style())
            .on_press_maybe(can_apply.then_some(Message::LyricPickerStageEmbed)),
        "Stages these lyrics in EDIT_TAGS to be embedded into the audio file when you click SAVE."
            .to_owned(),
        theme::t().active,
        iced::widget::tooltip::Position::Top,
    );

    let footer = row![left_status, space::horizontal(), cancel_btn, save_lrc_btn, embed_btn]
        .spacing(10)
        .align_y(Alignment::Center)
        .into();

    dialogs::modal_frame_sized(
        dialogs::ModalChrome {
            title: "LYRIC_SEARCH",
            dot_color: theme::t().positive,
            corner_color: theme::t().positive,
            width: (app.window_size.width - 48.0).clamp(420.0, 740.0),
            header_right: Some(
                text(theme::hud(format!("{} RESULTS", p.items.len())))
                    .size(10)
                    .color(theme::t().text_mute)
                    .into(),
            ),
        },
        body,
        footer,
        (!busy).then_some(Message::LyricPickerClose),
    )
}
