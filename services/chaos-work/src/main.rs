// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK's audited ABI. `deny` rather
// than `forbid` only because the exported `service_main` symbol needs `#[allow(unsafe_code)]`.
#![deny(unsafe_code)]
#![no_std]
#![no_main]
//! `chaos-work` - the work a `chaos max-carnage ... verify` run storms, and the check of what it left.
//!
//! `chaos` cannot do this itself: it is one task, and a kill has to land WHILE a file is being written. So
//! this is an ordinary client of `fs`, `net-stack` and `time`, with no privilege, that keeps asking them for
//! things while they die, and holds each answer against what it was promised.
//!
//! **What it holds the disk to.** A file is written as `part`, then the old `f<n>` is deleted and `part` is
//! renamed over it. After each step this task knows which contents `f<n>` may have: exactly one, if `fs`
//! answered; one of two, if it did not say. Anything else - bytes of two writes, a file gone that was never
//! deleted, an old one back - is `wrong`, and one `wrong` fails the run. The bytes are `lib/churn`'s, which
//! say which write they came from.
//!
//! **What is not a fault:** an operation that fails while its service is dead. That is counted, and how long
//! the service stayed unusable is measured, from here, which is where it matters.
//!
//! It reports to `chaos` with `try_send` and running totals, so a lost report costs nothing.

use godspeed as gs;
use gs::driver::wait::{Budget, Since};
use gs::fs::{Fs, IO_CHUNK};
use gs::net::{Ipv4, Net};
use gs::{ipc::Message, Error, ServiceContext};

/// From `chaos`: `[OP_START][fetch: u8 port_hi port_lo host_len host.. path..]` or `[OP_FINISH]`.
const OP_START: u8 = 1;
const OP_FINISH: u8 = 2;
/// To `chaos`: a write is half done; and the running totals.
const SAY_MID_WRITE: u8 = 1;
const SAY_TOTALS: u8 = 2;

const DIR: &str = "/system/utilities/chaos/work";
const PART: &str = "/system/utilities/chaos/work/part";
const FILES: [&str; 4] = [
    "/system/utilities/chaos/work/f0",
    "/system/utilities/chaos/work/f1",
    "/system/utilities/chaos/work/f2",
    "/system/utilities/chaos/work/f3",
];
/// One file, in messages: 16 of them is 56 KiB, long enough that a kill lands inside it.
const CHUNKS: usize = 16;
/// A chunk no single write made. A write's number is below 251 (`godspeed_churn::generation`).
const NO_WRITE: u8 = 251;
/// How long one request waits. Short: the service it asks may have just been killed.
const PATIENCE_SECS: i64 = 5;
/// How long a step that cannot be left half done is tried for, and how long the last check waits for each
/// service to be usable again.
const PERSIST_MS: u64 = 60_000;
const RETRY_MS: u64 = 100;
/// The same bound as a count, for a machine whose clock is not calibrated and measures nothing.
const TRIES: u64 = PERSIST_MS / RETRY_MS;
/// A fetch reads this long without a byte before it gives up.
const FETCH_IDLE: Budget = Budget::ms(8_000);

/// What one kind of work has done. The order is the order it is sent in, and `chaos` reads it back so.
#[derive(Clone, Copy, Default)]
struct Tally {
    ok: u32,
    failed: u32,
    /// The longest time from a failure to the next success.
    longest_ms: u32,
    /// From `OP_FINISH` to the first success after it; `NEVER` until there is one.
    back_ms: u32,
    /// When the failures now running began.
    failing_since: Option<u64>,
}

const NEVER: u32 = u32::MAX;

/// What `f<n>` may hold: the generation that wrote it, or nothing.
type Holds = Option<u8>;

struct Work<'a> {
    ctx: &'a ServiceContext,
    fs: Fs<'a>,
    net: Net<'a>,
    began: Since,
    disk: Tally,
    lan: Tally,
    clock: Tally,
    fetch: Tally,
    wrong: u32,
    checked: u32,
    /// Per file, the one or two contents it may have.
    may: [[Holds; 2]; FILES.len()],
    step: u64,
    /// The whole of what is fetched, learned before the storm: its length and sum.
    fetched: Option<(u64, u64)>,
    finish_at: Option<u64>,
    /// The final check: 0 not done, 1 clean, 2 not clean, 3 `fs` never answered.
    volume: u32,
    done: bool,
}

/// What to fetch over HTTP while the storm runs, if anything.
struct Fetch {
    port: u16,
    host: [u8; 64],
    host_len: usize,
    path: [u8; 160],
    path_len: usize,
}

impl Fetch {
    fn host(&self) -> &str { core::str::from_utf8(&self.host[..self.host_len]).unwrap_or("") }
    fn path(&self) -> &str { core::str::from_utf8(&self.path[..self.path_len]).unwrap_or("/") }
}

enum Got {
    Whole(u64, u64),
    /// It ended early, and said so. What a fetch through a dying network does.
    Cut,
}

impl<'a> Work<'a> {
    fn now(&self) -> u64 { self.began.elapsed_ms(self.ctx) }

    fn tally(&mut self, which: fn(&mut Self) -> &mut Tally, ok: bool) {
        let now = self.now();
        let finish = self.finish_at;
        let t = which(self);
        if ok {
            t.ok += 1;
            if let Some(since) = t.failing_since.take() {
                t.longest_ms = t.longest_ms.max((now - since) as u32);
            }
            if let (Some(f), NEVER) = (finish, t.back_ms) { t.back_ms = (now - f) as u32; }
        } else {
            t.failed += 1;
            t.failing_since.get_or_insert(now);
        }
    }

    fn wrong(&mut self, what: core::fmt::Arguments) {
        self.wrong += 1;
        self.ctx.log_fmt(format_args!("chaos-work: WRONG - {}", what));
    }

    /// Ask until it is answered, for work that must not be left unknown. `None` when it never was.
    fn persist<T>(&mut self, mut ask: impl FnMut(&mut Fs<'a>) -> Result<T, Error>) -> Option<T> {
        let from = self.now();
        for _ in 0..TRIES {
            match ask(&mut self.fs) {
                Ok(v) => { self.tally(|w| &mut w.disk, true); return Some(v); }
                Err(_) => self.tally(|w| &mut w.disk, false),
            }
            if self.now() - from >= PERSIST_MS { break; }
            gs::task::sleep_ms(self.ctx, RETRY_MS);
        }
        None
    }

    /// Read `f<n>` whole and hold it against what it may contain. What it turned out to be is then the one
    /// thing it may contain. `false` when nothing answered: what it may contain is then as open as before, and
    /// no step may be built on it.
    fn check_file(&mut self, n: usize) -> bool {
        let path = FILES[n];
        let size = match self.persist(|fs| match fs.stat(path) {
            Ok(s) => Ok(Some(s.size)),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }) {
            Some(s) => s,
            None => return false,
        };
        let may = self.may[n];
        let holds: Holds = match size {
            None => None,
            Some(size) => {
                if size != (CHUNKS * IO_CHUNK) as u64 {
                    self.wrong(format_args!("{} is {} bytes, not {}", path, size, CHUNKS * IO_CHUNK));
                    return false;
                }
                // Which write each chunk came from. All sixteen are read before any is judged: which half of a mixed
                // file is the old one says what went wrong, and the first difference alone does not tell.
                let mut from = [NO_WRITE; CHUNKS];
                for c in 0..CHUNKS {
                    let off = c * IO_CHUNK;
                    let mut buf = [0u8; IO_CHUNK];
                    // `NotFound` on a file that is there is a block that failed its checksum, but it is also what
                    // a disk that has just gone away reads as, so it is asked again like any failure.
                    let Some(got) = self.persist(|fs| fs.read_at(path, off as u64, &mut buf)) else {
                        self.wrong(format_args!("{} is there and could not be read at {}", path, off));
                        return false;
                    };
                    if got == IO_CHUNK {
                        from[c] = (0..NO_WRITE)
                            .find(|&g| buf.iter().enumerate().all(|(k, &b)| b == godspeed_churn::byte_at(g, off + k)))
                            .unwrap_or(NO_WRITE);
                    }
                }
                let gen = from[0];
                if gen == NO_WRITE || from.iter().any(|&g| g != gen) {
                    self.wrong(format_args!("{} is not one write: its chunks are from {:?}, and {:?} or {:?} was promised",
                        path, from, may[0], may[1]));
                    return false;
                }
                Some(gen)
            }
        };
        self.checked += 1;
        if !may.contains(&holds) {
            self.wrong(format_args!("{} holds {:?}, and only {:?} or {:?} was ever promised", path, holds, may[0], may[1]));
        }
        self.may[n] = [holds, holds];
        true
    }

    /// One file replaced: written whole as `part`, the old one deleted, `part` renamed.
    fn disk_step(&mut self) {
        let n = (self.step % FILES.len() as u64) as usize;
        let gen = godspeed_churn::generation(self.step);
        self.step += 1;

        // A replacement that was left unanswered may still have the old file in place. Settled first: a storm that
        // held the disk away for longer than the last look waited had this step guess the old file was gone, and
        // then call the old file wrong.
        if self.may[n][0] != self.may[n][1] && !self.check_file(n) { return; }

        let whole = (CHUNKS * IO_CHUNK) as u64;
        // Sizing `part` afresh replaces whatever an interrupted try left there, so repeating it is safe.
        let Some(mark) = self.persist(|fs| fs.mark()) else { return };
        if self.persist(|fs| fs.create_sized(PART, whole)).is_none() { return; }
        for c in 0..CHUNKS {
            if c == CHUNKS / 2 { self.say(&[SAY_MID_WRITE]); }
            let off = c * IO_CHUNK;
            let mut buf = [0u8; IO_CHUNK];
            for (k, b) in buf.iter_mut().enumerate() { *b = godspeed_churn::byte_at(gen, off + k); }
            // A write at a fixed offset lands the same way twice, so it may be asked again.
            if self.persist(|fs| fs.write_at(PART, off as u64, &buf)).is_none() { return; }
        }
        // Chunks a driver accepted and died holding: `part` is not whole, and nothing was replaced yet.
        let kept = self.fs.settle(mark);
        self.tally(|w| &mut w.disk, kept.is_ok());
        if kept.is_err() {
            self.ctx.log("chaos-work: the disk lost part of a write and said so - the file is left as it was");
            return;
        }

        // The two steps that are NOT safe to ask again. One that gives no answer leaves two possibilities, and
        // reading the file says which.
        let old = self.may[n][0];
        if old.is_some() {
            let gone = self.fs.delete(FILES[n]);
            self.tally(|w| &mut w.disk, gone.is_ok());
            self.may[n] = [None, if gone.is_ok() { None } else { old }];
            if gone.is_err() {
                if !self.check_file(n) || self.may[n][0].is_some() { return; }
            }
        }
        let name = &FILES[n][DIR.len() + 1..];
        let renamed = self.fs.rename(PART, name);
        self.tally(|w| &mut w.disk, renamed.is_ok());
        self.may[n] = [Some(gen), if renamed.is_ok() { Some(gen) } else { None }];
        self.check_file(n);
    }

    fn lan_step(&mut self) {
        // The gateway answering an ARP is the driver, the link and `net-stack` all working, and costs one frame.
        let ok = match self.net.status() {
            Ok(s) if s.leased => matches!(self.net.arp(s.gateway), Ok(Some(_))),
            _ => false,
        };
        self.tally(|w| &mut w.lan, ok);
    }

    fn clock_step(&mut self) {
        let ok = gs::call::request_within(self.ctx, "time", &Message::from_bytes(&[1u8]), PATIENCE_SECS)
            .is_ok_and(|r| r.payload_bytes().len() >= 10);
        self.tally(|w| &mut w.clock, ok);
    }

    fn fetch_step(&mut self, f: &Fetch) {
        let got = self.fetch(f);
        match (got, self.fetched) {
            (Ok(Got::Whole(len, sum)), None) => {
                self.fetched = Some((len, sum));
                self.tally(|w| &mut w.fetch, true);
            }
            (Ok(Got::Whole(len, sum)), Some(first)) => {
                if (len, sum) != first {
                    self.wrong(format_args!("a fetch arrived whole and different: {} bytes, sum {:016x}, not {} and {:016x}",
                        len, sum, first.0, first.1));
                }
                self.tally(|w| &mut w.fetch, true);
            }
            _ => self.tally(|w| &mut w.fetch, false),
        }
    }

    /// One HTTP/1.0 GET, read to the length the server gave, summed (FNV-1a) as it arrives.
    fn fetch(&mut self, f: &Fetch) -> Result<Got, Error> {
        let ip: Ipv4 = self.net.resolve(f.host())?;
        let ctx = self.ctx;
        let mut s = self.net.connect(ip, f.port)?;
        for part in ["GET ", f.path(), " HTTP/1.0\r\nHost: ", f.host(), "\r\nConnection: close\r\n\r\n"] {
            let mut rest = part.as_bytes();
            let idle = Since::now(ctx);
            while !rest.is_empty() {
                let n = s.send(rest)?;
                rest = &rest[n..];
                if n == 0 {
                    if idle.passed(ctx, FETCH_IDLE) { return Ok(Got::Cut); }
                    gs::task::sleep_ms(ctx, 10);
                }
            }
        }
        let mut head = [0u8; 1024];
        let mut head_len = 0usize;
        let mut length: Option<u64> = None;
        let (mut have, mut sum) = (0u64, 0xcbf2_9ce4_8422_2325u64);
        let mut idle = Since::now(ctx);
        let mut buf = [0u8; 4095];
        loop {
            // An error here is the connection ending. Before the whole length it is a cut, not a wrong answer.
            let Ok(n) = s.recv(&mut buf) else { return Ok(Got::Cut) };
            if n == 0 {
                if idle.passed(ctx, FETCH_IDLE) { return Ok(Got::Cut); }
                gs::task::sleep_ms(ctx, 2);
                continue;
            }
            idle = Since::now(ctx);
            let mut body = &buf[..n];
            if length.is_none() {
                let was = head_len;
                let take = n.min(head.len() - head_len);
                head[was..was + take].copy_from_slice(&buf[..take]);
                head_len += take;
                match head[..head_len].windows(4).position(|w| w == b"\r\n\r\n") {
                    Some(at) => {
                        length = content_length(&head[..at]);
                        if length.is_none() { return Err(Error::Malformed); }
                        body = &buf[(at + 4).saturating_sub(was)..n];
                    }
                    None if head_len == head.len() => return Err(Error::Malformed),
                    None => continue,
                }
            }
            for &b in body { sum = (sum ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3); }
            have += body.len() as u64;
            if length.is_some_and(|l| have >= l) { return Ok(Got::Whole(have, sum)); }
        }
    }

    fn say(&self, bytes: &[u8]) {
        let _ = gs::ipc::try_send(self.ctx, "chaos", &Message::from_bytes(bytes));
    }

    fn say_totals(&self) {
        let mut b = [0u8; 1 + 4 * 20];
        b[0] = SAY_TOTALS;
        let mut n = 1;
        let mut put = |v: u32| { b[n..n + 4].copy_from_slice(&v.to_le_bytes()); n += 4; };
        put(self.done as u32 | (self.finish_at.is_some() as u32) << 1);
        put(self.wrong);
        put(self.checked);
        put(self.volume);
        for t in [&self.disk, &self.lan, &self.clock, &self.fetch] {
            put(t.ok); put(t.failed); put(t.longest_ms); put(t.back_ms);
        }
        self.say(&b[..n]);
    }

    fn round(&mut self, f: &Option<Fetch>) {
        self.disk_step();
        self.say_totals();
        self.lan_step();
        self.clock_step();
        if let Some(f) = f { self.fetch_step(f); }
        self.say_totals();
    }

    /// After the last kill: every kind of work that worked before must work again, every file must be what it
    /// was promised to be, and the volume must check clean.
    fn finish(&mut self, f: &Option<Fetch>, worked: [bool; 4]) {
        self.finish_at = Some(self.now());
        // Said at once: `chaos` repeats the word until it hears this, since a wait for an answer can take the first one.
        self.say_totals();
        for t in [&mut self.disk, &mut self.lan, &mut self.clock, &mut self.fetch] { t.back_ms = NEVER; }
        let limit = self.now() + PERSIST_MS;
        for _ in 0..TRIES {
            if self.now() >= limit { break; }
            let waiting = |t: &Tally, had: bool| had && t.back_ms == NEVER;
            let (d, l, c, x) = (waiting(&self.disk, worked[0]), waiting(&self.lan, worked[1]),
                                waiting(&self.clock, worked[2]), waiting(&self.fetch, worked[3]));
            if !(d || l || c || x) { break; }
            // The clock first and the fetch last: the quickest to answer is measured before the slowest is asked.
            if c { self.clock_step(); }
            if d { self.disk_step(); }
            if l { self.lan_step(); }
            // A fetch cannot work before the link does, and each try can take seconds.
            if x && !l { if let Some(f) = f { self.fetch_step(f); } }
            self.say_totals();
            gs::task::sleep_ms(self.ctx, RETRY_MS);
        }
        if !worked[0] { return; }
        for n in 0..FILES.len() { self.check_file(n); }
        self.volume = match self.persist(|fs| fs.check()) {
            Some(c) => {
                if c.bad != 0 || c.duplicates != 0 {
                    self.ctx.log_fmt(format_args!("chaos-work: the volume has {} bad and {} duplicate entries", c.bad, c.duplicates));
                }
                if c.free != c.free_before {
                    self.ctx.log_fmt(format_args!("chaos-work: the free-space map said {} blocks free, the tree says {}", c.free_before, c.free));
                }
                if c.bad == 0 && c.duplicates == 0 { 1 } else { 2 }
            }
            None => 3,
        };
        self.clear();
    }

    /// Remove this task's own files, by name, and its folder.
    fn clear(&mut self) {
        for p in FILES.iter().chain([&PART, &DIR]) { let _ = self.fs.delete(p); }
    }
}

fn content_length(head: &[u8]) -> Option<u64> {
    let head = core::str::from_utf8(head).ok()?;
    if head.split_whitespace().nth(1) != Some("200") { return None; }
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.eq_ignore_ascii_case("content-length") { v.trim().parse().ok() } else { None }
    })
}

fn read_fetch(b: &[u8]) -> Option<Fetch> {
    let (&hi, &lo, &hl) = (b.first()?, b.get(1)?, b.get(2)?);
    let host = b.get(3..3 + hl as usize)?;
    let path = b.get(3 + hl as usize..)?;
    let mut f = Fetch { port: u16::from_be_bytes([hi, lo]), host: [0; 64], host_len: host.len(), path: [0; 160], path_len: path.len() };
    f.host.get_mut(..host.len())?.copy_from_slice(host);
    f.path.get_mut(..path.len())?.copy_from_slice(path);
    if f.port == 0 || host.is_empty() { None } else { Some(f) }
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    let start = loop {
        let m = gs::ipc::recv(&ctx);
        if m.payload_bytes().first() == Some(&OP_START) { break m; }
    };
    let fetch = read_fetch(&start.payload_bytes()[1..]);
    let never = Tally { back_ms: NEVER, ..Tally::default() };
    let mut w = Work {
        ctx: &ctx,
        fs: Fs::new(&ctx).patience_secs(PATIENCE_SECS),
        net: Net::new(&ctx),
        began: Since::now(&ctx),
        disk: never, lan: never, clock: never, fetch: never,
        wrong: 0, checked: 0,
        may: [[None; 2]; FILES.len()],
        step: 1,
        fetched: None, finish_at: None, volume: 0, done: false,
    };

    // Before the storm: what works on this machine at all. A machine with no disk or no network is not failed
    // for being without one, and says so in the report. A folder left by a run that was killed is cleared.
    w.clear();
    if w.fs.create_dir_all(DIR).is_ok() { w.disk_step(); }
    w.lan_step();
    w.clock_step();
    if let Some(f) = &fetch { w.fetch_step(f); }
    let worked = [w.disk.ok > 0 && w.wrong == 0, w.lan.ok > 0, w.clock.ok > 0, w.fetch.ok > 0];
    w.done = true;
    w.say_totals();
    w.done = false;

    loop {
        if let Some(m) = gs::ipc::try_recv(&ctx) {
            if m.payload_bytes().first() == Some(&OP_FINISH) { break; }
        }
        if worked[0] { w.disk_step(); w.say_totals(); }
        if worked[1] { w.lan_step(); }
        if worked[2] { w.clock_step(); }
        if worked[3] { if let Some(f) = &fetch { w.fetch_step(f); } }
        w.say_totals();
        gs::task::sleep_ms(&ctx, 10);
    }
    w.finish(&fetch, worked);
    w.done = true;
    // `chaos` ends this task when it has the last report; until then it is said again, in case one was lost.
    loop {
        w.say_totals();
        gs::task::sleep_ms(&ctx, 500);
    }
}
