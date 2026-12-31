// SPDX-License-Identifier: Apache-2.0
//! How far along a value in `hardware status` is, for the bar beside it. Only what the value itself says: a value that names no most has no
//! bar. It names nothing outside `core`, so its tests run on the host (`scripts/host_test_check.py`).

/// A size in MiB, from `30 MiB` or `447 GiB`, or a plain number.
fn amount(text: &str) -> Option<(u64, bool)> {
    let mut words = text.split(' ');
    let n: u64 = words.next()?.parse().ok()?;
    let (n, sized) = match words.next() { None => (n, false), Some("MiB") => (n, true), Some("GiB") => (n.checked_mul(1024)?, true), Some(_) => return None };
    words.next().is_none().then_some((n, sized))
}

/// `(how much, of how much)`: from `100%, full`, `30 MiB of 7953 MiB`, `15 of 15`, `speaker, volume 80`. Muted has no bar: the word says it.
pub fn level(value: &str) -> Option<(u64, u64)> {
    let (part, whole) = if let Some((n, rest)) = value.split_once('%') {
        if !rest.is_empty() && !rest.starts_with(',') { return None; }
        (n.parse().ok()?, 100)
    } else if let Some((_, v)) = value.split_once(", volume ") {
        (v.parse().ok()?, 100)
    } else {
        let (a, b) = value.split_once(" of ")?;
        let ((a, a_sized), (b, b_sized)) = (amount(a)?, amount(b)?);
        if a_sized != b_sized { return None; }
        (a, b)
    };
    (whole > 0 && part <= whole).then_some((part, whole))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_a_most_has_a_level() {
        for (value, want) in [("100%, full", (100, 100)), ("7%", (7, 100)), ("30 MiB of 7953 MiB", (30, 7953)), ("208 MiB of 447 GiB", (208, 447 * 1024)),
                              ("0 of 15", (0, 15)), ("15 of 15", (15, 15)), ("speaker, volume 80", (80, 100))] {
            assert_eq!(level(value), Some(want), "{value}");
        }
    }

    #[test]
    fn what_has_none_has_no_bar() {
        for value in ["N/A", "", "12.46 V", "connected", "open", "3779 rpm", "56 C", "51.9 C", "up via the cable", "3 h 29 min", "speaker, volume 80, muted", "off",
                      "16 of 15", "3 of 0", "3 of 5 GiB", "447 GiB, not formatted", "-1 of 5", "101%", "%", "1 of 2 of 3", "18446744073709551615 GiB of 1 GiB"] {
            assert_eq!(level(value), None, "{value}");
        }
    }
}
