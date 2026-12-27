// SPDX-License-Identifier: Apache-2.0
//! `remote` - holds the connection of somebody logged in from another machine, and serves it to `remote-shell`
//! (`backlog/148`, `lib/remotecmd`).
//!
//! **Its connection is plain TCP with no login, for `osdev test remote-shell` alone.** No other image carries it.
//!
//! One client, one request at a time: the connection is worked on only while a request of the shell's is in hand.
#![no_std]
#![no_main]
#![deny(unsafe_code)]

use godspeed as gs;
use godspeed_remotecmd as wire;
use gs::cap::Cap;
use gs::ipc::Message;
use gs::net::{Conn, Listener, Net};
use gs::ServiceContext;

/// The test connection's port.
const PORT: u16 = 2323;
/// How often a waiting caller, and a key, are looked for.
const ACCEPT_POLL_MS: u64 = 250;
const KEY_POLL_MS: u64 = 15;
/// A caller that takes no output for this long has gone.
const STALLED_SECS: i64 = 60;
/// Plain TCP cannot say how large its terminal is.
const ROWS: u16 = 24;
const COLS: u16 = 80;

/// One request of the shell's, and the capability that answers it.
struct Req { msg: Message, cap: Cap }

impl Req {
    fn op(&self) -> u8 { self.msg.payload_bytes().first().copied().unwrap_or(0) }
    fn body(&self) -> &[u8] { self.msg.payload_bytes().get(1..).unwrap_or(&[]) }
    fn wait_ms(&self) -> u64 {
        match self.body() { [lo, hi, ..] => u16::from_le_bytes([*lo, *hi]) as u64, _ => 0 }
    }
    /// False when the shell that asked has gone.
    fn answer(self, ctx: &ServiceContext, b: &[u8]) -> bool {
        gs::ipc::reply(ctx, self.cap, &Message::from_bytes(b)).is_ok()
    }
}

#[allow(unsafe_code)] // the exported entry symbol; see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    gs::trace::as_name(&ctx, "remote");
    loop {
        let mut net = Net::new(&ctx);
        match net.listen(PORT) {
            Ok(mut lis) => serve(&ctx, &mut lis),
            Err(e) => {
                ctx.log_fmt(format_args!("remote: cannot listen on port {} - {}", PORT, e.as_str()));
                // `net-stack` may have been restarted: the port and the capability went with the old one.
                let _ = gs::cap::reacquire(&ctx, "net-stack");
            }
        }
        gs::task::sleep_ms(&ctx, 1000);
    }
}

/// Serve the shell until the listener is lost.
fn serve(ctx: &ServiceContext, lis: &mut Listener) {
    ctx.log_fmt(format_args!("remote: TEST BUILD - port {} takes anyone, with no login", PORT));
    let mut next: Option<Req> = None;
    loop {
        let req = match next.take() { Some(r) => r, None => match request(ctx, lis.take_held()) { Some(r) => r, None => continue } };
        if req.op() != wire::START {
            req.answer(ctx, &[wire::OVER]);
            continue;
        }
        let since = gs::driver::wait::Since::now(ctx);
        let budget = gs::driver::wait::Budget::ms(req.wait_ms());
        let conn = loop {
            match lis.accept() {
                Ok(Some(c)) => break Some(c),
                Ok(None) if since.passed(ctx, budget) => break None,
                Ok(None) => gs::task::sleep_ms(ctx, ACCEPT_POLL_MS),
                Err(e) => {
                    ctx.log_fmt(format_args!("remote: the listener failed - {}", e.as_str()));
                    req.answer(ctx, &[wire::NOT_YET]);
                    return;
                }
            }
        };
        let Some(conn) = conn else { req.answer(ctx, &[wire::NOT_YET]); continue };
        let ([r0, r1], [c0, c1]) = (ROWS.to_le_bytes(), COLS.to_le_bytes());
        if !req.answer(ctx, &[wire::OPEN, r0, r1, c0, c1]) {
            ctx.log("remote: a caller came and the shell had gone - let go");
            continue;
        }
        ctx.log("remote: a session is open");
        next = session(ctx, conn);
        ctx.log("remote: the session is over");
    }
}

/// The next request, from what was held during a wait on `net-stack` or from the endpoint. `None` for a message that
/// asks for no answer.
fn request(ctx: &ServiceContext, held: Option<Message>) -> Option<Req> {
    let msg = match held { Some(m) => m, None => gs::ipc::recv(ctx) };
    let cap = gs::ipc::take_sent_cap(ctx)?;
    Some(Req { msg, cap })
}

/// Output on its way out: what the shell wrote, with each line's end made the two bytes a terminal needs.
struct Out { buf: [u8; 2 * wire::WRITE_MAX], at: usize, end: usize, last: u8, moved: i64 }

impl Out {
    /// Take one write of the shell's. Called only when empty.
    fn take(&mut self, b: &[u8]) {
        (self.at, self.end) = (0, 0);
        for &c in b.iter().take(wire::WRITE_MAX) {
            if c == b'\n' && self.last != b'\r' { self.buf[self.end] = b'\r'; self.end += 1; }
            self.buf[self.end] = c;
            self.end += 1;
            self.last = c;
        }
    }
    /// Send what is left. False when the connection is gone, or has taken nothing for too long.
    fn push(&mut self, ctx: &ServiceContext, conn: &mut Conn) -> bool {
        let now = gs::task::epoch_secs_monotonic(ctx);
        while self.at < self.end {
            match conn.send(&self.buf[self.at..self.end]) {
                Ok(0) => return now - self.moved < STALLED_SECS,
                Ok(n) => { self.at += n; self.moved = now; }
                Err(_) => return false,
            }
        }
        self.moved = now;
        true
    }
    fn empty(&self) -> bool { self.at == self.end }
}

/// Serve one caller until either side leaves. Returns the request of a shell that started in the meantime.
fn session(ctx: &ServiceContext, mut conn: Conn) -> Option<Req> {
    let mut out = Out { buf: [0; 2 * wire::WRITE_MAX], at: 0, end: 0, last: 0, moved: gs::task::epoch_secs_monotonic(ctx) };
    loop {
        let Some(req) = request(ctx, None) else { continue };
        let up = match req.op() {
            // The shell this session was with has gone, and this is the next one: it gets the next caller.
            wire::START => { let _ = conn.close(); return Some(req); }
            wire::WRITE => {
                let mut up = out.push(ctx, &mut conn);
                let room = out.empty();
                if up && room { out.take(req.body()); up = out.push(ctx, &mut conn); }
                if up { req.answer(ctx, &[wire::OPEN, room as u8]); continue; }
                false
            }
            wire::KEYS => {
                let mut keys = [0u8; 1 + wire::KEYS_MAX];
                match typed(ctx, &mut conn, &mut out, &mut keys[1..], req.wait_ms()) {
                    Some(n) => { req.answer(ctx, &keys[..1 + n]); continue; }
                    None => false,
                }
            }
            _ => false,
        };
        if !up {
            // CLOSED FIRST: this answer ends the shell, and the next one asks at once.
            let _ = conn.close();
            req.answer(ctx, &[wire::OVER]);
            return None;
        }
    }
}

/// What the caller has typed, waiting up to `ms` for the first of it. `None` when the caller has gone.
fn typed(ctx: &ServiceContext, conn: &mut Conn, out: &mut Out, keys: &mut [u8], ms: u64) -> Option<usize> {
    let since = gs::driver::wait::Since::now(ctx);
    loop {
        if !out.push(ctx, conn) { return None; }
        match conn.recv(keys) {
            Ok(0) => {}
            Ok(n) => return Some(n),
            Err(_) => return None,
        }
        if conn.peer_done() != Ok(false) { return None; }
        if since.passed(ctx, gs::driver::wait::Budget::ms(ms)) { return Some(0); }
        gs::task::sleep_ms(ctx, KEY_POLL_MS);
    }
}
