// SPDX-License-Identifier: GPL-2.0-only
//! Pure clock-deglitch logic - no hardware dependencies, so it is host-unit-testable. Declared in BOTH
//! `lib.rs` (the host test target) and `main.rs` (the bin), the same shared-pure-module pattern as
//! `elf_flags`. The arch-side RTC reader (`arch/x86_64/rtc.rs::now_epoch_monotonic`) supplies the live
//! reads + the high-water-mark store and defers the decision to `deglitch_epoch` here.

/// The pure deglitch decision behind `now_epoch_monotonic`. Given a freshly read epoch `raw` and the last
/// accepted value `last`, return the value to adopt:
///   - the first read (`last == 0`) is taken as-is;
///   - a read going BACKWARDS, or jumping FORWARD by more than a day, is rejected and `last` is held;
///   - anything else is a normal advance and is accepted.
///
/// The >1-day bound is the "4987d" guard: a per-frame uptime delta never legitimately jumps a day, so a
/// CMOS misread landing on an in-range future year (which `rtc::read_datetime`'s year window passes) is
/// dropped here rather than inflating per-service uptime to thousands of days. Pinned by the tests below.
pub fn deglitch_epoch(raw: i64, last: i64) -> i64 {
    if last == 0 { return raw; }
    if raw < last || raw > last + 86_400 { return last; }
    raw
}

/// Whether the second last read from the clock chip may be given again, without asking the chip: under one quantum
/// has passed by the cycle counter AND by the scheduler's ticks. Both, because each has stood still on some machine
/// (a cycle counter in a deep sleep, the ticks while core 0 slept), and a second believed too long would stretch
/// every deadline measured in seconds. A counter that ran BACKWARDS (`wrapping_sub` makes it huge) is not fresh.
pub fn second_is_fresh(cycles_since: u64, ticks_since: u64, cycles_per_quantum: u64) -> bool {
    ticks_since == 0 && cycles_since < cycles_per_quantum
}

/// Whether the core that is looking was itself away for too long to judge another: half the deadline or more since
/// its own last tick. A PC that holds a whole emulated machine still, or firmware that takes every core, stops all of
/// them at once; the first one back then finds the others silent and would call them stuck (`backlog/fixed/287`).
pub fn was_away(now: u64, own_last: u64, deadline: u64) -> bool {
    own_last != 0 && now.saturating_sub(own_last) > deadline / 2
}

/// How long another core has been silent: since its last tick, or since the whole machine was last found to have been
/// away, whichever is later. So a core that stays silent after that is still caught, one deadline later. `0` while it
/// has not ticked yet.
pub fn silent_for(now: u64, its_last: u64, away_until: u64) -> u64 {
    if its_last == 0 { return 0; }
    now.saturating_sub(its_last.max(away_until))
}

/// Seconds since the Unix epoch for a `read_datetime`/`boot_datetime`-packed value (leap-year correct,
/// Howard Hinnant's days_from_civil - matches the SDK's `Datetime::epoch_secs`). Pure bit-unpack + civil
/// date math, so it lives here (host-testable) and is re-exported by `arch/x86_64/rtc.rs`. Packed layout
/// (LSB first): sec[6] min[6] hour[5] day[5] month[4] year[12]. Pinned below against an independent naive
/// reference over a multi-century sweep, so a future "simplification" can't silently break dates + uptime.
pub fn epoch_secs(packed: u64) -> i64 {
    let sec   = (packed & 0x3F) as i64;
    let min   = ((packed >> 6) & 0x3F) as i64;
    let hour  = ((packed >> 12) & 0x1F) as i64;
    let day   = ((packed >> 17) & 0x1F) as i64;
    let month = ((packed >> 22) & 0x0F) as i64;
    let mut y = ((packed >> 26) & 0xFFF) as i64;
    y -= (month <= 2) as i64;
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86_400 + hour * 3_600 + min * 60 + sec
}

/// A plausible-epoch window shared by every clock consumer: 2020-01-01 .. 2100-01-01. Pure constants, so
/// they live beside the pure date math; the stateful clock lives in the kernel-only `wallclock` module.
pub const CLOCK_MIN_PLAUSIBLE: i64 = 1_577_836_800;
pub const CLOCK_MAX_PLAUSIBLE: i64 = 4_102_444_800;

#[cfg(test)]
mod tests {
    use super::{deglitch_epoch, second_is_fresh, silent_for, was_away};

    /// The figures of the run that found it: core 1 had not run for 5.40 s, core 0 not for 5.51 s, 3 s allowed.
    #[test]
    fn a_machine_held_still_is_not_a_stuck_core() {
        let (core0, core1) = (32_087_287_693u64, 32_389_697_162u64);
        let (now, deadline) = (46_376_081_174u64, 7_773_690_600u64);
        assert!(now - core0 > deadline);
        assert!(was_away(now, core1, deadline));
        assert_eq!(silent_for(now, core0, now), 0);
        // Core 0 never comes back: caught one deadline after.
        let tick = deadline / 300;
        let mut at = now;
        while silent_for(at, core0, now) <= deadline { at += tick; }
        assert!(at - now <= deadline + tick);
    }

    /// With the looking core ticking as it should, a silent one is judged exactly as before.
    #[test]
    fn a_stuck_core_is_still_caught() {
        let deadline = 3_000u64;
        assert!(!was_away(10_000, 9_990, deadline));
        assert!(!was_away(10_000, 0, deadline));
        assert_eq!(silent_for(10_000, 6_000, 0), 4_000);
        assert_eq!(silent_for(10_000, 0, 0), 0);
        assert_eq!(silent_for(10_000, 10_005, 0), 0);
    }
    const DAY: i64 = 86_400;
    const T: i64 = 1_800_000_000; // a plausible ~2027 epoch (seconds)

    #[test]
    fn a_second_is_given_again_only_within_one_quantum_by_both_clocks() {
        assert!(second_is_fresh(0, 0, 100));
        assert!(second_is_fresh(99, 0, 100));
        assert!(!second_is_fresh(100, 0, 100));
        assert!(!second_is_fresh(0, 1, 100), "the ticks moved: the cycle counter may have stood still");
        assert!(!second_is_fresh(5u64.wrapping_sub(6), 0, 100), "another core's counter is behind");
        assert!(!second_is_fresh(0, 0, 0), "a machine whose quantum is not known always asks the chip");
    }

    #[test]
    fn first_read_is_taken_as_is() {
        assert_eq!(deglitch_epoch(T, 0), T);
    }

    #[test]
    fn normal_advance_is_accepted() {
        assert_eq!(deglitch_epoch(T + 5, T), T + 5);
    }

    #[test]
    fn backwards_step_is_held() {
        // A clock that appears to go backwards is a glitch; hold the last good value, never regress.
        assert_eq!(deglitch_epoch(T - 10, T), T);
    }

    #[test]
    fn forward_up_to_a_day_is_accepted() {
        assert_eq!(deglitch_epoch(T + DAY - 1, T), T + DAY - 1);
        assert_eq!(deglitch_epoch(T + DAY, T), T + DAY); // boundary: exactly a day is still allowed
    }

    #[test]
    fn the_4987d_glitch_is_held() {
        // A CMOS misread landing ~13 years ahead - an in-range year, so rtc's year-guard passes it. This
        // is the exact "4987d" bug; the >1-day bound must drop it.
        assert_eq!(deglitch_epoch(T + 13 * 365 * DAY, T), T);
        // and a day-plus-one is already rejected: the boundary is tight, not loose.
        assert_eq!(deglitch_epoch(T + DAY + 1, T), T);
    }
}

#[cfg(test)]
mod epoch_tests {
    use super::epoch_secs;

    // Pack fields into the RTC's `read_datetime` layout (LSB first): sec[6] min[6] hour[5] day[5] month[4] year[12].
    fn pack(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> u64 {
        (s as u64 & 0x3F)
            | ((mi as u64 & 0x3F) << 6)
            | ((h  as u64 & 0x1F) << 12)
            | ((d  as u64 & 0x1F) << 17)
            | ((mo as u64 & 0x0F) << 22)
            | ((y  as u64 & 0xFFF) << 26)
    }

    /// The inverse of `epoch_secs`: Unix epoch seconds -> a `read_datetime`-packed value (same LSB-first
    /// layout: sec[6] min[6] hour[5] day[5] month[4] year[12]). Howard Hinnant's civil_from_days, so it is
    /// leap-year correct and round-trips `epoch_secs` exactly. It served the RTC-less ARM ports' network-set
    /// wall clock, which went with its setter (backlog/fixed/59); it lives here now, as a second closed form
    /// for the sweeps to check `epoch_secs` against (Audit 26: it had no caller outside these tests).
    fn packed_from_epoch(epoch: i64) -> u64 {
        let days = epoch.div_euclid(86_400);
        let rem = epoch.rem_euclid(86_400);
        let hour = rem / 3_600;
        let min = (rem % 3_600) / 60;
        let sec = rem % 60;
        // civil_from_days (days since 1970-01-01 -> y/m/d).
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;                                   // [0, 146096]
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);            // [0, 365]
        let mp = (5 * doy + 2) / 153;                                  // [0, 11]
        let d = doy - (153 * mp + 2) / 5 + 1;                          // [1, 31]
        let m = if mp < 10 { mp + 3 } else { mp - 9 };                 // [1, 12]
        let year = y + (m <= 2) as i64;
        (sec as u64 & 0x3F)
            | ((min as u64 & 0x3F) << 6)
            | ((hour as u64 & 0x1F) << 12)
            | ((d as u64 & 0x1F) << 17)
            | ((m as u64 & 0x0F) << 22)
            | ((year as u64 & 0xFFF) << 26)
    }

    fn is_leap(y: i64) -> bool { (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 }
    fn days_in_month(y: i64, m: i64) -> i64 {
        match m {
            1 => 31, 2 => if is_leap(y) { 29 } else { 28 }, 3 => 31, 4 => 30, 5 => 31, 6 => 30,
            7 => 31, 8 => 31, 9 => 30, 10 => 31, 11 => 30, 12 => 31, _ => 0,
        }
    }

    /// A deliberately naive, obviously-correct reference: count days from 1970 by iterating years + months.
    /// Slow, but it cannot share a bug with Hinnant's closed form - which is exactly what makes the cross-check valid.
    fn reference_epoch(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
        let mut days: i64 = 0;
        for yy in 1970..y { days += if is_leap(yy) { 366 } else { 365 }; }
        for mm in 1..mo  { days += days_in_month(y, mm); }
        days += d - 1;
        days * 86_400 + h * 3_600 + mi * 60 + s
    }

    #[test]
    fn reference_matches_known_unix_anchors() {
        // Validate the REFERENCE itself against well-known Unix epochs first, so the cross-check below is trustworthy.
        assert_eq!(reference_epoch(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(reference_epoch(2000, 1, 1, 0, 0, 0), 946_684_800);
        assert_eq!(reference_epoch(2038, 1, 19, 3, 14, 8), 2_147_483_648); // Y2038 boundary (2^31)
        assert_eq!(reference_epoch(2000, 2, 29, 0, 0, 0), 951_782_400);    // leap day
    }

    #[test]
    fn epoch_secs_matches_known_unix_anchors() {
        assert_eq!(epoch_secs(pack(1970, 1, 1, 0, 0, 0)), 0);
        assert_eq!(epoch_secs(pack(2000, 1, 1, 0, 0, 0)), 946_684_800);
        assert_eq!(epoch_secs(pack(2038, 1, 19, 3, 14, 8)), 2_147_483_648);
    }

    #[test]
    fn epoch_secs_matches_reference_over_a_multi_century_sweep() {
        // Cross-check Hinnant (epoch_secs) vs the naive reference for every month of 1971..=2100 - covering
        // ordinary leap years (div-4), the century NON-leap (2100), and the leap-400 (2000). Last-day-of-month
        // catches the Feb 28/29 boundary.
        for y in 1971..=2100i64 {
            for mo in 1..=12i64 {
                let last = days_in_month(y, mo);
                for &d in &[1i64, 15, 28, last] {
                    for &(h, mi, s) in &[(0i64, 0i64, 0i64), (23, 59, 59), (12, 30, 15)] {
                        assert_eq!(
                            epoch_secs(pack(y, mo, d, h, mi, s)),
                            reference_epoch(y, mo, d, h, mi, s),
                            "epoch_secs mismatch at {}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, h, mi, s);
                    }
                }
            }
        }
    }

    #[test]
    fn packed_from_epoch_round_trips_epoch_secs_over_the_sweep() {
        // The inverse must round-trip the forward map for every date the wall clock can show. Cover the
        // same multi-century sweep so a leap/century/month bug in civil_from_days cannot hide.
        for y in 1971..=2100i64 {
            for mo in 1..=12i64 {
                let last = days_in_month(y, mo);
                for &d in &[1i64, 15, 28, last] {
                    for &(h, mi, s) in &[(0i64, 0i64, 0i64), (23, 59, 59), (12, 30, 15)] {
                        let e = epoch_secs(pack(y, mo, d, h, mi, s));
                        assert_eq!(epoch_secs(packed_from_epoch(e)), e,
                            "round-trip mismatch at {}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, h, mi, s);
                    }
                }
            }
        }
    }

    /// The PACKED value itself, not only the round trip. A January packed as month 13 of the year
    /// before reads back as the same instant, so a round trip cannot see it; the fields can.
    #[test]
    fn packed_from_epoch_gives_the_exact_fields() {
        assert_eq!(packed_from_epoch(0), pack(1970, 1, 1, 0, 0, 0));
        assert_eq!(packed_from_epoch(946_684_800), pack(2000, 1, 1, 0, 0, 0));
        assert_eq!(packed_from_epoch(951_782_400), pack(2000, 2, 29, 0, 0, 0));
        assert_eq!(packed_from_epoch(2_147_483_648), pack(2038, 1, 19, 3, 14, 8));
        assert_eq!(packed_from_epoch(1_798_761_599), pack(2026, 12, 31, 23, 59, 59));
        assert_eq!(packed_from_epoch(1_798_761_600), pack(2027, 1, 1, 0, 0, 0));
        // 2100 is a century that is NOT a leap year: the day before March 1 is Feb 28. The century
        // correction in civil_from_days decides it, and a round trip does not see that correction go
        // wrong (the year and the day of the year err together and cancel).
        assert_eq!(packed_from_epoch(4_107_456_000), pack(2100, 2, 28, 0, 0, 0));
        assert_eq!(packed_from_epoch(4_107_542_400), pack(2100, 3, 1, 0, 0, 0));
    }

    /// Year 0 of the proleptic Gregorian calendar, the one place the negative-era branches of both
    /// directions run (0000-01-01 is 62,167,219,200 s before the Unix epoch).
    #[test]
    fn year_zero_takes_the_negative_era_branches() {
        const Y0: i64 = -62_167_219_200;
        assert_eq!(epoch_secs(pack(0, 1, 1, 0, 0, 0)), Y0);
        assert_eq!(packed_from_epoch(Y0), pack(0, 1, 1, 0, 0, 0));
        assert_eq!(epoch_secs(pack(0, 3, 1, 0, 0, 0)), Y0 + 60 * 86_400); // year 0 is a leap year
    }

    #[test]
    fn leap_rules_are_exact_at_the_feb_boundary() {
        // Feb->Mar is exactly one day across every leap rule.
        let span = |y, last_feb| epoch_secs(pack(y, 3, 1, 0, 0, 0)) - epoch_secs(pack(y, 2, last_feb, 0, 0, 0));
        assert_eq!(span(2024, 29), 86_400); // div-4 leap: Feb 29 exists
        assert_eq!(span(2000, 29), 86_400); // leap-400: Feb 29 exists
        assert_eq!(span(2100, 28), 86_400); // century non-leap: Feb has 28
        assert_eq!(span(2400, 29), 86_400); // leap-400: Feb 29 exists
    }
}
