// SPDX-License-Identifier: MIT OR Apache-2.0
//! The files on a drive that a package reads: `dir disc:`, `read usb:notes.txt`, `copy`.
//!
//! `fs` reads the machine's own file system. How another system lays out its files is known to a package (`docs/drives.md`), and every program asks it the
//! questions it would ask `fs`, through [`gs::fs`](crate::fs). Here those questions are taken apart and answered, so a package says only how to find a file
//! on its drive, list a folder and read.
//!
//! ```ignore
//! loop {
//!     let r = Request::of(&ctx, ipc::recv(&ctx));
//!     let Some(to) = r.reply else { continue };
//!     let mut out = [0u8; drive::ANSWER_MAX];
//!     let n = drive::answer(r.msg.payload_bytes(), &mut files, &mut out);
//!     let _ = ipc::reply(&ctx, to, &Message::from_bytes(&out[..n]));
//! }
//! ```
//!
//! **Nothing here writes.** Every question that would change the drive is refused with a reason.

use crate::fs::{IO_CHUNK, OP_LIST_DIR, OP_READ_AT, OP_STAT_FILE, PATH_MAX};

/// Room for any answer.
pub const ANSWER_MAX: usize = 4096;

/// A file or a folder.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct Item {
    /// Bytes in a file. What a folder has here is not passed on.
    pub size: u64,
    /// `true` for a folder.
    pub is_dir: bool,
    /// When it was last changed, in seconds since 1970, or 0 where the drive does not say.
    pub mtime: u32,
}

/// Why there is no answer.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum No {
    /// There is no such file or folder.
    NotFound,
    /// Anything else, in words for a person, which [`Fs::reason`](crate::fs::Fs::reason) gives to whoever asked.
    Because(&'static str),
}

/// What a package knows of its drive. A path is from the top of the drive, without the drive's name and without a `/` before it: `photos/a.jpg`, and nothing
/// for the top itself.
pub trait Files {
    /// What is at `path`.
    fn find(&mut self, path: &str) -> Result<Item, No>;
    /// Call `each` for every name in the folder `path`, in an order that stays the same, until it says `false`.
    fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, Item) -> bool) -> Result<(), No>;
    /// Read the file `path` from `offset` on into `to`, and say how much there was. Less than `to` holds means the file ended.
    fn read(&mut self, path: &str, offset: u64, to: &mut [u8]) -> Result<usize, No>;
}

/// Answer one question about files. The answer is `out[..n]`, for the `n` returned.
pub fn answer(asked: &[u8], files: &mut impl Files, out: &mut [u8; ANSWER_MAX]) -> usize {
    // A question is `[tag, op, length, path, rest]`, and an answer `[tag, status, rest]`.
    out[0] = asked.first().copied().unwrap_or(0);
    let (status, n) = match say(asked, files, &mut out[2..]) {
        Ok(n) => (crate::fs::OK, n),
        Err(No::NotFound) => (crate::fs::NOT_FOUND, 0),
        Err(No::Because(why)) => {
            let n = why.len().min(crate::fs::REASON_MAX);
            out[2..2 + n].copy_from_slice(&why.as_bytes()[..n]);
            (crate::fs::ERR, n)
        }
    };
    out[1] = status;
    2 + n
}

fn say(asked: &[u8], files: &mut impl Files, out: &mut [u8]) -> Result<usize, No> {
    const SHORT: No = No::Because("the question was cut short");
    let (Some(&op), Some(&len)) = (asked.get(1), asked.get(2)) else { return Err(SHORT) };
    let path = asked.get(3..3 + len as usize).ok_or(SHORT)?;
    let rest = &asked[3 + len as usize..];
    if !matches!(op, OP_STAT_FILE | OP_LIST_DIR | OP_READ_AT) { return Err(No::Because("this drive can only be read")); }
    let path = core::str::from_utf8(path).ok().filter(|p| p.len() <= PATH_MAX).ok_or(No::NotFound)?;
    // Everybody's path names the drive first: `disc:folder/file`.
    let path = path.split_once(':').map_or(path, |(_, p)| p).trim_start_matches('/');
    match op {
        OP_STAT_FILE => {
            // `[is there, bytes, folder]`: what is not there is an answer too, as it is from `fs`.
            let (there, size, dir) = match files.find(path) {
                Ok(f) => (1, if f.is_dir { 0 } else { f.size }, f.is_dir),
                Err(No::NotFound) => (0, 0, false),
                Err(no) => return Err(no),
            };
            out[0] = there;
            out[1..9].copy_from_slice(&size.to_le_bytes());
            out[9] = dir as u8;
            Ok(10)
        }
        OP_LIST_DIR => {
            let skip = rest.get(..4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
            // `[how many, more, where to go on]`, then for each `[length, name, folder, size, time, sealed]`.
            let (mut n, mut seen, mut count, mut more) = (6, 0u32, 0u8, false);
            files.list(path, &mut |name, f| {
                if seen < skip { seen += 1; return true; }
                let Ok(len) = u8::try_from(name.len()) else { seen += 1; return true };
                if n + 15 + name.len() > out.len() || count == u8::MAX { more = true; return false; }
                out[n] = len;
                out[n + 1..n + 1 + name.len()].copy_from_slice(name.as_bytes());
                n += 1 + name.len();
                out[n] = f.is_dir as u8;
                out[n + 1..n + 9].copy_from_slice(&(if f.is_dir { 0 } else { f.size }).to_le_bytes());
                out[n + 9..n + 13].copy_from_slice(&f.mtime.to_le_bytes());
                out[n + 13] = 1; // sealed: it cannot be changed from here
                n += 14;
                (seen, count) = (seen + 1, count + 1);
                true
            })?;
            (out[0], out[1]) = (count, more as u8);
            out[2..6].copy_from_slice(&seen.to_le_bytes());
            Ok(n)
        }
        _ => {
            let (Some(offset), Some(want)) = (rest.get(..8), rest.get(8..12)) else { return Err(SHORT) };
            let offset = u64::from_le_bytes(offset.try_into().map_err(|_| SHORT)?);
            let want = (u32::from_le_bytes(want.try_into().map_err(|_| SHORT)?) as usize).min(IO_CHUNK);
            let got = files.read(path, offset, &mut out[4..4 + want])?.min(want);
            out[..4].copy_from_slice(&(got as u32).to_le_bytes());
            Ok(4 + got)
        }
    }
}
