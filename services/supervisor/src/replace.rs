// SPDX-License-Identifier: GPL-2.0-only
//! A BUILT-IN SERVICE STARTED FROM AN IMAGE ON THE DISK, on a development image only (CLAUDE.md 14.1, backlog/fixed/149).
//!
//! `restart <service> with <file>.gsp` has `godspeed-pm` unpack the file to `check::REPLACE_DIR`, and then asks this
//! supervisor (`supcmd::REPLACE`). The image is read whole into memory here and checked as it is read, BEFORE the
//! running service is stopped, so `fs` and `block-driver` can be replaced though the file is on the disk they serve.
//! Only the image changes: the service keeps the built-in's own row, and a file with another contract is refused.
//!
//! **What outlives what.** A boot always starts the image's own services: the record in [`ACTIVE`] is cleared by the
//! first supervisor of a boot. A supervisor RESPAWNED within a boot has lost the images and reads them again; one it
//! cannot read is left running until it next dies, and is then the built-in, said each time.
//!
//! **It falls back by itself.** A replacement that ends itself or faults [`BAD_MAX`] times, each within [`BAD_SECS`]
//! of its start, is given up for the built-in. Being killed does not count: that is not the build's doing.

use core::cell::Cell;
use core::fmt::Write;

use godspeed::{self as gs, memory::Region, ServiceContext};

use crate::check::{self, Text};
use crate::installed::{this_arch, IMAGE_MAX};

include!(concat!(env!("OUT_DIR"), "/contracts.rs"));

const N: usize = CONTRACTS.len();
/// Which services were replaced since this boot, one name a line, for a supervisor respawned within it.
const ACTIVE: &str = "/system/services/godspeed/replace/active";
const ACTIVE_MAX: usize = 1024;
/// How many times in a row a replacement may end on its own, and how soon after its start one counts.
const BAD_MAX: u32 = 3;
const BAD_SECS: i64 = 60;

/// Which image a service is started from.
#[derive(Clone, Copy, PartialEq)]
enum From {
    /// The one it was built with.
    BuiltIn,
    /// The one held here, of this many bytes.
    Held(usize),
    /// It RUNS from a replacement whose image this supervisor does not hold: its next start is the built-in.
    Lost,
}

struct Place {
    from: Cell<From>,
    /// Asked for the first time this service is replaced, and used again for each later build of it: memory is never
    /// given back (10.5).
    image: Option<Region>,
    /// This supervisor has started it from the image it was built with.
    started_own: Cell<bool>,
    since: Cell<i64>,
    bad: Cell<u32>,
}

pub struct Replaced {
    p: [Place; N],
    /// Where the next image is read and checked, then swapped with the service's own place: a file that is refused
    /// leaves the image in use untouched.
    spare: Option<Region>,
    /// The record on the disk is yet to be read (a respawn) or cleared (a boot).
    owed: bool,
    /// Services were already running when this supervisor started, so this is not a boot.
    respawned: bool,
}

fn text(args: core::fmt::Arguments<'_>) -> Text {
    let mut t = Text::new();
    let _ = t.write_fmt(args);
    t
}

fn index(name: &str) -> Option<usize> { CONTRACTS.iter().position(|&(n, _)| n == name) }

impl Replaced {
    pub const fn new() -> Replaced {
        Replaced {
            p: [const { Place { from: Cell::new(From::BuiltIn), image: None, started_own: Cell::new(false),
                                since: Cell::new(0), bad: Cell::new(0) } }; N],
            spare: None, owed: true, respawned: false,
        }
    }

    /// The image to start `name` from, when it is not its own. Asked by every spawn, so it notes the start too.
    pub fn image(&self, ctx: &ServiceContext, name: &str) -> Option<&[u8]> {
        let p = &self.p[index(name)?];
        p.since.set(gs::task::uptime_secs(ctx));
        match (p.from.get(), p.image.as_ref()) {
            (From::Held(len), Some(r)) => return Some(&r.bytes()[..len]),
            (From::BuiltIn, _) => {}
            _ => {
                ctx.log_fmt(format_args!("supervisor: {} is the BUILT-IN again - this supervisor does not hold its replacement", name));
                p.from.set(From::BuiltIn);
            }
        }
        p.started_own.set(true);
        None
    }

    pub fn is(&self, name: &str) -> bool { index(name).is_some_and(|i| self.p[i].from.get() != From::BuiltIn) }

    /// Read and check `name`'s unpacked replacement into the spare, and make it the image `name` starts from.
    pub fn load(&mut self, ctx: &ServiceContext, name: &str) -> Result<(), Text> {
        let i = index(name).ok_or_else(|| text(format_args!(
            "{} is not a built-in service this image can replace", name)))?;
        let arch = this_arch().ok_or_else(|| text(format_args!("this machine's architecture has no package spelling")))?;
        if self.spare.is_none() {
            self.spare = Some(Region::alloc(ctx, IMAGE_MAX).map_err(|e| text(format_args!("no memory to hold an image ({:?})", e)))?);
        }
        let Some(spare) = self.spare.as_mut() else { return Err(text(format_args!("no memory to hold an image"))) };
        let buf = spare.bytes_mut();
        let size = check::built_in(ctx, name, arch, CONTRACTS[i].1, &mut |off, bytes| {
            let o = off as usize;
            let Some(to) = buf.get_mut(o..o + bytes.len()) else { return false };
            to.copy_from_slice(bytes);
            true
        })?;
        let p = &mut self.p[i];
        core::mem::swap(&mut p.image, &mut self.spare);
        p.from.set(From::Held(size as usize));
        p.bad.set(0);
        Ok(())
    }

    /// Start `name` from its own image from now on.
    pub fn forget(&self, name: &str) {
        if let Some(i) = index(name) { self.p[i].from.set(From::BuiltIn); self.p[i].bad.set(0); }
    }

    /// `name` ended, and not by being killed. True when that was once too often, and it is the built-in's turn.
    pub fn ended(&self, ctx: &ServiceContext, name: &str) -> bool {
        let Some(p) = index(name).map(|i| &self.p[i]) else { return false };
        if p.from.get() == From::BuiltIn { return false; }
        let soon = gs::task::uptime_secs(ctx) - p.since.get() < BAD_SECS;
        p.bad.set(if soon { p.bad.get() + 1 } else { 1 });
        if p.bad.get() < BAD_MAX { return false; }
        ctx.log_fmt(format_args!("supervisor: {}'s replacement ended {} times in a row - going back to the BUILT-IN", name, BAD_MAX));
        self.forget(name);
        true
    }

    /// Write which services are replaced, for a supervisor respawned in this boot.
    pub fn record(&self, ctx: &ServiceContext) {
        let (mut b, mut n) = ([0u8; ACTIVE_MAX], 0usize);
        for (i, &(name, _)) in CONTRACTS.iter().enumerate() {
            if self.p[i].from.get() == From::BuiltIn || n + name.len() + 1 > b.len() { continue; }
            b[n..n + name.len()].copy_from_slice(name.as_bytes());
            b[n + name.len()] = b'\n';
            n += name.len() + 1;
        }
        let mut fs = gs::fs::Fs::new(ctx);
        let done = if n == 0 { fs.delete(ACTIVE) } else { fs.write(ACTIVE, &b[..n]) };
        match done {
            Ok(()) | Err(gs::Error::NotFound | gs::Error::NoFilesystem) => {}
            Err(e) => ctx.log_fmt(format_args!(
                "supervisor: {} could not be written ({:?}) - a supervisor that restarts will not know what is replaced", ACTIVE, e)),
        }
    }

    /// `[OK, count, (len, name)*]`.
    pub fn answer(&self, out: &mut [u8]) -> usize {
        let (mut n, mut count) = (2usize, 0u8);
        for (i, &(name, _)) in CONTRACTS.iter().enumerate() {
            if self.p[i].from.get() == From::BuiltIn || n + 1 + name.len() > out.len() { continue; }
            out[n] = name.len() as u8;
            out[n + 1..n + 1 + name.len()].copy_from_slice(name.as_bytes());
            n += 1 + name.len();
            count += 1;
        }
        out[0] = godspeed_sdk::service_context::supcmd::OK;
        out[1] = count;
        n
    }

    /// Whether services were already running when this supervisor started.
    pub fn at_start(&mut self, respawned: bool) { self.respawned = respawned; }

    /// Once, when `fs` answers: read back what the last supervisor of this boot had replaced, or, on a boot, clear the
    /// record a previous boot left. (Recorded, 26.7: a first supervisor that dies before `fs` has answered leaves that
    /// record for its successor, which cannot tell it from this boot's.)
    pub fn settle(&mut self, ctx: &ServiceContext) {
        if !core::mem::take(&mut self.owed) { return; }
        if !self.respawned { return self.record(ctx); }
        let mut b = [0u8; ACTIVE_MAX];
        let n = match gs::fs::Fs::new(ctx).read_into(ACTIVE, &mut b) {
            Ok(n) => n,
            Err(gs::Error::NotFound | gs::Error::NoFilesystem) => return,
            Err(e) => {
                ctx.log_fmt(format_args!("supervisor: {} could not be read ({:?}) - which services run from a replacement is not known", ACTIVE, e));
                return;
            }
        };
        for name in core::str::from_utf8(&b[..n]).unwrap_or("").lines() {
            let Some(i) = index(name) else { continue };
            if self.p[i].from.get() != From::BuiltIn { continue; }
            if self.p[i].started_own.get() {
                ctx.log_fmt(format_args!("supervisor: {} is the BUILT-IN again - it was restarted before its replacement could be read", name));
                continue;
            }
            match self.load(ctx, name) {
                Ok(()) => ctx.log_fmt(format_args!("supervisor: {} still runs from its replacement, read again", name)),
                Err(why) => {
                    self.p[i].from.set(From::Lost);
                    ctx.log_fmt(format_args!("supervisor: {}'s replacement cannot be read again ({}) - its next start is the BUILT-IN", name, why.as_str()));
                }
            }
        }
        self.record(ctx);
    }
}
