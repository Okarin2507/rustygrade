use std::time::{Duration, Instant};

use iced::Color;

use super::Tokens;

const FADE_DURATION: Duration = Duration::from_millis(400);

/// Fades the whole token set when the playing cover, the theme or light/dark changes. Colors fade;
/// shapes and decoration switch at the start.
#[derive(Debug, Clone)]
pub struct ThemeAnimator {
    from: Tokens,
    to: Tokens,
    pub current: Tokens,
    started_at: Option<Instant>,
}

impl ThemeAnimator {
    pub fn new(tokens: Tokens) -> Self {
        Self {
            from: tokens,
            to: tokens,
            current: tokens,
            started_at: None,
        }
    }

    pub fn target(&self) -> &Tokens {
        &self.to
    }

    pub fn set_target(&mut self, target: Tokens, animate: bool) {
        if !animate || near(&self.current, &target) {
            *self = Self::new(target);
            return;
        }
        self.from = Tokens::lerp(&self.current, &target, 0.0);
        self.current = self.from;
        self.to = target;
        self.started_at = Some(Instant::now());
    }

    pub fn is_animating(&self) -> bool {
        self.started_at.is_some()
    }

    pub fn finish(&mut self) {
        *self = Self::new(self.to);
    }

    pub fn tick_at(&mut self, now: Instant) -> bool {
        let Some(start) = self.started_at else {
            return false;
        };
        let p = (now.saturating_duration_since(start).as_secs_f32() / FADE_DURATION.as_secs_f32())
            .clamp(0.0, 1.0);
        if p >= 1.0 {
            self.finish();
            return false;
        }
        let ease = 1.0 - (1.0 - p).powi(3);
        self.current = Tokens::lerp(&self.from, &self.to, ease);
        true
    }
}

fn approx_eq_color(a: Color, b: Color) -> bool {
    (a.r - b.r).abs() < 0.002 && (a.g - b.g).abs() < 0.002 && (a.b - b.b).abs() < 0.002
}

/// Same shapes, and colors too close to be worth a fade.
fn near(a: &Tokens, b: &Tokens) -> bool {
    a.decor == b.decor
        && a.dark == b.dark
        && approx_eq_color(a.accent, b.accent)
        && approx_eq_color(a.glow, b.glow)
        && approx_eq_color(a.background, b.background)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Decor;
    use rustygrade_core::CoverPalette;

    const TEAL: CoverPalette = CoverPalette {
        accent: [40, 200, 160],
        glow: [20, 120, 100],
        vivid: true,
    };

    #[test]
    fn snaps_without_animation_and_interpolates_with_animation() {
        let mut anim = ThemeAnimator::new(Tokens::LONETRAIL);
        let target = Tokens::lonetrail(TEAL);
        anim.set_target(target, false);
        assert!(!anim.is_animating());
        assert_eq!(anim.current, target);

        anim.set_target(Tokens::LONETRAIL, true);
        let t0 = Instant::now();
        assert!(anim.is_animating());
        assert!(anim.tick_at(t0 + Duration::from_millis(200)));
        assert_ne!(anim.current.accent, target.accent);
        assert_ne!(anim.current.accent, Tokens::LONETRAIL.accent);
        assert!(!anim.tick_at(t0 + Duration::from_millis(450)));
        assert_eq!(anim.current, Tokens::LONETRAIL);

        anim.set_target(target, true);
        anim.finish();
        assert!(!anim.is_animating());
        assert_eq!(anim.current, target);
    }

    #[test]
    fn a_theme_switch_fades_colors_but_snaps_shapes() {
        let mut anim = ThemeAnimator::new(Tokens::LONETRAIL);
        let light = Tokens::material(TEAL, false);
        anim.set_target(light, true);
        assert!(anim.is_animating());
        assert_eq!(anim.current.decor, Decor::Material);
        assert_eq!(anim.current.radius, light.radius);
        assert_eq!(anim.current.background, Tokens::LONETRAIL.background);
        assert_eq!(anim.target(), &light);
    }
}
