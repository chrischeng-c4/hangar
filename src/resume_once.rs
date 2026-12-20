//! One conversation is resumed in one tab (#125). A saved state can hold the
//! same Claude session id twice, as an older Hangar could save a wrong one;
//! two `claude --resume` of it would write one transcript from two places.

use crate::Hangar;

/// A tab: profile, workspace and tab.
pub(crate) type Place = (usize, usize, usize);

impl Hangar {
    /// The tabs that hold a conversation which another tab gets.
    pub(crate) fn also_holding(&self) -> Vec<Place> {
        Vec::new()
    }
}

#[cfg(test)]
#[path = "resume_once_tests.rs"]
mod tests;
