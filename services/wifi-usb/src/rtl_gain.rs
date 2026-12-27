// SPDX-License-Identifier: GPL-2.0-only
//! The RTL8188CUS's receiver gain, followed to the noise on its channel.
//!
//! The gain is how faint a signal the receiver starts on. Too eager on a busy channel, it starts on noise thousands of
//! times a second and misses the frames meant for it; the access point hears no acknowledgement and falls to its
//! slowest rates. Until 2026-12-27 this driver set the gain once, at its most eager, and a download that had run at
//! 1.5 MiB/s ran at 10 KiB/s for as long as the channel was busy (`docs/wifi-usb.md`).
//!
//! The counters and the bounds are the silicon's and Linux's (`rtlwifi`, `rtl92c_dm_false_alarm_counter_statistics`,
//! `DM_DIG_MIN` and `DM_DIG_MAX`). The steps are ours: Linux's move by one or two every two seconds, which is most of
//! a minute from one end of the noise measured here to the other. Kept apart from the registers, so
//! `scripts/host_test_check.py` runs the tests on every build.

/// The most eager gain, and the least.
pub const MIN: u8 = 0x1E;
pub const MAX: u8 = 0x3E;
/// A gain of `g` starts on signals above about `g - 110` dBm, the scale the chip reports strength on. It is kept this
/// far under the access point's own strength, so following the noise never makes the access point too faint to hear.
const UNDER_SIGNAL: i16 = 8;
/// How far to turn back when nothing at all was heard from the access point.
const BACK: u8 = 8;

/// The gain for the next stretch: `gain` is the one in force, `noise` the false starts a second under it, `heard` the
/// frames the access point was heard to send meanwhile, and `signal` its strength in dBm.
pub fn next(gain: u8, noise: u32, heard: u32, signal: i16) -> u8 {
    if heard == 0 {
        return gain.saturating_sub(BACK).max(MIN);
    }
    let top = (signal + 110 - UNDER_SIGNAL).clamp(MIN as i16, MAX as i16) as u8;
    let want = match noise {
        1001.. => gain.saturating_add(6),
        201..=1000 => gain.saturating_add(2),
        50..=200 => gain,
        _ => gain.saturating_sub(1),
    };
    want.clamp(MIN, top)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The noise counted on the VisionFive on 2026-12-27, by gain, per second.
    fn that_day(gain: u8) -> u32 {
        match gain { 0..=0x23 => 4_000, 0x24..=0x29 => 2_600, 0x2A..=0x2B => 250, _ => 0 }
    }

    #[test]
    fn a_busy_channel_is_followed_in_a_few_steps_and_the_gain_then_holds() {
        let mut g = MIN;
        for _ in 0..3 { g = next(g, that_day(g), 10, -50); }
        assert!(that_day(g) <= 250, "still {:#x}", g);
        for _ in 0..100 {
            g = next(g, that_day(g), 10, -50);
            assert!((0x2A..=0x2E).contains(&g), "wandered to {:#x}", g);
        }
    }

    #[test]
    fn a_quiet_channel_brings_the_gain_back() {
        let mut g = 0x34;
        for _ in 0..40 { g = next(g, 0, 10, -50); }
        assert_eq!(g, MIN);
    }

    #[test]
    fn a_faint_access_point_is_never_tuned_out() {
        assert_eq!(next(0x32, 9_999, 10, -50), 0x34);
        assert_eq!(next(MIN, 9_999, 10, -76), MIN);
        assert_eq!(next(MIN, 9_999, 10, -95), MIN);
        assert_eq!(next(MAX, 9_999, 10, 0), MAX);
    }

    #[test]
    fn silence_turns_it_back_whatever_the_noise() {
        assert_eq!(next(0x32, 9_999, 0, -50), 0x2A);
        assert_eq!(next(0x20, 0, 0, -50), MIN);
    }
}
