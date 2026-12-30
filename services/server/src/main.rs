// SPDX-License-Identifier: Apache-2.0
//! `server` - gives a file or a folder to the machines on the same network (`serve`; README.md here).
#![no_std]
#![no_main]
#![deny(unsafe_code)]

use core::fmt::Write as _;
use gs::ipc::{Message, Request};
use gs::addr::Ipv4;
use gs::net::{Conn, Net};
use gs::prelude::*;
use godspeed as gs;
use godspeed_servecmd as wire;
use wire::{Look, Row, Size, Time, PATH_MAX};

/// The lines said so far, oldest dropped first. The shell reads them as they come, or later from a job.
const LINES: usize = 4096;
/// The largest page listing a folder: some 200 names.
const PAGE: usize = 24 * 1024;
/// How many machines are told apart in the count.
const MACHINES: usize = 64;
/// A connection that has asked for nothing for this long is closed: a browser opens some it never uses, and one
/// request is answered at a time.
const ASK_MS: u64 = 2_000;
/// The longest a request may take to arrive once it has begun, and its longest.
const ASK_WHOLE_MS: u64 = 10_000;
const ASK_BYTES: usize = 16 * 1024;
/// A file on its way that has not moved for this long is given up.
const STALLED_MS: u64 = 20_000;
/// How often somebody new is looked for. The shell's questions are answered at once in between.
const LOOK_MS: u64 = 50;

struct Text<const N: usize> { b: [u8; N], n: usize, left_out: bool }

impl<const N: usize> Text<N> {
    const fn new() -> Self { Text { b: [0; N], n: 0, left_out: false } }
    fn bytes(&self) -> &[u8] { &self.b[..self.n] }
    fn put(&mut self, c: u8) {
        if self.n < N { self.b[self.n] = c; self.n += 1; } else { self.left_out = true; }
    }
}

impl<const N: usize> core::fmt::Write for Text<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &c in s.as_bytes() { self.put(c); }
        Ok(())
    }
}

/// A name, shown: anything a console would act on is a `?`.
struct Shown<'a>(&'a [u8]);

impl core::fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for part in self.0.utf8_chunks() {
            for c in part.valid().chars() { f.write_char(if c.is_control() { '?' } else { c })?; }
            if !part.invalid().is_empty() { f.write_char('?')?; }
        }
        Ok(())
    }
}

struct Ip(Ipv4);

impl core::fmt::Display for Ip {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut t = Text::<16>::new();
        let _ = write!(t, "{}.{}.{}.{}", self.0.0[0], self.0.0[1], self.0.0[2], self.0.0[3]);
        f.pad(core::str::from_utf8(t.bytes()).unwrap_or("?"))
    }
}

/// The time of day a line begins with.
fn now(ctx: &ServiceContext) -> (u8, u8, u8) {
    let d = gs::task::datetime(ctx);
    (d.hour as u8, d.minute as u8, d.second as u8)
}

/// A file on its way.
struct Going { who: Ipv4, name: Text<PATH_MAX>, total: u64, sent: u64, began: u64 }

/// What is served, and how it has gone.
struct Serving {
    path: [u8; PATH_MAX],
    len: usize,
    folder: bool,
    port: u16,
    secs: u32,
    began: i64,
    ended: i64,
    head: Text<1400>,
    lines: [u8; LINES],
    held: usize,
    /// How many bytes were ever said before the first one held.
    before: u32,
    going: Option<Going>,
    look: Look,
    machines: [Ipv4; MACHINES],
}

impl Serving {
    fn path(&self) -> &[u8] { &self.path[..self.len] }
    fn name(&self) -> &[u8] { self.path().rsplit(|&c| c == b'/').next().unwrap_or(&[]) }

    fn time_up(&self, ctx: &ServiceContext) -> bool {
        self.secs != 0 && gs::task::uptime_secs(ctx) - self.began >= self.secs as i64
    }

    /// One line, with the time and the machine it is about.
    fn say(&mut self, ctx: &ServiceContext, who: Ipv4, file: &[u8], state: &str, size: Option<u64>, pace: Option<(u64, u64)>,
           why: core::fmt::Arguments<'_>) {
        let mut t = Text::<{ wire::NOW_MAX }>::new();
        let _ = write!(t, "{}", Row { at: now(ctx), to: who.0, file, state, size, pace, why });
        t.n = t.n.min(t.b.len() - 1);
        t.put(b'\n');
        while self.held + t.n > LINES {
            let cut = self.lines[..self.held].iter().position(|&c| c == b'\n').map_or(self.held, |i| i + 1);
            self.lines.copy_within(cut..self.held, 0);
            self.held -= cut;
            self.before += cut as u32;
        }
        self.lines[self.held..self.held + t.n].copy_from_slice(t.bytes());
        self.held += t.n;
    }

    fn met(&mut self, who: Ipv4) {
        let n = (self.look.machines as usize).min(MACHINES);
        if self.machines[..n].contains(&who) || n == MACHINES { return; }
        self.machines[n] = who;
        self.look.machines += 1;
    }

    /// Answer one question of the shell's.
    fn answer(&self, ctx: &ServiceContext, req: Request) {
        let Some(cap) = req.reply else { return };
        let mut out = Text::<{ gs::ipc::MAX_BYTES }>::new();
        let ask = req.msg.payload_bytes();
        match ask.first() {
            Some(&wire::HEAD) => {
                out.put(wire::OK);
                out.put(wire::HEAD);
                for &c in self.head.bytes() { out.put(c); }
            }
            Some(&wire::NAME) => {
                out.put(wire::OK);
                out.put(wire::NAME);
                for &c in self.port.to_le_bytes().iter().chain(&self.secs.to_le_bytes()).chain(self.path()) { out.put(c); }
            }
            Some(&wire::LOOK) if ask.len() >= 5 => {
                let from = u32::from_le_bytes([ask[1], ask[2], ask[3], ask[4]]);
                let end = self.before + self.held as u32;
                let start = from.clamp(self.before, end);
                let mut now = Text::<{ wire::NOW_MAX }>::new();
                if let Some(g) = &self.going { self.on_its_way(ctx, g, &mut now); }
                let until = if self.look.state == wire::SERVING { gs::task::uptime_secs(ctx) } else { self.ended };
                let look = Look { start, end, now: now.n as u8, secs: (until - self.began).max(0) as u32, ..self.look };
                for &c in look.write().iter().chain(now.bytes()) { out.put(c); }
                let lines = &self.lines[(start - self.before) as usize..self.held];
                let room = out.b.len() - out.n;
                for &c in &lines[..lines.len().min(room)] { out.put(c); }
            }
            // A second START is another shell's: what is served goes on.
            op => {
                out.put(wire::REFUSED);
                out.put(op.copied().unwrap_or(0));
                let _ = write!(out, "already serving {}", Shown(self.path()));
            }
        }
        let _ = gs::ipc::reply(ctx, cap, &Message::from_bytes(out.bytes()));
    }

    fn on_its_way(&self, ctx: &ServiceContext, g: &Going, t: &mut Text<{ wire::NOW_MAX }>) {
        let ms = gs::driver::wait::counter_ms(ctx).saturating_sub(g.began).max(1);
        let mut state = Text::<8>::new();
        let _ = write!(state, "{}%", g.sent * 100 / g.total.max(1));
        let _ = write!(t, "{}", Row { at: now(ctx), to: g.who.0, file: g.name.bytes(), state: core::str::from_utf8(state.bytes()).unwrap_or(""),
            size: Some(g.sent), pace: Some((g.sent * 1000 / ms, ms / 1000)), why: format_args!("") });
    }
}

/// Why nothing more can be sent on a connection.
enum Gone { Closed, Stalled }

/// One connection and what is served, the shell answered between any two steps on it.
/// Microseconds since the counter began.
fn us(ctx: &ServiceContext) -> u64 {
    let ten_ms = gs::driver::wait::ticks_per_10ms(ctx).max(1);
    (gs::driver::wait::ticks(ctx) as u128 * 10_000 / ten_ms as u128) as u64
}

struct Talk<'t, 'c, 'n: 'c, 'a: 'n> { ctx: &'a ServiceContext, conn: Conn<'c, 'n, 'a>, sv: &'t mut Serving, full: u32 }

impl<'n, 'a: 'n> Talk<'_, '_, 'n, 'a> {
    fn questions(&mut self) {
        while let Some(req) = self.conn.take_held() { self.sv.answer(self.ctx, req); }
    }

    /// Everything in `data`, waiting for room as the other end takes it in.
    fn send(&mut self, data: &[u8], file: bool) -> Result<(), Gone> {
        let (mut at, mut moved) = (0, gs::driver::wait::counter_ms(self.ctx));
        while at < data.len() {
            let end = data.len().min(at + gs::net::SEND_MAX);
            let r = self.conn.send(&data[at..end]);
            self.questions();
            match r {
                Ok(0) => {
                    // Room is only made while the connection stands, which a zero does not say.
                    if self.conn.unsent().is_err() { return Err(Gone::Closed); }
                    if gs::driver::wait::counter_ms(self.ctx).saturating_sub(moved) > STALLED_MS { return Err(Gone::Stalled); }
                    self.full += 1;
                    gs::task::sleep_quantum(self.ctx);
                }
                Ok(n) => {
                    at += n;
                    moved = gs::driver::wait::counter_ms(self.ctx);
                    if let (true, Some(g)) = (file, self.sv.going.as_mut()) { g.sent += n as u64; }
                }
                Err(_) => return Err(Gone::Closed),
            }
        }
        Ok(())
    }

    /// Until the other end has said it has everything: what was handed to the network is not yet there.
    fn arrived(&mut self) -> Result<(), Gone> {
        let (mut left, mut moved) = (usize::MAX, gs::driver::wait::counter_ms(self.ctx));
        loop {
            let r = self.conn.unsent();
            self.questions();
            match r {
                Ok(0) => return Ok(()),
                Ok(n) if n < left => { left = n; moved = gs::driver::wait::counter_ms(self.ctx); }
                Ok(_) => if gs::driver::wait::counter_ms(self.ctx).saturating_sub(moved) > STALLED_MS { return Err(Gone::Stalled); },
                Err(_) => return Err(Gone::Closed),
            }
            gs::task::sleep_quantum(self.ctx);
        }
    }

    /// The request, its first line kept in `line`. `None` when none came, or not a whole one.
    fn asked(&mut self, line: &mut [u8; 1024]) -> Option<usize> {
        let t0 = gs::driver::wait::counter_ms(self.ctx);
        let (mut kept, mut all, mut end) = (0, 0, wire::End::default());
        let mut buf = [0u8; 1024];
        loop {
            let r = self.conn.recv(&mut buf);
            self.questions();
            let n = r.ok()?;
            for &c in &buf[..n] {
                if kept < line.len() { line[kept] = c; kept += 1; }
                if end.at(c) { return Some(kept); }
            }
            all += n;
            let ms = gs::driver::wait::counter_ms(self.ctx).saturating_sub(t0);
            if all > ASK_BYTES || ms > if all == 0 { ASK_MS } else { ASK_WHOLE_MS } { return None; }
            if n == 0 {
                if self.conn.peer_done().unwrap_or(true) { return None; }
                gs::task::sleep_quantum(self.ctx);
            }
        }
    }

    /// The first part of an answer. No length for a page: closing the connection ends it.
    fn begin(&mut self, status: &str, kind: &str, len: Option<u64>) -> Result<(), Gone> {
        let mut t = Text::<256>::new();
        let _ = write!(t, "HTTP/1.1 {}\r\nServer: GodspeedOS\r\nConnection: close\r\nContent-Type: {}\r\n", status, kind);
        if let Some(n) = len { let _ = write!(t, "Content-Length: {}\r\n", n); }
        let _ = t.write_str("\r\n");
        self.send(t.bytes(), false)
    }

    fn refuse(&mut self, who: Ipv4, name: &[u8], status: &str, why: &str) {
        let mut t = Text::<200>::new();
        let _ = write!(t, "{} - {}\n", status, why);
        if self.begin(status, "text/plain", Some(t.n as u64)).is_ok() { let _ = self.send(t.bytes(), false); }
        self.sv.look.refused += 1;
        self.sv.say(self.ctx, who, name, "refused", None, None, format_args!("{}", why));
    }

    fn answer(&mut self, fs: &mut gs::fs::Fs) {
        let who = self.conn.peer().unwrap_or(Ipv4([0; 4]));
        let mut line = [0u8; 1024];
        let Some(n) = self.asked(&mut line) else { return };
        let mut asked = [0u8; PATH_MAX];
        let ask = wire::ask(&line[..n], &mut asked);
        // As it was sent, for a line about a request that is not answered.
        let raw = line[..n].split(|&c| c == b'\n' || c == b'\r').next().unwrap_or(&[]);
        let raw = raw.split(|&c| c == b' ').nth(1).unwrap_or(raw);
        let raw = &raw[..raw.len().min(60)];
        self.sv.met(who);
        let (len, head_only) = match ask {
            wire::Ask::Get { path, head_only } => (path, head_only),
            wire::Ask::ReadOnly => return self.refuse(who, raw, "405 Method Not Allowed", "it can only be read"),
            wire::Ask::Outside => return self.refuse(who, raw, "404 Not Found", "outside what is served"),
            wire::Ask::Malformed => return self.refuse(who, raw, "400 Bad Request", "not a request this understands"),
        };
        let asked = &asked[..len];
        // The place on the disk. A file on its own is asked for by its name; `/` is a page for either.
        let mut full = Text::<PATH_MAX>::new();
        let page = asked == b"/";
        for &c in self.sv.path() { full.put(c); }
        if self.sv.folder {
            if !page { for &c in asked { full.put(c); } }
        } else if !page && asked[1..] != *self.sv.name() {
            return self.refuse(who, asked, "404 Not Found", "not what is served");
        }
        if full.left_out || core::str::from_utf8(full.bytes()).map_or(true, |p| wire::refused(p).is_some()) {
            return self.refuse(who, asked, "404 Not Found", "not here");
        }
        let st = match fs.stat(full.bytes()) {
            Ok(st) => st,
            Err(gs::Error::NotFound) => return self.refuse(who, asked, "404 Not Found", "not here"),
            Err(e) => {
                self.ctx.log_fmt(format_args!("server: {} could not be looked at - {:?} {}", Shown(full.bytes()), e, fs.reason()));
                return self.refuse(who, asked, "500 Internal Server Error", "the disk did not answer");
            }
        };
        if st.is_dir || page { self.page(fs, who, asked, full.bytes(), &st, head_only) }
        else { self.file(fs, who, asked, full.bytes(), st.size, head_only) }
    }

    /// What is in a folder, each name a link.
    fn page(&mut self, fs: &mut gs::fs::Fs, who: Ipv4, asked: &[u8], full: &[u8], st: &gs::fs::Stat, head_only: bool) {
        let mut t = Text::<PAGE>::new();
        let _ = t.write_str("<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>");
        wire::for_page(asked, |c| t.put(c));
        let _ = t.write_str("</title><style>body{font:16px system-ui;margin:2em}td{padding:.2em 1.5em .2em 0}</style><h1>");
        wire::for_page(asked, |c| t.put(c));
        let _ = t.write_str("</h1><table>");
        if asked != b"/" {
            let up = asked.iter().rposition(|&c| c == b'/').unwrap_or(0).max(1);
            let _ = t.write_str("<tr><td><a href=\"");
            wire::for_link(&asked[..up], |c| t.put(c));
            let _ = t.write_str("\">..</a>");
        }
        let base: &[u8] = if asked == b"/" { b"" } else { asked };
        let mut left = 0u32;
        let mut row = |t: &mut Text<PAGE>, name: &[u8], is_dir: bool, size: u64| {
            // Whole or not at all, with room for the last words: a name is at most three bytes a letter in the link
            // and six in the text.
            if t.n + 3 * (base.len() + name.len()) + 6 * name.len() + 400 > PAGE { left += 1; return; }
            let _ = t.write_str("<tr><td><a href=\"");
            wire::for_link(base, |c| t.put(c));
            t.put(b'/');
            wire::for_link(name, |c| t.put(c));
            let _ = t.write_str("\">");
            wire::for_page(name, |c| t.put(c));
            let _ = if is_dir { t.write_str("/</a>") } else { write!(t, "</a><td>{}", Size(size)) };
        };
        if st.is_dir {
            match fs.list_dir(full, |e| { row(&mut t, e.name, e.is_dir, e.size); true }) {
                Ok(l) if l.complete => {}
                Ok(_) => { let _ = t.write_str("</table><p>There is more here than could be read.<table>"); }
                Err(e) => {
                    self.ctx.log_fmt(format_args!("server: {} could not be listed - {:?} {}", Shown(full), e, fs.reason()));
                    return self.refuse(who, asked, "500 Internal Server Error", "the disk did not answer");
                }
            }
        } else { row(&mut t, self.sv.name(), false, st.size); }
        let _ = t.write_str("</table>");
        if left > 0 { let _ = write!(t, "<p>And {} more, too many for this page: a file is still given by its own address.", left); }
        let r = self.begin("200 OK", "text/html; charset=utf-8", Some(t.n as u64))
            .and_then(|_| if head_only { Ok(()) } else { self.send(t.bytes(), false) }).and_then(|_| self.arrived());
        if r.is_ok() { self.sv.say(self.ctx, who, asked, "list", None, None, format_args!("")); }
    }

    fn file(&mut self, fs: &mut gs::fs::Fs, who: Ipv4, asked: &[u8], full: &[u8], size: u64, head_only: bool) {
        if head_only {
            if self.begin("200 OK", "application/octet-stream", Some(size)).is_ok() {
                self.sv.say(self.ctx, who, asked, "size", Some(size), None, format_args!("only its size was asked for"));
            }
            return;
        }
        let shown = if self.sv.folder { asked } else { &asked[1..] };
        let mut name = Text::<PATH_MAX>::new();
        for &c in shown { name.put(c); }
        let began = gs::driver::wait::counter_ms(self.ctx);
        self.sv.going = Some(Going { who, name, total: size, sent: 0, began });
        let (mut trouble, mut disk) = ("", 0u64);
        self.full = 0;
        let mut r = self.begin("200 OK", "application/octet-stream", Some(size));
        let mut buf = [0u8; gs::fs::IO_CHUNK];
        let mut at = 0u64;
        while r.is_ok() && at < size {
            let t0 = us(self.ctx);
            let got = fs.read_at(full, at, &mut buf);
            disk += us(self.ctx).saturating_sub(t0);
            match got {
                // It has shrunk, or the disk failed. The length is said already, so the connection is closed
                // short and the other end sees that it does not have it all.
                Ok(0) => { trouble = "the file became shorter"; break; }
                Ok(n) => { let n = n.min((size - at) as usize); r = self.send(&buf[..n], true); at += n as u64; }
                Err(e) => {
                    self.ctx.log_fmt(format_args!("server: {} could not be read at {} - {:?} {}", Shown(full), at, e, fs.reason()));
                    trouble = "the disk could not read it";
                    break;
                }
            }
        }
        if r.is_ok() && trouble.is_empty() { r = self.arrived(); }
        let ms = gs::driver::wait::counter_ms(self.ctx).saturating_sub(began).max(1);
        self.ctx.log_fmt(format_args!("server: {} ms, {} of them on the disk; {} times there was no room to send", ms, disk / 1000, self.full));
        let sent = self.sv.going.take().map_or(0, |g| g.sent);
        let why = match r { Ok(()) => trouble, Err(Gone::Closed) => "the other end closed it", Err(Gone::Stalled) => "the other end stopped taking it" };
        if why.is_empty() {
            self.sv.look.files += 1;
            self.sv.look.bytes += size;
            // A small file is gone before its speed means anything.
            let pace = (size >= 1024 * 1024).then_some((size * 1000 / ms, ms / 1000));
            self.sv.say(self.ctx, who, shown, "sent", Some(size), pace, format_args!(""));
        } else {
            self.sv.look.stopped += 1;
            self.sv.say(self.ctx, who, shown, "stopped", Some(sent), Some((sent * 1000 / ms, ms / 1000)), format_args!("of {}, {}", Size(size), why));
        }
    }
}

/// What to show first: how to fetch it, each line as it is typed.
fn head(sv: &mut Serving, ip: Ipv4, st: &gs::fs::Stat, inside: Option<(u32, u32, bool)>) {
    let (path, len) = (sv.path, sv.len);
    let path = &path[..len];
    let mut name = Text::<{ 3 * PATH_MAX }>::new();
    wire::for_link(sv.name(), |c| name.put(c));
    let name = core::str::from_utf8(name.bytes()).unwrap_or("");
    let mut at = Text::<40>::new();
    let _ = write!(at, "http://{}:{}/", Ip(ip), sv.port);
    let at = core::str::from_utf8(at.bytes()).unwrap_or("");
    let mut t = Text::new();
    match inside {
        None => { let _ = write!(t, "serving  {}   {}", Shown(path), Size(st.size)); }
        Some((files, folders, all)) => {
            let _ = write!(t, "serving  {}   {}{} file{}", Shown(path), if all { "" } else { "more than " }, files, if files == 1 { "" } else { "s" });
            if folders > 0 { let _ = write!(t, " and {} folder{}", folders, if folders == 1 { "" } else { "s" }); }
        }
    }
    let _ = if sv.secs == 0 { t.write_str("   until you quit\n") } else { write!(t, "   for {}\n", Time(sv.secs as u64)) };
    let _ = if inside.is_some() {
        write!(t, "  from a browser      {at}\n  from GodspeedOS     download {at}<file>\n  from a terminal     curl -O {at}<file>\n")
    } else {
        write!(t, "  from GodspeedOS     download {at}{name}\n  from a browser      {at}{name}\n  from a terminal     curl -O {at}{name}\n")
    };
    let _ = t.write_str("  anybody on this network can read it: plain http, no password\n");
    sv.head = t;
}

/// Look at what is asked for and open the port, or say why not.
fn prepare(fs: &mut gs::fs::Fs, net: &mut Net, sv: &mut Serving) -> Result<(), Text<200>> {
    let no = |a: core::fmt::Arguments<'_>| { let mut t = Text::new(); let _ = t.write_fmt(a); Err(t) };
    if let Some(why) = core::str::from_utf8(sv.path()).map_or(Some("its name is not text"), wire::refused) {
        return no(format_args!("{} is not served - {}", Shown(sv.path()), why));
    }
    let st = match fs.stat(sv.path()) {
        Ok(st) => st,
        Err(gs::Error::NotFound) => return no(format_args!("{} is not here", Shown(sv.path()))),
        Err(e) => return no(format_args!("{} could not be looked at - {} {}", Shown(sv.path()), e.as_str(), fs.reason())),
    };
    sv.folder = st.is_dir;
    let inside = if st.is_dir {
        let (mut files, mut folders) = (0, 0);
        match fs.list_dir(sv.path(), |e| { if e.is_dir { folders += 1 } else { files += 1 } true }) {
            Ok(l) => Some((files, folders, l.complete)),
            Err(e) => return no(format_args!("{} could not be listed - {} {}", Shown(sv.path()), e.as_str(), fs.reason())),
        }
    } else { None };
    match net.status() {
        Ok(s) if s.ip != Ipv4([0; 4]) => head(sv, s.ip, &st, inside),
        Ok(_) => return no(format_args!("this machine has no address on a network yet - `net` says why")),
        Err(e) => return no(format_args!("the network did not answer - {}", e.as_str())),
    }
    Ok(())
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    gs::trace::as_name(&ctx, "server");
    ctx.log("server: ready (idle - `serve <file or folder>` begins)");
    loop {
        let msg = gs::ipc::recv(&ctx);
        let req = Request::of(&ctx, msg);
        let ask = req.msg.payload_bytes();
        let (Some(cap), Some(&wire::START), true) = (req.reply, ask.first(), ask.len() > 7 && ask.len() <= 7 + PATH_MAX) else {
            if let Some(cap) = req.reply {
                let _ = gs::ipc::reply(&ctx, cap, &Message::from_bytes(&[wire::REFUSED, ask.first().copied().unwrap_or(0)]));
            }
            continue;
        };
        let mut sv = Serving {
            path: [0; PATH_MAX], len: ask.len() - 7, folder: false,
            port: u16::from_le_bytes([ask[1], ask[2]]), secs: u32::from_le_bytes([ask[3], ask[4], ask[5], ask[6]]),
            began: gs::task::uptime_secs(&ctx), ended: 0, head: Text::new(), lines: [0; LINES], held: 0, before: 0, going: None,
            look: Look { state: wire::SERVING, ..Look::default() }, machines: [Ipv4([0; 4]); MACHINES],
        };
        sv.path[..sv.len].copy_from_slice(&ask[7..]);
        let mut fs = gs::fs::Fs::new(&ctx);
        let mut net = Net::new(&ctx);
        let refuse = |why: &Text<200>| {
            let mut out = Text::<202>::new();
            out.put(wire::REFUSED);
            out.put(wire::START);
            for &c in why.bytes() { out.put(c); }
            let _ = gs::ipc::reply(&ctx, cap, &Message::from_bytes(out.bytes()));
        };
        if let Err(why) = prepare(&mut fs, &mut net, &mut sv) { refuse(&why); continue; }
        serve(&ctx, &mut fs, &mut net, &mut sv, cap, &refuse);
        // Over. What was said is kept until the shell has read it, and then ends this program.
        while sv.look.state != wire::SERVING {
            let msg = gs::ipc::recv(&ctx);
            sv.answer(&ctx, Request::of(&ctx, msg));
        }
    }
}

/// Answer whoever comes until the time is up. Comes back still `SERVING` only when it never began.
fn serve<'a>(ctx: &'a ServiceContext, fs: &mut gs::fs::Fs, net: &mut Net<'a>, sv: &mut Serving, cap: gs::cap::Cap, refuse: &dyn Fn(&Text<200>)) {
    let mut told = false;
    let mut again = 0;
    loop {
        let mut lis = match net.listen(sv.port) {
            Ok(l) => l,
            Err(_) if !told => {
                let mut t = Text::new();
                let _ = write!(t, "port {} is not free, or the network has no place for it - `serve <path> port <number>` asks for another", sv.port);
                return refuse(&t);
            }
            // `net-stack` was restarted and the port went with it: ask again while it comes back.
            Err(_) if again < 30 => { again += 1; gs::task::sleep_ms(ctx, 1000); continue; }
            Err(e) => {
                ctx.log_fmt(format_args!("server: the port could not be opened again - {}", e.as_str()));
                sv.look.state = wire::LOST;
                break;
            }
        };
        again = 0;
        if !told {
            told = true;
            let mut out = Text::<1402>::new();
            out.put(wire::OK);
            out.put(wire::START);
            for &c in sv.head.bytes() { out.put(c); }
            let _ = gs::ipc::reply(ctx, cap, &Message::from_bytes(out.bytes()));
            ctx.log_fmt(format_args!("server: serving {} on port {}", Shown(sv.path()), sv.port));
        }
        loop {
            while let Some(req) = lis.take_held() { sv.answer(ctx, req); }
            if sv.time_up(ctx) { sv.look.state = wire::TIME_UP; break; }
            match lis.accept() {
                Ok(Some(conn)) => {
                    let mut talk = Talk { ctx, conn, sv: &mut *sv, full: 0 };
                    talk.answer(fs);
                    let Talk { conn, sv, .. } = talk;
                    let _ = conn.close_held(|req| sv.answer(ctx, req));
                }
                Ok(None) => if let Some(m) = gs::ipc::recv_within_ms(ctx, LOOK_MS) { sv.answer(ctx, Request::of(ctx, m)); },
                Err(gs::Error::OutcomeUnknown) => {}
                Err(e) => { ctx.log_fmt(format_args!("server: the port was lost - {}", e.as_str())); break; }
            }
        }
        let _ = lis.close_held(|req| sv.answer(ctx, req));
        if sv.look.state != wire::SERVING { break; }
    }
    sv.ended = gs::task::uptime_secs(ctx);
    ctx.log_fmt(format_args!("server: finished - {} file(s), {} to {} machine(s)", sv.look.files, Size(sv.look.bytes), sv.look.machines));
}
