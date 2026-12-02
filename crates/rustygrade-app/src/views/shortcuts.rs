use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length};

use super::bold;
use crate::{Message, dialogs, theme};

pub(super) fn view_shortcuts_modal<'a>() -> Element<'a, Message> {
    let entries = [
        ("Space", "Play / Pause"),
        ("← / →", "Previous / Next Track"),
        ("Shift + ← / →", "Seek -10s / +10s"),
        ("Ctrl + S", "Toggle Shuffle"),
        ("Ctrl + R", "Cycle Repeat Mode"),
        ("M", "Mute / Unmute"),
        ("K / J or ↑ / ↓", "Volume Up / Down"),
        ("F", "Full-Screen Player"),
        ("/ or Ctrl + F", "Focus Library Search"),
        ("F5", "Rescan Library"),
        ("Ctrl + M", "Mini Player"),
        ("Ctrl + Q", "Quit Rustygrade"),
        ("?", "This List of Shortcuts"),
        ("Escape", "Close Menus / Go Back"),
    ];
    let mut rows = column![
        column![
            text(theme::hud("KEYBOARD SHORTCUTS"))
                .size(theme::t().pick(10.0, 12.0))
                .font(bold())
                .color(theme::t().warm),
            container(space::horizontal())
                .width(Length::Fill)
                .height(1)
                .style(theme::fill_style(theme::t().line)),
        ]
        .spacing(4),
    ]
    .spacing(8);

    for (key_label, desc) in entries {
        rows = rows.push(
            row![
                container(text(key_label).size(11).color(theme::t().text_muted_light))
                    .width(Length::Fixed(130.0))
                    .align_x(Alignment::End),
                text(desc).size(12).color(theme::t().text_strong),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        );
    }

    let footer = container(
        column![
            text(theme::hud("[PROJECT_LT] RL09 - TERMINAL_V2"))
                .size(theme::t().pick(10.0, 12.0))
                .color(theme::t().text_mute),
            text(theme::hud(format!("RUSTYGRADE // VER {}", env!("CARGO_PKG_VERSION"))).into_owned())
                .size(theme::t().pick(10.0, 12.0))
                .color(theme::t().text_mute),
        ]
        .spacing(2)
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .align_x(Alignment::Center)
    .into();

    dialogs::modal_frame(
        "SYSTEM_MANUAL",
        rows.into(),
        footer,
        Some(Message::ToggleShortcutsModal),
    )
}
