// sill -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! A reading that can change, ported from `util/level.c`.
//!
//! The volume and the backlight are polled, so a module sees the same number
//! over and over; only a move should raise the on-screen display, and the first
//! reading a module ever gets is not a move -- nobody pressed anything.
//!
//! The display itself is a surface of the shell's, not of the bar, so the
//! `audio` and `backlight` readings draw only their number and this detector has
//! no widget to raise.  It stays here because "did the number move?" is the
//! question any host that *does* own an OSD asks, and it is the one piece of
//! that decision that can be tested without a display.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Level {
    pub percent: i32,
    pub muted: bool,
    pub known: bool,
}

impl Level {
    /// Records the reading and returns `true` when it differs from a reading
    /// this level already had.  The first call only fills it in.
    #[must_use]
    pub fn update(&mut self, percent: i32, muted: bool) -> bool {
        let next = Self {
            percent,
            muted,
            known: true,
        };
        let changed = self.known && *self != next;

        *self = next;

        changed
    }
}
