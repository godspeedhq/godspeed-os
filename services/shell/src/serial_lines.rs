// SPDX-License-Identifier: Apache-2.0
//! A file sent over the serial console (`download serial`, `utilities/65_download.md`): one line of it.
//!
//! A line is `<offset> <base64> <crc32>`: where in the file its bytes go, at most [`PIECE`] of them, and the checksum of
//! everything before the last space, as eight hex digits. A line is short because a board keeps 256 bytes of what is
//! typed at it, and the next is not sent until this one is answered.
//!
//! **Separate so it can be tested on the host**, as `fit.rs` is: `scripts/host_test_check.py` compiles it on its own.

/// The most bytes of the file in one line.
pub(crate) const PIECE: usize = 96;
/// The longest line: a 20-digit offset, the bytes in base64, the checksum, and two spaces.
pub(crate) const LINE: usize = 20 + 1 + PIECE.div_ceil(3) * 4 + 1 + 8;

/// The usual CRC-32, a bit at a time: a line is short, and a table would cost more than it saves.
fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 { c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }; }
    }
    !c
}

fn sextet(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

/// The line's offset, and how many bytes of the file it put in `out`. `None` for a line that is damaged or is not one.
pub(crate) fn parse(line: &[u8], out: &mut [u8; PIECE]) -> Option<(u64, usize)> {
    let last = line.iter().rposition(|&b| b == b' ')?;
    let (body, sum) = (&line[..last], core::str::from_utf8(&line[last + 1..]).ok()?);
    if sum.len() != 8 || u32::from_str_radix(sum, 16).ok()? != crc32(body) { return None; }
    let gap = body.iter().position(|&b| b == b' ')?;
    let offset: u64 = core::str::from_utf8(&body[..gap]).ok()?.parse().ok()?;
    let data = &body[gap + 1..];
    if data.is_empty() || data.len() % 4 != 0 { return None; }
    let pad = data.iter().rev().take_while(|&&b| b == b'=').count();
    let bytes = data.len() / 4 * 3;
    if pad > 2 || bytes - pad > PIECE { return None; }
    let (mut have, mut n) = (0u32, 0usize);
    for (i, &c) in data[..data.len() - pad].iter().enumerate() {
        have = have << 6 | sextet(c)?;
        // Four characters are three bytes; the second, third and fourth each finish one.
        let spare = match i % 4 { 0 => continue, 1 => 4, 2 => 2, _ => 0 };
        out[n] = (have >> spare) as u8;
        n += 1;
    }
    Some((offset, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(offset: u64, b64: &str) -> Vec<u8> {
        let body = format!("{offset} {b64}");
        let sum = crc32(body.as_bytes());
        format!("{body} {sum:08x}").into_bytes()
    }

    #[test]
    fn the_checksum_is_the_usual_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_line_gives_its_bytes_and_their_place() {
        let mut out = [0u8; PIECE];
        for (b64, want) in [("AA==", &b"\0"[..]), ("aGk=", b"hi"), ("aGkh", b"hi!"), ("/+8A", b"\xff\xef\0"), ("R29kc3BlZWQ=", b"Godspeed")] {
            assert_eq!(parse(&line(4096, b64), &mut out), Some((4096, want.len())));
            assert_eq!(&out[..want.len()], want);
        }
    }

    #[test]
    fn the_fullest_line_fits() {
        let mut out = [0u8; PIECE];
        let l = line(u64::MAX, &"////".repeat(PIECE / 3));
        assert_eq!(l.len(), LINE);
        assert_eq!(parse(&l, &mut out), Some((u64::MAX, PIECE)));
        assert!(out.iter().all(|&b| b == 0xFF));
        assert_eq!(parse(&line(0, &"////".repeat(PIECE / 3 + 1)), &mut out), None);
    }

    /// Any one character lost, changed or doubled, and the line is refused.
    #[test]
    fn a_damaged_line_is_refused() {
        let mut out = [0u8; PIECE];
        let good = line(960, "R29kc3BlZWQ=");
        for i in 0..good.len() {
            let mut lost = good.clone(); lost.remove(i);
            assert_eq!(parse(&lost, &mut out), None, "lost {i}");
            let mut doubled = good.clone(); doubled.insert(i, good[i]);
            assert_eq!(parse(&doubled, &mut out), None, "doubled {i}");
            let mut changed = good.clone(); changed[i] ^= 1;
            assert_eq!(parse(&changed, &mut out), None, "changed {i}");
        }
        for not_one in [&b""[..], b" ", b"hello", b"q", b"1 2 3", b"========"] {
            assert_eq!(parse(not_one, &mut out), None);
        }
        for bad in ["", "A", "A===", "====", "AA=A", "AA*A"] { assert_eq!(parse(&line(0, bad), &mut out), None, "{bad}"); }
    }
}
