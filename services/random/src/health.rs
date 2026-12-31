// SPDX-License-Identifier: Apache-2.0
//! Is the timing of this machine's own work unpredictable enough to count? (`docs/random-numbers.md`)
//!
//! A sample is how many processor ticks one small walk through memory took. Nothing can prove a sample cannot be guessed, so this only
//! looks for the signs that it can: one value coming far too often, or the samples repeating themselves. It is judged on the low
//! byte alone, which can only make a source look worse than it is.

/// How many samples one judgement takes.
pub const SAMPLES: usize = 16_384;
/// One value may not be more than half of any stretch this long, so a source that is stuck for a while fails.
const STRETCH: usize = 512;
/// Repeats are looked for at every distance up to this.
const DISTANCES: usize = 32;

pub struct Health {
    whole: [u32; 256],
    stretch: [u16; 256],
    recent: [u8; DISTANCES],
    repeats: [u32; DISTANCES],
    n: usize,
    stuck: bool,
}

impl Health {
    pub const fn new() -> Self {
        Health { whole: [0; 256], stretch: [0; 256], recent: [0; DISTANCES], repeats: [0; DISTANCES], n: 0, stuck: false }
    }

    pub fn sample(&mut self, ticks: u64) {
        let b = ticks as u8;
        self.whole[b as usize] += 1;
        self.stretch[b as usize] += 1;
        if self.stretch[b as usize] as usize * 2 > STRETCH { self.stuck = true; }
        for d in 1..=DISTANCES.min(self.n) {
            if self.recent[(self.n - d) % DISTANCES] == b { self.repeats[d - 1] += 1; }
        }
        self.recent[self.n % DISTANCES] = b;
        self.n += 1;
        if self.n % STRETCH == 0 { self.stretch = [0; 256]; }
    }

    /// How hard the next sample is to guess, in hundredths of a bit, by always saying the commonest value or the one some fixed
    /// distance back. An upper bound on what a sample is worth, and never proof of it.
    pub fn hundredths(&self) -> u32 {
        let top = self.whole.iter().chain(&self.repeats).copied().max().unwrap_or(0);
        log2_hundredths(self.n as u64, top as u64)
    }

    /// Enough samples, never stuck, and at least a whole bit each by the measure above. What passes is then counted for a small part of that.
    pub fn good(&self) -> bool { self.n >= SAMPLES && !self.stuck && self.hundredths() >= 100 }
}

/// `log2(all / top)`, in hundredths and rounded down.
fn log2_hundredths(all: u64, top: u64) -> u32 {
    if top == 0 || top >= all { return 0; }
    // 2^20 is one. Halve until it is below two, then square seven times for seven binary places.
    let mut x = (all << 20) / top;
    let mut whole = 0;
    while x >= 2 << 20 { x >>= 1; whole += 1; }
    let mut part = 0;
    for _ in 0..7 {
        x = (x * x) >> 20;
        part <<= 1;
        if x >= 2 << 20 { x >>= 1; part |= 1; }
    }
    whole * 100 + part * 100 / 128
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judge(f: impl FnMut(usize) -> u64) -> Health {
        let mut h = Health::new();
        (0..SAMPLES).map(f).for_each(|s| h.sample(s));
        h
    }

    /// Values nobody could call regular, from a fixed start so that the test is the same every time.
    fn noise() -> impl FnMut() -> u64 {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        move || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; s >> 24 }
    }

    #[test]
    fn noise_passes() {
        let mut r = noise();
        let h = judge(|_| r() % 8);
        assert!(h.good() && (270..=300).contains(&h.hundredths()), "{}", h.hundredths());
    }

    #[test]
    fn a_clock_that_never_varies_fails() { assert!(!judge(|_| 100).good()); }

    #[test]
    fn a_pattern_fails_however_many_values_it_has() {
        for len in [2, 3, 7, 16, 31, 32] { assert!(!judge(|i| (i % len) as u64 * 5).good(), "{len}"); }
    }

    #[test]
    fn a_source_that_sticks_for_a_while_fails() {
        let mut r = noise();
        assert!(!judge(|i| if (5000..5600).contains(&i) { 9 } else { r() % 64 }).good());
    }

    #[test]
    fn less_than_a_bit_a_sample_fails() {
        let mut r = noise();
        assert!(!judge(|_| (r() % 100 < 60) as u64).good());
    }

    #[test]
    fn too_few_samples_fail() {
        let (mut r, mut h) = (noise(), Health::new());
        for _ in 0..SAMPLES - 1 { h.sample(r()); }
        assert!(!h.good());
    }

    #[test]
    fn the_logarithm() {
        assert_eq!(log2_hundredths(8, 1), 300);
        assert_eq!(log2_hundredths(1000, 1000), 0);
        assert!((57..=59).contains(&log2_hundredths(3, 2)));
        assert_eq!(log2_hundredths(5, 0), 0);
    }
}
