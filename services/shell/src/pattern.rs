// SPDX-License-Identifier: Apache-2.0
//! What `generate` writes and `generate check` looks for (`utilities/72_generate.md`): the bytes, and the words of its line.
//!
//! It names nothing outside `core` and knows nothing of the shell, so it is tested on the host
//! (`scripts/host_test_check.py`) and can move into a package as it is (`backlog/225`).

const STEP: u64 = 0x9E37_79B9_7F4A_7C15;
/// What the pattern is made from: a seed that never changes, so its bytes never do.
const PATTERN: u64 = 0x474F_4453_5045_4544;

/// SplitMix64's last step: every bit of the answer depends on every bit of `x`.
const fn mix(x: u64) -> u64 {
    let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// What a file is full of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Fill {
    Pattern,
    Random(u64),
    Zero,
}

impl Fill {
    /// The eight bytes at `8 * place` in the file, the same on every processor.
    fn word(self, place: u64) -> [u8; 8] {
        let from = match self {
            Fill::Zero => return [0; 8],
            Fill::Pattern => PATTERN,
            Fill::Random(seed) => mix(seed.wrapping_add(STEP)),
        };
        mix(from.wrapping_add(place.wrapping_mul(STEP))).to_le_bytes()
    }

    /// Call `f` with each run of `len` bytes from `offset`: where it is among them, and what belongs there.
    fn runs(self, offset: u64, len: usize, mut f: impl FnMut(usize, &[u8]) -> bool) {
        let mut at = 0usize;
        while at < len {
            let place = offset + at as u64;
            let skip = (place % 8) as usize;
            let n = (8 - skip).min(len - at);
            if !f(at, &self.word(place / 8)[skip..skip + n]) { return; }
            at += n;
        }
    }

    /// Fill `out` with what belongs at `offset`.
    pub(crate) fn write(self, offset: u64, out: &mut [u8]) {
        self.runs(offset, out.len(), |at, w| { out[at..at + w.len()].copy_from_slice(w); true });
    }

    /// The first of `data` that is not what belongs at `offset`, counted from the start of `data`.
    pub(crate) fn first_wrong(self, offset: u64, data: &[u8]) -> Option<usize> {
        let mut wrong = None;
        self.runs(offset, data.len(), |at, w| {
            wrong = data[at..at + w.len()].iter().zip(w).position(|(a, b)| a != b).map(|i| at + i);
            wrong.is_none()
        });
        wrong
    }

    /// Is at least half of `data`, from the start of a file, what belongs there? A damaged file is still told from another kind.
    pub(crate) fn resembles(self, data: &[u8]) -> bool {
        let mut same = 0usize;
        self.runs(0, data.len(), |at, w| {
            same += data[at..at + w.len()].iter().zip(w).filter(|(a, b)| a == b).count();
            true
        });
        same * 2 >= data.len()
    }
}

/// A seed when none was given: short enough to type again. `clock` is any number that is seldom the same twice.
pub(crate) fn seed_from(clock: u64) -> u64 { mix(clock) >> 32 }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Wrong {
    /// Not as the usage line has it.
    Line,
    /// Not a size: it says so of this word.
    Size,
    /// More than a file can be.
    TooLarge,
    /// Not a seed.
    Seed,
}

/// A size: a number, of bytes unless a unit follows it at once.
pub(crate) fn size(word: &str) -> Result<u64, Wrong> {
    let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let unit: u64 = match &word[digits..] {
        "" | "B" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        "TiB" => 1 << 40,
        "KB" => 1_000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        "TB" => 1_000_000_000_000,
        _ => return Err(Wrong::Size),
    };
    if digits == 0 { return Err(Wrong::Size); }
    // Only digits, so all that can fail is that there are too many.
    word[..digits].parse::<u64>().ok().and_then(|n| n.checked_mul(unit)).ok_or(Wrong::TooLarge)
}

fn seed(word: Option<&str>) -> Result<u64, Wrong> {
    word.filter(|w| w.bytes().all(|b| b.is_ascii_digit())).and_then(|w| w.parse().ok()).ok_or(Wrong::Seed)
}

/// One line of `generate`, understood.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Line<'a> {
    /// `fill` is `None` for `random` with no seed: the caller picks one.
    Make { size: u64, fill: Option<Fill>, file: &'a str, overwrite: bool, check: bool },
    Check { file: &'a str, seed: Option<u64> },
}

/// The words after `generate`.
pub(crate) fn line<'a>(words: &[&'a str]) -> Result<Line<'a>, Wrong> {
    let mut w = words.iter().copied().peekable();
    let first = w.next().ok_or(Wrong::Line)?;
    if first == "check" {
        let file = w.next().ok_or(Wrong::Line)?;
        let seed = match w.next() {
            None => None,
            Some("seed") => Some(seed(w.next())?),
            Some(_) => return Err(Wrong::Line),
        };
        return if w.next().is_none() { Ok(Line::Check { file, seed }) } else { Err(Wrong::Line) };
    }
    let size = size(first)?;
    let mut fill = Some(Fill::Pattern);
    match w.peek() {
        Some(&"zero") => { w.next(); fill = Some(Fill::Zero); }
        Some(&"random") => {
            w.next();
            fill = None;
            if w.peek() == Some(&"seed") { w.next(); fill = Some(Fill::Random(seed(w.next())?)); }
        }
        _ => {}
    }
    if w.next() != Some("to") { return Err(Wrong::Line); }
    let file = w.next().ok_or(Wrong::Line)?;
    // Either or both, in any order, each once.
    let (mut overwrite, mut check) = (false, false);
    for word in w {
        let said = match word { "overwrite" => &mut overwrite, "check" => &mut check, _ => return Err(Wrong::Line) };
        if core::mem::replace(said, true) { return Err(Wrong::Line); }
    }
    Ok(Line::Make { size, fill, file, overwrite, check })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(fill: Fill, offset: u64, n: usize) -> Vec<u8> { let mut v = vec![0xAA; n]; fill.write(offset, &mut v); v }

    /// Worked out apart, by a program in another language: another processor, or a later version, must give these.
    #[test]
    fn the_bytes_never_change() {
        assert_eq!(bytes(Fill::Pattern, 0, 16), WRITTEN_DOWN[0]);
        assert_eq!(bytes(Fill::Random(42), 0, 16), WRITTEN_DOWN[1]);
        assert_eq!(bytes(Fill::Zero, 5, 4), [0; 4]);
    }
    const WRITTEN_DOWN: [[u8; 16]; 2] = [
        [70, 130, 165, 159, 209, 42, 130, 15, 241, 85, 172, 170, 15, 58, 24, 136],
        [227, 90, 111, 120, 80, 217, 158, 178, 4, 114, 16, 101, 186, 250, 225, 87],
    ];

    #[test]
    fn a_piece_from_the_middle_is_the_same_as_the_whole() {
        for fill in [Fill::Pattern, Fill::Random(7)] {
            let whole = bytes(fill, 0, 5000);
            for (at, n) in [(0, 1), (1, 7), (7, 2), (508, 508), (3556, 1444), (4999, 1), (13, 0)] {
                assert_eq!(bytes(fill, at as u64, n), whole[at..at + n], "{fill:?} at {at}");
            }
        }
    }

    #[test]
    fn no_two_blocks_are_alike() {
        let mut seen = std::collections::HashSet::new();
        for k in 0..20_000u64 { assert!(seen.insert(bytes(Fill::Pattern, k * 508, 508)), "block {k}"); }
        assert_ne!(bytes(Fill::Random(1), 0, 64), bytes(Fill::Random(2), 0, 64));
    }

    #[test]
    fn one_changed_byte_is_found_where_it_is() {
        for fill in [Fill::Pattern, Fill::Random(3), Fill::Zero] {
            let good = bytes(fill, 1016, 508);
            assert_eq!(fill.first_wrong(1016, &good), None);
            for at in [0, 1, 7, 8, 300, 507] {
                let mut bad = good.clone();
                bad[at] ^= 0x10;
                assert_eq!(fill.first_wrong(1016, &bad), Some(at));
            }
        }
        assert_eq!(Fill::Pattern.first_wrong(508, &bytes(Fill::Pattern, 0, 508)), Some(0));
    }

    #[test]
    fn a_kind_is_told_from_another_though_damaged() {
        let mut p = bytes(Fill::Pattern, 0, 3556);
        for b in &mut p[..508] { *b = 0; }
        assert!(Fill::Pattern.resembles(&p));
        assert!(!Fill::Zero.resembles(&p) && !Fill::Random(1).resembles(&p));
        assert!(Fill::Zero.resembles(&[]) && Fill::Pattern.resembles(&[]));
    }

    #[test]
    fn sizes() {
        for (w, n) in [("0", 0), ("1", 1), ("1024", 1024), ("7B", 7), ("1KiB", 1024), ("1KB", 1000), ("10MiB", 10 << 20), ("10MB", 10_000_000),
                       ("2GiB", 2 << 30), ("2GB", 2_000_000_000), ("1TiB", 1 << 40), ("1TB", 1_000_000_000_000),
                       ("18446744073709551615", u64::MAX)] {
            assert_eq!(size(w), Ok(n), "{w}");
        }
        for w in ["", "MiB", "10M", "10m", "10mib", "1.5MiB", "10X", "-1", "+1", "0x10", "1 0", "\u{662}"] { assert_eq!(size(w), Err(Wrong::Size), "{w}"); }
        for w in ["18446744073709551616", "16777216TiB", "99999999999999999999999KB"] { assert_eq!(size(w), Err(Wrong::TooLarge), "{w}"); }
    }

    #[test]
    fn lines() {
        fn of(s: &str) -> Result<Line<'_>, Wrong> { line(&s.split_whitespace().collect::<Vec<_>>()) }
        let make = |size, fill, overwrite| Ok(Line::Make { size, fill, file: "f", overwrite, check: false });
        assert_eq!(of("1024 to f"), make(1024, Some(Fill::Pattern), false));
        assert_eq!(of("1KiB zero to f overwrite"), make(1024, Some(Fill::Zero), true));
        let both = |overwrite, check| Ok(Line::Make { size: 5, fill: Some(Fill::Pattern), file: "f", overwrite, check });
        assert_eq!(of("5 to f check"), both(false, true));
        assert_eq!(of("5 to f overwrite check"), both(true, true));
        assert_eq!(of("5 to f check overwrite"), both(true, true));
        assert_eq!(of("5 random to f"), make(5, None, false));
        assert_eq!(of("5 random seed 42 to f"), make(5, Some(Fill::Random(42)), false));
        assert_eq!(of("check f"), Ok(Line::Check { file: "f", seed: None }));
        assert_eq!(of("check f seed 42"), Ok(Line::Check { file: "f", seed: Some(42) }));
        assert_eq!(of("5 to to"), Ok(Line::Make { size: 5, fill: Some(Fill::Pattern), file: "to", overwrite: false, check: false }));
        for s in ["", "5", "5 to", "5 f", "5 zero f", "5 seed 4 to f", "5 zero seed 4 to f", "5 to f now", "5 to f overwrite now", "5 to f check check", "5 to f overwrite check overwrite", "5 check to f", "check 5 to f", "check", "check f 42", "check f seed 4 now"] {
            assert_eq!(of(s), Err(Wrong::Line), "{s}");
        }
        for s in ["5 random seed to f", "5 random seed x to f", "5 random seed -1 to f", "check f seed", "check f seed +4", "check f seed 18446744073709551616"] {
            assert_eq!(of(s), Err(Wrong::Seed), "{s}");
        }
        assert_eq!(of("10M to f"), Err(Wrong::Size));
    }
}
