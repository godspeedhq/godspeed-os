// SPDX-License-Identifier: Apache-2.0
//! The two kinds of connection this program's web clients use: plain http and TLS, behind one [`Http`], so
//! `net speed` (`speed.rs`) and `upload` (`upload.rs`) send a body the same way. Moved here from `speed.rs`
//! when `upload` became its second user (`backlog/fixed/140`): one sender of a body, not two.

use godspeed::{self as gs, ServiceContext};

use crate::config;
use crate::download::Setup;
use crate::http::{head_end, parse_head, Body, Head};
use crate::https::{self, Fail, HEAD_MAX};

// ---- THE CONNECTIONS, plain and TLS ----------------------------------------------------------------------------------------

/// What both kinds of connection do: a GET, a body sent (`POST` or `PUT`), and `net-stack`'s count.
pub(crate) trait Http {
    fn get(&mut self, path: &str, on_head: &mut dyn FnMut(&Head) -> bool, sink: &mut dyn FnMut(&[u8]) -> bool)
        -> Result<Head, Fail>;
    fn post(&mut self, method: &str, path: &str, len: u64, fill: &mut dyn FnMut(&mut [u8]) -> usize, sent: &mut dyn FnMut(u64))
        -> Result<Option<Head>, Fail>;
    fn spent(&mut self) -> Option<gs::net::Spent>;
    fn timing(&self) -> https::Timing;
    fn ip(&self) -> [u8; 4];
    fn link(&self) -> Option<gs::net::Link>;
}

impl Http for https::Session<'_, '_, '_, '_> {
    fn get(&mut self, path: &str, on_head: &mut dyn FnMut(&Head) -> bool, sink: &mut dyn FnMut(&[u8]) -> bool)
        -> Result<Head, Fail> { self.get_sized(path, on_head, sink) }
    fn post(&mut self, method: &str, path: &str, len: u64, fill: &mut dyn FnMut(&mut [u8]) -> usize, sent: &mut dyn FnMut(u64))
        -> Result<Option<Head>, Fail> { https::Session::post(self, method, path, len, fill, sent) }
    fn spent(&mut self) -> Option<gs::net::Spent> { https::Session::spent(self) }
    fn timing(&self) -> https::Timing { self.timing }
    fn ip(&self) -> [u8; 4] { self.ip }
    fn link(&self) -> Option<gs::net::Link> { self.link }
}

/// A plain HTTP connection kept alive across requests, waiting as `https.rs` waits (`https::idle`).
pub(crate) struct Plain<'s, 'n, 'c> {
    ctx: &'c ServiceContext,
    host: &'c str,
    stream: &'s mut gs::net::Stream<'n, 'c>,
    timeout: u32,
    moved_at: i64,
    broken: bool,
    timing: https::Timing,
    ip: [u8; 4],
    link: Option<gs::net::Link>,
}

pub(crate) fn plain_session<T>(ctx: &ServiceContext, host: &str, port: u16, timeout: u32,
                    f: impl FnOnce(&mut Plain<'_, '_, '_>) -> T) -> Result<T, Fail> {
    let mut net = gs::net::Net::new(ctx);
    let ip = net.resolve(host).map_err(Fail::Resolve)?;
    let mut stream = net.connect(ip, port).map_err(|_| Fail::Connect)?;
    let link = stream.link();
    let r = {
        let mut s = Plain { ctx, host, stream: &mut stream, timeout, moved_at: gs::task::uptime_secs(ctx), broken: false,
                            timing: https::Timing::default(), ip: ip.0, link };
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

    fn post(&mut self, method: &str, path: &str, len: u64, fill: &mut dyn FnMut(&mut [u8]) -> usize, sent: &mut dyn FnMut(u64))
        -> Result<Option<Head>, Fail> {
        if self.broken { return Err(Fail::Closed); }
        self.moved_at = gs::task::uptime_secs(self.ctx);
        let mut req = [0u8; 512];
        let n = https::post_request(&mut req, method, self.host, path, len);
        self.send_all(&req[..n])?;
        // One send each: a piece a few bytes over what a send takes would cost a second request for its tail.
        let mut piece = [0u8; gs::net::SEND_MAX];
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
    fn link(&self) -> Option<gs::net::Link> { self.link }
}

/// The `via` row of a card: which link a transfer used, so nobody has to type `net` to know (backlog/fixed/140).
pub(crate) fn via_row(r: &mut crate::Rows, link: Option<gs::net::Link>) {
    match link {
        Some(gs::net::Link::Cable) => r.row("via", "cable", "the ethernet cable"),
        Some(gs::net::Link::Radio) => r.row("via", "wifi", "the radio - the cable is out"),
        None => r.row("via", "not said", "net-stack did not say which link when it connected"),
    }
}

/// Open a connection to the target, plain or TLS, and run `f` on it.
pub(crate) fn open<T>(ctx: &ServiceContext, u: &config::Url<'_>, tls: bool, setup: &Setup<'_>,
           f: &mut dyn FnMut(&mut dyn Http) -> T) -> Result<T, Fail> {
    if tls {
        // Checked by the caller: an https target is not tried without the clock.
        let now = setup.now.unwrap_or(0);
        https::session(ctx, u.host, u.port, https::Known::Name { roots: setup.roots, now }, setup.timeout, |s| f(s))
    } else {
        plain_session(ctx, u.host, u.port, setup.timeout, |s| f(s))
    }
}
