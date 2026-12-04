use std::time::{Duration, Instant};

use iced::widget::{column, container, operation, row, scrollable, space, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Task, Theme};

use crate::motion::button;
use crate::smooth_scroll::smooth;
use crate::{App, Message, Tab, format_mm_ss, icons, motion, theme};

pub(crate) const LYRIC_STEP_DUR: Duration = Duration::from_millis(280);

pub(crate) fn lyric_step_progress(
    enabled: bool,
    started_at: Option<Instant>,
    now: Instant,
) -> f32 {
    let Some(at) = started_at.filter(|_| enabled) else {
        return 1.0;
    };
    if LYRIC_STEP_DUR.is_zero() {
        return 1.0;
    }
    motion::Ease::CubicOut
        .apply(now.saturating_duration_since(at).as_secs_f32() / LYRIC_STEP_DUR.as_secs_f32())
}

impl App {
    /// Keeps the current lyric line in view in the full-screen panel.
    pub(crate) fn fs_lyric_scroll(&mut self) -> Task<Message> {
        if !(self.fs_lyrics_tab && self.active_tab == Tab::NowPlaying) {
            return Task::none();
        }
        let Some(doc) = &self.lyrics else {
            return Task::none();
        };
        if !doc.is_synced || doc.lines.len() < 2 {
            return Task::none();
        }
        let idx = doc.index_at(self.position_s);
        if idx == self.fs_last_lyric {
            return Task::none();
        }
        let prev = self.fs_last_lyric;
        self.fs_last_lyric = idx;
        if self.animations_enabled() && idx.is_some() && (prev.is_some() || self.is_playing) {
            self.fs_lyric_prev = prev;
            self.fs_lyric_step_at = Some(Instant::now());
        } else {
            self.fs_lyric_prev = None;
            self.fs_lyric_step_at = None;
        }
        if let Some((offset, viewport_h, content_h)) = self.lyrics_vp
            && content_h > viewport_h
        {
            let n = doc.lines.len() as f32;
            let row_h = (content_h - 32.0).max(0.0) / n;
            let center = idx.map_or(0.0, |i| 16.0 + (i as f32 + 0.5) * row_h);
            let target = (center - viewport_h * 0.35).clamp(0.0, content_h - viewport_h);
            if (offset - target).abs() < 0.5 {
                return Task::none();
            }
            if self.animations_enabled() {
                self.lyric_anim = Some((offset, target, Instant::now()));
                return Task::none();
            }
            return operation::scroll_to(
                self.lyrics_scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: target },
            );
        }
        let y = idx.map_or(0.0, |i| {
            (i as f32 / (doc.lines.len() - 1) as f32).clamp(0.0, 1.0)
        });
        operation::snap_to(
            self.lyrics_scroll_id.clone(),
            iced::widget::scrollable::RelativeOffset {
                x: Some(0.0),
                y: Some(y),
            },
        )
    }
}

const VIRTUALIZE_ABOVE: usize = 300;
const LYRIC_FONT_PX: f32 = 17.0;
const NOTE_PX: f32 = 14.0;
const ROW_PAD_LEFT: f32 = 8.0;

/// Wrapped lines are taller than the uniform `ROW_H` spacer, which makes the scroll position
/// drift while the window slides; only virtualise when every line fits on one line at `pane_w`.
fn can_virtualize_lyrics(doc: &rustygrade_core::LyricsDoc, pane_w: f32) -> bool {
    if doc.lines.len() <= VIRTUALIZE_ABOVE {
        return false;
    }
    // Subtract panel/column padding, scrollbar, row padding, note slot, spacing and timestamp column.
    let max_text_px = (pane_w - 136.0).max(0.0);
    if max_text_px <= 0.0 {
        return false;
    }
    doc.lines.iter().all(|line| {
        if line.text.contains('\n') {
            return false;
        }
        let est_px: f32 = line
            .text
            .chars()
            .map(|c| crate::pages::char_width_px(c, LYRIC_FONT_PX))
            .sum();
        est_px * 1.15 <= max_text_px
    })
}

pub(super) fn lyrics_body<'a>(
    app: &'a App,
    accent: Color,
    pane_w: f32,
) -> Element<'a, Message> {
    // Long documents only build the lines around the viewport: every lyric row is a button with
    // its own hover state, so a 1000-line file used to build 1000 widgets per view. The top/bottom
    // spacers keep the same approximate content height (36 px per line) so the existing
    // active-line scrolling math still lands on the right row. Short documents render as before.
    const ROW_H: f32 = 36.0;
    let Some(doc) = &app.lyrics else {
        return container(
            text("No lyrics for this track")
                .size(12)
                .color(theme::with_alpha(theme::t().on_media, 0.45)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into();
    };
    let active = doc.index_at(app.seeking_pos.unwrap_or(app.position_s));
    let n = doc.lines.len();
    let virtualize = can_virtualize_lyrics(doc, pane_w);
    let (first, last) = if !virtualize {
        (0, n)
    } else {
        let (offset, viewport) = app
            .lyrics_vp
            .map(|(offset, viewport, _)| (offset, viewport))
            .unwrap_or((0.0, 900.0));
        let first = (((offset - 16.0) / ROW_H).floor() as isize - 12).max(0) as usize;
        let last = (((offset + viewport - 16.0) / ROW_H).ceil() as isize + 12).max(0) as usize;
        let window = ((viewport / ROW_H).ceil() as usize + 24).clamp(40, 240);
        let first = first.min(n.saturating_sub(1));
        (first, last.clamp(first + 1, n).min(first + window))
    };
    let unsynced_col = theme::with_alpha(theme::t().on_media, 0.78);
    let past_col = theme::with_alpha(theme::t().on_media, 0.28);
    let upcoming_col = theme::with_alpha(theme::t().on_media, 0.52);
    let stamp_hover = theme::with_alpha(theme::t().on_media, 0.50);
    let step_t = lyric_step_progress(
        app.animations_enabled(),
        app.fs_lyric_step_at,
        Instant::now(),
    );
    let mut lines: Vec<Element<'a, Message>> = Vec::with_capacity(last - first + 2);
    // Which of `lines` is the active row: one marker (highlight and note) glides between rows.
    let mut marked: Option<usize> = None;
    if first > 0 {
        lines.push(space::vertical().height(first as f32 * ROW_H).into());
    }
    for (i, line) in doc.lines.iter().enumerate().take(last).skip(first) {
        if line.text.trim().is_empty() {
            let height = if virtualize { ROW_H } else { 14.0 };
            lines.push(space::vertical().height(height).into());
            continue;
        }
        let is_active = active == Some(i);
        let past = active.is_some_and(|a| i < a);
        let synced = doc.is_synced && line.time >= 0.0;
        let (dy, col) = if !synced {
            (0.0, unsynced_col)
        } else if is_active {
            let backward = app.fs_lyric_prev.is_some_and(|p| i < p);
            let from_col = if backward { past_col } else { upcoming_col };
            let dir = if backward { -1.0 } else { 1.0 };
            (
                dir * 5.0 * (1.0 - step_t),
                motion::lerp_color(from_col, theme::t().on_media, step_t),
            )
        } else if step_t < 1.0 && app.fs_lyric_prev == Some(i) {
            let target_col = if past { past_col } else { upcoming_col };
            (
                0.0,
                motion::lerp_color(theme::t().on_media, target_col, step_t),
            )
        } else if past {
            (0.0, past_col)
        } else {
            (0.0, upcoming_col)
        };
        let mut label = text(line.text.as_str())
            .size(LYRIC_FONT_PX)
            .line_height(iced::widget::text::LineHeight::Absolute(24.0.into()))
            .color(col)
            .width(Length::Fill);
        if is_active && synced {
            label = label.font(crate::views::bold());
        }
        if !synced {
            lines.push(
                container(label)
                    .padding(Padding {
                        top: 6.0,
                        right: 16.0,
                        bottom: 6.0,
                        left: 16.0,
                    })
                    .into(),
            );
            continue;
        }
        // The note itself is drawn by the marker, which slides it from line to line.
        let note = space::horizontal().width(NOTE_PX).height(NOTE_PX);
        let stamp = motion::hover_text_color(
            Color::TRANSPARENT,
            stamp_hover,
            0,
            text(format_mm_ss(line.time)).size(theme::t().pick(10.0, 12.0)),
        );
        let row_btn = motion::hover_scope(
            Duration::ZERO,
            button(
                row![note, label, stamp]
                    .spacing(8)
                    .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(Padding {
                top: 6.0,
                right: 14.0,
                bottom: 6.0,
                left: ROW_PAD_LEFT,
            })
            .style(lyric_style)
            .on_press(Message::SeekChanged(line.time)),
        );
        if is_active {
            marked = Some(lines.len());
        }
        lines.push(motion::translate_y(dy, row_btn));
    }
    if last < n {
        lines.push(space::vertical().height((n - last) as f32 * ROW_H).into());
    }
    let marked_lines = motion::line_marker(
        marked,
        app.fs_lyric_step_at.is_some(),
        LYRIC_STEP_DUR,
        motion::Marker::Pill {
            color: theme::with_alpha(theme::t().on_media, 0.06),
            radius: theme::t().radius.row,
        },
        Some(motion::Glyph {
            handle: icons::handle("note"),
            size: NOTE_PX,
            inset: ROW_PAD_LEFT,
            color: accent,
        }),
        column(lines),
    );
    smooth(
        scrollable(container(marked_lines).padding([16, 8]))
            .id(app.lyrics_scroll_id.clone())
            .on_scroll(|vp| {
                Message::LyricsScrolled(
                    vp.absolute_offset().y,
                    vp.bounds().height,
                    vp.content_bounds().height,
                )
            })
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(4)
                    .scroller_width(4)
                    .margin(2),
            ))
            .style(thin_scroll_style)
            .height(Length::Fill),
    )
}

/// A lyric row: only hover shows here, the active line's highlight comes from the marker.
fn lyric_style(_t: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered
            .then(|| Background::Color(theme::with_alpha(theme::t().on_media, 0.07))),
        text_color: theme::t().on_media,
        border: Border {
            radius: theme::t().radius.row.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

pub(super) fn thin_scroll_style(_t: &Theme, status: scrollable::Status) -> scrollable::Style {
    let hovered = matches!(
        status,
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
    );
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(theme::with_alpha(theme::t().on_media, if hovered { 0.25 } else { 0.12 })),
            border: Border {
                radius: theme::t().pick(0.0, 2.0).into(),
                ..Border::default()
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            shadow: iced::Shadow::default(),
            icon: Color::TRANSPARENT,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{LYRIC_STEP_DUR, can_virtualize_lyrics, lyric_step_progress};
    use rustygrade_core::{LyricLine, LyricsDoc};
    use std::time::{Duration, Instant};

    fn doc_with(count: usize, line: &str) -> LyricsDoc {
        LyricsDoc {
            lines: (0..count)
                .map(|i| LyricLine {
                    time: i as f64,
                    text: line.to_owned(),
                })
                .collect(),
            is_synced: true,
            source: "LRC",
        }
    }

    #[test]
    fn virtualization_requires_long_doc_and_unwrapped_lines() {
        assert!(!can_virtualize_lyrics(&doc_with(300, "Short line"), 544.0));
        assert!(can_virtualize_lyrics(&doc_with(301, "Short line"), 544.0));

        // 60+ Latin chars or 28 CJK chars would wrap in a 544 px pane and break uniform ROW_H.
        let long_ascii = "a".repeat(60);
        assert!(!can_virtualize_lyrics(&doc_with(301, &long_ascii), 544.0));
        let cjk_wrap = "あ".repeat(28);
        assert!(!can_virtualize_lyrics(&doc_with(301, &cjk_wrap), 544.0));
        assert!(!can_virtualize_lyrics(
            &doc_with(301, "Line 1\nLine 2"),
            544.0
        ));
        assert!(!can_virtualize_lyrics(
            &doc_with(301, "Medium lyric line"),
            200.0
        ));
    }

    #[test]
    fn lyric_step_progress_respects_animations_enabled() {
        let t0 = Instant::now();
        assert_eq!(lyric_step_progress(false, Some(t0), t0), 1.0);
        assert_eq!(
            lyric_step_progress(false, Some(t0), t0 + Duration::from_millis(50)),
            1.0
        );
        assert_eq!(lyric_step_progress(true, None, t0), 1.0);
        assert_eq!(lyric_step_progress(true, Some(t0), t0), 0.0);
        let mid = lyric_step_progress(true, Some(t0), t0 + Duration::from_millis(140));
        assert!(mid > 0.5 && mid < 1.0);
        assert_eq!(
            lyric_step_progress(true, Some(t0), t0 + LYRIC_STEP_DUR),
            1.0
        );
    }
}
