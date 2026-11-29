//! One palette for both platforms, in light and dark, the choice between the two, and
//! how dense the tint over the glass is.

use crate::highlight::Role;

/// An sRGB color with alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

pub const fn rgb(hex: u32) -> Rgba {
    Rgba { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: 1.0 }
}

pub const fn alpha(hex: u32, a: f32) -> Rgba {
    let c = rgb(hex);
    Rgba { r: c.r, g: c.g, b: c.b, a }
}

/// One translucent color laid over another. Over a solid color the result is solid,
/// which is what controls without transparency need; over glass it stays see-through.
pub fn blend(over: Rgba, under: Rgba) -> Rgba {
    let shows = under.a * (1.0 - over.a);
    let a = over.a + shows;
    if a <= 0.0 {
        return Rgba { a: 0.0, ..under };
    }
    let mix = |o: u8, u: u8| ((f32::from(o) * over.a + f32::from(u) * shows) / a).round() as u8;
    Rgba { r: mix(over.r, under.r), g: mix(over.g, under.g), b: mix(over.b, under.b), a }
}

#[derive(Debug, Clone, Copy)]
pub struct Pair {
    pub light: Rgba,
    pub dark: Rgba,
}

impl Pair {
    pub fn get(&self, dark: bool) -> Rgba {
        if dark { self.dark } else { self.light }
    }
}

const fn pair(light: Rgba, dark: Rgba) -> Pair {
    Pair { light, dark }
}

/// Everything stands on pure white or pure black; glass is tinted with the same.
pub const BASE: Pair = pair(rgb(0xFFFFFF), rgb(0x000000));
/// The frame around the writing area: title bar, tabs, side panel, status bar.
pub const CHROME: Pair = BASE;
// Surfaces are told apart by hairlines and faint washes, which also work over glass.
pub const SEPARATOR: Pair = pair(alpha(0x000000, 0.10), alpha(0xFFFFFF, 0.14));
pub const SELECTED_TAB: Pair = pair(alpha(0x000000, 0.055), alpha(0xFFFFFF, 0.12));
pub const IDLE_TAB: Pair = pair(alpha(0x000000, 0.025), alpha(0xFFFFFF, 0.05));

// Windows has no semantic system colors that match the Mac ones, so they are spelled out.
pub const EDITOR_BG: Pair = BASE;
pub const TEXT: Pair = pair(rgb(0x1D1D1F), rgb(0xE5E5E7));
pub const SECONDARY_TEXT: Pair = pair(rgb(0x6E6E73), rgb(0x9A9A9F));
pub const TERTIARY_TEXT: Pair = pair(rgb(0xA1A1A6), rgb(0x66666B));
pub const ACCENT: Pair = pair(rgb(0x007AFF), rgb(0x0A84FF));
pub const DANGER: Pair = pair(rgb(0xD70015), rgb(0xFF6961));
pub const GOOD: Pair = pair(rgb(0x248A3D), rgb(0x30D158));
pub const WARNING: Pair = pair(rgb(0xC93400), rgb(0xFF9F0A));

/// The GitHub-style code palette.
pub fn code_color(role: Role) -> Option<Pair> {
    let p = |l, d| Some(pair(rgb(l), rgb(d)));
    match role {
        Role::Keyword | Role::Operator => p(0xCF222E, 0xFF7B72),
        Role::String | Role::Link => p(0x0A3069, 0xA5D6FF),
        Role::Comment => p(0x6E7781, 0x8B949E),
        Role::Number | Role::Attribute | Role::Heading => p(0x0550AE, 0x79C0FF),
        Role::Function | Role::Meta => p(0x8250DF, 0xD2A8FF),
        Role::Type | Role::Builtin | Role::Variable => p(0x953800, 0xFFA657),
        Role::Tag | Role::Regexp | Role::Addition => p(0x116329, 0x7EE787),
        Role::Bracket => p(0x57606A, 0xA0A8B2),
        Role::Deletion => p(0x82071E, 0xFFA198),
        // Styled by font only.
        Role::Emphasis | Role::Strong => None,
    }
}

/// Default size of note text, in points.
pub const NOTE_FONT_SIZE: f64 = 11.0;
/// Size of code and Markdown source text, in points.
pub const CODE_FONT_SIZE: f64 = 12.0;

/// Whether the app follows the system's light or dark setting, or keeps to one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// In the order they are offered.
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn title(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    /// As saved in preferences.
    pub fn key(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }

    /// Anything unknown or unset follows the system.
    pub fn from_key(key: &str) -> Appearance {
        Appearance::ALL.into_iter().find(|a| a.key() == key).unwrap_or_default()
    }

    pub fn is_dark(self, system_is_dark: bool) -> bool {
        match self {
            Appearance::System => system_is_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// Everything the user chose about how the windows look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub appearance: Appearance,
    /// How see-through the windows are, from 0 (solid) to 100.
    pub transparency: u8,
}

impl Default for Look {
    fn default() -> Look {
        Look { appearance: Appearance::System, transparency: glass::DEFAULT }
    }
}

impl Look {
    /// As one program tells the other.
    pub fn message(self) -> String {
        format!("{}:{}", self.appearance.key(), self.transparency)
    }

    pub fn parse(message: &str) -> Option<Look> {
        let (appearance, transparency) = message.split_once(':')?;
        Some(Look {
            appearance: Appearance::from_key(appearance),
            transparency: transparency.parse::<u8>().ok()?.min(glass::MAXIMUM),
        })
    }
}

/// How dense the white or black tint over the glass is, for a transparency setting from
/// 0 (solid) to 100. The whole window carries the same tint.
pub mod glass {
    pub const MAXIMUM: u8 = 100;
    /// What a new installation starts with.
    pub const DEFAULT: u8 = 60;
    /// The thinnest the tint gets. Windows' text fields fade along with their
    /// background, so there it stays denser.
    pub const THINNEST: f64 = if cfg!(windows) { 0.55 } else { 0.25 };

    /// Opacity of the tint, from 1 (solid) down to [`THINNEST`].
    pub fn tint(transparency: u8) -> f64 {
        let level = f64::from(transparency.min(MAXIMUM)) / f64::from(MAXIMUM);
        1.0 - (1.0 - THINNEST) * level
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn zero_is_solid_and_more_lets_more_through() {
            assert_eq!(tint(0), 1.0);
            for step in 1..=MAXIMUM {
                assert!(tint(step) < tint(step - 1));
            }
            assert!((tint(MAXIMUM) - THINNEST).abs() < 1e-9);
            assert_eq!(tint(250), tint(MAXIMUM));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_choices_survive_saving_and_messages() {
        for appearance in Appearance::ALL {
            assert_eq!(Appearance::from_key(appearance.key()), appearance);
            let look = Look { appearance, transparency: 35 };
            assert_eq!(Look::parse(&look.message()), Some(look));
        }
        assert_eq!(Appearance::from_key("sepia"), Appearance::System);
        assert_eq!(Look::parse("dark:250").map(|l| l.transparency), Some(100));
        assert_eq!(Look::parse("35"), None);
        assert!(
            Appearance::System.is_dark(true) && !Appearance::Light.is_dark(true) && Appearance::Dark.is_dark(false)
        );
    }

    #[test]
    fn blends_over_solid_and_see_through_colors() {
        let solid = blend(alpha(0x000000, 0.5), rgb(0xFFFFFF));
        assert_eq!(solid, rgb(0x808080));
        let glass = blend(alpha(0xFFFFFF, 0.5), alpha(0x000000, 0.5));
        assert_eq!((glass.r, glass.a), (170, 0.75));
        assert_eq!(blend(alpha(0xFFFFFF, 0.0), alpha(0x000000, 0.0)).a, 0.0);
    }
}
