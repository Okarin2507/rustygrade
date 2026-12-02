//! Squig.link-inspired Parametric EQ UI: interactive frequency-response canvas,
//! profile selector (built-in + user-created), preamp controls, filter band table,
//! and Equalizer APO `.txt` import/export actions.

use std::cell::RefCell;

use iced::widget::canvas::{self, Canvas, Path, Stroke, Text as CanvasText};
use iced::widget::{
    column, container, row, scrollable, space, text, text_input, tooltip,
};
use iced::{
    Alignment, Background, Color, Element, Length, Padding, Point, Rectangle, Size, mouse,
    window,
};
use rustygrade_core::{
    PEQ_MAX_BANDS, PEQ_MAX_FREQ, PEQ_MAX_GAIN, PEQ_MAX_Q, PEQ_MIN_FREQ, PEQ_MIN_GAIN, PEQ_MIN_Q,
    PEQ_RESPONSE_SAMPLE_RATE, PeqBand, PeqProfile,
};

use crate::motion::button;
use crate::theme;
use crate::views::{bold, orbit_tooltip};
use crate::{App, Message};

pub const PEQ_POPUP_WIDTH: f32 = 572.0;
const GRAPH_HEIGHT: f32 = 184.0;
const PLOT_LEFT: f32 = 34.0;
const PLOT_RIGHT: f32 = 12.0;
const PLOT_TOP: f32 = 14.0;
const PLOT_BOTTOM: f32 = 20.0;
const NODE_HIT_RADIUS: f32 = 14.0;
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(400);
const DRAG_THROTTLE: std::time::Duration = std::time::Duration::from_millis(33);
const PIXEL_SCROLL_STEP: f32 = 24.0;

const FREQ_TICKS: [(f64, &str); 10] = [
    (20.0, "20"),
    (50.0, "50"),
    (100.0, "100"),
    (200.0, "200"),
    (500.0, "500"),
    (1000.0, "1K"),
    (2000.0, "2K"),
    (5000.0, "5K"),
    (10000.0, "10K"),
    (20000.0, "20K"),
];

pub fn peq_section<'a>(app: &'a App, on: bool) -> Element<'a, Message> {
    let profile = &app.settings.peq_profile;
    let locked = app.direct_active;
    let mut col = column![];

    // Profile management toolbar: SAVE / IMPORT / EXPORT / RESET
    let toolbar = row![
        small_action_btn(
            if app.peq_ui.saving_profile {
                "CANCEL SAVE"
            } else {
                "+ SAVE AS"
            },
            app.peq_ui.saving_profile,
            false,
            Some(Message::TogglePeqSaveBar(!app.peq_ui.saving_profile)),
        ),
        small_action_btn("IMPORT", false, false, Some(Message::ImportPeqPick)),
        small_action_btn("EXPORT", false, false, Some(Message::ExportPeqPick)),
        space::horizontal(),
        small_action_btn(
            "RESET",
            false,
            locked,
            (!locked).then_some(Message::ResetPeqFlat),
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    col = col.push(
        container(toolbar)
            .padding(Padding {
                top: 6.0,
                right: 12.0,
                bottom: 4.0,
                left: 12.0,
            })
            .width(Length::Fill),
    );

    if app.peq_ui.saving_profile {
        let save_row = row![
            text_input("Profile name (e.g. IEM Harman)", &app.peq_ui.profile_name_buf)
                .size(11)
                .padding([5, 8])
                .style(peq_input_style)
                .on_input(Message::PeqSaveNameChanged)
                .on_submit(Message::SavePeqProfileSubmit),
            small_action_btn("SAVE", true, false, Some(Message::SavePeqProfileSubmit)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        col = col.push(
            container(save_row)
                .padding(Padding {
                    top: 2.0,
                    right: 12.0,
                    bottom: 6.0,
                    left: 12.0,
                })
                .width(Length::Fill),
        );
    }

    // Built-in presets (single compact row)
    let builtins = PeqProfile::builtin_presets();
    let builtin_row = row(builtins.into_iter().map(|p| {
        let active = profile.name.eq_ignore_ascii_case(&p.name);
        let msg = (!locked).then_some(Message::SelectPeqProfile(p.name.clone()));
        preset_chip(p.name, active, locked, msg)
    }))
    .spacing(4);
    col = col.push(
        container(builtin_row)
            .padding(Padding {
                top: 2.0,
                right: 12.0,
                bottom: 4.0,
                left: 12.0,
            })
            .width(Length::Fill),
    );

    // User-saved & imported profiles
    if !app.settings.peq_profiles.is_empty() {
        let mut user_rows = column![].spacing(4);
        for chunk in app.settings.peq_profiles.chunks(3) {
            let mut r = row![].spacing(4);
            for up in chunk {
                let active = profile.name.eq_ignore_ascii_case(&up.name);
                let select_btn = button(
                    text(truncate_name(&up.name, 18))
                        .size(9)
                        .font(bold())
                        .wrapping(text::Wrapping::None),
                )
                .padding([5, 8])
                .width(Length::Fill)
                .style(chip_style(active, locked))
                .on_press_maybe((!locked).then_some(Message::SelectPeqProfile(up.name.clone())));
                let del_btn = button(text("×").size(10).font(bold()))
                    .padding([5, 6])
                    .style(delete_chip_style)
                    .on_press(Message::DeletePeqProfile(up.name.clone()));
                r = r.push(
                    row![select_btn, del_btn]
                        .width(Length::FillPortion(1))
                        .align_y(Alignment::Center),
                );
            }
            user_rows = user_rows.push(r);
        }
        col = col.push(
            container(user_rows)
                .padding(Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 6.0,
                    left: 12.0,
                })
                .width(Length::Fill),
        );
    }

    // Frequency response canvas (Squig.link style)
    let graph = Canvas::new(PeqGraph {
        profile: profile.clone(),
        selected: app.peq_ui.selected_band,
        active: on,
        interactive: !locked,
    })
    .width(Length::Fill)
    .height(GRAPH_HEIGHT);
    col = col.push(
        container(graph)
            .padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 2.0,
                left: 12.0,
            })
            .width(Length::Fill),
    );
    col = col.push(
        container(
            text(theme::hud(if locked {
                "LOCKED BY BIT-PERFECT DIRECT OUTPUT. EXPORT REMAINS AVAILABLE."
            } else {
                "DRAG NODES (FREQ / GAIN) · SCROLL WHEEL FOR Q · DOUBLE-CLICK NODE RESETS GAIN"
            }))
            .size(theme::t().pick(8.0, 10.0))
            .color(theme::t().text_hint),
        )
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 6.0,
            left: 12.0,
        }),
    );

    // Preamp bar
    let eff_preamp = profile.effective_preamp_db();
    let preamp_auto_btn = button(
        text(theme::hud(if profile.auto_preamp {
            "AUTO"
        } else {
            "MANUAL"
        }))
        .size(theme::t().pick(9.0, 11.0))
        .font(bold()),
    )
    .padding([4, 8])
    .style(chip_style(profile.auto_preamp, locked))
    .on_press_maybe((!locked).then_some(Message::PeqToggleAutoPreamp));

    let preamp_controls: Element<'a, Message> = if profile.auto_preamp {
        row![
            text(theme::hud("PREAMP"))
                .size(theme::t().pick(9.0, 11.0))
                .font(bold())
                .color(theme::t().text_dim),
            orbit_tooltip(
                preamp_auto_btn,
                "AUTO HEADROOM COMPUTED FROM CURVE PEAK TO PREVENT CLIPPING (SQUIG.LINK STYLE)".to_owned(),
                theme::t().positive,
                tooltip::Position::Top,
            ),
            text(format!("{eff_preamp:+.1} dB"))
                .size(10)
                .font(bold())
                .color(if on { theme::t().active } else { theme::t().text_subtle }),
            space::horizontal(),
            text(theme::hud(format!("{} / {PEQ_MAX_BANDS} FILTERS", profile.bands.len())))
                .size(theme::t().pick(9.0, 11.0))
                .color(theme::t().text_mute),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![
            text(theme::hud("PREAMP"))
                .size(theme::t().pick(9.0, 11.0))
                .font(bold())
                .color(theme::t().text_dim),
            preamp_auto_btn,
            small_step_btn("-", locked, (!locked).then_some(Message::PeqPreampStep(-0.5))),
            container(
                text_input(&theme::hud("0.0"), &app.peq_ui.preamp_buf)
                    .size(10)
                    .padding([3, 6])
                    .style(peq_input_style)
                    .on_input_maybe((!locked).then_some(Message::PeqPreampInput))
                    .on_submit(Message::PeqPreampCommit),
            )
            .width(54),
            small_step_btn("+", locked, (!locked).then_some(Message::PeqPreampStep(0.5))),
            text("dB").size(theme::t().pick(9.0, 11.0)).color(theme::t().text_mute),
            space::horizontal(),
            text(theme::hud(format!("{} / {PEQ_MAX_BANDS} FILTERS", profile.bands.len())))
                .size(theme::t().pick(9.0, 11.0))
                .color(theme::t().text_mute),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    col = col.push(
        container(preamp_controls)
            .padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 6.0,
                left: 12.0,
            })
            .width(Length::Fill),
    );

    // Band table header + Add Band button
    let can_add = !locked && profile.bands.len() < PEQ_MAX_BANDS;
    let table_head = row![
        container(text("#").size(theme::t().pick(8.0, 10.0)).font(bold()).color(theme::t().text_mute))
            .width(24)
            .align_x(Alignment::Center),
        container(text(theme::hud("ON")).size(theme::t().pick(8.0, 10.0)).font(bold()).color(theme::t().text_mute))
            .width(34)
            .align_x(Alignment::Center),
        container(text(theme::hud("TYPE")).size(theme::t().pick(8.0, 10.0)).font(bold()).color(theme::t().text_mute))
            .width(52)
            .align_x(Alignment::Center),
        container(text(theme::hud("FREQ (HZ)")).size(theme::t().pick(8.0, 10.0)).font(bold()).color(theme::t().text_mute))
            .width(Length::FillPortion(3)),
        container(text(theme::hud("GAIN (DB)")).size(theme::t().pick(8.0, 10.0)).font(bold()).color(theme::t().text_mute))
            .width(Length::FillPortion(3)),
        container(text("Q").size(theme::t().pick(8.0, 10.0)).font(bold()).color(theme::t().text_mute))
            .width(Length::FillPortion(2)),
        button(text(theme::hud("+ ADD")).size(theme::t().pick(8.0, 10.0)).font(bold()))
            .padding([3, 8])
            .style(chip_style(false, !can_add))
            .on_press_maybe(can_add.then_some(Message::PeqAddBand)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    col = col.push(
        container(table_head)
            .padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 4.0,
                left: 12.0,
            })
            .width(Length::Fill)
            .style(|_t| container::Style {
                background: Some(Background::Color(theme::t().surface_deep)),
                border: theme::surface_border(theme::t().line_soft, 0.0),
                ..Default::default()
            }),
    );

    // Filter rows (scrollable up to 176 px)
    let mut band_rows = column![].spacing(3).padding(Padding {
        top: 4.0,
        right: 12.0,
        bottom: 6.0,
        left: 12.0,
    });
    if profile.bands.is_empty() {
        band_rows = band_rows.push(
            container(
                text(theme::hud("NO FILTER BANDS — CLICK + ADD OR IMPORT A SQUIG.LINK / APO FILE"))
                    .size(theme::t().pick(9.0, 11.0))
                    .color(theme::t().text_mute),
            )
            .padding([14, 8])
            .width(Length::Fill)
            .align_x(Alignment::Center),
        );
    } else {
        for (i, band) in profile.bands.iter().enumerate() {
            let selected = app.peq_ui.selected_band == Some(i);
            let inputs = app.peq_ui.band_inputs.get(i);
            let freq_val = inputs.map(|s| s.freq.as_str()).unwrap_or("");
            let gain_val = inputs.map(|s| s.gain.as_str()).unwrap_or("");
            let q_val = inputs.map(|s| s.q.as_str()).unwrap_or("");

            let num_btn = button(
                container(text(format!("{}", i + 1)).size(theme::t().pick(9.0, 11.0)).font(bold()))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(24)
            .padding([4, 2])
            .style(band_num_style(selected, band.enabled && on))
            .on_press(Message::PeqSelectBand(if selected { None } else { Some(i) }));

            let on_btn = button(
                container(
                    text(theme::hud(if band.enabled { "ON" } else { "OFF" }))
                        .size(theme::t().pick(8.0, 10.0))
                        .font(bold()),
                )
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(34)
            .padding([4, 2])
            .style(chip_style(band.enabled && !locked, locked))
            .on_press_maybe((!locked).then_some(Message::PeqToggleBand(i)));

            let type_btn = button(
                container(text(band.filter_type.code()).size(9).font(bold()))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(52)
            .padding([4, 4])
            .style(type_chip_style(locked))
            .on_press_maybe((!locked).then_some(Message::PeqCycleBandType(i)));

            let freq_in = container(
                text_input(&theme::hud("1000"), freq_val)
                    .size(10)
                    .padding([3, 6])
                    .style(peq_input_style)
                    .on_input_maybe((!locked).then_some(move |v| Message::PeqBandFreqInput(i, v)))
                    .on_submit(Message::PeqBandInputCommit(i)),
            )
            .width(Length::FillPortion(3));

            let gain_el: Element<'a, Message> = if band.filter_type.uses_gain() {
                container(
                    text_input(&theme::hud("0.0"), gain_val)
                        .size(10)
                        .padding([3, 6])
                        .style(peq_input_style)
                        .on_input_maybe(
                            (!locked).then_some(move |v| Message::PeqBandGainInput(i, v)),
                        )
                        .on_submit(Message::PeqBandInputCommit(i)),
                )
                .width(Length::FillPortion(3))
                .into()
            } else {
                container(text("—").size(10).color(theme::t().text_mute))
                    .width(Length::FillPortion(3))
                    .align_x(Alignment::Center)
                    .into()
            };

            let q_in = container(
                text_input(&theme::hud("1.41"), q_val)
                    .size(10)
                    .padding([3, 6])
                    .style(peq_input_style)
                    .on_input_maybe((!locked).then_some(move |v| Message::PeqBandQInput(i, v)))
                    .on_submit(Message::PeqBandInputCommit(i)),
            )
            .width(Length::FillPortion(2));

            let rm_btn = button(
                container(text("×").size(11).font(bold()))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .width(44)
            .padding([3, 4])
            .style(delete_chip_style)
            .on_press_maybe((!locked).then_some(Message::PeqRemoveBand(i)));

            let row_widget = row![num_btn, on_btn, type_btn, freq_in, gain_el, q_in, rm_btn]
                .spacing(6)
                .align_y(Alignment::Center);

            band_rows = band_rows.push(
                container(row_widget)
                    .padding([2, 3])
                    .width(Length::Fill)
                    .style(move |_t| container::Style {
                        background: selected.then_some(Background::Color(theme::t().pick(
                            theme::with_alpha(theme::t().active, 0.06),
                            theme::t().active_container,
                        ))),
                        border: theme::surface_border(
                            if selected {
                                theme::t().pick(
                                    theme::with_alpha(theme::t().active, 0.35),
                                    Color::TRANSPARENT,
                                )
                            } else {
                                Color::TRANSPARENT
                            },
                            theme::t().radius.row,
                        ),
                        ..Default::default()
                    }),
            );
        }
    }
    col = col.push(
        container(
            scrollable(band_rows)
                .height(Length::Shrink)
                .style(theme::scroll_style),
        )
            .max_height(180.0)
            .width(Length::Fill),
    );

    col.into()
}

// ---------- Interactive Frequency Response Canvas ----------

struct PeqGraph {
    profile: PeqProfile,
    selected: Option<usize>,
    active: bool,
    interactive: bool,
}

#[derive(Default)]
struct PeqGraphState {
    dragging: Option<usize>,
    /// Y-axis half-range frozen at drag start so crossing ±11.5 dB never jumps the node under the cursor.
    drag_range: Option<f64>,
    last_drag_emit: Option<std::time::Instant>,
    pending_drag_pos: Option<(usize, f64, f64)>,
    last_click: Option<(usize, std::time::Instant)>,
    wheel_accum: f32,
    cache: canvas::Cache,
    last_key: RefCell<Option<GraphCacheKey>>,
}

#[derive(PartialEq)]
struct GraphCacheKey {
    bands: Vec<(bool, u8, i32, i32, i32)>,
    selected: Option<usize>,
    active: bool,
    range: i32,
    width: i32,
    height: i32,
    /// A theme switch must redraw the cached graph.
    tokens: crate::theme::Tokens,
}

impl GraphCacheKey {
    fn from(
        profile: &PeqProfile,
        selected: Option<usize>,
        active: bool,
        range: f64,
        size: Size,
    ) -> Self {
        Self {
            bands: profile
                .bands
                .iter()
                .map(|b| {
                    (
                        b.enabled,
                        b.filter_type as u8,
                        (b.freq * 10.0).round() as i32,
                        (b.gain * 10.0).round() as i32,
                        (b.q * 100.0).round() as i32,
                    )
                })
                .collect(),
            selected,
            active,
            range: range.round() as i32,
            width: size.width.round() as i32,
            height: size.height.round() as i32,
            tokens: crate::theme::t(),
        }
    }
}

fn plot_rect(bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: PLOT_LEFT,
        y: PLOT_TOP,
        width: (bounds.width - PLOT_LEFT - PLOT_RIGHT).max(10.0),
        height: (bounds.height - PLOT_TOP - PLOT_BOTTOM).max(10.0),
    }
}

/// Dynamic Y-axis half-range (12, 18, or 24 dB) based on bands and combined peak.
fn db_range_for(profile: &PeqProfile) -> f64 {
    let mut max_abs = 0.0_f64;
    for b in &profile.bands {
        if b.filter_type.uses_gain() {
            max_abs = max_abs.max(b.gain.abs());
        }
    }
    let lo = PEQ_MIN_FREQ.ln();
    let hi = PEQ_MAX_FREQ.ln();
    for i in 0..=48 {
        let f = (lo + (hi - lo) * (i as f64 / 48.0)).exp();
        max_abs = max_abs.max(profile.response_db(f).abs());
    }
    if max_abs > 17.0 {
        24.0
    } else if max_abs > 11.5 {
        18.0
    } else {
        12.0
    }
}

pub(crate) fn freq_to_x(plot: Rectangle, freq: f64) -> f32 {
    let f = freq.clamp(PEQ_MIN_FREQ, PEQ_MAX_FREQ);
    let t = (f.ln() - PEQ_MIN_FREQ.ln()) / (PEQ_MAX_FREQ.ln() - PEQ_MIN_FREQ.ln());
    plot.x + (t as f32) * plot.width
}

pub(crate) fn x_to_freq(plot: Rectangle, x: f32) -> f64 {
    if plot.width <= 0.0 {
        return 1000.0;
    }
    let t = ((x - plot.x) / plot.width).clamp(0.0, 1.0) as f64;
    let f = (PEQ_MIN_FREQ.ln() + t * (PEQ_MAX_FREQ.ln() - PEQ_MIN_FREQ.ln())).exp();
    // Clean rounding: 0.1 Hz below 100 Hz, 1 Hz up to 1 kHz, 10 Hz above.
    let rounded = if f < 100.0 {
        (f * 10.0).round() / 10.0
    } else if f < 1000.0 {
        f.round()
    } else {
        (f / 10.0).round() * 10.0
    };
    rounded.clamp(PEQ_MIN_FREQ, PEQ_MAX_FREQ)
}

pub(crate) fn db_to_y(plot: Rectangle, db: f64, range: f64) -> f32 {
    let clamped = db.clamp(-range, range);
    let t = (range - clamped) / (2.0 * range);
    plot.y + (t as f32) * plot.height
}

pub(crate) fn y_to_db(plot: Rectangle, y: f32, range: f64) -> f64 {
    if plot.height <= 0.0 {
        return 0.0;
    }
    let t = ((y - plot.y) / plot.height).clamp(0.0, 1.0) as f64;
    let db = range - t * (2.0 * range);
    ((db * 10.0).round() / 10.0).clamp(PEQ_MIN_GAIN, PEQ_MAX_GAIN)
}

fn node_pos(plot: Rectangle, band: &PeqBand, range: f64) -> Point {
    let y_db = if band.filter_type.uses_gain() {
        band.gain
    } else {
        0.0
    };
    Point::new(freq_to_x(plot, band.freq), db_to_y(plot, y_db, range))
}

fn hit_test_node(plot: Rectangle, bands: &[PeqBand], range: f64, p: Point) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, b) in bands.iter().enumerate() {
        let np = node_pos(plot, b, range);
        let d = ((p.x - np.x).powi(2) + (p.y - np.y).powi(2)).sqrt();
        if d <= NODE_HIT_RADIUS && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

impl canvas::Program<Message> for PeqGraph {
    type State = PeqGraphState;

    fn update(
        &self,
        state: &mut PeqGraphState,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if !self.interactive {
            state.dragging = None;
            state.drag_range = None;
            state.pending_drag_pos = None;
            state.last_click = None;
            state.wheel_accum = 0.0;
            return None;
        }
        if let iced::Event::Window(window::Event::Unfocused) = event {
            state.dragging = None;
            state.drag_range = None;
            state.pending_drag_pos = None;
            state.last_click = None;
            state.wheel_accum = 0.0;
            return None;
        }

        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_in(bounds)?;
                let plot = plot_rect(bounds);
                let range = db_range_for(&self.profile);
                if let Some(idx) = hit_test_node(plot, &self.profile.bands, range, p) {
                    let now = std::time::Instant::now();
                    if state
                        .last_click
                        .is_some_and(|(b, at)| b == idx && now.duration_since(at) <= DOUBLE_CLICK)
                    {
                        state.last_click = None;
                        state.dragging = None;
                        state.drag_range = None;
                        state.pending_drag_pos = None;
                        let freq = self.profile.bands[idx].freq;
                        return Some(
                            canvas::Action::publish(Message::PeqDragBand {
                                band: idx,
                                freq,
                                gain: 0.0,
                            })
                            .and_capture(),
                        );
                    }
                    state.last_click = Some((idx, now));
                    state.dragging = Some(idx);
                    state.drag_range = Some(range);
                    state.last_drag_emit = None;
                    state.pending_drag_pos = None;
                    return Some(
                        canvas::Action::publish(Message::PeqSelectBand(Some(idx))).and_capture(),
                    );
                }
                if p.x >= plot.x
                    && p.x <= plot.x + plot.width
                    && p.y >= plot.y
                    && p.y <= plot.y + plot.height
                {
                    return Some(
                        canvas::Action::publish(Message::PeqSelectBand(None)).and_capture(),
                    );
                }
                None
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let idx = state.dragging?;
                let plot = plot_rect(bounds);
                let range = state
                    .drag_range
                    .unwrap_or_else(|| db_range_for(&self.profile));
                let local = Point::new(position.x - bounds.x, position.y - bounds.y);
                let freq = x_to_freq(plot, local.x);
                let gain = y_to_db(plot, local.y, range);
                state.last_click = None;
                if let Some(b) = self.profile.bands.get(idx)
                    && (b.freq - freq).abs() < 0.05
                    && (!b.filter_type.uses_gain() || (b.gain - gain).abs() < 0.05)
                {
                    return None;
                }
                let now = std::time::Instant::now();
                if state
                    .last_drag_emit
                    .is_some_and(|at| now.duration_since(at) < DRAG_THROTTLE)
                {
                    state.pending_drag_pos = Some((idx, freq, gain));
                    return Some(canvas::Action::capture());
                }
                state.last_drag_emit = Some(now);
                state.pending_drag_pos = None;
                Some(
                    canvas::Action::publish(Message::PeqDragBand {
                        band: idx,
                        freq,
                        gain,
                    })
                    .and_capture(),
                )
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag_range = None;
                state.last_drag_emit = None;
                let was_dragging = state.dragging.take().is_some();
                if let Some((band, freq, gain)) = state.pending_drag_pos.take() {
                    return Some(
                        canvas::Action::publish(Message::PeqDragBand { band, freq, gain })
                            .and_capture(),
                    );
                }
                was_dragging.then(canvas::Action::capture)
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let p = cursor.position_in(bounds)?;
                let plot = plot_rect(bounds);
                let range = state
                    .drag_range
                    .unwrap_or_else(|| db_range_for(&self.profile));
                let target = hit_test_node(plot, &self.profile.bands, range, p).or(self.selected)?;
                let band = self.profile.bands.get(target)?;
                let steps: f64 = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => {
                        if *y == 0.0 {
                            return None;
                        }
                        state.wheel_accum = 0.0;
                        if *y > 0.0 { 1.0 } else { -1.0 }
                    }
                    mouse::ScrollDelta::Pixels { y, .. } => {
                        if *y == 0.0 {
                            return None;
                        }
                        state.wheel_accum += *y;
                        if state.wheel_accum.abs() < PIXEL_SCROLL_STEP {
                            return Some(canvas::Action::capture());
                        }
                        let s = if state.wheel_accum > 0.0 { 1.0 } else { -1.0 };
                        state.wheel_accum -= s * PIXEL_SCROLL_STEP;
                        f64::from(s)
                    }
                };
                let factor = if steps > 0.0 { 1.1 } else { 1.0 / 1.1 };
                let next_q = (band.q * factor).clamp(PEQ_MIN_Q, PEQ_MAX_Q);
                Some(
                    canvas::Action::publish(Message::PeqScrollBandQ {
                        band: target,
                        q: next_q,
                    })
                    .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &PeqGraphState,
        renderer: &iced::Renderer,
        _t: &iced::Theme,
        bounds: Rectangle,
        _c: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let range = state
            .drag_range
            .unwrap_or_else(|| db_range_for(&self.profile));
        let key = GraphCacheKey::from(&self.profile, self.selected, self.active, range, bounds.size());
        {
            let mut last = state.last_key.borrow_mut();
            if last.as_ref() != Some(&key) {
                *last = Some(key);
                state.cache.clear();
            }
        }

        let geometry = state.cache.draw(renderer, bounds.size(), |frame| {
            let plot = plot_rect(bounds);

            // Graph frame background
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), theme::t().surface_deep);
            frame.stroke(
                &Path::rectangle(Point::new(0.5, 0.5), Size::new(bounds.width - 1.0, bounds.height - 1.0)),
                Stroke::default().with_color(theme::t().line).with_width(1.0),
            );

            // Horizontal dB grid lines + axis labels
            let half = range / 2.0;
            let db_lines = [range, half, 0.0, -half, -range];
            for &db in &db_lines {
                let y = db_to_y(plot, db, range);
                let is_zero = db.abs() < 0.01;
                frame.stroke(
                    &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
                    Stroke::default()
                        .with_color(if is_zero { theme::t().text_mute } else { theme::t().line_soft })
                        .with_width(if is_zero { 1.2 } else { 1.0 }),
                );
                let label = if db > 0.0 {
                    format!("+{}", db as i32)
                } else {
                    format!("{}", db as i32)
                };
                frame.fill_text(CanvasText {
                    content: label,
                    position: Point::new(plot.x - 5.0, y),
                    color: if is_zero { theme::t().text_subtle } else { theme::t().text_mute },
                    size: iced::Pixels(8.0),
                    align_x: iced::alignment::Horizontal::Right.into(),
                    align_y: iced::alignment::Vertical::Center,
                    font: theme::canvas_font(iced::font::Weight::Normal),
                    ..CanvasText::default()
                });
            }

            // Vertical log-frequency grid lines + axis labels
            for &(hz, label) in &FREQ_TICKS {
                let x = freq_to_x(plot, hz);
                frame.stroke(
                    &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
                    Stroke::default().with_color(theme::t().line_soft).with_width(1.0),
                );
                frame.fill_text(CanvasText {
                    content: label.to_owned(),
                    position: Point::new(x, plot.y + plot.height + 5.0),
                    color: theme::t().text_mute,
                    size: iced::Pixels(8.0),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Top,
                    font: theme::canvas_font(iced::font::Weight::Normal),
                    ..CanvasText::default()
                });
            }

            let samples = (plot.width.round() as usize).clamp(80, 260);
            let zero_y = db_to_y(plot, 0.0, range);

            // Selected band's individual frequency response curve (Squig.link accent)
            if let Some(sel) = self.selected
                && let Some(band) = self.profile.bands.get(sel)
                && band.enabled
            {
                let sel_path = Path::new(|b| {
                    for i in 0..=samples {
                        let t = i as f32 / samples as f32;
                        let x = plot.x + t * plot.width;
                        let f = x_to_freq_raw(t as f64);
                        let db = band.magnitude_db(f, PEQ_RESPONSE_SAMPLE_RATE);
                        let y = db_to_y(plot, db, range);
                        if i == 0 {
                            b.move_to(Point::new(x, y));
                        } else {
                            b.line_to(Point::new(x, y));
                        }
                    }
                });
                frame.stroke(
                    &sel_path,
                    Stroke::default()
                        .with_color(theme::with_alpha(theme::t().positive, 0.55))
                        .with_width(1.3),
                );
            }

            // Combined frequency response curve + translucent area fill to 0 dB
            let mut pts = Vec::with_capacity(samples + 1);
            for i in 0..=samples {
                let t = i as f32 / samples as f32;
                let x = plot.x + t * plot.width;
                let f = x_to_freq_raw(t as f64);
                let db = self.profile.response_db(f);
                let y = db_to_y(plot, db, range);
                pts.push(Point::new(x, y));
            }

            let curve_color = if self.active {
                theme::t().active
            } else {
                theme::t().text_mute
            };
            let fill_color = if self.active {
                theme::with_alpha(theme::t().active, 0.14)
            } else {
                theme::with_alpha(theme::t().text_mute, 0.07)
            };

            if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
                let fill_path = Path::new(|b| {
                    b.move_to(Point::new(first.x, zero_y));
                    for &p in &pts {
                        b.line_to(p);
                    }
                    b.line_to(Point::new(last.x, zero_y));
                    b.close();
                });
                frame.fill(&fill_path, fill_color);

                let stroke_path = Path::new(|b| {
                    b.move_to(first);
                    for &p in &pts[1..] {
                        b.line_to(p);
                    }
                });
                frame.stroke(
                    &stroke_path,
                    Stroke::default().with_color(curve_color).with_width(2.0),
                );
            }

            // Filter nodes
            for (i, band) in self.profile.bands.iter().enumerate() {
                let np = node_pos(plot, band, range);
                let is_sel = self.selected == Some(i);
                let radius = if is_sel { 8.5 } else { 7.0 };

                if band.enabled {
                    let node_fill = if is_sel {
                        theme::t().warm
                    } else if self.active {
                        theme::t().active
                    } else {
                        theme::t().line_strong
                    };
                    frame.fill(&Path::circle(np, radius), node_fill);
                    frame.stroke(
                        &Path::circle(np, radius),
                        Stroke::default()
                            .with_color(if is_sel { theme::t().text_strong } else { theme::t().background })
                            .with_width(if is_sel { 1.5 } else { 1.0 }),
                    );
                    frame.fill_text(CanvasText {
                        content: format!("{}", i + 1),
                        position: np,
                        color: theme::t().on_fill,
                        size: iced::Pixels(8.5),
                        font: theme::canvas_font(bold().weight),
                        align_x: iced::alignment::Horizontal::Center.into(),
                        align_y: iced::alignment::Vertical::Center,
                        ..CanvasText::default()
                    });
                } else {
                    frame.fill(&Path::circle(np, radius), theme::t().surface_deep);
                    frame.stroke(
                        &Path::circle(np, radius),
                        Stroke::default()
                            .with_color(if is_sel { theme::t().warm } else { theme::t().text_mute })
                            .with_width(1.2),
                    );
                    frame.fill_text(CanvasText {
                        content: format!("{}", i + 1),
                        position: np,
                        color: theme::t().text_mute,
                        size: iced::Pixels(8.0),
                        align_x: iced::alignment::Horizontal::Center.into(),
                        align_y: iced::alignment::Vertical::Center,
                        font: theme::canvas_font(iced::font::Weight::Normal),
                        ..CanvasText::default()
                    });
                }
            }

            // Selected-band HUD readout in top-right corner
            if let Some(sel) = self.selected
                && let Some(b) = self.profile.bands.get(sel)
            {
                let f_str = if b.freq >= 1000.0 {
                    format!("{:.2} kHz", b.freq / 1000.0)
                } else {
                    format!("{:.0} Hz", b.freq)
                };
                let hud = if b.filter_type.uses_gain() {
                    format!(
                        "#{} {} · {} · {:+.1} dB · Q {:.2}",
                        sel + 1,
                        b.filter_type.code(),
                        f_str,
                        b.gain,
                        b.q
                    )
                } else {
                    format!(
                        "#{} {} · {} · Q {:.2}",
                        sel + 1,
                        b.filter_type.code(),
                        f_str,
                        b.q
                    )
                };
                frame.fill_text(CanvasText {
                    content: hud,
                    position: Point::new(plot.x + plot.width - 4.0, plot.y + 2.0),
                    color: theme::t().positive,
                    size: iced::Pixels(9.0),
                    font: theme::canvas_font(bold().weight),
                    align_x: iced::alignment::Horizontal::Right.into(),
                    align_y: iced::alignment::Vertical::Top,
                    ..CanvasText::default()
                });
            }
        });

        vec![geometry]
    }

    fn mouse_interaction(
        &self,
        state: &PeqGraphState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !self.interactive {
            return mouse::Interaction::default();
        }
        if state.dragging.is_some() {
            return mouse::Interaction::Grabbing;
        }
        if let Some(p) = cursor.position_in(bounds) {
            let plot = plot_rect(bounds);
            let range = db_range_for(&self.profile);
            if hit_test_node(plot, &self.profile.bands, range, p).is_some() {
                return mouse::Interaction::Grab;
            }
        }
        mouse::Interaction::default()
    }
}

fn x_to_freq_raw(t: f64) -> f64 {
    (PEQ_MIN_FREQ.ln() + t.clamp(0.0, 1.0) * (PEQ_MAX_FREQ.ln() - PEQ_MIN_FREQ.ln())).exp()
}

// ---------- Compact Lonetrail Button / Input Styles ----------

fn truncate_name(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn preset_chip<'a>(
    label: String,
    active: bool,
    locked: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    button(
        container(text(label).size(9).font(bold()))
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 4])
    .style(chip_style(active, locked))
    .on_press_maybe(msg)
    .into()
}

fn small_action_btn<'a>(
    label: &'a str,
    accent: bool,
    locked: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    button(text(theme::hud(label)).size(theme::t().pick(9.0, 11.0)).font(bold()))
        .padding([5, 10])
        .style(chip_style(accent, locked))
        .on_press_maybe(msg)
        .into()
}

fn small_step_btn<'a>(
    label: &'a str,
    locked: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    button(
        container(text(label).size(10).font(bold()))
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .width(22)
    .padding([3, 2])
    .style(chip_style(false, locked))
    .on_press_maybe(msg)
    .into()
}

fn chip_style(active: bool, locked: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, s| {
        let hover = !locked && matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if active {
                theme::t().pick(theme::t().active, theme::t().active_container)
            } else if hover {
                theme::t().pick(theme::t().line_soft, theme::t().hover)
            } else {
                theme::t().raised
            })),
            text_color: if active {
                theme::t().pick(theme::t().on_fill, theme::t().on_active_container)
            } else if locked {
                theme::t().text_mute
            } else if hover {
                theme::t().text_strong
            } else {
                theme::t().text_subtle
            },
            border: theme::control_border(
                if active { theme::t().active_border } else { theme::t().line },
                theme::t().radius.control,
            ),
            ..Default::default()
        }
    }
}

fn type_chip_style(locked: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, s| {
        let hover = !locked && matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hover {
                theme::t().pick(theme::t().line_soft, theme::t().hover)
            } else {
                theme::t().surface_deep
            })),
            text_color: if locked { theme::t().text_mute } else { theme::t().positive },
            border: theme::control_border(
                if hover { theme::t().positive } else { theme::t().line },
                theme::t().radius.control,
            ),
            ..Default::default()
        }
    }
}

fn band_num_style(
    selected: bool,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_t, s| {
        let hover = matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if selected {
                theme::t().pick(theme::t().warm, theme::t().active_container)
            } else if hover {
                theme::t().pick(theme::t().line_soft, theme::t().hover)
            } else {
                theme::t().surface_deep
            })),
            text_color: if selected {
                theme::t().pick(theme::t().on_fill, theme::t().on_active_container)
            } else if active {
                theme::t().active
            } else {
                theme::t().text_mute
            },
            border: theme::control_border(
                if selected {
                    theme::t().pick(theme::t().warm, theme::t().active_border)
                } else {
                    theme::t().line
                },
                theme::t().radius.control,
            ),
            ..Default::default()
        }
    }
}

fn delete_chip_style(_t: &iced::Theme, s: button::Status) -> button::Style {
    let hover = matches!(s, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(if hover {
            theme::with_alpha(theme::t().warm, 0.16)
        } else {
            theme::t().surface_deep
        })),
        text_color: if hover {
            theme::t().warm
        } else {
            theme::t().text_mute
        },
        border: theme::control_border(
            if hover { theme::t().warm } else { theme::t().line },
            theme::t().radius.control,
        ),
        ..Default::default()
    }
}

fn peq_input_style(_t: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(
            theme::t().pick(theme::t().surface_deep, theme::t().field),
        ),
        border: theme::control_border(
            if focused {
                theme::t().active
            } else {
                theme::t().pick(theme::t().line, Color::TRANSPARENT)
            },
            theme::t().radius.field,
        ),
        icon: theme::t().text_mute,
        placeholder: theme::t().text_mute,
        value: theme::t().text,
        selection: theme::with_alpha(theme::t().active, 0.35),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_frequency_and_db_axis_roundtrip() {
        let plot = Rectangle {
            x: 34.0,
            y: 14.0,
            width: 500.0,
            height: 150.0,
        };
        for &hz in &[20.0, 100.0, 440.0, 1000.0, 8000.0, 20000.0] {
            let x = freq_to_x(plot, hz);
            let back = x_to_freq(plot, x);
            assert!(
                (back - hz).abs() / hz < 0.02,
                "freq roundtrip failed for {hz}: got {back}"
            );
        }
        assert!((y_to_db(plot, db_to_y(plot, 12.0, 12.0), 12.0) - 12.0).abs() < 0.1);
        assert!((y_to_db(plot, db_to_y(plot, 0.0, 12.0), 12.0)).abs() < 0.1);
        assert!((y_to_db(plot, db_to_y(plot, -6.5, 12.0), 12.0) + 6.5).abs() < 0.1);
    }
}
