//! A marker for the active child of a row or column: drawn behind (pill) or under (bar) it, it glides
//! from the child that was active to the one that is now, instead of jumping. The navigation tabs
//! use it, and so do the synced lyric lines, whose marker also carries the note glyph.

use std::cell::Cell;
use std::time::{Duration, Instant};

use iced::advanced::layout::Layout;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::svg::{Renderer as _, Svg};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::widget::svg;
use iced::window::RedrawRequest;
use iced::{Background, Border, Color, Element, Event, Rectangle, mouse, window};

use super::{Ease, FRAME, enabled, lerp, progress};

const TAB_DUR: Duration = Duration::from_millis(300);

/// What marks the active tab.
#[derive(Debug, Clone, Copy)]
pub enum Marker {
    /// Fills the tab's whole box, behind its label.
    Pill { color: Color, radius: f32 },
    /// A strip along the bottom of the tab, `inset` px in from its sides.
    Bar {
        color: Color,
        height: f32,
        inset: f32,
    },
}

/// An icon that rides along with the marker, `inset` px in from its left edge, centred vertically.
#[derive(Debug, Clone)]
pub struct Glyph {
    pub handle: svg::Handle,
    pub size: f32,
    pub inset: f32,
    pub color: Color,
}

/// How the marker shows up when nothing was marked before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Appear {
    /// Grows out of the child's middle.
    Grow,
    /// Fades in where it is.
    Fade,
}

/// Wraps `tabs` (a row whose children are the tabs) and marks child `active`.
pub fn tab_indicator<'a, Message: 'a>(
    active: Option<usize>,
    marker: Marker,
    tabs: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Indicator {
        active,
        animate: true,
        marker,
        glyph: None,
        dur: TAB_DUR,
        ease: Ease::CubicInOut,
        appear: Appear::Grow,
        content: tabs.into(),
    })
}

/// Wraps `lines` (a column whose children are the lines) and marks child `active` with `marker` and
/// `glyph`. A change of `active` glides over `dur` only when `animate` is set (a step to the next
/// line); otherwise (a seek, a new document, the list scrolling its window) the marker jumps.
pub fn line_marker<'a, Message: 'a>(
    active: Option<usize>,
    animate: bool,
    dur: Duration,
    marker: Marker,
    glyph: Option<Glyph>,
    lines: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Indicator {
        active,
        animate,
        marker,
        glyph,
        dur,
        ease: Ease::CubicOut,
        appear: Appear::Fade,
        content: lines.into(),
    })
}

struct Indicator<'a, Message> {
    active: Option<usize>,
    animate: bool,
    marker: Marker,
    glyph: Option<Glyph>,
    dur: Duration,
    ease: Ease,
    appear: Appear,
    content: Element<'a, Message>,
}

struct State {
    active: Option<usize>,
    /// Whether the last change of the active child animates.
    glide: bool,
    /// Where the marker was when the active child last changed (`None`: nothing was marked).
    from: Option<Rectangle>,
    start: Instant,
    /// The marker's box as last drawn.
    drawn: Cell<Option<Rectangle>>,
}

impl State {
    fn moving(&self, now: Instant, dur: Duration) -> bool {
        self.glide && enabled() && now.saturating_duration_since(self.start) < dur
    }
}

fn lerp_rect(a: Rectangle, b: Rectangle, t: f32) -> Rectangle {
    Rectangle {
        x: lerp(a.x, b.x, t),
        y: lerp(a.y, b.y, t),
        width: lerp(a.width, b.width, t),
        height: lerp(a.height, b.height, t),
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Indicator<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            active: self.active,
            glide: false,
            from: None,
            start: Instant::now(),
            drawn: Cell::new(None),
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.active != self.active {
            state.active = self.active;
            // From where it is now (mid-glide included); with nothing shown it appears in place.
            state.glide = self.animate;
            state.from = state.drawn.get();
            state.start = Instant::now();
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> iced::Size<iced::Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> iced::Size<iced::Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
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
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && tree.state.downcast_ref::<State>().moving(*now, self.dur)
        {
            shell.request_redraw_at(RedrawRequest::At(*now + FRAME));
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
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
        let state = tree.state.downcast_ref::<State>();
        let target = self
            .active
            .and_then(|i| layout.children().nth(i))
            .map(|child| {
                let b = child.bounds();
                match self.marker {
                    Marker::Pill { .. } => b,
                    Marker::Bar { height, inset, .. } => Rectangle {
                        x: b.x + inset,
                        y: b.y + b.height - height,
                        width: (b.width - 2.0 * inset).max(0.0),
                        height,
                    },
                }
            });
        // The marker's box and opacity now; with nothing marked any more it fades out where it was.
        let shown = match (target, state.from) {
            (None, Some(from)) if state.moving(Instant::now(), self.dur) => Some((
                from,
                1.0 - progress(state.start, Instant::now(), self.dur, self.ease),
            )),
            _ => None,
        };
        let shown = shown.or_else(|| {
            target.map(|to| {
                let now = Instant::now();
                if !state.moving(now, self.dur) {
                    return (to, 1.0);
                }
                let t = progress(state.start, now, self.dur, self.ease);
                match (state.from, self.appear) {
                    (Some(from), _) => (lerp_rect(from, to, t), 1.0),
                    (None, Appear::Grow) => {
                        let from = Rectangle {
                            x: to.center_x(),
                            width: 0.0,
                            ..to
                        };
                        (lerp_rect(from, to, t), 1.0)
                    }
                    (None, Appear::Fade) => (to, t),
                }
            })
        });
        state.drawn.set(target.and(shown.map(|(rect, _)| rect)));
        if let Some((rect, alpha)) = shown {
            let (color, radius) = match self.marker {
                Marker::Pill { color, radius } => (color, radius),
                Marker::Bar { color, .. } => (color, 0.0),
            };
            renderer.fill_quad(
                Quad {
                    bounds: rect,
                    border: Border {
                        radius: radius.into(),
                        ..Border::default()
                    },
                    ..Quad::default()
                },
                Background::Color(Color {
                    a: color.a * alpha,
                    ..color
                }),
            );
            if let Some(glyph) = &self.glyph {
                let bounds = Rectangle {
                    x: rect.x + glyph.inset,
                    y: rect.center_y() - glyph.size / 2.0,
                    width: glyph.size,
                    height: glyph.size,
                };
                if let Some(clip) = bounds.intersection(viewport) {
                    renderer.draw_svg(
                        Svg::new(glyph.handle.clone())
                            .color(glyph.color)
                            .opacity(alpha),
                        bounds,
                        clip,
                    );
                }
            }
        }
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
}
