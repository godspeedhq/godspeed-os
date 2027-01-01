// SPDX-License-Identifier: Apache-2.0
//! The table of a drive that GodspeedOS formats (`backlog/282`). It has one part, the files, which is all of the drive but a mebibyte. Putting the
//! system on the drive is to take room from the end of the files and give it a part of its own (`backlog/150`), which is why there is a table.
//!
//! The table is the one every PC of today reads (GPT, UEFI specification chapter 5): a cover in block 0 for programs that know only the older
//! kind, the table after it, and a copy at the end of the drive. So another system sees a drive in use, and not a blank one it offers to erase.
//! It names nothing outside `core` and `holds.rs`, whose tests on the host bring its own (`scripts/host_test_check.py`).

use super::BLOCK;
type Block = [u8; BLOCK];

/// Where the first part begins: a mebibyte in, as other systems do, so that it is at a whole block of any drive.
const FRONT: u64 = 2048;
/// A drive smaller than 1 GiB gets no table, and is files from its first block to its last: the system would not go on it.
pub const LEAST: u64 = 1024 * 2048;
/// The blocks a table of 128 entries fills.
const TABLE: u64 = 32;

/// The kinds of part, as they are on the drive. Made for GodspeedOS by chance, as the specification asks.
const SYSTEM: [u8; 16] = [0xEB, 0xEC, 0x8F, 0xA7, 0x8B, 0x96, 0xD5, 0x4F, 0xB0, 0xB7, 0x89, 0x99, 0x15, 0xC4, 0x2D, 0xAD]; // a78feceb-968b-4fd5-b0b7-899915c42dad
const FILES: [u8; 16] = [0xAA, 0x45, 0x1B, 0x96, 0x3D, 0xFE, 0xB6, 0x43, 0x9A, 0xEF, 0xD5, 0x73, 0xFB, 0x4F, 0xC4, 0xB2]; // 961b45aa-fe3d-43b6-9aef-d573fb4fc4b2

/// The checksum of what came before and then these bytes; 0 before the first. So a table is summed a block at a time, and never held whole.
pub type Crc = fn(u32, &[u8]) -> u32;

/// The blocks of a drive that hold its files.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Part { pub first: u64, pub blocks: u64 }

impl Part {
    /// Where `count` blocks from `lba` of this part are, as `block-driver` takes it: the block of the drive, with the drive's number in the last byte.
    /// `None` when they are not all in the part (one of 0 blocks is a whole drive, whose size is asked of the drive). A number read from a damaged disk
    /// comes through here, and without this its last byte would name another drive.
    pub fn on_drive(self, drive: u8, lba: u64, count: u64) -> Option<u64> {
        let end = lba.checked_add(count)?;
        if self.blocks != 0 && end > self.blocks { return None; }
        let last = self.first.checked_add(end)?;
        (last <= 1 << 56).then(|| self.first + lba | u64::from(drive) << 56)
    }
}

fn u64_at(b: &[u8], at: usize) -> u64 { let mut v = [0; 8]; v.copy_from_slice(&b[at..at + 8]); u64::from_le_bytes(v) }
fn u32_at(b: &[u8], at: usize) -> u32 { u64_at(b, at) as u32 }
fn put(b: &mut [u8], at: usize, v: &[u8]) { b[at..at + v.len()].copy_from_slice(v); }

/// Where the files go on a drive of so many blocks, or `None` when it is too small for a table.
pub fn layout(blocks: u64) -> Option<Part> {
    // To the last whole mebibyte before the copy of the table.
    (blocks >= LEAST).then(|| Part { first: FRONT, blocks: (blocks - 1 - TABLE) / FRONT * FRONT - FRONT })
}

/// Every block of the table for a drive that has a `layout`, given to `write` in the order that is safe to stop in: the copy at the end first
/// and block 0 last, since without block 0 there is no table. `id` is the drive's own, and only has to differ from other drives'.
pub fn write(blocks: u64, id: [u8; 16], crc: Crc, mut write: impl FnMut(u64, &Block) -> bool) -> bool {
    let Some(files) = layout(blocks) else { return false };
    let mut table = [0u8; BLOCK];
    put(&mut table, 0, &FILES);
    put(&mut table, 16, &id);
    table[16] ^= 1; // the part's own name, different from the drive's
    put(&mut table, 32, &files.first.to_le_bytes());
    put(&mut table, 40, &(files.first + files.blocks - 1).to_le_bytes());
    for (k, c) in b"GodspeedOS files".iter().enumerate() { table[56 + 2 * k] = *c; }
    let table_crc = (1..TABLE).fold(crc(0, &table), |c, _| crc(c, &[0; BLOCK]));

    let head = |here: u64, other: u64, entries: u64| {
        let mut h = [0u8; BLOCK];
        put(&mut h, 0, b"EFI PART\0\0\x01\0");
        put(&mut h, 12, &92u32.to_le_bytes());
        put(&mut h, 24, &here.to_le_bytes());
        put(&mut h, 32, &other.to_le_bytes());
        put(&mut h, 40, &(2 + TABLE).to_le_bytes());
        put(&mut h, 48, &(blocks - 2 - TABLE).to_le_bytes());
        put(&mut h, 56, &id);
        put(&mut h, 72, &entries.to_le_bytes());
        put(&mut h, 80, &128u32.to_le_bytes());
        put(&mut h, 84, &128u32.to_le_bytes());
        put(&mut h, 88, &table_crc.to_le_bytes());
        let own = crc(0, &h[..92]);
        put(&mut h, 16, &own.to_le_bytes());
        h
    };
    let mut cover = [0u8; BLOCK];
    put(&mut cover, 446, &[0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0]);
    put(&mut cover, 458, &u32::try_from(blocks - 1).unwrap_or(u32::MAX).to_le_bytes());
    put(&mut cover, 510, &[0x55, 0xAA]);

    let last = blocks - 1;
    let entries = |write: &mut dyn FnMut(u64, &Block) -> bool, at: u64| (0..TABLE).all(|i| write(at + i, if i == 0 { &table } else { &[0; BLOCK] }));
    entries(&mut write, last - TABLE) && write(last, &head(last, 1, last - TABLE)) && entries(&mut write, 2) && write(1, &head(1, last, 2)) && write(0, &cover)
}

/// The files' part, on a drive whose table is one of ours and has nothing else in it. A table with another system's part is that system's drive.
///
/// The table is believed when its own sums are right, and its copy is asked when they are not. At most 70 blocks are read, none past the end.
pub fn find(blocks: u64, crc: Crc, mut read: impl FnMut(u64) -> Option<Block>) -> Option<Part> {
    if blocks < LEAST { return None; }
    let cover = read(0)?;
    if cover[510..] != [0x55, 0xAA] || cover[450] != 0xEE { return None; }
    [1, blocks - 1].into_iter().find_map(|at| table_at(blocks, at, crc, &mut read)).flatten()
}

/// `None` when there is no sound table there, and `Some(None)` when there is one and it is not ours.
fn table_at(blocks: u64, at: u64, crc: Crc, read: &mut impl FnMut(u64) -> Option<Block>) -> Option<Option<Part>> {
    let mut h = read(at)?;
    let own = u32_at(&h, 16);
    put(&mut h, 16, &[0; 4]);
    if &h[..8] != b"EFI PART" || u32_at(&h, 12) != 92 || crc(0, &h[..92]) != own || u64_at(&h, 24) != at { return None; }
    if u32_at(&h, 80) != 128 || u32_at(&h, 84) != 128 { return Some(None); }
    let from = u64_at(&h, 72);
    if from >= blocks || blocks - from < TABLE { return None; }
    // Another system's table is known by its first entry, without reading the rest: this is asked again and again of a disk that is not ours.
    let (mut files, mut ours, mut sum) = (None, true, 0);
    for i in 0..TABLE {
        let b = read(from + i)?;
        if i == 0 && b[..16] != SYSTEM && b[..16] != FILES { return None; }
        sum = crc(sum, &b);
        for e in b.chunks_exact(128).filter(|e| e[..16] != [0; 16] && e[..16] != SYSTEM) {
            let (first, last) = (u64_at(e, 32), u64_at(e, 40));
            ours &= e[..16] == FILES && files.is_none() && first >= 2 + TABLE && last >= first && last < blocks - 1 - TABLE;
            files = ours.then(|| Part { first, blocks: last - first + 1 });
        }
    }
    (sum == u32_at(&h, 88)).then(|| files.filter(|_| ours))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn crc(c: u32, b: &[u8]) -> u32 {
        !b.iter().fold(!c, |mut c, &x| { c ^= x as u32; for _ in 0..8 { c = if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }; } c })
    }
    type Drive = BTreeMap<u64, Block>;
    const N: u64 = 250_069_680; // a 120 GB drive
    fn made(blocks: u64) -> Drive {
        let mut d = Drive::new();
        assert!(write(blocks, [7; 16], crc, |at, b| { assert!(at < blocks); d.insert(at, *b); true }));
        d
    }
    fn seen(blocks: u64, d: &Drive) -> Option<Part> {
        let mut reads = 0;
        let p = find(blocks, crc, |at| { assert!(at < blocks); reads += 1; Some(d.get(&at).copied().unwrap_or([0; BLOCK])) });
        assert!(reads <= 70, "{reads}");
        p
    }

    #[test]
    fn a_block_past_the_part_is_on_no_drive() {
        let p = Part { first: 2048, blocks: 100 };
        assert_eq!(p.on_drive(0, 99, 1), Some(2147));
        assert_eq!(p.on_drive(2, 0, 100), Some(2 << 56 | 2048));
        for (lba, count) in [(100, 1), (99, 2), (1 << 56, 1), (1 << 56 | 5, 1), (u64::MAX, 1), (0, u64::MAX)] { assert_eq!(p.on_drive(0, lba, count), None); }
        // A whole drive: its size is asked of it, but no block of it may name another.
        let whole = Part { first: 0, blocks: 0 };
        assert_eq!(whole.on_drive(1, 5, 1), Some(1 << 56 | 5));
        for lba in [1 << 56, 1 << 56 | 5, 3 << 56, u64::MAX] { assert_eq!(whole.on_drive(0, lba, 1), None); }
    }

    #[test]
    fn what_is_written_is_found() {
        for blocks in [LEAST, LEAST + 1, N, 1 << 33] {
            let p = layout(blocks).unwrap();
            assert_eq!(seen(blocks, &made(blocks)), Some(p));
            assert_eq!((p.first % 2048, p.blocks % 2048), (0, 0));
            assert!(p.first + p.blocks <= blocks - 33 && p.first + p.blocks > blocks - 33 - 2048);
            // Nothing of the table is in the files.
            assert!(made(blocks).keys().all(|&at| at < FRONT || at >= p.first + p.blocks));
        }
        assert_eq!(layout(LEAST - 1), None);
    }

    #[test]
    fn a_damaged_table_is_read_from_its_copy() {
        for at in [1, 2, 33] {
            let mut d = made(N);
            d.get_mut(&at).unwrap()[40] ^= 1;
            assert_eq!(seen(N, &d), layout(N), "block {at}");
            d.get_mut(&(N - 1)).unwrap()[40] ^= 1;
            assert_eq!(seen(N, &d), None);
        }
    }

    #[test]
    fn a_write_cut_short_leaves_no_half_table() {
        let all = made(N).len();
        for stop in 0..all {
            let (mut d, mut n) = (Drive::new(), 0);
            write(N, [7; 16], crc, |at, b| { if n < stop { d.insert(at, *b); n += 1; } n < stop });
            assert_eq!(seen(N, &d), None, "after {stop}");
        }
    }

    /// Make a table's sums right again after a change to its first block.
    fn sum(d: &mut Drive, head: u64, table: u64) {
        let whole = (1..TABLE).fold(crc(0, &d[&table]), |c, _| crc(c, &[0; BLOCK]));
        let h = d.get_mut(&head).unwrap();
        put(h, 88, &whole.to_le_bytes());
        put(h, 16, &[0; 4]);
        let own = crc(0, &h[..92]);
        put(h, 16, &own.to_le_bytes());
    }

    #[test]
    fn another_systems_drive_is_not_ours() {
        // Its own part beside ours, with the sums made right.
        let mut d = made(N);
        for (head, table) in [(1, 2), (N - 1, N - 33)] { put(d.get_mut(&table).unwrap(), 128, &[9; 16]); sum(&mut d, head, table); }
        assert_eq!(seen(N, &d), None);
        // The system's part beside the files is ours.
        for (head, table) in [(1, 2), (N - 1, N - 33)] { put(d.get_mut(&table).unwrap(), 128, &SYSTEM); sum(&mut d, head, table); }
        assert_eq!(seen(N, &d), layout(N));
        // The older kind of table alone.
        let mut d = made(N);
        d.get_mut(&0).unwrap()[450] = 0x0C;
        assert_eq!(seen(N, &d), None);
        assert_eq!(seen(N, &Drive::new()), None);
        assert_eq!(find(N, crc, |_| None), None);
    }

    #[test]
    fn the_bytes_are_the_specifications() {
        let d = made(N);
        assert_eq!(crc(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(&d[&1][..16], b"EFI PART\0\0\x01\0\x5C\0\0\0");
        assert_eq!((u64_at(&d[&1], 24), u64_at(&d[&1], 32), u64_at(&d[&1], 40), u64_at(&d[&1], 48)), (1, N - 1, 34, N - 34));
        assert_eq!((u64_at(&d[&(N - 1)], 24), u64_at(&d[&(N - 1)], 72)), (N - 1, N - 33));
        assert_eq!(u32_at(&d[&0], 454), 1);
    }
}
