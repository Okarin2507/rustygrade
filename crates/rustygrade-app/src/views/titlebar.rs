use iced::widget::{container, mouse_area, row, space, stack};
use iced::{Alignment, Background, Border, Element, Length, Padding, mouse, window};

use crate::motion::button;
use crate::{Message, icons, theme};

pub(super) fn title_strip<'a>() -> Element<'a, Message> {
    let win_btn = |icon_name: &str, size: f32, is_close: bool, msg: Message| {
        button(
            container(icons::icon(icon_name, size, theme::t().text_dim))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .width(30)
        .height(26)
        .padding(0)
        .style(move |_t, status| button::Style {
            background: if matches!(status, button::Status::Hovered) {
                Some(Background::Color(if is_close {
                    theme::t().pick(theme::t().warm, theme::t().danger)
                } else {
                    theme::t().raised
                }))
            } else {
                None
            },
            text_color: if matches!(status, button::Status::Hovered) {
                theme::t().text_strong
            } else {
                theme::t().text_dim
            },
            border: Border {
                radius: theme::t().radius.row.into(),
                ..Border::default()
            },
            ..Default::default()
        })
        .on_press(msg)
    };

    container(
        row![
            mouse_area(space::horizontal().width(Length::Fill).height(Length::Fill))
                .interaction(mouse::Interaction::Grab)
                .on_press(Message::DragMainWindow),
            row![
                win_btn("minus", 14.0, false, Message::MinimizeMainWindow),
                win_btn("square", 11.0, false, Message::ToggleMaximizeMainWindow),
                win_btn("x", 14.0, true, Message::RequestCloseMainWindow),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        ]
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 0.0,
        })
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(32)
    .into()
}

/// Thin non-blocking 4px edge and corner resize strips for the borderless main window.
pub(super) fn resize_handles<'a>(show_titlebar: bool) -> Element<'a, Message> {
    use window::Direction;
    let strip = |w: Length, h: Length, dir: Direction, cursor: mouse::Interaction| {
        mouse_area(space::horizontal().width(w).height(h))
            .interaction(cursor)
            .on_press(Message::ResizeMainWindow(dir))
    };

    // Keep top edge clear of the right-hand min/max/close buttons (`98 px`) when titlebar is visible.
    let mut top_row = row![
        strip(
            Length::Fixed(8.0),
            Length::Fixed(8.0),
            Direction::NorthWest,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
        strip(
            Length::Fill,
            Length::Fixed(4.0),
            Direction::North,
            mouse::Interaction::ResizingVertically,
        ),
    ]
    .width(Length::Fill)
    .align_y(Alignment::Start);
    if !show_titlebar {
        top_row = top_row.push(strip(
            Length::Fixed(8.0),
            Length::Fixed(8.0),
            Direction::NorthEast,
            mouse::Interaction::ResizingDiagonallyUp,
        ));
    }
    let top = container(top_row)
        .padding(Padding::ZERO.right(if show_titlebar { 98.0 } else { 0.0 }))
        .width(Length::Fill)
        .align_y(Alignment::Start);

    let sides = row![
        container(strip(
            Length::Fixed(4.0),
            Length::Fill,
            Direction::West,
            mouse::Interaction::ResizingHorizontally,
        ))
        .padding(Padding::ZERO.top(8.0))
        .height(Length::Fill),
        space::horizontal().width(Length::Fill),
        container(strip(
            Length::Fixed(4.0),
            Length::Fill,
            Direction::East,
            mouse::Interaction::ResizingHorizontally,
        ))
        .padding(Padding::ZERO.top(if show_titlebar { 32.0 } else { 8.0 }))
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let bottom = row![
        strip(
            Length::Fixed(10.0),
            Length::Fixed(10.0),
            Direction::SouthWest,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
        strip(
            Length::Fill,
            Length::Fixed(4.0),
            Direction::South,
            mouse::Interaction::ResizingVertically,
        ),
        strip(
            Length::Fixed(10.0),
            Length::Fixed(10.0),
            Direction::SouthEast,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
    ]
    .width(Length::Fill)
    .align_y(Alignment::End);

    stack![
        top,
        sides,
        container(bottom)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::End),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
