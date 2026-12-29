// SPDX-License-Identifier: Apache-2.0
//! Unpacks DEFLATE (RFC 1951), the packing inside `gzip`, in fixed memory: `download serial ... unpack` takes a file packed to
//! two fifths of its size, over a cable where every byte is waited for (`utilities/65_download.md`).
//!
//! It asks for the packed bytes a piece at a time and gives the file back a piece at a time, so neither has to fit in memory.
//! What bounds it is how far back a repeat may reach: [`REACH`], where the format allows 32 KiB. A file packed to reach further
//! is refused, as is one that is damaged, that gives more than it should, or that ends early.
//!
//! **Separate so it can be tested on the host**, as `serial_lines.rs` is: `scripts/host_test_check.py` compiles it on its own.

/// How far back a repeat may reach. The sender packs with this (`board_console.py put`).
pub(crate) const REACH: usize = 4096;
/// One piece, in or out: what the shell reads or writes on the disk at a time (`IO_CHUNK`).
pub(crate) const PIECE: usize = 7 * 508;

/// What it works in. Two pieces of what has come out, so a repeat can reach back [`REACH`] while one is written.
pub(crate) struct Room { packed: [u8; PIECE], out: [u8; 2 * PIECE] }

impl Room { pub(crate) const fn new() -> Self { Room { packed: [0; PIECE], out: [0; 2 * PIECE] } } }

const _: () = assert!(REACH <= PIECE + PIECE && PIECE <= u16::MAX as usize);

type Read<'a> = &'a mut dyn FnMut(&mut [u8; PIECE]) -> Option<usize>;
type Write<'a> = &'a mut dyn FnMut(&[u8]) -> bool;

/// A code: how many symbols have each length, and the symbols in order of their codes.
struct Code<const N: usize> { count: [u16; 16], symbol: [u16; N] }

impl<const N: usize> Code<N> {
    const fn empty() -> Self { Code { count: [0; 16], symbol: [0; N] } }

    /// From each symbol's length. `None` where the lengths give more codes than there are.
    fn set(&mut self, lengths: &[u8]) -> Option<()> {
        self.count = [0; 16];
        for &l in lengths { self.count[l as usize] += 1; }
        self.count[0] = 0;
        let (mut left, mut first) = (1i32, [0u16; 16]);
        for l in 1..16 {
            left = left * 2 - self.count[l] as i32;
            if left < 0 { return None; }
            if l < 15 { first[l + 1] = first[l] + self.count[l]; }
        }
        for (s, &l) in lengths.iter().enumerate().filter(|(_, l)| **l != 0) {
            self.symbol[first[l as usize] as usize] = s as u16;
            first[l as usize] += 1;
        }
        Some(())
    }
}

struct Work<'a> { room: &'a mut Room, read: Read<'a>, write: Write<'a>, at: usize, have: usize, bits: u32, held: u32, given: u64, size: u64 }

const DAMAGED: &str = "it does not unpack - it is damaged, or was packed another way";

impl Work<'_> {
    fn bits(&mut self, n: u32) -> Result<u32, &'static str> {
        while self.held < n {
            if self.at == self.have {
                self.have = (self.read)(&mut self.room.packed).ok_or("what came could not be read back from the disk")?.min(PIECE);
                self.at = 0;
                if self.have == 0 { return Err("it ends too early"); }
            }
            self.bits |= (self.room.packed[self.at] as u32) << self.held;
            self.at += 1;
            self.held += 8;
        }
        let v = self.bits & ((1u32 << n) - 1);
        self.bits >>= n;
        self.held -= n;
        Ok(v)
    }

    fn symbol<const N: usize>(&mut self, c: &Code<N>) -> Result<usize, &'static str> {
        let (mut code, mut first, mut index) = (0u32, 0u32, 0u32);
        for l in 1..16 {
            code |= self.bits(1)?;
            let n = c.count[l] as u32;
            if code < first + n { return Ok(c.symbol[(index + code - first) as usize] as usize); }
            index += n;
            first = (first + n) << 1;
            code <<= 1;
        }
        Err(DAMAGED)
    }

    fn give(&mut self, b: u8) -> Result<(), &'static str> {
        if self.given == self.size { return Err("it unpacks to more than was said"); }
        let i = (self.given % (2 * PIECE) as u64) as usize;
        self.room.out[i] = b;
        self.given += 1;
        // A half is written the moment it is full; the other half is what a repeat reaches back into.
        let end = i + 1;
        if end % PIECE == 0 || self.given == self.size {
            let from = i / PIECE * PIECE;
            if !(self.write)(&self.room.out[from..end]) { return Err("the disk"); }
        }
        Ok(())
    }

    fn repeat(&mut self, back: usize, len: usize) -> Result<(), &'static str> {
        if back > REACH || back as u64 > self.given { return Err(DAMAGED); }
        for _ in 0..len {
            let from = ((self.given - back as u64) % (2 * PIECE) as u64) as usize;
            let b = self.room.out[from];
            self.give(b)?;
        }
        Ok(())
    }
}

/// Unpack all of it: `read` gives the next packed piece (0 at the end), `write` takes the next of the file. Exactly `size`
/// bytes, or why not.
pub(crate) fn unpack(room: &mut Room, size: u64, read: Read, write: Write) -> Result<(), &'static str> {
    /// The order the lengths of the lengths' own code come in.
    const ORDER: [u8; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let mut w = Work { room, read, write, at: 0, have: 0, bits: 0, held: 0, given: 0, size };
    let (mut text, mut dist) = (Code::<288>::empty(), Code::<32>::empty());
    loop {
        let last = w.bits(1)? == 1;
        match w.bits(2)? {
            0 => {
                w.bits = 0;
                w.held = 0;
                let (len, check) = (w.bits(16)?, w.bits(16)?);
                if len != !check & 0xFFFF { return Err(DAMAGED); }
                for _ in 0..len { let b = w.bits(8)? as u8; w.give(b)?; }
            }
            kind @ (1 | 2) => {
                let mut l = [0u8; 320];
                let (texts, dists) = if kind == 1 {
                    for (i, l) in l.iter_mut().enumerate() { *l = match i { 0..=143 => 8, 144..=255 => 9, 256..=279 => 7, 280..=287 => 8, _ => 5 }; }
                    (288, 32)
                } else {
                    let (texts, dists, own) = (w.bits(5)? as usize + 257, w.bits(5)? as usize + 1, w.bits(4)? as usize + 4);
                    for &o in &ORDER[..own] { l[o as usize] = w.bits(3)? as u8; }
                    text.set(&l[..19]).ok_or(DAMAGED)?;
                    l = [0; 320];
                    let mut i = 0;
                    while i < texts + dists {
                        let (v, n) = match w.symbol(&text)? {
                            s @ 0..=15 => (s as u8, 1),
                            16 => (*i.checked_sub(1).and_then(|p| l.get(p)).ok_or(DAMAGED)?, 3 + w.bits(2)? as usize),
                            17 => (0, 3 + w.bits(3)? as usize),
                            _ => (0, 11 + w.bits(7)? as usize),
                        };
                        if i + n > texts + dists { return Err(DAMAGED); }
                        l[i..i + n].fill(v);
                        i += n;
                    }
                    (texts, dists)
                };
                if texts > 288 { return Err(DAMAGED); }
                text.set(&l[..texts]).ok_or(DAMAGED)?;
                dist.set(&l[texts..texts + dists]).ok_or(DAMAGED)?;
                loop {
                    let len = match w.symbol(&text)? {
                        s @ 0..=255 => { w.give(s as u8)?; continue; }
                        256 => break,
                        s @ 257..=264 => s - 254,
                        s @ 265..=284 => { let e = (s as u32 - 261) / 4; ((4 + (s - 261) % 4) << e) + 3 + w.bits(e)? as usize }
                        285 => 258,
                        _ => return Err(DAMAGED),
                    };
                    let back = match w.symbol(&dist)? {
                        s @ 0..=3 => s + 1,
                        s @ 4..=29 => { let e = s as u32 / 2 - 1; ((2 + s % 2) << e) + 1 + w.bits(e)? as usize }
                        _ => return Err(DAMAGED),
                    };
                    w.repeat(back, len)?;
                }
            }
            _ => return Err(DAMAGED),
        }
        if last { return if w.given == size { Ok(()) } else { Err("it unpacks to less than was said") }; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(packed: &[u8], size: usize) -> Result<Vec<u8>, &'static str> {
        let (mut at, mut out) = (0, Vec::new());
        unpack(&mut Room::new(), size as u64, &mut |b| {
            let n = (packed.len() - at).min(PIECE);
            b[..n].copy_from_slice(&packed[at..at + n]);
            at += n;
            Some(n)
        }, &mut |c| { assert!(!c.is_empty() && c.len() <= PIECE); out.extend_from_slice(c); true }).map(|()| out)
    }

    /// The squares of 0 to 59 in words, packed by zlib with codes of its own.
    const SQUARES: &[u8] = &[
        93, 147, 187, 109, 5, 49, 12, 4, 91, 81, 1, 23, 136, 63, 233, 84, 142, 1, 59, 112, 104, 63, 184, 127, 107, 47,
        210, 188, 80, 4, 65, 206, 174, 150, 189, 189, 126, 254, 62, 126, 191, 62, 219, 247, 171, 245, 171, 217, 249,
        182, 171, 249, 249, 206, 171, 197, 249, 94, 87, 75, 244, 143, 171, 213, 89, 240, 186, 218, 56, 11, 177, 59, 38,
        70, 238, 25, 247, 89, 24, 123, 201, 58, 11, 247, 166, 176, 142, 53, 93, 160, 36, 117, 117, 1, 214, 114, 79,
        178, 32, 223, 222, 102, 68, 94, 155, 200, 8, 45, 106, 27, 212, 161, 46, 128, 251, 173, 89, 64, 15, 215, 198,
        69, 189, 242, 16, 244, 41, 122, 7, 125, 166, 186, 104, 245, 189, 103, 57, 232, 203, 247, 70, 7, 125, 205, 205,
        229, 160, 31, 162, 119, 208, 143, 167, 11, 244, 243, 153, 5, 250, 249, 108, 164, 245, 226, 10, 208, 47, 209, 7,
        232, 151, 52, 6, 189, 239, 178, 34, 104, 126, 151, 99, 65, 247, 77, 198, 70, 241, 43, 165, 32, 6, 107, 250,
        166, 128, 4, 11, 253, 102, 220, 111, 127, 174, 189, 16, 97, 165, 108, 36, 19, 52, 36, 35, 25, 161, 161, 164,
        37, 117, 76, 197, 49, 169, 227, 86, 102, 243, 45, 69, 10, 118, 50, 70, 93, 58, 146, 57, 50, 157, 72, 50, 72,
        222, 53, 15, 58, 60, 186, 246, 66, 135, 103, 223, 124, 213, 153, 75, 233, 40, 232, 240, 241, 244, 65, 135, 79,
        205, 171, 96, 128, 181, 183, 160, 195, 215, 115, 194, 208, 17, 143, 142, 226, 25, 155, 244, 214, 124, 75, 191,
        230, 241, 34, 66, 254, 21, 79, 34, 229, 243, 63
    ];

    fn squares() -> Vec<u8> { (0..60).map(|i| format!("{i} squared is {}, ", i * i)).collect::<String>().into_bytes() }

    #[test]
    fn what_zlib_packed_comes_back() {
        assert_eq!(all(SQUARES, squares().len()), Ok(squares()));
        // The code the format names itself, and bytes not packed at all.
        assert_eq!(all(&[75, 207, 79, 41, 46, 72, 77, 77, 81, 4, 0], 9), Ok(b"godspeed!".to_vec()));
        assert_eq!(all(&[1, 3, 0, 252, 255, 1, 2, 3], 3), Ok(vec![1, 2, 3]));
    }

    /// 30,000 of one byte are a few repeats, each reaching into what was just given, across the halves that are written.
    #[test]
    fn a_repeat_crosses_the_pieces() {
        assert_eq!(all(&[237, 193, 49, 1, 0, 0, 0, 194, 160, 218, 139, 111, 9, 79, 160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 62, 6], 30_000), Ok(vec![b'x'; 30_000]));
    }

    #[test]
    fn a_wrong_size_or_an_early_end_is_said() {
        let n = squares().len();
        assert!(all(SQUARES, n - 1).is_err() && all(SQUARES, n + 1).is_err());
        for cut in 0..SQUARES.len() - 1 { assert!(all(&SQUARES[..cut], n).is_err(), "cut at {cut}"); }
    }

    /// Any one bit changed: an answer every time, and never more bytes than were said.
    #[test]
    fn damage_never_runs_away() {
        for i in 0..SQUARES.len() * 8 {
            let mut bad = SQUARES.to_vec();
            bad[i / 8] ^= 1 << (i % 8);
            if let Ok(out) = all(&bad, squares().len()) { assert_eq!(out.len(), squares().len()); }
        }
    }

    /// A first repeat has nothing to reach back into.
    #[test]
    fn a_repeat_from_before_the_start_is_refused() {
        assert_eq!(all(&[0x03, 0x02, 0x00], 3), Err(DAMAGED));
    }
}
