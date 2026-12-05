use iced::widget::{button, container};
use iced::{Background, Border, Color, Shadow, Theme, Vector, theme};
use rustygrade_core::{AppSettings, ColorSchemePref, CoverPalette, UiTheme};

mod animator;
mod font;
mod label;
mod tokens;
pub use animator::ThemeAnimator;
pub use font::{bold, canvas_font, sync_family};
pub use label::{caps, hud, tracked};
pub use tokens::{Decor, Tokens, install, t};

pub fn color_from_rgb8(rgb: [u8; 3]) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

/// `RETRO_THEME=lonetrail|material-dark|material-light`: the screenshot harness's theme.
pub fn env_override() -> Option<(UiTheme, bool)> {
    match std::env::var("RETRO_THEME").ok()?.as_str() {
        "lonetrail" => Some((UiTheme::Lonetrail, true)),
        "material-dark" => Some((UiTheme::Material, true)),
        "material-light" => Some((UiTheme::Material, false)),
        other => {
            tracing::warn!(theme = other, "unknown RETRO_THEME");
            None
        }
    }
}

/// The token set the settings, the desktop's preference and the playing cover call for.
pub fn resolve(
    settings: &AppSettings,
    forced: Option<(UiTheme, bool)>,
    system_dark: bool,
    palette: CoverPalette,
) -> Tokens {
    let (ui, dark) = forced.unwrap_or((
        settings.ui_theme,
        match settings.color_scheme {
            ColorSchemePref::System => system_dark,
            ColorSchemePref::Dark => true,
            ColorSchemePref::Light => false,
        },
    ));
    match ui {
        UiTheme::Lonetrail => Tokens::lonetrail(palette),
        UiTheme::Material => Tokens::material(palette, dark),
    }
}

/// The iced theme behind the default widget styles. Takes the tokens explicitly because it is built
/// in `update`, outside the `view` pass that installs them.
pub fn iced_theme(tokens: &Tokens) -> Theme {
    Theme::custom(
        tokens.pick("Rustygrade Orbit", "Rustygrade Material"),
        theme::Palette {
            background: tokens.background,
            text: tokens.text,
            primary: tokens.accent,
            success: tokens.positive,
            warning: tokens.active,
            danger: tokens.danger,
        },
    )
}

/// The outline of a surface (card, panel, menu): the theme's stroke, with `radius` corners.
pub fn surface_border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: t().stroke,
        radius: radius.into(),
    }
}

/// The outline of a control (button, chip, field): always 1 px.
pub fn control_border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

pub fn modal_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(t().raised)),
        border: surface_border(t().line, t().radius.dialog),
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
        let t = t();
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                t.active_container
            } else if hovered {
                with_alpha(t.state_layer, 0.06)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active {
                t.on_active_container
            } else if t.is_material() {
                t.accent
            } else if hovered {
                t.text
            } else {
                t.text_dim
            },
            border: control_border(
                if active { t.active_border } else { t.line },
                t.radius.control,
            ),
            ..Default::default()
        }
    }
}

pub fn accent_button_style() -> impl Fn(&Theme, button::Status) -> button::Style {
    // The main action: Lonetrail's off-white block with dark text, Material's filled button
    move |_theme, status| {
        let t = t();
        let bg = match status {
            button::Status::Hovered => t.primary_hover,
            button::Status::Pressed => t.primary_pressed,
            _ => t.primary,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.on_primary,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t.radius.control.into(),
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
                width: t().stroke,
                radius: t().radius.card.into(),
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
        let t = t();
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                t.pick(with_alpha(accent, 0.10), t.active_container)
            } else if hovered {
                with_alpha(t.state_layer, t.pick(0.05, 0.08))
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active {
                t.pick(t.text, t.on_active_container)
            } else if hovered {
                t.text
            } else {
                t.text_dim
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t.radius.row.into(),
            },
            ..Default::default()
        }
    }
}

/// The small outlined mode chips (ALBUMS / ARTISTS, PLAYLISTS / ALBUMS): gold when on.
pub fn chip_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let t = t();
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                t.active_container
            } else if hovered && t.is_material() {
                with_alpha(t.state_layer, 0.08)
            } else {
                Color::TRANSPARENT
            })),
            text_color: if active {
                t.on_active_container
            } else if hovered {
                t.text
            } else {
                t.text_mute
            },
            border: control_border(
                if active { t.active_border } else { t.line_soft },
                t.radius.control,
            ),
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
                radius: t().radius.icon.into(),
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

/// Scrollbars: iced's own in Lonetrail, a thin floating pill in Material.
pub fn scroll_style(
    theme: &Theme,
    status: iced::widget::scrollable::Status,
) -> iced::widget::scrollable::Style {
    use iced::widget::scrollable::{Status, default};
    let t = t();
    let mut style = default(theme, status);
    if !t.is_material() {
        return style;
    }
    let hot = matches!(
        status,
        Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        } | Status::Dragged { .. }
    );
    for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
        rail.background = None;
        rail.border = Border::default();
        rail.scroller.background =
            Background::Color(with_alpha(t.line_strong, if hot { 0.9 } else { 0.5 }));
        rail.scroller.border.radius = 999.0.into();
    }
    style
}

/// A flat rectangle of one color (stripes, meter segments, dividers).
pub fn fill_style(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        ..Default::default()
    }
}

/// Lonetrail's warm -> active -> positive accent bar as a smooth horizontal gradient.
pub fn tricolor_stripe_style(_theme: &Theme) -> container::Style {
    let t = t();
    container::Style {
        background: Some(Background::Gradient(
            iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, t.warm)
                .add_stop(0.5, t.active)
                .add_stop(1.0, t.positive)
                .into(),
        )),
        ..Default::default()
    }
}

/// Dropdown field: a thin outline that takes the active color when open.
pub fn pick_style(
    _theme: &Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    use iced::widget::pick_list::Status;
    let t = t();
    let open = matches!(status, Status::Opened { .. });
    let hovered = matches!(status, Status::Hovered | Status::Opened { .. });
    iced::widget::pick_list::Style {
        text_color: t.text,
        placeholder_color: t.text_mute,
        handle_color: if hovered { t.active } else { t.text_dim },
        background: Background::Color(t.field),
        border: control_border(
            if open {
                t.active
            } else if hovered {
                t.text_mute
            } else {
                t.pick(t.line, Color::TRANSPARENT)
            },
            t.radius.field,
        ),
    }
}

pub fn pick_menu_style(_theme: &Theme) -> iced::overlay::menu::Style {
    let t = t();
    iced::overlay::menu::Style {
        background: Background::Color(t.pick(t.surface, t.raised)),
        border: surface_border(t.line, t.radius.field),
        text_color: t.pick(t.text_dim, t.text),
        selected_text_color: t.on_menu_selected,
        selected_background: Background::Color(t.menu_selected),
        shadow: Shadow {
            color: with_alpha(t.shadow, t.pick(0.6, 0.3)),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 20.0,
        },
    }
}

/// On/off switch: square and teal in Lonetrail, a Material track and thumb otherwise.
pub fn toggler_style(
    _theme: &Theme,
    status: iced::widget::toggler::Status,
) -> iced::widget::toggler::Style {
    use iced::widget::toggler::Status;
    let t = t();
    let on = matches!(
        status,
        Status::Active { is_toggled: true }
            | Status::Hovered { is_toggled: true }
            | Status::Disabled { is_toggled: true }
    );
    iced::widget::toggler::Style {
        background: Background::Color(if on { t.switch_on } else { t.switch_off }),
        background_border_width: t.pick(1.0, 2.0),
        background_border_color: if on {
            t.switch_on_border
        } else {
            t.switch_off_border
        },
        foreground: Background::Color(if on {
            t.switch_on_handle
        } else {
            t.switch_off_handle
        }),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: Some(t.radius.icon.into()),
        padding_ratio: t.pick(0.2, 0.24),
    }
}

/// Text field: dark, thin outline, gold when focused.
pub fn input_style(
    _theme: &Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    use iced::widget::text_input::Status;
    iced::widget::text_input::Style {
        background: Background::Color(t().field),
        border: control_border(
            match status {
                Status::Focused { .. } => t().active,
                Status::Hovered => t().text_mute,
                _ => t().pick(t().line, Color::TRANSPARENT),
            },
            t().radius.field,
        ),
        icon: t().text_dim,
        placeholder: t().text_mute,
        value: t().text,
        selection: with_alpha(t().active, 0.3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_follows_settings_system_preference_and_override() {
        let pal = CoverPalette::ORBIT_DEFAULT;
        // Lonetrail is dark whatever the preference says.
        let mut s = AppSettings {
            color_scheme: ColorSchemePref::Light,
            ..AppSettings::default()
        };
        assert_eq!(resolve(&s, None, false, pal), Tokens::LONETRAIL);

        s.ui_theme = UiTheme::Material;
        assert!(!resolve(&s, None, true, pal).dark);
        s.color_scheme = ColorSchemePref::Dark;
        assert!(resolve(&s, None, false, pal).dark);
        s.color_scheme = ColorSchemePref::System;
        assert!(resolve(&s, None, true, pal).dark);
        assert!(!resolve(&s, None, false, pal).dark);

        let forced = Some((UiTheme::Lonetrail, true));
        assert_eq!(resolve(&s, forced, false, pal), Tokens::LONETRAIL);
    }
}
