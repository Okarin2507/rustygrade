//! Lenis-style smooth wheel scrolling, a port of the C# build's `Controls/SmoothWheel.cs`.
//!
//! [`smooth`] wraps a vertical `scrollable` (or anything whose first scrollable descendant is the
//! list to drive). Each wheel notch moves a target by [`STEP`] pixels; every frame the offset closes
//! a fixed share of the remaining distance (exponential smoothing, frame-rate independent).
//! Notches that arrive while it glides add to the same target, so a fast flick becomes one
//! continuous glide that slows down softly instead of a series of 60 px jumps.
//!
//! Like Chromium (and the C# build's `.scrolling` class), hover effects are held off while the
//! content moves under the pointer, and come back with a synthetic pointer move when it settles.
//! Glides follow the display refresh rate via VSync; with animations off (Power Saver or disabled
//! in Settings), every wheel scrolls natively in plain notches with no glide frames.
//! Modified wheels (Shift / Ctrl) and wheels over a nested list that can still scroll are passed
//! through untouched.
//!
//! Touchpad (pixel) deltas move the list 1:1 through the native scrollable. What the wrapper adds
//! is the coast after the fingers lift (kinetic scrolling, as in GTK and Chromium): it keeps the
//! recent deltas, and the stop event Wayland sends on lift (winit's `phase: Ended`, a zero pixel
//! delta in iced) starts a glide whose first frame moves at the release velocity and slows down
//! by [`FLING_LAMBDA`]. Touching the pad again catches it. Hover is held off while the fingers
//! move, like during a glide. X11 reports touchpads as fractional line deltas and has no stop
//! event, so there they take the wheel path.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, keyboard, mouse, window};

const STEP: f32 = 100.0;
const LAMBDA: f32 = 8.5;
const SETTLE_PX: f32 = 0.5;
const TAKEOVER_PX: f32 = 2.0;
const MAX_DT: f32 = 0.1;

/// How fast a fling slows down: the glide closes `1 - e^(-λ·t)` of its distance, so a fling coasts
/// `v / λ` pixels, 95% of it within `3 / λ` seconds.
const FLING_LAMBDA: f32 = 3.2;
/// Release speeds below this (px/s) stop where the fingers left the list.
const FLING_MIN_SPEED: f32 = 120.0;
/// Caps a fling at 6000 / 3.2 ≈ 1900 px of coast.
const FLING_MAX_SPEED: f32 = 6000.0;
/// A fling ends once it moves slower than this (px/s), instead of creeping through its long tail.
const FLING_STOP_SPEED: f32 = 24.0;
/// Touchpad deltas that count toward the release velocity.
const VELOCITY_WINDOW: Duration = Duration::from_millis(100);
/// Fingers that rested this long before lifting don't fling.
const REST_BEFORE_LIFT: Duration = Duration::from_millis(50);
/// Hover comes back this long after the last touchpad delta when no stop event arrives.
const TOUCH_HOVER_HOLD: Duration = Duration::from_millis(150);

/// Wraps `content` (a vertical `scrollable`, possibly inside containers) with smooth wheel scrolling.
pub fn smooth<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(SmoothWheel {
        content: content.into(),
        track: None,
    })
}

/// [`smooth`] that also tells the app where the list is, in place of the scrollable's `on_scroll`.
///
/// `on_scroll` publishes a message for every pixel the list moves, and every message makes iced
/// rebuild and lay out the whole window: about 120 times a second under a touchpad. A virtual
/// list only needs to hear when the offset crosses a `step` (the app quantizes to it anyway), so
/// `on_offset` runs then, and once more with the exact offset when scrolling has rested for
/// [`OFFSET_SETTLE`] (for restoring the position later).
pub fn smooth_tracked<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    step: f32,
    on_offset: impl Fn(f32) -> Message + 'a,
) -> Element<'a, Message> {
    Element::new(SmoothWheel {
        content: content.into(),
        track: Some(OffsetTrack {
            step: step.max(1.0),
            on_offset: Box::new(on_offset),
        }),
    })
}

/// How long the offset must rest before [`smooth_tracked`] reports it exactly.
const OFFSET_SETTLE: Duration = Duration::from_millis(120);

struct SmoothWheel<'a, Message> {
    content: Element<'a, Message>,
    track: Option<OffsetTrack<'a, Message>>,
}

struct OffsetTrack<'a, Message> {
    step: f32,
    on_offset: Box<dyn Fn(f32) -> Message + 'a>,
}

/// What [`smooth_tracked`] last told the app, and an exact report it still owes.
#[derive(Debug, Default)]
struct Reported {
    offset: Option<f32>,
    /// The offset seen on the previous call, so resting is measured from the last move.
    seen: Option<f32>,
    owed_at: Option<Instant>,
}

impl Reported {
    /// The offset to publish now, if any: the first one, one in a new `step`, or the exact one
    /// once it has rested for [`OFFSET_SETTLE`] after its last move.
    fn next(&mut self, y: f32, step: f32, now: Instant) -> Option<f32> {
        let cell = |v: f32| (v.max(0.0) / step).floor();
        let moved = self.seen.is_none_or(|seen| (seen - y).abs() >= 0.5);
        self.seen = Some(y);
        let publish = match self.offset {
            None => true,
            Some(last) if (last - y).abs() < 0.5 => {
                self.owed_at = None;
                false
            }
            Some(last) if cell(last) != cell(y) => true,
            Some(_) => {
                if moved || self.owed_at.is_none() {
                    self.owed_at = Some(now + OFFSET_SETTLE);
                }
                self.owed_at.is_some_and(|due| now >= due)
            }
        };
        if !publish {
            return None;
        }
        self.offset = Some(y);
        self.owed_at = None;
        Some(y)
    }
}

#[derive(Debug, Default)]
struct Glide {
    running: bool,
    target: f32,
    /// Where the glide put the offset on the last frame.
    current: f32,
    last_frame: Option<Instant>,
    modifiers: keyboard::Modifiers,
    /// Start of the glide, for the RETRO_SCROLL_LOG frame log.
    started: Option<Instant>,
    /// Decay rate of the running glide: [`LAMBDA`] for wheel notches, [`FLING_LAMBDA`] for a fling.
    lambda: f32,
    /// The running glide is a touchpad fling.
    fling: bool,
    /// Recent touchpad deltas `(when, dy)`, newest last, for the release velocity.
    touch: Vec<(Instant, f32)>,
    /// Hover is held off until then while the fingers move on the touchpad.
    touch_until: Option<Instant>,
    /// Offset reports of [`smooth_tracked`].
    reported: Reported,
}

impl Glide {
    fn stop(&mut self) {
        self.running = false;
        self.fling = false;
        self.last_frame = None;
    }

    /// Records a touchpad delta and drops the ones too old to count toward the release velocity.
    fn push_touch(&mut self, now: Instant, dy: f32) {
        self.touch
            .retain(|(at, _)| now.saturating_duration_since(*at) <= VELOCITY_WINDOW);
        self.touch.push((now, dy));
    }

    fn hides_hover(&self, now: Instant) -> bool {
        (self.running || self.touch_until.is_some_and(|until| now < until))
            && !crate::reorder::dragging()
    }
}

/// The fingers' speed at lift, in pixel-delta units per second (positive = up, like the deltas);
/// 0 when they rested on the pad before lifting, or when a single delta gives no speed.
///
/// Each delta is the move since the previous one, so the oldest delta in the window happened
/// before the span measured from it: the speed is the later deltas over that span.
fn release_velocity(touch: &[(Instant, f32)], now: Instant) -> f32 {
    let Some(&(newest, _)) = touch.last() else {
        return 0.0;
    };
    if now.saturating_duration_since(newest) > REST_BEFORE_LIFT {
        return 0.0;
    }
    let mut recent = touch
        .iter()
        .filter(|(at, _)| now.saturating_duration_since(*at) <= VELOCITY_WINDOW);
    let Some(&(oldest, _)) = recent.next() else {
        return 0.0;
    };
    let (count, sum) = recent.fold((0, 0.0), |(n, sum), &(_, dy)| (n + 1, sum + dy));
    if count == 0 {
        // One stroke and a lift (a brush of the pad): no speed to measure.
        return 0.0;
    }
    // Deltas arrive in batches per event-loop wake: never divide by less than one frame.
    let span = newest
        .saturating_duration_since(oldest)
        .as_secs_f32()
        .max(1.0 / 60.0);
    (sum / span).clamp(-FLING_MAX_SPEED, FLING_MAX_SPEED)
}

/// Developer hooks: synthetic wheel notches for the RETRO_SHOT harness (no input device needed),
/// and `RETRO_SCROLL_LOG=<file>`, one line per glide frame: `ms_since_start offset target`.
pub mod dev {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use iced::{Point, Rectangle};

    pub(super) static PENDING: AtomicBool = AtomicBool::new(false);
    static WHEEL: Mutex<Option<(f32, Point, Instant)>> = Mutex::new(None);
    /// Notches no list claimed (nothing under the point) are dropped after this long.
    const EXPIRY: Duration = Duration::from_secs(1);

    /// Queues `notches` (positive = up) for the list under `at`, as if the wheel turned there.
    pub fn wheel(notches: f32, at: Point) {
        if let Ok(mut w) = WHEEL.lock() {
            let total = w.map_or(0.0, |(n, _, _)| n) + notches;
            *w = Some((total, at, Instant::now()));
            PENDING.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn take(bounds: Rectangle) -> Option<(f32, Point)> {
        let mut w = WHEEL.lock().ok()?;
        let (n, at, queued) = (*w)?;
        if queued.elapsed() > EXPIRY {
            *w = None;
            PENDING.store(false, Ordering::Relaxed);
            return None;
        }
        if !bounds.contains(at) {
            return None;
        }
        *w = None;
        PENDING.store(false, Ordering::Relaxed);
        Some((n, at))
    }

    pub(super) fn log(ms: f32, offset: f32, target: f32) {
        static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
        let file = FILE.get_or_init(|| {
            let path = std::env::var_os("RETRO_SCROLL_LOG")?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
                .map(Mutex::new)
        });
        if let Some(f) = file
            && let Ok(mut f) = f.lock()
        {
            let _ = writeln!(f, "{ms:.1} {offset:.2} {target:.2}");
        }
    }
}

/// One step of the exponential smoothing: the new offset after `dt` seconds at decay rate `lambda`
/// ([`LAMBDA`] for wheel notches, [`FLING_LAMBDA`] for a touchpad fling).
fn step(current: f32, target: f32, dt: f32, lambda: f32) -> f32 {
    let remaining = target - current;
    if remaining.abs() <= SETTLE_PX {
        target
    } else {
        current + remaining * (1.0 - (-lambda * dt.clamp(0.0, MAX_DT)).exp())
    }
}

/// The geometry of the first scrollable under the wrapper, plus whether the pointer is over a
/// nested scrollable that still has headroom in the wheel direction.
#[derive(Default)]
struct Probe {
    cursor: Option<Point>,
    wheel_up: Option<bool>,
    found: Option<(f32, f32)>, // (offset y, max offset y)
    outer_translation: Vector,
    nested_wants_wheel: bool,
}

impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if self.found.is_some() && (self.cursor.is_none() || self.nested_wants_wheel) {
            return;
        }
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if self.found.is_none() {
            let max = (content_bounds.height - bounds.height).max(0.0);
            self.found = Some((translation.y, max));
            self.outer_translation = translation;
            return;
        }
        if let Some(cursor) = self.cursor {
            let on_screen = Rectangle {
                x: bounds.x - self.outer_translation.x,
                y: bounds.y - self.outer_translation.y,
                ..bounds
            };
            let nested_max = (content_bounds.height - bounds.height).max(0.0);
            let can_scroll = match self.wheel_up {
                Some(true) => translation.y > 0.5,
                Some(false) => translation.y < nested_max - 0.5,
                None => nested_max > 0.5,
            };
            if on_screen.contains(cursor) && can_scroll {
                self.nested_wants_wheel = true;
            }
        }
    }
}

/// Single-pass `Operation` that advances and commits the active glide on the outer scrollable.
struct FrameStep<'a> {
    now: Instant,
    glide: &'a mut Glide,
    done: bool,
    stepped: bool,
}

impl Operation for FrameStep<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if !self.stepped {
            operate(self);
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if self.stepped {
            return;
        }
        self.stepped = true;
        let offset = translation.y;
        let max = (content_bounds.height - bounds.height).max(0.0);
        if (offset - self.glide.current).abs() > TAKEOVER_PX {
            self.done = true;
            return;
        }
        self.glide.target = self.glide.target.clamp(0.0, max);
        let y = if !crate::motion::enabled() {
            self.glide.target
        } else {
            let dt = self.glide.last_frame.map_or(1.0 / 60.0, |last| {
                self.now.saturating_duration_since(last).as_secs_f32()
            });
            self.glide.last_frame = Some(self.now);
            let y = step(self.glide.current, self.glide.target, dt, self.glide.lambda);
            // A fling's speed is λ·remaining: once that is a crawl, stop on a whole pixel.
            if self.glide.fling
                && self.glide.lambda * (self.glide.target - y).abs() < FLING_STOP_SPEED
            {
                if self.glide.target <= 0.0 || self.glide.target >= max {
                    // Coasting into an end of the list: reach it, at the wheel's quicker pace,
                    // instead of stopping a few pixels short.
                    self.glide.lambda = self.glide.lambda.max(LAMBDA);
                    y
                } else {
                    self.glide.target = y.round().clamp(0.0, max);
                    self.glide.target
                }
            } else {
                y
            }
        };
        self.glide.current = y;
        if let Some(start) = self.glide.started {
            dev::log(
                self.now.saturating_duration_since(start).as_secs_f32() * 1000.0,
                y,
                self.glide.target,
            );
        }
        state.scroll_to(AbsoluteOffset {
            x: None,
            y: Some(y.clamp(0.0, max)),
        });
        self.done = y == self.glide.target;
    }
}

impl<Message> SmoothWheel<'_, Message> {
    /// Moves the glide target by `notches` (positive = up, as wheel deltas). Returns `false` when the
    /// wheel belongs to someone else or when already at the limit in that direction.
    fn wheel(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        notches: f32,
        cursor: Option<Point>,
    ) -> bool {
        self.glide_by(tree, layout, renderer, -notches * STEP, cursor, LAMBDA)
    }

    /// Starts a fling at the release `velocity` (pixel-delta units per second, positive = up). A
    /// glide whose first frame moves at `λ·distance` matches it when the distance is `v / λ`.
    fn fling(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        velocity: f32,
        cursor: Option<Point>,
    ) -> bool {
        let distance = -velocity / FLING_LAMBDA;
        if !self.glide_by(tree, layout, renderer, distance, cursor, FLING_LAMBDA) {
            return false;
        }
        tree.state.downcast_mut::<Glide>().fling = true;
        true
    }

    /// Moves the glide target by `distance` px (positive = down the list) and runs the glide at
    /// `lambda`. Returns `false` when the list under the pointer is someone else's or can't move.
    fn glide_by(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        distance: f32,
        cursor: Option<Point>,
        lambda: f32,
    ) -> bool {
        let probe = self.probe(tree, layout, renderer, cursor, Some(distance < 0.0));
        let Some((offset, max)) = probe.found else {
            return false;
        };
        if max <= 0.0 || probe.nested_wants_wheel {
            return false;
        }
        let glide = tree.state.downcast_mut::<Glide>();
        let from = if glide.running { glide.target } else { offset };
        let next_target = (from + distance).clamp(0.0, max);
        if !glide.running && (next_target - offset).abs() <= SETTLE_PX {
            return false;
        }
        glide.target = next_target;
        glide.lambda = lambda;
        glide.fling = false;
        if !glide.running {
            glide.running = true;
            glide.current = offset;
            glide.last_frame = None;
            glide.started = Some(Instant::now());
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn update_inner(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                tree.state.downcast_mut::<Glide>().modifiers = *m;
            }
            Event::Window(window::Event::Unfocused) => {
                tree.state.downcast_mut::<Glide>().modifiers = keyboard::Modifiers::default();
            }
            _ => {}
        }
        // A press anywhere ends the glide, as in Lenis and Chromium: a scrollbar grab or a drag then
        // gets the real pointer, and a glide never carries over to a list swapped in by a click or key.
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_))
                | Event::Keyboard(keyboard::Event::KeyPressed { .. })
        ) {
            tree.state.downcast_mut::<Glide>().stop();
        }

        // Touchpad: the fingers' deltas go to the list untouched (below); a lift may start a fling.
        if let Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x, y },
        }) = event
            && cursor.is_over(layout.bounds())
            // A purely sideways stroke is neither a vertical move nor a lift.
            && (*y != 0.0 || *x == 0.0)
        {
            let now = Instant::now();
            let glide = tree.state.downcast_mut::<Glide>();
            if *y != 0.0 {
                // Fingers on the pad catch a coasting list, as a press does.
                if glide.fling {
                    glide.stop();
                }
                glide.push_touch(now, *y);
                let until = now + TOUCH_HOVER_HOLD;
                glide.touch_until = Some(until);
                shell.request_redraw_at(until);
            } else {
                // Lift: Wayland's stop event, a delta of zero on both axes.
                let velocity = release_velocity(&glide.touch, now);
                glide.touch.clear();
                glide.touch_until = None;
                let plain = glide.modifiers.is_empty();
                if plain
                    && crate::motion::enabled()
                    && velocity.abs() >= FLING_MIN_SPEED
                    && self.fling(tree, layout, renderer, velocity, cursor.position())
                {
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                if !tree.state.downcast_ref::<Glide>().running {
                    self.restore_hover(tree, layout, cursor, renderer, clipboard, shell, viewport);
                }
            }
        }

        // No stop event (X11, some compositors): hover comes back once the deltas stop.
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let glide = tree.state.downcast_mut::<Glide>();
            match glide.touch_until {
                Some(until) if *now >= until => {
                    glide.touch_until = None;
                    glide.touch.clear();
                    if !glide.running {
                        self.restore_hover(tree, layout, cursor, renderer, clipboard, shell, viewport);
                    }
                }
                // Another widget asking for the next frame clears iced's timed redraw: ask again.
                Some(until) => shell.request_redraw_at(until),
                None => {}
            }
        }

        // Wheel notches injected by the RETRO_SHOT harness take the same path as real ones.
        if crate::motion::enabled()
            && dev::PENDING.load(Ordering::Relaxed)
            && let Some((y, at)) = dev::take(layout.bounds())
            && self.wheel(tree, layout, renderer, y, Some(at))
        {
            shell.request_redraw();
        }

        // A notch over the list: extend the glide instead of letting the list jump.
        if let Event::Mouse(mouse::Event::WheelScrolled { delta: mouse::ScrollDelta::Lines { y, .. } }) = event
            && *y != 0.0
            && cursor.is_over(layout.bounds())
            && tree.state.downcast_ref::<Glide>().modifiers.is_empty()
            // Animations off (Power Saver or manual toggle): plain notches, no glide frames.
            && crate::motion::enabled()
            && self.wheel(tree, layout, renderer, *y, cursor.position())
        {
            shell.capture_event();
            shell.request_redraw();
            return;
        }

        let running = tree.state.downcast_ref::<Glide>().running;
        if running && let Event::Window(window::Event::RedrawRequested(now)) = event {
            let finished = {
                let glide = tree.state.downcast_mut::<Glide>();
                let mut frame_step = FrameStep {
                    now: *now,
                    glide,
                    done: true,
                    stepped: false,
                };
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    &mut frame_step,
                );
                frame_step.done
            };
            let glide = tree.state.downcast_mut::<Glide>();
            if finished {
                glide.stop();
            } else {
                shell.request_redraw();
            }
            // The list is redrawn under a hidden pointer while it glides; once it settles, a
            // pointer move brings hover back where the pointer actually is.
            // A row held for reordering keeps the real pointer, so it stays under the hand.
            let child_cursor = if finished || crate::reorder::dragging() {
                cursor
            } else {
                mouse::Cursor::Unavailable
            };
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                child_cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if finished {
                self.restore_hover(tree, layout, cursor, renderer, clipboard, shell, viewport);
            }
            return;
        }

        let hide_hover = matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }))
            && tree.state.downcast_ref::<Glide>().hides_hover(Instant::now());
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            if hide_hover {
                mouse::Cursor::Unavailable
            } else {
                cursor
            },
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    /// Tells the app where the list is when [`smooth_tracked`] asked for it (see there).
    fn report_offset(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(step) = self.track.as_ref().map(|track| track.step) else {
            return;
        };
        let Some((y, _)) = self.probe(tree, layout, renderer, None, None).found else {
            return;
        };
        let reported = &mut tree.state.downcast_mut::<Glide>().reported;
        if let Some(y) = reported.next(y, step, Instant::now()) {
            if let Some(track) = &self.track {
                shell.publish((track.on_offset)(y));
            }
        } else if let Some(due) = reported.owed_at {
            shell.request_redraw_at(due);
        }
    }

    /// Brings hover back under the pointer after the list moved beneath it.
    #[allow(clippy::too_many_arguments)]
    fn restore_hover(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Some(position) = cursor.position() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                &Event::Mouse(mouse::Event::CursorMoved { position }),
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn probe(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        cursor: Option<Point>,
        wheel_up: Option<bool>,
    ) -> Probe {
        let mut probe = Probe {
            cursor,
            wheel_up,
            ..Probe::default()
        };
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut probe);
        probe
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for SmoothWheel<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Glide>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Glide::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.update_inner(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
        self.report_offset(tree, layout, renderer, shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let cursor = if tree.state.downcast_ref::<Glide>().hides_hover(Instant::now()) {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_matches_csharp_exponential_smoothing() {
        // One 60 Hz frame closes 1 - e^(-8.5/60) ≈ 13.2% of the way.
        let y = step(0.0, 100.0, 1.0 / 60.0, LAMBDA);
        assert!((y - 13.21).abs() < 0.05, "{y}");
    }

    #[test]
    fn step_is_frame_rate_independent() {
        let mut a = 0.0;
        for _ in 0..60 {
            a = step(a, 1000.0, 1.0 / 60.0, LAMBDA);
        }
        let mut b = 0.0;
        for _ in 0..144 {
            b = step(b, 1000.0, 1.0 / 144.0, LAMBDA);
        }
        assert!((a - b).abs() < 0.5, "60 Hz {a} vs 144 Hz {b}");
    }

    #[test]
    fn step_snaps_when_close_and_caps_long_frames() {
        assert_eq!(step(99.6, 100.0, 1.0 / 60.0, LAMBDA), 100.0);
        // A 2 s stall advances like a 100 ms frame, not straight to the end.
        let y = step(0.0, 1000.0, 2.0, LAMBDA);
        assert!((y - 572.6).abs() < 1.0, "{y}");
    }

    fn deltas(t0: Instant, every_ms: u64, dys: &[f32]) -> Vec<(Instant, f32)> {
        dys.iter()
            .enumerate()
            .map(|(i, &dy)| (t0 + Duration::from_millis(every_ms * i as u64), dy))
            .collect()
    }

    #[test]
    fn release_velocity_follows_the_last_strokes() {
        let t0 = Instant::now();
        // 10 px every 10 ms: 1000 px/s, lifted right after the last delta.
        let touch = deltas(t0, 10, &[10.0; 12]);
        let lift = touch.last().unwrap().0 + Duration::from_millis(5);
        let v = release_velocity(&touch, lift);
        assert!((v - 1000.0).abs() < 1.0, "{v}");
        // Scrolling the other way gives the other sign.
        let up: Vec<_> = touch.iter().map(|&(at, dy)| (at, -dy)).collect();
        assert!(release_velocity(&up, lift) < -900.0);
    }

    #[test]
    fn resting_before_lift_or_no_deltas_means_no_fling() {
        let t0 = Instant::now();
        let touch = deltas(t0, 10, &[10.0; 6]);
        let late = touch.last().unwrap().0 + REST_BEFORE_LIFT + Duration::from_millis(1);
        assert_eq!(release_velocity(&touch, late), 0.0);
        assert_eq!(release_velocity(&[], t0), 0.0);
        // A single stroke before the lift is a brush, not a fling.
        assert_eq!(release_velocity(&[(t0, 50.0)], t0), 0.0);
    }

    #[test]
    fn release_velocity_is_capped_and_never_divides_by_a_tiny_span() {
        let t0 = Instant::now();
        // Deltas batched into one wake must not read as an enormous speed.
        let v = release_velocity(&[(t0, 50.0), (t0, 50.0)], t0);
        assert!((v - 3000.0).abs() < 1.0, "{v}");
        let v = release_velocity(&[(t0, 1.0), (t0, 10_000.0)], t0);
        assert_eq!(v, FLING_MAX_SPEED);
    }

    #[test]
    fn a_fling_starts_at_the_release_speed() {
        // Distance v / λ: the first frame moves at v.
        let v = 2000.0;
        let distance = v / FLING_LAMBDA;
        let dt = 1.0 / 240.0;
        let y = step(0.0, distance, dt, FLING_LAMBDA);
        let speed = y / dt;
        assert!((speed - v).abs() / v < 0.02, "{speed}");
    }

    #[test]
    fn offsets_are_reported_per_step_and_exactly_once_they_rest() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut r = Reported::default();
        // The first offset is always reported.
        assert_eq!(r.next(0.0, 48.0, ms(0)), Some(0.0));
        // Moves inside the first step are owed, not published.
        assert_eq!(r.next(10.0, 48.0, ms(8)), None);
        assert_eq!(r.next(30.0, 48.0, ms(16)), None);
        // Crossing into the next step publishes at once.
        assert_eq!(r.next(50.0, 48.0, ms(24)), Some(50.0));
        assert_eq!(r.next(60.0, 48.0, ms(32)), None);
        // Resting: nothing before the settle time, then the exact offset, then nothing more.
        assert_eq!(r.next(60.0, 48.0, ms(100)), None);
        assert_eq!(r.next(60.0, 48.0, ms(32) + OFFSET_SETTLE), Some(60.0));
        assert_eq!(r.next(60.0, 48.0, ms(1000)), None);
        // Going back up across a step boundary publishes too.
        assert_eq!(r.next(40.0, 48.0, ms(1010)), Some(40.0));
    }
}
