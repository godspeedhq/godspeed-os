// SPDX-License-Identifier: MIT OR Apache-2.0
//! A program's own settings, kept over a restart: one small text file, and no other way to the disk.
//!
//! An installed driver or service that says `settings = true` in its contract is given a capability to
//! `/system/services/<publisher>/<name>/settings`, and to nothing else (`backlog/fixed/254`). It cannot name another file with it.
//!
//! ```ignore
//! let mut kept = gs::settings::Settings::new(&ctx);
//! loop {
//!     let r = Request::of(&ctx, ipc::recv(&ctx));
//!     match kept.given(&r) {
//!         Given::No => {}
//!         Given::Again => continue,
//!         Given::First => {
//!             let mut buf = [0u8; gs::settings::MAX];
//!             if let Ok(text) = kept.read(&mut buf) { level = parse(text); }
//!             continue;
//!         }
//!     }
//!     // ... serve `r`, and after a change:
//!     let saved = kept.write("level 40\n").is_ok();
//! }
//! ```
//!
//! **It comes as a message, so nothing waits for the disk.** A program starts with its defaults, and is given the file a moment later. With no disk it is
//! never given one: every write then fails, and the program should say "not saved" and carry on. When `fs` is started again the old capability is dead, and
//! the program is given the file once more ([`Given::Again`]); it goes on with what it holds.
//!
//! **Why it is checked.** Anybody who can send to a program could send it a file of their own. So the supervisor gives each start a key that only it, `fs`
//! and the program know, and [`Settings::given`] takes only a file that comes with it. After [`WRONG_MAX`] wrong ones none is taken.
//!
//! **What a power cut can do.** The file is one block and is written in place. Cut in the middle of a write, it reads back as damaged, and [`Settings::read`]
//! says so; the next write mends it.

use godspeed_sdk::service_context::ServiceContext;

use crate::cap::{self, Cap, READ, WRITE};
use crate::error::{from_fs_status, Error};
use crate::ipc::Request;

/// The most text the file holds.
pub const MAX: usize = 508;
/// Files with a wrong key that are refused before no more are looked at.
pub const WRONG_MAX: u32 = 3;

/// What `fs` sends with the file: this, then the key (u32 LE).
const GIVEN: &[u8; 8] = b"GSETTNG1";
const FOP_READ: u8 = 1;
const FOP_WRITE: u8 = 2;
/// How long the file may take. A program that serves others should not stand still for longer.
const SECS: i64 = 2;

/// What [`Settings::given`] made of a message.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// It is an ordinary message.
    No,
    /// It is this program's settings file, the first since it started: read it, and do what it says.
    First,
    /// It is the file once more, because `fs` was started again. There is nothing to do.
    Again,
}

/// A program's settings file, or the place for it until it is given.
pub struct Settings<'c> {
    ctx: &'c ServiceContext,
    file: Option<Cap>,
    had: bool,
    wrong: u32,
    tag: u8,
}

impl<'c> Settings<'c> {
    pub fn new(ctx: &'c ServiceContext) -> Settings<'c> {
        Settings { ctx, file: None, had: false, wrong: 0, tag: 0 }
    }

    /// Is `r` the settings file being given? Ask of every message, before anything else is done with it.
    pub fn given(&mut self, r: &Request) -> Given {
        let p = r.msg.payload_bytes();
        // `[tag, status, GIVEN, key]`: `fs` answers an open, and repeats what the supervisor put in it.
        if p.len() != 14 || &p[2..10] != GIVEN { return Given::No; }
        let Some(file) = r.reply else { return Given::No };
        let mode = self.ctx.probe_mode();
        if mode & crate::handover::KEYED == 0 || self.wrong >= WRONG_MAX { return Given::No; }
        if u32::from_le_bytes([p[10], p[11], p[12], p[13]]) != mode & crate::handover::KEY_MASK {
            self.wrong += 1;
            self.ctx.log_fmt(format_args!("settings: a file with the wrong key - refused ({} of {})", self.wrong, WRONG_MAX));
            return Given::No;
        }
        self.drop_file();
        self.file = Some(file);
        if core::mem::replace(&mut self.had, true) { Given::Again } else { Given::First }
    }

    /// The settings as text, without the blanks the file is filled up with. Empty when nothing was ever saved.
    ///
    /// # Errors
    /// [`Error::Unreachable`] when no file was given, or `fs` is gone. [`Error::Malformed`] when it is not text. A read changes nothing.
    pub fn read<'b>(&mut self, buf: &'b mut [u8; MAX]) -> Result<&'b str, Error> {
        let mut req = [0u8; 14];
        req[1] = FOP_READ;
        req[10..14].copy_from_slice(&(MAX as u32).to_le_bytes());
        let mut said = [0u8; 6 + MAX];
        let len = self.ask(READ, &mut req, &mut said)?;
        if len < 6 { return Err(Error::Malformed); }
        let n = u32::from_le_bytes([said[2], said[3], said[4], said[5]]) as usize;
        if n > MAX || 6 + n > len { return Err(Error::Malformed); }
        buf[..n].copy_from_slice(&said[6..6 + n]);
        core::str::from_utf8(&buf[..n]).map(str::trim_end).map_err(|_| Error::Malformed)
    }

    /// Replace the settings with `text`, all of them.
    ///
    /// # Errors
    /// Any error means that they are not saved, or may not be, and the program should say so. [`Error::InvalidInput`] is more than [`MAX`] bytes, and
    /// [`Error::Unreachable`] no file to write.
    pub fn write(&mut self, text: &str) -> Result<(), Error> {
        if text.len() > MAX { return Err(Error::InvalidInput); }
        // `[tag, op, offset, text]`, the text filled up with blanks to the whole block.
        let mut req = [b' '; 10 + MAX];
        req[..10].fill(0);
        req[1] = FOP_WRITE;
        req[10..10 + text.len()].copy_from_slice(text.as_bytes());
        let mut said = [0u8; 10 + MAX];
        self.ask(WRITE, &mut req, &mut said).map(|_| ())
    }

    /// Ask `fs` through the file. The answer goes in `said`; its length comes back once its tag and its status are good.
    fn ask(&mut self, right: u8, req: &mut [u8], said: &mut [u8]) -> Result<usize, Error> {
        let file = self.file.ok_or(Error::Unreachable)?;
        self.tag = self.tag.wrapping_add(1);
        req[0] = self.tag;
        let len = match crate::attach::invoke(self.ctx, file, right, req, said, &[], &mut [], SECS) {
            Ok((len, _)) => len,
            Err(e) => {
                // Finished: `fs` is gone, or was started again and knows this file no more.
                if matches!(e, Error::Unreachable | Error::PeerDied | Error::Revoked) { self.drop_file(); }
                return Err(e);
            }
        };
        if len < 2 || said[0] != self.tag { return Err(Error::Malformed); }
        from_fs_status(said[1])?;
        Ok(len)
    }

    fn drop_file(&mut self) {
        if let Some(c) = self.file.take() { cap::remove(self.ctx, c); }
    }
}

/// THE SUPERVISOR'S HALF: have `fs` give the settings file at `path` to `program`, which was started with `key`. The file is made when it is not there.
/// `fs` sends it to the program by itself, so `Ok` means that it was asked for.
///
/// It gives away nothing the caller has not got: it takes a send capability to `fs`, which reaches every file, and one to the program.
///
/// # Errors
/// Nothing was given, and asking again is safe. [`Error::InvalidInput`] is a file longer than [`MAX`], which is left as it is.
pub fn give(ctx: &ServiceContext, path: &str, program: &str, key: u32) -> Result<(), Error> {
    let mut fs = crate::fs::Fs::new(ctx).patience_secs(1);
    if !fs.exists(path)? {
        if let Some((dir, _)) = path.rsplit_once('/') { fs.create_dir_all(dir)?; }
        fs.write(path, &[b' '; MAX])?;
    } else {
        // Always one whole block: a file does not grow when it is written through its capability.
        let size = fs.stat(path)?.size;
        if size > MAX as u64 { return Err(Error::InvalidInput); }
        if size < MAX as u64 {
            let mut all = [b' '; MAX];
            fs.read_into(path, &mut all)?;
            fs.write(path, &all)?;
        }
    }
    let to = cap::acquire_grantable(ctx, program)?;
    let mut note = [0u8; 12];
    note[..8].copy_from_slice(GIVEN);
    note[8..].copy_from_slice(&key.to_le_bytes());
    let asked = fs.open_for(path.as_bytes(), READ | WRITE, to, &note);
    if asked.is_err() { cap::remove(ctx, to); }
    asked
}
