//! One palette for both platforms, in light and dark.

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

/// The solid frame around the writing area: title bar, tabs, side panel, status bar.
pub const CHROME: Pair = pair(rgb(0xF4F4F2), rgb(0x18181A));
pub const SEPARATOR: Pair = pair(rgb(0xE0E0DD), alpha(0xFFFFFF, 0.08));
pub const SELECTED_TAB: Pair = pair(rgb(0xFFFFFF), alpha(0xFFFFFF, 0.07));
pub const IDLE_TAB: Pair = pair(alpha(0x000000, 0.035), alpha(0xFFFFFF, 0.035));

// Windows has no semantic system colors that match the Mac ones, so they are spelled out.
pub const EDITOR_BG: Pair = pair(rgb(0xFFFFFF), rgb(0x1E1E1E));
pub const TEXT: Pair = pair(rgb(0x1D1D1F), rgb(0xE5E5E7));
pub const SECONDARY_TEXT: Pair = pair(rgb(0x6E6E73), rgb(0x9A9A9F));
pub const TERTIARY_TEXT: Pair = pair(rgb(0xA1A1A6), rgb(0x66666B));
pub const ACCENT: Pair = pair(rgb(0x007AFF), rgb(0x0A84FF));
pub const DANGER: Pair = pair(rgb(0xD70015), rgb(0xFF6961));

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
