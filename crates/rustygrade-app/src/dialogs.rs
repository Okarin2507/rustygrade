//! The original's modal dialogs: the WARNING confirm (missing files, deleting a playlist or smart playlist) and
//! BACKGROUND_PLAY, asked on the first close. Both use the same frame: a header strip with an orange square, the
//! body, a footer with CANCEL and a gold button, and an orange corner at the bottom right.

use std::path::PathBuf;

use iced::widget::{
    column, container, mouse_area, opaque, row, space, stack, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length};

use crate::motion::button;
use crate::theme;
use crate::views::bold;
use crate::{App, Message};

/// What a confirmed WARNING dialog does.
#[derive(Debug, Clone)]
pub enum ConfirmAction {
    /// Scan these roots again and drop the tracks whose files are gone.
    PruneMissing(Vec<PathBuf>),
    /// Delete a playlist and its unreferenced cover files.
    DeletePlaylist(i64),
    DeleteSmartPlaylist(i64),
    /// Delete the `(name, artist)` albums from `library.json`.
    DeleteAlbums(Vec<(String, String)>),
    /// Replace all collections (playlists, favorites, smart playlists) from a `.zip` backup.
    ReplaceCollectionsZip(PathBuf),
}

#[derive(Debug, Clone)]
pub struct ConfirmDialog {
    pub title: &'static str,
    /// "TARGET: " for one named item, "TARGETS: " for a count.
    pub target_label: &'static str,
    pub target: String,
    pub target_orange: bool,
    pub detail: Option<String>,
    pub note: &'static str,
    pub confirm: &'static str,
    pub action: ConfirmAction,
}

fn cancel_button<'a>(label: &'a str, msg: Message) -> Element<'a, Message> {
    button(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)).font(bold()))
        .padding([8, 16])
        .style(|_t, s| {
            let hover = matches!(s, button::Status::Hovered);
            button::Style {
                background: hover.then_some(Background::Color(
                    theme::t().pick(theme::t().line_soft, theme::t().hover),
                )),
                text_color: if hover {
                    theme::t().text_strong
                } else {
                    theme::t().text_subtle
                },
                border: theme::control_border(
                    if hover && !theme::t().is_material() {
                        theme::t().line_strong
                    } else {
                        Color::TRANSPARENT
                    },
                    theme::t().radius.control,
                ),
                ..Default::default()
            }
        })
        .on_press(msg)
        .into()
}

pub fn ok_button<'a>(label: &'a str, msg: Message) -> Element<'a, Message> {
    button(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)).font(bold()))
        .padding([8, 24])
        .style(|_t, s| button::Style {
            background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
                theme::t().pick(theme::t().text_strong, theme::t().primary_hover)
            } else {
                theme::t().pick(theme::t().active, theme::t().primary)
            })),
            text_color: theme::t().pick(theme::t().on_strong, theme::t().on_primary),
            border: Border {
                radius: theme::t().radius.control.into(),
                ..Border::default()
            },
            ..Default::default()
        })
        .on_press(msg)
        .into()
}

/// Chrome specification for [`modal_frame_sized`].
pub struct ModalChrome<'a> {
    pub title: &'a str,
    pub dot_color: Color,
    pub corner_color: Color,
    pub width: f32,
    pub header_right: Option<Element<'a, Message>>,
}

/// The shared modal: `chrome.width` px card centered over a dark backdrop. A click on the backdrop sends `dismiss`.
pub fn modal_frame_sized<'a>(
    chrome: ModalChrome<'a>,
    body: Element<'a, Message>,
    footer: Element<'a, Message>,
    dismiss: Option<Message>,
) -> Element<'a, Message> {
    let mut head_row = row![].spacing(8).align_y(Alignment::Center);
    if !theme::t().is_material() {
        head_row = head_row.push(
            container(space::horizontal())
                .width(8)
                .height(8)
                .style(theme::fill_style(chrome.dot_color)),
        );
    }
    head_row = head_row.push(
        text(theme::hud(chrome.title))
            .size(theme::t().pick(14.0, 16.0))
            .font(bold())
            .color(theme::t().text_strong),
    );
    if let Some(right) = chrome.header_right {
        head_row = head_row.push(space::horizontal()).push(right);
    }
    let head = container(head_row)
        .padding([12, 24])
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(
                theme::t().pick(theme::t().line_soft, Color::TRANSPARENT),
            )),
            border: theme::surface_border(theme::t().line, 0.0),
            ..Default::default()
        });
    let foot = container(footer)
        .padding(16)
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(
                theme::t().pick(theme::t().surface, Color::TRANSPARENT),
            )),
            border: theme::surface_border(theme::t().line, 0.0),
            ..Default::default()
        });
    let corner_color = chrome.corner_color;
    let corner = container(column![
        container(
            container(space::horizontal())
                .width(2)
                .height(10)
                .style(theme::fill_style(corner_color))
        )
        .width(12)
        .align_x(Alignment::End),
        container(space::horizontal())
            .width(12)
            .height(2)
            .style(theme::fill_style(corner_color)),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::End)
    .align_y(Alignment::End);
    let inner = column![head, container(body).padding(24).width(Length::Fill), foot];
    let card = container(if theme::t().is_material() {
        Element::from(inner)
    } else {
        stack![inner, corner].into()
    })
    .width(Length::Fixed(chrome.width))
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().raised)),
        border: theme::surface_border(theme::t().line_strong, theme::t().radius.dialog),
        text_color: Some(theme::t().text),
        ..Default::default()
    });
    // Border.backdrop[IsVisible=True]: the dim backdrop and the card fade in over 200 ms. The card's
    // fade is of its content over its own color (what lies under it varies).
    let card = crate::motion::enter(
        "modal-card",
        crate::motion::EnterSpec::new(
            200,
            crate::motion::Ease::Linear,
            0.0,
            crate::motion::Fade::Cover(theme::t().raised),
        ),
        card,
    );
    let backdrop = crate::motion::enter(
        "modal",
        crate::motion::EnterSpec::new(
            200,
            crate::motion::Ease::Linear,
            0.0,
            crate::motion::Fade::Scrim(theme::with_alpha(theme::t().scrim, theme::t().pick(0.8, 0.5))),
        ),
        container(opaque(card))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    );
    match dismiss {
        Some(msg) => opaque(mouse_area(backdrop).on_press(msg)),
        None => opaque(backdrop),
    }
}

/// The shared modal: 448 px card centered over a dark backdrop.
pub fn modal_frame<'a>(
    title: &'a str,
    body: Element<'a, Message>,
    footer: Element<'a, Message>,
    dismiss: Option<Message>,
) -> Element<'a, Message> {
    modal_frame_sized(
        ModalChrome {
            title,
            dot_color: theme::t().warm,
            corner_color: theme::t().warm,
            width: 448.0,
            header_right: None,
        },
        body,
        footer,
        dismiss,
    )
}

/// WARNING: ... with the target, optional detail block, an optional note, CANCEL and the confirm button.
pub fn confirm_view(d: &ConfirmDialog) -> Element<'_, Message> {
    let target_color = if d.target_orange {
        theme::t().warm
    } else {
        theme::t().text_strong
    };
    let mut body = column![
        row![
            text(theme::hud(d.target_label)).size(14).color(theme::t().text_soft),
            text(d.target.as_str())
                .size(14)
                .font(bold())
                .color(target_color),
        ]
        .wrap(),
    ]
    .spacing(4);
    if let Some(detail) = &d.detail {
        body = body.push(
            container(
                row![
                    container(space::horizontal())
                        .width(2)
                        .height(16)
                        .style(theme::fill_style(theme::t().warm)),
                    text(detail.as_str()).size(14).color(theme::t().text_strong),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([2, 0]),
        );
    }
    body = body.push(text(theme::hud(d.note)).size(14).color(theme::t().text_soft));
    let footer = row![
        space::horizontal(),
        cancel_button("CANCEL", Message::ConfirmCancel),
        ok_button(d.confirm, Message::ConfirmAccept),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();
    modal_frame(d.title, body.into(), footer, Some(Message::ConfirmCancel))
}

/// Blocking overlay shown while deleting albums from `library.json`.
pub fn deleting_overlay(turn: f32) -> Element<'static, Message> {
    use iced::widget::canvas::{self, Canvas, Path, Stroke};
    struct GoldRing(f32);
    impl<M> canvas::Program<M> for GoldRing {
        type State = ();
        fn draw(
            &self,
            _s: &(),
            renderer: &iced::Renderer,
            _t: &iced::Theme,
            bounds: iced::Rectangle,
            _c: iced::mouse::Cursor,
        ) -> Vec<canvas::Geometry> {
            let mut frame = canvas::Frame::new(renderer, bounds.size());
            let center = iced::Point::new(bounds.width / 2.0, bounds.height / 2.0);
            let r = bounds.width / 2.0 - 2.0;
            frame.stroke(
                &Path::circle(center, r),
                Stroke::default().with_color(theme::t().pick(theme::t().line, theme::t().media_line)).with_width(2.0),
            );
            let start = self.0 * std::f32::consts::TAU;
            let arc = Path::new(|p| {
                p.arc(canvas::path::Arc {
                    center,
                    radius: r,
                    start_angle: iced::Radians(start),
                    end_angle: iced::Radians(start + std::f32::consts::FRAC_PI_2),
                });
            });
            frame.stroke(
                &arc,
                Stroke::default().with_color(theme::t().media_active).with_width(2.0),
            );
            vec![frame.into_geometry()]
        }
    }
    let content = column![
        Canvas::new(GoldRing(turn)).width(48).height(48),
        text(theme::hud("DELETING_DATA...")).size(12).color(theme::t().media_active),
    ]
    .spacing(16)
    .align_x(Alignment::Center);
    opaque(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(|_t| container::Style {
                background: Some(Background::Color(theme::with_alpha(theme::t().scrim, 0.7))),
                ..Default::default()
            }),
    )
}

/// BACKGROUND_PLAY: asked on the first close while "minimize to tray" was never chosen.
pub fn background_prompt(remember: bool) -> Element<'static, Message> {
    let check = button(
        row![
            container(
                text(if remember { "✓" } else { "" })
                    .size(11)
                    .font(bold())
                    .color(theme::t().pick(theme::t().on_strong, theme::t().on_primary))
            )
            .width(16)
            .height(16)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_t| container::Style {
                background: remember.then_some(Background::Color(theme::t().active)),
                border: theme::control_border(
                    if remember {
                        theme::t().active
                    } else {
                        theme::t().text_subtle
                    },
                    theme::t().pick(2.0, 4.0),
                ),
                ..Default::default()
            }),
            text(theme::hud("REMEMBER MY CHOICE")).size(11).color(if remember {
                theme::t().text
            } else {
                theme::t().text_dim
            }),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([4, 8])
    .style(theme::bare_button_style())
    .on_press(Message::BackgroundRemember(!remember));
    let body = column![
        text("Keep music playing in the background?").size(14).color(theme::t().text_soft),
        text(
            "If you choose MINIMIZE, the player will stay active in your system tray when closed. You can toggle this \
             setting anytime from the tray icon right-click menu.",
        )
        .size(12)
        .color(theme::t().text_dim),
        // A rule above the checkbox, as in the original
        column![
            container(space::horizontal()).width(Length::Fill).height(1).style(theme::fill_style(theme::t().line)),
            check,
        ]
        .spacing(12),
    ]
    .spacing(16)
    .into();
    let footer = row![
        space::horizontal(),
        cancel_button("QUIT", Message::BackgroundChoice(false)),
        ok_button("MINIMIZE", Message::BackgroundChoice(true)),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();
    modal_frame("BACKGROUND_PLAY", body, footer, None)
}

/// NEW_PLAYLIST_ENTRY: asks for the name of a new playlist.
pub fn create_playlist_modal<'a>(app: &'a App) -> Element<'a, Message> {
    let body = container(
        text_input(&theme::hud("ENTER_DESIGNATION..."), &app.new_playlist_name)
            .id(app.create_input_id.clone())
            .on_input(Message::NewPlaylistNameChanged)
            .on_submit(Message::CreatePlaylist)
            .size(13)
            .padding([10, 10])
            .style(|_t, _s| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: theme::t().text_dim,
                placeholder: theme::t().text_mute,
                value: theme::t().text,
                selection: theme::with_alpha(theme::t().active, 0.3),
            }),
    )
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().field)),
        border: theme::control_border(theme::t().active, theme::t().radius.field),
        ..Default::default()
    })
    .into();
    let footer = row![
        space::horizontal(),
        button(text(theme::hud("CANCEL")).size(10).font(bold()).color(theme::t().text_dim))
            .padding([8, 16])
            .style(theme::bare_button_style())
            .on_press(Message::ToggleCreatePlaylist(false)),
        ok_button("INITIALIZE", Message::CreatePlaylist),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();
    modal_frame(
        "NEW_PLAYLIST_ENTRY",
        body,
        footer,
        Some(Message::ToggleCreatePlaylist(false)),
    )
}
