//! Reading and saving how the windows should look.

use blankr_core::theme::{Appearance, Look, glass};

use crate::keys;
#[cfg(target_os = "macos")]
use crate::mac::Prefs;
#[cfg(windows)]
use crate::win::Prefs;

pub fn saved_look(prefs: &Prefs) -> Look {
    Look {
        appearance: prefs.string(keys::APPEARANCE).map(|k| Appearance::from_key(&k)).unwrap_or_default(),
        transparency: prefs
            .number(keys::GLASS_TRANSPARENCY)
            .map_or(glass::DEFAULT, |n| n.clamp(0.0, f64::from(glass::MAXIMUM)) as u8),
    }
}

pub fn save_look(prefs: &Prefs, look: Look) {
    prefs.set_string(keys::APPEARANCE, look.appearance.key());
    prefs.set_number(keys::GLASS_TRANSPARENCY, f64::from(look.transparency.min(glass::MAXIMUM)));
}
