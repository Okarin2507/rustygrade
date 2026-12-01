use std::time::{Duration, Instant};

use iced::widget::{button, container};
use iced::{Background, Border, Color, Shadow, Theme, Vector, theme};
use rustygrade_core::CoverPalette;

mod tokens;
pub use tokens::{Tokens, install, t};

const FADE_DURATION: Duration = Duration::from_millis(400);

pub fn color_from_rgb8(rgb: [u8; 3]) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}

#[derive(Debug, Clone)]
pub struct AccentAnimator {
    from_accent: Color,
    to_accent: Color,
    pub current_accent: Color,
    from_glow: Color,
    to_glow: Color,
    pub current_glow: Color,
    started_at: Option<Instant>,
}

impl Default for AccentAnimator {
    fn default() -> Self {
        let def = CoverPalette::ORBIT_DEFAULT;
        let accent = color_from_rgb8(def.accent);
        let glow = color_from_rgb8(def.glow);
        Self {
            from_accent: accent,
            to_accent: accent,
            current_accent: accent,
            from_glow: glow,
            to_glow: glow,
            current_glow: glow,
            started_at: None,
        }
    }
}

impl AccentAnimator {
    pub fn set_target(&mut self, palette: CoverPalette, animate: bool) {
        let target_accent = color_from_rgb8(palette.accent);
        let target_glow = color_from_rgb8(palette.glow);

        if !animate
            || (approx_eq_color(self.current_accent, target_accent)
                && approx_eq_color(self.current_glow, target_glow))
        {
            self.from_accent = target_accent;
            self.to_accent = target_accent;
            self.current_accent = target_accent;
            self.from_glow = target_glow;
            self.to_glow = target_glow;
            self.current_glow = target_glow;
            self.started_at = None;
            return;
        }

        self.from_accent = self.current_accent;
        self.to_accent = target_accent;
        self.from_glow = self.current_glow;
        self.to_glow = target_glow;
        self.started_at = Some(Instant::now());
    }

    pub fn is_animating(&self) -> bool {
        self.started_at.is_some()
    }

    pub fn finish(&mut self) {
        self.from_accent = self.to_accent;
        self.current_accent = self.to_accent;
        self.from_glow = self.to_glow;
        self.current_glow = self.to_glow;
        self.started_at = None;
    }

    pub fn tick(&mut self) -> bool {
        self.tick_at(Instant::now())
    }

    pub fn tick_at(&mut self, now: Instant) -> bool {
        let Some(start) = self.started_at else {
            return false;
        };
        let p = (now.saturating_duration_since(start).as_secs_f32() / FADE_DURATION.as_secs_f32())
            .clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - p).powi(3);
        self.current_accent = crate::motion::lerp_color(self.from_accent, self.to_accent, ease);
        self.current_glow = crate::motion::lerp_color(self.from_glow, self.to_glow, ease);
        if p >= 1.0 {
            self.current_accent = self.to_accent;
            self.current_glow = self.to_glow;
            self.started_at = None;
        }
        self.started_at.is_some()
    }
}

fn approx_eq_color(a: Color, b: Color) -> bool {
    (a.r - b.r).abs() < 0.002 && (a.g - b.g).abs() < 0.002 && (a.b - b.b).abs() < 0.002
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

/// The iced theme behind the default widget styles. Takes the tokens explicitly because it is built
/// in `update`, outside the `view` pass that installs them.
pub fn orbit_theme(accent: Color, tokens: &Tokens) -> Theme {
    Theme::custom(
        "Rustygrade Orbit",
        theme::Palette {
            background: tokens.background,
            text: tokens.text,
            primary: accent,
            success: tokens.positive,
            warning: tokens.active,
            danger: tokens.danger,
        },
    )
}

pub fn modal_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(t().raised)),
        border: Border {
            color: t().line,
            width: 1.0,
            radius: t().radius.none.into(),
        },
        text_color: Some(t().text),
        shadow: Shadow {
            color: with_alpha(t().shadow, 0.65),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        ..Default::default()
    }
}

pub fn ghost_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    // Like the chips, but with readable text: these are working buttons, not labels
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                with_alpha(t().active, 0.10)
            } else if hovered {
                with_alpha(t().state_layer, 0.06)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active {
                t().active
            } else if hovered {
                t().text
            } else {
                t().text_dim
            },
            border: Border {
                color: if active { t().active } else { t().line },
                width: 1.0,
                radius: t().radius.none.into(),
            },
            ..Default::default()
        }
    }
}

pub fn accent_button_style() -> impl Fn(&Theme, button::Status) -> button::Style {
    // The main action is an off-white block with dark text, like the original's play button
    move |_theme, status| {
        let bg = match status {
            button::Status::Hovered => t().text_strong,
            button::Status::Pressed => t().text_pressed,
            _ => t().text,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t().background,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t().radius.none.into(),
            },
            ..Default::default()
        }
    }
}

pub fn album_card_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if selected || hovered {
                t().raised
            } else {
                t().card
            })),
            text_color: t().text,
            border: Border {
                color: if selected || hovered { t().active } else { t().line_soft },
                width: 1.0,
                radius: t().radius.none.into(),
            },
            ..Default::default()
        }
    }
}

/// A flat nav row: dim until hovered, bright and underlined by the accent when it is the current page.
pub fn nav_item_style(
    active: bool,
    accent: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                with_alpha(accent, 0.10)
            } else if hovered {
                with_alpha(t().state_layer, 0.05)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active || hovered { t().text } else { t().text_dim },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t().radius.none.into(),
            },
            ..Default::default()
        }
    }
}

/// The small outlined mode chips (ALBUMS / ARTISTS, PLAYLISTS / ALBUMS): gold when on.
pub fn chip_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                with_alpha(t().active, 0.10)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active {
                t().active
            } else if hovered {
                t().text
            } else {
                t().text_mute
            },
            border: Border {
                color: if active { t().active } else { t().line_soft },
                width: 1.0,
                radius: t().radius.none.into(),
            },
            ..Default::default()
        }
    }
}

/// A button with no chrome (icons in the transport bar): the icon colour is set where it is drawn.
pub fn bare_button_style() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                with_alpha(t().state_layer, 0.06)
            } else {
                Color::TRANSPARENT
            })),
            text_color: t().text,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t().radius.xs.into(),
            },
            ..Default::default()
        }
    }
}

/// A slider that draws nothing: a plain hit area laid over a custom-drawn bar.
pub fn invisible_slider_style(
    _theme: &Theme,
    _status: iced::widget::slider::Status,
) -> iced::widget::slider::Style {
    use iced::widget::slider::{Handle, HandleShape, Rail, Style};
    Style {
        rail: Rail {
            backgrounds: (
                Background::Color(Color::TRANSPARENT),
                Background::Color(Color::TRANSPARENT),
            ),
            width: 1.0,
            border: Border::default(),
        },
        handle: Handle {
            shape: HandleShape::Rectangle {
                width: 1,
                border_radius: t().radius.none.into(),
            },
            background: Background::Color(Color::TRANSPARENT),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

/// A flat rectangle of one color (stripes, meter segments, dividers).
pub fn fill_style(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        ..Default::default()
    }
}

/// Dropdown field: a dark box with a thin outline that turns gold when open.
pub fn pick_style(
    _theme: &Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    use iced::widget::pick_list::Status;
    let open = matches!(status, Status::Opened { .. });
    let hovered = matches!(status, Status::Hovered | Status::Opened { .. });
    iced::widget::pick_list::Style {
        text_color: t().text,
        placeholder_color: t().text_mute,
        handle_color: if hovered { t().active } else { t().text_dim },
        background: Background::Color(t().background),
        border: Border {
            color: if open {
                t().active
            } else if hovered {
                t().text_mute
            } else {
                t().line
            },
            width: 1.0,
            radius: t().radius.none.into(),
        },
    }
}

pub fn pick_menu_style(_theme: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: Background::Color(t().surface),
        border: Border {
            color: t().line,
            width: 1.0,
            radius: t().radius.none.into(),
        },
        text_color: t().text_dim,
        selected_text_color: t().background,
        selected_background: Background::Color(t().active),
        shadow: Shadow {
            color: with_alpha(t().shadow, 0.6),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 20.0,
        },
    }
}

/// On/off switch: square, teal when on.
pub fn toggler_style(
    _theme: &Theme,
    status: iced::widget::toggler::Status,
) -> iced::widget::toggler::Style {
    use iced::widget::toggler::Status;
    let on = matches!(
        status,
        Status::Active { is_toggled: true }
            | Status::Hovered { is_toggled: true }
            | Status::Disabled { is_toggled: true }
    );
    iced::widget::toggler::Style {
        background: Background::Color(if on { with_alpha(t().positive, 0.25) } else { t().background }),
        background_border_width: 1.0,
        background_border_color: if on { t().positive } else { t().line },
        foreground: Background::Color(if on { t().positive } else { t().text_mute }),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: Some(t().radius.xs.into()),
        padding_ratio: 0.2,
    }
}

/// Text field: dark, thin outline, gold when focused.
pub fn input_style(
    _theme: &Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    use iced::widget::text_input::Status;
    iced::widget::text_input::Style {
        background: Background::Color(t().background),
        border: Border {
            color: match status {
                Status::Focused { .. } => t().active,
                Status::Hovered => t().text_mute,
                _ => t().line,
            },
            width: 1.0,
            radius: t().radius.none.into(),
        },
        icon: t().text_dim,
        placeholder: t().text_mute,
        value: t().text,
        selection: with_alpha(t().active, 0.3),
    }
}

/// Inserts U+200A hair spaces between characters for wide HUD labels where Iced lacks native tracking.
/// Apply only to short static UI headers, never user metadata.
pub fn tracked(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 4);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 {
            out.push('\u{200A}');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_inserts_hair_space_between_characters() {
        assert_eq!(tracked(""), "");
        assert_eq!(tracked("A"), "A");
        assert_eq!(tracked("AB"), "A\u{200A}B");
        assert_eq!(
            tracked("SYSTEM"),
            "S\u{200A}Y\u{200A}S\u{200A}T\u{200A}E\u{200A}M"
        );
    }

    #[test]
    fn accent_animator_snaps_without_animation_and_interpolates_with_animation() {
        let mut anim = AccentAnimator::default();
        let target = CoverPalette {
            accent: [40, 200, 160],
            glow: [20, 120, 100],
            vivid: true,
        };
        anim.set_target(target, false);
        assert!(!anim.is_animating());
        assert!(approx_eq_color(
            anim.current_accent,
            color_from_rgb8(target.accent)
        ));

        let t0 = Instant::now();
        anim.set_target(CoverPalette::ORBIT_DEFAULT, true);
        assert!(anim.is_animating());
        assert!(anim.tick_at(t0 + Duration::from_millis(200)));
        assert!(!anim.tick_at(t0 + Duration::from_millis(450)));

        anim.finish();
        assert!(!anim.is_animating());
        let def = CoverPalette::ORBIT_DEFAULT;
        assert!(approx_eq_color(
            anim.current_accent,
            color_from_rgb8(def.accent)
        ));
        assert!(approx_eq_color(
            anim.current_glow,
            color_from_rgb8(def.glow)
        ));
    }
}
