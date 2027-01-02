// SPDX-License-Identifier: MIT OR Apache-2.0
//! The part of a drive that a PC starts GodspeedOS from (`backlog/150`): a FAT32 volume of 512 MiB with the boot loader, its menu, and room for two
//! copies of the system.
//!
//! **Every block of it is a function of its number** ([`Volume::block`]), so nothing is laid out in memory and nothing of the volume has to be read to
//! make it or to change it. Each file has a place of its own that no other ever gets. A copy of the system is replaced where it is, while the other one
//! is not touched.
//!
//! It knows no drive and writes nothing: whoever does asks for a block and puts it where it goes. It depends on nothing.

#![deny(unsafe_code)]
#![no_std]

pub mod release;

pub const BLOCK: usize = 512;
/// The blocks of the volume.
pub const BLOCKS: u64 = 512 * 2048;

/// Blocks to a cluster, which is what a FAT counts in.
const CLUSTER: u32 = 8;
const RESERVED: u32 = 32;
/// The blocks of one table, which has four bytes for each cluster.
const TABLE: u32 = 1024;
const DATA: u32 = RESERVED + 2 * TABLE;
const CLUSTERS: u32 = (BLOCKS as u32 - DATA) / CLUSTER;
const END: u32 = 0x0FFF_FFFF;

/// The three folders, a cluster each: `/`, `/EFI` and `/EFI/BOOT`.
const ROOT: u32 = 2;
const EFI: u32 = 3;
const BOOT: u32 = 4;

/// A file of the volume.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum File {
    /// `limine.conf`, which is made here ([`Volume::menu`]).
    Menu,
    /// `EFI/BOOT/BOOTX64.EFI`: the loader, for a PC that starts as UEFI.
    Uefi,
    /// `limine-bios.sys`: its last stage, for one that starts the older way.
    Bios,
    /// `limine-start.bin`: its first ones, which that PC reads from the drive's own blocks and not from here. It is here for the running system to put
    /// on another drive.
    Start,
    /// `kernel-a.elf` and `kernel-b.elf`: a copy of the system each.
    Copy(Which),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which { A, B }

const FILES: [File; 6] = [File::Menu, File::Uefi, File::Bios, File::Start, File::Copy(Which::A), File::Copy(Which::B)];

impl File {
    /// Its first cluster and how many it may have.
    const fn place(self) -> (u32, u32) {
        match self {
            File::Menu => (5, 1),
            File::Start => (8, 16),
            File::Uefi => (256, 512),
            File::Bios => (768, 512),
            File::Copy(Which::A) => (1280, 32768),
            File::Copy(Which::B) => (1280 + 32768, 32768),
        }
    }

    /// The most bytes it may have.
    pub const fn most(self) -> u32 { self.place().1 * CLUSTER * BLOCK as u32 }

    /// The block of the volume its first byte is in. The rest follow in order.
    pub const fn first(self) -> u64 { (DATA + (self.place().0 - 2) * CLUSTER) as u64 }
}

/// The name of a version, as it is in the menu: letters, digits, and `.`, `-` and `+`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Version { text: [u8; 32], len: u8 }

impl Version {
    /// `None` for one that is empty, longer than 32 bytes, or has anything else in it, which the loader could take for a line of its own.
    pub fn new(s: &str) -> Option<Version> {
        let b = s.as_bytes();
        if b.is_empty() || b.len() > 32 || !b.iter().all(|c| c.is_ascii_alphanumeric() || b".-+".contains(c)) { return None; }
        let mut text = [0; 32];
        text[..b.len()].copy_from_slice(b);
        Some(Version { text, len: b.len() as u8 })
    }
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.text[..self.len as usize]).unwrap_or("") }
}

/// The version that a menu starts first, or `None` when the block is no menu of ours.
pub fn first_in(menu: &[u8; BLOCK]) -> Option<Version> { versions_in(menu)[0] }

/// The versions in a menu, the one that starts first; none when the block is no menu of ours.
pub fn versions_in(menu: &[u8; BLOCK]) -> [Option<Version>; 2] {
    let mut out = [None; 2];
    if !menu.starts_with(b"timeout: 3\n\n/GodspeedOS ") { return out; }
    let found = core::str::from_utf8(menu).unwrap_or("").lines().filter_map(|l| Version::new(l.strip_prefix("/GodspeedOS ")?.split_once(' ')?.0));
    for (to, v) in out.iter_mut().zip(found) { *to = Some(v); }
    out
}

/// A copy of the system: its version and the bytes of its file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct System { pub version: Version, pub bytes: u32 }

/// What the volume holds.
#[derive(Clone, Copy, Debug)]
pub struct Volume {
    /// The volume's first block on the drive, which the loader's own table repeats.
    first: u32,
    /// The volume's own number. It only has to differ from other drives'.
    id: u32,
    uefi: u32,
    bios: u32,
    start: u32,
    a: Option<System>,
    b: Option<System>,
    starts: Which,
}

/// What a block of the volume holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Holds {
    /// What was put in the buffer.
    Made,
    /// The bytes of this file from here on, as many as it has left, and zeros after them.
    Of(File, u32),
    /// Nothing that anything refers to.
    Nothing,
}

impl Volume {
    /// `None` when a file has no bytes or more than its place has, or the copy that starts is not there.
    /// `uefi`, `bios` and `start` are the lengths of the loader's files.
    pub fn new(first: u32, id: u32, [uefi, bios, start]: [u32; 3], a: Option<System>, b: Option<System>, starts: Which) -> Option<Volume> {
        let fits = |f: File, n: u32| n > 0 && n <= f.most();
        let copy = |w, s: Option<System>| s.map_or(true, |s| fits(File::Copy(w), s.bytes));
        let v = Volume { first, id, uefi, bios, start, a, b, starts };
        (fits(File::Uefi, uefi) && fits(File::Bios, bios) && fits(File::Start, start) && copy(Which::A, a) && copy(Which::B, b) && v.copy(starts).is_some()
            && first.checked_add(BLOCKS as u32).is_some()).then_some(v)
    }

    /// The volume that is on a drive, from the blocks of it that `read` gives; four are asked for. `None` when one could not be read, or when it is not
    /// one of these: what was understood is made again, and has to be what is there to the last byte. So a volume that somebody else changed, or that a
    /// newer system made in another way, is not taken for one whose copy can be replaced.
    ///
    /// A copy that is in the folder and not in the menu is none: that is how one is while it is being replaced.
    pub fn read(mut read: impl FnMut(u64) -> Option<[u8; BLOCK]>) -> Option<Volume> {
        let folder = |c: u32| (DATA + (c - 2) * CLUSTER) as u64;
        let (head, root, boot, menu) = (read(0)?, read(folder(ROOT))?, read(folder(BOOT))?, read(File::Menu.first())?);
        let u32_at = |b: &[u8], at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let bytes = |b: &[u8; BLOCK], short: &[u8; 11]| b.chunks_exact(32).find(|e| e[..11] == *short && e[11] == 0x20).map_or(0, |e| u32_at(e, 28));
        let (mut a, mut b, mut starts) = (None, None, None);
        for line in core::str::from_utf8(&menu).ok()?.lines() {
            let Some(rest) = line.strip_prefix("/GodspeedOS ") else { continue };
            let (version, which) = rest.split_once(' ')?;
            let (w, short, to) = match which { "(A)" => (Which::A, b"KERNEL-AELF", &mut a), "(B)" => (Which::B, b"KERNEL-BELF", &mut b), _ => return None };
            *to = Some(System { version: Version::new(version)?, bytes: bytes(&root, short) });
            starts = starts.or(Some(w));
        }
        let lens = [bytes(&boot, b"BOOTX64 EFI"), bytes(&root, b"LIMINE~2SYS"), bytes(&root, b"LIMINE~3BIN")];
        let v = Volume::new(u32_at(&head, 28), u32_at(&head, 67), lens, a, b, starts?)?;
        // The folder says nothing of a version, so any will do for one that only it has.
        let any = |short| Some(System { version: v.copy(v.starts)?.version, bytes: bytes(&root, short) }).filter(|s| s.bytes > 0);
        let in_folder = Volume { a: a.or(any(b"KERNEL-AELF")), b: b.or(any(b"KERNEL-BELF")), ..v };
        let mut made = [0; BLOCK];
        for (at, is, of) in [(0, &head, &v), (folder(ROOT), &root, &in_folder), (folder(BOOT), &boot, &v), (File::Menu.first(), &menu, &v)] {
            of.block(at, &mut made);
            if made != *is { return None; }
        }
        Some(v)
    }

    /// This volume with copy `w` replaced, or taken off with `None`, and `starts` the one that starts. `None` when that is no volume: a copy that is too
    /// large, or a start from one that is not there.
    pub fn with(&self, w: Which, system: Option<System>, starts: Which) -> Option<Volume> {
        let (a, b) = match w { Which::A => (system, self.b), Which::B => (self.a, system) };
        Volume::new(self.first, self.id, [self.uefi, self.bios, self.start], a, b, starts)
    }

    pub fn copy(&self, w: Which) -> Option<System> { match w { Which::A => self.a, Which::B => self.b } }
    pub fn starts(&self) -> Which { self.starts }

    /// How many blocks it takes to write it, the menu's and its first among them.
    pub fn written(&self) -> u32 {
        let files: u32 = FILES.iter().map(|f| self.bytes(*f).div_ceil(BLOCK as u32)).sum();
        // The blocks before the tables that are made, and the tables; three folders, whose eight blocks are each made.
        6 + 2 * TABLE + 3 * CLUSTER + files
    }

    /// How long a file is.
    pub fn size(&self, f: File) -> u32 { self.bytes(f) }

    fn bytes(&self, f: File) -> u32 {
        match f {
            File::Menu => BLOCK as u32,
            File::Uefi => self.uefi,
            File::Bios => self.bios,
            File::Start => self.start,
            File::Copy(w) => self.copy(w).map_or(0, |s| s.bytes),
        }
    }

    /// The loader's menu. It is one block and always a whole one, with empty lines after the last, so that no change of it is a change of its length,
    /// which is in another block: it is changed whole or not at all. The copy that starts is the first line, and the other can be chosen at the machine
    /// for a few seconds, which is the way back from one that does not work.
    pub fn menu(&self, out: &mut [u8; BLOCK]) {
        *out = [b'\n'; BLOCK];
        let mut n = 0;
        let mut say = |s: &str| { out[n..n + s.len()].copy_from_slice(s.as_bytes()); n += s.len(); };
        say("timeout: 3\n");
        let other = match self.starts { Which::A => Which::B, Which::B => Which::A };
        for w in [self.starts, other] {
            let Some(s) = self.copy(w) else { continue };
            say("\n/GodspeedOS ");
            say(s.version.as_str());
            say(match w { Which::A => " (A)\nprotocol: limine\npath: boot():/kernel-a.elf\n", Which::B => " (B)\nprotocol: limine\npath: boot():/kernel-b.elf\n" });
            // The loader's own files, which the system is handed so that it can put them on another drive.
            say("module_path: boot():/EFI/BOOT/BOOTX64.EFI\nmodule_path: boot():/limine-bios.sys\nmodule_path: boot():/limine-start.bin\n");
        }
    }

    /// Block `at` of the volume, which `out` gets when it is [`Holds::Made`].
    pub fn block(&self, at: u64, out: &mut [u8; BLOCK]) -> Holds {
        *out = [0; BLOCK];
        if at >= BLOCKS { return Holds::Nothing; }
        let at = at as u32;
        match at {
            0 | 6 => self.head(out),
            1 | 7 => {
                put(out, 0, b"RRaA");
                put(out, 484, b"rrAa");
                put(out, 488, &[0xFF; 8]); // how many are free, and where to look: not known, as is allowed
                put(out, 510, &[0x55, 0xAA]);
            }
            2..=31 => if at != 2 && at != 8 { return Holds::Nothing } else { put(out, 510, &[0x55, 0xAA]) },
            RESERVED..=0x81F => {
                let from = (at - RESERVED) % TABLE * 128;
                for k in 0..128 { put(out, k as usize * 4, &self.next(from + k).to_le_bytes()); }
            }
            _ => {
                let (cluster, within) = ((at - DATA) / CLUSTER + 2, (at - DATA) % CLUSTER);
                if cluster <= BOOT {
                    if within == 0 { self.folder(cluster, out); }
                    return Holds::Made;
                }
                for f in FILES {
                    let (first, most) = f.place();
                    if !(first..first + most).contains(&cluster) { continue; }
                    let byte = ((cluster - first) * CLUSTER + within) * BLOCK as u32;
                    if byte >= self.bytes(f) { return Holds::Nothing; }
                    if f != File::Menu { return Holds::Of(f, byte); }
                    self.menu(out);
                    return Holds::Made;
                }
                return Holds::Nothing;
            }
        }
        Holds::Made
    }

    /// The blocks to write anew when a copy of the system, or which one starts, has changed: the two tables' for that copy, the folder and the menu. The
    /// copy's own bytes go first, and these after them in this order, so a stop anywhere leaves the other copy as it was. The menu goes alone before all
    /// of it, without the copy ([`with`](Self::with)), so that one which is half written is never offered.
    pub fn changed(w: Which) -> impl Iterator<Item = u64> {
        let (first, most) = File::Copy(w).place();
        let (from, to) = (first / 128, (first + most - 1) / 128);
        let table = move |t: u32| (from..=to).map(move |k| (RESERVED + t * TABLE + k) as u64);
        table(0).chain(table(1)).chain([(DATA + (ROOT - 2) * CLUSTER) as u64, File::Menu.first()])
    }

    /// What the table says of a cluster: the one after it, the end, or 0 for free.
    fn next(&self, c: u32) -> u32 {
        match c {
            0 => return 0x0FFF_FFF8,
            1 | ROOT | EFI | BOOT => return END,
            _ => {}
        }
        for f in FILES {
            let (first, _) = f.place();
            let used = self.bytes(f).div_ceil(CLUSTER * BLOCK as u32);
            if used > 0 && (first..first + used).contains(&c) { return if c + 1 == first + used { END } else { c + 1 }; }
        }
        0
    }

    fn head(&self, out: &mut [u8; BLOCK]) {
        put(out, 0, &[0xEB, 0x58, 0x90]);
        put(out, 3, b"GODSPEED");
        put(out, 11, &(BLOCK as u16).to_le_bytes());
        out[13] = CLUSTER as u8;
        put(out, 14, &(RESERVED as u16).to_le_bytes());
        out[16] = 2;
        out[21] = 0xF8;
        put(out, 24, &[63, 0, 255, 0]);
        put(out, 28, &self.first.to_le_bytes());
        put(out, 32, &(BLOCKS as u32).to_le_bytes());
        put(out, 36, &TABLE.to_le_bytes());
        put(out, 44, &ROOT.to_le_bytes());
        put(out, 48, &[1, 0, 6, 0]);
        put(out, 64, &[0x80, 0, 0x29]);
        put(out, 67, &self.id.to_le_bytes());
        put(out, 71, b"GODSPEED_OSFAT32   ");
        put(out, 510, &[0x55, 0xAA]);
    }

    fn folder(&self, cluster: u32, out: &mut [u8; BLOCK]) {
        let mut to = Entries { out, n: 0 };
        match cluster {
            ROOT => {
                to.entry(b"GODSPEED_OS", 0x08, 0, 0);
                to.entry(b"EFI        ", 0x10, EFI, 0);
                to.long("limine.conf", b"LIMINE~1CON", File::Menu, self.bytes(File::Menu));
                to.long("limine-bios.sys", b"LIMINE~2SYS", File::Bios, self.bios);
                to.long("limine-start.bin", b"LIMINE~3BIN", File::Start, self.start);
                for (w, short) in [(Which::A, b"KERNEL-AELF"), (Which::B, b"KERNEL-BELF")] {
                    let f = File::Copy(w);
                    if self.copy(w).is_some() { to.entry(short, 0x20, f.place().0, self.bytes(f)); }
                }
            }
            EFI => {
                to.entry(b".          ", 0x10, EFI, 0);
                to.entry(b"..         ", 0x10, 0, 0);
                to.entry(b"BOOT       ", 0x10, BOOT, 0);
            }
            _ => {
                to.entry(b".          ", 0x10, BOOT, 0);
                to.entry(b"..         ", 0x10, EFI, 0);
                to.entry(b"BOOTX64 EFI", 0x20, File::Uefi.place().0, self.uefi);
            }
        }
    }
}

fn put(b: &mut [u8], at: usize, v: &[u8]) { b[at..at + v.len()].copy_from_slice(v); }

/// A folder's entries, of 32 bytes each. All of a folder is in its first block, which has room for 16.
struct Entries<'a> { out: &'a mut [u8; BLOCK], n: usize }

impl Entries<'_> {
    fn next(&mut self) -> &mut [u8] { self.n += 1; &mut self.out[self.n * 32 - 32..self.n * 32] }

    fn entry(&mut self, short: &[u8; 11], kind: u8, cluster: u32, bytes: u32) {
        let e = self.next();
        put(e, 0, short);
        e[11] = kind;
        // 1 January 2027: a date has to be there, and the day it was written is not known here.
        for at in [16, 18, 24] { put(e, at, &((47u16 << 9) | (1 << 5) | 1).to_le_bytes()); }
        put(e, 20, &((cluster >> 16) as u16).to_le_bytes());
        put(e, 26, &(cluster as u16).to_le_bytes());
        put(e, 28, &bytes.to_le_bytes());
    }

    /// A name the older kind has no room for: in pieces of 13 letters before its entry, the last piece first.
    fn long(&mut self, name: &str, short: &[u8; 11], f: File, bytes: u32) {
        let sum = short.iter().fold(0u8, |s, c| s.rotate_right(1).wrapping_add(*c));
        let (b, pieces) = (name.as_bytes(), name.len().div_ceil(13));
        for p in (0..pieces).rev() {
            let e = self.next();
            e[0] = (p + 1) as u8 | if p + 1 == pieces { 0x40 } else { 0 };
            e[11] = 0x0F;
            e[13] = sum;
            for (k, at) in (1..11).step_by(2).chain((14..26).step_by(2)).chain((28..32).step_by(2)).enumerate() {
                let i = p * 13 + k;
                let c = if i < b.len() { b[i] as u16 } else if i == b.len() { 0 } else { 0xFFFF };
                put(e, at, &c.to_le_bytes());
            }
        }
        self.entry(short, 0x20, f.place().0, bytes);
    }
}

const _: () = assert!(DATA == 0x820 && (CLUSTERS + 2).div_ceil(128) <= TABLE && CLUSTERS >= 65525
    && File::Copy(Which::B).place().0 + File::Copy(Which::B).place().1 <= CLUSTERS + 2);
