//! Page switches (Material's "shared axis X" transition): when the page a channel shows changes, the
//! new one slides in from the side of the tab it replaces and fades in over the page background.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::advanced::layout::Layout;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::window::RedrawRequest;
use iced::{Background, Color, Element, Event, Rectangle, Vector, mouse, window};

use super::{Ease, FRAME, delegate_single_child_core, dev, enabled, progress};

const DUR: Duration = Duration::from_millis(320);
/// How far the incoming page travels sideways (px); a page with no side to come from rises this much less.
const SHIFT: f32 = 36.0;
const RISE: f32 = 12.0;

#[derive(Debug, Clone, Copy)]
struct Entry {
    key: u64,
    order: i32,
    start: Instant,
    /// -1 from the left, 1 from the right, 0 from below.
    dir: f32,
}

/// Entrances nested in a new page that come on screen this soon after the switch skip theirs.
const NESTED_WINDOW: Duration = Duration::from_millis(120);

thread_local! {
    static PAGES: RefCell<HashMap<&'static str, Entry>> = RefCell::new(HashMap::new());
    /// When the last page switch started.
    static SWITCHED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Whether a page switch has just started (nested entrances stay still then: the page moves).
pub(super) fn switched_at(now: Instant) -> bool {
    SWITCHED_AT.with(|s| {
        s.get()
            .is_some_and(|at| now.saturating_duration_since(at) < NESTED_WINDOW)
    })
}

/// Shows `content` as the page `key` of `channel`. `order` is the page's place in the navigation
/// (left to right): a switch to a higher one slides in from the right, a lower one from the left.
pub fn page<'a, Message: 'a>(
    channel: &'static str,
    key: u64,
    order: i32,
    background: Color,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Page {
        channel,
        key,
        order,
        background,
        content: content.into(),
    })
}

struct Page<'a, Message> {
    channel: &'static str,
    key: u64,
    order: i32,
    background: Color,
    content: Element<'a, Message>,
}

impl<Message> Page<'_, Message> {
    /// The channel's entry, switched to this page at `now` if it showed another one.
    fn sync(&self, now: Instant) -> Entry {
        PAGES.with(|p| {
            let mut p = p.borrow_mut();
            let e = p.entry(self.channel).or_insert(Entry {
                key: self.key,
                order: self.order,
                // The first page is simply there.
                start: now.checked_sub(DUR).unwrap_or(now),
                dir: 0.0,
            });
            if e.key != self.key {
                e.dir = (self.order - e.order).signum() as f32;
                e.key = self.key;
                e.order = self.order;
                e.start = now;
                if enabled() {
                    SWITCHED_AT.with(|s| s.set(Some(now)));
                }
            }
            *e
        })
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Page<'_, Message> {
    delegate_single_child_core!();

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
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let start = self.sync(*now).start;
            if enabled() && now.saturating_duration_since(start) < DUR {
                dev::log_frame(*now);
                shell.request_redraw_at(RedrawRequest::At(*now + FRAME));
            }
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
        let child = &tree.children[0];
        // Normally switched by the redraw event already; a picture taken first switches here.
        let entry = self.sync(Instant::now());
        let v = progress(entry.start, Instant::now(), DUR, Ease::CubicOut);
        if v >= 1.0 {
            self.content
                .as_widget()
                .draw(child, renderer, theme, style, layout, cursor, viewport);
            return;
        }
        let dir = entry.dir;
        let left = 1.0 - v;
        let offset = if dir == 0.0 {
            Vector::new(0.0, RISE * left)
        } else {
            Vector::new(dir * SHIFT * left, 0.0)
        };
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        renderer.with_layer(clip, |r| {
            r.with_translation(offset, |r| {
                self.content
                    .as_widget()
                    .draw(child, r, theme, style, layout, cursor, viewport);
            });
        });
        // Fades in a little faster than it moves, like Material's incoming page.
        let cover = (1.0 - v * 1.25).max(0.0);
        if cover > 0.0 {
            renderer.with_layer(clip, |r| {
                r.fill_quad(
                    Quad {
                        bounds,
                        ..Quad::default()
                    },
                    Background::Color(Color {
                        a: self.background.a * cover,
                        ..self.background
                    }),
                );
            });
        }
    }
}
