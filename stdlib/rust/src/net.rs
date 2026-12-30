// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network, without the packing.
//!
//! # What this wraps, and what it deliberately does not
//!
//! `net-stack` answers two distinct kinds of request, and only the first is here:
//!
//! 1. **Plain requests to the service**, addressed by a leading opcode byte - resolve a name, ping a
//!    host, run one TCP transaction, ask what our address is. That is this module.
//!
//! 2. **Invocations of a delegated resource capability** (§7.10) - a UDP socket or a TCP listener is
//!    a real kernel capability that `net-stack` mints and grants, and using one means invoking it
//!    with an operation and a right. **That is here now** - `docs/stdlib-design.md` §8 argued for
//!    leaving it out, and the implementation has since crossed that boundary.
//!
//! So: this module gets you a name resolved, a host pinged, a TCP request answered - AND a listening
//! socket. [`Net::socket`], [`Net::listen`], [`Listener::accept`] and [`Conn`] are all here. This
//! header said "It does not get you a listening socket. That boundary is deliberate", which was true
//! when written and is the opposite of the module below it now.
//!
//! # A caution the rest of this library does not need
//!
//! `net-stack`'s request protocol has moved 34 times in three releases. `fs`'s has not. Every opcode
//! below therefore names the `services/net-stack` dispatch arm or constant it mirrors (line numbers
//! are not cited: they rot), and the surface is kept to the operations with a demonstrated caller - because the cost of this module being wrong is not a
//! compile error, it is a machine that quietly talks to the wrong port.

use godspeed_sdk::capability::{CapHandle, RIGHT_READ, RIGHT_WRITE};
use godspeed_sdk::ipc::Message;
use godspeed_sdk::service_context::ServiceContext;

use crate::call;
use crate::error::Error;
use crate::resource::{self, Held};
pub use crate::addr::Ipv4;

// The opcodes, as `services/net-stack` dispatches them (its `pl.first() == Some(&N)` arms).
const OP_RESOLVE: u8 = 1;
const OP_PING: u8 = 3;
const OP_ARP: u8 = 6;
const OP_RENEW: u8 = 8;
const OP_TCP: u8 = 21;
/// Any opcode `net-stack` does not recognise is answered with the status blob. Using an explicitly
/// reserved value rather than a real operation keeps that from being an accident. It is not a
/// guess: `net-stack` lists 0 alongside the real read-only ops in its gateway-retry trigger, so the
/// service already treats it as a request a client legitimately makes.
const OP_STATUS: u8 = 0;

/// The first byte of every request, echoed at byte 0 of the reply so a late answer to an earlier
/// question is recognised rather than read as this one's. A SECOND counter from the filesystem's:
/// the two channels are independent and a tag only has to be unique against its own.
const TAG_BASE: u8 = 0x80;

/// Open a UDP socket, as `net-stack` numbers its operations.
const OP_OPEN_SOCKET: u8 = 2;
/// Listen on a TCP port: `[22, port_hi, port_lo]`.
const OP_LISTEN: u8 = 22;
/// Open an outbound TCP connection held as a capability.
const OP_CONNECT: u8 = 23;

// Operations on a LISTENER capability.
const LOP_ACCEPT: u8 = 0;
const LOP_CLOSE: u8 = 1;

// Operations on a CONNECTION capability.
const COP_RECV: u8 = 0;
const COP_STAT: u8 = 3;
const COP_SEND: u8 = 1;
const COP_CLOSE: u8 = 2;
const COP_SPENT: u8 = 4;

/// Everything after the echoed tag.
/// What `COP_STAT` said of the peer. Its seventh byte is the answer; a shorter reply never said.
fn peer_done(r: Result<Message, Error>) -> Result<bool, Error> {
    match r {
        Ok(m) => body(&m).get(6).map(|&d| d != 0).ok_or(Error::Malformed),
        Err(Error::Revoked) => Ok(true),
        Err(e) => Err(e),
    }
}

/// What a send is answered with: how many of the `offered` bytes were taken, four bytes.
fn accepted(b: &[u8], offered: usize) -> Result<usize, Error> {
    match *b {
        [a, b, c, d, ..] => Ok((u32::from_le_bytes([a, b, c, d]) as usize).min(offered)),
        _ => Err(Error::Malformed),
    }
}

/// Offer a connection more than one message holds, beside the request. [`Error::Busy`] means nothing was asked.
fn send_beside(ctx: &ServiceContext, cap: CapHandle, tag: u8, data: &[u8]) -> Result<usize, Error> {
    let give = &data[..data.len().min(crate::attach::MAX)];
    let mut said = [0u8; 16];
    let cap = crate::cap::Cap::from_handle(cap);
    match crate::attach::invoke(ctx, cap, RIGHT_WRITE, &[tag, NET_SECS as u8, COP_SEND], &mut said, give, &mut [], NET_SECS) {
        // Every way of being finished means one thing to a holder: that connection is over.
        Err(Error::Unreachable | Error::PeerDied) => Err(Error::Revoked),
        Err(e) => Err(e),
        Ok((n, _)) if n > 0 && said[0] == tag => accepted(&said[1..n], give.len()),
        Ok(_) => Err(Error::Malformed),
    }
}

fn body(m: &Message) -> &[u8] {
    let b = m.payload_bytes();
    if b.len() > 1 { &b[1..] } else { &[] }
}

/// A resolve or a TCP transaction crosses the network, so the five-second default is too tight.
/// `net-stack` bounds a DNS resolve by the CLIENT's patience rather than by an attempt count (its
/// own words, and a fix on this branch), which means the number here IS the policy.
pub const NET_SECS: i64 = 10;

/// How long to wait for a datagram sent through a [`Socket`].
///
/// **Longer than `net-stack`'s own worst case for the operation, and that is the whole point.** It
/// retries a datagram `DANCE_TRIES` (6) times at `DANCE_SECS` (2) apiece before answering - so a
/// client waiting ten gives up while the service is still working and reports
/// [`Error::OutcomeUnknown`] about a request that was about to succeed.
///
/// **Why 30 and not 12.** The retry budget reads as 6 x 2 = 12 seconds. It is not: each of those
/// waits bounds itself with
///
/// ```ignore
/// let t0 = self.epoch_secs_monotonic();
/// if self.epoch_secs_monotonic() - t0 >= max_secs { return Timeout }
/// ```
///
/// and `epoch_secs_monotonic` returns WHOLE SECONDS. A "2 second" deadline therefore elapses when
/// the second COUNTER advances by two - anywhere between just over 1s and just under 3s of real
/// time, depending where in the second `t0` fell. The worst case per try is `max_secs + 1`:
///
/// ```text
/// 6 tries x (2 + 1) = up to 18 seconds
/// ```
///
/// which is why 10 and 15 both produced intermittent [`Error::OutcomeUnknown`] and 30 is stable.
///
/// **The general rule, which matters more than this constant: a deadline built from whole-second
/// differences carries up to +1s of slop, so N chained waits of S seconds bound at N x (S + 1).**
/// A budget computed as N x S is short, and being short turns a slow SUCCESS into an unknown
/// outcome - the one error that forbids the retry which would have fixed it.
///
/// That is the worst available false report: `OutcomeUnknown` tells a caller the operation MAY have
/// happened and must not be retried. A deadline shorter than the service's own bound does not bound
/// anything useful - it converts a slow success into an unknown outcome, which is strictly worse
/// than waiting.
pub const SOCKET_SECS: i64 = 30;

/// How long to wait for a TCP transaction through [`Net::tcp`].
///
/// A connect, a request and a response to a host that may be far away and may be slow. `services/
/// shell` used twenty seconds for exactly this before it moved onto this library, and the move to
/// [`NET_SECS`] halved it by accident - which nothing in QEMU is slow enough to notice, and a real
/// site on real hardware certainly is. Restored, and named so it cannot drift again.
pub const TCP_SECS: i64 = 20;

/// The most bytes a [`Stream::send`] moves in one 4 KiB message, less its three bytes of header. Offered more, it takes up to
/// [`attach::MAX`](crate::attach::MAX) at once, beside the message: a request of `net-stack` costs nearly the same whatever it
/// carries, so a sender with much to send offers it in pieces as large as it can.
pub const SEND_MAX: usize = crate::ipc::MAX_BYTES - 3;

/// What the machine currently believes about the network.
///
/// A snapshot, not a subscription: `net-stack` re-reads the link when asked, so a cable pulled since
/// the last call shows up on the next one rather than being cached into a comfortable lie.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Status {
    /// Our address. All zeroes means unconfigured.
    pub ip: Ipv4,
    /// The default gateway.
    pub gateway: Ipv4,
    /// The gateway's MAC, valid only when [`gateway_resolved`](Status::gateway_resolved).
    pub gateway_mac: [u8; 6],
    /// The DNS server, from the lease.
    pub dns: Ipv4,
    /// ARP has resolved the gateway, so traffic can leave.
    pub gateway_resolved: bool,
    /// A ping has succeeded at least once.
    pub ping_ok: bool,
    /// **DHCP granted this address**, as opposed to it being a fallback guess. This is the
    /// difference between configured and merely reachable, and it is the bit worth asserting on: a
    /// receive path that has stopped working shows up here as a stack that never got a lease.
    pub leased: bool,
}

impl Status {
    /// The short answer to "is the network usable": we have a leased address and a resolved gateway.
    pub fn usable(&self) -> bool {
        self.leased && self.gateway_resolved
    }
}

/// A handle to the network service.
///
/// # Authority
///
/// Carries none of its own. Every call rides the caller's existing send capability to `net-stack`,
/// granted by its spawn request (a contract declares it as `ipc_send = ["net-stack"]`, CLAUDE.md
/// 13.6); a task granted none gets [`Error::Unreachable`], exactly as for any peer it
/// cannot reach. **There is no ambient network** (§3.1, and `docs/networking.md` says the same).
pub struct Net<'a> {
    ctx: &'a ServiceContext,
    tag: u8,
    /// Fired once when a request lingers. See [`Net::with_notice`].
    notice: Option<&'a dyn Fn()>,
    /// Where the keys a noticing wait reads (and does not act on) go - see [`Net::keeping`].
    keep: Option<&'a dyn Fn(u8)>,
    /// The command's watch (`call::Watch`); see `Fs::watching`.
    watch: Option<&'a dyn call::Watch>,
}

impl<'a> Net<'a> {
    /// Open a UDP socket and receive a CAPABILITY to it (7.10).
    ///
    /// The returned [`Socket`] is the authority to send through one source port. It is minted by
    /// `net-stack`, validated by the kernel on every use, and revoked when `net-stack` restarts -
    /// at which point operations return [`Error::Revoked`] and you open another.
    ///
    /// **Blocks** up to [`NET_SECS`]. **Authority:** the caller's existing `net-stack` capability;
    /// opening a socket grants nothing the spawn request did not already grant.
    ///
    /// # Errors
    /// - [`Error::Unavailable`] - `net-stack` would not open one. Usually no usable NIC.
    /// - [`Error::Failed`] - it answered without a capability.
    /// - Opening is idempotent from the caller's side, so a no-answer error is safe to retry -
    ///   though it may leave a socket behind in `net-stack`.
    pub fn socket<'n>(&'n mut self) -> Result<Socket<'n, 'a>, Error> {
        let ctx = self.ctx;
        let r = self.call(&[OP_OPEN_SOCKET], NET_SECS)?;
        if body(&r).first() != Some(&1) {
            return Err(Error::Unavailable);
        }
        // The capability rode the reply as an EMBEDDED cap; the kernel placed it in our table on
        // receipt and it is ours to claim or leak.
        let cap = ctx.take_pending_cap().ok_or(Error::Failed)?;
        Ok(Socket { net: self, ctx, cap, held: Held::new() })
    }

    /// The next tag, for the socket capability - which speaks to the SAME service on the SAME
    /// endpoint and must therefore draw from THIS counter rather than start a second one.
    pub(crate) fn next_tag_pub(&mut self) -> u8 {
        self.tag = TAG_BASE.wrapping_add(self.tag.wrapping_sub(TAG_BASE).wrapping_add(1) & 0x3F);
        self.tag
    }

    /// Listen on a TCP port and receive a CAPABILITY to the listener.
    ///
    /// The returned [`Listener`] is the authority to accept connections on one port, and nothing
    /// else. `net-stack` refuses a port already listened on, so two programs cannot silently share
    /// one.
    ///
    /// **Blocks** up to [`NET_SECS`]. **Authority:** the caller's existing `net-stack` capability.
    ///
    /// # Errors
    /// - [`Error::Unavailable`] - `net-stack` would not listen: the port is taken, the listener
    ///   table is full, or there is no usable NIC. Its log says which.
    /// - [`Error::Failed`] - it agreed and sent no capability.
    pub fn listen<'n>(&'n mut self, port: u16) -> Result<Listener<'n, 'a>, Error> {
        let ctx = self.ctx;
        let r = self.call(&[OP_LISTEN, (port >> 8) as u8, port as u8], NET_SECS)?;
        if body(&r).first() != Some(&1) {
            return Err(Error::Unavailable);
        }
        let cap = ctx.take_pending_cap().ok_or(Error::Failed)?;
        Ok(Listener { net: self, ctx, cap, held: Held::new(), closed: false })
    }

    /// Open a TCP connection to `ip:port` and receive a CAPABILITY to it.
    ///
    /// Unlike [`tcp`](Net::tcp), which is one request and one reply, the returned [`Stream`] is a
    /// conversation: send, read, send again, for as long as both ends keep it open. That is what a
    /// protocol with a handshake needs - TLS above all.
    ///
    /// **Blocks** until the connection is established or refused, up to [`TCP_SECS`]. **Authority:**
    /// the caller's existing `net-stack` capability; the connection's capability grants only that
    /// one connection.
    ///
    /// # Errors
    /// - [`Error::Unavailable`] - `net-stack` could not connect: no answer, refused, no usable NIC,
    ///   or its connection table is full. Its log says which.
    /// - [`Error::Failed`] - it agreed and sent no capability.
    pub fn connect<'n>(&'n mut self, ip: Ipv4, port: u16) -> Result<Stream<'n, 'a>, Error> {
        let ctx = self.ctx;
        let req = [OP_CONNECT, ip.0[0], ip.0[1], ip.0[2], ip.0[3], (port >> 8) as u8, port as u8];
        let r = self.call(&req, TCP_SECS)?;
        if body(&r).first() != Some(&1) {
            return Err(Error::Unavailable);
        }
        let link = match body(&r).get(1) { Some(&1) => Some(Link::Cable), Some(&2) => Some(Link::Radio), _ => None };
        let cap = ctx.take_pending_cap().ok_or(Error::Failed)?;
        Ok(Stream { net: self, ctx, cap, held: Held::new(), closed: false, link })
    }

    /// Take a network handle. Cheap, allocates nothing, grants nothing.
    pub fn new(ctx: &'a ServiceContext) -> Net<'a> {
        Net { ctx, tag: TAG_BASE, notice: None, keep: None, watch: None }
    }

    /// A network handle that tells you when a call is taking a while.
    ///
    /// `notice` is fired once, after a couple of seconds, if a request has not been answered. It
    /// takes nothing and returns nothing: it means only "this is lasting". An interactive program
    /// prints `[q] quit` and starts watching the keyboard; a daemon might log it; most programs do
    /// not need it at all.
    ///
    /// This exists because `services/shell` could not otherwise move onto this library without
    /// dropping that affordance on exactly the calls where a person needs it - a `tcp` to an
    /// unreachable host waits the full deadline in silence. Losing that would have been a
    /// regression dressed up as a migration.
    pub fn with_notice(ctx: &'a ServiceContext, notice: &'a dyn Fn()) -> Net<'a> {
        Net { ctx, tag: TAG_BASE, notice: Some(notice), keep: None, watch: None }
    }

    /// Hand every key a noticing wait reads, other than a quit key, to `keep`, in order, instead of
    /// discarding it - as [`Fs::keeping`](crate::fs::Fs::keeping) does (`backlog/fixed/80` H16).
    pub fn keeping(mut self, keep: &'a dyn Fn(u8)) -> Net<'a> {
        self.keep = Some(keep);
        self
    }

    /// Lend this handle the command's watch ([`call::Watch`]): every request then shows the command's
    /// `[q] quit` once the COMMAND has run 2 s, and stops at the next request after a quit. Takes
    /// precedence over a notice; a watch that is not active leaves the handle's own notice, if any, else the
    /// plain wait.
    pub fn watching(mut self, watch: &'a dyn call::Watch) -> Net<'a> {
        self.watch = Some(watch);
        self
    }

    /// Send `[tag, patience, body..]` and return the reply with the tag checked and stripped.
    ///
    /// **The two header bytes are not optional.** `net-stack` strips them from any request of two
    /// bytes or more and echoes the tag back at byte 0, so a request built without them has its
    /// OPCODE eaten as a tag and is dispatched on whatever byte follows. The first draft of this
    /// module got that wrong, and only `status()` worked - because a one-byte request falls below
    /// the strip threshold and reaches the default arm, which answers status anyway.
    ///
    /// The patience byte is this call's deadline, told to the service so it can stop holding a
    /// request its client has already given up on. It is the client's number, which is why it
    /// travels with the request rather than living in the service.
    fn call(&mut self, body: &[u8], secs: i64) -> Result<Message, Error> {
        let mut req = [0u8; 512];
        if 2 + body.len() > req.len() {
            return Err(Error::InvalidInput);
        }
        self.tag = TAG_BASE.wrapping_add(self.tag.wrapping_sub(TAG_BASE).wrapping_add(1) & 0x3F);
        let tag = self.tag;
        req[0] = tag;
        req[1] = secs.clamp(0, 255) as u8;
        req[2..2 + body.len()].copy_from_slice(body);
        let msg = Message::from_bytes(&req[..2 + body.len()]);
        let r = match self.watch {
            // Only the reply carrying THIS request's tag (see `call::request_watched_sifted`).
            Some(w) if w.active() => call::request_watched_sifted(self.ctx, "net-stack", &msg, secs, w,
                &mut |m| m.payload_bytes().first() == Some(&tag))?,
            _ => call::request_within_notice(self.ctx, "net-stack", &msg, secs, self.notice, self.keep)?,
        };
        // A reply whose tag does not match is the answer to a request we already gave up on. Reading
        // it as this one's is how a channel goes "out of step" and every later exchange answers the
        // question before.
        if r.payload_bytes().first() != Some(&tag) {
            return Err(Error::Malformed);
        }
        Ok(r)
    }

    /// What the machine currently believes about the network.
    ///
    /// **Blocks** briefly. **Read-only**, so every no-answer failure is safe to retry.
    pub fn status(&mut self) -> Result<Status, Error> {
        let r = self.call(&[OP_STATUS], call::DEFAULT_SECS)?;
        let b = body(&r);
        if b.len() < 19 {
            return Err(Error::Malformed);
        }
        Ok(Status {
            ip: Ipv4([b[0], b[1], b[2], b[3]]),
            gateway: Ipv4([b[4], b[5], b[6], b[7]]),
            gateway_mac: [b[8], b[9], b[10], b[11], b[12], b[13]],
            gateway_resolved: b[14] & 1 != 0,
            ping_ok: b[14] & 2 != 0,
            leased: b[14] & 4 != 0,
            dns: Ipv4([b[15], b[16], b[17], b[18]]),
        })
    }

    /// Resolve a hostname to an address. A host that is already an address, in dotted-quad
    /// (`192.168.4.40`), is that address, and no name server is asked: a resolver answers "no such
    /// name" for it, which made a link to a machine on the local network fail before it connected.
    ///
    /// **Blocks** up to [`NET_SECS`]: this leaves the machine and a name server may be slow or
    /// absent. **Read-only**, so a retry is always safe.
    ///
    /// # Errors
    /// [`Error::NotFound`] if the name does not resolve. [`Error::OutcomeUnknown`] if no answer
    /// arrives in time - harmless here, since resolving twice costs only time.
    pub fn resolve(&mut self, host: &str) -> Result<Ipv4, Error> {
        if let Some(ip) = Ipv4::parse(host) {
            return Ok(ip);
        }
        let mut req = [0u8; 256];
        let n = host.len().min(req.len() - 1);
        if n != host.len() {
            return Err(Error::InvalidInput);
        }
        req[0] = OP_RESOLVE;
        req[1..1 + n].copy_from_slice(host.as_bytes());
        let r = self.call(&req[..1 + n], NET_SECS)?;
        // `[status, ip(4), frames, udp, timeouts]` (net-stack's op 1): status 1 with the address, 2 when a
        // server answered with no A record, 0 when no server answered. This read the STATUS as the first
        // octet until 2026-10-16, so every address it returned was shifted by a byte - `1.172.67.222` for
        // `172.67.222.x` - and nothing noticed, because nothing called it until the package manager did.
        let b = body(&r);
        match b {
            [1, a, b2, c, d, ..] if [*a, *b2, *c, *d] != [0, 0, 0, 0] => Ok(Ipv4([*a, *b2, *c, *d])),
            [2, ..] => Err(Error::NotFound),
            [0, ..] => Err(Error::Unavailable),
            _ => Err(Error::Malformed),
        }
    }

    /// Send one ICMP echo and wait for the reply.
    ///
    /// **Blocks** up to [`NET_SECS`]. Returns `true` if the host answered.
    ///
    /// A host that does not answer is `Ok(false)`, not an error: silence is a legitimate result from
    /// a reachable network, and conflating it with "the request failed" is how a diagnostic tool
    /// starts lying about which half is broken.
    pub fn ping(&mut self, ip: Ipv4) -> Result<bool, Error> {
        let req = [OP_PING, ip.0[0], ip.0[1], ip.0[2], ip.0[3]];
        let r = self.call(&req, NET_SECS)?;
        Ok(body(&r).first() == Some(&1))
    }

    /// Resolve one host's MAC address on the local link.
    ///
    /// **Blocks.** `Ok(None)` means nothing answered, which on a local link usually means the host
    /// is not there - again a result rather than a failure.
    pub fn arp(&mut self, ip: Ipv4) -> Result<Option<[u8; 6]>, Error> {
        let req = [OP_ARP, ip.0[0], ip.0[1], ip.0[2], ip.0[3]];
        let r = self.call(&req, NET_SECS)?;
        let b = body(&r);
        if b.len() < 7 || b[0] != 1 {
            return Ok(None);
        }
        Ok(Some([b[1], b[2], b[3], b[4], b[5], b[6]]))
    }

    /// One whole TCP transaction: connect, send `request`, read the reply, close.
    ///
    /// Writes the reply into `buf` and returns how many bytes landed there.
    ///
    /// **Blocks** up to [`TCP_SECS`]. **This one changes state on the far side**: it is a request to
    /// somebody else's server, and that server may act on it. On [`Error::OutcomeUnknown`] the
    /// request may have been delivered and acted upon, and re-sending it is a SECOND transaction -
    /// which for anything that is not a plain fetch is exactly the double-submit problem.
    /// [`Error::retry_is_safe`] answers `false` there for that reason.
    ///
    /// # Errors
    /// [`Error::Failed`] if the connection could not be made or was closed with nothing returned.
    pub fn tcp(&mut self, ip: Ipv4, port: u16, request: &[u8], buf: &mut [u8]) -> Result<usize, Error> {
        let mut req = [0u8; 500];
        let head = 7;
        if head + request.len() > req.len() {
            return Err(Error::InvalidInput);
        }
        req[0] = OP_TCP;
        req[1..5].copy_from_slice(&ip.0);
        req[5] = (port >> 8) as u8;
        req[6] = port as u8;
        req[head..head + request.len()].copy_from_slice(request);
        let r = self.call(&req[..head + request.len()], TCP_SECS)?;
        // `[status, bytes...]`: 0 and what came back, or 1 alone for a transaction that failed (its
        // reason is in `net-stack`'s log). A failure was an EMPTY reply until 2026-10-10, which three
        // ports refuse to deliver at all (`backlog/fixed/80` D5, `backlog/fixed/66`).
        let b = match body(&r) {
            [0, rest @ ..] => rest,
            [1, ..] => return Err(Error::Failed),
            _ => return Err(Error::Malformed),
        };
        // Checked BEFORE copying, so `BufferTooSmall` leaves the buffer untouched - the same
        // contract `fs::read_into` gives. A partially-filled buffer plus an error is the worst of
        // both: the caller cannot tell how much of it is real.
        if b.len() > buf.len() {
            return Err(Error::BufferTooSmall);
        }
        buf[..b.len()].copy_from_slice(b);
        Ok(b.len())
    }

    /// Re-run the address dance in place, for a link that came up after boot.
    ///
    /// **Blocks. Changes state**: it may replace the machine's address. On
    /// [`Error::OutcomeUnknown`] call [`status`](Net::status) to find out what happened rather than
    /// renewing again.
    pub fn renew(&mut self) -> Result<(), Error> {
        self.call(&[OP_RENEW], NET_SECS)?;
        Ok(())
    }
}

/// A UDP socket, held as a capability.
///
/// Minted by `net-stack` and validated by the kernel on every use, exactly as a file capability is
/// (7.10). Holding one is the authority to send through it and nothing else: it names one source
/// port, it cannot be widened, and it stops working the moment `net-stack` revokes it or dies.
///
/// # Why it borrows the [`Net`] handle
///
/// The same reason [`File`](crate::file::File) borrows its `Fs`: both speak to one service over one
/// endpoint and must share ONE correlation-tag counter. Two counters can mint the same tag for two
/// exchanges in flight, and the result is not a loud rejection but a stale reply silently accepted
/// as the current answer. The borrow makes that unspellable.
pub struct Socket<'n, 'a: 'n> {
    net: &'n mut Net<'a>,
    ctx: &'a ServiceContext,
    cap: CapHandle,
    held: Held,
}

impl<'n, 'a: 'n> Socket<'n, 'a> {
    /// Send a datagram and return what came back, in `buf`.
    ///
    /// Returns how many bytes of response landed in `buf`. **Zero means nothing answered** - which
    /// is an ordinary outcome for UDP, not an error, and is why this is `Ok(0)` rather than an
    /// `Err`. Nothing is retried on your behalf.
    ///
    /// **Blocks** up to [`SOCKET_SECS`], because the round trip happens inside `net-stack` - it
    /// sends, retries, and waits for the response before replying to us at all.
    ///
    /// **Authority:** this capability's `WRITE` right, checked by the KERNEL before `net-stack` is
    /// reached.
    ///
    /// # The ambiguity, stated
    ///
    /// `net-stack` answers "nothing came back" - and also "not sent at all", when it has no gateway
    /// yet - with a single zero byte, which is byte-identical to a
    /// genuine one-byte response of `0x00`. This reports both as `Ok(0)`. The protocol makes them the
    /// same bytes, so no reading of it can tell them apart; recording that is better than choosing
    /// one and being quietly wrong for the other. (`services/shell` reports the sentinel as one byte
    /// of DATA, which is how `sock` says "received 1 bytes back" about a query nobody answered.)
    ///
    /// # Errors
    /// - [`Error::PermissionDenied`] - this capability does not carry `WRITE`.
    /// - [`Error::Revoked`] - `net-stack` revoked it, or died and was replaced. Open a new one.
    /// - [`Error::BufferTooSmall`] - the response does not fit. **Nothing is retried**; the datagram
    ///   was already sent, so call again only if the peer tolerates a repeat.
    /// - **A send MUTATES the world.** On [`Error::OutcomeUnknown`] the datagram may have left; see
    ///   [`Error::retry_is_safe`], which says no.
    pub fn send_to(&mut self, ip: Ipv4, port: u16, data: &[u8], buf: &mut [u8]) -> Result<usize, Error> {
        let mut body = [0u8; 6 + 1024];
        if 6 + data.len() > body.len() {
            return Err(Error::InvalidInput);
        }
        body[..4].copy_from_slice(&ip.0);
        body[4] = (port >> 8) as u8;
        body[5] = port as u8;
        body[6..6 + data.len()].copy_from_slice(data);

        let tag = self.net.next_tag_pub();
        // The patience byte is THIS call's deadline, so the two cannot disagree - see `Net::call`,
        // which says the same thing about a named request.
        let m = resource::invoke(self.ctx, self.cap, RIGHT_WRITE, tag, Some(SOCKET_SECS as u8),
                                 &body[..6 + data.len()], SOCKET_SECS, &mut self.held)?;
        // `[tag, response..]` - the tag is verified and left in place, so the body starts at 1.
        let b = m.payload_bytes();
        let resp = if b.len() > 1 { &b[1..] } else { &[][..] };
        // The sentinel. See the ambiguity note above.
        if resp.len() <= 1 && resp.first().copied().unwrap_or(0) == 0 {
            return Ok(0);
        }
        if resp.len() > buf.len() {
            return Err(Error::BufferTooSmall);
        }
        buf[..resp.len()].copy_from_slice(resp);
        Ok(resp.len())
    }

    /// Take one message that arrived during an operation and was NOT the reply.
    ///
    /// Drain this in a loop after every operation if your task serves clients - they are real
    /// requests, held rather than dropped, and only you can answer them. A program that serves
    /// nobody always gets `None`.
    pub fn take_held(&mut self) -> Option<crate::ipc::Request> {
        self.held.take()
    }
}

impl<'n, 'a: 'n> Drop for Socket<'n, 'a> {
    /// Drops our handle to the capability.
    ///
    /// **There is no close operation for a UDP socket** - `net-stack` exposes send and nothing else
    /// on this capability - so this releases the local cap-table slot and cannot tell the service
    /// anything. The socket is reclaimed when `net-stack` revokes it or restarts. Recorded rather
    /// than hidden: a reader comparing this with [`File`](crate::file::File), which does close, would
    /// otherwise assume an omission.
    fn drop(&mut self) {
        self.ctx.remove_cap(self.cap);
    }
}

/// A TCP listener, held as a capability.
///
/// Accepting hands over authority - each accepted connection is its own capability - so accepting
/// requires the listener's WRITE right. A read-only listener capability can be held and inspected
/// and cannot take connections.
pub struct Listener<'n, 'a: 'n> {
    net: &'n mut Net<'a>,
    ctx: &'a ServiceContext,
    cap: CapHandle,
    held: Held,
    closed: bool,
}

impl<'n, 'a: 'n> Listener<'n, 'a> {
    /// One invocation on a capability this listener owns, drawing from the one tag counter.
    ///
    /// The patience byte is this call's deadline. `accept` is the reason it has to be there: a server
    /// polling for a caller is a LONG wait on a held capability, and `net-stack` used to put such a
    /// request aside for a fixed 1500 ms and then throw it away while the client waited twenty
    /// seconds for an answer that no longer existed.
    fn call(&mut self, cap: CapHandle, right: u8, body_bytes: &[u8]) -> Result<Message, Error> {
        let tag = self.net.next_tag_pub();
        resource::invoke(self.ctx, cap, right, tag, Some(NET_SECS as u8), body_bytes, NET_SECS,
                         &mut self.held)
    }

    /// Take the next connection, if one is waiting.
    ///
    /// **`Ok(None)` means nobody has connected yet.** That is an ordinary poll result, not an error,
    /// so a server loops on it - and loops rather than blocking so it can still notice its own
    /// deadline, its operator, or a request on its endpoint.
    ///
    /// **Blocks** up to [`NET_SECS`] per call. **Authority:** this listener's `WRITE` right, because
    /// accepting hands over authority.
    ///
    /// # Errors
    /// [`Error::PermissionDenied`] if the capability lacks `WRITE`; [`Error::Revoked`] if
    /// `net-stack` restarted, in which case listen again - the port went with it.
    pub fn accept(&mut self) -> Result<Option<Conn<'_, 'n, 'a>>, Error> {
        let cap = self.cap;
        let r = self.call(cap, RIGHT_WRITE, &[LOP_ACCEPT])?;
        // `[tag, 1]` and an embedded capability, or `[tag, 0]` for nobody yet.
        if body(&r).first() != Some(&1) {
            return Ok(None);
        }
        let conn = self.ctx.take_pending_cap().ok_or(Error::Failed)?;
        let peer = match body(&r) { [_, a, b, c, d, ..] => Some(Ipv4([*a, *b, *c, *d])), _ => None };
        Ok(Some(Conn { lis: self, cap: conn, closed: false, peer }))
    }

    /// Stop listening and release the port.
    ///
    /// Consumes the listener. Dropping one also releases it, but a `Drop` cannot report a failure -
    /// and a port that was not released refuses the next `listen` on it, which is a confusing way to
    /// find out. Close explicitly where it matters.
    pub fn close(mut self) -> Result<(), Error> {
        self.close_inner()
    }

    /// Close as [`Listener::close`] does, and give `each` every message put aside for you, those that came during the
    /// close among them. A program that answers clients closes with this: a plain `close` drops them unanswered.
    pub fn close_held(mut self, mut each: impl FnMut(crate::ipc::Request)) -> Result<(), Error> {
        let r = self.close_inner();
        while let Some(req) = self.take_held() { each(req); }
        r
    }

    fn close_inner(&mut self) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let cap = self.cap;
        let r = self.call(cap, RIGHT_WRITE, &[LOP_CLOSE]).map(|_| ());
        self.ctx.remove_cap(cap);
        r
    }

    /// Take one message that arrived during an operation and was NOT the reply. See
    /// [`Socket::take_held`].
    pub fn take_held(&mut self) -> Option<crate::ipc::Request> {
        self.held.take()
    }
}

impl<'n, 'a: 'n> Drop for Listener<'n, 'a> {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}

/// One accepted TCP connection, held as a capability.
///
/// Borrows its [`Listener`], so one connection is open at a time and the tag counter has a single
/// owner from `Net` down. That is `net listen`'s real model - accept one, answer it, close, accept the
/// next - now enforced rather than remembered.
pub struct Conn<'c, 'n: 'c, 'a: 'n> {
    lis: &'c mut Listener<'n, 'a>,
    cap: CapHandle,
    closed: bool,
    peer: Option<Ipv4>,
}

impl<'c, 'n: 'c, 'a: 'n> Conn<'c, 'n, 'a> {
    /// The address of the machine at the other end. `None` when `net-stack` did not say.
    ///
    /// It says where the packets came from and proves nothing about who sent them.
    pub fn peer(&self) -> Option<Ipv4> { self.peer }

    /// Read whatever has arrived, into `buf`. Returns how many bytes.
    ///
    /// **Zero means nothing has arrived YET**, not end of stream - TCP delivers when it delivers, so
    /// a caller that wants more loops. Nothing here tells "nothing yet" from "the peer has gone":
    /// [`is_closed`](Conn::is_closed) reports only whether THIS handle was closed.
    ///
    /// Any buffer size works: the request tells `net-stack` how much `buf` holds, and it takes no
    /// more than that off the connection, so nothing is read and then lost. One call moves at most
    /// 4095 bytes, one message. (Until 2026-10-10 it asked for everything and dropped what did not fit -
    /// `backlog/fixed/80` G3.)
    ///
    /// **Authority:** this connection's `READ` right.
    pub fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let cap = self.cap;
        let max = buf.len().min(u16::MAX as usize) as u16;
        let [lo, hi] = max.to_le_bytes();
        let r = self.lis.call(cap, RIGHT_READ, &[COP_RECV, lo, hi])?;
        let b = r.payload_bytes();
        let data = if b.len() > 1 { &b[1..] } else { &[][..] };
        // More than was asked for is a peer that did not keep its side - said, not trimmed.
        if data.len() > buf.len() {
            return Err(Error::Malformed);
        }
        buf[..data.len()].copy_from_slice(data);
        Ok(data.len())
    }

    /// Send up to [`attach::MAX`](crate::attach::MAX) bytes. Returns how many were ACCEPTED, which may be fewer than offered, or
    /// none while the other end makes no room.
    ///
    /// Offered more than [`SEND_MAX`], a request that reaches this program meanwhile stays in its own queue and is not in
    /// [`take_held`](Conn::take_held): a program others ask looks there too.
    ///
    /// **A short send is reported, not hidden.** `net-stack`'s send arena is fixed, so a caller
    /// offering more than fits must know how much was taken or it loses the tail without being told
    /// (26.7). Send the remainder on a later call.
    ///
    /// **Authority:** this connection's `WRITE` right.
    pub fn send(&mut self, data: &[u8]) -> Result<usize, Error> {
        let cap = self.cap;
        if data.len() > SEND_MAX {
            match send_beside(self.lis.ctx, cap, self.lis.net.next_tag_pub(), data) {
                Err(Error::Busy) => {}
                r => return r,
            }
        }
        let mut req = [0u8; 1 + SEND_MAX];
        let n = data.len().min(SEND_MAX);
        req[0] = COP_SEND;
        req[1..1 + n].copy_from_slice(&data[..n]);
        accepted(body(&self.lis.call(cap, RIGHT_WRITE, &req[..1 + n])?), n)
    }

    /// How many of the bytes accepted by [`send`](Conn::send) the other end has not yet said it has, at most 65535.
    ///
    /// Zero after the last send is the only word there is that it all arrived: `send` says what was taken in here.
    ///
    /// # Errors
    /// [`Error::Malformed`] or [`Error::Revoked`] when the connection is over, and what was left did not arrive.
    ///
    /// **Authority:** this connection's `READ` right.
    pub fn unsent(&mut self) -> Result<usize, Error> {
        let cap = self.cap;
        match body(&self.lis.call(cap, RIGHT_READ, &[COP_STAT])?) {
            [_, _, _, lo, hi, _, _, ..] => Ok(u16::from_le_bytes([*lo, *hi]) as usize),
            _ => Err(Error::Malformed),
        }
    }

    /// Whether the other end has finished sending, and everything it sent has been read.
    ///
    /// [`recv`](Conn::recv) answers zero both while nothing has arrived and when nothing more will. This tells
    /// them apart, so ask it after a zero. The peer may still be reading: `true` says only that it sends no more.
    ///
    /// A connection already released answers `true`: its handle is stale because it is over.
    ///
    /// **Authority:** this connection's `READ` right.
    pub fn peer_done(&mut self) -> Result<bool, Error> {
        let cap = self.cap;
        peer_done(self.lis.call(cap, RIGHT_READ, &[COP_STAT]))
    }

    /// Take one message that arrived during an operation and was NOT the reply. See
    /// [`Socket::take_held`].
    pub fn take_held(&mut self) -> Option<crate::ipc::Request> {
        self.lis.take_held()
    }

    /// Whether [`close`](Conn::close) has already been called on this handle.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Close the connection.
    ///
    /// Consumes the handle. Dropping also closes, and cannot report the outcome.
    pub fn close(mut self) -> Result<(), Error> {
        self.close_inner()
    }

    /// Close as [`Conn::close`] does, and give `each` every message put aside for you, those that came during the
    /// close among them. A program that answers clients closes with this: a plain `close` drops them unanswered.
    pub fn close_held(mut self, mut each: impl FnMut(crate::ipc::Request)) -> Result<(), Error> {
        let r = self.close_inner();
        while let Some(req) = self.take_held() { each(req); }
        r
    }

    fn close_inner(&mut self) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let cap = self.cap;
        let r = self.lis.call(cap, RIGHT_WRITE, &[COP_CLOSE]).map(|_| ());
        self.lis.ctx.remove_cap(cap);
        r
    }
}

impl<'c, 'n: 'c, 'a: 'n> Drop for Conn<'c, 'n, 'a> {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}

/// One outbound TCP connection, held as a capability. See [`Net::connect`].
///
/// Where `net-stack`'s time went, from [`Stream::spent`]: milliseconds and counts.
///
/// **The count is the service's, not one connection's.** It starts at the first read of a connection and
/// starts again when a connection that was read is released (about 2 s after its close), so two answers are
/// compared by the caller: a later one with fewer `reads` means the count started again in between, and the
/// difference measures nothing. The parts do not overlap. What `ms` holds beside `read_ms` and `poll_ms` is
/// `net-stack` waiting to be asked.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default)]
#[non_exhaustive]
pub struct Spent {
    /// Since the count began.
    pub ms: u32,
    /// Reads answered, and the time answering them with the polls they ran left out.
    pub reads: u32,
    pub read_ms: u32,
    /// Poll steps, and all the time in them: what is below is part of it.
    pub polls: u32,
    pub poll_ms: u32,
    /// Asks of the network driver for frames, the time they took, the frames they brought, and the asks that
    /// brought none.
    pub drains: u32,
    pub drain_ms: u32,
    pub frames: u32,
    pub drains_empty: u32,
    /// Frames handed to the driver to send, and the time.
    pub sends: u32,
    pub send_ms: u32,
    /// Gaps in what arrived (something lost or late), and the time the data waited behind them.
    pub gaps: u32,
    pub gap_ms: u32,
    /// Data segments that came ahead of a gap, and ones already had (a retransmission).
    pub segs_ahead: u32,
    pub segs_again: u32,
    /// This connection's bytes sent and not yet acknowledged by the peer.
    pub unacked: u32,
}

/// Borrows its [`Net`], so the tag counter has one owner while the connection is open.
pub struct Stream<'n, 'a: 'n> {
    net: &'n mut Net<'a>,
    ctx: &'a ServiceContext,
    cap: CapHandle,
    held: Held,
    closed: bool,
    link: Option<Link>,
}

/// Which link a connection was opened over, as `net-stack` said when it connected ([`Stream::link`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The ethernet cable.
    Cable,
    /// The radio (wifi), which carries the frames only while the cable is out.
    Radio,
}

impl<'n, 'a: 'n> Stream<'n, 'a> {
    /// Which link carried this connection when it opened: the cable or the radio. `None` when `net-stack` did
    /// not say (the link was down as it answered, or it is older than this answer).
    ///
    /// **What was true at the connect, not now.** The cable always wins, so plugging it in or pulling it out
    /// moves the frames to the other link, and `net-stack` ends this connection when it does
    /// ([`Error`] on the next call): a connection never carries on over a link other than the one named here.
    pub fn link(&self) -> Option<Link> {
        self.link
    }

    fn call(&mut self, right: u8, body_bytes: &[u8]) -> Result<Message, Error> {
        let tag = self.net.next_tag_pub();
        resource::invoke(self.ctx, self.cap, right, tag, Some(NET_SECS as u8), body_bytes, NET_SECS, &mut self.held)
    }

    /// Read whatever has arrived, into `buf`, and return how many bytes.
    ///
    /// **Zero means nothing has arrived yet**, exactly as for [`Conn::recv`]: TCP delivers when it
    /// delivers, and a caller that needs more waits a little and asks again. A connection the peer
    /// closed and that has been read to the end is released by `net-stack`, after which this returns
    /// [`Error::Revoked`] - that is the end of the stream.
    ///
    /// One call moves at most 4095 bytes, one message, so a buffer of 4 KiB is what a download wants.
    /// **Authority:** this connection's `READ` right.
    pub fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let max = buf.len().min(u16::MAX as usize) as u16;
        let [lo, hi] = max.to_le_bytes();
        let r = self.call(RIGHT_READ, &[COP_RECV, lo, hi])?;
        let b = r.payload_bytes();
        let data = if b.len() > 1 { &b[1..] } else { &[][..] };
        if data.len() > buf.len() {
            return Err(Error::Malformed);
        }
        buf[..data.len()].copy_from_slice(data);
        Ok(data.len())
    }

    /// Whether the other end has finished sending, and everything it sent has been read.
    ///
    /// [`recv`](Stream::recv) answers zero both while nothing has arrived and when nothing more will. This tells
    /// them apart, so ask it after a zero. The peer may still be reading: `true` says only that it sends no more.
    ///
    /// A connection already released answers `true`: its handle is stale because it is over.
    ///
    /// **Authority:** this connection's `READ` right.
    pub fn peer_done(&mut self) -> Result<bool, Error> {
        peer_done(self.call(RIGHT_READ, &[COP_STAT]))
    }

    /// Send up to [`attach::MAX`](crate::attach::MAX) bytes and return how many were ACCEPTED, which may be fewer, or none while
    /// `net-stack`'s send buffer is full. Send the rest on a later call; nothing is dropped silently.
    ///
    /// **Authority:** this connection's `WRITE` right.
    pub fn send(&mut self, data: &[u8]) -> Result<usize, Error> {
        if data.len() > SEND_MAX {
            match send_beside(self.ctx, self.cap, self.net.next_tag_pub(), data) {
                Err(Error::Busy) => {}
                r => return r,
            }
        }
        let mut req = [0u8; 1 + SEND_MAX];
        let n = data.len().min(SEND_MAX);
        req[0] = COP_SEND;
        req[1..1 + n].copy_from_slice(&data[..n]);
        accepted(body(&self.call(RIGHT_WRITE, &req[..1 + n])?), n)
    }

    /// Where `net-stack`'s time has gone since its count began, and this connection's bytes not yet
    /// acknowledged: no data moves. See [`Spent`] for what is counted and when the count starts again.
    ///
    /// **Authority:** this connection's `READ` right.
    pub fn spent(&mut self) -> Result<Spent, Error> {
        let r = self.call(RIGHT_READ, &[COP_SPENT])?;
        let b = body(&r);
        if b.len() < 1 + 4 * 16 || b[0] != 1 {
            return Err(Error::Malformed);
        }
        let v = |k: usize| u32::from_le_bytes([b[1 + 4 * k], b[2 + 4 * k], b[3 + 4 * k], b[4 + 4 * k]]);
        Ok(Spent {
            ms: v(0), reads: v(1), read_ms: v(2), polls: v(3), poll_ms: v(4), drains: v(5), drain_ms: v(6),
            frames: v(7), drains_empty: v(8), sends: v(9), send_ms: v(10), gaps: v(11), gap_ms: v(12),
            segs_ahead: v(13), segs_again: v(14), unacked: v(15),
        })
    }

    /// Close the connection: `net-stack` sends what is still queued, then its FIN.
    ///
    /// Consumes the handle. Dropping also closes, and cannot report the outcome.
    pub fn close(mut self) -> Result<(), Error> {
        self.close_inner()
    }

    fn close_inner(&mut self) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let r = self.call(RIGHT_WRITE, &[COP_CLOSE]).map(|_| ());
        self.ctx.remove_cap(self.cap);
        r
    }

    /// Take one message that arrived during an operation and was NOT the reply. See
    /// [`Socket::take_held`].
    pub fn take_held(&mut self) -> Option<crate::ipc::Request> {
        self.held.take()
    }
}

impl<'n, 'a: 'n> Drop for Stream<'n, 'a> {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}
