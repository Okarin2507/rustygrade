//! Squig.link-inspired Parametric EQ UI (Settings → Equalizer): interactive frequency-response
//! canvas, profile selector (built-in + user-created), preamp controls, filter band table, and
//! Equalizer APO `.txt` import/export actions; plus the read-only curve of the sound popup.

use std::cell::RefCell;

use iced::widget::canvas::{self, Canvas, Path, Stroke, Text as CanvasText};
use iced::widget::{
    column, container, pick_list, row, scrollable, space, text, text_input, toggler, tooltip,
};
use iced::{
    Alignment, Background, Color, Element, Length, Padding, Point, Rectangle, Size, mouse,
    window,
};
use rustygrade_core::{
    PEQ_MAX_BANDS, PEQ_MAX_FREQ, PEQ_MAX_GAIN, PEQ_MAX_Q, PEQ_MIN_FREQ, PEQ_MIN_GAIN, PEQ_MIN_Q,
    PEQ_RESPONSE_SAMPLE_RATE, PeqBand, PeqFilterType, PeqProfile,
};

use crate::motion::button;
use crate::theme;
use crate::views::{bold, orbit_tooltip};
use crate::{App, Message};

const PLOT_LEFT: f32 = 38.0;
const PLOT_RIGHT: f32 = 14.0;
const PLOT_TOP: f32 = 14.0;
const PLOT_BOTTOM: f32 = 24.0;
const AXIS_TEXT: f32 = 10.0;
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

/// Body text, small labels, and the response graph's height on the equalizer page.
const PAGE_TEXT: f32 = 13.0;
const PAGE_SMALL: f32 = 11.0;
const PAGE_GRAPH_HEIGHT: f32 = 300.0;
/// The equalizer page's scrollable.
pub const EQ_PAGE_SCROLL: &str = "equalizer-page";

/// A profile's name as shown: the built-in presets are worded like the rest of the UI, a user's
/// own profile name as typed.
pub fn profile_display_name(name: &str) -> String {
    if PeqProfile::is_builtin_name(name) {
        theme::hud(name).into_owned()
    } else {
        name.to_owned()
    }
}

/// The read-only curve in the sound popup.
const MINI_GRAPH_HEIGHT: f32 = 56.0;

/// A filter type as the band table's dropdown names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TypeOption(PeqFilterType);

impl std::fmt::Display for TypeOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Worded in capitals like every HUD label; Material turns them into sentence case.
        f.write_str(&theme::hud(self.0.label().to_uppercase()))
    }
}

const TYPE_OPTIONS: [TypeOption; 5] = [
    TypeOption(PeqFilterType::Pk),
    TypeOption(PeqFilterType::Lsq),
    TypeOption(PeqFilterType::Hsq),
    TypeOption(PeqFilterType::Lp),
    TypeOption(PeqFilterType::Hp),
];

/// The profile's response curve, read-only and without axes (the sound popup).
pub fn mini_graph<'a>(app: &'a App, on: bool) -> Element<'a, Message> {
    Canvas::new(PeqGraph {
        profile: app.settings.peq_profile.clone(),
        selected: None,
        active: on,
        interactive: false,
        compact: true,
    })
    .width(Length::Fill)
    .height(MINI_GRAPH_HEIGHT)
    .into()
}

/// An action on the equalizer page (save, import, export, reset, add).
fn page_action<'a>(
    icon: Option<&'static str>,
    label: &'a str,
    active: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    let enabled = msg.is_some();
    let color = if enabled { theme::t().text } else { theme::t().text_mute };
    let mut content = row![].spacing(6).align_y(Alignment::Center);
    if let Some(name) = icon {
        content = content.push(crate::icons::icon(name, 15.0, color));
    }
    content = content.push(text(theme::hud(label)).size(PAGE_TEXT).font(bold()));
    let btn = button(content).padding([8, 14]);
    if active || !enabled {
        btn.style(theme::chip_style(active))
    } else {
        btn.style(crate::views::outline_button_style(false))
    }
    .on_press_maybe(msg)
    .into()
}

fn small_caption<'a>(label: &'a str) -> Element<'a, Message> {
    text(theme::hud(label))
        .size(PAGE_SMALL)
        .font(bold())
        .color(theme::t().text_mute)
        .into()
}

/// Settings → Equalizer: the parametric EQ editor, with room for a full-size response graph and
/// a filter table whose types are picked by name.
pub fn eq_page<'a>(app: &'a App) -> Element<'a, Message> {
    let profile = &app.settings.peq_profile;
    let locked = app.direct_active;
    let saved_on = app.settings.eq_enabled;
    let on = saved_on && !locked;
    let mut page = column![].spacing(16).padding(Padding::ZERO.right(10.0));

    // ---- Profile: on/off, name, file actions, presets
    let (status, status_color) = if locked {
        (
            theme::hud("BYPASSED: BIT-PERFECT DIRECT OUTPUT PLAYS THE FILE AS IT IS")
                .into_owned(),
            theme::t().caution,
        )
    } else if on {
        (
            theme::hud(format!(
                "ON · {} OF {} FILTERS ACTIVE · PREAMP {:+.1} DB",
                profile.bands.iter().filter(|b| b.enabled).count(),
                profile.bands.len(),
                profile.effective_preamp_db()
            ))
            .into_owned(),
            theme::t().positive,
        )
    } else {
        (
            theme::hud("OFF · MUSIC PLAYS WITHOUT EQ").into_owned(),
            theme::t().text_mute,
        )
    };
    let head = row![
        toggler(on)
            .size(22)
            .style(theme::toggler_style)
            .on_toggle_maybe((!locked).then_some(Message::SetEqEnabled)),
        column![
            text(profile_display_name(&profile.name))
                .size(18)
                .font(bold())
                .color(theme::t().text)
                .wrapping(text::Wrapping::None),
            text(status).size(12).color(status_color),
        ]
        .spacing(2)
        .width(Length::Fill),
        page_action(
            Some("plus"),
            if app.peq_ui.saving_profile { "CANCEL" } else { "SAVE AS" },
            app.peq_ui.saving_profile,
            Some(Message::TogglePeqSaveBar(!app.peq_ui.saving_profile)),
        ),
        page_action(Some("download"), "IMPORT", false, Some(Message::ImportPeqPick)),
        page_action(None, "EXPORT", false, Some(Message::ExportPeqPick)),
        page_action(None, "RESET", false, (!locked).then_some(Message::ResetPeqFlat)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let mut profile_col = column![head].spacing(14);
    if app.peq_ui.saving_profile {
        profile_col = profile_col.push(
            row![
                text_input("Profile name (e.g. IEM Harman)", &app.peq_ui.profile_name_buf)
                    .size(PAGE_TEXT)
                    .padding([8, 12])
                    .style(theme::input_style)
                    .on_input(Message::PeqSaveNameChanged)
                    .on_submit(Message::SavePeqProfileSubmit),
                page_action(None, "SAVE", true, Some(Message::SavePeqProfileSubmit)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    }
    let preset_chip = |name: String, active: bool| {
        button(text(theme::hud(name.clone()).into_owned()).size(12).font(bold()))
            .padding([7, 14])
            .style(theme::chip_style(active))
            .on_press_maybe((!locked).then_some(Message::SelectPeqProfile(name)))
    };
    let builtins = PeqProfile::builtin_presets();
    profile_col = profile_col.push(
        column![
            small_caption("PRESETS"),
            row(builtins.into_iter().map(|p| {
                let active = profile.name.eq_ignore_ascii_case(&p.name);
                preset_chip(p.name, active).into()
            }))
            .spacing(8)
            .wrap()
            .vertical_spacing(8),
        ]
        .spacing(8),
    );
    if !app.settings.peq_profiles.is_empty() {
        profile_col = profile_col.push(
            column![
                small_caption("MY PROFILES"),
                row(app.settings.peq_profiles.iter().map(|up| {
                    let active = profile.name.eq_ignore_ascii_case(&up.name);
                    row![
                        preset_chip(up.name.clone(), active),
                        button(crate::icons::icon("x", 12.0, theme::t().text_mute))
                            .padding(7)
                            .style(delete_chip_style)
                            .on_press(Message::DeletePeqProfile(up.name.clone())),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Center)
                    .into()
                }))
                .spacing(8)
                .wrap()
                .vertical_spacing(8),
            ]
            .spacing(8),
        );
    }
    page = page.push(crate::views::orbit_section(
        "EQUALIZER_PROFILE",
        theme::t().warm,
        profile_col.into(),
    ));

    // ---- Response graph
    let graph = Canvas::new(PeqGraph {
        profile: profile.clone(),
        selected: app.peq_ui.selected_band,
        active: on,
        interactive: !locked,
        compact: false,
    })
    .width(Length::Fill)
    .height(PAGE_GRAPH_HEIGHT);
    page = page.push(crate::views::orbit_section(
        "FREQUENCY_RESPONSE",
        theme::t().active,
        column![
            graph,
            text(theme::hud(if locked {
                "LOCKED BY BIT-PERFECT DIRECT OUTPUT. EXPORT REMAINS AVAILABLE."
            } else {
                "DRAG A NODE TO SET ITS FREQUENCY AND GAIN · SCROLL OVER A NODE FOR Q · DOUBLE-CLICK A NODE TO RESET ITS GAIN"
            }))
            .size(PAGE_SMALL)
            .color(theme::t().text_hint),
        ]
        .spacing(8)
        .into(),
    ));

    // ---- Filters: preamp, then one row per band
    page = page.push(crate::views::orbit_section(
        "FILTERS",
        theme::t().positive,
        filters_body(app, on).into(),
    ));

    scrollable(page)
        .id(iced::widget::Id::new(EQ_PAGE_SCROLL))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::scroll_style)
        .into()
}

fn filters_body<'a>(app: &'a App, on: bool) -> iced::widget::Column<'a, Message> {
    let profile = &app.settings.peq_profile;
    let locked = app.direct_active;
    let eff_preamp = profile.effective_preamp_db();
    let auto_btn = button(
        text(theme::hud(if profile.auto_preamp { "AUTO" } else { "MANUAL" }))
            .size(12)
            .font(bold()),
    )
    .padding([6, 12])
    .style(chip_style(profile.auto_preamp, locked))
    .on_press_maybe((!locked).then_some(Message::PeqToggleAutoPreamp));
    let auto_btn = orbit_tooltip(
        auto_btn,
        theme::hud("AUTO: HEADROOM FROM THE CURVE'S PEAK, SO BOOSTS NEVER CLIP").into_owned(),
        theme::t().positive,
        tooltip::Position::Top,
    );
    let mut preamp = row![small_caption("PREAMP"), auto_btn]
        .spacing(10)
        .align_y(Alignment::Center);
    if profile.auto_preamp {
        preamp = preamp.push(
            text(format!("{eff_preamp:+.1} dB"))
                .size(PAGE_TEXT)
                .font(bold())
                .color(if on { theme::t().active } else { theme::t().text_subtle }),
        );
    } else {
        preamp = preamp
            .push(step_btn("minus", locked, (!locked).then_some(Message::PeqPreampStep(-0.5))))
            .push(
                text_input(&theme::hud("0.0"), &app.peq_ui.preamp_buf)
                    .size(PAGE_TEXT)
                    .padding([6, 10])
                    .width(72)
                    .style(theme::input_style)
                    .on_input_maybe((!locked).then_some(Message::PeqPreampInput))
                    .on_submit(Message::PeqPreampCommit),
            )
            .push(step_btn("plus", locked, (!locked).then_some(Message::PeqPreampStep(0.5))))
            .push(text("dB").size(PAGE_TEXT).color(theme::t().text_mute));
    }
    let can_add = !locked && profile.bands.len() < PEQ_MAX_BANDS;
    preamp = preamp
        .push(space::horizontal())
        .push(
            text(theme::hud(format!("{} / {PEQ_MAX_BANDS} FILTERS", profile.bands.len())))
                .size(12)
                .color(theme::t().text_mute),
        )
        .push(page_action(
            Some("plus"),
            "ADD FILTER",
            false,
            can_add.then_some(Message::PeqAddBand),
        ));

    let head_cell = |label: &'static str| text(theme::hud(label)).size(PAGE_SMALL).font(bold()).color(theme::t().text_mute);
    let table_head = row![
        container(head_cell("#")).width(NUM_W).align_x(Alignment::Center),
        container(head_cell("ON")).width(ON_W),
        container(head_cell("TYPE")).width(TYPE_W),
        container(head_cell("FREQUENCY (HZ)")).width(Length::FillPortion(3)),
        container(head_cell("GAIN (DB)")).width(Length::FillPortion(3)),
        container(head_cell("Q")).width(Length::FillPortion(2)),
        space::horizontal().width(DEL_W),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let mut rows = column![].spacing(4);
    if profile.bands.is_empty() {
        rows = rows.push(
            container(
                text(theme::hud("NO FILTERS YET: ADD ONE, OR IMPORT A SQUIG.LINK / EQUALIZER APO FILE"))
                    .size(PAGE_TEXT)
                    .color(theme::t().text_mute),
            )
            .padding([18, 8])
            .width(Length::Fill)
            .align_x(Alignment::Center),
        );
    }
    for (i, band) in profile.bands.iter().enumerate() {
        rows = rows.push(band_row(app, i, band, on));
    }

    column![
        preamp,
        container(table_head).padding([8, 8]).width(Length::Fill).style(|_t| {
            container::Style {
                background: Some(Background::Color(theme::t().surface_deep)),
                border: theme::surface_border(theme::t().line_soft, theme::t().radius.row),
                ..Default::default()
            }
        }),
        rows,
    ]
    .spacing(12)
}

const NUM_W: f32 = 36.0;
const ON_W: f32 = 52.0;
const TYPE_W: f32 = 150.0;
const DEL_W: f32 = 34.0;

fn band_input<'a>(
    placeholder: &str,
    value: &'a str,
    locked: bool,
    on_input: impl Fn(String) -> Message + 'a,
    i: usize,
) -> iced::widget::TextInput<'a, Message> {
    text_input(&theme::hud(placeholder), value)
        .size(PAGE_TEXT)
        .padding([7, 10])
        .style(theme::input_style)
        .on_input_maybe((!locked).then_some(on_input))
        .on_submit(Message::PeqBandInputCommit(i))
}

fn band_row<'a>(app: &'a App, i: usize, band: &'a PeqBand, on: bool) -> Element<'a, Message> {
    let locked = app.direct_active;
    let selected = app.peq_ui.selected_band == Some(i);
    let inputs = app.peq_ui.band_inputs.get(i);
    let freq_val = inputs.map(|s| s.freq.as_str()).unwrap_or("");
    let gain_val = inputs.map(|s| s.gain.as_str()).unwrap_or("");
    let q_val = inputs.map(|s| s.q.as_str()).unwrap_or("");

    let num_btn = button(
        container(text(format!("{}", i + 1)).size(12).font(bold()))
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .width(NUM_W)
    .padding([6, 2])
    .style(band_num_style(selected, band.enabled && on))
    .on_press(Message::PeqSelectBand(if selected { None } else { Some(i) }));
    let enabled = container(
        toggler(band.enabled)
            .size(18)
            .style(theme::toggler_style)
            .on_toggle_maybe((!locked).then_some(move |_| Message::PeqToggleBand(i))),
    )
    .width(ON_W);
    let kind = pick_list(
        &TYPE_OPTIONS[..],
        Some(TypeOption(band.filter_type)),
        move |t: TypeOption| Message::PeqSetBandType(i, t.0),
    )
    .text_size(PAGE_TEXT)
    .padding([7, 10])
    .width(TYPE_W)
    .style(theme::pick_style)
    .menu_style(theme::pick_menu_style);
    let freq = container(band_input("1000", freq_val, locked, move |v| Message::PeqBandFreqInput(i, v), i))
        .width(Length::FillPortion(3));
    let gain: Element<'a, Message> = if band.filter_type.uses_gain() {
        container(band_input("0.0", gain_val, locked, move |v| Message::PeqBandGainInput(i, v), i))
            .width(Length::FillPortion(3))
            .into()
    } else {
        container(text("—").size(PAGE_TEXT).color(theme::t().text_mute))
            .padding([7, 10])
            .width(Length::FillPortion(3))
            .into()
    };
    let q = container(band_input("1.41", q_val, locked, move |v| Message::PeqBandQInput(i, v), i))
        .width(Length::FillPortion(2));
    let remove = button(
        container(crate::icons::icon("x", 14.0, theme::t().text_mute))
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .width(DEL_W)
    .padding([8, 4])
    .style(delete_chip_style)
    .on_press_maybe((!locked).then_some(Message::PeqRemoveBand(i)));

    container(
        row![num_btn, enabled, kind, freq, gain, q, remove]
            .spacing(10)
            .align_y(Alignment::Center),
    )
    .padding([4, 8])
    .width(Length::Fill)
    .style(move |_t| container::Style {
        background: selected.then_some(Background::Color(theme::t().pick(
            theme::with_alpha(theme::t().active, 0.06),
            theme::t().active_container,
        ))),
        border: theme::surface_border(
            if selected {
                theme::t().pick(theme::with_alpha(theme::t().active, 0.35), Color::TRANSPARENT)
            } else {
                Color::TRANSPARENT
            },
            theme::t().radius.row,
        ),
        ..Default::default()
    })
    .into()
}

fn step_btn<'a>(icon: &'static str, locked: bool, msg: Option<Message>) -> Element<'a, Message> {
    button(crate::icons::icon(
        icon,
        14.0,
        if locked { theme::t().text_mute } else { theme::t().text },
    ))
    .padding(8)
    .style(chip_style(false, locked))
    .on_press_maybe(msg)
    .into()
}

// ---------- Interactive Frequency Response Canvas ----------

struct PeqGraph {
    profile: PeqProfile,
    selected: Option<usize>,
    active: bool,
    interactive: bool,
    /// Curve only: no axes, labels or nodes (the sound popup's preview).
    compact: bool,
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
    compact: bool,
    range: i32,
    width: i32,
    height: i32,
    /// A theme switch must redraw the cached graph.
    tokens: crate::theme::Tokens,
}

impl GraphCacheKey {
    fn from(graph: &PeqGraph, range: f64, size: Size) -> Self {
        let (profile, selected, active, compact) =
            (&graph.profile, graph.selected, graph.active, graph.compact);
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
            compact,
            range: range.round() as i32,
            width: size.width.round() as i32,
            height: size.height.round() as i32,
            tokens: crate::theme::t(),
        }
    }
}

fn plot_rect(bounds: Rectangle, compact: bool) -> Rectangle {
    if compact {
        return Rectangle::new(Point::ORIGIN, bounds.size());
    }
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

/// Like [`db_to_y`] but not pinned to the plot: a curve that leaves the range runs out of the
/// graph (clipped there) instead of lying flat along its edge.
fn db_to_y_free(plot: Rectangle, db: f64, range: f64) -> f32 {
    let clamped = db.clamp(-range * 4.0, range * 4.0);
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

impl PeqGraph {
    /// The response curves, their fill and the nodes, rasterized with antialiasing at twice the
    /// graph's size (the window has no MSAA, so canvas paths come out jagged). A curve beyond the
    /// dB range runs out of the plot and is clipped at its edge.
    fn raster(&self, size: Size, plot: Rectangle, range: f64) -> Option<iced::widget::image::Handle> {
        use tiny_skia as sk;
        const SCALE: f32 = 2.0;
        let w = (size.width * SCALE).ceil() as u32;
        let h = (size.height * SCALE).ceil() as u32;
        let mut pixmap = sk::Pixmap::new(w, h)?;
        let ts = sk::Transform::from_scale(SCALE, SCALE);
        let mut clip = sk::Mask::new(w, h)?;
        clip.fill_path(
            &sk::PathBuilder::from_rect(sk::Rect::from_xywh(plot.x, plot.y, plot.width, plot.height)?),
            sk::FillRule::Winding,
            true,
            ts,
        );
        let paint = |c: Color| {
            let mut p = sk::Paint::default();
            p.set_color(sk::Color::from_rgba(c.r, c.g, c.b, c.a).unwrap_or(sk::Color::BLACK));
            p.anti_alias = true;
            p
        };
        let stroke = |width: f32| sk::Stroke {
            width,
            line_cap: sk::LineCap::Round,
            line_join: sk::LineJoin::Round,
            ..sk::Stroke::default()
        };
        // One point per device pixel column: dense enough that the polyline reads as a curve.
        let samples = ((plot.width * SCALE).round() as usize).clamp(160, 3200);
        let trace = |db_at: &dyn Fn(f64) -> f64| -> Vec<(f32, f32)> {
            (0..=samples)
                .map(|i| {
                    let t = i as f32 / samples as f32;
                    let f = x_to_freq_raw(f64::from(t));
                    (plot.x + t * plot.width, db_to_y_free(plot, db_at(f), range))
                })
                .collect()
        };
        let polyline = |pts: &[(f32, f32)]| {
            let mut pb = sk::PathBuilder::new();
            let (&(x0, y0), rest) = pts.split_first()?;
            pb.move_to(x0, y0);
            for &(x, y) in rest {
                pb.line_to(x, y);
            }
            pb.finish()
        };

        if !self.compact
            && let Some(band) = self.selected.and_then(|i| self.profile.bands.get(i))
            && band.enabled
        {
            let pts = trace(&|f| band.magnitude_db(f, PEQ_RESPONSE_SAMPLE_RATE));
            if let Some(path) = polyline(&pts) {
                pixmap.stroke_path(
                    &path,
                    &paint(theme::with_alpha(theme::t().positive, 0.6)),
                    &stroke(1.5),
                    ts,
                    Some(&clip),
                );
            }
        }

        let curve_color = if self.active {
            theme::t().active
        } else {
            theme::t().text_mute
        };
        let fill_color = theme::with_alpha(curve_color, if self.active { 0.16 } else { 0.08 });
        let pts = trace(&|f| self.profile.response_db(f));
        let zero_y = db_to_y(plot, 0.0, range);
        if let (Some(&(x0, _)), Some(&(x1, _))) = (pts.first(), pts.last()) {
            let mut pb = sk::PathBuilder::new();
            pb.move_to(x0, zero_y);
            for &(x, y) in &pts {
                pb.line_to(x, y);
            }
            pb.line_to(x1, zero_y);
            pb.close();
            if let Some(area) = pb.finish() {
                pixmap.fill_path(&area, &paint(fill_color), sk::FillRule::Winding, ts, Some(&clip));
            }
        }
        if let Some(path) = polyline(&pts) {
            pixmap.stroke_path(
                &path,
                &paint(curve_color),
                &stroke(if self.compact { 1.75 } else { 2.25 }),
                ts,
                Some(&clip),
            );
        }

        if !self.compact {
            for (i, band) in self.profile.bands.iter().enumerate() {
                let np = node_pos(plot, band, range);
                let is_sel = self.selected == Some(i);
                let radius = if is_sel { 9.0 } else { 7.5 };
                let Some(circle) = sk::PathBuilder::from_circle(np.x, np.y, radius) else {
                    continue;
                };
                let (fill, ring, ring_w) = if band.enabled {
                    (
                        if is_sel {
                            theme::t().warm
                        } else if self.active {
                            theme::t().active
                        } else {
                            theme::t().line_strong
                        },
                        if is_sel { theme::t().text_strong } else { theme::t().background },
                        if is_sel { 1.75 } else { 1.25 },
                    )
                } else {
                    (
                        theme::t().surface_deep,
                        if is_sel { theme::t().warm } else { theme::t().text_mute },
                        1.25,
                    )
                };
                pixmap.fill_path(&circle, &paint(fill), sk::FillRule::Winding, ts, None);
                pixmap.stroke_path(&circle, &paint(ring), &stroke(ring_w), ts, None);
            }
        }

        // Straight alpha for iced; clear pixels take the curve's colour so that filtering the
        // half-size image leaves no dark fringe along the edges.
        let edge = sk::Color::from_rgba(curve_color.r, curve_color.g, curve_color.b, 1.0)
            .unwrap_or(sk::Color::BLACK)
            .to_color_u8();
        let mut bytes = Vec::with_capacity((w * h * 4) as usize);
        for px in pixmap.pixels() {
            if px.alpha() == 0 {
                bytes.extend_from_slice(&[edge.red(), edge.green(), edge.blue(), 0]);
            } else {
                let c = px.demultiply();
                bytes.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
            }
        }
        Some(iced::widget::image::Handle::from_rgba(w, h, bytes))
    }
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
                let plot = plot_rect(bounds, self.compact);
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
                let plot = plot_rect(bounds, self.compact);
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
                let plot = plot_rect(bounds, self.compact);
                let range = state
                    .drag_range
                    .unwrap_or_else(|| db_range_for(&self.profile));
                // Only over a node: elsewhere the wheel scrolls the page.
                let target = hit_test_node(plot, &self.profile.bands, range, p)?;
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
        let key = GraphCacheKey::from(self, range, bounds.size());
        {
            let mut last = state.last_key.borrow_mut();
            if last.as_ref() != Some(&key) {
                *last = Some(key);
                state.cache.clear();
            }
        }

        let geometry = state.cache.draw(renderer, bounds.size(), |frame| {
            let plot = plot_rect(bounds, self.compact);

            // Graph frame background
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), theme::t().surface_deep);
            if !self.compact {
                frame.stroke(
                    &Path::rectangle(
                        Point::new(0.5, 0.5),
                        Size::new(bounds.width - 1.0, bounds.height - 1.0),
                    ),
                    Stroke::default().with_color(theme::t().line).with_width(1.0),
                );
            }

            // Horizontal dB grid lines + axis labels (the preview keeps only 0 dB)
            let half = range / 2.0;
            let db_lines: &[f64] = if self.compact {
                &[0.0]
            } else {
                &[range, half, 0.0, -half, -range]
            };
            for &db in db_lines {
                let y = db_to_y(plot, db, range).round() + 0.5;
                let is_zero = db.abs() < 0.01;
                frame.stroke(
                    &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
                    Stroke::default()
                        .with_color(if is_zero { theme::t().text_mute } else { theme::t().line_soft })
                        .with_width(1.0),
                );
                if self.compact {
                    continue;
                }
                let label = if db > 0.0 {
                    format!("+{}", db as i32)
                } else {
                    format!("{}", db as i32)
                };
                frame.fill_text(CanvasText {
                    content: label,
                    position: Point::new(plot.x - 6.0, y),
                    color: if is_zero { theme::t().text_subtle } else { theme::t().text_mute },
                    size: iced::Pixels(AXIS_TEXT),
                    align_x: iced::alignment::Horizontal::Right.into(),
                    align_y: iced::alignment::Vertical::Center,
                    font: theme::canvas_font(iced::font::Weight::Normal),
                    ..CanvasText::default()
                });
            }

            // Vertical log-frequency grid lines + axis labels
            if !self.compact {
                for &(hz, label) in &FREQ_TICKS {
                    let x = freq_to_x(plot, hz).round() + 0.5;
                    frame.stroke(
                        &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
                        Stroke::default().with_color(theme::t().line_soft).with_width(1.0),
                    );
                    frame.fill_text(CanvasText {
                        content: label.to_owned(),
                        position: Point::new(x, plot.y + plot.height + 6.0),
                        color: theme::t().text_mute,
                        size: iced::Pixels(AXIS_TEXT),
                        align_x: iced::alignment::Horizontal::Center.into(),
                        align_y: iced::alignment::Vertical::Top,
                        font: theme::canvas_font(iced::font::Weight::Normal),
                        ..CanvasText::default()
                    });
                }
            }

            // Curves and nodes: antialiased offscreen (canvas paths are not, without MSAA)
            if let Some(handle) = self.raster(bounds.size(), plot, range) {
                frame.draw_image(Rectangle::new(Point::ORIGIN, bounds.size()), &handle);
            }

            // Node numbers, drawn over the nodes
            if !self.compact {
                for (i, band) in self.profile.bands.iter().enumerate() {
                    let np = node_pos(plot, band, range);
                    let is_sel = self.selected == Some(i);
                    frame.fill_text(CanvasText {
                        content: format!("{}", i + 1),
                        position: np,
                        color: if band.enabled { theme::t().on_fill } else { theme::t().text_mute },
                        size: iced::Pixels(if is_sel { 10.0 } else { 9.0 }),
                        font: theme::canvas_font(bold().weight),
                        align_x: iced::alignment::Horizontal::Center.into(),
                        align_y: iced::alignment::Vertical::Center,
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
                    position: Point::new(plot.x + plot.width - 6.0, plot.y + 4.0),
                    color: theme::t().positive,
                    size: iced::Pixels(AXIS_TEXT + 1.0),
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
            let plot = plot_rect(bounds, self.compact);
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

// ---------- Button styles ----------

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

    #[test]
    fn free_db_mapping_runs_past_the_plot_instead_of_flattening() {
        let plot = Rectangle::new(Point::new(0.0, 10.0), Size::new(400.0, 100.0));
        // In range both mappings agree; beyond it only the pinned one stops at the edge.
        assert_eq!(db_to_y_free(plot, 6.0, 12.0), db_to_y(plot, 6.0, 12.0));
        assert_eq!(db_to_y(plot, -40.0, 12.0), plot.y + plot.height);
        assert!(db_to_y_free(plot, -40.0, 12.0) > plot.y + plot.height);
        assert!(db_to_y_free(plot, -1.0e9, 12.0).is_finite());
    }

    #[test]
    fn curve_layer_is_twice_the_graph_size() {
        let graph = PeqGraph {
            profile: PeqProfile::builtin_presets().remove(1),
            selected: Some(0),
            active: true,
            interactive: true,
            compact: false,
        };
        let size = Size::new(300.0, 120.0);
        let plot = plot_rect(Rectangle::new(Point::ORIGIN, size), false);
        let handle = graph.raster(size, plot, 12.0).expect("raster");
        match handle {
            iced::widget::image::Handle::Rgba { width, height, ref pixels, .. } => {
                assert_eq!((width, height), (600, 240));
                assert_eq!(pixels.len(), 600 * 240 * 4);
                // Something was drawn, and clear pixels stay clear.
                assert!(pixels.chunks(4).any(|p| p[3] == 255));
                assert!(pixels.chunks(4).any(|p| p[3] == 0));
            }
            _ => panic!("expected an RGBA handle"),
        }
    }
}
