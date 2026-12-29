// SPDX-License-Identifier: GPL-2.0-only
//! The RTL8188CUS's IQ calibration: `rtl8xxxu_gen1_phy_iq_calibrate` and what it calls, for a chip with one path.
//!
//! The radio works on two halves of a signal (I and Q) that should be equal and are not, by an amount that differs
//! from dongle to dongle. The chip measures its own error by sending itself a tone, and the baseband is told what to
//! correct. Until 2026-12-27 this driver left the corrections at their table values, which is no correction: the
//! higher rates, which pack the most into each signal, are the ones that suffer.
//!
//! Register values and order are the silicon's, read from Linux's `rtl8xxxu` (26.14). The reckoning is kept apart
//! from the register access, so `scripts/host_test_check.py` runs its tests on every build.

/// One measurement: transmit x and y, receive x and y, ten bits each. A half that failed stays zero.
pub type Reading = [u32; 4];

/// `MAX_TOLERANCE`: how far two measurements may differ and still agree.
const MAX_TOLERANCE: u32 = 5;

/// What the measurement's four status words say: the transmit half, and the receive half when both succeeded.
/// `eac`, `e94`, `e9c`, `ea4` are the registers of those addresses.
pub fn reading(eac: u32, e94: u32, e9c: u32, ea4: u32) -> Option<(Reading, bool)> {
    let v = |r: u32| (r >> 16) & 0x3FF;
    if eac & (1 << 28) != 0 || v(e94) == 0x142 || v(e9c) == 0x42 {
        return None;
    }
    let rx = eac & (1 << 27) == 0 && v(ea4) != 0x132 && v(eac) != 0x36;
    Some(([v(e94), v(e9c), if rx { v(ea4) } else { 0 }, if rx { v(eac) } else { 0 }], rx))
}

/// `rtl8xxxu_simularity_compare` for one path: do two measurements agree? When they differ only because one of them
/// has no receive half, the other's transmit half is kept in `best`.
fn agree(a: &Reading, b: &Reading, best: &mut Reading) -> bool {
    let mut differs = false;
    let mut keep: Option<&Reading> = None;
    for i in 0..4 {
        if a[i].abs_diff(b[i]) > MAX_TOLERANCE {
            if i == 2 && !differs && a[2] + a[3] == 0 {
                keep = Some(b);
            } else if i == 2 && !differs && b[2] + b[3] == 0 {
                keep = Some(a);
            } else {
                differs = true;
            }
        }
    }
    if differs {
        return false;
    }
    if let Some(k) = keep {
        best[..2].copy_from_slice(&k[..2]);
        return false;
    }
    true
}

/// The measurement to use of up to three taken: the first of two that agree, else the transmit half kept from a
/// near miss, else none. `None` after two means a third is wanted; after three, that the chip gave nothing usable.
pub fn choose(taken: &[Reading], best: &mut Reading) -> Option<Reading> {
    match taken {
        [a, b] => agree(a, b, best).then_some(*a),
        [a, b, c] => {
            if agree(a, c, best) {
                Some(*a)
            } else if agree(b, c, best) {
                Some(*b)
            } else {
                (*best != [0; 4]).then_some(*best)
            }
        }
        _ => None,
    }
}

/// A ten-bit two's complement number as Linux widens it.
fn widen(v: u32) -> u32 {
    if v & 0x200 != 0 { v | 0xFFFF_FC00 } else { v }
}

/// The four baseband words a correction lives in (`rtl8xxxu_fill_iqk_matrix_a`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Matrix {
    /// `REG_OFDM0_XA_TX_IQ_IMBALANCE`, `REG_OFDM0_ENERGY_CCA_THRES`, `REG_OFDM0_XC_TX_AFE`.
    pub tx: u32,
    pub cca: u32,
    pub afe: u32,
    /// `REG_OFDM0_XA_RX_IQ_IMBALANCE`, `REG_OFDM0_RX_IQ_EXT_ANTA`.
    pub rx: u32,
    pub rx_ext: u32,
}

impl Matrix {
    /// The words with measurement `m` in them. A measurement with no receive half leaves the receive words alone.
    pub fn with(self, m: &Reading) -> Matrix {
        let mut w = self;
        let old = w.tx >> 22;
        let x = widen(m[0]).wrapping_mul(old);
        let y = widen(m[1]).wrapping_mul(old);
        // Linux ORs the whole product in; the bits above the field are the sign's, and the field is ten bits.
        w.tx = (w.tx & !0x3FF) | ((x >> 8) & 0x3FF);
        w.cca = (w.cca & !(1 << 31)) | (((x >> 7) & 1) << 31);
        let c = y >> 8;
        w.afe = (w.afe & !0xF000_0000) | (((c & 0x3C0) >> 6) << 28);
        w.tx = (w.tx & !0x003F_0000) | ((c & 0x3F) << 16);
        w.cca = (w.cca & !(1 << 29)) | (((y >> 7) & 1) << 29);
        if m[2] != 0 {
            w.rx = (w.rx & !0xFFFF) | (m[2] & 0x3FF) | ((m[3] & 0x3F) << 10);
            w.rx_ext = (w.rx_ext & !0xF000_0000) | (((m[3] >> 6) & 0xF) << 28);
        }
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Matrix = Matrix { tx: 0x4000_0100, cca: 0x0186_B7AF, afe: 0, rx: 0x4000_0100, rx_ext: 0 };

    #[test]
    fn a_perfect_radio_is_corrected_by_nothing() {
        assert_eq!(PLAIN.with(&[0x100, 0, 0x100, 0]), Matrix { cca: PLAIN.cca & !(1 << 31 | 1 << 29), ..PLAIN });
    }

    #[test]
    fn a_failed_receive_half_leaves_the_receive_words() {
        let w = PLAIN.with(&[0x105, 0x3F0, 0, 0]);
        assert_eq!((w.rx, w.rx_ext), (PLAIN.rx, PLAIN.rx_ext));
        // y is -16: sign bits in the AFE nibble, the low six bits in the transmit word.
        assert_eq!((w.tx, w.afe >> 28), (0x4030_0105, 0xF));
    }

    #[test]
    fn a_receive_half_lands_in_its_two_words() {
        let w = PLAIN.with(&[0x100, 0, 0x0FB, 0x3C5]);
        assert_eq!((w.rx, w.rx_ext), (0x4000_0000 | 0x05 << 10 | 0x0FB, 0xF000_0000));
    }

    #[test]
    fn two_that_agree_need_no_third() {
        let mut best = [0; 4];
        assert_eq!(choose(&[[0x100, 5, 0xFB, 3], [0x103, 2, 0xFA, 4]], &mut best), Some([0x100, 5, 0xFB, 3]));
        assert_eq!(choose(&[[0x100, 5, 0xFB, 3], [0x110, 2, 0xFA, 4]], &mut best), None);
        assert_eq!(choose(&[[0x100, 5, 0xFB, 3], [0x110, 2, 0xFA, 4], [0x111, 2, 0xFA, 4]], &mut best), Some([0x110, 2, 0xFA, 4]));
    }

    #[test]
    fn nothing_that_agrees_corrects_nothing() {
        let mut best = [0; 4];
        assert_eq!(choose(&[[0x100, 0, 0x100, 0], [0x120, 0, 0x120, 0], [0x140, 0, 0x140, 0]], &mut best), None);
    }

    #[test]
    fn the_transmit_half_survives_a_failed_receive() {
        let mut best = [0; 4];
        assert_eq!(choose(&[[0x100, 5, 0, 0], [0x101, 5, 0xFB, 0]], &mut best), None);
        assert_eq!(best, [0x101, 5, 0, 0]);
    }

    #[test]
    fn the_status_words_are_believed() {
        assert_eq!(reading(0x0003_0000, 0x0100_0000, 0x0005_0000, 0x00FB_0000), Some(([0x100, 5, 0xFB, 3], true)));
        assert_eq!(reading(1 << 27, 0x0100_0000, 0x0005_0000, 0x00FB_0000), Some(([0x100, 5, 0, 0], false)));
        assert_eq!(reading(1 << 28, 0x0100_0000, 0x0005_0000, 0x00FB_0000), None);
        assert_eq!(reading(0, 0x0142_0000, 0, 0), None);
    }
}
