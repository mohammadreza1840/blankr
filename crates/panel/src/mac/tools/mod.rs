//! The macOS side of the utilities on the "Other" tab.

pub mod cleaning;
mod keep_awake;

use blankr_core::tools::{Id, Tool};

/// One of every utility, none of them running.
pub fn all() -> Vec<Box<dyn Tool>> {
    Id::ALL
        .into_iter()
        .map(|id| -> Box<dyn Tool> {
            match id {
                Id::KeepAwake => Box::new(keep_awake::KeepAwake::default()),
                Id::Cleaning => Box::new(cleaning::Cleaning),
            }
        })
        .collect()
}
