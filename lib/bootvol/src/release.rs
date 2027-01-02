// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a release of the system says of itself: the signed text in an OS `.gsp` (`os upgrade`, `backlog/150`).
//!
//! There is one way to write it ([`Release::write`]), and only that is read: a text is understood, written again, and has to be the same to the last
//! byte. So what was signed is exactly what is acted on, with no second reading of it anywhere.

use super::Version;
use core::fmt::{self, Write};

/// The three entries of an OS `.gsp`, in this order.
pub const MANIFEST: &str = "system/manifest.toml";
pub const SIGNATURE: &str = "system/manifest.sig";
pub const IMAGE: &str = "system/system.elf";

/// The most bytes the text can have.
pub const MOST: usize = 256;

/// The machines there are systems for: as a release names them, and the number that the file of a system has for its own.
const ARCHES: [(&str, u16); 4] = [("x86_64", 62), ("aarch64", 183), ("armv7a", 40), ("riscv64", 243)];

/// The machine that a system is for, by the first 20 bytes of its file (ELF's `e_machine`).
pub fn arch_of(file: &[u8]) -> Option<&'static str> {
    let n = u16::from_le_bytes([*file.get(18)?, *file.get(19)?]);
    ARCHES.into_iter().find(|a| file.starts_with(b"\x7fELF") && a.1 == n).map(|a| a.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Release { pub version: Version, pub arch: &'static str, pub bytes: u32, pub digest: [u8; 32] }

impl Release {
    /// The text. It is an error only when `out` has no room.
    pub fn write(&self, out: &mut impl Write) -> fmt::Result {
        write!(out, "format = 1\n\n[system]\nversion = \"{}\"\narch = \"{}\"\nsize = {}\ndigest = \"sha256:", self.version.as_str(), self.arch, self.bytes)?;
        for b in self.digest { write!(out, "{b:02x}")?; }
        out.write_str("\"\n")
    }

    /// `None` for anything but what [`write`](Self::write) makes.
    pub fn parse(text: &str) -> Option<Release> {
        let rest = text.strip_prefix("format = 1\n\n[system]\nversion = \"")?;
        let (version, rest) = rest.split_once("\"\narch = \"")?;
        let (arch, rest) = rest.split_once("\"\nsize = ")?;
        let (bytes, rest) = rest.split_once("\ndigest = \"sha256:")?;
        let hex = rest.strip_suffix("\"\n")?.as_bytes();
        if hex.len() != 64 { return None; }
        let mut digest = [0; 32];
        for (to, two) in digest.iter_mut().zip(hex.chunks_exact(2)) {
            let d = |c: u8| (c as char).to_digit(16);
            *to = (d(two[0])? * 16 + d(two[1])?) as u8;
        }
        let r = Release { version: Version::new(version)?, arch: ARCHES.into_iter().find(|a| a.0 == arch)?.0, bytes: bytes.parse().ok()?, digest };
        let mut same = Same(text.as_bytes());
        (r.bytes > 0 && r.write(&mut same).is_ok() && same.0.is_empty()).then_some(r)
    }
}

/// The beginning of an OS `.gsp`: its two texts, and where in the file the system begins and how long the file says it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Opened<'a> { pub manifest: &'a str, pub signature: &'a str, pub at: u64, pub size: u64 }

/// Reads the beginning of a file, which may be anything at all: nobody has vouched for it yet. `None` when it does not hold the three entries, in order,
/// with the first two whole.
pub fn open(b: &[u8]) -> Option<Opened<'_>> {
    /// The line that `b` begins with, and what follows it.
    fn line(b: &[u8]) -> Option<(&str, &[u8])> {
        let n = b.iter().take(128).position(|c| *c == b'\n')?;
        Some((core::str::from_utf8(b.get(..n)?).ok()?, b.get(n + 1..)?))
    }
    fn entry<'a>(b: &'a [u8], name: &str) -> Option<(u64, &'a [u8])> {
        let (l, rest) = line(b)?;
        let (size, path) = l.strip_prefix("entry ")?.split_once(' ')?;
        (path == name && size.bytes().all(|c| c.is_ascii_digit())).then_some((size.parse().ok()?, rest))
    }
    /// An entry's text, and what follows the end of line after it.
    fn text<'a>(b: &'a [u8], name: &str) -> Option<(&'a str, &'a [u8])> {
        let (size, rest) = entry(b, name)?;
        let n = usize::try_from(size).ok().filter(|n| *n <= 512)?;
        Some((core::str::from_utf8(rest.get(..n)?).ok()?, rest.get(n..)?.strip_prefix(b"\n")?))
    }
    let (head, rest) = line(b)?;
    if head != "godspeed-package-file 1" { return None; }
    let (manifest, rest) = text(rest, MANIFEST)?;
    let (signature, rest) = text(rest, SIGNATURE)?;
    let (size, rest) = entry(rest, IMAGE)?;
    Some(Opened { manifest, signature, at: (b.len() - rest.len()) as u64, size })
}

/// Takes what is written only while it is this text.
struct Same<'a>(&'a [u8]);
impl Write for Same<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result { self.0 = self.0.strip_prefix(s.as_bytes()).ok_or(fmt::Error)?; Ok(()) }
}

/// Is `new` an older release than `old`? Only the three numbers before a `-` or `+` are asked: two builds of one release are neither older nor newer,
/// since the commit in their names says nothing of order. A version that is not three numbers is not older than anything, and nothing than it.
pub fn is_older(new: &Version, old: &Version) -> bool {
    let of = |v: &Version| {
        let mut n = v.as_str().split(['-', '+']).next()?.split('.').map(|p| p.parse::<u32>().ok());
        let three = (n.next()??, n.next()??, n.next()??);
        n.next().is_none().then_some(three)
    };
    matches!((of(new), of(old)), (Some(n), Some(o)) if n < o)
}
