// SPDX-License-Identifier: Apache-2.0
//! The lines that have scrolled off the top of the screen, kept so that they can be read back (`backlog/fixed/259`). It names nothing outside `core`, so its
//! tests run on the host (`scripts/host_test_check.py`). The memory is the caller's: `term.rs` asks for it once.
//!
//! The kernel keeps none (CLAUDE.md 11.4): a panic must not depend on a structure that could itself be corrupt. This is the service that owns the terminal.
//!
//! **Characters only.** The reverse video of a line is not kept. The programs that use it own the whole screen, and what they draw is not history.

/// How much text is kept. A power of two, so that a position may wrap around a `u32`.
pub const TEXT: usize = 1 << 20;
/// The most lines kept, whatever their length: a screen of blank lines must not drive out one of real ones.
pub const LINES: usize = 8192;
/// Words of index for one line: where it starts, and its length.
pub const WORDS: usize = 2;

/// Where things are in the text and in the index. **Positions only ever go up**: `end` counts every byte ever written, and a byte is at its position
/// modulo the room. Whether a line has been written over is then one comparison. A line may lie across the end of the room.
pub struct History {
    /// The slot that the next line goes to.
    head: usize,
    /// Lines kept.
    count: usize,
    end: u64,
    /// Lines that were kept once and are gone. A view that starts in the middle must be able to say so (CLAUDE.md 26.7).
    aged: u64,
}

impl History {
    pub const fn new() -> Self { History { head: 0, count: 0, end: 0, aged: 0 } }

    /// Lines kept now.
    pub fn len(&self) -> usize { self.count }

    /// Lines that were kept once and are gone.
    pub fn aged(&self) -> u64 { self.aged }

    /// Bytes of text written, at most `room`.
    pub fn bytes(&self, room: usize) -> u64 { self.end.min(room as u64) }

    fn drop_oldest(&mut self) { self.count -= 1; self.aged += 1; }

    /// Keep one line that has just left the top of the screen, without the blanks at its end: the grid is filled with them to its full width.
    pub fn push(&mut self, text: &mut [u8], index: &mut [u32], line: &[u8]) {
        let (room, slots) = (text.len(), index.len() / WORDS);
        if room == 0 || slots == 0 { return; }
        let n = line.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1).min(room);
        let at = (self.end % room as u64) as usize;
        let first = n.min(room - at);
        text[at..at + first].copy_from_slice(&line[..first]);
        text[..n - first].copy_from_slice(&line[first..n]);
        let start = self.end as u32;
        self.end += n as u64;
        // A line lives while every byte of it is among the last `room` written.
        while self.count > 0 {
            let oldest = (self.head + slots - self.count) % slots;
            if (self.end as u32).wrapping_sub(index[oldest * WORDS]) as usize <= room { break; }
            self.drop_oldest();
        }
        if self.count == slots { self.drop_oldest(); }
        index[self.head * WORDS] = start;
        index[self.head * WORDS + 1] = n as u32;
        self.head = (self.head + 1) % slots;
        self.count += 1;
    }

    /// Write kept lines into `out`, from line `from` (0 is the oldest kept), each as its length in two bytes and then its text in UTF-8, where
    /// `show` is the character of a cell. Only whole lines: a cut one looks like a right one. Returns how many lines and how many bytes.
    pub fn records(&self, text: &[u8], index: &[u32], from: usize, show: fn(u8) -> char, out: &mut [u8]) -> (usize, usize) {
        let (room, slots) = (text.len(), index.len() / WORDS);
        let (mut lines, mut used) = (0, 0);
        for i in from..self.count {
            let slot = (self.head + slots - self.count + i) % slots;
            let (start, n) = (index[slot * WORDS] as usize % room, index[slot * WORDS + 1] as usize);
            let first = n.min(room - start);
            let Some(bytes) = record(text[start..start + first].iter().chain(&text[..n - first]), show, &mut out[used..]) else { break };
            used += bytes;
            lines += 1;
        }
        (lines, used)
    }
}

/// One line as its length and its text, or None where there is no room for all of it.
pub fn record<'a>(cells: impl Iterator<Item = &'a u8>, show: fn(u8) -> char, out: &mut [u8]) -> Option<usize> {
    let mut end = 2;
    for &cell in cells {
        let c = show(cell);
        c.encode_utf8(out.get_mut(end..end + c.len_utf8())?);
        end += c.len_utf8();
    }
    out.get_mut(..2)?.copy_from_slice(&((end - 2) as u16).to_le_bytes());
    Some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(h: &History, text: &[u8], index: &[u32]) -> Vec<String> {
        let (mut got, mut from) = (vec![], 0);
        loop {
            let mut out = [0u8; 64];
            let (n, used) = h.records(text, index, from, char::from, &mut out);
            if n == 0 { return got; }
            let mut at = 0;
            while at < used {
                let k = u16::from_le_bytes([out[at], out[at + 1]]) as usize;
                got.push(String::from_utf8(out[at + 2..at + 2 + k].to_vec()).unwrap());
                at += 2 + k;
            }
            from += n;
        }
    }

    /// Against the plain way of doing it: a list, cut from the front until it fits.
    #[test]
    fn keeps_the_newest_lines_whole_and_counts_the_rest() {
        for (room, slots) in [(32, 8), (64, 4), (16, 16)] {
            let (mut text, mut index) = (vec![0u8; room], vec![0u32; slots * WORDS]);
            // Close to where a u32 starts again from nothing.
            let mut h = History { end: u32::MAX as u64 - 40 - (u32::MAX as u64 - 40) % room as u64, ..History::new() };
            let (mut want, mut gone) = (Vec::<String>::new(), 0);
            for i in 0..300usize {
                let line: String = (0..i * 7 % 13).map(|k| (b'a' + ((i + k) % 26) as u8) as char).collect();
                h.push(&mut text, &mut index, format!("{line}   ").as_bytes());
                want.push(line);
                while want.len() > slots || want.iter().map(String::len).sum::<usize>() > room { want.remove(0); gone += 1; }
                assert_eq!(all(&h, &text, &index), want, "room {room}, line {i}");
                assert_eq!((h.len(), h.aged()), (want.len(), gone));
            }
        }
    }

    #[test]
    fn a_line_longer_than_a_byte_can_count_comes_back_whole() {
        let (mut text, mut index, mut h) = (vec![0u8; 1024], vec![0u32; 8], History::new());
        h.push(&mut text, &mut index, &[b'x'; 272]);
        let mut out = [0u8; 512];
        assert_eq!(h.records(&text, &index, 0, char::from, &mut out), (1, 274));
        assert_eq!((u16::from_le_bytes([out[0], out[1]]), out[273]), (272, b'x'));
        assert_eq!(h.records(&text, &index, 0, char::from, &mut out[..273]), (0, 0), "no room for all of it is no line");
    }

    #[test]
    fn a_box_line_comes_back_as_itself() {
        let mut out = [0u8; 9];
        assert_eq!(record([0xC4, b'a'].iter(), |c| if c == 0xC4 { '\u{2500}' } else { c as char }, &mut out), Some(6));
        assert_eq!(&out[..6], b"\x04\0\xe2\x94\x80a");
        assert_eq!(record([0xC4].iter(), |_| '\u{2500}', &mut out[..4]), None);
    }

    #[test]
    fn no_memory_keeps_nothing_and_does_not_stop() {
        let mut h = History::new();
        h.push(&mut [], &mut [], b"a line");
        assert_eq!((h.len(), h.records(&[], &[], 0, char::from, &mut [0; 16])), (0, (0, 0)));
    }
}
