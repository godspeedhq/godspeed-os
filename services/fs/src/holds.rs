// SPDX-License-Identifier: Apache-2.0
//! What a disk holds when it is not ours: the name of another system's file system, from the few blocks that say it.
//!
//! Nothing here follows what it reads any further than a partition's first block, and a damaged or hostile disk can at worst be given the
//! wrong name. The names and places are each format's own: FAT, exFAT and NTFS in the first block, ext a kilobyte in, Apple's two, and ISO 9660.

pub const BLOCK: usize = 512;

#[path = "parts.rs"]
pub mod parts;
/// The longest answer: two names, or a table's.
pub const TEXT: usize = 24;

/// What was found. `name` is for the last two.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Holds {
    /// The first block is all zeros, and nothing else says what the disk is.
    Nothing,
    /// The mark of our own file system, whatever its version or state.
    Ours,
    /// Something, and nothing that is known here.
    Unknown,
    /// The disk did not answer.
    Unread,
    /// Another system's, by name.
    Theirs(Name),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Name { b: [u8; TEXT], n: usize }

impl Name {
    const NONE: Name = Name { b: [0; TEXT], n: 0 };
    fn add(&mut self, name: &str) {
        let has = self.as_str().split('+').any(|s| s == name);
        let sep = (self.n != 0) as usize;
        if has || self.n + sep + name.len() > TEXT { return; }
        if sep == 1 { self.b[self.n] = b'+'; }
        self.b[self.n + sep..self.n + sep + name.len()].copy_from_slice(name.as_bytes());
        self.n += sep + name.len();
    }
    fn of(name: &str) -> Name { let mut n = Name::NONE; n.add(name); n }
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.b[..self.n]).unwrap_or("") }
}

fn u32_at(b: &[u8; BLOCK], at: usize) -> u32 { u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) }

/// What a first block says by itself, and it alone: whose file system begins here. `None` also for a partition table.
fn first_block(b: &[u8; BLOCK]) -> Option<&'static str> {
    let signed = b[510] == 0x55 && b[511] == 0xAA;
    if signed && &b[3..11] == b"EXFAT   " { return Some("exFAT"); }
    if signed && &b[3..11] == b"NTFS    " { return Some("NTFS"); }
    // A FAT volume without the signature still starts with the jump of a boot sector.
    if signed || b[0] == 0xEB || b[0] == 0xE9 {
        if &b[82..87] == b"FAT32" { return Some("FAT32"); }
        if &b[54..59] == b"FAT12" { return Some("FAT12"); }
        if &b[54..59] == b"FAT16" { return Some("FAT16"); }
    }
    if &b[32..36] == b"NXSB" { return Some("APFS"); }
    None
}

/// Does block 0 belong to another system, by what is in it alone? For a mount, which asks it of a disk of ours that may be damaged: the
/// blocks after the first are then our own, and can look like anything.
pub fn by_first_block(b: &[u8; BLOCK]) -> Option<&'static str> {
    first_block(b).or((b[510] == 0x55 && b[511] == 0xAA).then_some("a partition table"))
}

/// The block a kilobyte in, where ext and Apple's older one have their mark.
fn third_block(b: &[u8; BLOCK]) -> Option<&'static str> {
    // ext's mark is two bytes, which chance can make, so the size of its blocks and its version must make sense as well.
    if b[56..58] == [0x53, 0xEF] && u32_at(b, 24) <= 6 && u32_at(b, 76) <= 1 && u32_at(b, 32) != 0 { return Some("ext"); }
    if b[..4] == [b'H', b'+', 0, 4] || b[..4] == [b'H', b'X', 0, 5] { return Some("HFS+"); }
    None
}

/// Whose file system begins at block `at`, as a part of a drive does, if it is one that is known here. Ours is not said.
pub fn of_part(at: u64, mut read: impl FnMut(u64) -> Option<[u8; BLOCK]>) -> Option<&'static str> {
    first_block(&read(at)?).or_else(|| third_block(&read(at.checked_add(2)?)?))
}

/// What a disk of so many blocks holds. At most eleven blocks are read, and none past its end, wherever a table on it points.
///
/// A table that could not be followed is still somebody's table: `Unread` is only for a disk that did not say whether it has one.
pub fn holds(blocks: u64, mut read: impl FnMut(u64) -> Option<[u8; BLOCK]>) -> Holds {
    let mut read = |at: u64| if at < blocks { read(at) } else { None };
    let Some(first) = read(0) else { return Holds::Unread };
    if &first[..4] == b"GSFS" { return Holds::Ours; }
    if let Some(name) = first_block(&first) { return Holds::Theirs(Name::of(name)); }

    if first[510] == 0x55 && first[511] == 0xAA {
        // Where each of the first four partitions begins.
        let mut begins = [0u64; 4];
        for (to, e) in begins.iter_mut().zip(first[446..510].chunks_exact(16)) {
            if e[4] != 0 { *to = u64::from(u32::from_le_bytes([e[8], e[9], e[10], e[11]])); }
        }
        // The newer table is behind an old one that covers it (kind 0xEE).
        if first[450] == 0xEE {
            begins = [0; 4];
            let table = read(1).filter(|h| &h[..8] == b"EFI PART" && u32_at(h, 84) == 128)
                .and_then(|h| read(u64::from(u32_at(&h, 72)) | u64::from(u32_at(&h, 76)) << 32));
            if let Some(table) = table {
                for (to, e) in begins.iter_mut().zip(table.chunks_exact(128)) {
                    if e[..16] != [0; 16] { *to = u64::from_le_bytes([e[32], e[33], e[34], e[35], e[36], e[37], e[38], e[39]]); }
                }
            }
        }
        let mut names = Name::NONE;
        for at in begins.into_iter().filter(|&at| at != 0) {
            let Some(b) = read(at) else { break };
            let name = match first_block(&b) {
                Some(n) => Some(n),
                None => match at.checked_add(2).and_then(&mut read) { Some(b) => third_block(&b), None => break },
            };
            if let Some(n) = name { names.add(n); }
        }
        return Holds::Theirs(if names.n == 0 { Name::of("partitions") } else { names });
    }

    let Some(third) = read(2) else { return Holds::Unread };
    if let Some(name) = third_block(&third) { return Holds::Theirs(Name::of(name)); }
    // 32 KiB in: a disc's picture written to a stick. A disk too small to have the block is not one.
    if read(64).is_some_and(|b| &b[1..6] == b"CD001") { return Holds::Theirs(Name::of("ISO9660")); }
    if first == [0; BLOCK] { Holds::Nothing } else { Holds::Unknown }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Blocks = Vec<(u64, [u8; BLOCK])>;
    fn on(blocks: &Blocks) -> Holds {
        let mut reads = 0;
        let h = holds(1 << 20, |at| { assert!(at < 1 << 20, "block {at} is past the end"); reads += 1; Some(blocks.iter().find(|b| b.0 == at).map_or([0; BLOCK], |b| b.1)) });
        assert!(reads <= 11, "{reads} blocks read");
        h
    }
    fn with(puts: &[(usize, &[u8])]) -> [u8; BLOCK] {
        let mut b = [0; BLOCK];
        for (at, p) in puts { b[*at..*at + p.len()].copy_from_slice(p); }
        b
    }
    const SIGNED: (usize, &[u8]) = (510, &[0x55, 0xAA]);
    fn named(h: Holds) -> String { match h { Holds::Theirs(n) => n.as_str().into(), h => format!("{h:?}") } }
    fn fat32() -> [u8; BLOCK] { with(&[(0, &[0xEB, 0x58, 0x90]), (82, b"FAT32   "), SIGNED]) }
    fn ext() -> [u8; BLOCK] { with(&[(56, &[0x53, 0xEF]), (24, &[2]), (76, &[1]), (32, &[0, 0x80])]) }

    #[test]
    fn a_disk_that_is_one_file_system() {
        assert_eq!(named(on(&vec![(0, fat32())])), "FAT32");
        assert_eq!(named(on(&vec![(0, with(&[(3, b"EXFAT   "), SIGNED]))])), "exFAT");
        assert_eq!(named(on(&vec![(0, with(&[(3, b"NTFS    "), SIGNED]))])), "NTFS");
        assert_eq!(named(on(&vec![(0, with(&[(0, &[0xEB]), (54, b"FAT16   ")]))])), "FAT16");
        assert_eq!(named(on(&vec![(2, ext())])), "ext");
        assert_eq!(named(on(&vec![(2, with(&[(0, b"H+\0\x04")]))])), "HFS+");
        assert_eq!(named(on(&vec![(64, with(&[(0, b"\x01CD001")]))])), "ISO9660");
    }

    #[test]
    fn partitions_are_looked_into_by_either_table() {
        let old = with(&[(446 + 4, &[0x0C]), (446 + 8, &[0, 8]), (462 + 4, &[0x83]), (462 + 8, &[0, 0, 1]), SIGNED]);
        assert_eq!(named(on(&vec![(0, old), (2048, fat32()), (65538, ext())])), "FAT32+ext");
        // Two alike are named once.
        assert_eq!(named(on(&vec![(0, old), (2048, fat32()), (65536, fat32())])), "FAT32");
        assert_eq!(named(on(&vec![(0, old)])), "partitions");

        let cover = with(&[(450, &[0xEE]), (454, &[1]), SIGNED]);
        let head = with(&[(0, b"EFI PART"), (72, &[2]), (84, &[128])]);
        let table = with(&[(0, &[7; 16]), (32, &[0, 8]), (128, &[9; 16]), (160, &[0, 0, 1])]);
        assert_eq!(named(on(&vec![(0, cover), (1, head), (2, table), (2048, fat32()), (65536, with(&[(3, b"NTFS    "), SIGNED]))])), "FAT32+NTFS");
    }

    #[test]
    fn a_table_that_points_anywhere_is_survived() {
        let cover = with(&[(450, &[0xEE]), SIGNED]);
        let head = with(&[(0, b"EFI PART"), (72, &[0xFF; 8]), (84, &[128])]);
        let table = with(&[(0, &[7; 16]), (32, &[0xFF; 8])]);
        assert_eq!(named(on(&vec![(0, cover), (1, head), (u64::MAX, table)])), "partitions");
        // Every byte the same, for each byte there is.
        for b in 0..=255u8 { let _ = holds(1 << 20, |at| { assert!(at < 1 << 20); Some([b; BLOCK]) }); }
    }

    #[test]
    fn ours_blank_unknown_and_unread_are_four_answers() {
        assert_eq!(on(&vec![(0, with(&[(0, b"GSFS0008")]))]), Holds::Ours);
        assert_eq!(on(&vec![]), Holds::Nothing);
        assert_eq!(on(&vec![(0, with(&[(100, b"x")]))]), Holds::Unknown);
        assert_eq!(holds(9, |_| None), Holds::Unread);
        // The first block alone is not enough to call a disk blank.
        assert_eq!(holds(9, |at| (at == 0).then_some([0; BLOCK])), Holds::Unread);
        // ext's two bytes alone, as a free block map could have them.
        assert_eq!(on(&vec![(2, [0xEF; BLOCK]), (0, [0; BLOCK])]), Holds::Nothing);
        assert_eq!(on(&vec![(2, with(&[(24, &[0xFF]), (56, &[0x53, 0xEF])]))]), Holds::Nothing);
    }

    #[test]
    fn a_table_that_cannot_be_read_is_still_somebodys() {
        let cover = with(&[(450, &[0xEE]), SIGNED]);
        let head = with(&[(0, b"EFI PART"), (72, &[2]), (84, &[128])]);
        assert_eq!(named(holds(99, |at| (at == 0).then_some(cover))), "partitions");
        assert_eq!(named(holds(99, |at| match at { 0 => Some(cover), 1 => Some(head), _ => None })), "partitions");
    }

    #[test]
    fn a_mount_asks_the_first_block_alone() {
        assert_eq!(by_first_block(&fat32()), Some("FAT32"));
        assert_eq!(by_first_block(&with(&[SIGNED])), Some("a partition table"));
        assert_eq!(by_first_block(&with(&[(0, b"GSFS0008")])), None);
        assert_eq!(by_first_block(&[0; BLOCK]), None);
    }
}
