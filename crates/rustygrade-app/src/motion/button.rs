//! The app's push button: iced's `Button` (same layout, events and styles) plus Material's press
//! ripple. Outside the Material theme, or with animations off, it draws exactly what iced draws.

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::window::RedrawRequest;
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Point, Rectangle, Renderer, Size,
    Theme, Vector, border, mouse, touch, window,
};

pub use iced::widget::button::{DEFAULT_PADDING, Status, Style};

use super::{Ease, FRAME, enabled, lerp, progress};

const GROW: Duration = Duration::from_millis(350);
const FADE: Duration = Duration::from_millis(220);
/// A quick tap still shows this much of the growth before it fades.
const MIN_SHOWN: Duration = Duration::from_millis(180);
/// Material's pressed state layer.
const PRESSED_ALPHA: f32 = 0.12;
/// Material's state-layer change (hover in/out, enable/disable): the colors cross-fade this long.
const STATE_FADE: Duration = Duration::from_millis(150);

type StyleFn<'a> = Box<dyn Fn(&Theme, Status) -> Style + 'a>;

/// Creates a [`Button`] with the given content.
pub fn button<'a, Message>(content: impl Into<Element<'a, Message>>) -> Button<'a, Message> {
    let content = content.into();
    let size = content.as_widget().size_hint();
    Button {
        content,
        on_press: None,
        width: size.width.fluid(),
        height: size.height.fluid(),
        padding: DEFAULT_PADDING,
        style: Box::new(iced::widget::button::primary),
        status: None,
    }
}

pub struct Button<'a, Message> {
    content: Element<'a, Message>,
    on_press: Option<Message>,
    width: Length,
    height: Length,
    padding: Padding,
    style: StyleFn<'a>,
    status: Option<Status>,
}

impl<'a, Message> Button<'a, Message> {
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn padding<P: Into<Padding>>(mut self, padding: P) -> Self {
        self.padding = padding.into();
        self
    }

    /// The message produced on a press; without one the button is disabled.
    pub fn on_press(mut self, on_press: Message) -> Self {
        self.on_press = Some(on_press);
        self
    }

    pub fn on_press_maybe(mut self, on_press: Option<Message>) -> Self {
        self.on_press = on_press;
        self
    }

    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self {
        self.style = Box::new(style);
        self
    }
}

#[derive(Debug, Clone, Copy)]
struct Ripple {
    /// The press, relative to the button.
    origin: Point,
    started: Instant,
    released: Option<Instant>,
}

impl Ripple {
    fn grown(&self, now: Instant) -> f32 {
        progress(self.started, now, GROW, Ease::CubicOut)
    }

    /// When the fade begins, once released.
    fn fade_start(&self) -> Option<Instant> {
        self.released.map(|r| r.max(self.started + MIN_SHOWN))
    }

    fn opacity(&self, now: Instant) -> f32 {
        match self.fade_start() {
            Some(start) if now >= start => 1.0 - progress(start, now, FADE, Ease::Linear),
            _ => 1.0,
        }
    }

    fn finished(&self, now: Instant) -> bool {
        !enabled() || self.fade_start().is_some_and(|s| now >= s + FADE)
    }

    /// Held and fully grown: nothing moves until the release.
    fn resting(&self, now: Instant) -> bool {
        self.released.is_none() && now >= self.started + GROW
    }

    /// The shape at `now`: a circle growing from the press until it covers the button. iced can only
    /// clip to rectangles, so the shape itself stays inside the rounded corners: the circle's middle
    /// is kept far enough from the edges while it is small, then it stretches between them with
    /// corners that close down to the button's own.
    fn shape(&self, size: Size, radius: border::Radius, now: Instant) -> (Rectangle, border::Radius) {
        let half = size.width.min(size.height) / 2.0;
        let own = [
            radius.top_left,
            radius.top_right,
            radius.bottom_right,
            radius.bottom_left,
        ]
        .map(|r| r.min(half));
        let corners = [
            Point::ORIGIN,
            Point::new(size.width, 0.0),
            Point::new(size.width, size.height),
            Point::new(0.0, size.height),
        ];
        let reach = corners
            .iter()
            .map(|c| c.distance(self.origin))
            .fold(0.0_f32, f32::max);
        // Past the corner, as the middle moves inwards while the circle grows.
        let r = lerp(0.0, reach + half, self.grown(now));
        let q = r.min(half);
        let mid = keep_inside(self.origin, size, own, q);

        let left = (mid.x - r).max(0.0);
        let top = (mid.y - r).max(0.0);
        let rect = Rectangle {
            x: left,
            y: top,
            width: (mid.x + r).min(size.width) - left,
            height: (mid.y + r).min(size.height) - top,
        };
        let mut round = [0.0; 4];
        for i in 0..4 {
            let left_over = (corners[i].distance(mid) - r).max(0.0);
            round[i] = own[i].max(q.min(own[i] + 2.5 * left_over));
        }
        (
            rect,
            border::Radius {
                top_left: round[0],
                top_right: round[1],
                bottom_right: round[2],
                bottom_left: round[3],
            },
        )
    }
}

/// Moves `p` so that a circle of radius `q` around it fits a `size` box with corner radii `own`
/// (clockwise from the top left).
fn keep_inside(p: Point, size: Size, own: [f32; 4], q: f32) -> Point {
    let (w, h) = (size.width, size.height);
    let mut p = Point::new(
        p.x.clamp(q.min(w / 2.0), (w - q).max(w / 2.0)),
        p.y.clamp(q.min(h / 2.0), (h - q).max(h / 2.0)),
    );
    let centers = [
        Point::new(own[0], own[0]),
        Point::new(w - own[1], own[1]),
        Point::new(w - own[2], h - own[2]),
        Point::new(own[3], h - own[3]),
    ];
    for (i, c) in centers.into_iter().enumerate() {
        let outward_x = if i == 0 || i == 3 { p.x < c.x } else { p.x > c.x };
        let outward_y = if i < 2 { p.y < c.y } else { p.y > c.y };
        let limit = (own[i] - q).max(0.0);
        let d = p.distance(c);
        if outward_x && outward_y && d > limit {
            p = c + (p - c) * (limit / d);
        }
    }
    p
}

/// A cross-fade between the styles of two statuses.
#[derive(Debug, Clone, Copy)]
struct StatusFade {
    from: Status,
    to: Status,
    start: Instant,
}

impl StatusFade {
    fn amount(&self, now: Instant) -> f32 {
        progress(self.start, now, STATE_FADE, Ease::Linear)
    }

    fn running(&self, now: Instant) -> bool {
        enabled() && self.from != self.to && now.saturating_duration_since(self.start) < STATE_FADE
    }

    /// Heads for `to` from wherever the fade is at `now`; turning back midway reverses it.
    fn retarget(self, to: Status, now: Instant) -> Self {
        if to == self.to {
            return self;
        }
        if to == self.from && self.running(now) {
            let left = STATE_FADE.saturating_sub(now.saturating_duration_since(self.start));
            return Self {
                from: self.to,
                to,
                start: now.checked_sub(left).unwrap_or(now),
            };
        }
        Self {
            from: self.to,
            to,
            start: now,
        }
    }
}

#[derive(Debug, Default)]
struct State {
    is_pressed: bool,
    ripple: Option<Ripple>,
    fade: Option<StatusFade>,
}

fn mix_background(a: Option<Background>, b: Option<Background>, t: f32) -> Option<Background> {
    let color = |bg: Option<Background>| match bg {
        None => Some(Color::TRANSPARENT),
        Some(Background::Color(c)) => Some(c),
        Some(_) => None,
    };
    match (color(a), color(b)) {
        (Some(x), Some(y)) => {
            // A see-through end keeps the other's hue, so it fades instead of passing through black.
            let x = if x.a == 0.0 { Color { a: 0.0, ..y } } else { x };
            let y = if y.a == 0.0 { Color { a: 0.0, ..x } } else { y };
            Some(Background::Color(super::lerp_color(x, y, t)))
        }
        _ => b,
    }
}

/// The style partway (`t`) from `a` to `b`.
fn mix_style(a: Style, b: Style, t: f32) -> Style {
    let edge = |c: Color, w: f32, other: Color| {
        if w == 0.0 {
            Color { a: 0.0, ..other }
        } else {
            c
        }
    };
    Style {
        background: mix_background(a.background, b.background, t),
        text_color: super::lerp_color(a.text_color, b.text_color, t),
        border: Border {
            color: super::lerp_color(
                edge(a.border.color, a.border.width, b.border.color),
                edge(b.border.color, b.border.width, a.border.color),
                t,
            ),
            width: lerp(a.border.width, b.border.width, t),
            radius: b.border.radius,
        },
        ..b
    }
}

impl<'a, Message: Clone + 'a> Widget<Message, Theme, Renderer> for Button<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::padded(limits, self.width, self.height, self.padding, |limits| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            if let Some(content) = layout.children().next() {
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    content,
                    renderer,
                    operation,
                );
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // Before the content, which may capture the release.
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. })
            | Event::Window(window::Event::Unfocused) => {
                if let Some(ripple) = &mut state.ripple
                    && ripple.released.is_none()
                {
                    ripple.released = Some(Instant::now());
                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some(ripple) = state.ripple {
                    if ripple.finished(*now) {
                        state.ripple = None;
                    } else if !ripple.resting(*now) {
                        shell.request_redraw_at(RedrawRequest::At(*now + FRAME));
                    }
                }
            }
            _ => {}
        }

        if let Some(content) = layout.children().next() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                content,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if shell.is_event_captured() {
            return;
        }

        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if self.on_press.is_some() && cursor.is_over(bounds) {
                    state.is_pressed = true;
                    if enabled() && crate::theme::t().is_material() {
                        state.ripple = Some(Ripple {
                            origin: cursor
                                .position_in(bounds)
                                .unwrap_or(Point::new(bounds.width / 2.0, bounds.height / 2.0)),
                            started: Instant::now(),
                            released: None,
                        });
                        shell.request_redraw();
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                if let Some(on_press) = &self.on_press
                    && state.is_pressed
                {
                    state.is_pressed = false;
                    if cursor.is_over(bounds) {
                        shell.publish(on_press.clone());
                    }
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                state.is_pressed = false;
            }
            _ => {}
        }

        let current = if self.on_press.is_none() {
            Status::Disabled
        } else if cursor.is_over(bounds) {
            if state.is_pressed {
                Status::Pressed
            } else {
                Status::Hovered
            }
        } else {
            Status::Active
        };
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.status = Some(current);
            if crate::theme::t().is_material() && enabled() {
                let fade = match state.fade {
                    Some(f) => f.retarget(current, *now),
                    // First sight: already there.
                    None => StatusFade {
                        from: current,
                        to: current,
                        start: *now,
                    },
                };
                state.fade = Some(fade);
                if fade.running(*now) {
                    shell.request_redraw_at(RedrawRequest::At(*now + FRAME));
                }
            } else {
                state.fade = None;
            }
        } else if self.status.is_some_and(|status| status != current) {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let status = self.status.unwrap_or(Status::Disabled);
        let mut style = (self.style)(theme, status);
        if let Some(fade) = tree.state.downcast_ref::<State>().fade
            && fade.to == status
        {
            let now = Instant::now();
            if fade.running(now) {
                style = mix_style((self.style)(theme, fade.from), style, fade.amount(now));
            }
        }
        if style.background.is_some() || style.border.width > 0.0 || style.shadow.color.a > 0.0 {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: style.border,
                    shadow: style.shadow,
                    snap: style.snap,
                },
                style
                    .background
                    .unwrap_or(Background::Color(Color::TRANSPARENT)),
            );
        }
        if let Some(content) = layout.children().next() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &renderer::Style {
                    text_color: style.text_color,
                },
                content,
                cursor,
                viewport,
            );
        }

        let Some(ripple) = tree.state.downcast_ref::<State>().ripple else {
            return;
        };
        let now = Instant::now();
        let alpha = PRESSED_ALPHA * ripple.opacity(now);
        if alpha <= 0.001 || !enabled() || !crate::theme::t().is_material() {
            return;
        }
        // Above the content (covers included), like Material's state layers.
        if let Some(clip) = bounds.intersection(viewport) {
            let (shape, radius) = ripple.shape(bounds.size(), style.border.radius, now);
            renderer.with_layer(clip, |r| {
                r.fill_quad(
                    Quad {
                        bounds: shape + Vector::new(bounds.x, bounds.y),
                        border: Border {
                            radius,
                            ..Border::default()
                        },
                        ..Quad::default()
                    },
                    Background::Color(Color {
                        a: alpha,
                        ..style.text_color
                    }),
                );
            });
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.on_press.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next()?,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: Clone + 'a> From<Button<'a, Message>> for Element<'a, Message> {
    fn from(button: Button<'a, Message>) -> Self {
        Element::new(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ripple(origin: Point) -> (Ripple, Instant) {
        let started = Instant::now();
        (
            Ripple {
                origin,
                started,
                released: None,
            },
            started,
        )
    }

    /// Whether `p` is inside the rounded box.
    fn inside(p: Point, rect: Rectangle, r: border::Radius) -> bool {
        let max = rect.width.min(rect.height) / 2.0;
        let radii = [r.top_left, r.top_right, r.bottom_right, r.bottom_left].map(|v| v.min(max));
        let corners = [
            (rect.x, rect.y, 1.0, 1.0),
            (rect.x + rect.width, rect.y, -1.0, 1.0),
            (rect.x + rect.width, rect.y + rect.height, -1.0, -1.0),
            (rect.x, rect.y + rect.height, 1.0, -1.0),
        ];
        let e = 0.6;
        if p.x < rect.x - e
            || p.y < rect.y - e
            || p.x > rect.x + rect.width + e
            || p.y > rect.y + rect.height + e
        {
            return false;
        }
        corners.iter().zip(radii).all(|(&(x, y, sx, sy), r)| {
            let c = Point::new(x + sx * r, y + sy * r);
            let out = (p.x - c.x) * sx < 0.0 && (p.y - c.y) * sy < 0.0;
            !out || p.distance(c) <= r + e
        })
    }

    #[test]
    fn ripple_grows_from_the_press_to_the_whole_button() {
        for (w, h, rad) in [(100.0, 40.0, 999.0), (600.0, 56.0, 8.0), (200.0, 260.0, 12.0), (32.0, 32.0, 999.0)] {
            let size = Size::new(w, h);
            let (r, t0) = ripple(Point::new(w * 0.3, h * 0.4));
            let radius = border::Radius::from(rad);
            let (start, _) = r.shape(size, radius, t0);
            assert_eq!((start.width, start.height), (0.0, 0.0));
            assert!((start.x - w * 0.3).abs() < 0.01 && (start.y - h * 0.4).abs() < 0.01);
            let (end, round) = r.shape(size, radius, t0 + GROW);
            assert!((end.width - w).abs() < 0.01 && (end.height - h).abs() < 0.01, "{end:?}");
            let own = rad.min(w.min(h) / 2.0);
            assert!((round.top_left - own).abs() < 0.01 && (round.bottom_right - own).abs() < 0.01);
        }
    }

    #[test]
    fn ripple_never_crosses_the_rounded_corners() {
        for (w, h, rad) in [(100.0, 40.0, 999.0), (600.0, 56.0, 8.0), (200.0, 260.0, 28.0), (32.0, 32.0, 999.0)] {
            let size = Size::new(w, h);
            let radius = border::Radius::from(rad);
            let whole = Rectangle::with_size(size);
            for (fx, fy) in [(0.02, 0.5), (0.1, 0.15), (0.95, 0.9), (0.5, 0.5), (0.97, 0.5)] {
                let (r, t0) = ripple(Point::new(w * fx, h * fy));
                for step in 0..=20 {
                    let (shape, round) = r.shape(size, radius, t0 + GROW * step / 20);
                    // Points along the outline of the ripple.
                    for i in 0..=40 {
                        for j in [0.0, 1.0] {
                            let k = i as f32 / 40.0;
                            for p in [
                                Point::new(shape.x + shape.width * k, shape.y + shape.height * j),
                                Point::new(shape.x + shape.width * j, shape.y + shape.height * k),
                            ] {
                                if inside(p, shape, round) {
                                    assert!(inside(p, whole, radius), "{w}x{h} {fx},{fy} step {step} {p:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn status_fade_reverses_from_where_it_is() {
        let _lock = crate::motion::tests::ENABLED_TEST_LOCK.lock().unwrap();
        let _on = crate::motion::tests::with_enabled(true);
        let t0 = Instant::now();
        let f = StatusFade {
            from: Status::Active,
            to: Status::Active,
            start: t0,
        };
        let hover = f.retarget(Status::Hovered, t0);
        assert_eq!((hover.from, hover.to), (Status::Active, Status::Hovered));
        // Leaving a third of the way in: the way back starts two thirds done.
        let at = t0 + STATE_FADE / 3;
        let back = hover.retarget(Status::Active, at);
        assert_eq!((back.from, back.to), (Status::Hovered, Status::Active));
        let done = at.saturating_duration_since(back.start);
        assert!(
            done >= STATE_FADE * 2 / 3 - Duration::from_millis(1),
            "{done:?}"
        );
        assert_eq!(back.retarget(Status::Active, at).start, back.start);
    }

    #[test]
    fn mixed_styles_fade_from_transparent_without_darkening() {
        let red = Color::from_rgb(1.0, 0.0, 0.0);
        let a = Style {
            background: None,
            ..Style::default()
        };
        let b = Style {
            background: Some(Background::Color(red)),
            ..Style::default()
        };
        let Some(Background::Color(mid)) = mix_style(a, b, 0.5).background else {
            panic!("expected a color");
        };
        assert!(
            (mid.r - 1.0).abs() < 1e-6 && (mid.a - 0.5).abs() < 1e-6,
            "{mid:?}"
        );
        assert_eq!(mix_style(a, b, 1.0).background, b.background);
    }

    #[test]
    fn ripple_rests_while_held_and_fades_after_release() {
        let (mut r, t0) = ripple(Point::ORIGIN);
        assert!(!r.resting(t0));
        assert!(r.resting(t0 + GROW));
        assert!(!r.finished(t0 + GROW * 10));
        assert_eq!(r.opacity(t0 + GROW * 10), 1.0);

        // A tap is shown for MIN_SHOWN before it fades.
        r.released = Some(t0 + Duration::from_millis(10));
        assert_eq!(r.opacity(t0 + MIN_SHOWN), 1.0);
        assert!(r.opacity(t0 + MIN_SHOWN + FADE / 2) < 0.6);
        assert!(r.finished(t0 + MIN_SHOWN + FADE));
    }
}
