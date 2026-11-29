//! The utilities on the "Other" tab, as Windows implements them.

pub mod cleaning;
pub mod keep_awake;

use blankr_core::tools::{Id, Tool};

/// One of every utility. Each holds nothing until it is switched on.
pub fn all() -> Vec<Box<dyn Tool>> {
    Id::ALL
        .into_iter()
        .map(|id| match id {
            Id::KeepAwake => Box::new(keep_awake::KeepAwake::default()) as Box<dyn Tool>,
            Id::Cleaning => Box::new(cleaning::Cleaning),
        })
        .collect()
}
