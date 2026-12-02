use iced::widget::{column, container, image, row, space, text, text_input};
use iced::{Alignment, Background, Element, Length};

use super::bold;
use crate::motion::button;
use crate::{App, Message, TagDraft, TagField, dialogs, icons, pages, theme};

fn tag_input<'a>(
    placeholder: &str,
    value: &str,
    field: TagField,
    editable: bool,
) -> Element<'a, Message> {
    let ti = text_input(placeholder, value)
        .size(12)
        .padding([8, 10])
        .style(theme::input_style)
        .width(Length::Fill);
    if editable {
        ti.on_input(move |s| Message::SetTagField(field, s))
            .on_submit(Message::SaveTrackTags)
            .into()
    } else {
        ti.into()
    }
}

pub(super) fn tag_editor_modal<'a>(app: &'a App, draft: &'a TagDraft) -> Element<'a, Message> {
    let field_label =
        |label: &'static str| {
        text(theme::hud(label))
            .size(theme::t().pick(9.0, 11.0))
            .font(bold())
            .color(theme::t().text_mute)
    };
    let cover_handle = draft
        .cover_preview
        .as_deref()
        .and_then(|p| app.covers.get_first(&[Some(p)]));
    let cover_box: Element<'a, Message> = if let Some(h) = cover_handle {
        image(h.clone())
            .width(Length::Fixed(166.0))
            .height(Length::Fixed(166.0))
            .content_fit(iced::ContentFit::Cover)
            .into()
    } else {
        icons::icon("disc", 48.0, theme::t().line_strong)
    };
    let framed_cover = container(cover_box)
        .width(168)
        .height(168)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().line_soft)),
            border: theme::surface_border(theme::t().line_strong, theme::t().radius.cover),
            ..Default::default()
        });

    let outline_btn = |label: &'static str, msg: Option<Message>| {
        let b = button(
            text(theme::hud(label))
                .size(theme::t().pick(10.0, 12.0))
                .font(bold())
                .color(theme::t().text),
        )
            .padding([6, 8])
            .width(Length::Fill)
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
            });
        match msg {
            Some(m) => b.on_press(m),
            None => b,
        }
    };
    let idle = !draft.saving && draft.fetching.is_none();
    let editable = !draft.saving;
    let cover_btns = row![
        outline_btn("CHANGE", idle.then_some(Message::TagPickCover)),
        outline_btn("REMOVE", idle.then_some(Message::TagRemoveCover)),
    ]
    .spacing(8);
    let fetch_btn = outline_btn(
        if draft.fetching.is_some() {
            "SEARCHING..."
        } else {
            "FETCH ONLINE"
        },
        idle.then_some(Message::TagFetchCover),
    );

    let cover_note = if draft.fetching.is_some() {
        theme::hud("ITUNES / MUSICBRAINZ").into_owned()
    } else if let (Some(_), Some(src)) = (&draft.new_cover, draft.cover_source) {
        theme::hud(format!("FOUND ON {src}")).into_owned()
    } else if draft.new_cover.is_some() {
        theme::hud("NEW COVER SELECTED").into_owned()
    } else if draft.remove_cover {
        theme::hud("COVER WILL BE REMOVED").into_owned()
    } else {
        String::new()
    };
    let mut left_col = column![framed_cover, cover_btns, fetch_btn]
        .spacing(8)
        .width(168);
    if !cover_note.is_empty() {
        left_col = left_col.push(text(cover_note).size(theme::t().pick(9.0, 11.0)).color(theme::t().text_hint));
    }

    let mut fields = column![].spacing(4).width(Length::Fill);
    if draft.is_track {
        fields = fields
            .push(field_label("TITLE"))
            .push(tag_input("", &draft.title, TagField::Title, editable))
            .push(space::vertical().height(6))
            .push(field_label("ARTIST"))
            .push(tag_input("", &draft.artist, TagField::Artist, editable))
            .push(space::vertical().height(6));
    }
    fields = fields
        .push(field_label("ALBUM"))
        .push(tag_input("", &draft.album, TagField::Album, editable))
        .push(space::vertical().height(6))
        .push(field_label("ALBUM ARTIST"))
        .push(tag_input(
            &theme::hud("EMPTY: THE TRACK ARTISTS DECIDE"),
            &draft.album_artist,
            TagField::AlbumArtist,
            editable,
        ))
        .push(space::vertical().height(6));

    let mut num_row = row![
        column![
            field_label("YEAR"),
            tag_input("", &draft.year, TagField::Year, editable),
        ]
        .spacing(4)
        .width(Length::Fill),
    ]
    .spacing(12)
    .width(Length::Fill);
    if draft.is_track {
        num_row = num_row
            .push(
                column![
                    field_label("TRACK #"),
                    tag_input("", &draft.track, TagField::Track, editable),
                ]
                .spacing(4)
                .width(Length::Fill),
            )
            .push(
                column![
                    field_label("DISC #"),
                    tag_input("", &draft.disc, TagField::Disc, editable),
                ]
                .spacing(4)
                .width(Length::Fill),
            );
    }
    fields = fields.push(num_row);
    if draft.is_track {
        let lyric_info = draft.lyrics_status.as_ref().map_or_else(
            || theme::hud("LRCLIB / NETEASE / KUGOU / LYRICS.OVH").into_owned(),
            Clone::clone,
        );
        let lyric_col = if draft.pending_lyrics.is_some() {
            theme::t().active
        } else if draft.lyrics_status.is_some() {
            theme::t().positive
        } else {
            theme::t().text_hint
        };
        let mut lyric_actions = row![].spacing(6).align_y(Alignment::Center);
        if draft.pending_lyrics.is_some() {
            lyric_actions = lyric_actions.push(
                button(text(theme::hud("CLEAR")).size(theme::t().pick(9.0, 11.0)).font(bold()).color(theme::t().text_dim))
                    .padding([5, 8])
                    .style(theme::ghost_button_style(false))
                    .on_press_maybe(editable.then_some(Message::TagClearStagedLyrics)),
            );
        }
        lyric_actions = lyric_actions.push(
            button(
                row![
                    icons::icon("download", 12.0, theme::t().positive),
                    text(theme::hud("FETCH LYRICS")).size(10).font(bold()).color(theme::t().text),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::ghost_button_style(false))
            .on_press_maybe(idle.then_some(Message::TagFetchLyrics)),
        );
        let lyrics_box = container(
            row![
                column![
                    field_label("LYRICS"),
                    text(lyric_info).size(10).color(lyric_col),
                ]
                .spacing(2)
                .width(Length::Fill),
                lyric_actions,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().surface_deep)),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        });
        fields = fields
            .push(space::vertical().height(6))
            .push(lyrics_box);
    }
    fields = fields.push(space::vertical().height(8)).push(
        text(theme::hud("WRITTEN INTO THE FILES. ONLY CHANGED FIELDS ARE WRITTEN."))
            .size(theme::t().pick(9.0, 11.0))
            .color(theme::t().text_hint),
    );
    if let Some(status) = &app.tag_status {
        let (msg, col) = match status {
            Ok(s) => (s.as_str(), theme::t().positive),
            Err(e) => (e.as_str(), theme::t().warm),
        };
        fields = fields
            .push(space::vertical().height(6))
            .push(text(msg).size(10).color(col));
    }

    let body = row![left_col, fields]
        .spacing(24)
        .width(Length::Fill)
        .into();

    let saving_indicator: Element<'a, Message> = if draft.saving {
        text(theme::hud("WRITING_TAGS..."))
            .size(10)
            .font(bold())
            .color(theme::t().positive)
            .into()
    } else {
        space::horizontal().into()
    };

    let cancel_btn = button(text(theme::hud("CANCEL")).size(12).color(theme::t().text_dim))
        .padding([8, 14])
        .style(theme::bare_button_style())
        .on_press_maybe(editable.then_some(Message::CloseTagEditor));
    let save_btn = button(text(theme::hud("SAVE")).size(12).font(bold()))
        .padding([8, 16])
        .style(theme::accent_button_style())
        .on_press_maybe(editable.then_some(Message::SaveTrackTags));
    let footer = row![saving_indicator, space::horizontal(), cancel_btn, save_btn]
        .spacing(12)
        .align_y(Alignment::Center)
        .into();

    let header_right = text(pages::fit(&draft.target_label, 340.0, 10.0).into_owned())
        .size(10)
        .color(theme::t().text_mute)
        .into();

    dialogs::modal_frame_sized(
        dialogs::ModalChrome {
            title: if draft.is_track {
                "EDIT_TAGS"
            } else {
                "EDIT_ALBUM_TAGS"
            },
            dot_color: theme::t().warm,
            corner_color: theme::t().warm,
            width: (app.window_size.width - 48.0).clamp(360.0, 620.0),
            header_right: Some(header_right),
        },
        body,
        footer,
        editable.then_some(Message::CloseTagEditor),
    )
}
