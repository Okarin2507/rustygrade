use std::cell::Cell;

use iced::widget::canvas::{self, Canvas};
use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, text, tooltip};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Point, Rectangle, Renderer,
    Size, Theme, mouse, window,
};

use super::bold;
use crate::{Message, theme};

#[derive(Debug, Clone, Copy)]
pub(crate) struct SeekStripSpec {
    pub height: f32,
    pub track_h: f32,
    pub fill: Color,
    pub track: Color,
    pub knob: Option<Color>,
}

#[derive(Default)]
struct SeekState {
    dragging: bool,
    hovered: bool,
}

struct SeekStrip {
    pos: f64,
    max_dur: f64,
    spec: SeekStripSpec,
}

impl SeekStrip {
    fn seek_pos(&self, bounds: Rectangle, cursor_pos: Point) -> f64 {
        let w = bounds.width.max(1.0);
        let frac = ((cursor_pos.x - bounds.x) / w).clamp(0.0, 1.0) as f64;
        frac * self.max_dur.max(0.0)
    }
}

impl canvas::Program<Message> for SeekStrip {
    type State = SeekState;

    fn update(
        &self,
        state: &mut SeekState,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let over = cursor.is_over(bounds);
                let prev = state.hovered;
                state.hovered = over;
                if state.dragging
                    && let Some(p) = cursor.position()
                {
                    return Some(
                        canvas::Action::publish(Message::SeekDragging(self.seek_pos(bounds, p)))
                            .and_capture(),
                    );
                }
                if over != prev {
                    return Some(canvas::Action::request_redraw());
                }
                None
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if !cursor.is_over(bounds) {
                    return None;
                }
                let p = cursor.position()?;
                state.dragging = true;
                Some(
                    canvas::Action::publish(Message::SeekDragging(self.seek_pos(bounds, p)))
                        .and_capture(),
                )
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    state.dragging = false;
                    return Some(canvas::Action::publish(Message::SeekCommit).and_capture());
                }
                None
            }
            iced::Event::Window(window::Event::Unfocused) => {
                if state.dragging || state.hovered {
                    state.dragging = false;
                    state.hovered = false;
                    return Some(canvas::Action::request_redraw());
                }
                None
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        state: &SeekState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging || cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        state: &SeekState,
        renderer: &Renderer,
        _t: &Theme,
        bounds: Rectangle,
        _c: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let frac = if self.max_dur > 0.0 {
            (self.pos / self.max_dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let th = self.spec.track_h;
        let ty = (bounds.height - th) * 0.5;
        let fw = (bounds.width * frac).max(0.0);
        if crate::theme::t().is_material() {
            let bar = |w: f32| {
                canvas::Path::rounded_rectangle(
                    Point::new(0.0, ty),
                    Size::new(w, th),
                    (th * 0.5).into(),
                )
            };
            frame.fill(&bar(bounds.width), self.spec.track);
            if fw > 0.5 {
                frame.fill(&bar(fw.max(th)), self.spec.fill);
            }
            if let Some(kc) = self.spec.knob {
                let r = if state.hovered || state.dragging { 6.0 } else { 4.0 };
                let r = (bounds.height * 0.5).min(r);
                let x = fw.clamp(r, (bounds.width - r).max(r));
                frame.fill(
                    &canvas::Path::circle(Point::new(x, bounds.height * 0.5), r),
                    kc,
                );
            }
            return vec![frame.into_geometry()];
        }
        frame.fill_rectangle(
            Point::new(0.0, ty),
            Size::new(bounds.width, th),
            self.spec.track,
        );
        if fw > 0.5 {
            frame.fill_rectangle(Point::new(0.0, ty), Size::new(fw, th), self.spec.fill);
        }
        if (state.hovered || state.dragging)
            && let Some(kc) = self.spec.knob
        {
            let kw = 6.0;
            let kh = (th + 6.0).min(bounds.height);
            let kx = (fw - kw * 0.5).clamp(0.0, (bounds.width - kw).max(0.0));
            let ky = (bounds.height - kh) * 0.5;
            frame.fill_rectangle(Point::new(kx, ky), Size::new(kw, kh), kc);
        }
        vec![frame.into_geometry()]
    }
}

pub(crate) fn seek_strip<'a>(pos: f64, max_dur: f64, spec: SeekStripSpec) -> Element<'a, Message> {
    Canvas::new(SeekStrip { pos, max_dur, spec })
        .width(Length::Fill)
        .height(Length::Fixed(spec.height))
        .into()
}

pub(super) struct VolumeMeterCanvas {
    pub volume: f64,
    pub muted: bool,
}

pub(super) struct VolumeMeterState {
    cache: canvas::Cache,
    last: Cell<(u32, bool, Option<crate::theme::Tokens>)>,
}

impl Default for VolumeMeterState {
    fn default() -> Self {
        Self {
            cache: canvas::Cache::new(),
            last: Cell::new((u32::MAX, false, None)),
        }
    }
}

impl<M> canvas::Program<M> for VolumeMeterCanvas {
    type State = VolumeMeterState;

    fn draw(
        &self,
        state: &VolumeMeterState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let lit = (self.volume * 15.0).round() as usize;
        // The tokens are part of the key so a theme switch redraws the cached bars.
        // Lonetrail draws 15 steps, Material a continuous bar.
        let shown = crate::theme::t().pick(lit as u32, (self.volume * 1000.0).round() as u32);
        let key = (shown, self.muted, Some(crate::theme::t()));
        if state.last.get() != key {
            state.cache.clear();
            state.last.set(key);
        }
        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let t = theme::t();
            if t.is_material() {
                // A Material slider: the track, its filled part and a thumb.
                let (h, r) = (4.0_f32, 6.0_f32);
                let y = (bounds.height - h) * 0.5;
                let usable = (bounds.width - 2.0 * r).max(1.0);
                let x = r + usable * self.volume.clamp(0.0, 1.0) as f32;
                let bar = |x0: f32, x1: f32| {
                    canvas::Path::rounded_rectangle(
                        Point::new(x0, y),
                        Size::new((x1 - x0).max(h), h),
                        (h * 0.5).into(),
                    )
                };
                let ink = if self.muted { t.line_strong } else { t.accent };
                frame.fill(&bar(0.0, bounds.width), t.active_container);
                frame.fill(&bar(0.0, x), ink);
                frame.fill(&canvas::Path::circle(Point::new(x, bounds.height * 0.5), r), ink);
                return;
            }
            let count = 15usize;
            let gap = 2.0_f32;
            let bar_w = ((bounds.width - gap * (count as f32 - 1.0)) / count as f32).max(1.0);
            let bar_h = 18.0_f32.min(bounds.height);
            let y = (bounds.height - bar_h) * 0.5;
            for i in 0..count {
                let on = i < lit && !self.muted;
                let col = if !on {
                    theme::t().line
                } else if i < 5 {
                    theme::t().positive
                } else if i < 10 {
                    theme::t().active
                } else {
                    theme::t().warm
                };
                frame.fill_rectangle(
                    Point::new(i as f32 * (bar_w + gap), y),
                    Size::new(bar_w, bar_h),
                    col,
                );
            }
        });
        vec![geom]
    }
}

pub(super) fn title_block<'a>(label: &str) -> Element<'a, Message> {
    if theme::t().is_material() {
        return text(theme::tracked(label))
            .size(26)
            .color(theme::t().text_strong)
            .into();
    }
    row![
        container(space::horizontal())
            .width(4)
            .height(26)
            .style(theme::fill_style(theme::t().warm)),
        text(theme::tracked(label))
            .size(22)
            .font(bold())
            .color(theme::t().text_strong),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

pub(crate) fn orbit_tooltip<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: String,
    accent: Color,
    pos: tooltip::Position,
) -> Element<'a, Message> {
    orbit_tooltip_verbatim(content, theme::hud(tip).into_owned(), accent, pos)
}

/// [`orbit_tooltip`] with text that must not be reworded: names, sample formats, mixer controls.
pub(crate) fn orbit_tooltip_verbatim<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: String,
    accent: Color,
    pos: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(
            text(tip)
                .size(theme::t().pick(11.0, 12.0))
                .color(theme::t().text)
                .wrapping(Wrapping::Word),
        )
        .max_width(360.0)
        .padding([8, 12])
        .style(move |_t| container::Style {
            background: Some(Background::Color(theme::t().raised)),
            border: theme::surface_border(theme::with_alpha(accent, 0.55), theme::t().radius.tag),
            shadow: iced::Shadow {
                color: theme::with_alpha(theme::t().shadow, 0.72),
                offset: iced::Vector::new(0.0, 6.0),
                blur_radius: 16.0,
            },
            ..Default::default()
        }),
        pos,
    )
    .gap(8)
    .delay(std::time::Duration::from_millis(160))
    .snap_within_viewport(true)
    .into()
}

pub(super) fn orbit_section<'a>(
    title: &str,
    dot_color: Color,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    if theme::t().is_material() {
        let head = text(theme::tracked(title))
            .size(14)
            .font(bold())
            .color(theme::t().accent);
        return container(
            column![head, body].spacing(14).width(Length::Fill),
        )
        .padding([16, 20])
        .width(Length::Fill)
        .style(|_t| container::Style {
            background: Some(Background::Color(theme::t().card)),
            border: theme::surface_border(Color::TRANSPARENT, theme::t().radius.panel),
            text_color: Some(theme::t().text),
            ..Default::default()
        })
        .into();
    }
    let head = container(
        row![
            container(space::horizontal())
                .width(8)
                .height(8)
                .style(theme::fill_style(dot_color)),
            text(theme::tracked(title))
                .size(11)
                .font(bold())
                .color(theme::t().text_strong),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([10, 16])
    .width(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().section_head)),
        border: Border {
            color: theme::t().line,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    });
    container(column![
        head,
        container(body).padding(16).width(Length::Fill)
    ])
    .width(Length::Fill)
    .style(|_t| container::Style {
        background: Some(Background::Color(theme::t().surface)),
        border: Border {
            color: theme::t().line,
            width: 1.0,
            radius: 0.0.into(),
        },
        text_color: Some(theme::t().text),
        ..Default::default()
    })
    .into()
}

pub(super) fn tag_chip<'a>(label: &'a str, color: Color) -> Element<'a, Message> {
    container(text(theme::hud(label)).size(theme::t().pick(8.0, 9.0)).font(bold()).color(color))
        .padding(Padding {
            top: 3.0,
            right: 5.0,
            bottom: 1.0,
            left: 5.0,
        })
        .style(move |_t| container::Style {
            background: Some(Background::Color(theme::with_alpha(color, 0.10))),
            border: theme::surface_border(color, theme::t().radius.tag),
            ..Default::default()
        })
        .into()
}
