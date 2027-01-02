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
const FILES: [u8; 16] = [0xAA, 0x45, 0x1B, 0x96, 0x3D, 0xFE, 0xB6, 0x43, 0x9A, 0xEF, 0xD5, 0x73, 0xFB, 0x4F, 0xC4, 0xB2]; // 961b45aa-fe3d-43b6-9aef-d573fb4fc4b2
/// The part a PC starts the system from. The kind is the specification's own ("EFI System Partition"), since the machine's firmware looks for it.
const SYSTEM: [u8; 16] = [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]; // c12a7328-f81f-11d2-ba4b-00a0c93ec93b
/// Where the loader keeps its second stage for a PC that starts the older way ("BIOS boot partition"). It is in the gap before the files.
const LOADER: [u8; 16] = *b"Hah!IdontNeedEFI"; // 21686148-6449-6e6f-744e-656564454649
/// The blocks that part has: from the end of the table to where the files begin.
pub const STAGE: Part = Part { first: 2 + TABLE, blocks: FRONT - 2 - TABLE };
/// The blocks of the system's part, 512 MiB.
pub const ROOM: u64 = 512 * 2048;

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
fn u32_at(b: &[u8], at: usize) -> u32 { let mut v = [0; 4]; v.copy_from_slice(&b[at..at + 4]); u32::from_le_bytes(v) }
fn put(b: &mut [u8], at: usize, v: &[u8]) { b[at..at + v.len()].copy_from_slice(v); }

/// Where the files go on a drive of so many blocks, or `None` when it is too small for a table.
pub fn layout(blocks: u64) -> Option<Part> {
    // To the last whole mebibyte before the copy of the table.
    (blocks >= LEAST).then(|| Part { first: FRONT, blocks: (blocks - 1 - TABLE) / FRONT * FRONT - FRONT })
}

/// Where the files and the system are on a drive once the system has its room, which is the end of what the files had. `None` when the drive is too small,
/// and when its files are not where `layout` puts them.
pub fn with_system(blocks: u64, files: Part) -> Option<(Part, Part)> {
    if layout(blocks)? != files { return None; }
    let left = files.blocks.checked_sub(ROOM).filter(|&n| n >= ROOM)?;
    Some((Part { first: files.first, blocks: left }, Part { first: files.first + left, blocks: ROOM }))
}

/// Every block of the table for a drive that has a `layout`, given to `write` in the order that is safe to stop in: the copy at the end first
/// and block 0 last, since without block 0 there is no table. `id` is the drive's own, and only has to differ from other drives'. With `system`
/// there are the system's two parts beside the files.
pub fn write(blocks: u64, id: [u8; 16], system: bool, crc: Crc, mut write: impl FnMut(u64, &Block) -> bool) -> bool {
    let Some(mut files) = layout(blocks) else { return false };
    let mut table = [0u8; BLOCK];
    let mut entry = |n: usize, kind: &[u8; 16], p: Part, name: &[u8]| {
        let e = n * 128;
        put(&mut table, e, kind);
        put(&mut table, e + 16, &id);
        table[e + 16] ^= n as u8 + 1; // the part's own name, different from the drive's
        put(&mut table, e + 32, &p.first.to_le_bytes());
        put(&mut table, e + 40, &(p.first + p.blocks - 1).to_le_bytes());
        for (k, c) in name.iter().enumerate() { table[e + 56 + 2 * k] = *c; }
    };
    if system {
        let Some((left, room)) = with_system(blocks, files) else { return false };
        files = left;
        entry(1, &SYSTEM, room, b"GodspeedOS");
        entry(2, &LOADER, STAGE, b"GodspeedOS loader");
    }
    entry(0, &FILES, files, b"GodspeedOS files");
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
        if i == 0 && b[..16] != FILES { return None; }
        sum = crc(sum, &b);
        for e in b.chunks_exact(128).filter(|e| e[..16] != [0; 16]) {
            let (first, last) = (u64_at(e, 32), u64_at(e, 40));
            // The system's two are ours only behind the files and where `write` puts them: another system has the same kinds.
            let after = files.map(|f: Part| f.first + f.blocks);
            if e[..16] == SYSTEM && after == Some(first) && last.checked_sub(first) == Some(ROOM - 1) && last < blocks - 1 - TABLE { continue; }
            if e[..16] == LOADER && after.is_some() && first == STAGE.first && last == STAGE.first + STAGE.blocks - 1 { continue; }
            ours &= e[..16] == FILES && files.is_none() && first >= 2 + TABLE && last >= first && last < blocks - 1 - TABLE;
            files = ours.then(|| Part { first, blocks: last - first + 1 });
        }
    }
    (sum == u32_at(&h, 88)).then(|| files.filter(|_| ours))
}

/// The most parts of a drive that are told apart: a table can name 128, and a PC's disk has four or five.
pub const SHOWN: usize = 16;

/// The parts of any drive, in the order of its own table, so that the first is part 1. `None` when it could not be read; no part at all when it has
/// no table that is known here, as one that is a single volume from its first block to its last.
///
/// What is in the table came from elsewhere. So a part that is not wholly on the drive is left out, and no more than `SHOWN` places are kept and 67
/// blocks read, whatever it says. Its sums are not asked for: nothing is written by this, and a part whose place is wrong holds nothing that is known.
pub fn list(blocks: u64, mut read: impl FnMut(u64) -> Option<Block>) -> Option<[Option<Part>; SHOWN]> {
    let (mut out, mut n) = ([None; SHOWN], 0);
    let mut add = |first: u64, count: u64| {
        if n < SHOWN { out[n] = Some(Part { first, blocks: count }).filter(|_| first > 0 && count > 0 && first.checked_add(count).is_some_and(|end| end <= blocks)); }
        n += 1;
    };
    let cover = read(0)?;
    // A volume with no table ends its first block the same way, and has its own name in it where a table has none.
    if cover[510..] != [0x55, 0xAA] || super::first_block(&cover).is_some() { return Some(out); }
    if cover[450] == 0xEE {
        let head = read(1)?;
        let (from, count, size) = (u64_at(&head, 72), u32_at(&head, 80), u32_at(&head, 84));
        if &head[..8] != b"EFI PART" || size != 128 || from < 2 || from >= blocks { return Some(out); }
        for i in 0..u64::from(count.min(128)).div_ceil(4) {
            if from + i >= blocks { break; }
            for e in read(from + i)?.chunks_exact(128).filter(|e| e[..16] != [0; 16]) {
                let (first, last) = (u64_at(e, 32), u64_at(e, 40));
                add(first, last.checked_sub(first).map_or(0, |l| l.saturating_add(1)));
            }
        }
        return Some(out);
    }
    // The older table: four places in block 0, one of which may hold a chain of further ones, each in a block of its own.
    let places = |b: &Block, k: usize| { let e = 446 + 16 * k; (b[e + 4], u64::from(u32_at(b, e + 8)), u64::from(u32_at(b, e + 12))) };
    let more = |kind: u8| matches!(kind, 0x05 | 0x0F | 0x85);
    let mut chain = None;
    for (kind, first, count) in (0..4).map(|k| places(&cover, k)).filter(|p| p.0 != 0) {
        if more(kind) { chain = chain.or(Some(first)); } else { add(first, count); }
    }
    if let Some(top) = chain {
        let mut at = top;
        for _ in 0..SHOWN {
            if at == 0 || at >= blocks { break; }
            let b = read(at)?;
            if b[510..] != [0x55, 0xAA] { break; }
            let ((kind, first, count), (next, off, _)) = (places(&b, 0), places(&b, 1));
            if kind != 0 && !more(kind) { add(at + first, count); }
            if !more(next) || off == 0 { break; }
            at = top + off;
        }
    }
    Some(out)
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
        assert!(write(blocks, [7; 16], false, crc, |at, b| { assert!(at < blocks); d.insert(at, *b); true }));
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

    fn with(blocks: u64, d: &mut Drive, stop: usize) -> bool {
        let mut n = 0;
        write(blocks, [7; 16], true, crc, |at, b| { if n < stop { d.insert(at, *b); n += 1; } n < stop })
    }

    #[test]
    fn the_system_takes_the_end_of_the_files() {
        for blocks in [3 * 1024 * 2048, N, 1 << 33] {
            let was = layout(blocks).unwrap();
            let (files, system) = with_system(blocks, was).unwrap();
            assert_eq!((files.first, files.blocks + ROOM, system.first + system.blocks), (was.first, was.blocks, was.first + was.blocks));
            let mut d = made(blocks);
            assert!(with(blocks, &mut d, usize::MAX));
            assert_eq!(seen(blocks, &d), Some(files));
            assert_eq!(listed(blocks, &d).0, [files, system, STAGE].map(|p| (p.first, p.blocks)));
            assert!(STAGE.first == 34 && STAGE.first + STAGE.blocks == files.first);
            // Formatted again, it is all files again.
            assert!(write(blocks, [7; 16], false, crc, |at, b| { d.insert(at, *b); true }));
            assert_eq!(seen(blocks, &d), Some(was));
        }
        assert_eq!((with_system(LEAST, layout(LEAST).unwrap()), with_system(N, Part { first: 0, blocks: N })), (None, None));
        assert!(!with(LEAST, &mut Drive::new(), usize::MAX));
    }

    #[test]
    fn a_stop_while_the_system_gets_its_room_leaves_the_files_found() {
        let was = layout(N).unwrap();
        let files = with_system(N, was).unwrap().0;
        for stop in 0..made(N).len() {
            let mut d = made(N);
            with(N, &mut d, stop);
            assert!([Some(was), Some(files)].contains(&seen(N, &d)), "after {stop}");
        }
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
            write(N, [7; 16], false, crc, |at, b| { if n < stop { d.insert(at, *b); n += 1; } n < stop });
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
        // One of the kind the system's is, and not where the system's would be: another system made it.
        for (head, table) in [(1, 2), (N - 1, N - 33)] { put(d.get_mut(&table).unwrap(), 128, &SYSTEM); sum(&mut d, head, table); }
        assert_eq!(seen(N, &d), None);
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

    /// The same parts as `list` finds, and how many blocks it read.
    fn listed(blocks: u64, d: &Drive) -> (Vec<(u64, u64)>, usize) {
        let mut reads = 0;
        let p = list(blocks, |at| { assert!(at < blocks); reads += 1; Some(d.get(&at).copied().unwrap_or([0; BLOCK])) }).unwrap();
        (p.iter().flatten().map(|p| (p.first, p.blocks)).collect(), reads)
    }
    /// An old table's place: its kind, first block and count.
    fn place(d: &mut Drive, at: u64, k: usize, kind: u8, first: u32, count: u32) {
        let b = d.entry(at).or_insert([0; BLOCK]);
        b[446 + 16 * k + 4] = kind;
        put(b, 446 + 16 * k + 8, &first.to_le_bytes());
        put(b, 446 + 16 * k + 12, &count.to_le_bytes());
        put(b, 510, &[0x55, 0xAA]);
    }

    #[test]
    fn our_own_drive_has_one_part() {
        let p = layout(N).unwrap();
        assert_eq!(listed(N, &made(N)).0, [(p.first, p.blocks)]);
        assert_eq!(listed(N, &Drive::new()).0, []);
    }

    #[test]
    fn the_old_table_and_its_chain_are_followed() {
        let mut d = Drive::new();
        place(&mut d, 0, 0, 0x07, 2048, 1000);
        place(&mut d, 0, 2, 0x0F, 10_000, 50_000);
        place(&mut d, 0, 3, 0x0C, 4096, 500);
        place(&mut d, 10_000, 0, 0x83, 63, 100);
        place(&mut d, 10_000, 1, 0x05, 20_000, 200);
        place(&mut d, 30_000, 0, 0x83, 63, 77);
        assert_eq!(listed(100_000, &d).0, [(2048, 1000), (4096, 500), (10_063, 100), (30_063, 77)]);
        // A chain that goes round ends, and a part past the end is no part.
        place(&mut d, 30_000, 1, 0x05, 20_000, 200);
        assert!(listed(100_000, &d).1 <= 67);
        assert_eq!(listed(3000, &d).0, []);
    }

    #[test]
    fn a_spoiled_table_is_never_a_crash() {
        let good = made(N);
        for at in [0, 1, 2] {
            for i in 0..BLOCK {
                for v in [0, 1, 0x7F, 0x80, 0xFF] {
                    let mut d = good.clone();
                    d.get_mut(&at).unwrap()[i] = v;
                    let (p, reads) = listed(N, &d);
                    assert!(reads <= 67 && p.iter().all(|&(f, n)| f > 0 && n > 0 && f + n <= N), "block {at} byte {i}");
                }
            }
        }
    }
}
