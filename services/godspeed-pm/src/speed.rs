// SPDX-License-Identifier: GPL-2.0-only
//! `net speed`: how fast this machine's network is, and where the time goes (backlog/fixed/119, `utilities/40_net.md`).
//!
//! **In this program, beside `download`, for the reason `download` is:** it needs exactly what the package manager
//! already holds - `net-stack` for the connections, TLS and the roots for an `https://` target, `fs` for its
//! settings - and adds no authority. The shell asks for it as `net speed`, a subcommand of the utility that reads
//! the network and never changes it.
//!
//! - **Latency:** five requests for nothing on one connection; the best is the time to the first byte. The connect
//!   is timed on its own (with TLS, the handshake is in it).
//! - **Download:** [`DOWN_BYTES`], or what came in [`CAP_MS`], read and thrown away: no disk, no screen but the
//!   progress line, so the figure is the network path and this machine's reading of it.
//! - **Upload:** [`UP_BYTES`] of zeroes, or what the peer acknowledged by [`CAP_MS`].
//! - **Where the time went:** this program's reads that found nothing and waited, and `net-stack`'s own count
//!   (`gs::net::Spent`): asking the driver for frames and sending them, its own work, and waiting to be asked.
//!   Measured, never a verdict: nothing here says why it was slow.
//!
//! A target answers `GET <base>__down?bytes=N` and `POST <base>__up`, as Cloudflare's speed test does;
//! `scripts/speed_server.py` answers both for a PC on the operator's network.

use core::cell::Cell as Shared;
use core::fmt::Write as _;

use godspeed::{self as gs, ServiceContext};

use crate::config::{self, Lines, Step, Text};
use crate::download::Setup;
use crate::http::{head_end, parse_head, Body, Head};
use crate::https::{self, Fail, HEAD_MAX};
use crate::speed_lines::{self as sl, Line};
use crate::{cell, long, Rows, C};

/// The settings file, and its folder.
pub const DIR: &str = "/system/services/net";
pub const PATH: &str = "/system/services/net/speed";
/// What a download asks for, and an upload sends: whichever ends first, these or [`CAP_MS`] (both served and
/// taken by Cloudflare, checked 2026-12-13).
pub const DOWN_BYTES: u64 = 25 << 20;
pub const UP_BYTES: u64 = 10 << 20;
/// The most either direction runs, so a slow link ends in seconds, not minutes. The shell waits 120 s for each
/// message from this program (`GODSPEED_WAIT_SECS`), and the progress line is one at least every second.
pub const CAP_MS: u64 = 25_000;
/// Requests for nothing, timed to the first byte; the best is the latency.
const PINGS: usize = 5;
/// The most targets in the file.
const MAX_TARGETS: usize = 16;

/// One target, read from the file.
#[derive(Clone, Copy)]
struct Target {
    name: [u8; sl::TARGET_NAME_MAX],
    nl: usize,
    addr: [u8; sl::ADDRESS_MAX],
    al: usize,
    line: usize,
    on: bool,
}

impl Target {
    const EMPTY: Target = Target { name: [0; sl::TARGET_NAME_MAX], nl: 0, addr: [0; sl::ADDRESS_MAX], al: 0, line: 0, on: false };
    fn name(&self) -> &str { core::str::from_utf8(&self.name[..self.nl]).unwrap_or("") }
    fn address(&self) -> &str { core::str::from_utf8(&self.addr[..self.al]).unwrap_or("") }
    fn of(name: &str, address: &str, line: usize, on: bool) -> Target {
        let mut t = Target::EMPTY;
        let n = name.len().min(sl::TARGET_NAME_MAX);
        t.name[..n].copy_from_slice(&name.as_bytes()[..n]);
        t.nl = n;
        let a = address.len().min(sl::ADDRESS_MAX);
        t.addr[..a].copy_from_slice(&address.as_bytes()[..a]);
        t.al = a;
        t.line = line;
        t.on = on;
        t
    }
}

/// Every target in the file, or the first line that does not read.
struct Targets { all: [Target; MAX_TARGETS], n: usize }

struct SpeedText<'c> { fs: gs::fs::Fs<'c> }

impl Text for SpeedText<'_> {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, ()> {
        self.fs.read_at(PATH, at, buf).map_err(|_| ())
    }
}

/// The file, written from the image's [`sl::SHIPPED`] when it does not exist, so it always shows what is in
/// effect. Written once; from then on it is the operator's (as `godspeed`'s settings are, backlog/fixed/114).
/// `written` is told when this call wrote it.
fn file<'c>(ctx: &'c ServiceContext, written: &mut bool) -> Result<SpeedText<'c>, crate::Cell> {
    let mut fs = gs::fs::Fs::new(ctx);
    match fs.exists(PATH) {
        Ok(true) => return Ok(SpeedText { fs }),
        Ok(false) => {}
        Err(gs::Error::NoFilesystem) => return Err(cell(format_args!("no filesystem - run `drives flash` first: the targets are kept on the disk"))),
        Err(e) => return Err(cell(format_args!("could not read {}: {:?}", PATH, e))),
    }
    if let Err(e) = fs.create_dir_all(DIR) {
        return Err(cell(format_args!("could not create {}: {:?}", DIR, e)));
    }
    if let Err(e) = fs.write(PATH, sl::SHIPPED.as_bytes()) {
        return Err(cell(format_args!("could not write the first targets to {}: {:?}", PATH, e)));
    }
    *written = true;
    Ok(SpeedText { fs })
}

/// Read every line. `Err` is the first line that does not read, by its number, and why.
fn read(t: &mut SpeedText<'_>) -> Result<Targets, (usize, crate::Cell)> {
    let mut out = Targets { all: [Target::EMPTY; MAX_TARGETS], n: 0 };
    let mut lines = Lines::new();
    let mut line = config::Line::new();
    loop {
        match lines.next(t, &mut line) {
            Step::End => return Ok(out),
            Step::Unreadable => return Err((0, cell(format_args!("{} could not be read", PATH)))),
            Step::TooLong => return Err((line.no, cell(format_args!("longer than {} characters", config::LINE_MAX)))),
            Step::Line => {}
        }
        let Some(text) = line.text() else { return Err((line.no, cell(format_args!("not text")))) };
        let (name, address, on) = match sl::line(text) {
            Ok(Line::Blank) => continue,
            Ok(Line::Off(name)) => (name, "", false),
            Ok(Line::Target { name, address }) => (name, address, true),
            Err(why) => return Err((line.no, cell(format_args!("{}", why.text())))),
        };
        if let Some(other) = out.all[..out.n].iter().find(|x| x.name() == name) {
            return Err((line.no, cell(format_args!("a target called {} is on line {} already", name, other.line))));
        }
        if out.n == MAX_TARGETS {
            return Err((line.no, cell(format_args!("more than {} targets", MAX_TARGETS))));
        }
        out.all[out.n] = Target::of(name, address, line.no, on);
        out.n += 1;
    }
}

/// `net speed config`: every target, the one that runs with no name first marked, and the file's first problem.
pub fn config_show(ctx: &ServiceContext, r: &mut Rows) {
    let mut written = false;
    let mut t = match file(ctx, &mut written) {
        Ok(t) => t,
        Err(why) => return r.fail("speed", "unreadable", why.as_str()),
    };
    if written {
        r.row("written", PATH, "first use: the image's targets; yours to change with `net speed config edit`");
    }
    match read(&mut t) {
        Err((line, why)) => r.fail("problem", PATH, long(format_args!("line {}: {}", line, why.as_str())).as_str()),
        Ok(all) => {
            let first = all.all[..all.n].iter().position(|x| x.on);
            for (i, x) in all.all[..all.n].iter().enumerate() {
                let note = if !x.on {
                    cell(format_args!("line {}, turned off with #", x.line))
                } else if Some(i) == first {
                    cell(format_args!("line {}; `net speed` runs this one", x.line))
                } else {
                    cell(format_args!("line {}", x.line))
                };
                r.row(x.name(), if x.on { x.address() } else { "-" }, note.as_str());
            }
            if first.is_none() {
                r.fail("targets", "none on", "every target is turned off with #, or there is none: `net speed <address>` still runs");
            }
        }
    }
    r.note(format_args!("the targets are {}; change them with `net speed config edit`", PATH));
}

// ---- THE CONNECTIONS ----------------------------------------------------------------------------------------

/// What both kinds of connection do: a GET, a POST, and `net-stack`'s count.
trait Http {
    fn get(&mut self, path: &str, on_head: &mut dyn FnMut(&Head) -> bool, sink: &mut dyn FnMut(&[u8]) -> bool)
        -> Result<Head, Fail>;
    fn post(&mut self, path: &str, len: u64, fill: &mut dyn FnMut(&mut [u8]) -> usize, sent: &mut dyn FnMut(u64))
        -> Result<Option<Head>, Fail>;
    fn spent(&mut self) -> Option<gs::net::Spent>;
    fn timing(&self) -> https::Timing;
    fn ip(&self) -> [u8; 4];
}

impl Http for https::Session<'_, '_, '_, '_> {
    fn get(&mut self, path: &str, on_head: &mut dyn FnMut(&Head) -> bool, sink: &mut dyn FnMut(&[u8]) -> bool)
        -> Result<Head, Fail> { self.get_sized(path, on_head, sink) }
    fn post(&mut self, path: &str, len: u64, fill: &mut dyn FnMut(&mut [u8]) -> usize, sent: &mut dyn FnMut(u64))
        -> Result<Option<Head>, Fail> { https::Session::post(self, path, len, fill, sent) }
    fn spent(&mut self) -> Option<gs::net::Spent> { https::Session::spent(self) }
    fn timing(&self) -> https::Timing { self.timing }
    fn ip(&self) -> [u8; 4] { self.ip }
}

/// A plain HTTP connection kept alive across requests, waiting as `https.rs` waits (`https::idle`).
struct Plain<'s, 'n, 'c> {
    ctx: &'c ServiceContext,
    host: &'c str,
    stream: &'s mut gs::net::Stream<'n, 'c>,
    timeout: u32,
    moved_at: i64,
    broken: bool,
    timing: https::Timing,
    ip: [u8; 4],
}

fn plain_session<T>(ctx: &ServiceContext, host: &str, port: u16, timeout: u32,
                    f: impl FnOnce(&mut Plain<'_, '_, '_>) -> T) -> Result<T, Fail> {
    let mut net = gs::net::Net::new(ctx);
    let ip = net.resolve(host).map_err(Fail::Resolve)?;
    let mut stream = net.connect(ip, port).map_err(|_| Fail::Connect)?;
    let r = {
        let mut s = Plain { ctx, host, stream: &mut stream, timeout, moved_at: gs::task::uptime_secs(ctx), broken: false,
                            timing: https::Timing::default(), ip: ip.0 };
        f(&mut s)
    };
    let _ = stream.close();
    Ok(r)
}

impl Plain<'_, '_, '_> {
    fn stalled(&self) -> bool { gs::task::uptime_secs(self.ctx) - self.moved_at >= self.timeout as i64 }

    fn send_all(&mut self, b: &[u8]) -> Result<(), Fail> {
        let mut off = 0usize;
        let mut quiet = None;
        while off < b.len() {
            let took = self.stream.send(&b[off..]).map_err(|_| Fail::Transport)?;
            if took > 0 {
                self.moved_at = gs::task::uptime_secs(self.ctx);
                quiet = None;
            } else {
                if self.stalled() { return Err(Fail::Timeout); }
                let t = gs::driver::wait::ticks(self.ctx);
                https::idle(self.ctx, &mut quiet);
                self.timing.full += 1;
                self.timing.full_wait += gs::driver::wait::ticks(self.ctx).wrapping_sub(t);
            }
            off += took;
        }
        Ok(())
    }

    fn answer(&mut self, on_head: &mut dyn FnMut(&Head) -> bool, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<Head, Fail> {
        let mut buf = [0u8; 4096];
        let mut head_buf = [0u8; HEAD_MAX];
        let mut head_len = 0usize;
        let mut head: Option<Head> = None;
        let mut body = Body::Length(0);
        let mut quiet = None;
        loop {
            let t = gs::driver::wait::ticks(self.ctx);
            let got = match self.stream.recv(&mut buf) {
                Ok(n) => n,
                Err(_) => return match head {
                    Some(h) if h.length.is_none() && !h.chunked => Ok(Head { close: true, ..h }),
                    _ => Err(Fail::Closed),
                },
            };
            if got == 0 {
                if self.stalled() { return Err(Fail::Timeout); }
                https::idle(self.ctx, &mut quiet);
                self.timing.empty += 1;
                self.timing.idle += gs::driver::wait::ticks(self.ctx).wrapping_sub(t);
                continue;
            }
            self.timing.recv += gs::driver::wait::ticks(self.ctx).wrapping_sub(t);
            self.timing.recvs += 1;
            self.moved_at = gs::task::uptime_secs(self.ctx);
            quiet = None;
            let mut from = 0usize;
            if head.is_none() {
                let before = head_len;
                let take = got.min(HEAD_MAX - head_len);
                head_buf[head_len..head_len + take].copy_from_slice(&buf[..take]);
                head_len += take;
                let Some(end) = head_end(&head_buf[..head_len]) else {
                    if head_len == HEAD_MAX { return Err(Fail::Http("the answer's headers are larger than 4 KiB")); }
                    continue;
                };
                let h = parse_head(&head_buf[..end]).map_err(Fail::Http)?;
                if h.status == 200 && !on_head(&h) { return Err(Fail::Refused); }
                head = Some(h);
                body = Body::for_head(&h);
                from = end - before;
            }
            let h = head.unwrap_or(Head::new(0, None, false, true));
            let deliver = h.status == 200;
            let mut refused = false;
            let done = body.feed(&buf[from..got], &mut |b: &[u8]| {
                if deliver && !refused && !sink(b) { refused = true; }
            }).map_err(Fail::Http)?;
            if refused { return Err(Fail::Refused); }
            if done { return Ok(h); }
        }
    }

    fn ended(&mut self, r: &Result<Head, Fail>) {
        match r {
            Ok(h) if !h.close => {}
            _ => self.broken = true,
        }
    }
}

impl Http for Plain<'_, '_, '_> {
    fn get(&mut self, path: &str, on_head: &mut dyn FnMut(&Head) -> bool, sink: &mut dyn FnMut(&[u8]) -> bool)
        -> Result<Head, Fail> {
        if self.broken { return Err(Fail::Closed); }
        self.moved_at = gs::task::uptime_secs(self.ctx);
        let mut req = [0u8; 512];
        let n = https::request(&mut req, self.host, path);
        self.send_all(&req[..n])?;
        let r = self.answer(on_head, sink);
        self.ended(&r);
        r
    }

    fn post(&mut self, path: &str, len: u64, fill: &mut dyn FnMut(&mut [u8]) -> usize, sent: &mut dyn FnMut(u64))
        -> Result<Option<Head>, Fail> {
        if self.broken { return Err(Fail::Closed); }
        self.moved_at = gs::task::uptime_secs(self.ctx);
        let mut req = [0u8; 512];
        let n = https::post_request(&mut req, self.host, path, len);
        self.send_all(&req[..n])?;
        let mut piece = [0u8; 4096];
        let mut left = len;
        while left > 0 {
            let want = (left as usize).min(piece.len());
            let got = fill(&mut piece[..want]).min(want);
            if got == 0 {
                self.broken = true;
                return Ok(None);
            }
            self.send_all(&piece[..got])?;
            left -= got as u64;
            sent(got as u64);
        }
        let r = self.answer(&mut |_| true, &mut |_| true);
        self.ended(&r);
        r.map(Some)
    }

    fn spent(&mut self) -> Option<gs::net::Spent> { self.stream.spent().ok() }
    fn timing(&self) -> https::Timing { self.timing }
    fn ip(&self) -> [u8; 4] { self.ip }
}

/// Open a connection to the target, plain or TLS, and run `f` on it.
fn open<T>(ctx: &ServiceContext, u: &config::Url<'_>, tls: bool, setup: &Setup<'_>,
           f: &mut dyn FnMut(&mut dyn Http) -> T) -> Result<T, Fail> {
    if tls {
        // Checked by the caller: an https target is not tried without the clock.
        let now = setup.now.unwrap_or(0);
        https::session(ctx, u.host, u.port, setup.roots, now, setup.timeout, |s| f(s))
    } else {
        plain_session(ctx, u.host, u.port, setup.timeout, |s| f(s))
    }
}

// ---- THE MEASUREMENT ------------------------------------------------------------------------------------------

/// One direction, measured.
#[derive(Clone, Copy, Default)]
struct Phase {
    bytes: u64,
    ms: u64,
    capped: bool,
    timing: https::Timing,
    /// `net-stack`'s count over the phase, when it did not start again part way.
    spent: Option<gs::net::Spent>,
}

/// The difference of two `net-stack` counts, or `None` when the second is from a count that started again.
fn diff(a: Option<gs::net::Spent>, b: Option<gs::net::Spent>) -> Option<gs::net::Spent> {
    let (a, b) = (a?, b?);
    if b.ms < a.ms || b.reads < a.reads || b.polls < a.polls { return None; }
    let mut d = b;
    d.ms -= a.ms;
    d.reads -= a.reads;
    d.read_ms = b.read_ms.saturating_sub(a.read_ms);
    d.polls -= a.polls;
    d.poll_ms = b.poll_ms.saturating_sub(a.poll_ms);
    d.drains = b.drains.saturating_sub(a.drains);
    d.drain_ms = b.drain_ms.saturating_sub(a.drain_ms);
    d.frames = b.frames.saturating_sub(a.frames);
    d.drains_empty = b.drains_empty.saturating_sub(a.drains_empty);
    d.sends = b.sends.saturating_sub(a.sends);
    d.send_ms = b.send_ms.saturating_sub(a.send_ms);
    d.gaps = b.gaps.saturating_sub(a.gaps);
    d.gap_ms = b.gap_ms.saturating_sub(a.gap_ms);
    d.segs_ahead = b.segs_ahead.saturating_sub(a.segs_ahead);
    d.segs_again = b.segs_again.saturating_sub(a.segs_again);
    // The count measures nothing until a read starts it: all zeroes is "not measured", not "no time".
    if d.ms == 0 && d.polls == 0 { return None; }
    Some(d)
}

/// The progress line, redrawn as `download`'s is: a twenty-eighth, a second, or the end.
struct Shown { step: Shared<u64>, secs: Shared<u64> }

fn progress(ctx: &ServiceContext, shown: &Shown, name: &str, what: &str, got: u64, total: u64, t0: u64) {
    let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(t0);
    let step = got * 28 / total.max(1);
    let secs = ms / 1000;
    if step == shown.step.get() && secs == shown.secs.get() { return; }
    shown.step.set(step);
    shown.secs.set(secs);
    let left_cap = (CAP_MS.saturating_sub(ms) + 999) / 1000;
    crate::progress(ctx, format_args!("  {} {}  [{}]  {}%  {}  {}  at most {} s more   [q] quit", name, what,
        crate::packages::bar(step as usize, 28).as_str(), got * 100 / total.max(1),
        crate::packages::of_text(got, total).as_str(), crate::packages::rate_text(got, ms).as_str(), left_cap));
}

/// `net speed`: measure against one target. `view` is `card` (the console) or `table` (a pipe); `over` and
/// `link_mbit` are what the shell read of the link (`cable`, `wifi`, or `unknown`; 0 when the speed is not known).
#[inline(never)]
pub fn run(ctx: &ServiceContext, r: &mut Rows, setup: &Setup<'_>, view: &str, over: &str, link_mbit: u64, which: Option<&str>) {
    let table = view == "table";
    // WHICH TARGET: an address typed there and then, a name from the file, or the file's first line that is on.
    let mut typed_buf = [0u8; sl::ADDRESS_MAX];
    let target = match which {
        Some(w) if sl::typed_is_address(w) => {
            let a = if w.contains("://") { w } else {
                let pre = b"http://";
                if pre.len() + w.len() > typed_buf.len() { return r.fail("target", w, "an address is at most 200 characters"); }
                typed_buf[..pre.len()].copy_from_slice(pre);
                typed_buf[pre.len()..pre.len() + w.len()].copy_from_slice(w.as_bytes());
                core::str::from_utf8(&typed_buf[..pre.len() + w.len()]).unwrap_or("")
            };
            if let Err(why) = sl::address(a) { return r.fail("target", w, why); }
            Target::of(w, a, 0, true)
        }
        _ => {
            let mut written = false;
            let mut t = match file(ctx, &mut written) {
                Ok(t) => t,
                Err(why) => return r.fail("speed", "unreadable", why.as_str()),
            };
            let all = match read(&mut t) {
                Ok(a) => a,
                Err((line, why)) => return r.fail("problem", PATH, long(format_args!("line {}: {} - `net speed config edit` to change it", line, why.as_str())).as_str()),
            };
            let found = match which {
                Some(name) => all.all[..all.n].iter().find(|x| x.name() == name).copied(),
                None => all.all[..all.n].iter().find(|x| x.on).copied(),
            };
            match (found, which) {
                (Some(x), _) if x.on => x,
                (Some(x), _) => return r.fail(x.name(), "turned off", cell(format_args!("its line ({}) in {} starts with #", x.line, PATH)).as_str()),
                (None, Some(name)) => return r.fail(name, "not a target", "`net speed config` lists the targets; an address runs as it is"),
                (None, None) => return r.fail("targets", "none on", cell(format_args!("every target in {} is turned off with #", PATH)).as_str()),
            }
        }
    };
    let address = target.address();
    let (u, tls) = match config::link(address) {
        Ok(x) => x,
        Err(why) => return r.fail("target", address, why),
    };
    if tls && setup.now.is_none() {
        return r.fail("clock", "not set", "an https target's certificate cannot be checked - `date sync` first, or use an http:// target");
    }
    let base = sl::base(address);
    let mut path_buf = [0u8; 256];
    let path = |buf: &mut [u8; 256], rest: core::fmt::Arguments<'_>| -> usize {
        let c = cell(format_args!("{}{}", base, rest));
        let n = c.n.min(buf.len());
        buf[..n].copy_from_slice(&c.as_str().as_bytes()[..n]);
        n
    };
    let name = target.name();
    let shown = Shown { step: Shared::new(u64::MAX), secs: Shared::new(u64::MAX) };

    // LATENCY, THEN THE DOWNLOAD, on one connection.
    let mut connect_ms = 0u64;
    let mut best = u64::MAX;
    let mut down = Phase::default();
    let mut ip = [0u8; 4];
    let opened = gs::driver::wait::counter_ms(ctx);
    let n0 = path(&mut path_buf, format_args!("__down?bytes=0"));
    let mut p0 = [0u8; 256];
    p0[..n0].copy_from_slice(&path_buf[..n0]);
    let nd = path(&mut path_buf, format_args!("__down?bytes={}", DOWN_BYTES));
    let res = open(ctx, &u, tls, setup, &mut |s| -> Result<(), Fail> {
        connect_ms = gs::driver::wait::counter_ms(ctx).saturating_sub(opened);
        ip = s.ip();
        let p0 = core::str::from_utf8(&p0[..n0]).unwrap_or("/");
        crate::progress(ctx, format_args!("  {} latency, {} requests for nothing   [q] quit", name, PINGS));
        for _ in 0..PINGS {
            let t = gs::driver::wait::counter_ms(ctx);
            let h = s.get(p0, &mut |_| true, &mut |_| true)?;
            if h.status != 200 { return Err(Fail::Http("the target did not answer 200 to __down - is it a speed test?")); }
            best = best.min(gs::driver::wait::counter_ms(ctx).saturating_sub(t));
        }
        let pd = core::str::from_utf8(&path_buf[..nd]).unwrap_or("/");
        let before = s.spent();
        let t0 = gs::driver::wait::counter_ms(ctx);
        let got = Shared::new(0u64);
        let total = Shared::new(DOWN_BYTES);
        let capped = Shared::new(false);
        let r = s.get(pd, &mut |h| { if let Some(l) = h.length { total.set(l); } true }, &mut |b| {
            got.set(got.get() + b.len() as u64);
            progress(ctx, &shown, name, "download", got.get(), total.get(), t0);
            if gs::driver::wait::counter_ms(ctx).saturating_sub(t0) >= CAP_MS { capped.set(true); return false; }
            true
        });
        down.ms = gs::driver::wait::counter_ms(ctx).saturating_sub(t0).max(1);
        down.spent = diff(before, s.spent());
        down.timing = s.timing();
        down.bytes = got.get();
        down.capped = capped.get();
        match r {
            Ok(h) if h.status == 200 => Ok(()),
            Ok(_) => Err(Fail::Http("the target did not answer 200 to __down")),
            Err(Fail::Refused) if capped.get() => Ok(()),
            Err(e) => Err(e),
        }
    });
    match res {
        Ok(Ok(())) => {}
        Ok(Err(f)) | Err(f) => {
            let (item, why) = crate::failure(&f, setup.folder, setup.clock_word);
            return r.fail(item, u.host, why.as_str());
        }
    }

    // THE UPLOAD, on a connection of its own: a capped download leaves the first one mid-answer.
    let mut up = Phase::default();
    let nu = path(&mut path_buf, format_args!("__up"));
    shown.step.set(u64::MAX);
    shown.secs.set(u64::MAX);
    let up_res = open(ctx, &u, tls, setup, &mut |s| -> Result<(), Fail> {
        let pu = core::str::from_utf8(&path_buf[..nu]).unwrap_or("/");
        let before = s.spent();
        let t0 = gs::driver::wait::counter_ms(ctx);
        let sent = Shared::new(0u64);
        let capped = Shared::new(false);
        let mut fill = |b: &mut [u8]| -> usize {
            progress(ctx, &shown, name, "upload", sent.get(), UP_BYTES, t0);
            if gs::driver::wait::counter_ms(ctx).saturating_sub(t0) >= CAP_MS { capped.set(true); return 0; }
            b.fill(0);
            b.len()
        };
        let r = s.post(pu, UP_BYTES, &mut fill, &mut |n| sent.set(sent.get() + n));
        up.ms = gs::driver::wait::counter_ms(ctx).saturating_sub(t0).max(1);
        let after = s.spent();
        up.spent = diff(before, after);
        up.timing = s.timing();
        up.capped = capped.get();
        // Stopped at the cap: what the peer has acknowledged, not what was handed to `net-stack`.
        let unacked = after.map(|a| a.unacked as u64).unwrap_or(0);
        up.bytes = if up.capped { sent.get().saturating_sub(unacked) } else { sent.get() };
        match r {
            Ok(None) => Ok(()),
            Ok(Some(h)) if h.status == 200 => Ok(()),
            Ok(Some(_)) => Err(Fail::Http("the target did not answer 200 to __up")),
            Err(e) => Err(e),
        }
    });
    let up_failed = match up_res {
        Ok(Ok(())) => None,
        Ok(Err(f)) | Err(f) => Some(crate::failure(&f, setup.folder, setup.clock_word)),
    };

    // THE ANSWER: a card for the console, a table of numbers for a pipe.
    let per = gs::driver::wait::ticks_per_10ms(ctx);
    let to_ms = |t: u64| if per == 0 { 0 } else { t.saturating_mul(10) / per };
    if table {
        r.columns(&["test", "bytes", "ms", "kib_per_s", "mbit_per_s", "link_pct", "waited_ms", "target", "over"]);
        r.entry(&[C::S("latency"), C::E, C::N(best), C::E, C::E, C::E, C::E, C::S(name), C::S(over)]);
        for (test, p, waited) in [("download", &down, to_ms(down.timing.idle)), ("upload", &up, to_ms(up.timing.full_wait))] {
            if test == "upload" && up_failed.is_some() {
                r.entry(&[C::S("upload"), C::E, C::E, C::E, C::E, C::E, C::E, C::S(name), C::S(over)]);
                continue;
            }
            let pct = sl::link_pct(p.bytes, p.ms, link_mbit).map(C::N).unwrap_or(C::E);
            r.entry(&[C::S(test), C::N(p.bytes), C::N(p.ms), C::N(sl::kib_per_s(p.bytes, p.ms)),
                      C::N(sl::mbit_per_s(p.bytes, p.ms)), pct, C::N(waited), C::S(name), C::S(over)]);
        }
    } else {
        r.columns(&["key", "value", "note"]);
        r.row("target", name, long(format_args!("{} ({}.{}.{}.{}), {}", address, ip[0], ip[1], ip[2], ip[3],
            if tls { "TLS 1.3, the certificate checked" } else { "plain http: the network path, no decrypting" })).as_str());
        match (over, link_mbit) {
            ("cable", m) if m > 0 => {
                let t = sl::link_mib_tenths(m);
                r.row("link", cell(format_args!("cable, {} Mbit/s", m)).as_str(),
                      cell(format_args!("the most it carries is {}.{} MiB/s", t / 10, t % 10)).as_str());
            }
            ("cable", _) => r.row("link", "cable", "its speed was not read, so no share of it is shown"),
            ("wifi", _) => r.row("link", "wifi", "the radio's rate is not read here, so no share of it is shown"),
            _ => r.row("link", "not known", "nic-driver did not say which link carries the frames"),
        }
        r.row("latency", cell(format_args!("{} ms", best)).as_str(),
              cell(format_args!("to the first byte, the best of {}; connecting{} {} ms", PINGS,
                   if tls { " and the TLS handshake" } else { "" }, connect_ms)).as_str());
        for (test, p) in [("download", &down), ("upload", &up)] {
            if test == "upload" {
                if let Some((_, why)) = up_failed {
                    r.row("upload", "failed", why.as_str());
                    continue;
                }
            }
            let mut note = long(format_args!("{} in {}.{} s", crate::packages::size_text(p.bytes).as_str(), p.ms / 1000, p.ms % 1000 / 100));
            if let Some(pct) = sl::link_pct(p.bytes, p.ms, link_mbit) { let _ = write!(note, ", {}% of the link", pct); }
            if p.capped {
                let _ = write!(note, "; stopped at the {} s cap{}", CAP_MS / 1000,
                               if test == "upload" { ", counted to what the target acknowledged" } else { "" });
            }
            r.row(test, cell(format_args!("{}  {} Mbit/s", crate::packages::rate_text(p.bytes, p.ms).as_str(),
                  sl::mbit_per_s(p.bytes, p.ms))).as_str(), note.as_str());
        }
        for (test, p) in [("download", &down), ("upload", &up)] {
            if test == "upload" && up_failed.is_some() { continue; }
            let (waited, asks, empty, work) = if test == "download" {
                (to_ms(p.timing.idle), p.timing.recvs + p.timing.empty, p.timing.empty, to_ms(p.timing.decrypt))
            } else {
                (to_ms(p.timing.full_wait), 0, p.timing.full, to_ms(p.timing.encrypt))
            };
            let mut note = if test == "download" {
                long(format_args!("{}: {} reads of net-stack, {} found nothing", test, asks, empty))
            } else {
                long(format_args!("{}: {} sends net-stack had no room for", test, empty))
            };
            match p.spent {
                Some(sp) => {
                    let nic = sp.drain_ms as u64 + sp.send_ms as u64;
                    let own = (sp.read_ms as u64 + sp.poll_ms as u64).saturating_sub(nic);
                    let asked = (sp.ms as u64).saturating_sub(sp.read_ms as u64 + sp.poll_ms as u64);
                    let _ = write!(note, "; nic-driver {} ms, net-stack {} ms, net-stack waiting to be asked {} ms", nic, own, asked);
                    // How many frames one ask of the driver brought, and how many frames went back: the ask is
                    // a driver round trip, so this says whether the time is the asking or the network.
                    if sp.drains > 0 {
                        let per = sp.frames as u64 * 10 / sp.drains as u64;
                        let _ = write!(note, "; {} asks of nic-driver brought {}.{} frames each, {} frames sent",
                                       sp.drains, per / 10, per % 10, sp.sends);
                    }
                    if sp.gaps > 0 || sp.segs_again > 0 {
                        let _ = write!(note, "; {} gaps (the data waited {} ms), {} segments came again", sp.gaps, sp.gap_ms, sp.segs_again);
                    }
                }
                None => { let _ = write!(note, "; net-stack's own count was not measured (it counts from a connection's first read)"); }
            }
            if tls { let _ = write!(note, "; {} {} ms", if test == "download" { "decrypting" } else { "encrypting" }, work); }
            r.row("time", cell(format_args!("waited {}.{} s of {}.{}", waited / 1000, waited % 1000 / 100, p.ms / 1000, p.ms % 1000 / 100)).as_str(),
                  note.as_str());
        }
    }
    if let Some((_, why)) = up_failed {
        r.failed_in_place();
        r.note(format_args!("the upload failed: {}", why.as_str()));
    } else {
        r.note(format_args!("measured against {}, over {}", name, over));
    }
}
