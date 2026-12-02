use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, scrollable, space, text, toggler};
use iced::{Alignment, Background, Element, Length};

use super::bold;
use super::widgets::{orbit_tooltip, tag_chip};
use crate::motion::button;
use crate::lyrics_fetch::{BatchItemOutcome, LyricSaveMode, LyricsBatchState};
use crate::smooth_scroll::smooth;
use crate::{App, Message, dialogs, icons, pages, theme};

pub(super) fn lyrics_batch_modal<'a>(
    app: &'a App,
    state: &'a LyricsBatchState,
) -> Element<'a, Message> {
    let idle = !state.running;
    let providers_ok = state.any_provider();
    let can_start = idle && !state.targets.is_empty() && providers_ok;

    let action_btn = |label: &'static str, accent_primary: bool, msg: Option<Message>| {
        let b = button(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)).font(bold())).padding([7, 12]);
        let b = if accent_primary {
            b.style(theme::accent_button_style())
        } else {
            b.style(theme::ghost_button_style(false))
        };
        match msg {
            Some(m) => b.on_press(m),
            None => b,
        }
    };

    let target_actions = row![
        action_btn(
            "+ ADD FOLDERS",
            true,
            idle.then_some(Message::LyricsBatchPickFolders),
        ),
        action_btn(
            "+ ADD FILES",
            false,
            idle.then_some(Message::LyricsBatchPickFiles),
        ),
        action_btn(
            "USE LIBRARY FOLDERS",
            false,
            (idle && !app.settings.library_folders.is_empty())
                .then_some(Message::LyricsBatchAddAllLibraryFolders),
        ),
        action_btn(
            "CLEAR",
            false,
            (idle && !state.targets.is_empty()).then_some(Message::LyricsBatchClearTargets),
        ),
    ]
    .spacing(8)
    .wrap()
    .vertical_spacing(6);

    let targets_list: Element<'_, Message> = if state.targets.is_empty() {
        let mut quick = column![
            text(theme::hud("NO FOLDERS OR FILES SELECTED"))
                .size(10)
                .font(bold())
                .color(theme::t().text_dim),
        ]
        .spacing(6);
        if app.settings.library_folders.is_empty() {
            quick = quick.push(
                text("Use + ADD FOLDERS or + ADD FILES above to batch-fetch lyrics.")
                    .size(10)
                    .color(theme::t().text_mute),
            );
        } else {
            let mut folder_btns = column![].spacing(4);
            for folder in &app.settings.library_folders {
                folder_btns = folder_btns.push(
                    button(
                        row![
                            tag_chip("LIB", theme::t().active),
                            text(pages::fit(folder, 490.0, 10.5).into_owned())
                                .size(10)
                                .color(theme::t().text_soft)
                                .wrapping(Wrapping::None),
                            space::horizontal(),
                            text(theme::hud("+ ADD")).size(theme::t().pick(9.0, 11.0)).font(bold()).color(theme::t().positive),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 8])
                    .width(Length::Fill)
                    .style(theme::ghost_button_style(false))
                    .on_press_maybe(
                        idle.then(|| Message::LyricsBatchAddLibraryFolder(folder.clone())),
                    ),
                );
            }
            quick = quick.push(folder_btns);
        }
        smooth(
            scrollable(quick)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(5)
                        .scroller_width(5)
                        .spacing(4),
                ))
                .height(Length::Fixed(96.0))
                .style(theme::scroll_style),
        )
    } else {
        let rows: Vec<Element<'_, Message>> = state
            .targets
            .iter()
            .enumerate()
            .map(|(idx, t)| {
                let p_str = t.path.to_string_lossy().into_owned();
                let mut r = row![
                    tag_chip(
                        if t.is_dir { "FOLDER" } else { "FILE" },
                        if t.is_dir { theme::t().active } else { theme::t().positive },
                    ),
                    text(pages::fit(&p_str, 520.0, 10.5).into_owned())
                        .size(10)
                        .color(theme::t().text_soft)
                        .width(Length::Fill)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if idle {
                    r = r.push(
                        button(icons::icon("x", 11.0, theme::t().text_dim))
                            .padding([3, 5])
                            .style(theme::bare_button_style())
                            .on_press(Message::LyricsBatchRemoveTarget(idx)),
                    );
                }
                container(r)
                    .padding([5, 8])
                    .width(Length::Fill)
                    .style(|_t| container::Style {
                        background: Some(Background::Color(theme::t().surface)),
                        border: theme::surface_border(theme::t().line_soft, theme::t().radius.card),
                        ..Default::default()
                    })
                    .into()
            })
            .collect();
        smooth(
            scrollable(column(rows).spacing(4))
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(5)
                        .scroller_width(5)
                        .spacing(4),
                ))
                .height(Length::Fixed(96.0))
                .style(theme::scroll_style),
        )
    };

    let targets_box = container(column![target_actions, targets_list].spacing(10))
        .padding(10)
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().surface_deep)),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        });

    let mode_chip = |label: &'static str, mode: LyricSaveMode, tip: &'static str| {
        let active = state.save_mode == mode;
        orbit_tooltip(
            button(
                container(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)).font(bold()))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(Length::Fixed(108.0))
            .padding([6, 8])
            .style(theme::chip_style(active))
            .on_press_maybe(idle.then_some(Message::LyricsBatchSetSaveMode(mode))),
            tip.to_owned(),
            theme::t().positive,
            iced::widget::tooltip::Position::Top,
        )
    };

    let save_mode_row = row![
        text(theme::hud("SAVE TARGET"))
            .size(11)
            .font(bold())
            .color(theme::t().text_dim)
            .width(Length::Fixed(132.0)),
        mode_chip(
            "SIDECAR .LRC",
            LyricSaveMode::SidecarLrc,
            "Saves UTF-8 .lrc files beside audio files. Safe even while tracks are playing.",
        ),
        mode_chip(
            "EMBED TAG",
            LyricSaveMode::EmbedTag,
            "Writes lyrics directly into the audio file's embedded tag.",
        ),
        mode_chip(
            "BOTH",
            LyricSaveMode::Both,
            "Writes both a sidecar .lrc file and the embedded audio lyrics tag.",
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let provider_chip = |label: &'static str, on: bool, msg: Option<Message>| {
        button(text(theme::hud(label)).size(theme::t().pick(10.0, 12.0)).font(bold()))
            .padding([6, 12])
            .style(theme::chip_style(on))
            .on_press_maybe(msg)
    };

    let providers_row = row![
        text(theme::hud("PROVIDERS"))
            .size(11)
            .font(bold())
            .color(theme::t().text_dim)
            .width(Length::Fixed(132.0)),
        row![
            provider_chip(
                "LRCLIB",
                state.use_lrclib,
                idle.then_some(Message::LyricsBatchToggleLrclib(!state.use_lrclib)),
            ),
            provider_chip(
                "NETEASE (OST/ANIME)",
                state.use_netease,
                idle.then_some(Message::LyricsBatchToggleNetease(!state.use_netease)),
            ),
            provider_chip(
                "KUGOU",
                state.use_kugou,
                idle.then_some(Message::LyricsBatchToggleKugou(!state.use_kugou)),
            ),
            provider_chip(
                "LYRICS.OVH",
                state.use_lyrics_ovh,
                idle.then_some(Message::LyricsBatchToggleLyricsOvh(!state.use_lyrics_ovh)),
            ),
        ]
        .spacing(8)
        .wrap()
        .vertical_spacing(6),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut skip_tgl = toggler(state.skip_existing).style(theme::toggler_style);
    if idle {
        skip_tgl = skip_tgl.on_toggle(Message::LyricsBatchToggleSkipExisting);
    }
    let skip_row = orbit_tooltip(
        row![
            text(theme::hud("SKIP EXISTING"))
                .size(11)
                .font(bold())
                .color(theme::t().text_dim)
                .width(Length::Fixed(132.0)),
            skip_tgl,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        "Skip tracks that already have .lrc or embedded lyrics".to_owned(),
        theme::t().positive,
        iced::widget::tooltip::Position::Top,
    );

    let options_box = container(column![save_mode_row, providers_row, skip_row].spacing(10))
        .padding(10)
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().surface_deep)),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        });

    let mut body_col = column![targets_box, options_box].spacing(12);

    if state.running || state.finished {
        let total = state.discovered_total;
        let done = state.processed.min(total);
        let (fill_portion, rest_portion) = if total == 0 {
            if state.running { (1u16, 0u16) } else { (0u16, 1u16) }
        } else {
            let f = ((done as u128 * 1000) / total as u128).clamp(0, 1000) as u16;
            (f, 1000u16.saturating_sub(f))
        };
        let bar_color = if state.cancelled {
            theme::t().warm
        } else if state.finished {
            theme::t().active
        } else {
            theme::t().positive
        };
        let status_label = if state.running {
            if state.phase == "discovering" {
                theme::hud("DISCOVERING AUDIO FILES...").into_owned()
            } else if state.current_track.is_empty() {
                theme::hud(format!("FETCHING {done} / {total}")).into_owned()
            } else {
                format!(
                    "{}{}{}",
                    theme::hud(format!("FETCHING {done} / {total}")),
                    theme::t().pick(" // ", " · "),
                    pages::fit(&state.current_track, 360.0, 10.0)
                )
            }
        } else if state.cancelled {
            theme::hud(format!("CANCELLED // {done} OF {total} PROCESSED")).into_owned()
        } else {
            theme::hud(format!("COMPLETE // {done} OF {total} TRACKS")).into_owned()
        };

        let bar = row![
            container(space::horizontal())
                .width(if fill_portion == 0 {
                    Length::Fixed(0.0)
                } else {
                    Length::FillPortion(fill_portion)
                })
                .height(4)
                .style(theme::fill_style(bar_color)),
            container(space::horizontal())
                .width(if rest_portion == 0 {
                    Length::Fixed(0.0)
                } else {
                    Length::FillPortion(rest_portion)
                })
                .height(4)
                .style(theme::fill_style(theme::t().background)),
        ]
        .width(Length::Fill);

        let counters = row![
            tag_chip("SYNCED", theme::t().positive),
            text(state.found_synced.to_string())
                .size(10)
                .font(bold())
                .color(theme::t().text),
            tag_chip("PLAIN", theme::t().active),
            text(state.found_plain.to_string())
                .size(10)
                .font(bold())
                .color(theme::t().text),
            tag_chip("SKIPPED", theme::t().text_mute),
            text(state.skipped.to_string())
                .size(10)
                .font(bold())
                .color(theme::t().text_dim),
            tag_chip("MISS", theme::t().text_dim),
            text(state.not_found.to_string())
                .size(10)
                .font(bold())
                .color(theme::t().text_dim),
            tag_chip("ERR", theme::t().warm),
            text(state.failed.to_string())
                .size(10)
                .font(bold())
                .color(theme::t().text_dim),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let log_entries: Vec<Element<'_, Message>> = if state.log.is_empty() {
            vec![
                text(theme::hud(if state.running {
                    "WAITING FOR TRACKS..."
                } else {
                    "NO TRACKS PROCESSED"
                }))
                .size(10)
                .color(theme::t().text_mute)
                .into(),
            ]
        } else {
            state
                .log
                .iter()
                .rev()
                .map(|entry| {
                    let (chip_txt, chip_col, suffix): (String, _, String) = match &entry.outcome {
                        BatchItemOutcome::Synced(src) => {
                            (format!("SYNCED · {src}"), theme::t().positive, String::new())
                        }
                        BatchItemOutcome::Plain(src) => {
                            (format!("PLAIN · {src}"), theme::t().active, String::new())
                        }
                        BatchItemOutcome::Skipped => {
                            ("SKIPPED".to_owned(), theme::t().text_mute, String::new())
                        }
                        BatchItemOutcome::NotFound => {
                            ("MISS".to_owned(), theme::t().text_dim, String::new())
                        }
                        BatchItemOutcome::Failed(err) => {
                            ("ERR".to_owned(), theme::t().warm, format!(" ({err})"))
                        }
                    };
                    row![
                        container(
                            text(theme::hud(chip_txt))
                                .size(theme::t().pick(8.0, 10.0))
                                .font(bold())
                                .color(chip_col),
                        )
                            .padding([2, 5])
                            .style(move |_t| container::Style {
                                background: Some(Background::Color(theme::with_alpha(
                                    chip_col, 0.10
                                ))),
                                border: theme::surface_border(chip_col, theme::t().radius.tag),
                                ..Default::default()
                            }),
                        text(format!(
                            "{}{}",
                            pages::fit(&entry.track_label, 420.0, 10.0),
                            suffix
                        ))
                        .size(10)
                        .color(theme::t().text_soft)
                        .wrapping(Wrapping::None),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
                })
                .collect()
        };

        let log_box = container(smooth(
            scrollable(column(log_entries).spacing(4))
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(5)
                        .scroller_width(5)
                        .spacing(4),
                ))
                .height(Length::Fixed(128.0))
                .style(theme::scroll_style),
        ))
        .padding(8)
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().background)),
            border: theme::surface_border(theme::t().line_soft, theme::t().radius.card),
            ..Default::default()
        });

        body_col = body_col.push(
            container(
                column![
                    text(status_label)
                        .size(10)
                        .font(bold())
                        .color(theme::t().text)
                        .wrapping(Wrapping::None),
                    bar,
                    counters,
                    log_box,
                ]
                .spacing(8),
            )
            .padding(10)
            .width(Length::Fill)
            .style(|_t| container::Style {
                background: Some(Background::Color(theme::t().surface_deep)),
                border: theme::surface_border(theme::t().line, theme::t().radius.card),
                ..Default::default()
            }),
        );
    }

    let (hdr_txt, hdr_col) = if state.running {
        ("RUNNING", theme::t().positive)
    } else if state.cancelled {
        ("CANCELLED", theme::t().warm)
    } else if state.finished {
        ("COMPLETE", theme::t().active)
    } else {
        ("READY", theme::t().text_mute)
    };

    let footer: Element<'_, Message> = if state.running {
        row![
            text(theme::hud("FETCHING IN BACKGROUND..."))
                .size(10)
                .font(bold())
                .color(theme::t().positive),
            space::horizontal(),
            orbit_tooltip(
                button(
                    row![
                        icons::icon("minus", 12.0, theme::t().text),
                        text(theme::hud("MINIMIZE")).size(11).font(bold()),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(theme::ghost_button_style(false))
                .on_press(Message::MinimizeLyricsBatchModal),
                "Hides this window to a compact progress popup at the bottom right while continuing in the background.".to_owned(),
                theme::t().positive,
                iced::widget::tooltip::Position::Top,
            ),
            button(text(theme::hud("CANCEL FETCH")).size(11).font(bold()))
                .padding([8, 14])
                .style(theme::ghost_button_style(true))
                .on_press(Message::LyricsBatchCancel),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    } else {
        let hint: Element<'_, Message> = if state.targets.is_empty() {
            text(theme::hud("ADD FOLDERS OR FILES TO BEGIN"))
                .size(10)
                .color(theme::t().text_mute)
                .into()
        } else if !providers_ok {
            text(theme::hud("ENABLE AT LEAST ONE PROVIDER"))
                .size(10)
                .color(theme::t().warm)
                .into()
        } else {
            text(theme::hud(format!("{} TARGET(S) QUEUED", state.targets.len())).into_owned())
                .size(10)
                .color(theme::t().text_dim)
                .into()
        };
        row![
            hint,
            space::horizontal(),
            button(text(theme::hud("CLOSE")).size(12).color(theme::t().text_dim))
                .padding([8, 14])
                .style(theme::bare_button_style())
                .on_press(Message::CloseLyricsBatchModal),
            button(text(theme::hud("START FETCH")).size(12).font(bold()))
                .padding([8, 16])
                .style(theme::accent_button_style())
                .on_press_maybe(can_start.then_some(Message::LyricsBatchStart)),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
    };

    dialogs::modal_frame_sized(
        dialogs::ModalChrome {
            title: "BATCH_LYRICS_FETCH",
            dot_color: theme::t().positive,
            corner_color: theme::t().active,
            width: (app.window_size.width - 48.0).clamp(440.0, 720.0),
            header_right: Some(text(theme::hud(hdr_txt)).size(10).font(bold()).color(hdr_col).into()),
        },
        body_col.width(Length::Fill).into(),
        footer,
        Some(if state.running {
            Message::MinimizeLyricsBatchModal
        } else {
            Message::CloseLyricsBatchModal
        }),
    )
}
