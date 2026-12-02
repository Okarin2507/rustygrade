//! Toasts and the scan progress card, like the original's: a stack of at most five notes at the bottom right
//! that slide in from the right (0.3 s) and out again (0.4 s), errors staying up 6 s and the rest 3 s, and while a
//! scan runs a card with its phase and a progress bar.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use iced::widget::canvas::{self, Canvas, Path, Stroke};
use iced::widget::text::Wrapping;
use iced::widget::{column, container, float, row, space, text, tooltip};
use iced::{
    Alignment, Background, Color, Element, Length, Padding, Point, Rectangle, Renderer,
    Task, Theme, Vector, mouse,
};

use crate::motion::button;
use crate::controller::NoticeKind;
use crate::lyrics_fetch::LyricsBatchState;
use crate::theme;
use crate::views::{bold, orbit_tooltip};
use crate::{App, Message, icons};

const ENTER_MS: f32 = 300.0;
const EXIT_MS: f32 = 400.0;
const MAX_TOASTS: usize = 5;

#[derive(Debug, Clone)]
struct Toast {
    id: u64,
    kind: NoticeKind,
    text: String,
    time_label: String,
    born: Instant,
    exiting_since: Option<Instant>,
}

/// Formats the current local time as `HH:MM:SS` without pulling in an external time crate.
#[cfg(unix)]
fn format_local_hms() -> String {
    let Ok(dur) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return String::new();
    };
    let secs = dur.as_secs() as libc::time_t;
    // SAFETY: `libc::tm` is a C POD struct zero-initialized and populated by `localtime_r`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&raw const secs, &raw mut tm) };
    if ptr.is_null() {
        String::new()
    } else {
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

#[cfg(not(unix))]
fn format_local_hms() -> String {
    String::new()
}

#[derive(Debug, Default)]
pub struct Toasts {
    items: Vec<Toast>,
    next_id: u64,
}

impl Toasts {
    /// Adds a toast and schedules its exit (6 s for errors, 3 s otherwise).
    pub fn push(&mut self, kind: NoticeKind, text: String) -> Task<Message> {
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(Toast {
            id,
            kind,
            text,
            time_label: format_local_hms(),
            born: Instant::now(),
            exiting_since: None,
        });
        while self.items.len() > MAX_TOASTS {
            self.items.remove(0);
        }
        let secs = if kind == NoticeKind::Error { 6 } else { 3 };
        Task::perform(tokio::time::sleep(Duration::from_secs(secs)), move |_| {
            Message::ToastExpire(id)
        })
    }

    /// Starts the slide-out; the toast leaves the list once it has played.
    pub fn expire(&mut self, id: u64) -> Task<Message> {
        // Power saver: no slide, the toast just goes.
        if !crate::motion::enabled() {
            self.remove(id);
            return Task::none();
        }
        let Some(t) = self.items.iter_mut().find(|t| t.id == id) else {
            return Task::none();
        };
        t.exiting_since = Some(Instant::now());
        Task::perform(
            tokio::time::sleep(Duration::from_millis(EXIT_MS as u64)),
            move |_| Message::ToastRemove(id),
        )
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|t| t.id != id);
    }

    pub fn finish_exiting(&mut self) {
        self.items.retain(|t| t.exiting_since.is_none());
    }

    /// True while a toast slides in or out (the window then redraws every frame).
    pub fn animating(&self) -> bool {
        if !crate::motion::enabled() {
            return false;
        }
        let now = Instant::now();
        self.items.iter().any(|t| {
            t.exiting_since.is_some()
                || now.saturating_duration_since(t.born).as_secs_f32() * 1000.0 < ENTER_MS
        })
    }
}

/// A scan in progress: the scanner's phase and its counts.
#[derive(Debug, Clone)]
pub struct ScanState {
    pub phase: &'static str,
    pub scanned: usize,
    pub total: usize,
    pub started: Instant,
}

fn scan_title(s: &ScanState) -> String {
    match s.phase {
        "discovering" => "DISCOVERING_FILES...".to_owned(),
        "scanning" => format!("SCANNING_METADATA [{}/{}]", s.scanned, s.total),
        "covers" => format!("EXTRACTING_COVERS [{}/{}]", s.scanned, s.total),
        "replaygain" => {
            if s.total > 0 {
                format!("SCANNING_REPLAYGAIN [{}/{}]", s.scanned, s.total)
            } else {
                "SCANNING_REPLAYGAIN...".to_owned()
            }
        }
        _ => "SYSTEM_SCANNING...".to_owned(),
    }
}

fn kind_color(kind: NoticeKind) -> Color {
    match kind {
        NoticeKind::Warn => theme::t().caution,
        NoticeKind::Error => theme::t().pick(theme::t().warm, theme::t().danger),
        NoticeKind::Info => theme::t().text_dim,
        NoticeKind::Success => theme::t().positive,
    }
}

fn kind_label(kind: NoticeKind) -> (&'static str, &'static str) {
    let t = theme::t();
    match kind {
        NoticeKind::Warn => (t.pick("[WARNING]", "Warning"), "⚠"),
        NoticeKind::Error => (t.pick("[ERROR]", "Error"), "✗"),
        NoticeKind::Info => (t.pick("[INFO]", "Info"), "−"),
        NoticeKind::Success => (t.pick("[SUCCESS]", "Success"), "✓"),
    }
}

/// Labels whose detail is the app's own wording (counts, instructions), never a name or an error.
const STATIC_DETAIL: &[&str] = &[
    "ARCHIVE_IMPORTED", "AUDIO_ENGINE_STOPPED", "AUDIO_OUTPUT_FAILED", "AUTO_REPLAYGAIN",
    "BACKUP_EXPORTED", "COVERS_RESYNCED", "IMPORT_IN_PROGRESS", "LIBRARY_SYNCED",
    "LIBRARY_UPDATED", "LYRICS_", "MISSING_FILES", "REPLAYGAIN", "RESCAN", "RESYNC_COVERS",
    "SCAN_", "TAGS_SAVED",
];

/// Material words the `LABEL // detail` label of a notice. The detail can be a file or track name, so
/// it is kept as it is.
fn notice_text(s: &str) -> std::borrow::Cow<'_, str> {
    if !theme::t().is_material() {
        return s.into();
    }
    // The one notice whose label part holds a name (a playlist's): `IMPORTED <name> // …`.
    if let Some(rest) = s.strip_prefix("IMPORTED ") {
        return match rest.rsplit_once(" // ") {
            Some((name, counts)) => format!("Imported {name} · {}", theme::hud(counts)).into(),
            None => format!("Imported {rest}").into(),
        };
    }
    match s.split_once(" // ") {
        Some((label, rest)) if STATIC_DETAIL.iter().any(|p| label.starts_with(p)) => {
            format!("{} · {}", theme::hud(label), theme::hud(rest)).into()
        }
        Some((label, rest)) => format!("{} · {rest}", theme::hud(label)).into(),
        // A bare code (`REPLAYGAIN_STARTED`); other one-part notices can be error text.
        None if s.contains('_') && !s.contains(['.', '/']) => theme::hud(s),
        None => s.into(),
    }
}

/// Where a toast is in its slide: horizontal offset and opacity.
fn slide(t: &Toast, now: Instant) -> (f32, f32) {
    if !crate::motion::enabled() {
        return (0.0, 1.0);
    }
    if let Some(since) = t.exiting_since {
        let p =
            (now.saturating_duration_since(since).as_secs_f32() * 1000.0 / EXIT_MS).clamp(0.0, 1.0);
        let e = p * p * p;
        return (450.0 * e, 1.0 - e);
    }
    let e = crate::motion::progress(
        t.born,
        now,
        Duration::from_millis(ENTER_MS as u64),
        crate::motion::Ease::CubicOut,
    );
    (380.0 * (1.0 - e), e)
}

fn toast_card<'a>(t: &'a Toast, now: Instant) -> Element<'a, Message> {
    let (dx, a) = slide(t, now);
    let accent = kind_color(t.kind);
    let (label, glyph) = kind_label(t.kind);
    let line = container(space::horizontal())
        .width(Length::Fill)
        .height(2)
        .style(move |_t| container::Style {
            background: Some(Background::Gradient(
                iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                    .add_stop(0.0, theme::with_alpha(accent, accent.a * a))
                    .add_stop(1.0, Color::TRANSPARENT)
                    .into(),
            )),
            ..Default::default()
        });
    let message = notice_text(&t.text);
    let icon = container(
        text(glyph)
            .size(11)
            .font(bold())
            .color(theme::with_alpha(accent, accent.a * a)),
    )
    .width(20)
    .height(20)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_t| container::Style {
        background: Some(Background::Color(theme::with_alpha(
            accent,
            accent.a * 0.07 * a,
        ))),
        border: theme::control_border(
            theme::with_alpha(accent, accent.a * 0.27 * a),
            theme::t().radius.control,
        ),
        ..Default::default()
    });
    let body = row![
        icon,
        column![
            row![
                text(label)
                    .size(theme::t().pick(10.0, 12.0))
                    .font(bold())
                    .color(theme::with_alpha(accent, accent.a * a)),
                space::horizontal(),
                text(&t.time_label)
                    .size(theme::t().pick(8.0, 10.0))
                    .color(theme::with_alpha(theme::t().text_mute, a)),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
            text(crate::pages::fit(&message, 290.0, 11.0).into_owned())
                .size(11)
                .color(theme::with_alpha(theme::t().text_soft, a))
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(2)
        .width(Length::Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .padding([12, 16]);
    let content: Element<'a, Message> = if theme::t().is_material() {
        body.into()
    } else {
        column![line, body].into()
    };
    let card = container(content)
        .width(Length::Fill)
        .style(move |_t| container::Style {
            background: Some(Background::Color(theme::with_alpha(theme::t().surface, 0.95 * a))),
            border: theme::surface_border(
                theme::with_alpha(accent, accent.a * 0.2 * a),
                theme::t().radius.card,
            ),
            shadow: theme::t().pick(
                iced::Shadow::default(),
                iced::Shadow {
                    color: theme::with_alpha(theme::t().shadow, 0.3 * a),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                },
            ),
            ..Default::default()
        });
    if dx > 0.5 {
        float(card)
            .translate(move |_b, _v| Vector::new(dx, 0.0))
            .into()
    } else {
        card.into()
    }
}

/// The scan card's spinner: a three-quarter ring that turns once a second.
struct Spinner {
    turn: f32,
}

impl<M> canvas::Program<M> for Spinner {
    type State = ();

    fn draw(
        &self,
        _s: &(),
        renderer: &Renderer,
        _t: &Theme,
        bounds: Rectangle,
        _c: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let start = self.turn * std::f32::consts::TAU;
        let arc = Path::new(|p| {
            p.arc(canvas::path::Arc {
                center: c,
                radius: bounds.width / 2.0 - 1.5,
                start_angle: iced::Radians(start),
                end_angle: iced::Radians(start + std::f32::consts::TAU * 0.75),
            });
        });
        frame.stroke(
            &arc,
            Stroke::default().with_color(theme::t().positive).with_width(2.0),
        );
        vec![frame.into_geometry()]
    }
}

fn scan_card<'a>(s: &ScanState) -> Element<'a, Message> {
    let turn = if crate::motion::enabled() {
        s.started.elapsed().as_secs_f32().fract()
    } else {
        0.0
    };
    let mut header = row![
        Canvas::new(Spinner { turn }).width(16).height(16),
        text(theme::hud(scan_title(s))).size(12).font(bold()).color(theme::t().positive),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if s.phase == "replaygain" {
        header = header.push(space::horizontal()).push(orbit_tooltip(
            button(icons::icon("x", 12.0, theme::t().text_dim))
                .padding([3, 5])
                .style(theme::bare_button_style())
                .on_press(Message::CancelReplayGain),
            "Cancel ReplayGain scan".to_owned(),
            theme::t().warm,
            tooltip::Position::Left,
        ));
    }
    let mut col = column![header].spacing(12);
    if s.total > 0 {
        let done = ((s.scanned as f32 / s.total as f32).clamp(0.0, 1.0) * 1000.0) as u16;
        let bar = row![
            container(space::horizontal())
                .width(Length::FillPortion(done.max(1)))
                .height(3)
                .style(|_t| container::Style {
                    background: Some(Background::Gradient(
                        iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                            .add_stop(0.0, theme::t().positive)
                            .add_stop(1.0, theme::t().warm)
                            .into(),
                    )),
                    ..Default::default()
                }),
            container(space::horizontal())
                .width(Length::FillPortion(1000 - done.clamp(1, 999)))
                .height(3)
                .style(theme::fill_style(theme::t().line_soft)),
        ];
        col = col.push(bar);
    }
    container(col)
        .padding(16)
        .width(320)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::with_alpha(theme::t().surface, 0.95))),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        })
        .into()
}

fn lyrics_batch_card<'a>(b: &LyricsBatchState) -> Element<'a, Message> {
    let turn = if crate::motion::enabled() {
        b.started.elapsed().as_secs_f32().fract()
    } else {
        0.0
    };
    let title = if b.phase == "discovering" {
        "DISCOVERING_LYRICS...".to_owned()
    } else if b.discovered_total > 0 {
        format!("FETCHING_LYRICS [{}/{}]", b.processed, b.discovered_total)
    } else {
        "FETCHING_LYRICS...".to_owned()
    };
    let header = row![
        Canvas::new(Spinner { turn }).width(16).height(16),
        text(theme::hud(title)).size(12).font(bold()).color(theme::t().positive),
        space::horizontal(),
        orbit_tooltip(
            button(icons::icon("maximize2", 12.0, theme::t().text_dim))
                .padding([3, 5])
                .style(theme::bare_button_style())
                .on_press(Message::RestoreLyricsBatchModal),
            "Open batch lyrics window".to_owned(),
            theme::t().positive,
            tooltip::Position::Left,
        ),
        orbit_tooltip(
            button(icons::icon("x", 12.0, theme::t().text_dim))
                .padding([3, 5])
                .style(theme::bare_button_style())
                .on_press(Message::LyricsBatchCancel),
            "Cancel batch lyrics fetch".to_owned(),
            theme::t().warm,
            tooltip::Position::Left,
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut col = column![header].spacing(8);
    if !b.current_track.is_empty() {
        col = col.push(
            text(crate::pages::fit(&b.current_track, 286.0, 10.0).into_owned())
                .size(10)
                .color(theme::t().text_dim)
                .wrapping(Wrapping::None),
        );
    }
    if b.discovered_total > 0 {
        let done = ((b.processed as f32 / b.discovered_total as f32).clamp(0.0, 1.0) * 1000.0) as u16;
        let bar = row![
            container(space::horizontal())
                .width(Length::FillPortion(done.max(1)))
                .height(3)
                .style(|_t| container::Style {
                    background: Some(Background::Gradient(
                        iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                            .add_stop(0.0, theme::t().positive)
                            .add_stop(1.0, theme::t().active)
                            .into(),
                    )),
                    ..Default::default()
                }),
            container(space::horizontal())
                .width(Length::FillPortion(1000 - done.clamp(1, 999)))
                .height(3)
                .style(theme::fill_style(theme::t().line_soft)),
        ];
        col = col.push(bar);
    }
    container(col)
        .padding(16)
        .width(320)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::with_alpha(theme::t().surface, 0.95))),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        })
        .into()
}

/// The toasts, scan card, and minimized batch-lyrics progress card over the bottom right of the window.
pub fn layer(app: &App) -> Option<Element<'_, Message>> {
    let minimized_lyrics = app
        .lyrics_batch
        .as_ref()
        .filter(|b| b.running && b.minimized);
    if app.toasts.items.is_empty() && app.scan.is_none() && minimized_lyrics.is_none() {
        return None;
    }
    let now = Instant::now();
    let mut col = column![].spacing(8).align_x(Alignment::End);
    if !app.toasts.items.is_empty() {
        let cards: Vec<Element<'_, Message>> = app
            .toasts
            .items
            .iter()
            .map(|t| toast_card(t, now))
            .collect();
        col = col.push(container(column(cards).spacing(8)).width(360));
    }
    if let Some(b) = minimized_lyrics {
        col = col.push(crate::motion::enter(
            "lyricscard",
            crate::motion::EnterSpec::new(
                300,
                crate::motion::Ease::CubicOut,
                20.0,
                crate::motion::Fade::Cover(theme::t().surface),
            ),
            lyrics_batch_card(b),
        ));
    }
    if let Some(s) = &app.scan {
        // scancard[IsVisible=True]: rises 20 px and fades in over 300 ms (cubic-out), over its own background.
        col = col.push(crate::motion::enter(
            "scancard",
            crate::motion::EnterSpec::new(
                300,
                crate::motion::Ease::CubicOut,
                20.0,
                crate::motion::Fade::Cover(theme::t().surface),
            ),
            scan_card(s),
        ));
    }
    let right = if app.queue_open || app.audio_open {
        364.0
    } else {
        24.0
    };
    Some(
        container(col)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .padding(Padding {
                top: 0.0,
                right,
                bottom: 112.0,
                left: 0.0,
            })
            .into(),
    )
}
