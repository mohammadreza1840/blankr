//! The utilities on the panel's "Other" tab.
//!
//! Each one is described here once, so macOS and Windows show the same words and
//! controls, and implemented per platform behind [`Tool`]. To add a utility: give it an
//! [`Id`] and an entry in [`Id::info`], then implement `Tool` for it on each platform
//! (the compiler points at every place that needs it).

pub mod cleaning;

use std::collections::BTreeMap;

/// Every utility, in the order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Id {
    KeepAwake,
    Cleaning,
}

/// Choices the user made for utilities, by option key. Saved with the panel settings.
pub type Choices = BTreeMap<String, u32>;

/// A setting shown on a utility's card.
#[derive(Debug, Clone, Copy)]
pub enum Control {
    /// A tick box, stored as 0 or 1.
    Check { key: &'static str, title: &'static str, default: bool },
    /// One of a few values.
    Choice { key: &'static str, title: &'static str, choices: &'static [(u32, &'static str)], default: u32 },
}

impl Control {
    pub fn key(&self) -> &'static str {
        match self {
            Control::Check { key, .. } | Control::Choice { key, .. } => key,
        }
    }

    /// The saved value, or the default when unset or no longer offered.
    pub fn value(&self, saved: &Choices) -> u32 {
        let stored = saved.get(self.key()).copied();
        match self {
            Control::Check { default, .. } => stored.map_or(u32::from(*default), |v| u32::from(v != 0)),
            Control::Choice { choices, default, .. } => {
                stored.filter(|v| choices.iter().any(|(c, _)| c == v)).unwrap_or(*default)
            }
        }
    }
}

/// How a utility presents itself.
#[derive(Debug, Clone, Copy)]
pub struct Info {
    pub name: &'static str,
    pub summary: &'static str,
    pub controls: &'static [Control],
}

const KEEP_AWAKE: Info = Info {
    name: "Keep Awake",
    summary: "Stops the screen turning off, the screen saver starting and the computer sleeping on its own. \
              Choosing Sleep, closing the lid, shutting down and a critically low battery still work. \
              Switches off when Blankr. quits.",
    controls: &[],
};

const CLEANING: Info = Info {
    name: "Cleaning Mode",
    summary: if cfg!(windows) {
        "Switches off the keyboard so you can wipe it. To finish early, hold both Shift keys for 3 seconds."
    } else {
        "Switches off the keyboard so you can wipe it. To finish early, hold both \u{2318} keys for 3 seconds."
    },
    controls: &[
        Control::Check {
            key: cleaning::LOCK_POINTER,
            title: if cfg!(windows) {
                "Also lock the mouse, touchpad and touch screen"
            } else {
                "Also lock the trackpad and mouse"
            },
            default: false,
        },
        Control::Choice {
            key: cleaning::SECONDS,
            title: "Finishes after",
            choices: &[(30, "30 seconds"), (60, "1 minute"), (120, "2 minutes"), (300, "5 minutes")],
            default: 60,
        },
    ],
};

impl Id {
    pub const ALL: [Id; 2] = [Id::KeepAwake, Id::Cleaning];

    pub fn info(self) -> &'static Info {
        match self {
            Id::KeepAwake => &KEEP_AWAKE,
            Id::Cleaning => &CLEANING,
        }
    }
}

/// Something the user may need to do, shown under a utility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// Offers to open the system settings page where this is allowed.
    pub fix: Option<Fix>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    /// macOS: Privacy & Security, Accessibility.
    Accessibility,
}

impl Fix {
    pub fn title(self) -> &'static str {
        match self {
            Fix::Accessibility => "Open Accessibility Settings",
        }
    }
}

impl Note {
    pub fn new(text: impl Into<String>) -> Note {
        Note { text: text.into(), fix: None }
    }
}

/// A utility as one platform implements it. Nothing may run while it is off.
pub trait Tool {
    fn id(&self) -> Id;
    fn is_on(&self) -> bool;
    /// Switches it on; the error says why it could not be.
    fn start(&self, choices: &Choices) -> Result<(), Note>;
    /// Switches it off and releases everything it holds. Safe to call when already off.
    fn stop(&self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_fall_back_to_their_defaults() {
        let mut saved = Choices::new();
        let [lock, seconds] = Id::Cleaning.info().controls else { panic!("two controls") };
        assert_eq!((lock.value(&saved), seconds.value(&saved)), (0, 60));
        saved.insert(lock.key().into(), 7);
        saved.insert(seconds.key().into(), 120);
        assert_eq!((lock.value(&saved), seconds.value(&saved)), (1, 120));
        saved.insert(seconds.key().into(), 999_999);
        assert_eq!(seconds.value(&saved), 60);
    }

    #[test]
    fn every_utility_is_listed_once() {
        for (i, id) in Id::ALL.iter().enumerate() {
            assert_eq!(Id::ALL.iter().position(|other| other == id), Some(i));
            assert!(!id.info().summary.is_empty());
        }
    }
}
