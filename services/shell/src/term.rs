// SPDX-License-Identifier: Apache-2.0
//! Where this shell's output goes and its keys come from: this machine's console, or, for `remote-shell`, the
//! service that holds the connection to another machine (`backlog/148`). Every line the shell prints and every key
//! it reads passes through here, so the two differ in this file alone.
//!
//! The functions take a [`ShellCtx`], never a bare `ServiceContext`: which session it is belongs to the shell's
//! own state, and the type says so at each call.

use core::cell::{Cell, RefCell};
use core::fmt::Write;

use godspeed_remotecmd as wire;

use crate::{gs, ShellCtx, TypeAhead, CAP_MAX};

/// The mode the supervisor starts `remote-shell` in (its row in the spawn table).
pub const MODE_REMOTE: u32 = 1;

const REMOTE: &str = "remote";
/// How long one request waits at `remote` for a login or a key before the shell asks again.
const WAIT_MS: u16 = 30_000;

/// A session with another machine.
pub struct Session {
    /// Rows and columns of the terminal at the other end.
    size: Cell<(u16, u16)>,
    /// Keys that came with one answer and are still to be read.
    keys: RefCell<TypeAhead>,
}

impl Session {
    pub fn new() -> Session { Session { size: Cell::new((24, 80)), keys: RefCell::new(TypeAhead::new()) } }
    pub fn size(&self) -> (u16, u16) { self.size.get() }
}

/// Ask `remote`, and leave when the session is over or `remote` cannot say: this program ends with its session, and
/// the supervisor starts the next one clean.
fn ask(ctx: &ShellCtx, req: &[u8], wait_ms: u16) -> gs::ipc::Message {
    let secs = wait_ms as i64 / 1000 + wire::MARGIN_SECS;
    // quit-ok: a key that is waiting is answered at once, a write in one pass; `remote` ends a caller that has gone
    match gs::call::request_once(ctx, REMOTE, &gs::ipc::Message::from_bytes(req), secs) {
        Ok(m) if m.payload_bytes().first() == Some(&wire::OPEN) => return m,
        Ok(_) => ctx.log("remote-shell: the session is over"),
        Err(e) => ctx.log_fmt(format_args!("remote-shell: `remote` did not answer ({}) - leaving", e.as_str())),
    }
    gs::program::exit(ctx, 0)
}

/// Wait until somebody logs in. Returns the length of the one command they asked for, put in `cmd`, or 0 for a shell.
pub fn start(ctx: &ShellCtx, s: &Session, cmd: &mut [u8; wire::COMMAND_MAX]) -> usize {
    let [lo, hi] = WAIT_MS.to_le_bytes();
    let req = gs::ipc::Message::from_bytes(&[wire::START, lo, hi]);
    loop {
        // quit-ok: nobody is there to press a key until this is answered
        match gs::call::request_within(ctx, REMOTE, &req, WAIT_MS as i64 / 1000 + wire::MARGIN_SECS) {
            Ok(m) => if let [wire::OPEN, r0, r1, c0, c1, ref asked @ ..] = *m.payload_bytes() {
                s.size.set((u16::from_le_bytes([r0, r1]), u16::from_le_bytes([c0, c1])));
                let n = asked.len().min(cmd.len());
                cmd[..n].copy_from_slice(&asked[..n]);
                return n;
            },
            // `remote` is not up, or died: it is looked for again, slowly, since nobody can log in without it.
            Err(_) => gs::task::sleep_ms(ctx, 1000),
        }
    }
}

/// End the session from this side: what was written is sent first, then the caller is let go with `status`, 0 for done.
pub fn finish(ctx: &ShellCtx, status: u8) -> ! {
    ask(ctx, &[wire::DONE, status], 0);
    gs::program::exit(ctx, 0)
}

fn fetch(ctx: &ShellCtx, s: &Session, wait_ms: u16) {
    let [lo, hi] = wait_ms.to_le_bytes();
    let m = ask(ctx, &[wire::KEYS, lo, hi], wait_ms);
    let mut keys = s.keys.borrow_mut();
    // The buffer is empty when this is called and holds more than one answer can carry.
    if let [_, r0, r1, c0, c1, ref typed @ ..] = *m.payload_bytes() {
        s.size.set((u16::from_le_bytes([r0, r1]), u16::from_le_bytes([c0, c1])));
        for &b in typed { keys.push(b); }
    }
}

fn send(ctx: &ShellCtx, b: &[u8]) {
    let mut req = [0u8; 1 + BUF];
    req[0] = wire::WRITE;
    for part in b.chunks(BUF) {
        req[1..1 + part.len()].copy_from_slice(part);
        // Not taken: the other end is reading slowly. `remote` ends a session that has stopped reading.
        while ask(ctx, &req[..1 + part.len()], 0).payload_bytes().get(1) != Some(&1) {
            gs::task::sleep_ms(ctx, 20);
        }
    }
}

/// Bytes gathered before they are sent, so a formatted line is one message and not one for each of its parts.
const BUF: usize = 256;
struct Gather<'c> { ctx: &'c ShellCtx, buf: [u8; BUF], n: usize }
impl Write for Gather<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.n == BUF { self.flush(); }
            self.buf[self.n] = b;
            self.n += 1;
        }
        Ok(())
    }
}
impl Gather<'_> {
    fn flush(&mut self) { if self.n > 0 { send(self.ctx, &self.buf[..self.n]); self.n = 0; } }
}

/// Not inlined, so its buffer is not in the frame of every caller on a machine's own console.
#[inline(never)]
fn far(ctx: &ShellCtx, args: core::fmt::Arguments, end: &str) {
    let mut g = Gather { ctx, buf: [0; BUF], n: 0 };
    let _ = g.write_fmt(args);
    let _ = g.write_str(end);
    g.flush();
}

/// Where a report's lines go while it is the start of a pipe (`run_tapped`): kept here instead of printed. The
/// buffer is asked for once, at the first such report, and used again after that; it is not on the stack because a
/// pipeline already holds one its size there.
pub struct Tap { mem: RefCell<Option<gs::memory::Region>>, len: Cell<usize>, on: Cell<bool>, cut: Cell<bool> }

impl Tap {
    pub const fn new() -> Tap {
        Tap { mem: RefCell::new(None), len: Cell::new(0), on: Cell::new(false), cut: Cell::new(false) }
    }
    /// Begin keeping what is printed. False when there is no memory for it, and then nothing is kept.
    pub fn start(&self, ctx: &ShellCtx) -> bool {
        let mut mem = self.mem.borrow_mut();
        if mem.is_none() { *mem = gs::memory::Region::alloc(ctx, CAP_MAX).ok(); }
        self.len.set(0);
        self.cut.set(false);
        self.on.set(mem.is_some());
        mem.is_some()
    }
    /// Stop, and hand over what was kept. True when some of it did not fit.
    pub fn stop(&self, take: &mut dyn FnMut(&[u8])) -> bool {
        self.on.set(false);
        if let Some(m) = &*self.mem.borrow() { take(&m.bytes()[..self.len.get()]); }
        self.cut.get()
    }
    fn keep(&self, args: core::fmt::Arguments, end: &str) {
        let mut w = self;
        let _ = w.write_fmt(args);
        let _ = w.write_str(end);
    }
}

impl Write for &Tap {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if let Some(m) = &mut *self.mem.borrow_mut() {
            let at = self.len.get();
            let n = s.len().min(CAP_MAX - at);
            m.bytes_mut()[at..at + n].copy_from_slice(&s.as_bytes()[..n]);
            self.len.set(at + n);
            if n < s.len() { self.cut.set(true); }
        }
        Ok(())
    }
}

/// Write a line to the person, even while a report's lines are being kept for a pipe: `[q] quit` is not data.
pub fn notice(ctx: &ShellCtx, s: &str) {
    if ctx.remote.is_some() { far(ctx, format_args!("{}", s), "\n") } else { gs::io::println(ctx, s) }
}

/// Write a line.
pub fn println(ctx: &ShellCtx, s: &str) {
    if ctx.tap.on.get() { return ctx.tap.keep(format_args!("{}", s), "\n"); }
    if ctx.remote.is_some() { far(ctx, format_args!("{}", s), "\n") } else { gs::io::println(ctx, s) }
}

/// Write without a newline.
pub fn print(ctx: &ShellCtx, s: &str) {
    if ctx.tap.on.get() { return ctx.tap.keep(format_args!("{}", s), ""); }
    if ctx.remote.is_some() { far(ctx, format_args!("{}", s), "") } else { gs::io::print(ctx, s) }
}

/// Write a formatted line.
pub fn println_fmt(ctx: &ShellCtx, args: core::fmt::Arguments) {
    if ctx.tap.on.get() { return ctx.tap.keep(args, "\n"); }
    if ctx.remote.is_some() { far(ctx, args, "\n") } else { gs::io::println_fmt(ctx, args) }
}

/// Write formatted text without a newline.
pub fn print_fmt(ctx: &ShellCtx, args: core::fmt::Arguments) {
    if ctx.tap.on.get() { return ctx.tap.keep(args, ""); }
    if ctx.remote.is_some() { far(ctx, args, "") } else { gs::io::print_fmt(ctx, args) }
}

/// Wait for the next key.
pub fn key(ctx: &ShellCtx) -> u8 {
    let Some(s) = &ctx.remote else { return ctx.inner.console_read() };
    loop {
        if let Some(b) = s.keys.borrow_mut().pop() { return b; }
        fetch(ctx, s, WAIT_MS);
    }
}

/// The next key, if one is waiting.
pub fn try_key(ctx: &ShellCtx) -> Option<u8> {
    let Some(s) = &ctx.remote else { return ctx.inner.try_console_read() };
    if let Some(b) = s.keys.borrow_mut().pop() { return Some(b); }
    fetch(ctx, s, 0);
    s.keys.borrow_mut().pop()
}
