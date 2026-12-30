// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! net-stack - the model-AGNOSTIC half of networking (docs/networking.md, Phase 2).
//!
//! nic-driver knows one NIC and speaks raw Ethernet frames; net-stack knows no hardware and speaks
//! ARP/IPv4/ICMP/UDP/DHCP/DNS/TCP over those frames. The seam between them is the **frame interface**:
//! a request/reply (§8.2) where a multi-byte request payload IS a frame to transmit (answered with one
//! status byte) and a one-byte request is an op - [3] status, [4] one received frame, [9] a batch of
//! them. So the protocols live HERE, in net-stack, over raw frames - not in the driver. This is Commandment X: the driver is mechanism (put bytes on the wire), the protocol is
//! policy (what the bytes mean), and they live in different services.
//!
//! Phase 2 progress (history; UDP, the socket capability, DHCP, DNS and TCP have all landed since):
//!  - step 1: ARP - resolve the QEMU user-net gateway (10.0.2.2) to its hardware address.
//!  - step 2 (this commit): ICMP - PING the gateway. Build an ICMP echo request inside an IPv4 packet
//!    inside an Ethernet frame (to the MAC ARP just resolved), send it THROUGH nic-driver, and read
//!    back the echo REPLY. That is the networking analogue of v1's ping/pong milestone: a request
//!    goes out on the wire and a real reply comes back - three protocol layers, all in net-stack, all
//!    over the capability-mediated frame interface. UDP + the socket capability build on this next.

#![no_std]
#![no_main]

use gs::{Error, ServiceContext};
use gs::ipc::Message;
use godspeed::cap::Cap;
use godspeed::driver::wait::{Deadline, Budget};

use godspeed as gs;

/// Counter ticks in `ms` milliseconds, for the deadlines this service keeps in counter units (the
/// stash's per-request patience, the poll and pass timers). Never 0, and 1 on a machine whose counter
/// the kernel could not calibrate - the floor the SDK's `duration_cycles` had, kept so a converted
/// deadline behaves exactly as it did.
fn ticks_ms(ctx: &ServiceContext, ms: u64) -> u64 {
    let per_10ms = gs::driver::wait::ticks_per_10ms(ctx);
    if per_10ms == 0 {
        return 1;
    }
    (per_10ms.saturating_mul(ms) / 10).max(1)
}

// Our MAC is LEARNED from the NIC, never hardcoded (audit U9 / Commandment III). The controller's
// burned-in MAC is the one source of truth for our hardware identity; nic-driver reads it (RTL8168
// IDR0-5 / e1000 RAL0-RAH0) and returns it in the `[3]` status reply, and `learn_our_mac` threads it
// through the frame builders as `our_mac`. Previously a hardcoded QEMU default (52:54:00:12:34:56) rode
// on the driver's promiscuous RX forgiving a spoofed source; advertising the real MAC is what every
// real stack does and drops the second source of truth. A zero MAC (no NIC) => stay unconfigured.
// QEMU user-net: the guest is 10.0.2.15, the virtual gateway (which answers ARP + ICMP) is 10.0.2.2.
const FALLBACK_IP: [u8; 4] = [10, 0, 2, 15]; // used ONLY if DHCP returns no offer (no NIC)
const GATEWAY_IP:  [u8; 4] = [10, 0, 2, 2];

/// TCP lives in its own module: `docs/tcp-design.md` explains why, and it keeps the protocol
/// separable from the request/response services around it.
mod resend;
mod tcp;
#[cfg(feature = "bad-network")]
mod badnet;

/// The 16-bit one's-complement checksum used by IPv4 and ICMP (RFC 1071): sum the 16-bit big-endian
/// words, fold the carries, invert. The field being covered must be zero when this is computed.
fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut i = 0;
    while i + 1 < data.len() {
        sum += ((data[i] as u32) << 8) | (data[i + 1] as u32);
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Bounded dance (§26.7): a frame round-trip is a synchronous call that blocks until nic-driver
/// replies. A driver with no working TX/RX (Stage A) may never answer a *frame* (even while it answers
/// other requests), so the dance uses a wall-clock deadline + a finite retry - a silent driver DEGRADES
/// the dance instead of wedging the whole service before it can serve (the T630 hang). The call returns
/// the instant a reply arrives (QEMU is unaffected); the deadline only bounds the no-reply case.
const DANCE_SECS:  i64 = 2;
/// Short deadline for INTERACTIVE nic-driver queries - the link check and the ICMP echo wait. A healthy
/// nic-driver answers in ms and a live 8.8.8.8 reply is ~15 ms, so 1 s is generous; the point is that when
/// the cable is unplugged (the nic-driver goes slow on RDU-recovery) `ping` gives up in ~1 s per query and
/// shows "no link" fast, instead of each query stalling at the 2 s DANCE budget. The boot DANCE keeps 2 s.
const LINK_SECS:   i64 = 1;
/// A ping reply may be delivered a ping or two behind the request that produced it (residual RX
/// delivery lag), so a reply matches the current seq OR one within this small BACKWARD window - the set
/// of still-outstanding echoes. Small enough that a stale reply from a dead link still cannot match.
const SEQ_MATCH_WINDOW: u16 = 4;
// A few tries per step: on a LIVE network the first frame back can be a background broadcast, so a step
// retries past stray frames (each retry is fast - a frame is already waiting) to find its real reply.
const DANCE_TRIES: u32 = 6;
// DNS collects frames after ONE query TX (the [4] RX-only path): frames pulled without
// re-transmitting, so a reply behind stray broadcasts is caught (a re-TX would drain+discard it).
//
// THE CLOCK BOUNDS THESE POLL LOOPS, NOT A COUNT - a `gs` paced `Deadline`, which falls back to as many
// looks as the pace fits into the budget only on a machine whose clock is uncalibrated. Both loops were
// bounded by a fixed twelve polls, and a count is not a duration in EITHER direction: twelve polls that
// each waited out a silent driver cost 24 seconds on a Dell Wyse, and twelve that each came back empty
// at once cost 130 ms. The second is what happened once `e3fcf7ed` let an empty drain answer instantly
// on every port: on the T630 a cold lookup slower than 130 ms failed in a quarter second with
// "0 frames, 0 UDP, 0 timeouts" while its client still had six seconds of patience left. The Pi 2 had
// always answered empty drains at once and carried the same limit, behind resolvers fast enough not to
// show it.

/// What `udp_roundtrip` will wait for its reply. Its one client (`sock`, through `gs::net`) waits
/// `SOCKET_SECS` (30 s), so this answers well inside that; it is held in the serve loop, so it is kept
/// to the order of the DNS budget rather than the client's whole patience.
const UDP_BUDGET_MS: u64 = 3000;

/// The shortest deadline any CLIENT gives a single net-stack request.
///
/// The shell's `net resolve` is the one: `NET_RESOLVE_SECS` (8) in `services/shell`. It is restated here because this
/// service cannot see that constant and the relationship between them is load-bearing.
const CLIENT_MIN_DEADLINE_SECS: i64 = 8;

/// Time reserved, out of the client's patience, for the answer to travel back and be read.
///
/// Without it a budget equal to the client's deadline is still too long: this service would finish at
/// the exact moment the caller gives up, and the reply would land stale anyway.
const DNS_REPLY_MARGIN_SECS: i64 = 2;

/// **Corrected 2026-10-08: nothing reads this as a budget any more.** It said it was the default budget
/// for a resolve whose request carries no patience byte; that default is `CLIENT_MIN_DEADLINE_SECS`, and
/// since `20e43490` each server's wait is the client's patience less `DNS_REPLY_MARGIN_SECS`, halved - 3 s
/// each for the shell's 8. What still reads this number is the assertion below and `scripts/facts_check.py`'s
/// budget ordering: the rule they state is right, and the number they check bounds nothing. Recorded
/// rather than removed, because removing it changes a gate (CLAUDE.md 21).
///
/// The rule, as it was written:
///
/// **THIS MUST BE LESS THAN THE CLIENT'S DEADLINE, and that is the whole point.** When this service
/// can spend longer on a request than its caller will wait, the caller ALWAYS gives up first and the
/// answer lands afterwards as a stale reply - which does not merely waste the work, it DESYNCS the
/// stream. The next request then receives the previous one's answer, is rejected by the correlation
/// tag, times out, and the gap never closes. Observed on the Wyse:
///
/// ```text
/// net: resolving ...
/// net-stack: a client request met mid-question to nic-driver was dropped ... (drop #1 .. #8)
/// net: net-stack did not answer the resolve
/// shell: discarded a net-stack reply for tag 4 while awaiting 6 (overtaken)
/// ```
///
/// Answering "no DNS reply" in four seconds is strictly better than answering correctly in
/// twenty-four, because at twenty-four nobody is listening and the damage outlives the request
/// (§26.7: a visible timeout beats indefinite waiting; Commandment V, one layer up).
///
/// This is the same ordering `backlog/28` established for the stash budgets
/// (`POLL_BUDGET_MS < HOLD_MS < shortest client deadline`) - DNS was simply never brought into it.
const DNS_BUDGET_SECS: i64 = 4;
/// How long a DNS query goes unanswered before it is asked again, within the same budget (`dns_resolve`).
/// A resolver answers in tens of milliseconds; a second's silence is a lost datagram, not a slow server.
const DNS_RESEND_MS: u64 = 1000;
const _: () = assert!(DNS_BUDGET_SECS < CLIENT_MIN_DEADLINE_SECS,
    "net-stack must answer a DNS request - even to say it failed - BEFORE its client stops waiting, \
     or every late answer desyncs the reply stream");
// (PING_RX_TRIES removed: the "look past a stray broadcast" retry loop is replaced by nic-driver's [9]
// BATCH RX drain - one bounded round-trip that returns several frames for `ping` to scan, instead of N
// slow per-frame re-queries. See `ping` and the BATCH_MAX doc in services/nic-driver.)
/// Max ICMP echo DATA bytes `ping` will send (the Windows default is 32). Bounds the frame buffer.
const PING_MAX_PAYLOAD: usize = 1024;

/// A STATUS query (op 3: MAC + link), with the receive channel cleared first.
///
/// Only status queries do this, and the distinction matters. When a `nic_req` times out its reply is
/// not cancelled - the driver still answers, and that answer arrives later, unread, so the NEXT request
/// takes it as its own and every request after that is one question out of step. On hardware that
/// showed as `learn_our_mac` reading a link-status reply, finding zeros where a MAC should be, and
/// net-stack reporting "no NIC MAC yet (driver absent/not ready)" while the driver was up and had
/// logged the MAC at boot.
///
/// **Why not on every request.** A driver reply to op 9 CARRIES RECEIVED FRAMES. Discarding one to
/// clear the channel throws away packets - which is what happened when this drain sat in the shared
/// `nic_req`: DHCP completed (OFFER, then ACK, the lease is ours) and the very next step, ARP for the
/// gateway, got no reply, because the batch holding it had been drained as "stale". The desync is worth
/// clearing; the frames are not worth losing. So the clear is confined to the query whose answer is
/// pure state and whose loss costs nothing.
///
/// A client request carries a reply cap; a driver reply does not. That is what separates them here -
/// a distinction the protocol already makes. The STALE DRIVER REPLY is what this clear exists to
/// discard, so it is discarded. A CLIENT REQUEST is dropped with its cap reclaimed and counted, which
/// is `docs/net-tags-design.md` phase-2 behaviour: it times out and retries, which is defined and
/// recoverable, where consuming it corrupts both sides silently.
/// Which link carries the frames, as nic-driver's status says it: 1 the cable, 2 a radio on the board, 3 a USB
/// dongle's radio, 0 not said (no answer, or a link that is down). A nine-byte answer is a backend with a radio bridge and names it in its last
/// byte (`Carrier`, nic-driver's `radio.rs`); an eight-byte or long answer is a backend with a cable only.
fn link_carrier(ctx: &ServiceContext, pending: &mut Displaced) -> u8 {
    match nic_status_req(ctx, pending, &Message::from_bytes(&[3u8]), LINK_SECS) {
        Some(r) => {
            let p = r.payload_bytes();
            match p.len() {
                9 => if (1..=3).contains(&p[8]) { p[8] } else { 0 },
                n if n == 8 || n >= 15 => if p[7] != 0 { 1 } else { 0 },
                _ => 0,
            }
        }
        None => 0,
    }
}

fn nic_status_req(ctx: &ServiceContext, pending: &mut Displaced, msg: &Message, secs: i64) -> Option<Message> {
    while let Some(m) = gs::ipc::try_recv(ctx) {
        // Read the badge for EVERY message, not only the ones with a reply cap. It reads and CLEARS,
        // so a badge left unread here would still be sitting there when the next message arrives and
        // would be attributed to it - a socket invocation misread onto an unrelated request.
        let badge = gs::resource::last_badge(ctx);
        if let Some(cap) = gs::ipc::take_sent_cap(ctx) {
            pending.note(ctx, &m, badge, cap);
        }
    }
    let r = nic_req(ctx, pending, msg, secs);
    if msg.payload_bytes() == [3u8] {
        // Nine bytes name the carrier last; any other answer is a cable's (`link_carrier`).
        pending.cable = r.as_ref().is_some_and(|r| {
            let p = r.payload_bytes();
            if p.len() == 9 { p[8] == 1 } else { p.len() > 7 && p[7] != 0 }
        });
    }
    r
}

/// The most frames `nic_push` hands over before one is waited for. Under `nic-driver`'s queue of 16, so there is room for
/// what else is asked of it.
const PUSH_RUN: usize = 8;

/// Hand `nic-driver` a frame and do not wait for its answer: `[SEND, frame]`, without a reply capability. False when it was not
/// queued - ask instead (`nic_req_ms`), which waits.
///
/// A question and its answer cost 70 to 130 us, a frame at a time, and that was all but the whole of an upload's time on a
/// gigabit link (backlog/fixed/217). Nothing is lost by not waiting: nobody reads the answer to a send, and TCP finds a frame that went
/// missing whoever lost it. Whoever pushes waits for something soon (`PUSH_RUN`, or the poll's next ask for frames), so the
/// driver is never run far ahead of.
///
/// ONLY OVER THE CABLE: while `nic-driver` asks a radio it waits for the next message without a capability, and takes a frame
/// pushed at that moment for the radio's answer.
fn nic_push(ctx: &ServiceContext, pending: &Displaced, frame: &[u8]) -> bool {
    if !pending.cable || pending.nic_gone { return false; }
    #[cfg(feature = "bad-network")]
    let spoiled = badnet::sent(ctx, &Message::from_bytes(frame));
    #[cfg(feature = "bad-network")]
    let frame = spoiled.as_ref().map_or(frame, |m| m.payload_bytes());
    let mut out = [0u8; 1 + 1600];
    let Some(to) = out.get_mut(1..1 + frame.len()) else { return false };
    to.copy_from_slice(frame);
    out[0] = gs::driver::net::SEND;
    gs::ipc::try_send(ctx, "nic-driver", &Message::from_bytes(&out[..1 + frame.len()])).is_ok()
}

/// A busy nic-driver is congestion, not absence: back off briefly and re-ask, up to a bound.
///
/// (Note 2026-10-09: a comment here once said this pacing was GONE because `nic_req` went through the
/// kernel's `CallDeadline`. `nic_req` does not - see `nic_req_inner` - and a full queue still comes back
/// as `Error::Busy` (the SDK's `DeadlineOutcome::QueueFull`), which is what these two bound.)
const NIC_BUSY_MS: u64 = 2;
const NIC_BUSY_TRIES: u32 = 8;

/// Send a request to nic-driver and await the reply, RECOVERING from a nic-driver restart (audit M3).
/// If the cached send cap has gone stale - nic-driver was killed and respawned (a real event:
/// `chaos max-carnage nic-driver`), so its endpoint generation bumped - the first attempt fails. We then
/// reacquire the driver by name from the kernel directory (§14.3) and retry once; a timeout reacquires
/// too (see `nic_req_inner`). Returns `None` only if the driver is genuinely absent or silent past the
/// deadline. Without it a configured stack never self-heals after a driver restart on the
/// ping/net/dns/arp surface - it needs a manual `net renew`.
fn nic_req(ctx: &ServiceContext, pending: &mut Displaced, msg: &Message, secs: i64) -> Option<Message> {
    // Timed from the side that pays: an exchange with the NIC that takes over 300 ms is named with the
    // op it asked, because every client request that arrives meanwhile is held behind it.
    let t0 = gs::driver::wait::ticks(ctx);
    let r = nic_req_inner(ctx, pending, msg, secs);
    let t1 = gs::driver::wait::ticks(ctx);
    let per_ms = ticks_ms(ctx, 1);
    let took_ms = t1.wrapping_sub(t0) / per_ms;
    if took_ms >= 300 {
        // Both ends print the same clock (cycles since boot, in ms) so the log can say whether the
        // request arrived at nic-driver late or its answer came back late.
        ctx.log_fmt(format_args!(
            "net-stack: the NIC exchange for op {} took {} ms ({}) - sent at {} ms, answered at {} ms",
            msg.payload_bytes().first().copied().unwrap_or(0), took_ms,
            if r.is_some() { "answered" } else { "no answer" }, t0 / per_ms, t1 / per_ms));
    }
    r
}

fn nic_req_inner(ctx: &ServiceContext, pending: &mut Displaced, msg: &Message, secs: i64) -> Option<Message> {
    if pending.nic_absent(ctx) {
        return None;
    }
    #[cfg(feature = "bad-network")]
    let spoiled = badnet::sent(ctx, msg);
    #[cfg(feature = "bad-network")]
    let msg = spoiled.as_ref().unwrap_or(msg);
    // A plain bounded request (`gs::call::request_once_sifted`, in `sifted_req`), NOT the `Call`
    // primitive. Switching this to `Call`
    // during the x86 work is what stopped Pi 2 networking, and it was isolated by elimination on
    // hardware: with `Call`, nic-driver answers with an EMPTY status - no MAC, no link - so
    // net-stack never configures, DHCP never runs and every ping dies. Measured on the same board
    // and cable, with the drain loops and the serving otherwise identical: `Call` gives 0 frames
    // addressed to us, this gives 70 (2 ARP, 68 IPv4), a lease, and replies.
    //
    // WHY it fails is NOT yet established, and this comment will not pretend otherwise. `Call` is
    // the more correct primitive in principle - it dequeues the reply matched to its reply cap,
    // instead of taking whatever is next and possibly eating a client's request (CLAUDE.md §8.2).
    // Something about it does not hold on this path, and finding out is worth doing properly rather
    // than guessing at, which has already cost a day here.
    //
    // The x86 reason for the `Call` switch was that a plain recv could consume an unrelated client
    // request. That hazard is real, so this is a KNOWN debt, not a clean revert: recorded here
    // rather than closed (§26.7).
    for _ in 0..NIC_BUSY_TRIES {
        match sifted_req(ctx, pending, msg, secs) {
            Ok(r) => return Some(r),
            Err(Error::Busy) => {
                gs::task::sleep_ms(ctx, NIC_BUSY_MS);
                continue;
            }
            Err(Error::Unreachable) if gs::cap::reacquire(ctx, "nic-driver") =>
                return match sifted_req(ctx, pending, msg, secs) {
                    Ok(r) => Some(r),
                    _ => None,
                },
            // A TIMEOUT ALSO DESERVES A REACQUIRE, and this is where nine net-stack restarts went
            // wrong. Only SendFailed reacquired, so once nic-driver restarted and this cap died in a
            // way that presents as silence rather than a send error, every later query returned None
            // - `link_is_up` folds that into "no link", net-stack logged "no link at boot ... staying
            // unconfigured" seven times, and it then waited for a link-up EDGE that had already
            // happened while the cable never moved. One DHCP ACK across nine restarts.
            //
            // §14.3 puts reacquisition on the client, and the shell needed exactly this for its own
            // net-stack and nic-driver queries. Once per call, and only after the deadline has
            // already passed, so a healthy path is untouched: this is recovery, not a retry loop.
            first => {
                // NAMED, NOT SUMMED: this branch was silent, and the wrapper above it reports
                // only the total - so an exchange whose FIRST attempt timed out and whose RETRY
                // answered looked like one slow answer. Name both halves.
                let what = match first {
                    Err(Error::OutcomeUnknown) => "timed out",
                    Err(Error::Unreachable) => "could not be sent",
                    _ => "was refused",
                };
                let op = msg.payload_bytes().first().copied().unwrap_or(0);
                if gs::cap::reacquire(ctx, "nic-driver") {
                    return match sifted_req(ctx, pending, msg, secs) {
                        Ok(r) => {
                            ctx.log_fmt(format_args!(
                                "net-stack: op {} to nic-driver {} on the first attempt - reacquired, and the retry was answered", op, what));
                            Some(r)
                        }
                        _ => {
                            ctx.log_fmt(format_args!(
                                "net-stack: op {} to nic-driver {} on the first attempt - reacquired, and the retry failed too", op, what));
                            None
                        }
                    };
                }
                ctx.log_fmt(format_args!(
                    "net-stack: op {} to nic-driver {} on the first attempt - and nic-driver could not be reacquired by name", op, what));
                pending.nic_lost(ctx);
                return None;
            }
        }
    }
    None
}

/// One request to `nic-driver`, waited for WITHOUT believing the first message that lands.
///
/// This is the whole of phase 3 in eight lines, and the rest of the change is threading a `&mut` to
/// where they can run. The SDK's ordinary bounded request returns whatever arrives next, so a client
/// that spoke during the wait was taken as the driver's answer; the sifting variant asks this closure
/// about each message first.
///
/// **The discriminator is one the protocol already makes**: a CLIENT request carries a reply
/// capability, because the client wants an answer. A DRIVER reply does not, because it IS one. No
/// wire change, no tag byte, no shift of every existing field by one - which matters, because
/// `docs/net-tags-design.md` sizes the tag at forty edit points whose failure mode is "a
/// plausible-looking wrong value, not a crash". The tag is still owed for the case this cannot see
/// (two outstanding driver requests, which nothing currently makes); it is not owed for this one.
fn sifted_req(ctx: &ServiceContext, pending: &mut Displaced, msg: &Message, secs: i64) -> Result<Message, Error> {
    gs::call::request_once_sifted(ctx, "nic-driver", msg, secs, |m| {
        // Read and CLEAR the badge for every message, so a socket invocation's badge cannot survive
        // to be attributed to whatever arrives next.
        let badge = gs::resource::last_badge(ctx);
        match gs::ipc::take_sent_cap(ctx) {
            // A CLIENT, met mid-question to the driver. KEEP IT - stash the request with its reply
            // capability - and tell this wait that it is not the answer it asked for.
            //
            // **This is phase 3 of `docs/net-tags-design.md`, and it is only safe because the CLIENT
            // HOP CARRIES A TAG.** Phase 3 was built once WITHOUT one, measured, and withdrawn the
            // same day (§7.2 there, with the log): answering late corrupted the channel, because a
            // client that gives up RE-SENDS, so the late answer arrived as a second reply to a
            // question already asked again and was read as the answer to the NEXT one. A DNS lookup
            // was displaced twice, served twice, and a `net` status two commands later answered with
            // a hostname.
            //
            // The tag closes exactly that: a re-send carries a fresh tag, so a late answer to the
            // abandoned question is recognised and discarded by the client instead of being believed.
            // With it, keeping the request is strictly better than dropping it - the work is not lost
            // and the client is answered rather than made to time out and ask again.
            //
            // `Displaced::take` at the top of the serve loop is the ONLY thing that drains this, so
            // the wait below must not sleep while it holds one - see its `has_work` call site, which
            // is the bug `backlog/fixed/29` was.
            Some(cap) => { pending.note(ctx, m, badge, cap); false }
            // No reply cap: the driver's answer. **THIS IS THE ONE SILENT WAY A CLIENT REQUEST CAN
            // BE LOST, AND IT IS THE LAST ONE LEFT UNINSTRUMENTED.** A driver reply carries no reply
            // cap - and neither does a client request whose cap has already been consumed, so the two
            // are indistinguishable here. Taking the second for the first hands a client's request to
            // `nic_req` as if it were a frame batch, which parses it, discards it, and says nothing:
            // every other loss path in this service (stash full, stash expired, no reply cap at
            // dispatch) reports itself, and this one does not.
            //
            // A client op is a poor proxy for "this is a client" in general, but 21 (tcp transact) and
            // 22 (tcp listen) are decisive ENOUGH to name the case: a frame batch or a link status
            // that happens to begin with either is possible, and it is far likelier that this is the
            // request a shell is currently blocked on. Said once, like its siblings.
            //
            // Hunting a Wyse `tcp ... big` that net-stack never logged while it kept answering ping
            // (backlog/fixed/29). Every other candidate was eliminated by reading; this one cannot be, so it
            // is being measured rather than assumed.
            None => {
                if matches!(m.payload_bytes().first(), Some(&21) | Some(&22) | Some(&OP_CONNECT))
                    && !pending.ate_client_said
                {
                    pending.ate_client_said = true;
                    ctx.log_fmt(format_args!(
                        "net-stack: took a capless message beginning {} as the driver's answer - if a client is blocked right now, THIS is where its request went (said once)",
                        m.payload_bytes().first().copied().unwrap_or(0)));
                }
                true
            }
        }
    })
}

/// A client's reply capability, bound together with the correlation tag its request carried.
///
/// **A separate TYPE rather than a second variable, and that is the whole safety argument.** Thirteen
/// places in the serve loop answer a client. Adding a tag byte by hand at each of them is the failure
/// `docs/net-tags-design.md` warns about in capitals - "a plausible-looking wrong value, not a crash"
/// - because a site that is missed still compiles, still sends, and is simply one byte out for the
/// rest of time. Changing the TYPE of what a reply is sent through makes every one of those sites a
/// build error until it is converted, so the compiler enumerates them instead of me.
///
/// The tag is `None` for the paths that are deliberately untagged, which is the same split `fs` makes:
/// a BADGED invocation is a capability calling its own owner and the badge already says which
/// resource, so there is nothing to correlate. `fs`'s note for the identical case reads "badged
/// file-cap invocations take the other path and are untagged".
#[derive(Clone, Copy)]
struct Reply {
    cap: Cap,
    tag: Option<u8>,
}

impl Reply {
    /// Answer the client, putting the tag back at byte 0 where it came from.
    ///
    /// `#[inline(never)]`: this carries a 4 KiB buffer, and inlining it into the serve loop would add
    /// that to `service_main`'s frame at every one of the thirteen call sites. The SDK has already
    /// paid for that mistake once - see `await_slice`, where a one-line wrapper returning a `Message`
    /// by value cost `fs` a stack frame per request and took it over its limit on hardware.
    /// Answering with NOTHING is not allowed.
    ///
    /// Until `e3fcf7ed` the kernel refused a zero-length send on x86, AArch64 and RISC-V
    /// (`backlog/fixed/66`), so the reply never left and the caller waited out its entire deadline. On a
    /// Pi 4 that was five seconds on every `net listen` close, while the close itself had worked (net-stack
    /// reaped the connection 400 ms later). An empty message is delivered on every port now; the
    /// rule stays for the reason below.
    ///
    /// Debug-asserted rather than silently padded: a caller that means "nothing" should say so with
    /// a byte that means it, because the receiver has to distinguish "no data" from "no answer"
    /// anyway. Padding here would hide the decision instead of forcing it.
    #[inline(never)]
    fn send(&self, ctx: &ServiceContext, body: &[u8]) {
        // `slow-replies` (TEST BUILDS ONLY): hold the reply, so `osdev test quit` sees a slow service.
        #[cfg(feature = "slow-replies")]
        gs::task::sleep_ms(ctx, 2500);
        // With a tag an empty body is still a byte long on the wire, and is how a read says "nothing yet".
        debug_assert!(self.tag.is_some() || !body.is_empty(),
            "a reply carries at least one byte - say nothing with a byte that means it");
        match self.tag {
            None => { let _ = gs::ipc::try_send_to(ctx, self.cap, &Message::from_bytes(body)); }
            Some(t) => {
                let mut out = [0u8; 4096];
                let n = body.len().min(out.len() - 1);
                out[0] = t;
                out[1..1 + n].copy_from_slice(&body[..n]);
                let _ = gs::ipc::try_send_to(ctx, self.cap, &Message::from_bytes(&out[..1 + n]));
            }
        }
    }

    /// Answer the client with a capability embedded (the socket `open` path). `true` if it was sent.
    #[inline(never)]
    fn send_with_cap(&self, ctx: &ServiceContext, granted: Cap, body: &[u8]) -> bool {
        match self.tag {
            None => gs::ipc::send_granting(ctx, self.cap, granted, &Message::from_bytes(body)).is_ok(),
            Some(t) => {
                let mut out = [0u8; 64];
                let n = body.len().min(out.len() - 1);
                out[0] = t;
                out[1..1 + n].copy_from_slice(&body[..n]);
                gs::ipc::send_granting(ctx, self.cap, granted, &Message::from_bytes(&out[..1 + n])).is_ok()
            }
        }
    }

    /// Reclaim the capability once the request is answered (§8.5 - an unreclaimed slot leaks).
    fn done(&self, ctx: &ServiceContext) { gs::cap::remove(ctx, self.cap); }
}

/// A send of more than a message holds, waiting for room. Answered when there is some, so that its client neither sleeps nor asks
/// again. One per connection, as its client waits for the answer.
struct Parked {
    rid: u64,
    reply: Reply,
    want: usize,
    since: u64,
}

/// Answer the sends there is room for now, those that have waited `ROOM_MS`, and with `all` every one. Whether any data was taken.
fn settle_sends(ctx: &ServiceContext, t: &mut tcp::Tcp, parked: &mut [Option<Parked>; tcp::MAX_CONNS], all: bool) -> bool {
    let mut any = false;
    for (c, slot) in parked.iter_mut().enumerate() {
        let Some(p) = slot.as_ref() else { continue };
        let open = t.conns[c].rid == p.rid && t.conns[c].state != tcp::State::Closed;
        let late = all || gs::driver::wait::ticks(ctx).wrapping_sub(p.since) >= ticks_ms(ctx, ROOM_MS);
        if open && !late && !t.conns[c].takes(p.want) { continue; }
        if open {
            let took = t.write_beside(ctx, p.rid, p.reply.cap);
            any |= took > 0;
            p.reply.send(ctx, &(took as u32).to_le_bytes());
        } else {
            p.reply.send(ctx, &[0]);
        }
        p.reply.done(ctx);
        *slot = None;
    }
    any
}

/// How many client requests were displaced by a conversation with `nic-driver`, and dropped.
///
/// A counter and a once-only report, not a queue. It exists because the drop is the one cost of
/// serving on the same endpoint replies arrive on, and a cost nobody can measure is indistinguishable
/// from one that is not happening: this is what would tell an operator that the correlation work in
/// `docs/net-tags-design.md` had become worth doing.
///
/// Threaded by `&mut` through everything that talks to the driver rather than kept in a static,
/// because a service holds no unowned global mutable state (Commandment VI). That threading is most
/// of this change, and it is what let phase 3 arrive: the stash below IS phase 3, and it needed
/// exactly this `&mut` to be owned by the serve loop rather than by a driver conversation.
pub struct Displaced {
    /// Every client request this service has thrown away, for any reason. Drops are reported by RATE
    /// off this count rather than by a said-once latch - see `take`.
    n: u32,
    /// Said-once latch for the one SILENT way a client request can be lost - see the `None` arm of
    /// `sifted_req`'s closure.
    ate_client_said: bool,
    /// Requests stashed over this service's life, for the throttled line in `note`.
    noted: u32,
    /// `nic-driver` IS NOT RUNNING: its name did not resolve at the last reacquire - an installed driver
    /// package holds the NIC (CLAUDE.md 14.1, drivers), or it is between a death and its respawn. Until the
    /// name resolves again every request to it LOOKS THE NAME UP and sends nothing (`nic_absent`). It sent
    /// before: each request went out on the dead instance's cap, the kernel refused it and logged a gen
    /// mismatch, and with the polls asking every few milliseconds that was 218 lines while `kind-nic` held
    /// the e1000 (`osdev test driver-packages`, 2026-10-24) - the flood `nic-driver`'s radio bridge had
    /// (`backlog/fixed/88`) and `xhci` had for `wifi-usb`. Kept here because this is the state every
    /// conversation with the driver is already threaded through.
    nic_gone: bool,
    /// The CABLE carries the frames, as nic-driver's status last said (`nic_status_req`): what lets `nic_push` be used.
    cable: bool,

    /// Client requests displaced by a conversation with `nic-driver`, kept in arrival order.
    ///
    /// **This is `docs/net-tags-design.md` phase 3, and it is safe now for one reason: the CLIENT HOP
    /// CARRIES A CORRELATION TAG.** It was built without one, measured, and withdrawn the same day
    /// (§7.2 there, with the log). The hazard was not the holding - it was answering LATE: a client
    /// that gives up RE-SENDS, so a late answer arrived as a second reply to a question already asked
    /// again, was read as the answer to the NEXT question, and every exchange afterwards was
    /// permanently one behind. A DNS lookup displaced twice, served twice, and a `net` status two
    /// commands later answered with a hostname.
    ///
    /// A tag removes that entirely. The re-send carries a FRESH tag, so when the held copy is finally
    /// answered the client sees a tag it is not waiting for, discards it, and keeps waiting for its
    /// own. The two replies stop being interchangeable, which is the whole property that was missing.
    ///
    /// So the gate that scoped holding to net-stack's own unsolicited work is GONE, and holding is
    /// now unconditional. The distinction it drew was real while a late answer could mislead; once it
    /// cannot, it only costs work that would otherwise be lost.
    held: [Option<Held>; STASH_N],
    /// Index of the oldest live entry. A ring, so serving in ARRIVAL ORDER costs nothing - clients
    /// are answered in the order they asked, which is the only order that cannot surprise them.
    head: usize,
    live: usize,
}

/// A held request, with everything needed to answer it later.
///
/// All three are captured at the moment of arrival and none can be recovered afterwards: the badge
/// and the pending capability are per-task kernel state describing THE MESSAGE JUST RECEIVED
/// (`gs::resource::last_badge` reads and clears it, `gs::ipc::take_sent_cap` pops a FIFO), so both are overwritten
/// by whatever lands next.
pub struct Held {
    len: usize,
    badge: Option<(u64, u8)>,
    reply: Cap,
    /// The cycle counter when it was displaced. See `HOLD_MS`.
    at: u64,
    /// How long THIS request's client said it will wait. See `HOLD_MS`.
    hold_ms: u64,
    body: [u8; HELD_BYTES],
}

/// How many displaced requests are kept.
///
/// Four. The endpoint queue behind this is 16 deep (CLAUDE.md §8.5), and a stash as deep as the queue
/// would just be the queue again in this service's stack - four slots is 16 KiB of `service_main`'s
/// frame and covers the realistic case, which is one client re-sending into one busy moment.
const STASH_N: usize = 4;

/// The largest request body that can be held: a whole message, so no request a client can make is too big to keep.
/// A TCP send fills one (`gs::net::SEND_MAX`).
///
/// It was 1024, which no full-size send fits: every 1 KiB TCP send that arrived while this service was asking
/// `nic-driver` for frames was dropped, and its client timed out. Nothing sent that much at once until
/// `net speed`'s upload (backlog/fixed/119), which broke on its first send in QEMU (2026-12-13). Then it was a send
/// of 1024 and its header, until a send grew to a message (backlog/93).
const HELD_BYTES: usize = gs::ipc::MAX_BYTES;

/// The DEFAULT hold for a request that does not say how long its client will wait.
///
/// **This used to be the bound for every held request, and that is no longer what it is.** A tagged
/// request carries the client's own patience in byte 1 and is held for that (`Displaced::note`); this
/// constant now applies only to a BADGED invocation, which carries no header because a capability
/// invocation names its resource and needs no correlation.
///
/// The history is kept because it is the reasoning that was wrong, not merely old. The bound was
/// first set well under "the shortest client deadline" - 3 s at the time - so that a held request was
/// either served promptly or abandoned early enough that only the re-send was served. That was
/// correct arithmetic against one deadline and became a defect the moment different clients had
/// different ones: the transaction path waits 20 s, so a fixed 1.5 s threw away requests whose client
/// would have waited eighteen seconds more (`backlog/fixed/29`, measured at 19.67 s and 19.99 s to dispatch
/// on a Dell Wyse, with the re-send answered in milliseconds). A constant cannot know a client's
/// deadline, so it stopped guessing and the client now says.
///
/// 1500 ms remains a sensible default for the badged case: a capability invocation is a single round
/// trip against a client that is actively holding the capability, not a long transaction.
///
/// On a board whose cycle counter is not calibrated, `ticks_ms` floors to one quantum
/// (`backlog/not_required/27`), so the budget collapses and every held request expires at once - the stack then
/// behaves as it did before the stash existed, which is the right way for it to fail.
const HOLD_MS: u64 = 1_500;

impl Displaced {
    fn new() -> Self {
        Displaced {
            n: 0,
            ate_client_said: false,
            noted: 0,
            nic_gone: false,
            cable: false,
            held: [const { None }; STASH_N],
            head: 0,
            live: 0,
        }
    }

    /// Whether `nic-driver` is not running (`nic_gone`): looked up by name, and nothing sent while it is not.
    /// Said once each way.
    fn nic_absent(&mut self, ctx: &ServiceContext) -> bool {
        if !self.nic_gone {
            return false;
        }
        if !gs::cap::reacquire(ctx, "nic-driver") {
            return true;
        }
        self.nic_gone = false;
        ctx.log("net-stack: nic-driver is running again - its name resolves, asking it");
        false
    }

    /// A request found `nic-driver`'s name not resolving: nothing is sent to it until it does (`nic_absent`).
    fn nic_lost(&mut self, ctx: &ServiceContext) {
        if !self.nic_gone {
            self.nic_gone = true;
            ctx.log("net-stack: nic-driver is not running - its name does not resolve; nothing is sent to it until it does");
        }
    }

    /// A client request met during a driver conversation: keep it, so the work is not lost.
    fn note(&mut self, ctx: &ServiceContext, m: &Message, badge: Option<(u64, u8)>, cap: Cap) {
        let pl = m.payload_bytes();
        if pl.len() > HELD_BYTES {
            // REFUSED, not truncated. See HELD_BYTES.
            self.drop_one(ctx, cap, "it is larger than a stash slot");
            return;
        }
        if self.live == STASH_N {
            // Full. Evict the OLDEST - the client that has been waiting longest, and therefore the
            // one likeliest to have given up already. Its capability goes back first (§8.5).
            let old = self.head;
            if let Some(h) = self.held[old].take() {
                self.drop_one(ctx, h.reply, "the stash was full");
            }
            self.head = (self.head + 1) % STASH_N;
            self.live -= 1;
        }
        let slot = (self.head + self.live) % STASH_N;
        // THE CLIENT SAID HOW LONG IT WILL WAIT (byte 1). Hold it for that, rather than for one
        // global guess - see `HOLD_MS`. Holding longer than the client will wait is pure waste;
        // holding for less is the bug this fixes.
        //
        // BADGED AND NAMED ALIKE. This read the byte for a named request and handed a badged one the
        // constant, which is the defect `HOLD_MS` describes, left standing on the other path: an
        // `accept` whose client waits twenty seconds was dropped after 1500 ms. Both carry the byte
        // now, so there is one rule rather than a rule and an exception.
        let hold_ms = pl.get(1).map(|p| (*p as u64).saturating_mul(1_000)).unwrap_or(HOLD_MS);
        let _ = badge;
        let mut h = Held {
            len: pl.len(), badge, reply: cap, at: gs::driver::wait::ticks(ctx), hold_ms,
            body: [0u8; HELD_BYTES],
        };
        h.body[..pl.len()].copy_from_slice(pl);
        self.held[slot] = Some(h);
        self.live += 1;
        // INSTRUMENT (Pi 4, 2026-09-30): a continuous ping fell to one echo every three seconds after the
        // clock was set, with a one-byte capped request dropped from this stash each cycle and nothing
        // else in the log. Which requests land here, how big they are, and how long they sit is what
        // the next boot has to say; the first eight, then at each power of two. It was every 64th: a cable upload
        // holds every send, and at 115200 baud the line took about a tenth of the upload (Wyse, backlog/93).
        self.noted = self.noted.saturating_add(1);
        if self.noted <= 8 || self.noted.is_power_of_two() {
            ctx.log_fmt(format_args!(
                "net-stack: held a client request ({} byte(s), tag {:#04x}, patience {} ms, op {}) - an exchange was in progress (#{}, {} held)",
                pl.len(), pl.first().copied().unwrap_or(0), hold_ms, pl.get(2).copied().unwrap_or(0), self.noted, self.live));
        }
    }

    /// Is there owed work - a displaced client request - that the loop should serve
    /// before sleeping?
    ///
    /// The wait loop asks this so it does not SLEEP on work it already has - see its call site.
    fn has_work(&self) -> bool { self.live > 0 }

    /// Take the oldest request still worth answering, for the serve loop.
    ///
    /// Entries are expired from the FRONT only, which is sound because they were kept in arrival
    /// order: once the head is young enough, so is everything behind it.
    /// The fourth value is how long the request was held, in milliseconds: its client has been waiting that
    /// long already, and a reply that takes its whole patience on top arrives after it has given up.
    fn take(&mut self, ctx: &ServiceContext, out: &mut [u8; HELD_BYTES])
            -> Option<(usize, Option<(u64, u8)>, Cap, u64)> {
        let now = gs::driver::wait::ticks(ctx);
        while self.live > 0 {
            let h = match self.held[self.head].take() { Some(h) => h, None => return None };
            self.head = (self.head + 1) % STASH_N;
            self.live -= 1;
            // Per request, not one budget for the whole stash - entries hold for different lengths
            // now, so each is checked against its own client's word.
            let budget = ticks_ms(ctx, h.hold_ms);
            // wrapping_sub, so a counter that wraps while something is held reads as a small elapsed
            // rather than an enormous one that expires a request which just arrived.
            if now.wrapping_sub(h.at) >= budget {
                gs::cap::remove(ctx, h.reply);
                self.n = self.n.saturating_add(1);
                // REPORT EVERY ONE, not just the first. A "said once" latch is exactly what hid this
                // for three sessions: the first drop was reported at boot and every later one - each
                // costing a client its whole deadline - was silent, so the board looked healthy while
                // commands took twenty seconds. Bounded by RATE, not by a latch (§26.7).
                if self.n <= 8 || self.n % 8 == 0 {
                    ctx.log_fmt(format_args!(
                        // NOT "the client has re-sent" - that asserted something this service
                        // cannot know, and on the Pi 2 it was false: the client was still waiting,
                        // and this line was the only trace of why its request vanished.
                        "net-stack: dropped a held client request (op {}) after its client's own {} ms of patience - it is still waiting and will now time out (drop #{})",
                        h.body.get(2).copied().unwrap_or(0), h.hold_ms, self.n));
                }
                continue;
            }
            out[..h.len].copy_from_slice(&h.body[..h.len]);
            let age_ms = now.wrapping_sub(h.at) / ticks_ms(ctx, 1);
            if age_ms >= 300 {
                ctx.log_fmt(format_args!(
                    "net-stack: serving a held client request (op {}) after {} ms in the stash",
                    h.body.get(2).copied().unwrap_or(0), age_ms));
            }
            return Some((h.len, h.badge, h.reply, age_ms));
        }
        None
    }

    /// Reclaim a capability for a request that will not be answered, and report the first one.
    fn drop_one(&mut self, ctx: &ServiceContext, cap: Cap, why: &str) {
        gs::cap::remove(ctx, cap);
        self.n = self.n.saturating_add(1);
        if self.n <= 8 || self.n % 8 == 0 {
            ctx.log_fmt(format_args!(
                "net-stack: a client request met mid-question to nic-driver was dropped because {} - it times out and retries (drop #{})", why, self.n));
        }
    }
}

/// While a dance waits on the wire, answer up to 16 queued client requests (the endpoint depth, §8.5)
/// with `status` - a short "not configured yet" sentence - instead of leaving them to time out. `None`
/// does nothing.
fn serve_while_dancing(ctx: &ServiceContext, pending: &mut Displaced, serve_status: Option<&[u8; 19]>) {
    // `None` means this wait is NOT a dance - it is the ping or DNS path, reached while already
    // handling a client request. Serving there would be re-entrant, so it does not.
    let Some(status) = serve_status else { return };
    // 16 = the per-endpoint queue depth (§8.5); draining at most that many bounds this pass.
    for _ in 0..16 {
        let Some(req) = gs::ipc::try_recv(ctx) else { return };
        let Some(reply) = gs::ipc::take_sent_cap(ctx) else { continue };
        let _ = gs::ipc::reply(ctx, reply, &Message::from_bytes(status));
    }
}

/// Like `drain_scan`, but RETURNS whether the closure matched.
///
/// The captured-flag form (`let mut hit = false; drain_scan(.., |f| { hit = true; true }); if hit`)
/// compiled away entirely for the DHCP ACK check: the branch and its log never reached the binary, so
/// on hardware neither the success nor the failure line ever printed and the REQUEST looked as though
/// it had never run. Returning the answer instead of writing it through a capture leaves nothing for
/// that to happen to. Verified by grepping the built ELF for the log strings. (Note 2026-10-09:
/// `dhcp_request`'s own comment later found the cause - an out-of-bounds frame index the compiler
/// could prove, which deleted everything after it - and fixed it.)
fn drain_scan_hit(ctx: &ServiceContext, pending: &mut Displaced, secs: i64, serve_status: Option<&[u8; 19]>,
                  mut on_frame: impl FnMut(&[u8], &mut Displaced) -> bool) -> bool {
    let t0 = gs::task::epoch_secs_monotonic(ctx);
    // A SECOND BOUND, on the tick counter: the seconds above are the wall clock, and a clock that stands
    // still would hold this loop for as long as it does. Past `secs` plus a second by the counter, it ends and
    // says what the seconds clock read, so a wedge of this kind is visible and over.
    let tick0 = gs::driver::wait::ticks(ctx);
    // None where the counter is uncalibrated: `ticks_ms` floors to one quantum there, which would end every drain.
    let tick_bound = (gs::driver::wait::ticks_per_10ms(ctx) != 0).then(|| ticks_ms(ctx, secs.max(0) as u64 * 1000 + 1000));
    let mut empty_polls: u32 = 0;
    loop {
        let mut got_frames = false;
        if let Some(b) = nic_drain(ctx, pending) {
            let p = b.payload_bytes();
            let n = if p.is_empty() { 0 } else { p[0] as usize };
            got_frames = n > 0;
            let mut pos = 1usize;
            for _ in 0..n {
                if pos + 2 > p.len() { break; }
                let fl = u16::from_le_bytes([p[pos], p[pos + 1]]) as usize;
                pos += 2;
                if pos + fl > p.len() { break; }
                if on_frame(&p[pos..pos + fl], pending) { return true; }
                pos += fl;
            }
        }
        if gs::task::epoch_secs_monotonic(ctx) - t0 >= secs { return false; }
        if tick_bound.is_some_and(|b| gs::driver::wait::ticks(ctx).wrapping_sub(tick0) >= b) {
            ctx.log_fmt(format_args!("net-stack: a drain ran past its {} s by the tick counter while the seconds clock moved {} s - ended", secs, gs::task::epoch_secs_monotonic(ctx) - t0));
            return false;
        }
        // SERVE AND PACE ONLY WHEN THE WIRE CAME BACK EMPTY.
        //
        // Both of these used to run on EVERY pass, including immediately after a burst arrived, and
        // that is a receive window given away mid-flow. It costs nothing on a NIC that DMAs frames
        // into a ring by itself - the frames are still there afterwards - and it is fatal on one
        // where the HOST must keep a bulk-IN outstanding, because that device's small FIFO drops
        // whatever lands in the gap. Measured on a Pi 2 (LAN9514): 3 frames collected with the FIFO
        // holding bytes, no DHCP offer ever seen, no lease, every ping dead. With this: 70 frames to
        // us, 2 ARP, 68 IPv4, lease, replies.
        //
        // An empty poll is the honest moment to do other work: there is nothing in flight to miss.
        // A non-empty one means the device is mid-burst, so go straight back for the next batch.
        //
        // Device-agnostic on purpose (§26.14). The x86 responsiveness this serving exists for is
        // preserved - an idle wire is exactly when a client is waiting - without asking net-stack to
        // know which kind of NIC it is talking to.
        if got_frames {
            empty_polls = 0;
        } else {
            serve_while_dancing(ctx, pending, serve_status);
            empty_polls += 1;
            // YIELD FIRST, SLEEP ONLY ONCE THE WIRE IS GENUINELY IDLE.
            //
            // `sleep` asks the scheduler for a MINIMUM, not a maximum. dwc2's own main loop records
            // measuring a 10 ms sleep take 3.8 SECONDS under `selfcheck`, because the service shares
            // a core with everything driving it - and nothing reads the device while we are gone. A
            // DHCP OFFER that arrives in that window is dropped by a FIFO that holds about one
            // burst, which is why the lease missed its 20 s budget and pings vanished.
            //
            // A reply usually follows the frame that prompted it, so the moments just after traffic
            // are the worst possible time to go blind. Yield for the first few empty polls - giving
            // up the core, but resuming at the next opportunity instead of adding a floor to it -
            // then fall back to the pace once the wire really has nothing.
            if empty_polls <= EMPTY_YIELDS {
                gs::task::yield_now(ctx);
            } else {
                gs::task::sleep_ms(ctx, RX_POLL_PACE_MS);
            }
        }
    }
}

/// How long to wait between RX polls of the NIC while waiting for a reply.
///
/// `drain_scan` used to re-ask with no pacing at all: `loop { nic_req(..) }` for up to two seconds,
/// which is thousands of requests a second at `nic-driver` and, behind it, at the USB driver. The
/// service waiting for a DHCP offer was saturating the two services that had to fetch it.
///
/// The SDK's wait now blocks rather than spins, which fixes the inner half. This fixes the outer half:
/// a poll is a QUESTION, and asking it ten thousand times a second does not make the answer arrive
/// sooner - it makes it arrive later, because the machinery that would produce it is busy answering.
/// 10 ms is one scheduler quantum: fast enough that a frame is picked up promptly, slow enough that
/// the driver is left alone to receive it.
const RX_POLL_PACE_MS: u64 = 10;
/// Empty polls to YIELD through before falling back to the pace sleep. See the drain loops: a reply
/// tends to follow the frame that prompted it, and a sleep here is a blackout of unpredictable
/// length, not a 10 ms one.
const EMPTY_YIELDS: u32 = 12;

/// Drain RX-ring batches ([9]) and call `on_frame` for each frame until it returns true (matched) or the
/// deadline elapses. On a busy LAN the reply arrives amid a FLOOD of broadcast, so every path that waits
/// for a specific reply must SCAN every frame - the shared receive.
fn drain_scan(ctx: &ServiceContext, pending: &mut Displaced, secs: i64, serve_status: Option<&[u8; 19]>,
              mut on_frame: impl FnMut(&[u8], &mut Displaced) -> bool) {
    let t0 = gs::task::epoch_secs_monotonic(ctx);
    // A SECOND BOUND, on the tick counter: the seconds above are the wall clock, and a clock that stands
    // still would hold this loop for as long as it does. Past `secs` plus a second by the counter, it ends and
    // says what the seconds clock read, so a wedge of this kind is visible and over.
    let tick0 = gs::driver::wait::ticks(ctx);
    // None where the counter is uncalibrated: `ticks_ms` floors to one quantum there, which would end every drain.
    let tick_bound = (gs::driver::wait::ticks_per_10ms(ctx) != 0).then(|| ticks_ms(ctx, secs.max(0) as u64 * 1000 + 1000));
    let mut empty_polls: u32 = 0;
    loop {
        let mut got_frames = false;
        if let Some(b) = nic_drain(ctx, pending) {
            let p = b.payload_bytes();
            let n = if p.is_empty() { 0 } else { p[0] as usize };
            got_frames = n > 0;
            let mut pos = 1usize;
            for _ in 0..n {
                if pos + 2 > p.len() { break; }
                let fl = u16::from_le_bytes([p[pos], p[pos + 1]]) as usize;
                pos += 2;
                if pos + fl > p.len() { break; }
                if on_frame(&p[pos..pos + fl], pending) { return; }
                pos += fl;
            }
        }
        if gs::task::epoch_secs_monotonic(ctx) - t0 >= secs { return; }
        if tick_bound.is_some_and(|b| gs::driver::wait::ticks(ctx).wrapping_sub(tick0) >= b) {
            ctx.log_fmt(format_args!("net-stack: a drain ran past its {} s by the tick counter while the seconds clock moved {} s - ended", secs, gs::task::epoch_secs_monotonic(ctx) - t0));
            return;
        }
        // Serve and pace only on an EMPTY poll - see the twin of this loop in `drain_scan_hit` for
        // why giving a receive window away mid-burst kills a host-polled NIC. On an empty poll,
        // `sleep` parks the task so the core is free for the driver trying to hand us a frame.
        if got_frames {
            empty_polls = 0;
        } else {
            serve_while_dancing(ctx, pending, serve_status);
            empty_polls += 1;
            // YIELD FIRST, SLEEP ONLY ONCE THE WIRE IS GENUINELY IDLE.
            //
            // `sleep` asks the scheduler for a MINIMUM, not a maximum. dwc2's own main loop records
            // measuring a 10 ms sleep take 3.8 SECONDS under `selfcheck`, because the service shares
            // a core with everything driving it - and nothing reads the device while we are gone. A
            // DHCP OFFER that arrives in that window is dropped by a FIFO that holds about one
            // burst, which is why the lease missed its 20 s budget and pings vanished.
            //
            // A reply usually follows the frame that prompted it, so the moments just after traffic
            // are the worst possible time to go blind. Yield for the first few empty polls - giving
            // up the core, but resuming at the next opportunity instead of adding a floor to it -
            // then fall back to the pace once the wire really has nothing.
            if empty_polls <= EMPTY_YIELDS {
                gs::task::yield_now(ctx);
            } else {
                gs::task::sleep_ms(ctx, RX_POLL_PACE_MS);
            }
        }
    }
}

/// DHCPREQUEST + DHCPACK - the half of the exchange that actually claims the address.
///
/// RFC 2131 §3.1: DISCOVER and OFFER only propose an address. The client must broadcast a REQUEST
/// naming both the address (option 50) and the server whose offer it accepts (option 54), and the
/// server must reply DHCPACK (option 53 = 5). Until that ACK, the address belongs to nobody.
///
/// Broadcast, not unicast to the server, and deliberately: at this point we still do not own the
/// address, so we cannot yet source packets from it, and the other DHCP servers on the segment need
/// to see that their offers were declined.
fn dhcp_request(ctx: &ServiceContext, pending: &mut Displaced, our_mac: &[u8; 6], ip: &[u8; 4], srv: &[u8; 4], bcast: bool,
                serve_status: Option<&[u8; 19]>) -> bool {
    // SIZED FOR ITS OWN OPTIONS. The DISCOVER's frame is 286 bytes because its option block is four
    // bytes (type + end). A REQUEST carries three options - message type (3), requested address (6),
    // server identifier (6) - plus the end byte: sixteen. Reusing 286 here wrote past the array on the
    // FIRST call, every call.
    //
    // That panic is the whole reason this never worked, and it hid behind two symptoms I misread. The
    // service died and was restarted six times a boot, so no REQUEST ever left the host - and because
    // the compiler can PROVE the index is out of bounds, it correctly deleted everything after it: the
    // ACK branch, its log, and the caller's failure log. I spent an hour treating that as an
    // inscrutable optimiser quirk. It was the compiler telling me the code was wrong.
    //
    // 42 header bytes + 236 BOOTP + 4 magic cookie + 16 options = 298.
    const REQ_LEN: usize = 298;
    const DHCP_LEN: usize = REQ_LEN - 42;          // BOOTP + cookie + options, as UDP carries it
    let mut frame = [0u8; REQ_LEN];
    for b in frame[0..6].iter_mut() { *b = 0xff; }
    frame[6..12].copy_from_slice(our_mac);
    frame[12] = 0x08; frame[13] = 0x00;
    frame[14] = 0x45; frame[15] = 0x00;
    // Lengths follow the ACTUAL frame, not the DISCOVER's constants. A REQUEST is longer, and a header
    // that understates its payload is a packet a router is entitled to drop without comment.
    let total: u16 = (20 + 8 + DHCP_LEN) as u16;
    frame[16] = (total >> 8) as u8; frame[17] = total as u8;
    frame[22] = 64;
    frame[23] = 17;
    for b in frame[30..34].iter_mut() { *b = 0xff; }
    let ip_ck = checksum(&frame[14..34]);
    frame[24] = (ip_ck >> 8) as u8; frame[25] = ip_ck as u8;
    frame[34] = 0; frame[35] = 68;
    frame[36] = 0; frame[37] = 67;
    let udp_len: u16 = (8 + DHCP_LEN) as u16;
    frame[38] = (udp_len >> 8) as u8; frame[39] = udp_len as u8;
    frame[42] = 1; frame[43] = 1; frame[44] = 6;
    // The SAME xid as the DISCOVER: a REQUEST continues that transaction, and a server matches it by
    // this field. A fresh xid here reads as an unrelated client and is ignored.
    frame[46] = 0x39; frame[47] = 0x03; frame[48] = 0xf3; frame[49] = 0x26;
    frame[52] = if bcast { 0x80 } else { 0x00 };         // see `dhcp_lease`
    frame[70..76].copy_from_slice(our_mac);
    frame[278] = 0x63; frame[279] = 0x82; frame[280] = 0x53; frame[281] = 0x63;
    let mut o = 282usize;
    frame[o] = 53; frame[o + 1] = 1; frame[o + 2] = 3; o += 3;            // message type = REQUEST
    frame[o] = 50; frame[o + 1] = 4;                                      // requested IP address
    frame[o + 2..o + 6].copy_from_slice(ip); o += 6;
    frame[o] = 54; frame[o + 1] = 4;                                      // server identifier
    frame[o + 2..o + 6].copy_from_slice(srv); o += 6;
    frame[o] = 255;                                                       // end

    let req = Message::from_bytes(&frame);
    let mut send_fail = 0u32;
    for _ in 0..DANCE_TRIES {
        // A REQUEST that never left is not a server that did not ACK - see `dhcp_discover`.
        if nic_req(ctx, pending, &req, LINK_SECS).is_none() { send_fail += 1; }
        // SAY WHY A REPLY WAS REJECTED. The server ACKs - the wire capture shows seven - and this scan
        // finds none, so one of the field tests is refusing a frame that really is there. Counting
        // what arrives and reporting the first BOOTREPLY's type and yiaddr names the wrong test
        // instead of inviting a fifth guess at it. Owned locals captured by the closure, no statics.
        let mut seen = 0u32;
        let mut replies = 0u32;
        let mut first_reply: Option<(u8, [u8; 4])> = None;
        let acked = drain_scan_hit(ctx, pending, DANCE_SECS, serve_status, |f, _| {
            seen += 1;
            // A BOOTREPLY carrying option 53 = 5 (DHCPACK) for the address we asked for. A NAK (6) is
            // a definite refusal and is treated as "not acknowledged" by simply not matching - the
            // caller re-DISCOVERs, which is what RFC 2131 asks of a NAKed client anyway.
            let is_bootp_reply = f.len() >= 62 && f[12] == 0x08 && f[13] == 0x00 && f[14] == 0x45
                && f[23] == 17 && f[42] == 2;
            if !is_bootp_reply { return false; }
            replies += 1;
            let mut mtype = 0u8;
            let mut o = 282usize;
            while o + 1 < f.len() {
                let opt = f[o];
                if opt == 255 { break; }
                if opt == 0 { o += 1; continue; }
                let len = f[o + 1] as usize;
                if opt == 53 && len >= 1 && o + 2 < f.len() { mtype = f[o + 2]; }
                o += 2 + len;
            }
            let yi = [f[58], f[59], f[60], f[61]];
            if first_reply.is_none() { first_reply = Some((mtype, yi)); }
            mtype == 5 && yi == *ip
        });
        if acked {
            ctx.log_fmt(format_args!(
                "net-stack: DHCP - ACK, {}.{}.{}.{} is ours (server {}.{}.{}.{})",
                ip[0], ip[1], ip[2], ip[3], srv[0], srv[1], srv[2], srv[3]));
            return true;
        }
        if !acked {
            ctx.log_fmt(format_args!(
                "net-stack: DHCP - no ACK matched: {} frames, {} BOOTP replies, first type {} \
                 yiaddr {}.{}.{}.{} (wanted type 5, yiaddr {}.{}.{}.{})",
                seen, replies,
                first_reply.map_or(0, |(t, _)| t),
                first_reply.map_or(0, |(_, y)| y[0]), first_reply.map_or(0, |(_, y)| y[1]),
                first_reply.map_or(0, |(_, y)| y[2]), first_reply.map_or(0, |(_, y)| y[3]),
                ip[0], ip[1], ip[2], ip[3]));
        }
    }
    if send_fail > 0 {
        ctx.log_fmt(format_args!(
            "net-stack: DHCP - no ACK, and {} of {} REQUESTs never left the host - the driver refused them, so this is not a silent server",
            send_fail, DANCE_TRIES));
    }
    false
}

/// Get a lease, asking for a UNICAST reply first and falling back to broadcast only if that fails.
///
/// The BOOTP flags word has one meaningful bit: set it and the server must answer by broadcast, clear it
/// and the server answers by unicast to our MAC. This client set it unconditionally, on both the DISCOVER
/// and the REQUEST, and that turned out to be hiding a fault rather than avoiding one.
///
/// RFC 2131 4.4.1 says to set the bit only when the client cannot receive a unicast datagram before its
/// address is configured. Ours can: the reply is matched on the BOOTP reply opcode, not on the
/// destination IP, so the frame is usable whatever address it was sent to. So the normal client
/// behaviour - and the one that tells us something - is to leave it clear.
///
/// WHY IT MATTERS HERE. DHCP is the first exchange the machine completes and the only one it needs to
/// reach the network at all, so it is where a broken receive path should show first. Asking for a
/// broadcast reply made it the one exchange that could NOT show it: on this board DHCP succeeded while
/// every unicast exchange failed - ARP never resolved, ping always timed out - because every frame the
/// port had ever received was broadcast. The lease made the network look present and left the actual
/// failure to surface three layers up as "request timed out". A test that cannot fail is not a test.
///
/// So: unicast first. If that gets no offer and broadcast does, the difference is not a network problem,
/// it is this port refusing frames addressed to itself, and the fallback SAYS SO rather than quietly
/// restoring service and leaving the fault to be rediscovered. The fallback exists because losing the
/// network is not an acceptable price for the diagnosis - but a fallback nobody is told about is the
/// silent kind this system does not allow.
fn dhcp_lease(ctx: &ServiceContext, pending: &mut Displaced, our_mac: &[u8; 6],
              serve_status: Option<&[u8; 19]>) -> Option<([u8; 4], [u8; 4], [u8; 4], [u8; 4])> {
    if let Some(cfg) = dhcp_discover(ctx, pending, our_mac, false, serve_status) {
        return Some(cfg);
    }
    ctx.log("net-stack: DHCP got no reply addressed to us - retrying and asking the server to broadcast");
    let cfg = dhcp_discover(ctx, pending, our_mac, true, serve_status)?;
    ctx.log("net-stack: DHCP succeeded ONLY with a broadcast reply - this port is not receiving frames addressed to its own MAC, so ARP and ping cannot work until that is fixed");
    Some(cfg)
}

/// DHCP DISCOVER, then for the first OFFER the REQUEST that claims it (`dhcp_request`), up to
/// `DANCE_TRIES` times. Returns `(address, gateway, dns server, subnet mask)` once an address is ACKed (the mask
/// `[0; 4]` when the server sent none), or None (no
/// NIC, nothing answered, or no offer acknowledged). `bcast` sets the BOOTP broadcast flag (`dhcp_lease`).
fn dhcp_discover(ctx: &ServiceContext, pending: &mut Displaced, our_mac: &[u8; 6], bcast: bool,
                 serve_status: Option<&[u8; 19]>) -> Option<([u8; 4], [u8; 4], [u8; 4], [u8; 4])> {
    let mut send_fail = 0u32;
    // Ethernet(14) + IPv4(20) + UDP(8) + DHCP/BOOTP(244) = 286 bytes.
    let mut frame = [0u8; 286];
    for b in frame[0..6].iter_mut() { *b = 0xff; }       // eth dest = broadcast
    frame[6..12].copy_from_slice(our_mac);               // eth src
    frame[12] = 0x08; frame[13] = 0x00;                  // ethertype = IPv4
    // IPv4 header.
    frame[14] = 0x45; frame[15] = 0x00;
    let total: u16 = 20 + 8 + 244;                       // 272
    frame[16] = (total >> 8) as u8; frame[17] = total as u8;
    frame[22] = 64;                                      // TTL
    frame[23] = 17;                                      // protocol = UDP
    for b in frame[30..34].iter_mut() { *b = 0xff; }     // dst = 255.255.255.255 (src 0.0.0.0 = zero)
    let ip_ck = checksum(&frame[14..34]);
    frame[24] = (ip_ck >> 8) as u8; frame[25] = ip_ck as u8;
    // UDP header (src port 68 bootpc, dst port 67 bootps; checksum 0 = optional over IPv4).
    frame[34] = 0; frame[35] = 68;
    frame[36] = 0; frame[37] = 67;
    let udp_len: u16 = 8 + 244;                          // 252
    frame[38] = (udp_len >> 8) as u8; frame[39] = udp_len as u8;
    // DHCP / BOOTP.
    frame[42] = 1;                                       // op = BOOTREQUEST
    frame[43] = 1;                                       // htype = Ethernet
    frame[44] = 6;                                       // hlen
    frame[46] = 0x39; frame[47] = 0x03; frame[48] = 0xf3; frame[49] = 0x26; // xid (arbitrary)
    frame[52] = if bcast { 0x80 } else { 0x00 };         // see `dhcp_lease`
    frame[70..76].copy_from_slice(our_mac);              // chaddr (client hardware address)
    frame[278] = 0x63; frame[279] = 0x82; frame[280] = 0x53; frame[281] = 0x63; // DHCP magic cookie
    frame[282] = 53; frame[283] = 1; frame[284] = 1;     // option 53 (message type) = DISCOVER
    frame[285] = 255;                                    // option end

    let req = Message::from_bytes(&frame);
    for _ in 0..DANCE_TRIES {
        // Send the DISCOVER, then DRAIN + SCAN the RX ring for the OFFER: on a busy LAN the offer arrives
        // amid a flood of broadcast, so we scan every frame within the budget, not just the coupled one.
        // COUNT A SEND THAT NEVER LEFT. Discarding this outcome makes "no offer" mean two different
        // things - the server was silent, or we never asked - and they need opposite fixes (§26.7).
        if nic_req(ctx, pending, &req, LINK_SECS).is_none() { send_fail += 1; }
        let mut found: Option<([u8; 4], [u8; 4], [u8; 4], [u8; 4], [u8; 4])> = None;
        drain_scan(ctx, pending, DANCE_SECS, serve_status, |f, _| {
            // A DHCP reply: IPv4 (0x0800, IHL 5), UDP (proto 17), BOOTP op = 2 (BOOTREPLY). yiaddr (our
            // offered IP) sits at BOOTP offset 16 = frame offset 58.
            if f.len() >= 62 && f[12] == 0x08 && f[13] == 0x00 && f[14] == 0x45 && f[23] == 17 && f[42] == 2 {
                let ip = [f[58], f[59], f[60], f[61]];
                // Learn the GATEWAY from the offer's options (magic cookie at frame offset 278 -> options
                // at 282), option 3 = router. This is what makes it work on a REAL network (the gateway is
                // 192.168.x.1, not QEMU's 10.0.2.2). Fall back to <subnet>.1.
                let mut gw = [ip[0], ip[1], ip[2], 1];
                let mut dns = [0u8; 4];
                let mut have_dns = false;
                let mut srv = [0u8; 4];
                // Option 1, the SUBNET MASK: which addresses are on this link and reached directly, and which
                // go to the gateway (`on_link_by_mask`). None sent leaves it unknown, and ARP decides.
                let mut mask = [0u8; 4];
                let mut o = 282usize;
                while o + 1 < f.len() {
                    let opt = f[o];
                    if opt == 255 { break; }          // options end
                    if opt == 0 { o += 1; continue; } // pad
                    let len = f[o + 1] as usize;
                    if opt == 1 && len >= 4 && o + 6 <= f.len() { mask = [f[o + 2], f[o + 3], f[o + 4], f[o + 5]]; }
                    if opt == 3 && len >= 4 && o + 6 <= f.len() { gw = [f[o + 2], f[o + 3], f[o + 4], f[o + 5]]; }
                    if opt == 6 && len >= 4 && o + 6 <= f.len() { dns = [f[o + 2], f[o + 3], f[o + 4], f[o + 5]]; have_dns = true; }
                    // Option 54, the SERVER IDENTIFIER. A REQUEST must name the server whose offer it
                    // is accepting, or every DHCP server on the segment has to guess whether it was
                    // chosen. Until `dhcp_request` existed we never sent a REQUEST at all, so this was
                    // never needed - and never read.
                    if opt == 54 && len >= 4 && o + 6 <= f.len() { srv = [f[o + 2], f[o + 3], f[o + 4], f[o + 5]]; }
                    o += 2 + len;
                }
                if !have_dns { dns = gw; }            // no DNS option: the gateway usually forwards DNS
                // WHAT DID WE ACTUALLY GET? Placed in THIS closure when the logging inside
                // `dhcp_request` did not reach the binary at all (the out-of-bounds index its own
                // comment describes, since fixed).
                //
                // Three unknowns, one line: the frame LENGTH (the option walk starts at offset 282, so
                // anything shorter than 284 means options are unreachable and every option-derived
                // value is really the fallback), the message TYPE seen (2 = OFFER, 5 = ACK), and
                // whether a server identifier was found (option 54 is what a REQUEST must name, and
                // 0.0.0.0 means we never read one).
                let mut mtype = 0u8;
                let mut oo = 282usize;
                while oo + 1 < f.len() {
                    if f[oo] == 255 { break; }
                    if f[oo] == 0 { oo += 1; continue; }
                    if f[oo] == 53 && oo + 2 < f.len() { mtype = f[oo + 2]; }
                    oo += 2 + f[oo + 1] as usize;
                }
                ctx.log_fmt(format_args!(
                    "net-stack: DHCP reply - {} bytes, type {} (2=OFFER 5=ACK), server {}.{}.{}.{}",
                    f.len(), mtype, srv[0], srv[1], srv[2], srv[3]));
                found = Some((ip, gw, dns, srv, mask));
                true
            } else { false }
        });
        if let Some((ip, gw, dns, srv, mask)) = found {
            ctx.log_fmt(format_args!(
                "net-stack: DHCP - offered {}.{}.{}.{}, mask {}.{}.{}.{}, gw {}.{}.{}.{}, dns {}.{}.{}.{}",
                ip[0], ip[1], ip[2], ip[3], mask[0], mask[1], mask[2], mask[3], gw[0], gw[1], gw[2], gw[3],
                dns[0], dns[1], dns[2], dns[3]));
            // ACCEPT THE OFFER. An offer is not a lease (RFC 2131 §3.1): the client must REQUEST the
            // address and the server must ACK it, and only then is the address the client's.
            //
            // This half never existed - the code took the offered address and started using it. QEMU's
            // slirp is permissive enough not to care, which is why it passed there for so long, but a
            // real router hands out an address it has never assigned to us: it will not answer ARP from
            // it, will not route for it, and re-offers a FRESH address on the next DISCOVER. That is
            // exactly what the Pi 2 shows - .66, then .67, then .70, each one used briefly and never
            // owned, with the gateway silent to every ARP.
            if dhcp_request(ctx, pending, our_mac, &ip, &srv, bcast, serve_status) {
                return Some((ip, gw, dns, mask));
            }
            // No ACK: the address is NOT ours, and using it anyway is what produced the silent
            // gateway. Fall through and re-DISCOVER rather than pretend.
            ctx.log("net-stack: DHCP - REQUEST not acknowledged; the address is not ours, retrying");
        }
        let _ = gs::cap::reacquire(ctx, "nic-driver");   // best-effort: we retry either way
    }
    if send_fail > 0 {
        ctx.log_fmt(format_args!(
            "net-stack: DHCP - no offer within the budget, and {} of {} DISCOVERs never left the host - the driver refused them, so this is not a silent server",
            send_fail, DANCE_TRIES));
    } else {
        ctx.log("net-stack: DHCP - no offer within the budget - degrading to the fallback IP");
    }
    None
}

/// Resolve a hostname to an IPv4 address via DNS (UDP to `dns_server`, through the gateway). Builds a
/// standard A-record query, sends it THROUGH nic-driver, and parses the first A answer. Returns the
/// IP, or None (no gateway, malformed name, or no answer).
///
/// Resolve `hostname`, giving up once `budget_ms` has passed, whatever state it is in.
///
/// **The deadline comes from the CLIENT, not from a constant here.** Every request carries its
/// caller's patience on the wire (`ns_build` puts it at byte 1), and this service already reads it to
/// age out stashed requests - it just never used it to bound its OWN work. It could therefore spend
/// far longer on a lookup than the caller would wait: twelve polls of two seconds, twice (once per
/// DNS server), is 48 seconds against a client waiting 8. That is the 48 in `backlog/fixed/31`'s title.
///
/// Why a late answer is worse than no answer: the caller has already given up, so the reply lands as
/// a STALE one. The next request receives the previous one's answer, the correlation tag rejects it,
/// and the stream never catches up - one slow lookup desyncs the channel until `net-stack` restarts.
fn dns_resolve(ctx: &ServiceContext, pending: &mut Displaced, budget_ms: u64,
               hostname: &[u8], gw_mac: &[u8; 6], our_ip: &[u8; 4],
               our_mac: &[u8; 6], dns_server: &[u8; 4], got_reply: &mut bool,
               frames: &mut u16, udp: &mut u16, timeouts: &mut u16) -> Option<[u8; 4]> {
    // frames/udp/timeouts accumulate a DIAGNOSTIC: non-empty frames collected, how many were UDP, and how
    // many nic-driver requests TIMED OUT (net-stack's deadline fired before nic-driver replied). Timeouts
    // dominating => the deadline is too short (a timing bug); empties dominating => the receiver is dead.
    *got_reply = false;   // set true once a matching DNS reply arrives - lets the caller tell
                          // "server did not reply" from "server replied but had no A record".
    // The whole exchange, the query's send included, runs against this one clock.
    let mut deadline = Deadline::paced(ctx, Budget::ms(budget_ms), Budget::ms(RX_POLL_PACE_MS));
    let mut frame = [0u8; 512];
    // Ethernet: to the gateway, which routes the datagram on to `dns_server`.
    frame[0..6].copy_from_slice(gw_mac);
    frame[6..12].copy_from_slice(our_mac);
    frame[12] = 0x08; frame[13] = 0x00;              // IPv4
    // --- DNS message at offset 42 (14 Ethernet + 20 IPv4 + 8 UDP). Build it first to size the rest.
    const D: usize = 42;
    frame[D] = 0x13; frame[D + 1] = 0x37;            // transaction id (arbitrary)
    frame[D + 2] = 0x01; frame[D + 3] = 0x00;        // flags: standard query, recursion desired
    frame[D + 4] = 0x00; frame[D + 5] = 0x01;        // qdcount = 1 (an/ns/ar counts stay 0)
    // Question: QNAME (length-prefixed labels + 0), QTYPE = A, QCLASS = IN.
    let mut pos = D + 12;
    let mut label_start = 0usize;
    let mut i = 0usize;
    while i <= hostname.len() {
        if i == hostname.len() || hostname[i] == b'.' {
            let len = i - label_start;
            if len == 0 || len > 63 || pos + 1 + len >= frame.len() - 8 { return None; }
            frame[pos] = len as u8; pos += 1;
            frame[pos..pos + len].copy_from_slice(&hostname[label_start..i]);
            pos += len;
            label_start = i + 1;
        }
        i += 1;
    }
    frame[pos] = 0; pos += 1;                         // QNAME terminator
    frame[pos] = 0x00; frame[pos + 1] = 0x01;        // QTYPE = A
    frame[pos + 2] = 0x00; frame[pos + 3] = 0x01;    // QCLASS = IN
    pos += 4;
    let dns_len = pos - D;
    let frame_len = pos;
    // --- IPv4 header.
    frame[14] = 0x45; frame[15] = 0x00;
    let total = (20 + 8 + dns_len) as u16;
    frame[16] = (total >> 8) as u8; frame[17] = total as u8;
    frame[22] = 64; frame[23] = 17;                  // TTL, protocol = UDP
    frame[26..30].copy_from_slice(our_ip);
    frame[30..34].copy_from_slice(dns_server);       // dst = the DHCP-learned DNS server
    let ip_ck = checksum(&frame[14..34]);
    frame[24] = (ip_ck >> 8) as u8; frame[25] = ip_ck as u8;
    // --- UDP header (src port 49153 - a PRIVATE port, deliberately NOT 5353/mDNS: a live LAN's constant
    // mDNS traffic to port 5353 would otherwise get matched as our DNS reply; dst port 53; cksum 0 opt).
    frame[34] = 0xc0; frame[35] = 0x01;
    frame[36] = 0x00; frame[37] = 0x35;
    let udp_len = (8 + dns_len) as u16;
    frame[38] = (udp_len >> 8) as u8; frame[39] = udp_len as u8;

    // Send THROUGH nic-driver, bounded + retrying past stray frames (Stage B: never block on a busy/
    // silent driver). Match the reply to OUR query: a UDP packet to our source port 49153 (0xc001).
    // Send the query ONCE, then RX-ONLY poll ([4]) for subsequent frames - so a reply arriving BEHIND
    // stray broadcasts on a busy LAN is caught WITHOUT re-transmitting (a re-TX drains+discards it).
    let req     = Message::from_bytes(&frame[..frame_len]);
    let rx_only = Message::from_bytes(&[4u8]);
    let mut arp_out = [0u8; 42];
    // Send the query, then COLLECT with an explicit RX poll. The first frame used to ride back on the
    // send itself; `nic-driver` no longer couples a receive to a transmit, so asking for it is now the
    // only way to get it - and a send that fails is reported rather than discarded, which is what a
    // caller waiting on a reply needs to know.
    if nic_req(ctx, pending, &req, LINK_SECS).is_none() { *timeouts += 1; }
    // ASKED AGAIN, NOT WAITED OUT. One query and nothing but listening meant one lost datagram - QEMU's DNS
    // forwarder, a WiFi retry that gave up - cost this server its whole share of the client's patience, and
    // every request held behind it waited too: four package commands in a row failed that way. A resolver
    // re-asks; so does this, every `DNS_RESEND_MS`, within the same deadline. The same transaction id and
    // port, so a reply to either copy matches, and a second reply is a stray frame like any other. (A resend
    // used to drain the reply it should have caught, when the driver tied a receive to every send; it no
    // longer does - see below.)
    let mut last_sent = gs::driver::wait::ticks(ctx);
    let mut asked = 1u32;
    let mut reply = nic_req(ctx, pending, &rx_only, LINK_SECS);
    // BOUNDED BY THE CLOCK (the note above `UDP_BUDGET_MS`). `LINK_SECS` rather than `DANCE_SECS` per
    // poll so one silent poll cannot eat half the budget on its own.
    loop {
        if deadline.expired() {
            ctx.log_fmt(format_args!(
                "net-stack: DNS gave up after {} ms and {} queries to {}.{}.{}.{} - answering the client rather than \
                 letting it time out (a late answer would desync its reply stream)", budget_ms, asked,
                dns_server[0], dns_server[1], dns_server[2], dns_server[3]));
            return None;
        }
        let (matched, answer_arp) = {
            let f: &[u8] = match &reply { Some(r) => r.payload_bytes(), None => { *timeouts += 1; &[] } };
            if !f.is_empty() {
                *frames += 1;
                if f.len() >= 24 && f[23] == 17 { *udp += 1; }
            }
            // IPv4/UDP to OUR DNS query port (49153)?
            let m = f.len() >= D + 12 && f[12] == 0x08 && f[13] == 0x00 && f[23] == 17
                && f[36] == 0xc0 && f[37] == 0x01;
            // Otherwise: is this someone (the gateway) ARPing for US? Answer so it can address the reply.
            let a = !m && build_arp_reply(f, our_ip, our_mac, &mut arp_out);
            (m, a)
        };
        if matched {
            *got_reply = true;   // a matching DNS reply arrived (whatever it contains)
            // `matched` was computed from this same reply, so it is Some here - but "is" is not
            // "will remain": one refactor of how `matched` is derived and this unwrap halts the
            // network stack. Bind what we already know rather than assert it.
            let Some(r) = reply.as_ref() else { return None };
            let f = r.payload_bytes();
            let ancount = ((f[D + 6] as usize) << 8) | (f[D + 7] as usize);
            if ancount != 0 {
                // Skip the echoed question (QNAME + QTYPE + QCLASS), then walk answers for an A record.
                let mut p = D + 12;
                while p < f.len() {
                    let len = f[p];
                    if len == 0 { p += 1; break; }
                    if len & 0xc0 == 0xc0 { p += 2; break; }   // compression pointer
                    p += 1 + len as usize;
                }
                p += 4;                                        // QTYPE + QCLASS
                let mut n = 0;
                while n < ancount {
                    if p >= f.len() { break; }
                    if f[p] & 0xc0 == 0xc0 { p += 2; }
                    else { while p < f.len() { let len = f[p]; if len == 0 { p += 1; break; } p += 1 + len as usize; } }
                    if p + 10 > f.len() { break; }
                    let atype = ((f[p] as usize) << 8) | (f[p + 1] as usize);
                    let rdlength = ((f[p + 8] as usize) << 8) | (f[p + 9] as usize);
                    p += 10;
                    if atype == 1 && rdlength == 4 && p + 4 <= f.len() {
                        return Some([f[p], f[p + 1], f[p + 2], f[p + 3]]);
                    }
                    p += rdlength;
                    n += 1;
                }
            }
            return None;   // a matching DNS reply but no A record (got_reply=true -> NoRecord)
        }
        // Not our reply. If we owe an ARP reply (the gateway asked for us), send it - and then collect
        // the next frame the same way regardless. The ARP reply's own send used to double as the next
        // receive, which is the coupling this change removed: answering somebody else's ARP is not a
        // reason to consume a frame, and when the caller ignored it that frame was destroyed.
        if answer_arp {
            // Through `nic_req`, so a CLIENT's request that arrives while we wait is held for the serve
            // loop, not consumed here as if it were the driver's answer (backlog/fixed/80 D4).
            let _ = nic_req(ctx, pending, &Message::from_bytes(&arp_out), DANCE_SECS);
        }
        // PACE THE POLL, or this loop does not wait at all.
        //
        // Op 4 is a BOUNDED poll - the driver checks for a frame a handful of times and answers, in
        // microseconds, whether or not one arrived. Twelve of those back to back is not a wait for a
        // reply, it is twelve instant questions: the whole loop finished in 78 ms on hardware and
        // reported that DNS could not resolve, 78 ms after the DHCP offer that preceded it. No resolver
        // answers that fast, and the fallback address hid it.
        //
        // This loop used to be paced by accident. Its frames came from the reply to a TRANSMIT, and the
        // driver polled after transmitting; removing that coupling was right, but it took the wait away
        // with it and left the retry counting rather than waiting. `drain_scan` already carries the same
        // pacing for the same reason - a poll is a question, and asking it twelve times in a row does
        // not make the answer arrive sooner.
        deadline.pause();
        if gs::driver::wait::ticks(ctx).wrapping_sub(last_sent) >= ticks_ms(ctx, DNS_RESEND_MS) {
            if nic_req(ctx, pending, &req, LINK_SECS).is_none() { *timeouts += 1; }
            last_sent = gs::driver::wait::ticks(ctx);
            asked += 1;
        }
        reply = nic_req(ctx, pending, &rx_only, LINK_SECS);
    }
}

// --- Socket as capability (§7.10): a UDP socket is a delegated resource cap minted by net-stack,
// the SAME mechanism `fs` uses for a file. A client opens a socket (net-stack mints + grants the cap),
// then INVOKES the cap to send a datagram - the kernel badges the invocation with the socket's
// ResourceId so net-stack knows which socket, without the kernel knowing what a socket is.
const MAX_SOCKETS: usize = 8;
const RIGHT_READ:  u8 = 1 << 0;
const RIGHT_WRITE: u8 = 1 << 1;
const RIGHT_GRANT: u8 = 1 << 4;

#[derive(Clone, Copy)]
struct Socket { rid: u64, port: u16 }

// ── Operations on a TCP capability ─────────────────────────────────────────────────────────────
//
// A badged invocation already names its resource, so the payload's first byte is the OPERATION and
// nothing else has to be threaded through it. Which set applies is decided by what the resource IS -
// a listener, a connection, or a UDP socket - which the service looks up rather than the client
// asserting. A client cannot claim a listener is a connection: it holds a capability to one specific
// resource, and net-stack knows what that resource is.
//
// UDP sockets keep their existing wire shape (`[dest_ip(4), dest_port(2), data..]`, no op byte),
// because they are identified the same way and changing a working surface to look symmetrical is
// the kind of tidying §26.2 asks not to do.

/// Listener: take the next connection that completed its handshake. Reply carries the connection
/// capability, or is empty when nothing is waiting.
const LOP_ACCEPT: u8 = 0;
/// Listener: stop answering on this port and release the slot.
///
/// **This has to be an explicit operation, and its absence was a real leak.** Dropping the client's
/// capability does NOT tell the owner, which learns it only by asking (`release_unheld`). So a `net listen`
/// that finished left the port registered forever, and after `MAX_LISTEN` runs the machine could
/// never listen again until net-stack restarted. Found on the Pi 2: the second `net listen 8080` was
/// refused, which is exactly right and exactly unhelpful.
///
/// The same rule `fs` follows for a file: the holder closes it, and the owner reclaims.
const LOP_CLOSE: u8 = 1;

/// Connection: read whatever has been delivered in order and not yet taken.
/// The first byte of an op 21 (TCP transaction) reply (`backlog/fixed/80` D5).
const TCP_OK: u8 = 0;
const TCP_FAILED: u8 = 1;
/// Op 23: open an outbound TCP connection and hand it to the caller as a capability.
const OP_CONNECT: u8 = 23;
const COP_RECV: u8 = 0;
/// Connection: queue the rest of the payload for sending.
const COP_SEND: u8 = 1;
/// Connection: begin an orderly close.
const COP_CLOSE: u8 = 2;
/// Connection: report state, bytes readable, bytes unacknowledged, the fault, and whether the peer is done sending
/// and all of it is read - without moving any of it.
const COP_STAT: u8 = 3;
/// Connection: where this service's time has gone since its count began (`tcp::Spent`), and this connection's
/// unacknowledged bytes, without moving any data: what `net speed` reports as the split between `nic-driver`,
/// this service and waiting to be asked (backlog/fixed/119). The count is the service's, not this connection's: it
/// starts at a connection's first read and starts again when a read connection is released, so a caller
/// compares two answers and takes a smaller one as a restart, never as a measure.
const COP_SPENT: u8 = 4;

/// Build one UDP datagram from `src_port` to `dest_ip:dest_port`, addressed through `gw_mac`, into `frame`.
/// Returns the frame's length. The UDP checksum is left zero, which IPv4 permits.
fn build_udp(frame: &mut [u8; 1600], gw_mac: &[u8; 6], our_ip: &[u8; 4], our_mac: &[u8; 6],
             src_port: u16, dest_ip: &[u8; 4], dest_port: u16, data: &[u8]) -> usize {
    let dlen = data.len().min(frame.len() - 42);
    frame[0..6].copy_from_slice(gw_mac);
    frame[6..12].copy_from_slice(our_mac);
    frame[12] = 0x08; frame[13] = 0x00;                  // IPv4
    frame[14] = 0x45;
    let total = (20 + 8 + dlen) as u16;
    frame[16] = (total >> 8) as u8; frame[17] = total as u8;
    frame[22] = 64; frame[23] = 17;                      // TTL, UDP
    frame[26..30].copy_from_slice(our_ip);
    frame[30..34].copy_from_slice(dest_ip);
    let ip_ck = checksum(&frame[14..34]);
    frame[24] = (ip_ck >> 8) as u8; frame[25] = ip_ck as u8;
    frame[34] = (src_port >> 8) as u8; frame[35] = src_port as u8;
    frame[36] = (dest_port >> 8) as u8; frame[37] = dest_port as u8;
    let ulen = (8 + dlen) as u16;
    frame[38] = (ulen >> 8) as u8; frame[39] = ulen as u8;
    frame[42..42 + dlen].copy_from_slice(&data[..dlen]);
    42 + dlen
}

/// Send a UDP datagram (src_port -> dest_ip:dest_port carrying `data`) THROUGH nic-driver and copy the
/// response's UDP payload into `out`. Returns the payload length, or None (no gateway / no reply).
fn udp_roundtrip(ctx: &ServiceContext, pending: &mut Displaced, gw_mac: &[u8; 6], our_ip: &[u8; 4], our_mac: &[u8; 6],
                 src_port: u16, dest_ip: &[u8; 4], dest_port: u16, data: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut frame = [0u8; 1600];
    let n = build_udp(&mut frame, gw_mac, our_ip, our_mac, src_port, dest_ip, dest_port, data);
    let req = Message::from_bytes(&frame[..n]);

    // SEND ONCE, THEN RX-POLL. This used to re-transmit the datagram on every pass and read whatever
    // came back from the SEND, which is the shape the DNS path above was fixed out of and for the same
    // reason: `nic-driver` no longer couples a receive to a transmit, so the answer has to be ASKED
    // for with an RX-only poll ([4]) - and a re-TX drains the frame that had already arrived and
    // throws it away. On a live LAN the real reply sits behind stray broadcast traffic, so every retry
    // destroyed it and the caller was told nobody answered.
    //
    // Found on the T630 by `sock`, the only caller: "nothing came back" from 192.168.4.1 while
    // `net dns` resolved through that same server in the same run. QEMU cannot show it - SLIRP has no
    // stray traffic to bury the reply and answers faster than the loop can spin - which is why this
    // survived every green suite.
    if nic_req(ctx, pending, &req, DANCE_SECS).is_none() {
        // The SEND failing is a different fault from nobody answering, and worth separating for
        // whoever reads the log next.
        ctx.log("net-stack: a socket datagram could not be handed to nic-driver");
        return None;
    }
    let rx_only = Message::from_bytes(&[4u8]);
    let mut arp_out = [0u8; 42];
    let mut deadline = Deadline::paced(ctx, Budget::ms(UDP_BUDGET_MS), Budget::ms(RX_POLL_PACE_MS));
    let mut reply = nic_req(ctx, pending, &rx_only, LINK_SECS);
    loop {
        if deadline.expired() { return None; }
        let (matched, answer_arp) = {
            let f: &[u8] = match &reply { Some(r) => r.payload_bytes(), None => &[] };
            // A UDP packet FROM dest_ip back TO our src_port. f[36..38] is the reply's DESTINATION
            // port, which is the source port we sent from.
            let m = f.len() >= 42 && f[12] == 0x08 && f[13] == 0x00 && f[23] == 17
                && f[26] == dest_ip[0] && f[27] == dest_ip[1] && f[28] == dest_ip[2] && f[29] == dest_ip[3]
                && f[36] == (src_port >> 8) as u8 && f[37] == src_port as u8;
            // ANSWER AN ARP FOR US WHILE WE WAIT. A gateway that has forgotten our MAC asks for it
            // before it can deliver the reply; staying silent here means the reply is never sent at
            // all. The DNS path already does this - a peer on a real LAN does it and SLIRP does not.
            let a = !m && build_arp_reply(f, our_ip, our_mac, &mut arp_out);
            (m, a)
        };
        if matched {
            // Computed from this same reply, so it is Some - but bind it rather than unwrap it, the
            // way the DNS loop does: one refactor of how `matched` is derived and an unwrap here
            // halts the network stack.
            let Some(r) = reply.as_ref() else { return None };
            let f = r.payload_bytes();
            let payload_len = (((f[38] as usize) << 8) | (f[39] as usize)).saturating_sub(8);
            let n = payload_len.min(f.len() - 42).min(out.len());
            out[..n].copy_from_slice(&f[42..42 + n]);
            return Some(n);
        }
        if answer_arp {
            let _ = nic_req(ctx, pending, &Message::from_bytes(&arp_out), DANCE_SECS);
        }
        // PACE IT. Op 4 is a bounded poll that answers in microseconds whether or not a frame
        // arrived, so N of them back to back is N instant questions rather than a wait - the exact
        // defect measured on the DNS path, where the whole loop finished in 78 ms and reported that
        // nothing had answered.
        deadline.pause();
        reply = nic_req(ctx, pending, &rx_only, LINK_SECS);
    }
}

/// Passes of the TCP transaction loop. A BACKSTOP on work, not the bound - `budget_ms` bounds the
/// duration and is meant to be what actually stops us.
///
/// It was 400, and on hardware 400 unpaced passes took 0.4 SECONDS against an 8 second budget: the
/// loop spun through its whole allowance while a 7 to 35 ms round trip was still in flight, then
/// reported "the budget expired" having used a twentieth of it. QEMU hid this completely, because a
/// SLIRP peer answers faster than the loop can spin. The real fix is the pacing below; this number is
/// raised so that the TIME bound is the one that bites, which is what it always claimed to be.
const TCP_STEPS: usize = 20_000;

/// One complete TCP transaction, driven synchronously inside a client request.
///
/// **Why this shape, and what it is not.** `docs/net-tags-design.md` forbids any unsolicited driver
/// traffic until its phase 2/3 land: net-stack serves clients and receives nic-driver replies on ONE
/// untagged endpoint, so a background poll consumes client messages. That makes a BACKGROUND TCP
/// engine a prerequisite-blocked change, and it is recorded as the next step rather than smuggled in
/// here. (Note 2026-10-09: phases 2 and 3 have since landed, and `poll_step` now lets every live
/// connection progress between requests; this function is still the client-driven transaction.)
///
/// What is not blocked is driving the same state machine from inside a request, which is exactly how
/// `udp_roundtrip` and `ping` already work and opens no window that is not already open. So this
/// connects, sends, reads until the peer closes or the budget expires, and closes - exercising the
/// handshake, sequencing, cumulative ACK, retransmission and the FIN exchange end to end.
///
/// Bounded twice over: `budget_ms` caps the whole transaction, and every inner loop has its own
/// iteration ceiling, so a peer that answers slowly costs a deadline and a peer that answers never
/// costs the same.
/// `#[inline(never)]` DELIBERATELY. Inlined into `service_main` this carried its 1600-byte frame
/// buffer, and `feed_*`'s two more, into the one frame the whole service lives in - measured at 98 KiB
/// against the Pi 2's 256 KiB user stack, the deepest single frame in the system. `stack_fit_check`
/// bounds ONE frame and says so; it cannot see the sum along a call path, which is what a 98 KiB entry
/// frame plus nested callees actually is. Same idiom the shell already uses for its record builders.
#[inline(never)]
fn tcp_transact(ctx: &ServiceContext, pending: &mut Displaced, t: &mut tcp::Tcp, net: &tcp::Net,
                dst: [u8; 4], dport: u16, req: &[u8], out: &mut [u8],
                budget_ms: u64) -> Result<usize, tcp::Fault> {
    let mut frame = [0u8; 1600];
    // No clock, no transaction. Every deadline below reads `now_ms(..).unwrap_or(0)`, so without a
    // clock the budget never expires and a peer that never answers holds this loop forever. Refused
    // up front instead, and said, rather than bounded by nothing (26.6).
    if !t.have_clock() {
        ctx.log("net-stack: tcp refused - no usable clock, so the transaction could not be bounded");
        return Err(tcp::Fault::None);
    }
    let start = t.now_ms(ctx).unwrap_or(0);
    let deadline = start + budget_ms;

    t.stat_seen = 0; t.stat_matched = 0; t.stat_sent = 0;
    t.tx_n = 0; t.tx_log = [0u8; 24];
    if !t.has_free_slot() { release_unheld(ctx, t); }
    let i = match t.connect(ctx, 1, dst, dport, net.peer_mac) { Some(i) => i, None => return Err(tcp::Fault::None) };

    // The opening SYN. Sent through the same path every other frame uses; the SYN-ACK comes back
    // through the drain below, since nic-driver answers a TX with one status byte and no frame.
    let n = t.syn_frame(ctx, net, i, &mut frame);
    if n > 0 {
        t.stat_sent = t.stat_sent.saturating_add(1);
        let r = nic_req(ctx, pending, &Message::from_bytes(&frame[..n]), LINK_SECS);
        t.note_tx(&frame[..n], r.is_some());
    }

    let mut wrote = false;
    let mut got = 0usize;
    // Consecutive passes that neither sent nor received anything.
    let mut empty: u32 = 0;

    // ONE loop for the whole connection. Each pass: let the state machine emit whatever it owes
    // (retransmission, data, FIN), then drain one batch of frames into it.
    for _ in 0..TCP_STEPS {
        if t.now_ms(ctx).unwrap_or(0) >= deadline { break; }

        // Hand the request over as soon as the handshake completes.
        if !wrote && t.conns[i].state == tcp::State::Established {
            t.write(1, req);
            wrote = true;
        }

        // Emit. `poll_one` returns at most one frame, so this is bounded by MAX_CONNS trivially.
        let n = t.poll_one(ctx, net, i, &mut frame);
        if n > 0 {
            t.stat_sent = t.stat_sent.saturating_add(1);
            let r = nic_req(ctx, pending, &Message::from_bytes(&frame[..n]), LINK_SECS);
            t.note_tx(&frame[..n], r.is_some());
            empty = 0;
        } else {
            // Nothing to send: ask for received frames explicitly, or a peer that is talking while
            // we are silent would never be heard.
            // Two statements rather than one, because the stash is borrowed by BOTH calls and
            // cannot be lent twice at once. Splitting them is also the truer order: ask the driver,
            // then feed what it said.
            let batch = nic_drain(ctx, pending);
            if feed_batch(ctx, pending, t, net, batch) { empty = 0; } else { empty += 1; }
        }

        // PACE AN EMPTY PASS. Without this the loop spins: nothing to send, nothing received, and
        // another pass immediately - which burned 400 passes in 0.4 s on hardware while the peer's
        // reply was still on the wire. The shape is `drain_scan`'s and the reasoning is the same one
        // recorded there: yield for the first few, because a reply usually follows the frame that
        // prompted it and the moments just after traffic are the worst time to go blind; only sleep
        // once the wire really has nothing.
        if empty > 0 {
            if empty <= EMPTY_YIELDS {
                gs::task::yield_now(ctx);
            } else {
                gs::task::sleep_ms(ctx, RX_POLL_PACE_MS);
            }
        }

        // Collect whatever has been delivered in order.
        if t.conns[i].readable() > 0 && got < out.len() {
            got += t.read(1, &mut out[got..]);
        }

        let st = t.conns[i].state;
        // DRAIN BEFORE LEAVING. A closed connection may still hold delivered bytes the client has
        // not taken, and `forget` below reclaims the arena. Breaking on the state alone threw away
        // whatever arrived in the same pass as the FIN.
        if st == tcp::State::Closed && t.conns[i].readable() == 0 { break; }
        // The peer said it is done sending. Take what is left and close from our side.
        if st == tcp::State::CloseWait && wrote {
            t.close(1);
        }
    }

    let fault = t.conns[i].fault;
    // Carried out of the connection before the slot is released, so the op arm can say how far this
    // got. Without it, a transaction that simply never connected is indistinguishable from one that
    // connected and was answered with nothing.
    t.last_state = t.conns[i].state;
    t.last_retx = t.conns[i].retx_count;
    // Best effort: send our FIN if we still owe one, then let the slot go. A connection left in the
    // table would hold an arena for nothing.
    t.close(1);
    let n = t.poll_one(ctx, net, i, &mut frame);
    if n > 0 { let _ = nic_req(ctx, pending, &Message::from_bytes(&frame[..n]), LINK_SECS); }
    t.forget(1);

    if got == 0 && fault != tcp::Fault::None { Err(fault) } else { Ok(got) }
}

/// Open an outbound connection owned by resource `rid` and drive it to Established, inside the request.
///
/// The first half of [`tcp_transact`], stopping where that one starts writing: from Established on the
/// connection belongs to its capability, and `poll_step` moves it between requests exactly as it does
/// an accepted one. Bounded by `budget_ms`, and by `connect`'s own 10 s handshake deadline. On failure
/// the slot is released here, so a refused open strands nothing.
#[inline(never)]
fn tcp_open(ctx: &ServiceContext, pending: &mut Displaced, t: &mut tcp::Tcp, net: &tcp::Net,
            rid: u64, dst: [u8; 4], dport: u16, budget_ms: u64, via: &mut u8) -> Result<usize, tcp::Fault> {
    let mut frame = [0u8; 1600];
    if !t.have_clock() {
        ctx.log("net-stack: connect refused - no usable clock, so the handshake could not be bounded");
        return Err(tcp::Fault::None);
    }
    let deadline = t.now_ms(ctx).unwrap_or(0) + budget_ms;
    let i = match t.connect(ctx, rid, dst, dport, net.peer_mac) { Some(i) => i, None => return Err(tcp::Fault::None) };
    // OVER A RADIO, AT MOST WHAT IT SAYS IT HOLDS, and `RCV_RADIO` for one that does not say (`Conn::small_window` says why), decided now,
    // before the SYN settles it.
    // The same answer goes back to the client with its capability (`[1, via]`), so a program can say which
    // link it used without asking anything itself (backlog/fixed/140).
    // A client is told 2 for either radio: which one is this service's concern, not its.
    let carrier = link_carrier(ctx, pending);
    *via = carrier.min(2);
    if carrier >= 2 {
        let most = radio_room(ctx, pending).unwrap_or(if carrier == 3 { tcp::RCV_DONGLE } else { tcp::RCV_RADIO });
        t.conns[i].small_window(most);
        ctx.log_fmt(format_args!(
            "net-stack: connect - the radio carries the link, so this connection offers at most a {} KiB window",
            most / 1024));
    }
    let n = t.syn_frame(ctx, net, i, &mut frame);
    if n > 0 {
        let r = nic_req(ctx, pending, &Message::from_bytes(&frame[..n]), LINK_SECS);
        t.note_tx(&frame[..n], r.is_some());
        if r.is_none() { ctx.log("net-stack: connect - nic-driver did not take the SYN"); }
    } else {
        ctx.log("net-stack: connect - no SYN could be built");
    }
    let mut empty: u32 = 0;
    for _ in 0..TCP_STEPS {
        match t.conns[i].state {
            tcp::State::Established => return Ok(i),
            tcp::State::Closed => break,
            _ => {}
        }
        if t.now_ms(ctx).unwrap_or(0) >= deadline { break; }
        // The same pass as `tcp_transact`'s: emit what the machine owes (the SYN's retransmission, the
        // handshake's ACK), else drain, and pace an empty pass rather than spin.
        let n = t.poll_one(ctx, net, i, &mut frame);
        if n > 0 {
            let r = nic_req(ctx, pending, &Message::from_bytes(&frame[..n]), LINK_SECS);
            t.note_tx(&frame[..n], r.is_some());
            empty = 0;
        } else {
            let batch = nic_drain(ctx, pending);
            if feed_batch(ctx, pending, t, net, batch) { empty = 0; } else { empty += 1; }
        }
        if empty > 0 {
            if empty <= EMPTY_YIELDS { gs::task::yield_now(ctx); } else { gs::task::sleep_ms(ctx, RX_POLL_PACE_MS); }
        }
    }
    let fault = t.conns[i].fault;
    t.last_state = t.conns[i].state;
    t.forget(rid);
    Err(if fault == tcp::Fault::None { tcp::Fault::ConnectTimeout } else { fault })
}

/// Feed one RAW frame into the state machine. Returns true if it was ours.
///
/// THIS FUNCTION DOES NOT TRANSMIT, and that is the point rather than an omission. net-stack has one
/// endpoint and one receive slot, so calling `nic_req` from inside the handling of another
/// `nic_req` reply nests request/reply on a single slot and desyncs them - the failure
/// `docs/net-tags-design.md` describes. On a Pi 2 that lost every acknowledgement this stack built:
/// 3 SYN-ACKs matched, 8 frames handed over, 4 on the wire, and the peer retransmitting its SYN-ACK
/// eight times into a connection that would never complete.
///
/// Anything the state machine wants to say is now RECORDED (`ack_due`) and sent by `poll_one` on the
/// transaction loop's next pass, where there is no outer reply in flight.
///
/// The one exception is ARP, which is answered here because it is not TCP and cannot wait for a
/// connection's poll - a peer that cannot resolve us cannot reach us at all.
fn feed_frame(ctx: &ServiceContext, pending: &mut Displaced, t: &mut tcp::Tcp, net: &tcp::Net, f: &[u8]) -> bool {
    let mut arp_out = [0u8; 42];
    if build_arp_reply(f, &net.our_ip, &net.our_mac, &mut arp_out) {
        // Answered inline because it is the only way a peer learns our MAC while we hold the service,
        // and the reply is fire-and-forget: nothing here depends on what comes back, so the nesting
        // hazard above does not apply to it.
        let _ = nic_req(ctx, pending, &Message::from_bytes(&arp_out), LINK_SECS);
        return true;
    }
    if f.len() < tcp::HDR { return false; }
    let mut sink = [0u8; 1600];
    t.on_frame(ctx, net, f, &mut sink);
    true
}

/// How often the serve loop wakes to answer for itself when no client is asking.
///
/// A hundred milliseconds. The things it has to be quick enough for are an ARP request (a peer
/// retries about once a second), an inbound ping (one a second, and the poll interval lands directly
/// in the reported round trip), and later a TCP retransmission timer whose floor is `RTO_MIN_MS` =
/// 200 ms. Ten wakes a second is also the ceiling on what this costs: each is ONE drain request to
/// `nic-driver`, and only when nothing else woke us.
const POLL_MS: u64 = 100;
/// While somebody is talking to this machine it looks this often instead, for `HEARD_MS` after the last frame sent to it. The
/// frame after a first one is answered from here: at `POLL_MS` a connection waited for one look to be greeted and for a
/// second to be noticed, 0.2 s of the 1.2 s a 10 MB file took (T630, 2026-12-30, `backlog/218`), and each ping up to 100 ms.
const HEARD_POLL_MS: u64 = 10;
/// Longer than the second between two pings.
const HEARD_MS: u64 = 2_000;
/// WHILE FRAMES ARE ARRIVING there is no poll interval at all: a download's frames queue in the driver's
/// receive ring, and nothing takes them out but a poll. At `POLL_MS` a window of data waited up to 100 ms to be
/// read in - a 2 KiB window refilled ten times a second was 9 KiB/s on the VisionFive over WiFi AND Ethernet,
/// and 5.5 KiB/s in QEMU (2026-10-18) - and a 1 ms interval was no better on a board, where any wait is a
/// scheduler tick. So while polls find frames they run back to back in bursts (`STREAM_BURST_MS`), with a look
/// for a client between bursts that does not wait. Back to `POLL_MS` as soon as a poll finds nothing, so an
/// idle machine costs what it did.
/// How long a READ may spend taking in what the driver already holds before it answers. A reader waiting
/// on a connection is when the bytes are owed soonest, so it drains the driver while frames keep coming,
/// up to this: bounded, so one connection's reader cannot keep the service from its other clients.
const RECV_DRAIN_MS: u64 = 5;
/// How long a send waits here for room before it is answered with what was taken, nothing: its client then looks whether the
/// other end still takes anything, and answers whoever asked it something meanwhile.
const ROOM_MS: u64 = 200;
/// How long after a frame came for this machine the next is looked for without a pause, while data it sent is not yet
/// acknowledged. A pause is a scheduler tick, 10 ms, and a gigabit cable empties the whole send arena in two of them; an
/// acknowledgement on a local network is here in well under one. Over the cable only: a radio is asked over USB.
const ACK_LOOK_MS: u64 = 3;
/// How long one burst of taking frames may run before a client is looked for. Short, so a request waits no
/// more than this; long enough that the burst, not the gaps between, is what the time is spent on.
const STREAM_BURST_MS: u64 = 4;
/// How long a connect waits for a closing connection's slot when the table is full (`OP_CONNECT`). TIME_WAIT
/// here is 2 s, and a FIN exchange is a round trip or two, so 4 s covers both; a client asking for a
/// connection waits 20 s for its answer.
const CONNECT_SLOT_WAIT_MS: u64 = 4_000;
/// Let go of every connection and listener nobody holds a capability to any more, and of a closed connection whose
/// peer never lets it end (`tcp::ORPHAN_MS`): a program that is ended closes
/// nothing, and the kernel knows its capabilities went with it (`gs::resource::held`, backlog/fixed/142). Asked only when
/// something is refused for want of room, so a machine with room asks nothing.
fn release_unheld(ctx: &ServiceContext, t: &mut tcp::Tcp) {
    // An id this service does not own any more (`Err`) is one nobody can use either.
    let held = |rid: u64| gs::resource::held(ctx, rid) == Ok(true);
    while let Some((rid, idle, closed)) = t.release_unheld(ctx, held) {
        let _ = gs::resource::revoke(ctx, rid);
        ctx.log_fmt(format_args!(
            "net-stack: released a connection {}, last used {} ms ago",
            if closed { "closed by its program, whose peer never let it end" }
            else { "nobody holds any more (its program ended without closing it)" }, idle));
    }
    while let Some((rid, port)) = t.unlisten_unheld(held) {
        let _ = gs::resource::revoke(ctx, rid);
        ctx.log_fmt(format_args!(
            "net-stack: port {} is free again - nobody holds its listener any more (its program ended without closing it)", port));
    }
}

/// How long ONE frame the poll step sends may wait on the driver.
///
/// **Set from what the hardware costs, not from what looks tidy.** The first version of this was
/// 20 ms, chosen because it is comfortably under `POLL_MS` - and it broke a connection that had been
/// working: on a Pi 2 the dwc2 driver needs longer than that for an ordinary frame, so every frame
/// the poll sent timed out, including the one carrying an echo. A bound that the normal case cannot
/// meet is not a bound, it is an outage.
///
/// 200 ms gives the slowest driver in the tree room while still being a fifth of a client's
/// patience. `poll_tx_slow` counts what actually happens, so the next person sets this from a
/// measurement rather than from my estimate.
const POLL_TX_MS: u64 = 200;

/// The whole poll step's budget. Checked between frames, so the step stops issuing new work once it
/// is spent rather than running to completion however long that takes.
///
/// A quarter of a second (it was half a second; see the budget ordering below): long enough for a few
/// frames on a slow driver, and well inside any client's deadline. The failure this exists to prevent is a poll outlasting the
/// request it is keeping waiting.
const POLL_BUDGET_MS: u64 = 250;

/// A serve pass slower than this is REPORTED. It is not a bound and nothing is aborted - it is the
/// instrument that separates "this loop was starved" from "this loop was running and the message was
/// not delivered", which no existing line could distinguish.
///
/// One second, because a healthy pass is `POLL_MS` (100) plus at most `POLL_BUDGET_MS` (250), so a
/// second is four times the worst legitimate pass and cannot fire on an ordinary busy moment. A
/// `nic_req` waiting out its full `LINK_SECS` is exactly the kind of pass worth hearing about.
const SLOW_PASS_MS: u64 = 1_000;
/// The status a stack that has never had a link reports: TEXT, not a record, and the shell matches all
/// nineteen bytes of it to say "no link since boot" rather than print it as addresses. So nothing may
/// edit it in place - see the status reply.
const NO_LINK_STATUS: [u8; 19] = *b"link down (no cable";
const _: () = assert!(SLOW_PASS_MS > POLL_MS + POLL_BUDGET_MS,
    "a healthy pass must not trip the slow-pass report, or the report is noise");

// ── The three budgets, and the order they MUST be in ───────────────────────────────────────────
//
// **These collided, and hardware paid for it twice.** `HOLD_MS` (how long a displaced client
// request is kept) and `POLL_BUDGET_MS` (how long a poll step may run) were both 500 ms, set an
// hour apart and never compared: a request stashed at the START of a poll expired at exactly the
// moment that poll finished. On a Pi 2 that ate the echo of a `net listen` session - the board logged
// `received 14 byte(s)`, held the reply request, dropped it, and the client timed out against a
// connection that was working perfectly.
//
//     POLL_BUDGET_MS  <  HOLD_MS  <  the shortest client deadline
//
// A held request must outlive the longest thing that can delay it being served (one poll step), and
// must be served well before the client stops waiting (3 s, the shell's status query).
//
// ASSERTED, not written down, because a comment is what failed: two numbers that had to relate were
// recorded separately and drifted into collision. Breaking the ordering now stops the build.
const _: () = assert!(POLL_BUDGET_MS < HOLD_MS,
    "a held request must outlive a poll step, or the poll drops the very request it delays");
// NO UPPER BOUND ANY MORE, and its removal is the fix rather than a relaxation. This used to assert
// `HOLD_MS < 3_000` - "a held request must be served before the shortest client deadline" - which was
// true when every client here waited 3 s and became a defect the moment the transaction path waited
// 20 s: net-stack threw requests away at 1.5 s while their client sat patiently for eighteen seconds
// more, timed out, re-sent, and had the re-send answered in milliseconds (`backlog/fixed/29`, measured at
// 19.67 s and 19.99 s on a Dell Wyse). A constant cannot know a client's deadline, so it no longer
// guesses: the CLIENT SAYS, in byte 1, and `HOLD_MS` is now only the default for a badged invocation
// that carries no header. The ordering assertion above still binds, and is the one that matters.

/// One bounded pass of work nobody asked for: drain the NIC once and answer for ourselves.
///
/// **This is the tick that was reverted, and it is only safe to bring back now.** The revert note at
/// the top of the serve loop says why it went: net-stack serves clients and receives driver replies on one endpoint,
/// so anything that talked to the driver unasked stole client messages, and a once-a-second tick
/// turned a latent race into a permanent one. `docs/net-tags-design.md` set the precondition in
/// capitals - do not add a tick before the correlation is fixed. Phase 2 (sifting) and phase 3 (the
/// bounded stash) are both in, and the client hop carries a tag, so a client met here is identified,
/// kept, and served by the loop below rather than consumed.
///
/// What it buys today, which is not speculative: the machine ANSWERS FOR ITSELF while idle. Every
/// ARP reply this service builds is inside a drain loop, so between commands a peer asking "who has
/// this address" got nothing; and an inbound ping was never answered at all, because no echo-request
/// handler existed. Both are the ordinary way one machine checks another is alive.
///
/// Bounded in every direction: one drain, at most the frames it returns, one pass of the connection
/// table. Returns whether anything arrived, so the caller can keep polling while the wire is busy
/// instead of sleeping through a burst.
fn poll_step(ctx: &ServiceContext, pending: &mut Displaced, st: &NetState,
             t: &mut tcp::Tcp, net: &tcp::Net, asks: &mut UdpAsks) -> bool {
    // THE BUDGET. Everything below checks it before issuing more driver work, so this step cannot
    // outlast its own interval and starve the client the service exists to answer.
    let t0 = gs::driver::wait::ticks(ctx);
    let budget = ticks_ms(ctx, POLL_BUDGET_MS);
    let batch = nic_drain_ms(ctx, pending, POLL_TX_MS);
    let td = gs::driver::wait::ticks(ctx);
    // Counted from a connection's first read (`tcp::Spent`), so a connect and its handshake are not.
    let counting = t.spent.since != 0;
    if counting {
        t.spent.polls += 1;
        t.spent.drains += 1;
        t.spent.drain_ticks += td.wrapping_sub(t0);
    }
    let any = poll_frames(ctx, pending, st, t, net, asks, batch.as_ref(), t0, budget);
    // WHAT THE WINDOWS NOW ALLOW GOES OUT IN THIS STEP: an acknowledgement just read may have opened them, and
    // `poll_frames` sent at most one segment per connection (backlog/fixed/132).
    for i in 0..tcp::MAX_CONNS {
        if t.conns[i].can_send() { push_out(ctx, pending, t, net, i, t0, budget); }
    }
    if counting && t.spent.since != 0 {
        t.spent.poll_ticks += gs::driver::wait::ticks(ctx).wrapping_sub(t0);
    }
    any
}

/// The rest of [`poll_step`], on the batch the driver answered with: split out so the step's time is
/// counted on every way out of it (`tcp::Spent`).
#[allow(clippy::too_many_arguments)]
fn poll_frames(ctx: &ServiceContext, pending: &mut Displaced, st: &NetState, t: &mut tcp::Tcp, net: &tcp::Net,
               asks: &mut UdpAsks, batch: Option<&Message>, t0: u64, budget: u64) -> bool {
    let spent = |ctx: &ServiceContext| gs::driver::wait::ticks(ctx).wrapping_sub(t0) >= budget;
    let m = match batch { Some(m) => m, None => return false };
    let p = m.payload_bytes();
    if p.is_empty() { return false; }
    let count = p[0] as usize;
    if t.spent.since != 0 {
        t.spent.frames += count as u32;
        if count == 0 { t.spent.empty += 1; }
    }
    let mut pos = 1usize;
    let mut any = false;
    let mut out = [0u8; 1600];
    // THE BURST HAS PAUSED: the driver had nothing. Whatever a connection took in without acknowledging yet
    // (`tcp::ACK_EVERY`) is acknowledged in this pass, by `poll_one` below.
    if count == 0 { t.flush_acks(); }
    t.more_to_read = count > 0;
    for _ in 0..count {
        if pos + 2 > p.len() { break; }
        let fl = u16::from_le_bytes([p[pos], p[pos + 1]]) as usize;
        pos += 2;
        if pos + fl > p.len() { break; }
        let f = &p[pos..pos + fl];
        pos += fl;
        any = true;
        // Out of budget: the frames already read are still fed to the state machine below, but no
        // more REPLIES are sent this pass. Feeding is arithmetic; replying is a driver round trip,
        // and only the second one can hold the service up.
        let quiet = spent(ctx);

        // ARP for us. Answered first because without it nothing else can reach us at all.
        let mut arp_out = [0u8; 42];
        // Sent to this machine alone, or asking for it by its address: what everybody is sent says nothing of a conversation.
        if f.len() >= 6 && f[..6] == st.our_mac { t.heard = gs::driver::wait::ticks(ctx); }
        if build_arp_reply(f, &st.our_ip, &st.our_mac, &mut arp_out) {
            t.heard = gs::driver::wait::ticks(ctx);
            if !quiet {
                let _ = nic_req_ms(ctx, pending, &Message::from_bytes(&arp_out), POLL_TX_MS);
            }
            continue;
        }
        // A ping addressed to us.
        let n = build_icmp_reply(f, &st.our_ip, &st.our_mac, &mut out);
        if n > 0 {
            if !quiet {
                let _ = nic_req_ms(ctx, pending, &Message::from_bytes(&out[..n]), POLL_TX_MS);
            }
            continue;
        }
        // The answer to a UDP ask (op 12): handed straight to the client that asked, whose reply cap
        // has been held for exactly this. One try_send, so it costs this step nothing to deliver.
        if asks.deliver(ctx, f) {
            continue;
        }
        // Anything else that is TCP for one of our connections. `on_frame` never transmits - it
        // records what is owed and `poll_one` below sends it, which is the separation that took a
        // day of hardware debugging to find (see `Conn::ack_due`).
        if fl >= tcp::HDR {
            let mut sink = [0u8; 1600];
            t.on_frame(ctx, net, f, &mut sink);
        }
    }

    // ---- REAP finished connections ----
    //
    // A connection that has reached `Closed` with nothing left to read is done, but its slot is NOT
    // free: `in_use` is `state != Closed || rid != 0`, so an owned connection holds its slot even
    // after the protocol has finished with it. With `MAX_CONNS` slots that is a leak measured in
    // twos - the table fills and no further connection, inbound or outbound, can be made.
    //
    // Revoking is the right way to tell the client, rather than a reply it has to ask for: its next
    // invocation gets `CapRevoked` from the KERNEL, which is the same answer a deleted file gives
    // and needs no cooperation from a client that may already have moved on (§7.5, §7.10).
    //
    // `readable() == 0` is the guard that matters: a peer's last bytes and its FIN can arrive
    // together, and reaping on the state alone would discard data the client has not taken yet -
    // the same mistake the transaction loop's "DRAIN BEFORE LEAVING" comment records.
    for i in 0..tcp::MAX_CONNS {
        let c = &t.conns[i];
        // Unread bytes keep a slot only while its client may still read them (`Conn::reapable`).
        if c.reapable() {
            let rid = c.rid;
            let sent = c.sending;
            t.spent.srtt_ms = c.srtt_ms();
            t.forget(rid);
            let _ = gs::resource::revoke(ctx, rid);
            ctx.log("net-stack: a finished connection was reaped and its slot released");
            if sent.bytes >= 64 * 1024 {
                ctx.log_fmt(format_args!(
                    "net-stack: the connection sent {} KiB - {} acknowledgements, the congestion window {} KiB at its widest, {} losses the peer told of, {} timeouts, {} segments sent again, {} of them needlessly; {} times nothing was lost after all",
                    sent.bytes / 1024, sent.acks, sent.widest / 1024, sent.told, sent.timed_out, sent.again, sent.twice, sent.undone));
            }
            report_spent(ctx, &mut t.spent);
        }
    }

    // A PEER WAS REFUSED FOR WANT OF A SLOT: let go of what nobody holds, and its next SYN finds the room.
    if t.wants_room(ctx) { release_unheld(ctx, t); }

    // Now let every live connection make its own progress: an acknowledgement owed, a retransmission
    // due, a window probe, a FIN to answer. This is the half that makes a connection able to outlive
    // the request that opened it.
    for i in 0..tcp::MAX_CONNS {
        // Out of budget: leave the rest for the next poll, a hundred milliseconds away. A
        // retransmission or an acknowledgement is not urgent enough to hold a client's request.
        if spent(ctx) { break; }
        let n = t.poll_one(ctx, net, i, &mut out);
        if n > 0 {
            // REPORT A FRAME THE DRIVER WOULD NOT TAKE IN TIME. This is the measurement that
            // `POLL_TX_MS` should be set from, and its absence is why the first value was a guess
            // that broke a working connection. A silent drop here looks exactly like a network
            // that lost the frame, which is the one thing it must not be confused with (§26.7).
            let ts = gs::driver::wait::ticks(ctx);
            // Not waited for: the next poll begins by asking for frames, and waits for that.
            let taken = nic_push(ctx, pending, &out[..n]) || nic_req_ms(ctx, pending, &Message::from_bytes(&out[..n]), POLL_TX_MS).is_some();
            if t.spent.since != 0 {
                t.spent.sends += 1;
                t.spent.send_ticks += gs::driver::wait::ticks(ctx).wrapping_sub(ts);
            }
            if !taken {
                t.poll_tx_slow = t.poll_tx_slow.saturating_add(1);
                if t.poll_tx_slow == 1 || t.poll_tx_slow % 64 == 0 {
                    ctx.log_fmt(format_args!(
                        "net-stack: a polled frame was not taken by the driver within {} ms ({} so far) - the peer will retransmit, but POLL_TX_MS may be too tight for this board", POLL_TX_MS, t.poll_tx_slow));
                }
            }
            any = true;
        }
    }
    any
}

/// Send what connection `i`'s windows allow now, segment after segment, without asking the driver for frames
/// in between (backlog/fixed/132). `poll_one` gives one frame a call, so a poll alone sent one segment per connection
/// per poll. Bounded by the caller's budget, counted from `t0`.
fn push_out(ctx: &ServiceContext, pending: &mut Displaced, t: &mut tcp::Tcp, net: &tcp::Net, i: usize, t0: u64, budget: u64) {
    let mut out = [0u8; 1600];
    let mut pushed = 0;
    while t.conns[i].can_send() && gs::driver::wait::ticks(ctx).wrapping_sub(t0) < budget {
        let n = t.poll_one(ctx, net, i, &mut out);
        if n == 0 { break; }
        let ts = gs::driver::wait::ticks(ctx);
        // The last of a run is waited for, and so is every `PUSH_RUN`th: the driver has then taken them all.
        let more = pushed + 1 < PUSH_RUN && t.conns[i].can_send();
        let taken = if more && nic_push(ctx, pending, &out[..n]) {
            pushed += 1;
            true
        } else {
            pushed = 0;
            nic_req_ms(ctx, pending, &Message::from_bytes(&out[..n]), POLL_TX_MS).is_some()
        };
        if t.spent.since != 0 {
            t.spent.sends += 1;
            t.spent.send_ticks += gs::driver::wait::ticks(ctx).wrapping_sub(ts);
        }
        if !taken {
            t.poll_tx_slow = t.poll_tx_slow.saturating_add(1);
            if t.poll_tx_slow == 1 || t.poll_tx_slow % 64 == 0 {
                ctx.log_fmt(format_args!(
                    "net-stack: a pushed frame was not taken by the driver within {} ms ({} so far) - the peer will retransmit", POLL_TX_MS, t.poll_tx_slow));
            }
        }
    }
}

/// Feed a DRAIN BATCH (op 9) into the state machine.
///
/// A drain reply is `[count, (len_u16_le, frame) x count]` - NOT a bare frame. Treating it as one is
/// what made the first end-to-end run fail with the peer retransmitting its SYN-ACK six times while
/// this stack sat in SynSent: the segment arrived every time and was parsed as garbage every time.
/// The pcap is what made that readable, because the guest's own log could only say "nothing came".
/// The batch shape is `drain_scan`'s, and it is read the same way here rather than re-derived.
#[inline(never)]
fn feed_batch(ctx: &ServiceContext, pending: &mut Displaced, t: &mut tcp::Tcp, net: &tcp::Net, reply: Option<Message>) -> bool {
    let m = match reply { Some(m) => m, None => return false };
    let p = m.payload_bytes();
    if p.is_empty() { return false; }
    let count = p[0] as usize;
    let mut pos = 1usize;
    let mut any = false;
    for _ in 0..count {
        if pos + 2 > p.len() { break; }
        let fl = u16::from_le_bytes([p[pos], p[pos + 1]]) as usize;
        pos += 2;
        if pos + fl > p.len() { break; }
        if feed_frame(ctx, pending, t, net, &p[pos..pos + fl]) { any = true; }
        pos += fl;
    }
    any
}

/// How long to leave between automatic re-DHCP and gateway-ARP retries while the stack is unconfigured.
///
/// A minute: long enough that a silent DHCP server or gateway costs one exchange a minute rather than
/// one per request. (It used to space SNTP retries too; this service no longer fetches the clock at
/// all - the `time` service does, through op 12, `UdpAsk`.)
const RESYNC_SECS: i64 = 60;

/// How often a configured stack re-reads the link's ADDRESS (op 3) to notice that a different link is
/// carrying its frames. Seconds rather than a minute because a person who pulled a cable is waiting.
const ADDR_CHECK_SECS: i64 = 2;

/// A UDP EXCHANGE ANSWERED WHEN ITS REPLY ARRIVES (op 12), held while this service goes on serving.
///
/// **Why it exists.** Every other UDP path here waits for its reply inside the serve loop (`udp_roundtrip`,
/// one send, then receive polls of up to `LINK_SECS` each for `UDP_BUDGET_MS`), and while it waits nobody else is served - a `ping` typed during a
/// clock sync sat behind a time server. This sends the datagram, keeps the asker's reply capability, and
/// returns to the loop at once. The poll step, which reads every frame anyway, hands the matching reply
/// straight to the asker; a deadline answers "no reply" instead. Nothing waits.
///
/// **What it knows: nothing about what is inside.** It was built so that NTP could leave this service -
/// the `time` service now builds, sends and checks its own queries (docs/networking.md 16) - but it is
/// generic: an address, a port, some bytes, and the first datagram that comes back from there to the
/// port this chose.
///
/// **A late answer is safe ONLY because the client checks it.** A reply delivered after the client gave
/// up and asked again would otherwise be read as the answer to the NEW question - the hazard that killed
/// the first stash (`docs/net-tags-design.md` 7.2). So the client must be able to tell: the request
/// header's tag is echoed, and the payload should carry its own proof (NTP's originate timestamp echoes
/// the client's nonce). This service promises nothing beyond "this came from where you sent".
///
/// **Authority:** the same as opening a UDP socket - a send capability to this service - and no more.
/// The source port is chosen here, at random, so an off-path sender cannot guess where to aim a forgery.
struct UdpAsk {
    src_port: u16,
    dest_ip: [u8; 4],
    dest_port: u16,
    reply: Reply,
    /// Monotonic second after which the asker is told no reply came.
    until_secs: i64,
}

/// Outstanding asks. Small on purpose: the one client today asks once at a time, and a full table is
/// refused loudly (`ASK_BUSY`) rather than grown.
const UDP_ASK_SLOTS: usize = 4;
/// The longest an ask may wait for its reply, whatever the client asked for.
const UDP_ASK_MAX_SECS: i64 = 10;

/// Op 12's reply status, the first byte after the echoed tag.
const ASK_BAD: u8 = 0;
const ASK_OK: u8 = 1;
const ASK_TIMEOUT: u8 = 2;
const ASK_NO_ROUTE: u8 = 3;
const ASK_BUSY: u8 = 4;
const ASK_ABANDONED: u8 = 5;
const ASK_NOT_SENT: u8 = 6;

struct UdpAsks {
    slots: [Option<UdpAsk>; UDP_ASK_SLOTS],
}

impl UdpAsks {
    const fn new() -> Self { Self { slots: [None, None, None, None] } }

    fn free_slot(&self) -> Option<usize> { self.slots.iter().position(|s| s.is_none()) }

    /// A source port no open ask is using, chosen at random in 50000..59999 (sockets use 40000 + n).
    fn pick_port(&self, ctx: &ServiceContext) -> u16 {
        loop {
            let r = gs::task::hw_random(ctx).unwrap_or(gs::driver::wait::ticks(ctx) as u32);
            let p = 50_000 + (r % 10_000) as u16;
            if !self.slots.iter().flatten().any(|a| a.src_port == p) { return p; }
        }
    }

    /// If `f` is the reply to an open ask - UDP, from the address and port it went to, to the port it came
    /// from - hand its payload to the asker and close the ask. Returns whether it was one.
    fn deliver(&mut self, ctx: &ServiceContext, f: &[u8]) -> bool {
        if f.len() < 42 || f[12] != 0x08 || f[13] != 0x00 || f[23] != 17 { return false; }
        let src_ip = [f[26], f[27], f[28], f[29]];
        let src_port = u16::from_be_bytes([f[34], f[35]]);
        let dst_port = u16::from_be_bytes([f[36], f[37]]);
        let Some(i) = self.slots.iter().position(|s| matches!(s, Some(a)
            if a.src_port == dst_port && a.dest_port == src_port && a.dest_ip == src_ip)) else { return false };
        let Some(a) = self.slots[i].take() else { return false };
        let payload_len = (((f[38] as usize) << 8) | (f[39] as usize)).saturating_sub(8);
        let n = payload_len.min(f.len() - 42).min(2048);
        let mut out = [0u8; 2049];
        out[0] = ASK_OK;
        out[1..1 + n].copy_from_slice(&f[42..42 + n]);
        a.reply.send(ctx, &out[..1 + n]);
        a.reply.done(ctx);
        true
    }

    /// Tell every asker whose deadline has passed that no reply came. Run on every serve pass.
    fn expire(&mut self, ctx: &ServiceContext) {
        let now = gs::task::epoch_secs_monotonic(ctx);
        for s in self.slots.iter_mut() {
            if matches!(s, Some(a) if now >= a.until_secs) {
                if let Some(a) = s.take() {
                    a.reply.send(ctx, &[ASK_TIMEOUT]);
                    a.reply.done(ctx);
                }
            }
        }
    }

    /// The network was reconfigured: an ask in flight went out with the old addresses, so its reply
    /// cannot be matched. Each asker is told, and may ask again.
    fn abandon(&mut self, ctx: &ServiceContext) {
        let mut n = 0u32;
        for s in self.slots.iter_mut() {
            if let Some(a) = s.take() {
                a.reply.send(ctx, &[ASK_ABANDONED]);
                a.reply.done(ctx);
                n += 1;
            }
        }
        if n > 0 {
            ctx.log_fmt(format_args!("net-stack: the network was reconfigured - {} UDP ask(s) in flight abandoned, their askers told", n));
        }
    }
}

/// Turn an inbound ICMP ECHO REQUEST addressed to us into the echo REPLY. Returns its length, or 0
/// if `f` is not an echo request for this machine.
///
/// **This machine could not be pinged.** Every ICMP path here built or matched our OWN outbound
/// echoes; nothing ever answered one addressed to us, busy or idle. A host that cannot be pinged
/// cannot be checked for liveness by the most ordinary tool there is, and on a LAN that reads as "the
/// machine is down" when it is running perfectly.
///
/// The reply is the request REFLECTED: same identifier, same sequence, same payload, which is what
/// makes the sender's round-trip matching work. Only the direction fields change - the MACs and IPs
/// swap, the type becomes 0, the TTL becomes ours - and both checksums are recomputed because the
/// bytes they cover have moved.
fn build_icmp_reply(f: &[u8], our_ip: &[u8; 4], our_mac: &[u8; 6], out: &mut [u8]) -> usize {
    // IPv4, 20-byte header, ICMP, echo REQUEST (type 8), addressed to us.
    if f.len() < 42 || f[12] != 0x08 || f[13] != 0x00 || f[14] != 0x45 || f[23] != 1 || f[34] != 8 {
        return 0;
    }
    if f[30..34] != our_ip[..] { return 0; }
    // The IP header's own length, not the frame's: a short frame is padded to the 60-byte ethernet
    // minimum, and echoing the padding back would make the reply longer than the request.
    let ip_total = ((f[16] as usize) << 8) | f[17] as usize;
    let flen = (14 + ip_total).min(f.len()).min(out.len());
    if flen < 42 { return 0; }
    out[..flen].copy_from_slice(&f[..flen]);

    out[0..6].copy_from_slice(&f[6..12]);            // to whoever asked
    out[6..12].copy_from_slice(our_mac);
    out[26..30].copy_from_slice(our_ip);             // from us
    out[30..34].copy_from_slice(&f[26..30]);         // to them
    out[22] = 64;                                    // our TTL, not theirs
    out[34] = 0;                                     // echo REPLY
    out[24] = 0; out[25] = 0;
    let ip_ck = checksum(&out[14..34]);
    out[24] = (ip_ck >> 8) as u8; out[25] = ip_ck as u8;
    out[36] = 0; out[37] = 0;
    let ic_ck = checksum(&out[34..flen]);
    out[36] = (ic_ck >> 8) as u8; out[37] = ic_ck as u8;
    flen
}

/// If `f` is an inbound ARP REQUEST for `our_ip`, build the matching ARP REPLY into `out` and return
/// true. net-stack MUST answer these: once the gateway's ARP entry for us (the MAC we advertise)
/// ages out it re-ARPs before it can address our UNICAST replies - stay silent and it only ever reaches
/// us with broadcasts, so the echo/DNS reply never arrives (exactly the T630 serve-loop symptom: 20
/// frames collected, all broadcast, no reply). This fires ONLY when someone is actively asking for us,
/// so on QEMU (slirp already learned us from our own query) it emits nothing - which is why it is safe
/// where a blind gratuitous ARP before every query was not.
fn build_arp_reply(f: &[u8], our_ip: &[u8; 4], our_mac: &[u8; 6], out: &mut [u8; 42]) -> bool {
    if f.len() < 42 { return false; }
    if f[12] != 0x08 || f[13] != 0x06 { return false; }              // not ARP
    if f[20] != 0x00 || f[21] != 0x01 { return false; }              // not a REQUEST (oper 1)
    if f[38] != our_ip[0] || f[39] != our_ip[1]
        || f[40] != our_ip[2] || f[41] != our_ip[3] { return false; } // not asking for us
    for b in out.iter_mut() { *b = 0; }
    out[0..6].copy_from_slice(&f[22..28]);   // eth dst = the asker (its sender MAC)
    out[6..12].copy_from_slice(our_mac);     // eth src = us
    out[12] = 0x08; out[13] = 0x06;          // ethertype = ARP
    out[14] = 0x00; out[15] = 0x01;          // htype = Ethernet
    out[16] = 0x08; out[17] = 0x00;          // ptype = IPv4
    out[18] = 0x06; out[19] = 0x04;          // hlen 6, plen 4
    out[20] = 0x00; out[21] = 0x02;          // oper = reply
    out[22..28].copy_from_slice(our_mac);    // sender hw = us
    out[28..32].copy_from_slice(our_ip);     // sender ip = us
    out[32..38].copy_from_slice(&f[22..28]); // target hw = the asker
    out[38..42].copy_from_slice(&f[28..32]); // target ip = the asker's ip
    true
}

/// Resolve one host's MAC by ARP: broadcast a who-has, poll for the reply whose SENDER IP is the target
/// (answering any inbound ARP for us in the meantime, so the gateway can still address us). `None` if no
/// reply within the budget. Used by `net arp` (any host) and `net scan` (across the subnet). Same frame
/// path and bound as `ping`/`dns_resolve`, which is why it is reliable now that the receiver no longer
/// stalls (RTL8168 RDU recovery) and the deadline no longer glitches (deglitched RTC).
fn arp_resolve(ctx: &ServiceContext, pending: &mut Displaced, our_ip: &[u8; 4], our_mac: &[u8; 6], target: &[u8; 4],
               serve_status: Option<&[u8; 19]>) -> Option<[u8; 6]> {
    arp_resolve_tries(ctx, pending, our_ip, our_mac, target, serve_status, DANCE_TRIES)
}

/// [`arp_resolve`] with the number of requests stated. One is enough to ask "is this a neighbour?": a host
/// on the link answers within milliseconds, so a single request and its `DANCE_SECS` drain decide it,
/// where the full `DANCE_TRIES` - meant for a gateway that must be found - spend 12 to 18 s on every
/// address that is simply not local.
fn arp_resolve_tries(ctx: &ServiceContext, pending: &mut Displaced, our_ip: &[u8; 4], our_mac: &[u8; 6], target: &[u8; 4],
                     serve_status: Option<&[u8; 19]>, tries: u32) -> Option<[u8; 6]> {
    let mut arp = [0u8; 42];
    for b in arp.iter_mut().take(6) { *b = 0xff; }   // eth dst = broadcast
    arp[6..12].copy_from_slice(our_mac);
    arp[12] = 0x08; arp[13] = 0x06;                  // ARP
    arp[14] = 0x00; arp[15] = 0x01;                  // htype Ethernet
    arp[16] = 0x08; arp[17] = 0x00;                  // ptype IPv4
    arp[18] = 0x06; arp[19] = 0x04;                  // hlen 6, plen 4
    arp[20] = 0x00; arp[21] = 0x01;                  // oper = request
    arp[22..28].copy_from_slice(our_mac);
    arp[28..32].copy_from_slice(our_ip);
    arp[38..42].copy_from_slice(target);             // target ip = who we ask for
    let req = Message::from_bytes(&arp);
    let mut arp_out = [0u8; 42];
    // RETRY like DHCP: re-send the request each attempt (a busy LAN, or a burst the device split across
    // bulk-INs, can lose one reply), then DRAIN + SCAN the ring for OUR reply, answering any gateway that
    // ARPs for US along the way so it can reach us.
    // SAY WHAT ARRIVED WHEN THIS FAILS.
    //
    // "no reply for the gateway" is the same message whether nothing came back, or plenty came back and
    // none of it was an ARP reply, or an ARP reply came from a host we did not ask about. Those have
    // different causes and this call has been the blocker for several runs, so count them apart: DHCP
    // completes on this link (OFFER then ACK, a real lease) while ARP does not, and the difference
    // between a broadcast exchange working and a unicast one failing is exactly what these numbers
    // separate.
    let mut seen = 0u32;      // frames scanned
    let mut arps = 0u32;      // ethertype 0x0806, any operation
    let mut replies = 0u32;   // ARP replies, from anyone
    let mut unicast = 0u32;   // frames addressed to OUR mac (not broadcast/multicast)
    // DID THE REQUEST ACTUALLY GO OUT? This was `let _ = nic_req(...)`, and discarding the outcome of a
    // send is the silent-failure this system forbids (CLAUDE.md 26.7): the driver can refuse a transmit
    // and the only trace was a reply that never came, which reads as "the network did not answer" and is
    // not the same thing at all. Three runs were spent asking whether these frames reached the wire when
    // the call site already knew and threw the answer away.
    let mut sent = 0u32;
    let mut send_fail = 0u32;
    // ONE MATCHER, TWO FEEDS. The frames reach this function by two different routes and both must be
    // examined the same way; two copies of a protocol matcher is how one of them drifts.
    //
    // Both routes are the drain now. There used to be a second one, and it is why this function failed
    // every time it ran on this board: `nic-driver` coupled a receive to every transmit and returned the
    // frame it caught as the answer to the SEND, which this call site discarded. A gateway answers an
    // ARP request in about a millisecond - squarely inside that poll - so the coupled receive caught our
    // ARP reply essentially every time and we threw it away. DHCP was unaffected only because an offer
    // takes tens of milliseconds and lands after the poll gives up, arriving through the drain.
    //
    // Scanning that reply fixed it; removing the coupling removed the shape that caused it, so a send
    // now answers nothing and there is one place a frame can arrive. The matcher stays factored anyway -
    // it is the protocol's definition of "is this our reply", and one copy of that is the right number.
    let mut result: Option<[u8; 6]> = None;
    for _ in 0..tries {
        let mut scan = |f: &[u8], pending: &mut Displaced, result: &mut Option<[u8; 6]>| -> bool {
            seen += 1;
            if f.len() >= 6 && f[0..6] == our_mac[..] { unicast += 1; }
            if f.len() >= 22 && f[12] == 0x08 && f[13] == 0x06 {
                arps += 1;
                if f[20] == 0x00 && f[21] == 0x02 { replies += 1; }
            }
            // An ARP REPLY (oper 2) whose SENDER IP is the target we asked for (not some other host's).
            if f.len() >= 42 && f[12] == 0x08 && f[13] == 0x06 && f[20] == 0x00 && f[21] == 0x02
                && f[28] == target[0] && f[29] == target[1] && f[30] == target[2] && f[31] == target[3] {
                let mut m = [0u8; 6]; m.copy_from_slice(&f[22..28]);
                *result = Some(m);
                true
            } else {
                if build_arp_reply(f, our_ip, our_mac, &mut arp_out) {
                    // DECIDED, not overlooked: this is a courtesy reply to somebody else's ARP, sent
                // while we are draining for our own answer. If it fails, that host re-ARPs a moment
                // later and gets another chance - so the outcome carries no information we would act
                // on, and logging it from inside a scan loop would flood the console the moment
                // `nic-driver` is being restarted. Named here so it reads as a decision (§26.7).
                let _ = nic_req(ctx, pending, &Message::from_bytes(&arp_out), LINK_SECS);
                }
                false
            }
        };
        if nic_req(ctx, pending, &req, LINK_SECS).is_some() { sent += 1; } else { send_fail += 1; }
        drain_scan(ctx, pending, DANCE_SECS, serve_status, |f, pending| scan(f, pending, &mut result));
        if result.is_some() { return result; }
    }
    ctx.log_fmt(format_args!(
        "net-stack: ARP for {}.{}.{}.{} found nothing - {} sent {} SEND-FAILED, {} frames scanned, \
         {} to our MAC, {} ARP, {} ARP replies \
         (asking as {}.{}.{}.{} / {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x})",
        target[0], target[1], target[2], target[3],
        sent, send_fail, seen, unicast, arps, replies,
        our_ip[0], our_ip[1], our_ip[2], our_ip[3],
        our_mac[0], our_mac[1], our_mac[2], our_mac[3], our_mac[4], our_mac[5]));
    None
}

/// Calibrate the TSC frequency (Hz) against the RTC - the portable ground truth. The kernel's CPUID/PIT
/// calibration yields 0 on the AMD T630 (CPUID has no usable leaf; the PIT channel-2 output bit misbehaves),
/// but the RTC and the counter (`gs::driver::wait::ticks`) both work, so measure directly: align to a wall-clock second boundary, sample
/// the TSC, wait one more second, sample again - the delta is one second of TSC. Uses the DEGLITCHED epoch
/// so a CMOS misread cannot shorten the window; returns 0 (RTT then shows 0) if the result is implausible.
fn calibrate_tsc_hz(ctx: &ServiceContext) -> u64 {
    // Bound each wait (audit U11): if the RTC clock is frozen (never advances) this must NOT spin
    // forever and hang net-stack boot. A second is a few thousand yields even under load; ~50M is a
    // generous ceiling. Exceeding it means the clock is dead - return 0 (RTT then reports 0, the same
    // fallback as an out-of-range result) rather than block the whole service on a broken clock.
    const SPIN_MAX: u64 = 50_000_000;
    // Both bailouts SAY SO rather than returning a bare 0, for the same reason the range rejection
    // below does: "the wall clock never advanced" and "the counter reads implausibly" are different
    // faults with different fixes, and both used to arrive at `ping` as the identical symptom.
    let s0 = gs::task::epoch_secs_monotonic(ctx);
    let mut n = 0u64;
    while gs::task::epoch_secs_monotonic(ctx) == s0 {
        gs::task::yield_now(ctx); n += 1;
        if n > SPIN_MAX {
            ctx.log("net-stack: TSC calibration ABANDONED - the wall clock never advanced past its \
                     first reading (it is frozen or unavailable). RTT will read 0.");
            return 0;
        }
    }
    let t0 = gs::driver::wait::ticks(ctx);
    let s1 = gs::task::epoch_secs_monotonic(ctx);
    n = 0;
    while gs::task::epoch_secs_monotonic(ctx) == s1 {
        gs::task::yield_now(ctx); n += 1;
        if n > SPIN_MAX {
            ctx.log("net-stack: TSC calibration ABANDONED - the wall clock advanced once and then \
                     stopped. RTT will read 0.");
            return 0;
        }
    }
    let hz = gs::driver::wait::ticks(ctx).wrapping_sub(t0);
    // The floor is PER-ARCH, not one range widened to cover both. The ARM generic timer advances ~1 MHz
    // (the old 100 MHz floor rejected it, returning 0 -> the ping poll window `tsc_hz/3` collapsed to ~0
    // cycles and ping only caught a reply inside the initial drain - the ~50% "random" loss, RTT 0). But
    // simply lowering the floor everywhere would strip x86 of its protection: `deglitch_epoch` accepts a
    // forward jump of up to a day, so a CMOS misread that cuts the measurement window short yields a few
    // MHz on a GHz TSC - which the old floor rejected and a 0.5 MHz floor would accept, poisoning every
    // RTT and deadline for the life of the process. Each arch keeps the floor that fits its clock.
    // AArch64 belongs with arm, not with x86. The Pi 4's generic timer runs at ~54 MHz, which is BELOW
    // the 100 MHz x86 floor - so calibration returned 0 on every boot, and the paragraph above then
    // describes exactly what was observed on the board: RTT reported as 0 (rendered `time<1us`, which
    // is impossible for a round trip to 8.8.8.8) AND the poll window `tsc_hz/3` collapsing to ~0 cycles,
    // so a reply was only caught if it landed inside the initial drain. That is the 33% "packet loss" -
    // one broken constant presenting as two unrelated faults, a measurement bug and a throughput bug.
    //
    // The per-arch floor is right and stays; aarch64 was simply never added to it when the port arrived.
    // 500 kHz clears a 54 MHz timer comfortably while still rejecting a clock that is merely creeping.
    //
    // AND NEITHER WAS RISCV64, which the paragraph above then describes for a third time. Its
    // `read_cycle_counter` returns `time`, the constant-rate wall clock, which the device tree puts
    // at 4 MHz on the VisionFive and 10 MHz under QEMU - both far under the 100 MHz floor, so
    // calibration returned 0 on every boot. The operator reported it as "ping feels slow compared
    // with the other architectures", which is the second symptom exactly: the window is `tsc_hz/3`,
    // so at zero a reply is only caught if it happens to land inside the initial drain.
    //
    // Three arches have now hit one constant, which says the shape is wrong rather than the values:
    // a floor exists to reject a clock that is CREEPING, and 100 MHz is not a statement about that -
    // it is x86's own tick rate leaking into a portability check. 500 kHz is the honest floor for
    // every arch whose counter is a wall clock rather than a CPU cycle count, and x86 keeps the
    // higher one only because `deglitch_epoch` lets a CMOS misread yield a few MHz on a GHz TSC.
    //
    // SO THE DEFAULT IS NOW THE SAFE ONE AND X86 OPTS IN, rather than a list of three arches that a
    // fourth had to be added to. The paragraphs above are the record of that list being wrong three
    // times in a row, each time SILENTLY and each time surfacing as something else entirely: RTT
    // reported as 0 on the Pi 4, "33% packet loss" that was one constant presenting as two faults,
    // "ping feels slow" on the VisionFive. Written this way round, a fifth port that nobody has
    // thought about gets the floor that fits a wall-clock counter - which is what every non-x86
    // counter here has turned out to be - instead of inheriting x86's tick rate as a portability
    // check and failing in a way that does not name itself.
    //
    // x86 keeps the high floor by ASKING for it, with the reason attached, which is the only part of
    // this that was ever a real claim about a machine.
    let floor: u64 = if cfg!(target_arch = "x86_64") { 100_000_000 } else { 500_000 };
    if (floor..=10_000_000_000).contains(&hz) { return hz; }
    // AND IT SAYS SO. This returned 0 silently, and 0 means "RTT unavailable" three layers away - so
    // every one of the three failures above was diagnosed from its symptom (a wrong number in `ping`)
    // rather than from its cause, which was sitting right here as a measured value and a bound. A
    // rejected measurement is a failure, and invariant 12 says a failure is loud.
    ctx.log_fmt(format_args!(
        "net-stack: TSC calibration REJECTED - measured {} Hz, outside {}..=10000000000. RTT will \
         read 0 until this is resolved. A counter far BELOW the floor usually means this port's \
         read_tsc() is a fixed-rate wall clock rather than a CPU cycle count, and the floor above \
         needs to know that; far ABOVE means the wall-clock window was short (a misread epoch).",
        hz, floor));
    0
}

/// Send one ICMP echo of `payload_len` data bytes to `dest_ip` and wait for the reply. Returns
/// `Some((rtt_us, reply_ttl))` on an echo reply, `None` on timeout. The round trip is timed with the TSC
/// and converted to microseconds via `tsc_hz` (RTC-calibrated; 0 -> reported as 0).
/// Sends ONCE, then drains BATCHES of frames ([9]) and scans each until the reply window closes - so a
/// reply behind broadcasts on a busy LAN is caught without N slow re-queries (which pushed net-stack past
/// the shell's deadline).
fn ping(ctx: &ServiceContext, pending: &mut Displaced, gw_mac: &[u8; 6], our_ip: &[u8; 4], our_mac: &[u8; 6], dest_ip: &[u8; 4],
        payload_len: usize, seq: u16, tsc_hz: u64, frames: &mut u16, timeouts: &mut u16) -> Option<(u16, u8)> {
    let plen = payload_len.min(PING_MAX_PAYLOAD);
    let flen = 42 + plen;
    let mut frame = [0u8; 42 + PING_MAX_PAYLOAD];
    frame[0..6].copy_from_slice(gw_mac);
    frame[6..12].copy_from_slice(our_mac);
    frame[12] = 0x08; frame[13] = 0x00;              // IPv4
    frame[14] = 0x45;
    let total_len = (20 + 8 + plen) as u16;
    frame[16] = (total_len >> 8) as u8; frame[17] = total_len as u8;
    frame[18] = 0x00; frame[19] = 0x01;
    frame[22] = 64;                                  // TTL (ours, outbound)
    frame[23] = 1;                                   // ICMP
    frame[26..30].copy_from_slice(our_ip);
    frame[30..34].copy_from_slice(dest_ip);
    let ip_ck = checksum(&frame[14..34]);
    frame[24] = (ip_ck >> 8) as u8; frame[25] = ip_ck as u8;
    frame[34] = 8;                                   // echo request
    frame[38] = 0x00; frame[39] = 0x01;              // id
    frame[40] = (seq >> 8) as u8; frame[41] = seq as u8;  // seq: UNIQUE per ping so a stale echo reply
                                                          // from a prior ping cannot match (RTT accuracy)
    // Data pattern (Windows sends the lowercase alphabet cycling); the reply echoes it back.
    for i in 0..plen { frame[42 + i] = b'a' + (i % 23) as u8; }
    let icmp_ck = checksum(&frame[34..42 + plen]);
    frame[36] = (icmp_ck >> 8) as u8; frame[37] = icmp_ck as u8;

    let t1 = gs::driver::wait::ticks(ctx);
    let req = Message::from_bytes(&frame[..flen]);
    let mut arp_out = [0u8; 42];

    // Is `f` OUR echo reply? IPv4 / ICMP echo-reply (type 0) from dest_ip, echoing THIS ping's seq - so a
    // gateway ping and an internet ping cannot be confused, and a stale reply from a prior ping cannot
    // match. (`build_arp_reply` handles the other interesting frame: a gateway ARPing for us.)
    let is_echo = |f: &[u8]| -> bool {
        f.len() >= 42 && f[12] == 0x08 && f[13] == 0x00 && f[14] == 0x45
            && f[23] == 1 && f[34] == 0
            && f[26] == dest_ip[0] && f[27] == dest_ip[1] && f[28] == dest_ip[2] && f[29] == dest_ip[3]
            && {
                // Match the CURRENT seq OR a very recent one. At 1 ping/s with a small delivery lag,
                // a reply is delivered a ping or two behind the one that requested it, so there are
                // always a few OUTSTANDING requests - a reply should match any of them (this is how
                // ping tracks outstanding echoes), not only the newest. Exact-seq matching reported
                // loss on a link that works. A stale reply from long ago still cannot match (window is
                // small and backward-only), so a genuine dead link still shows loss.
                let s = ((f[40] as u16) << 8) | (f[41] as u16);
                seq.wrapping_sub(s) <= SEQ_MATCH_WINDOW
            }
    };
    // us = cycles * 1e6 / tsc_hz (RTC-calibrated; the kernel's CPUID/PIT calib yields 0 on the AMD T630).
    // Finer than ms so a sub-ms LAN RTT is distinguishable from a WAN one; capped at 65 ms (u16).
    let rtt_us = || -> u16 {
        let dt = gs::driver::wait::ticks(ctx).wrapping_sub(t1);
        if tsc_hz > 0 { (dt.saturating_mul(1_000_000) / tsc_hz).min(65535) as u16 } else { 0 }
    };

    // 1. Send the echo. The reply to a SEND carries nothing now - `nic-driver` no longer couples a
    //    receive to a transmit, because that made every transmit a place a frame could be destroyed by
    //    a caller who did not want an answer. Frames arrive in step 2, which is the part whose job it is.
    if nic_req(ctx, pending, &req, LINK_SECS).is_none() { *timeouts += 1; }

    // 2. Poll for OUR reply until it arrives or a ~330 ms window closes, draining a BATCH of frames
    //    ([9]) each round and scanning it. The reply for a WAN host arrives tens of ms AFTER the echo -
    //    AFTER a single drain - so the old ONE-drain code raced the reply and lost, then discarded the
    //    late reply on the next seq (frames were being RETRIEVED, the ping still timed out). The window
    //    is bounded by the counter (tsc_hz-calibrated), a real sub-second wait, so a fast reply returns at
    //    once and a lost one gives up quickly - not the 1 s-granular epoch clock. Batch = [count:u8]
    //    then [len:u16 LE, bytes] per frame; nic-driver stays pure mechanism, the ICMP match lives here.
    // ~900 ms, NOT ~330 ms. The window must cover the worst case of the DELIVERY path, not of the
    // network: a reply that has arrived at the device still has to cross `dwc2` (which time-shares one
    // USB host channel with the keyboard and mass storage) and `nic-driver` before this loop can see it.
    // Measured RTTs here are 14-20 ms, so a 330 ms window looks generous - and the intermittent
    // "Request timed out" on a permanently plugged cable was this window closing on replies that were
    // still in the pipe. The code already knew: `SEQ_MATCH_WINDOW` exists precisely because "a reply is
    // delivered a ping or two behind the one that requested it", which is only true if the window can
    // expire before delivery. That was a compensation for the symptom; this is the cause.
    //
    // Still comfortably inside the shell's ~1 s ping cadence, so a genuinely dead host is still declared
    // dead within the same second and the pace does not change.
    // One drain's share of the window. ~15 fit in 900 ms, so the loop actually LOOPS instead of
    // spending its entire budget inside a single call - which is what `0 drains` meant.
    const DRAIN_SLICE_MS: u64 = 60;
    /// How long to wait for the driver to acknowledge an ARP reply sent from inside the window. The
    /// acknowledgement carries nothing, so this only has to be long enough not to be a busy-wait.
    const ARP_ACK_MS: u64 = 20;
    let deadline_cycles = if tsc_hz > 0 { (tsc_hz * 9) / 10 } else { 0 };   // ~900 ms
    // WITH NO CALIBRATED COUNTER, FALL BACK TO THE COARSE CLOCK - do not give up after one drain.
    //
    // `deadline_cycles == 0` meant "close immediately", so on a board whose counter is not yet
    // calibrated the FIRST ping of every boot got a one-drain window and declared the host dead. The
    // Pi 4 shows exactly that: `tsc_hz 0`, `budget 0 us`, closed after 0 us. A coarse bound is worse
    // than a fine one and far better than none.
    let coarse_t0 = gs::task::epoch_secs_monotonic(ctx);
    let mut drains: u32 = 0;
    // WHO IS ASKING FOR US, AND WHAT ACTUALLY ARRIVES ADDRESSED TO US.
    //
    // Every failing exchange on this board is UNICAST - the echo reply, the DNS reply, the DHCP ACK -
    // and the one that never fails is the broadcast one, DISCOVER to OFFER. `arp_resolve` already
    // separates those two cases for its own failures and says why; this is the same question asked
    // where it can be seen, because a gateway can only address a unicast frame to a host whose ARP it
    // holds, and this stack answers an ARP for itself ONLY while it happens to be draining for some
    // other reason. Between operations - about 990 ms of every second after a ping SUCCEEDS - nobody
    // here answers at all.
    //
    // So: `arp-for-us` is how often we were asked while listening, and `to-our-mac` is how much of
    // what arrives is addressed to us rather than broadcast. Roughly one ARP per failing window would
    // say the gateway keeps losing us and the missing background responder is the cause; none at all
    // says it is a bystander and the unicast frames are being lost somewhere else entirely.
    let mut arp_for_us = 0u16;
    let mut to_our_mac = 0u16;
    // MEASURE THE DRAIN ITSELF, because a 60 ms bound on it did not change a 1.0 s window and I have
    // already been wrong once about why. Reports the FIRST drain only (one line per window, silent on
    // a healthy one) and prints what the SDK thought its budget was in cycles beside what the call
    // actually cost - if those disagree, the bound is not the number this code believes it is.
    let mut drain_reported = false;
    loop {
        let d_t0 = gs::driver::wait::ticks(ctx);
        let d_msg = nic_drain_ms(ctx, pending, DRAIN_SLICE_MS);
        if let Some(b) = d_msg {
            let p = b.payload_bytes();
            let n = if p.is_empty() { 0 } else { p[0] as usize };
            let mut pos = 1usize;
            for _ in 0..n {
                if pos + 2 > p.len() { break; }
                let fl = u16::from_le_bytes([p[pos], p[pos + 1]]) as usize;
                pos += 2;
                if pos + fl > p.len() { break; }
                let f = &p[pos..pos + fl];
                pos += fl;
                *frames += 1;
                if f.len() >= 6 && f[..6] == our_mac[..] { to_our_mac += 1; }
                if is_echo(f) { return Some((rtt_us(), f[22])); }
                if build_arp_reply(f, our_ip, our_mac, &mut arp_out) {
                    // DECIDED, not overlooked: this is a courtesy reply to somebody else's ARP, sent
                // while we are draining for our own answer. If it fails, that host re-ARPs a moment
                // later and gets another chance - so the outcome carries no information we would act
                // on, and logging it from inside a scan loop would flood the console the moment
                // `nic-driver` is being restarted. Named here so it reads as a decision (§26.7).
                // BOUNDED, because this sits INSIDE the reply window and was spending all of it.
                //
                // A ping window is ~900 ms; this send waited up to LINK_SECS = 1 s for an
                // acknowledgement, on the whole-second clock, so a single ARP could outlast the entire
                // window. The Pi 4 showed exactly that: every failing window reported `1 frames seen`
                // and `0 drains` and ran 1.018 s - one frame arrived, it was the gateway ARPing for
                // us, and answering it consumed the window the echo reply needed.
                //
                // The wait is what is bounded, NOT the send: the frame is handed to the driver either
                // way, and the comment on step 1 already records that a SEND's reply "carries nothing
                // now". So this was a full second spent waiting for an acknowledgement with no content,
                // in the one place that could least afford it.
                arp_for_us += 1;
                let _ = nic_req_ms(ctx, pending, &Message::from_bytes(&arp_out), ARP_ACK_MS);
                }
            }
        }
        // Give up once the reply window closes (or immediately if the clock is uncalibrated - one drain).
        // MEASURE THE WHOLE PASS, not one call inside it. The first instrument timed only the drain
        // and stayed silent - which was the answer (the drain is fast) but not the location. A pass is
        // drain + scan + any ARP reply, and reporting the pass covers whichever of them is slow next
        // time. First pass only, and only when it overran, so a healthy window prints nothing.
        if !drain_reported {
            drain_reported = true;
            let pass = gs::driver::wait::ticks(ctx).wrapping_sub(d_t0);
            if tsc_hz > 0 && deadline_cycles > 0 && pass > deadline_cycles / 2 {
                ctx.log_fmt(format_args!(
                    "net-stack: ping pass #1 took {} us of a {} us window - the window is being spent before the reply can arrive",
                    pass.saturating_mul(1_000_000) / tsc_hz,
                    deadline_cycles.saturating_mul(1_000_000) / tsc_hz));
            }
        }
        let window_closed = if deadline_cycles == 0 {
            gs::task::epoch_secs_monotonic(ctx).saturating_sub(coarse_t0) >= 1
        } else {
            gs::driver::wait::ticks(ctx).wrapping_sub(t1) >= deadline_cycles
        };
        if window_closed {
            // SAY HOW THE WINDOW WAS SPENT. A timeout here is indistinguishable, from the outside, from
            // a network that dropped the packet - and the arithmetic says it is not that: consecutive
            // timeouts arrive 1.007 s apart when a 900 ms window plus the shell's 1 s pace should give
            // ~1.9 s, so the window is not lasting 900 ms. Guessing why has been wrong three times; this
            // prints the three numbers that settle it - how long we actually waited, how many times we
            // asked, and how many frames we saw while asking.
            let spent = gs::driver::wait::ticks(ctx).wrapping_sub(t1);
            let us = if tsc_hz > 0 { spent.saturating_mul(1_000_000) / tsc_hz } else { 0 };
            ctx.log_fmt(format_args!(
                "net-stack: ping window closed after {} us ({} drains, {} frames seen, {} to-our-mac, {} arp-for-us, {} nic timeouts) [budget {} us, deadline {} cycles, tsc_hz {}]",
                us, drains, *frames, to_our_mac, arp_for_us, *timeouts,
                if tsc_hz > 0 { deadline_cycles.saturating_mul(1_000_000) / tsc_hz } else { 0 },
                deadline_cycles, tsc_hz));
            return None;
        }
        drains += 1;
        // PACE THE POLL - the same fix `drain_scan` already carries, which this loop never got.
        //
        // Without it this is `loop { nic_req(..) }` for up to 900 ms: thousands of requests a second at
        // `nic-driver` and, behind it, at the USB driver - the two services that have to FETCH the reply
        // we are waiting for. Asking ten thousand times a second does not make the answer arrive sooner;
        // it makes it arrive later, because the machinery that would produce it is busy answering us.
        //
        // The hardware said so plainly: successful replies come back in 13-30 ms, but a failing ping
        // times out at 900 ms and its reply then lands ~110 ms later - about a second of delivery for a
        // 15 ms round trip. Delivery was being starved by the polling that was waiting for it.
        //
        // `sleep` parks the task, so the core is free for the driver mid-fetch. 10 ms is one quantum:
        // fast enough that a reply is picked up promptly, slow enough to leave the driver alone.
        gs::task::sleep_ms(ctx, RX_POLL_PACE_MS);
    }
}

/// What one run of the boot dance (DHCP -> ARP -> ICMP) learns: our IP, the gateway's MAC, whether ARP
/// resolved it, the DNS server, and the frozen 19-byte status record served to clients. Produced by
/// [`run_dance`] at boot AND re-produced on `net renew` (op 8), so a link that comes up AFTER boot is
/// recovered without a reboot - nothing is special; the LINK recovers like any restartable thing.
struct NetState {
    our_ip: [u8; 4],
    our_mac: [u8; 6],   // learned from the NIC (audit U9); [0;6] while unconfigured
    gw_mac: [u8; 6],
    gw_known: bool,
    /// Did DHCP actually grant this address, or is it the fallback guess?
    ///
    /// The distinction is the difference between recovering and not. `FALLBACK_IP` is a QEMU-slirp
    /// address that means nothing on a real network: with it we can ARP the gateway and set `gw_known`,
    /// look configured, and route nothing. The retry below is gated on being unconfigured, so a stack
    /// that fell back once stayed there for good - which is exactly what a restart under chaos produced.
    leased: bool,
    dns_server: [u8; 4],
    status: [u8; 19],
    /// The lease's subnet mask (DHCP option 1), `[0; 4]` when none is known - no lease, or none sent.
    netmask: [u8; 4],
}

/// Is `dst` on this link, by the lease's subnet mask? `None` when no mask is known - no lease, or a server
/// that sent none - and then ARP is the test, as it always was: a host that answers is on-link by definition.
///
/// **Why a mask now, when op 21's comment once refused one.** It refused to ASSUME /24, which would be a
/// guess. This is the mask the DHCP server gave with the address (option 1), which is the network saying
/// where its edge is. Every address off it was ARPed anyway, waited out, and sent to the gateway: about 1.8 s
/// on every connect through op 23 (one ARP try) and 12 to 18 s on every op 21 transaction (backlog/93).
fn on_link_by_mask(our_ip: &[u8; 4], mask: &[u8; 4], dst: &[u8; 4]) -> Option<bool> {
    if *mask == [0; 4] {
        return None;
    }
    Some((0..4).all(|i| our_ip[i] & mask[i] == dst[i] & mask[i]))
}

/// Learn our own MAC from nic-driver's `[3]` status reply (bytes 1..7). This is the one source of truth
/// for our hardware identity (Commandment III, audit U9): the controller burned it in, nic-driver read
/// it, and every frame we build advertises it. `None` on a short/zero reply = no NIC (or driver not up
/// yet) -> the caller stays unconfigured and retries via the auto-config-on-link path.
fn learn_our_mac(ctx: &ServiceContext, pending: &mut Displaced) -> Option<[u8; 6]> {
    let r = nic_status_req(ctx, pending, &Message::from_bytes(&[3u8]), LINK_SECS)?;
    let p = r.payload_bytes();
    if p.len() < 7 { return None; }
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&p[1..7]);
    if mac == [0u8; 6] { None } else { Some(mac) }
}

/// Run the DHCP -> ARP -> ICMP dance once and freeze the 19-byte status. Called at boot, and again by the
/// `net renew` op so a cable plugged in after boot (or a link that came up late) reconfigures the stack in
/// place. Bounded (DHCP/ARP each have their own budget) and loud on each degrade, like the boot path.
fn run_dance(ctx: &ServiceContext, pending: &mut Displaced, serve_status: Option<&[u8; 19]>) -> NetState {
    // ---- Learn our MAC FIRST (audit U9 / Commandment III): every frame below advertises it as the eth
    // source. Without a NIC identity there is nothing to configure - degrade to unconfigured (same state
    // as no link); the auto-config-on-link path retries run_dance once the driver reports a MAC.
    let our_mac = match learn_our_mac(ctx, pending) {
        Some(m) => m,
        None => {
            ctx.log("net-stack: no NIC MAC yet (driver absent/not ready) - staying unconfigured");
            return NetState { our_ip: FALLBACK_IP, our_mac: [0u8; 6], gw_mac: [0u8; 6],
                              gw_known: false, leased: false, dns_server: GATEWAY_IP,
                              status: [0u8; 19] , netmask: [0; 4] };
        }
    };

    // ---- Phase 3: DHCP FIRST, so net-stack LEARNS its own IP (self-configuring). Falls back to a default
    // only if there is no NIC / no offer (nic-driver serves empty replies). The IP it returns is the one
    // ARP + ICMP use below.
    let leased_cfg = dhcp_lease(ctx, pending, &our_mac, serve_status);
    let leased = leased_cfg.is_some();
    let (our_ip, gateway, dns_server, netmask) = leased_cfg.unwrap_or((FALLBACK_IP, GATEWAY_IP, GATEWAY_IP, [0; 4]));

    // ---- Phase 2 step 1: ARP - who-has GATEWAY_IP, tell our_ip (a broadcast request).
    let mut arp = [0u8; 42];
    for b in arp.iter_mut().take(6) { *b = 0xff; }   // eth dest = broadcast
    arp[6..12].copy_from_slice(&our_mac);           // eth src
    arp[12] = 0x08; arp[13] = 0x06;                  // ethertype = ARP
    arp[14] = 0x00; arp[15] = 0x01;                  // htype = Ethernet
    arp[16] = 0x08; arp[17] = 0x00;                  // ptype = IPv4
    arp[18] = 0x06; arp[19] = 0x04;                  // hlen 6, plen 4
    arp[20] = 0x00; arp[21] = 0x01;                  // oper = request
    // RESOLVE THE GATEWAY WITH THE FUNCTION THAT WAITS FOR THE ANSWER.
    //
    // What stood here sent the ARP request and then inspected the ONE frame coupled to that transmit -
    // whatever happened to be in the receive ring at that instant, which is nothing, because the reply
    // has not come back yet. Six attempts, no waiting, and the whole loop finished in 31 ms on
    // hardware: "DHCP - ACK" at 16:54:20.200 and "ARP - no reply within the budget" at 16:54:20.231.
    // It never gave the gateway a chance to answer, so it had nothing to do with filters, MACs or the
    // network - the question was asked and the answer was not waited for.
    //
    // `arp_resolve` is the correct one and already existed: it sends the request, then DRAINS AND SCANS
    // the receive path for a reply whose sender IP is the host we asked about, answering anyone who
    // ARPs for us along the way, retrying the request each round. One implementation, used everywhere,
    // rather than two that disagree about whether waiting is part of asking.
    let (gw_mac, gw_known) = match arp_resolve(ctx, pending, &our_ip, &our_mac, &gateway, serve_status) {
        Some(m) => {
            ctx.log_fmt(format_args!(
                "net-stack: ARP - {}.{}.{}.{} is at {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                gateway[0], gateway[1], gateway[2], gateway[3],
                m[0], m[1], m[2], m[3], m[4], m[5]));
            (m, true)
        }
        None => ([0u8; 6], false),
    };
    if !gw_known {
        ctx.log("net-stack: ARP - no reply for the gateway within the budget - degrading");
    }

    // ---- Phase 2 step 2: ICMP - ping the gateway to confirm it answers. Only once ARP gave us its MAC.
    let (mut _pf, mut _pt) = (0u16, 0u16);
    let ping_ok = gw_known && ping(ctx, pending, &gw_mac, &our_ip, &our_mac, &gateway, 32, 0, 0, &mut _pf, &mut _pt).is_some();
    if ping_ok {
        ctx.log_fmt(format_args!("net-stack: ICMP - {}.{}.{}.{} echo reply (ping OK)",
            gateway[0], gateway[1], gateway[2], gateway[3]));
    } else if gw_known {
        ctx.log("net-stack: ICMP - no echo reply from the gateway");
    }

    // Freeze the result: our IP (4), the gateway IP (4), the gateway MAC (6), a flags byte (bit0 = gateway
    // resolved, bit1 = ping OK), and the DHCP-learned DNS server (4). The client formats it; we report raw
    // facts (utilities/0_conventions.md rule 7).
    let mut status = [0u8; 19];
    status[0..4].copy_from_slice(&our_ip);
    status[4..8].copy_from_slice(&gateway);
    status[8..14].copy_from_slice(&gw_mac);
    // bit 2 = DHCP granted this address (as opposed to the fallback guess). Published because it is
    // the difference between configured and merely reachable, and because `selfcheck` asserts on
    // it - a receive path that has stopped working shows up here as a stack that never got a lease.
    status[14] = (gw_known as u8) | ((ping_ok as u8) << 1) | ((leased as u8) << 2);
    status[15..19].copy_from_slice(&dns_server);
    // CONFIGURING THE NETWORK DOES NOT FETCH THE CLOCK. This dance used to end in an SNTP exchange, a
    // multi-second wait for a time server inside the loop every client is queued behind. The clock is
    // `time`'s to pursue, and it does so itself through op 12 (`UdpAsk`), which never waits in this loop.
    NetState { our_ip, our_mac, gw_mac, gw_known, leased, dns_server, status, netmask }
}

/// Announce a cable coming or going on the CONSOLE, the way the USB drivers announce a keyboard or a
/// stick. Same idea, same place on screen, so "something was plugged in" reads the same whatever it was.
///
/// Uses `gs::io::print` (ConsoleWrite) only, NOT `console_push`. That distinction is the whole security
/// story here: ConsoleWrite is gated on LOG_WRITE, which this service already holds, while `console_push`
/// injects into the shell's INPUT ring and puts its holder inside the shell's trust perimeter (§6.4,
/// SEC-2 - keystrokes are commands). A network service has no business holding that, so the newline
/// goes inside the written string instead of being pushed. No new authority for a cosmetic feature.
fn link_notify(ctx: &ServiceContext, msg: &str) {
    gs::io::print(ctx, "
 NET: ");
    gs::io::print(ctx, msg);
    // Just the fact, and NOTHING about what to do next.
    //
    // This printed "(press Enter to return to the prompt)" for one build. It is wrong whenever the
    // shell is not sitting at a prompt - during a continuous `ping`, for instance, which is exactly
    // when somebody is most likely to be pulling a cable. net-stack cannot know: it has no idea
    // whether the shell is idle, running a command, or muted behind a full-screen app.
    //
    // That is the SAME mistake as the redraw it replaced, in cheaper clothing. Both assume knowledge
    // of another service's state that this one does not have. The only honest thing to print is what
    // we actually know - the cable moved - so that is all we print.
    gs::io::print(ctx, "
");
}

/// A frame request bounded in MILLISECONDS, for work this service does unasked.
///
/// `nic_req` waits `LINK_SECS` (one second) and retries, so a single call can hold this service for
/// seconds when the driver is slow. That is the right budget for a CLIENT'S request - the client is
/// waiting and wants the answer - and the wrong one for the poll step, which is speculative: if the
/// driver is busy right now, the poll can simply not happen and try again in a hundred milliseconds.
///
/// **A poll that blocks longer than a client's patience is worse than a poll that is skipped.** On a
/// Pi 2 the shell asked net-stack to send ten bytes, net-stack was inside a poll, and the client's
/// five-second budget expired before it was answered: `net listen: the echo was not accepted`, on a
/// connection that was working perfectly. Bounded in work is not bounded in time (§26.6).
fn nic_req_ms(ctx: &ServiceContext, pending: &mut Displaced, msg: &Message, ms: u64) -> Option<Message> {
    if pending.nic_absent(ctx) {
        return None;
    }
    #[cfg(feature = "bad-network")]
    let spoiled = badnet::sent(ctx, msg);
    #[cfg(feature = "bad-network")]
    let msg = spoiled.as_ref().unwrap_or(msg);
    let r = ctx.request_with_reply_ms_sifted("nic-driver", msg, ms, |m| {
        let badge = gs::resource::last_badge(ctx);
        match gs::ipc::take_sent_cap(ctx) {
            Some(cap) => { pending.note(ctx, m, badge, cap); false }
            None => true,
        }
    });
    reacquire_after(ctx, pending, r)
}

/// A fast path's answer, with the driver reacquired by name when there was none - for the NEXT call, never a
/// retry of this one (a poll that is skipped is better than one that blocks, above). `nic_req` reacquires on a
/// failure and these two did not, so a `nic-driver` that restarted - or was stood down while an installed driver
/// package held the NIC and started again when it gave it back - left both polls sending on its dead capability
/// for good: hundreds of refused sends, and no link afterwards (`osdev test driver-packages`, 2026-10-23). A name that
/// does not resolve marks the driver not running (`Displaced::nic_lost`), so the next call sends nothing.
fn reacquire_after(ctx: &ServiceContext, pending: &mut Displaced, r: Option<Message>) -> Option<Message> {
    if r.is_none() && !gs::cap::reacquire(ctx, "nic-driver") {
        pending.nic_lost(ctx);
    }
    r
}

/// Say where this service's time went while the connection just released was read (`tcp::Spent`), and start
/// the count again. Said only for a connection that was read, so a connect that carried nothing is quiet.
/// What is left of the time beside the parts is this loop waiting for a client to ask.
fn report_spent(ctx: &ServiceContext, sp: &mut tcp::Spent) {
    if sp.reads > 0 {
        let per_ms = ticks_ms(ctx, 1).max(1);
        let ms = |t: u64| t / per_ms;
        let us = |t: u64, n: u32| if n == 0 { 0 } else { t * 1000 / per_ms / n as u64 };
        let wall = gs::driver::wait::ticks(ctx).wrapping_sub(sp.since);
        let other = wall.saturating_sub(sp.read_ticks).saturating_sub(sp.poll_ticks);
        // Three lines, each inside `log_fmt`'s 256 bytes: one line was cut short.
        ctx.log_fmt(format_args!(
            "net-stack: where the connection's {} ms went (1/3) - {} reads, {} KiB, {} ms answering them, {} us each with the polls they ran left out ({} polls inside reads, {} reads from the stash)",
            ms(wall), sp.reads, sp.read_bytes / 1024, ms(sp.read_ticks), us(sp.read_ticks, sp.reads),
            sp.read_polls, sp.stashed));
        ctx.log_fmt(format_args!(
            "net-stack: where the connection's time went (2/3) - {} polls, {} ms in all; {} asks of the driver for frames, {} ms, {} us each, {} frames brought, {} asks found none",
            sp.polls, ms(sp.poll_ticks), sp.drains, ms(sp.drain_ticks), us(sp.drain_ticks, sp.drains), sp.frames, sp.empty));
        ctx.log_fmt(format_args!(
            "net-stack: where the connection's time went (3/3) - {} frames sent from the polls, {} ms, {} us each; {} ms not in a read or a poll (waiting to be asked)",
            sp.sends, ms(sp.send_ticks), us(sp.send_ticks, sp.sends), ms(other)));
        ctx.log_fmt(format_args!(
            "net-stack: the connection's data segments - {} next in sequence, {} ahead of a gap ({} past the window), {} already had (a retransmission)",
            sp.seg_next, sp.seg_ahead, sp.seg_past, sp.seg_old));
        ctx.log_fmt(format_args!(
            "net-stack: the connection's gaps - {} opened and filled, the data waited {} ms behind them, the longest {} ms",
            sp.gaps, sp.gap_ms, sp.gap_max_ms));
        ctx.log_fmt(format_args!(
            "net-stack: the connection's window - round trip {} ms (smoothed), {} data segments came with under two segments of window left, at most {} KiB unread",
            sp.srtt_ms, sp.win_low, sp.unread_max / 1024));
    }
    *sp = tcp::Spent::default();
}

/// `nic_drain`, bounded in MILLISECONDS so it can fit inside a sub-second window.
///
/// The ping window is ~900 ms and cycle-based; this call was bounded by `LINK_SECS = 1` on the
/// WHOLE-SECOND clock, so ONE drain could outlast the entire window. It did: the Pi 4 reported
/// `closed after 1017663 us [budget 900000 us]` with `0 drains` - that counter increments after the
/// deadline check, so zero means the loop completed exactly one pass and that pass ate the budget.
/// Ping paces at 1 s, so a window running 1.018 s misses about every third reply, which reads as a
/// flaky network and is arithmetic.
///
/// A whole-second bound cannot fit inside a 900 ms budget, so the bound and the budget it must fit
/// inside are now read from the same clock. Abandoning on timeout is NOT new - the seconds variant
/// this replaces abandoned at 1 s; this only makes the wait shorter and sub-second.
fn nic_drain_ms(ctx: &ServiceContext, pending: &mut Displaced, ms: u64) -> Option<Message> {
    // SIFTED, like every other conversation with the driver. This was the last unsifted one, and it
    // is on the ping and TCP paths - the busiest moment in this service, and so the likeliest moment
    // for a client to speak into a wait that would have swallowed it.
    if pending.nic_absent(ctx) {
        return None;
    }
    let r = ctx.request_with_reply_ms_sifted("nic-driver", &Message::from_bytes(&[9u8]), ms, |m| {
        let badge = gs::resource::last_badge(ctx);
        match gs::ipc::take_sent_cap(ctx) {
            Some(cap) => { pending.note(ctx, m, badge, cap); false }
            None => true,
        }
    });
    #[cfg(feature = "bad-network")]
    let r = r.map(|m| badnet::heard(ctx, m));
    reacquire_after(ctx, pending, r)
}

/// Ask `nic-driver` for waiting frames (op 9). The PACING of an empty answer is the caller's.
///
/// Three drain loops once asked for frames as fast as the replies came back - one IPC round trip per
/// iteration, tens of thousands inside a ~900 ms ping window. That fills the driver's 16-deep queue
/// and costs both services a large slice of the core they share with `fs` and `block-driver`.
/// Observed on hardware as `nic-driver` at 50% with a full queue, which is what a flood looks like
/// from the receiving end. The user saw it in `observe` before any test did. This helper slept on an
/// empty answer then; each drain loop now paces its own empty polls instead (see the note below).
///
/// RECORDED AS A COMPROMISE, not presented as the answer (26.7, Commandment VIII): a frame arriving
/// is truth and a millisecond is not. The honest fix is for `nic-driver` to notify on RX so this can
/// BLOCK instead of ask, which needs a protocol addition and is real work rather than a constant.
fn nic_drain(ctx: &ServiceContext, pending: &mut Displaced) -> Option<Message> {
    let r = nic_req(ctx, pending, &Message::from_bytes(&[9u8]), LINK_SECS);
    #[cfg(feature = "bad-network")]
    let r = r.map(|m| badnet::heard(ctx, m));
    let empty = match r.as_ref() {
        Some(m) => { let p = m.payload_bytes(); p.is_empty() || p[0] == 0 }
        None    => true,
    };
    // NO SLEEP HERE. The caller already paces an empty poll, so this was a SECOND delay stacked on
    // the first. Pacing belongs in one place, and on a NIC where the host must keep a bulk-IN
    // outstanding every millisecond not spent asking is a millisecond of frames its FIFO drops.
    r
}

/// Read the NIC link state from nic-driver's `[3]` status: byte 7 = link up. Every backend answers at
/// least eight bytes now; a shorter non-empty reply is still read as "up". Cheap; lets net-stack notice
/// a cable plugged in after boot and self-configure without `net renew`.
fn link_is_up(ctx: &ServiceContext, pending: &mut Displaced) -> bool {
    match nic_status_req(ctx, pending, &Message::from_bytes(&[3u8]), LINK_SECS) {
        Some(r) => { let p = r.payload_bytes(); if p.len() > 7 { p[7] != 0 } else { !p.is_empty() } }
        None    => {
            // NOT the same as "the link is down", and saying so cost real time. A timeout means the
            // NIC DRIVER did not answer; the cable may be perfectly well seated. Reporting that as
            // "unplugged" is a silent fallback wearing a diagnosis (26.7) - it sends the reader to
            // check a cable when the fault is that a service was starved of CPU, which is exactly
            // what happened here: `control` was burning 93% of the core `nic-driver` shares.
            //
            // Still returns false, because unconfigured-and-responsive is the right POSTURE when the
            // link cannot be confirmed either way. What changes is that the reason is now on the
            // record instead of a guess presented as a fact.
            ctx.log("net-stack: nic-driver did not answer the link query - treating as no link, but this is a TIMEOUT, not a reading (the cable may be fine)");
            false
        }
    }
}

/// The link's state, address and carrier from one status query: `(up, mac, radio)`, `radio` true when
/// a backend with a radio bridge (`radio::status` in nic-driver - GENET, dwmac, the RTL8168 and the
/// Pi 2's) says the radio carries the link. `None` is a timeout or an unreadable
/// answer, not a reading - the caller must not act on it.
fn link_addr(ctx: &ServiceContext, pending: &mut Displaced) -> Option<(bool, [u8; 6], bool)> {
    let r = nic_status_req(ctx, pending, &Message::from_bytes(&[3u8]), LINK_SECS)?;
    let p = r.payload_bytes();
    if p.len() < 8 || p[0] == 0 {
        return None;
    }
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&p[1..7]);
    // The third value says the RADIO carries the link. Only a backend with a radio bridge answers nine
    // bytes (`radio::status` in nic-driver), and its ninth is the carrier, 2 or 3 for a radio (`Carrier`).
    Some((p[7] != 0, mac, p.len() == 9 && p[8] >= 2))
}

/// How much the radio holds, in bytes, as it says itself (nic-driver op 10, its eighth byte: units of 32 KiB). `None` when it does not
/// say. Asked, like `link_peer`, only while the radio carries the link.
fn radio_room(ctx: &ServiceContext, pending: &mut Displaced) -> Option<usize> {
    let r = nic_status_req(ctx, pending, &Message::from_bytes(&[10u8]), LINK_SECS)?;
    let units = usize::from(r.payload_bytes().get(7).copied().filter(|&u| u > 0)?);
    Some((units * 32 * 1024).min(tcp::RCV_BIG))
}

/// The access point the radio's link goes through (nic-driver op 10), or `None` when it is not known.
/// Asked only once `link_addr` has said the radio carries the link: no other backend answers op 10, and
/// every other backend would take the one byte for a frame to send.
fn link_peer(ctx: &ServiceContext, pending: &mut Displaced) -> Option<[u8; 6]> {
    let r = nic_status_req(ctx, pending, &Message::from_bytes(&[10u8]), LINK_SECS)?;
    let p = r.payload_bytes();
    if p.len() < 7 || p[0] == 0 || p[1..7].iter().all(|&b| b == 0) {
        return None;
    }
    let mut peer = [0u8; 6];
    peer.copy_from_slice(&p[1..7]);
    Some(peer)
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    gs::trace::as_name(&ctx, "net-stack");
    ctx.log("net-stack: starting");
    // Announce the API BEFORE the configuration dance. The dance can take seconds (DHCP and ARP each
    // wait out their budget when there is no link), and logging after it meant this line landed on the
    // console AFTER the shell had already printed its prompt - leaving `gsh> net-stack: ...` on one
    // line at boot. Announcing first is also the more honest order: this reports that the service came
    // up, and the dance below reports its own result (offer/no offer) as it happens.
    ctx.log("net-stack: serving the client API (status/dns/socket/tcp)");

    // PROVE THE PARTS THE NETWORK CANNOT REACH, on every boot, on every board.
    //
    // Congestion control reacts to loss, fast retransmit to three duplicate acknowledgements and the
    // persist timer to a window the peer has closed. The QEMU backend this branch is tested against
    // drops nothing, reorders nothing and never shuts its window, so none of those paths is exercised
    // by any test that uses a network - and a guard nobody has seen fire is not evidence.
    //
    // The same shape as the kernel's `iommu: selftest PASS`, and for the same reason: the property is
    // negative and cannot be produced on demand, so it is asserted where it can be, at a cost worth
    // paying. That cost is memory and arithmetic only - no frame is transmitted, no driver is asked
    // anything - and it is paid once, before the first client can be served.
    // The self-test's large arena, handed on to the live table below rather than asked for twice.
    let mut spare = None;
    {
        let (p, f) = tcp::selftest(&ctx, &mut spare);
        if f == 0 {
            ctx.log_fmt(format_args!("net-stack: tcp selftest PASS - {} checks", p));
        } else {
            // LOUD, and it does not stop the service: a stack with a broken congestion window still
            // carries traffic, and refusing to serve would turn a degraded network into none at all
            // (Commandment V). The failing checks named themselves on the lines above.
            ctx.log_fmt(format_args!(
                "net-stack: tcp selftest FAILED - {} of {} checks did not hold; TCP is DEGRADED",
                f, p + f));
        }
    }

    serve_forever(ctx, spare)
}

/// Everything after the self-test: the TCP table, configuration and the serve loop.
///
/// A function of its own, never inlined, so its frame and the self-test's are never on the stack at once.
/// Both are large (each holds a whole TCP table of `MAX_CONNS` connections, about 10 KiB each), and when
/// they were one function the self-test ran on top of the live table's frame: with four connections that
/// was 276 KiB of a 256 KiB stack (backlog/fixed/136). Now `service_main` holds almost nothing when it calls
/// either, and the deepest path is the larger of the two rather than their sum.
#[inline(never)]
fn serve_forever(ctx: ServiceContext, spare: Option<godspeed::memory::Region>) -> ! {
    // THE TCP TABLE, owned here rather than in a static: a service holds no unowned global mutable
    // state (Commandment VI). This struct IS the memory cost of TCP in this service, and its bounds
    // are the constants at the top of `tcp.rs`.
    //
    // The clock is read ONCE, here, and its absence is reported once. `backlog/not_required/27`: a deadline built
    // from an uncalibrated clock collapses to now, so a stack that asked per-timer would silently
    // retransmit instantly and forever on a port without calibration.
    // The displaced-request counter, owned here for the same reason the TCP table is: a service holds
    // no unowned global mutable state (Commandment VI). `&mut Displaced::new()` rather than a `mut`
    // binding because every call site below wants a `&mut` and reborrowing one binding is quieter
    // than writing `&mut pending` sixteen times.
    let pending = &mut Displaced::new();
    /// When the last poll step ran. The poll is owed every `POLL_MS`, and this is what makes that a
    /// schedule rather than a hope - see the loop below.
    let mut last_poll: u64 = 0;
    /// Whether the last poll found frames: while it does, polls run back to back (`STREAM_BURST_MS`).
    let mut streaming = false;
    let mut parked: [Option<Parked>; tcp::MAX_CONNS] = [const { None }; tcp::MAX_CONNS];
    // When this service last reached the top of its wait. See `SLOW_PASS_MS`.
    let mut last_pass: u64 = 0;
    let mut slow_passes: u32 = 0;
    // OUTSIDE the loop deliberately: inside, it is a kilobyte of zeroing on every single request, to
    // hold something that is normally not there.
    let mut heldbuf = [0u8; HELD_BYTES];

    // ONE calibration, shared: TCP's clock and ping's RTT and window both read it (see `tsc_hz` below).
    let boot_tsc_hz = calibrate_tsc_hz(&ctx);
    let mut tcpst = tcp::Tcp::new(boot_tsc_hz, gs::driver::wait::ticks(&ctx));
    tcpst.warn_if_no_clock(&ctx);
    // The large receive arenas, asked for once. A slot without one still works, at the small window - said.
    let (given, snd_given) = tcpst.give_buffers(&ctx, spare);
    if snd_given == tcp::MAX_CONNS {
        ctx.log_fmt(format_args!("net-stack: tcp send arena {} KiB per connection", tcp::SND_BIG / 1024));
    } else {
        ctx.log_fmt(format_args!("net-stack: tcp - only {} of {} connections have the {} KiB send arena; the rest keep {} KiB, so an upload on them is slower",
            snd_given, tcp::MAX_CONNS, tcp::SND_BIG / 1024, tcp::SND_SMALL / 1024));
    }
    if given == tcp::MAX_CONNS {
        ctx.log_fmt(format_args!("net-stack: tcp receive window {} KiB per connection, scaled (RFC 7323)", tcp::RCV_BIG / 1024));
    } else {
        ctx.log_fmt(format_args!("net-stack: tcp - only {} of {} connections have the {} KiB receive window; the rest keep {} KiB, so a download on them is slower",
            given, tcp::MAX_CONNS, tcp::RCV_BIG / 1024, tcp::RCV_SMALL / 1024));
    }

    // Configure the stack (DHCP -> ARP -> ICMP). These are `mut` because `net renew` (op 8) re-runs the
    // dance in place - a link that comes up after boot recovers without a reboot.
    //
    // SKIPPED ENTIRELY WHEN THERE IS NO LINK. The dance is ~25 s of DHCP and ARP budgets, and it runs
    // on this thread - net-stack's serve loop is single-threaded, so for that whole time it cannot
    // answer a client. Boot with the cable out and every `ping` reported "net-stack not responding",
    // which is both useless and untrue: the service was alive, the cable was not. Hardware showed the
    // two facts side by side - `nic-driver: genet up ... link down (no cable?)` at 10:33:53, then the
    // dance grinding through its budgets from 10:34:05.
    //
    // The REQUEST path already checks the link before dancing; only this boot call did not, so the
    // guard existed and this one site went around it.
    //
    // Nothing is lost by skipping: `link up while unconfigured - auto-configuring` already re-runs the
    // dance the moment a cable appears, so a machine booted unplugged configures itself on plug-in
    // rather than needing `net renew` or a reboot. Cheap too - one status query to the NIC, seconds
    // saved on every diskless-network boot.
    // (Superseded by the paragraph after this one - the boot dance is back, and serves while it runs.)
    // SERVE FIRST, CONFIGURE FROM INSIDE THE LOOP. This used to run the whole DHCP -> ARP -> ICMP
    // dance HERE, before the serve loop existed - so on a machine whose link is up but whose DHCP
    // server never answers, net-stack was DEAF for the ~45 s its budgets take. Nothing could reach it:
    // `net` reported "net-stack unavailable", `time` logged "cannot reach net-stack", ping had no
    // stack to ping with, and the shell's own clock probe waited on a service that was not listening.
    // One blocking dependency at startup made the whole machine look broken.
    //
    // The no-link branch already had the right instinct and says so in its own message - "staying
    // unconfigured and RESPONSIVE". The link-up branch never got the same treatment. Now both start
    // the same way: unconfigured, serving, configuring on the first demand. The loop already dances
    // on demand in four places, one of which is `time` asking for the clock - and `time` asks within
    // a second of boot - so a cabled machine still self-configures immediately, with its endpoint
    // live and requests QUEUING behind the dance instead of finding nobody home.
    //
    // RESIDUAL, recorded rather than implied away (§26.7): the in-loop dance still blocks this service
    // while it runs, so a client whose deadline is shorter than the dance still times out - it just
    // gets a bounded, reported timeout instead of a service that was never listening. Making the dance
    // incremental so net-stack answers THROUGHOUT it is the real fix, and that is a rework of the
    // state machine rather than a constant.
    // SELF-CONFIGURE AT BOOT, AND ANSWER WHILE DOING IT. Both, now that the dance serves.
    //
    // The dance used to run here as one blocking sequence, so a cabled machine configured itself but
    // was DEAF for the ~45 s its budgets take when nothing answers - `net` said "net-stack
    // unavailable", `time` said "cannot reach net-stack", ping had no stack. The intermediate fix
    // was to skip the boot dance and configure on first demand, which only moved the deafness inside
    // the loop. Neither is needed: `run_dance` answers throughout (its `serve_status` argument is what makes it serve), so the boot dance is back
    // and costs no responsiveness. Clients asking during it get the truthful unconfigured status.
    let d = if link_is_up(&ctx, pending) {
        run_dance(&ctx, pending, Some(&[0u8; 19]))
    } else {
        ctx.log("net-stack: no link at boot (cable unplugged?) - staying unconfigured and RESPONSIVE; will configure when the link comes up");
        // The unconfigured state, spelled out rather than defaulted: no IP, no gateway, no DNS. The
        // MAC is still learned - it is our hardware identity and true with or without a cable
        // (Commandment III / audit U9) - so `net` can report who we are while saying we are offline.
        NetState {
            our_ip: [0; 4],
            our_mac: learn_our_mac(&ctx, pending).unwrap_or([0; 6]),
            gw_mac: [0; 6],
            gw_known: false,
            leased: false,     // no cable, so certainly no lease
            dns_server: [0; 4],
            status: NO_LINK_STATUS,
            netmask: [0; 4],
        }
    };
    let mut our_ip = d.our_ip;
    let mut our_mac = d.our_mac;                   // learned from the NIC (audit U9), re-learned on each dance
    let mut gw_mac = d.gw_mac;
    let mut gw_known = d.gw_known;
    let mut dns_server = d.dns_server;
    let mut status = d.status;
    let mut sockets = [Socket { rid: 0, port: 0 }; MAX_SOCKETS];
    let mut ping_seq: u16 = 0;                    // unique ICMP seq per ping - see ping() (RTT accuracy)
    // FROM THE STARTUP CALIBRATION, not a second one of its own. This was lazy, on the argument that
    // calibrating costs one to two seconds and only `ping` needed it - but TCP's clock (above) was
    // later given a calibration at startup anyway, so the cost was paid twice: once at boot, and
    // again by the first ping of every boot, inside the serve pass that sends the echo. Measured
    // 2026-10-04 on the Pi 4 (1185 and 1645 ms) and the VisionFive (1383 ms) as a first echo answered
    // that late with a wire round trip of 20-33 ms. A boot whose startup calibration failed still
    // retries lazily below, bounded, as before.
    let mut tsc_hz: u64 = boot_tsc_hz;
    // BOUNDED (26.6). `calibrate_tsc_hz` costs two full seconds of spinning, and the call site below
    // re-ran it on EVERY ping while it kept returning 0 - so on a port whose floor was wrong, each
    // ping paid two seconds to fail again. That is a second, larger cause of the "ping feels slow"
    // report the floor comment records, and nobody named it because the failure was silent.
    //
    // Not zero retries, though: an early ping can genuinely precede a usable wall clock (the `time`
    // service sets it from SNTP later), so a later attempt can legitimately succeed. Three attempts,
    // then stop asking and say so once.
    const TSC_CAL_TRIES: u8 = 3;
    let mut tsc_cal_tries: u8 = 0;
    // Outside the loop deliberately: a once-only latch declared inside the loop it guards resets every
    // iteration and reports every time, which is the flood it exists to prevent.
    let mut capless_logged = false;
    // UDP asks in flight (op 12), answered by the poll step when their replies arrive. See `UdpAsk`.
    let mut asks = UdpAsks::new();
    // Did DHCP grant `our_ip`, or is it the fallback guess? See `NetState::leased`.
    let mut leased = d.leased;
    let mut netmask = d.netmask;
    // When the last automatic re-DHCP ran, so an unleased stack retries without dancing per request.
    // One RESYNC_SECS in the past, so the FIRST time a retry is wanted it happens at once and only the
    // repeats are spaced. Zero meant "sixty seconds of uptime before the first attempt", which on a
    // machine that boots in fifteen is a minute of no network for no reason - and it would now delay the
    // auto-configure below too, which must answer a cable being plugged in promptly.
    let mut last_redhcp_at: i64 = -RESYNC_SECS;
    // Same, for the gateway-only ARP retry below - separate from the DHCP one so a re-dance and a
    // gateway retry cannot consume each other's budget.
    let mut last_gw_arp_at: i64 = -RESYNC_SECS;
    let mut last_addr_check_at: i64 = 0;
    // The access point the radio's link went through when last asked (`link_peer`), or `None` when the
    // radio is not the carrier or has not said. See the address check in the serve loop.
    let mut link_peer_seen: Option<[u8; 6]> = None;
    // Labelled so the wait below can hand control back here when the poll step displaces a client
    // request into the stash - `pending.take()` at the top of this loop is the only thing that
    // drains it. See the `has_work` call site.
    'serve: loop {
        // THE IDLE TICK THAT WAS HERE WAS REVERTED (audit A10-1/A5-2). (Note 2026-10-09: it came back
        // as `poll_step`, driven from the wait below, once the correlation this note asks for was in -
        // see `poll_step`'s doc. What follows is why it went.)
        //
        // The tick called `link_is_up()` every second to announce a cable, and that goes through
        // `nic_req` -> a wait loop that `try_recv`s THIS SAME serve endpoint and returns whatever
        // lands. So once a second it opened a window where a CLIENT request was read as the NIC's
        // status reply: never served, its reply cap left on the kernel's pending FIFO (so the next
        // reply went to the wrong client), and the real NIC reply then parsed as a different op.
        //
        // Two independent audits found it. It is a correctness bug bought with a cosmetic feature -
        // announcing an unplug without being asked - so the feature goes. `NET: ethernet cable
        // connected` still appears on the request path, where net-stack is answering anyway.
        //
        // The lesson for whoever restores it: net-stack serves clients and receives nic-driver replies
        // on ONE untagged endpoint. Anything that talks to the NIC outside of serving a request will
        // steal messages. Fix the correlation BEFORE adding a tick, not after - the design is written
        // up in `docs/net-tags-design.md` (three phases, each independently testable). A second
        // endpoint was considered and is NOT available: there is no CreateEndpoint syscall and the SDK
        // carries one recv_slot.
        // A REQUEST DISPLACED BY OUR OWN WORK IS SERVED FIRST, and only then the endpoint.
        //
        // The case that first proved it, measured rather than imagined: a client that spoke while this
        // service ran an exchange inline used to be lost - the shell then waited out its whole deadline
        // before retrying, and on a slow host the QEMU TCP test failed about one run in three because
        // of it. (That exchange was `time`'s SNTP query, which no longer runs here at all - the clock
        // left this service on 2026-10-01; the stash serves requests displaced by the dance and by
        // every other driver conversation.)
        //
        // The three things a request needs are the same whichever way it got here, so from `pl`
        // downwards this loop cannot tell the difference - which is what keeps this from needing a
        // second copy of every op.
        // UDP ASKS PAST THEIR DEADLINE are answered "no reply" here, on every pass, so an asker is told
        // even when the poll step is not running (no calibrated counter, or no configuration).
        asks.expire(&ctx);
        // Unconfigured, the wait below has no end, so nothing is left waiting for it.
        streaming |= settle_sends(&ctx, &mut tcpst, &mut parked, !gw_known);
        let req;
        // Which door the request came in by. A request served from the stash was displaced by a
        // driver conversation and is arriving LATE; one from the queue arrived directly. When a
        // client says it got no answer, that difference is the first thing worth knowing.
        let mut from_stash = true;
        // How long this request waited in the stash before being served: spent from its client's patience.
        let mut held_ms = 0u64;
        let (pl_raw, badge, reply_cap) = match pending.take(&ctx, &mut heldbuf) {
            Some((len, badge, reply, age)) => { held_ms = age; (&heldbuf[..len], badge, reply) }
            None => {
                // WAIT FOR A CLIENT, BUT NOT FOREVER - answer for ourselves in the gaps.
                //
                // Two guards, and both of them refuse to poll rather than poll wrongly:
                //
                // UNCONFIGURED. With no address of our own there is nothing on the wire that is ours
                // to answer, so blocking is both correct and free.
                //
                // NO CALIBRATED CLOCK. `ticks_ms` floors to ONE QUANTUM when the counter is
                // uncalibrated (`backlog/not_required/27`), so a bounded wait silently becomes a spin and this
                // loop would ask the driver for frames as fast as it can be scheduled - saturating
                // `nic-driver` and, behind it, the USB stack. That is the silent-clock trap the
                // backlog item is about, and the honest response to a missing clock is to not use it.
                req = loop {
                    // ---- IS THIS SERVICE ACTUALLY LOOPING? ----
                    //
                    // A request that sits in the endpoint queue for seconds has exactly two
                    // explanations, and they are different bugs with different fixes: this loop is
                    // STARVED (blocked inside a driver conversation or a long op, so it never asks
                    // for the message), or this loop is RUNNING and the message was not delivered to
                    // it. Nothing in the log could tell them apart - the service is silent when
                    // healthy, and silence is also what a stall looks like.
                    //
                    // So: measure the gap between consecutive arrivals HERE. It covers both halves,
                    // because `last_pass` is not updated while a request is being served either - a
                    // slow dispatch shows up as the next pass being late.
                    //
                    // Measured on a Dell Wyse, where the SAME command took 0.49 s, 4.8 s and 20 s to
                    // reach dispatch on one boot (backlog/fixed/29). Reported rather than counted silently,
                    // and only when it is genuinely slow, so a healthy service still prints nothing.
                    let now_pass = gs::driver::wait::ticks(&ctx);
                    if last_pass != 0 {
                        let gap = now_pass.wrapping_sub(last_pass);
                        if gap >= ticks_ms(&ctx, SLOW_PASS_MS) {
                            slow_passes = slow_passes.saturating_add(1);
                            // BOUNDED BY RATE. Unbounded, this is one line per pass on any board
                            // where `ticks_ms` under-reports - an uncalibrated counter floors
                            // to a quantum (`backlog/not_required/27`), which would make every pass look slow and
                            // bury the console in its own report. The same shape as the drop reports,
                            // and for the same reason: never a latch (which hides the twentieth
                            // occurrence), never unbounded (which hides everything else).
                            if slow_passes <= 8 || slow_passes % 8 == 0 {
                            ctx.log_fmt(format_args!(
                                "net-stack: a serve pass took {} ms (over {}) - not asking for client requests during it (slow pass #{})",
                                gap / ticks_ms(&ctx, 1), SLOW_PASS_MS, slow_passes));
                            }
                        }
                    }
                    last_pass = now_pass;
                    if !gw_known || !tcpst.have_clock() {
                        // IDLE IS NOT A SLOW PASS. Unconfigured, this blocks until a client speaks, and
                        // with no cable that is `time` every 20 s. The gap above was measured from BEFORE
                        // this wait, so every such idle stretch was logged as "a serve pass took 20535
                        // ms ... not asking for client requests during it" - while it was blocked doing
                        // exactly that (VisionFive, 2026-10-04). The clock restarts when the wait ends,
                        // so the gap is the serving, which is what the line claims to measure.
                        let m = gs::ipc::recv(&ctx);
                        last_pass = gs::driver::wait::ticks(&ctx);
                        break m;
                    }
                    // ---- THE POLL IS A PERIODIC OBLIGATION, NOT AN IDLE-TIME FILLER ----
                    //
                    // Checked BEFORE the wait, and on every pass, so it happens at least every
                    // `POLL_MS` no matter how busy this service is.
                    //
                    // **It used to run only when the timed receive EXPIRED, and hardware found what
                    // that costs.** `net listen` polls accept about ten times a second, which is roughly
                    // the poll interval - so the timeout almost never fired, the poll almost never
                    // ran, and the machine stopped answering ARP while it was waiting to be
                    // connected to. The accept polling starved the very poll step that makes accept
                    // possible: a laptop could not even resolve the board's address to send it a
                    // SYN. `ping` to it went from twenty replies out of twenty to `Destination host
                    // unreachable`, with nothing in the log to say why.
                    //
                    // QEMU hid it. There the guest never answers ARP for the host at all - SLIRP
                    // does that - and the timing is fast enough that a poll always slipped through,
                    // so `tcp_serve_test` passed while the same code was starving on a Pi 2.
                    //
                    // Any work owed on a schedule has to be driven by the schedule. Gating it on the
                    // service being idle means the busier it gets, the less it keeps its promises -
                    // which is exactly backwards.
                    // THREE PACES (backlog/fixed/132). Frames arriving, or data the windows let go: no wait. Data
                    // on the wire awaiting its acknowledgement: every tick, so the acknowledgement is read
                    // when it comes - left to POLL_MS, an upload on the T630 moved 2 KiB every 220 ms whatever
                    // the link (9 KiB/s), while QEMU, whose every poll found frames, never waited at all.
                    // Otherwise POLL_MS, so an idle machine costs what it did.
                    let in_flight = tcpst.in_flight();
                    let pace = if in_flight { 1 }
                        else if tcpst.heard != 0 && gs::driver::wait::ticks(&ctx).wrapping_sub(tcpst.heard) < ticks_ms(&ctx, HEARD_MS) { HEARD_POLL_MS }
                        else { POLL_MS };
                    let looking = in_flight && pending.cable && tcpst.heard != 0
                        && gs::driver::wait::ticks(&ctx).wrapping_sub(tcpst.heard) < ticks_ms(&ctx, ACK_LOOK_MS);
                    let interval = if streaming || looking { 0 } else { ticks_ms(&ctx, pace) };
                    if gs::driver::wait::ticks(&ctx).wrapping_sub(last_poll) >= interval {
                        last_poll = gs::driver::wait::ticks(&ctx);
                        let st = NetState { our_ip, our_mac, gw_mac, gw_known, leased,
                                            dns_server, status, netmask };
                        // The gateway is the FALLBACK address for anything this poll originates;
                        // every established connection carries its own peer MAC on the `Conn`,
                        // so `poll_one` addresses its frames correctly whatever is passed here.
                        let net = tcp::Net { our_mac, peer_mac: gw_mac, our_ip };
                        streaming = (poll_step(&ctx, pending, &st, &mut tcpst, &net, &mut asks)
                            && tcpst.conns.iter().any(|c| c.state == tcp::State::Established))
                            || tcpst.can_send_any();
                        // WHILE FRAMES ARE ARRIVING, KEEP TAKING THEM, for up to STREAM_BURST_MS: one poll is one
                        // batch, two full frames at most, and a wait between batches is a scheduler tick on a
                        // board however short it is asked to be. Paced by the tick, the VisionFive took 465
                        // batches a second - 1.3 MB/s at most - while a gigabit sender filled its 24-frame ring
                        // and lost the rest (`RBU`, 2026-10-18). A displaced client request ends the burst.
                        let burst = gs::driver::wait::ticks(&ctx);
                        while streaming && !pending.has_work()
                            && gs::driver::wait::ticks(&ctx).wrapping_sub(burst) < ticks_ms(&ctx, STREAM_BURST_MS)
                        {
                            last_poll = gs::driver::wait::ticks(&ctx);
                            streaming = poll_step(&ctx, pending, &st, &mut tcpst, &net, &mut asks) || tcpst.can_send_any();
                        }
                    }
                    // AND THE ASK DEADLINES, HERE AS WELL AS AT THE TOP. This wait goes round without
                    // returning to the top of the serve loop for as long as no message arrives, so a
                    // deadline checked only up there fired when some UNRELATED message happened along:
                    // in QEMU, an NTP query nobody answered got its "no reply" eight seconds late, after
                    // `time` had already given up on it (2026-10-02).
                    asks.expire(&ctx);
                    streaming |= settle_sends(&ctx, &mut tcpst, &mut parked, false);
                    // Streaming, a client is looked for WITHOUT waiting and the burst goes on: a wait of any
                    // length here is a tick, and a tick is frames lost.
                    if streaming || looking {
                        if let Some(m) = gs::ipc::try_recv(&ctx) { break m; }
                        if pending.has_work() { continue 'serve; }
                        continue;
                    }
                    // ---- DO NOT SLEEP ON WORK WE ALREADY HAVE ----
                    //
                    // The poll step just ran, and `nic_req`'s sifting displaces any client request
                    // that arrives during it INTO THE STASH. The stash is only ever drained by
                    // `pending.take()` at the top of the serve loop - and this wait only exits when a
                    // NEW message arrives. So a displaced request sat here unserved until some
                    // unrelated message happened along, which for a shell blocked on that very
                    // request means nothing ever came: it aged out its client's whole patience and
                    // was dropped, the client re-sent, and the re-send was answered at once.
                    //
                    // That is precisely what the board showed - `dropped a held client request (op
                    // 21) after its client's own 20000 ms of patience`, with only a 2 s slow pass in
                    // the window, and every successful "from the stash" dispatch landing immediately
                    // after an unrelated one had woken the loop (`backlog/fixed/29`).
                    //
                    // Going back to the top of the serve loop is the whole fix: `take` is there, and
                    // it is the only thing that drains the stash.
                    //
                    // BEFORE the wait: looked at after it, every request that arrived during a poll waited for the next
                    // tick. A client on this service's own core sends just then, as this one waits for the driver, so
                    // `serve` moved one 4 KiB piece every 10 ms there (T630, 2026-12-30, `backlog/218`).
                    if pending.has_work() { continue 'serve; }
                    if let Some(m) = gs::ipc::recv_within_ms(&ctx, if tcpst.in_flight() { 1 } else { pace }) { break m; }
                };
                // A nonzero badge = a SOCKET-CAPABILITY invocation the kernel validated (§7.10). A plain
                // name-addressed request (status / DNS / open-socket) carries no badge.
                let badge = gs::resource::last_badge(&ctx);
                let reply_cap = match gs::ipc::take_sent_cap(&ctx) {
                    Some(c) => c,
                    // A request with no reply cap cannot be answered - but dropping it SILENTLY means the
                    // client waits out its deadline and calls net-stack unresponsive while our log shows a
                    // clean run. Say it once (the condition repeats per request, and the report must not
                    // become the flood), then drop it.
                    None => {
                        if !capless_logged {
                            capless_logged = true;
                            ctx.log("net-stack: request had no reply cap - dropping (cannot answer without one)");
                        }
                        continue;
                    }
                };
                from_stash = false;
                (req.payload_bytes(), badge, reply_cap)
            }
        };
        // ---- THE CORRELATION TAG, stripped HERE and nowhere else ----
        //
        // Every name-addressed request carries one byte at offset 0 that this service echoes back
        // and never interprets. It exists so a client can tell an answer to THIS question from an
        // answer to one it has already given up on and re-asked - the hazard that made
        // `docs/net-tags-design.md` phase 3 unsafe, written up in its §7.2 with the log that killed
        // the first attempt.
        //
        // Stripped in ONE place, echoed in ONE place (`Reply::send`), so not a single op arm below
        // knows the tag exists and there is no per-op shift to get wrong. That is the shape `fs`
        // arrived at, and its comment says exactly why: "the tag is handled here and nowhere else,
        // which is why adding it did not touch a single arm".
        //
        // A BADGED request IS TAGGED, and the comment that used to sit here had the direction of
        // the problem backwards. It read: "the badge already names the socket, and the client holds
        // no ambiguity to resolve."
        //
        // The badge names the socket FOR THIS SERVICE. It does nothing for the CLIENT, which waits
        // on its own single endpoint and cannot tell our reply from any other message landing there
        // - so the client is the only party with an ambiguity, and it was the one left without the
        // means to resolve it. The cost was a DRAIN in the shell's own socket-invoke helper - retired
        // when `sock` moved onto `gs::net`, since the stdlib's `gs::resource` HOLDS a message that is
        // not its reply rather than destroying it - safe only because the shell serves nobody, plus
        // the cap-reclaim that drain made necessary (SEC-35).
        //
        // THE SAME TWO HEADER BYTES AS A NAMED REQUEST: the tag to echo, and how long the client
        // will wait. An earlier cut of this took only the tag, on the reasoning that "patience is the
        // stash's business, and a badged request does not go through the stash".
        //
        // It does. `pending.note` runs for EVERY message, and it had an explicit arm handing a badged
        // one the `HOLD_MS` constant - so `accept`, whose client waits twenty seconds, was put aside
        // for 1500 ms and then dropped, and `net listen` never saw a connection that had already arrived.
        // `HOLD_MS`'s own comment had diagnosed exactly this for the named path and stopped one path
        // short: "a constant cannot know a client's deadline, so it stopped guessing and the client
        // now says." Now both say.
        let (pl, reply) = match badge {
            Some(_) => match (pl_raw.first(), pl_raw.len()) {
                (Some(t), n) if n >= 3 => (&pl_raw[2..], Reply { cap: reply_cap, tag: Some(*t) }),
                // Too short to carry the header: nothing to strip and nothing to echo, exactly as on
                // the named path. A holder that sends a bare op still reaches the right arm, and
                // falls back to `HOLD_MS` because it said nothing about how long it will wait.
                _ => (pl_raw, Reply { cap: reply_cap, tag: None }),
            },
            // TWO header bytes: the tag to echo, and how long the client will wait (used by the
            // stash, in `Displaced::note`, and of no interest to any arm below). Stripped together
            // here so that - exactly as with the tag alone - not one op arm knows either exists.
            None => match (pl_raw.first(), pl_raw.len()) {
                (Some(t), n) if n >= 2 => (&pl_raw[2..], Reply { cap: reply_cap, tag: Some(*t) }),
                // A single byte, or none at all. Nothing to strip and nothing to echo; the default
                // arm answers status, exactly as it did before there were tags.
                _ => (pl_raw, Reply { cap: reply_cap, tag: None }),
            },
        };
        // ARRIVAL RECEIPT for the ops a person waits on, and ONLY those: `tcp`, `net listen`'s listen, and a
        // connect (op 23), which opens one connection per conversation.
        //
        // `tcp` and `net listen`'s listen are typed by hand and answered in one round trip, so one line
        // each is no flood - unlike the status and accept polls, which run ten times a second and are
        // deliberately left silent. Its whole job is to separate "the request never reached dispatch"
        // from "it reached dispatch and the work went wrong", which on a Wyse could not be told apart:
        // net-stack logged nothing for a `tcp ... big` while it went on answering ping, and every
        // silent loss path was eliminated by reading except one (backlog/fixed/29).
        if matches!(pl.first(), Some(&21) | Some(&22) | Some(&OP_CONNECT)) {
            ctx.log_fmt(format_args!("net-stack: op {} reached dispatch (from the {})",
                                     pl[0], if from_stash { "stash" } else { "queue" }));
        }
        // AUTO-CONFIGURE: while UNCONFIGURED (no gateway - booted with no cable, or a boot dance that met a
        // dead link), a request that needs the network first checks the NIC link; if it has come up
        // (cable plugged in), re-run the dance IN PLACE so the network self-configures - no `net renew`.
        // That is EVERY network-using op, not just `net`/`ping` (audit U12): DNS (op 1) and ARP (op 6)
        // equally need `our_ip`/`gw_known`, so a `net dns`/`net arp` on a freshly-plugged cable must
        // trigger the same self-configure. (op 8 `renew` forces a dance already; op 2 `open` only mints.)
        // Gated on !gw_known so a configured stack pays nothing, and retried per request so the PHY's
        // few-second post-cable auto-negotiation eventually catches. Once configured the gateway MAC
        // persists, so a later unplug/replug just resumes (the ICMP flows again) without re-dancing.
        // NO CLIENT REQUEST STARTS CLOCK WORK. A retry used to live here: while the clock was unset, any
        // status, DNS, ping or ARP request could start a full SNTP exchange, and every other client queued
        // behind it. The clock is `time`'s to pursue, through op 12 (`UdpAsk`), which never waits here.
        // RE-DHCP WHILE RUNNING ON THE FALLBACK ADDRESS.
        //
        // `gw_known` alone is the wrong test for "configured", in BOTH directions - which is why the
        // flag is no longer called `have_mac` and why neither block below tests it alone.
        //
        // One way: DHCP can fail, leaving `our_ip` as `FALLBACK_IP` - a QEMU-slirp address that routes
        // nothing on a real network - while the ARP for the gateway still succeeds and sets `gw_known`.
        // The stack then LOOKS configured, nothing re-dances, and the machine sits on a useless address
        // for good. A chaos restart that missed its DHCP window ended exactly there, which is why a run
        // could finish with the network down and nothing retrying.
        //
        // The other way, and the one that bit on hardware: DHCP SUCCEEDS and ARP finds no gateway, so
        // `gw_known` is false on a stack holding a real lease. Read as "unconfigured", that discarded
        // the lease and re-ran the dance forever. See the auto-configure block below.
        //
        // So: while there is no lease and the link is up, re-run the dance - spaced by RESYNC_SECS so
        // the cost is one attempt a minute rather than one per request, and skipped entirely once a
        // lease is held (the common case pays one bool test).
        if badge.is_none()
            && !leased
            && gw_known
            && matches!(pl.first(), Some(&0) | Some(&1) | Some(&3) | Some(&6))
            && gs::task::epoch_secs_monotonic(&ctx) - last_redhcp_at >= RESYNC_SECS
            && link_is_up(&ctx, pending)
        {
            last_redhcp_at = gs::task::epoch_secs_monotonic(&ctx);
            ctx.log("net-stack: running on the fallback address without a lease - retrying DHCP");
            let d = run_dance(&ctx, pending, Some(&status));
            asks.abandon(&ctx);
            our_ip = d.our_ip; our_mac = d.our_mac; gw_mac = d.gw_mac; gw_known = d.gw_known; leased = d.leased; netmask = d.netmask; dns_server = d.dns_server; status = d.status;
            if leased {
                ctx.log_fmt(format_args!("net-stack: DHCP recovered - address {}.{}.{}.{}",
                                         our_ip[0], our_ip[1], our_ip[2], our_ip[3]));
            }
        }
        // AUTO-CONFIGURE WHEN THERE IS NOTHING TO WORK WITH - which is NOT the same as "the gateway did
        // not answer", and conflating the two cost a working network.
        //
        // This was gated on `!gw_known` while that flag was called `have_mac`, and under that name it
        // read like "we do not know our own MAC, so we are unconfigured". It means the opposite kind of
        // thing: the GATEWAY's MAC, resolved by ARP, which is a fact about the network answering us and
        // not about whether this stack is configured.
        //
        // The consequence on hardware: DHCP granted 192.168.4.66 and ARP for the gateway then found
        // nothing, so `gw_known` went false, so this block declared the stack "unconfigured" and threw a
        // perfectly good lease away to re-run the whole dance - which blocked the serve loop for twelve
        // seconds, answered no requests while it ran (`No reply from 8.8.8.8: net-stack not responding`),
        // failed, degraded to the fallback address, and was set up to do it again forever. An
        // unreachable gateway is a reason to retry ARP; it is never a reason to discard an address the
        // server assigned.
        //
        // `leased` is the honest test and it already exists: it is true when DHCP granted this address
        // and false when we are guessing with the fallback. So re-dance only when we hold no lease - and
        // space it like the block above, because "no DHCP server on this link" is a steady state, and an
        // unspaced re-dance in a steady state is a blocking storm that starves every other request.
        if badge.is_none() && !leased && !gw_known
            && matches!(pl.first(), Some(&0) | Some(&1) | Some(&3) | Some(&6) | Some(&12))
            && gs::task::epoch_secs_monotonic(&ctx) - last_redhcp_at >= RESYNC_SECS
            && link_is_up(&ctx, pending)
        {
            last_redhcp_at = gs::task::epoch_secs_monotonic(&ctx);
            // No settle here. One was added on the theory that a hot-plugged PHY needed time to
            // negotiate before DHCP, and the measurement disproved it: the failure was ZERO frames
            // arriving, because nic-driver only programmed MAC speed and DMA burst during `bring_up`
            // (fixed in 27c719bd - it now re-applies on the link-up transition). The delay was solving
            // a problem that did not exist, so it only postponed every hot-plug configure.
            ctx.log("net-stack: link up while unconfigured - auto-configuring");
            let d = run_dance(&ctx, pending, Some(&status));
            asks.abandon(&ctx);
            our_ip = d.our_ip; our_mac = d.our_mac; gw_mac = d.gw_mac; gw_known = d.gw_known; leased = d.leased; netmask = d.netmask; dns_server = d.dns_server; status = d.status;
        }
        // RETRY THE GATEWAY ALONE WHEN WE HOLD A LEASE BUT ARP NEVER ANSWERED.
        //
        // This exists because of the block above. That block used to be the per-request ARP retry: it
        // was gated on the gateway being unknown, so an unresolved gateway re-ran the whole dance and
        // ARP came round again as a side effect. Correcting it to stop discarding a valid lease removed
        // that side effect, and with it the only thing that ever retried - a stack that leased an
        // address and missed the gateway would answer "Request timed out" forever without ever asking
        // again. Fixing one silent failure must not install another (26.7).
        //
        // So the retry is kept and narrowed to what actually needs retrying. It re-resolves the GATEWAY
        // and touches nothing else: the lease, the address and the DNS server are all still valid, and
        // re-running DHCP to recover an ARP entry was always the wrong instrument.
        //
        // Spaced by RESYNC_SECS because `arp_resolve` blocks this loop for its whole budget, and an
        // unreachable gateway is a steady state - retrying it per request would block every caller for
        // twelve seconds each, which is the starvation the log showed as `net-stack not responding`.
        // A LINK WHOSE ADDRESS CHANGED IS A DIFFERENT LINK. On the Pi 4 `nic-driver` carries these frames
        // over the cable while there is one and over the radio when there is not (`Carrier` in its
        // genet backend; the operator's rule is that the cable always wins), and the radio has its own
        // MAC. A cable pulled and put back is the SAME link and resumes without a dance, as the note
        // above says; a cable pulled while the radio is joined is a different link, and the lease, the
        // gateway's ARP entry and our own source address all belong to the old one. So a configured
        // stack re-reads the address every ADDR_CHECK_SECS on a network-using request, and a changed
        // one re-runs the dance - the same self-configure a fresh cable gets, for the same reason.
        //
        // This is the one thing docs/wifi.md 2 did not foresee when it said this service needed no
        // change: the FRAME protocol is untouched, but no cable ever changed its address under the
        // stack, and a radio does.
        //
        // A CONNECTION'S OWN REQUESTS ASK TOO (`backlog/fixed/139` 2). This was asked only on the control
        // requests above, so a download, whose every request is badged with its connection, never asked:
        // on the Pi 4 the cable came up mid-download over the radio, `nic-driver` moved the frames to the
        // cable at once (the cable always wins), the replies went on to the radio's address, and the
        // download stalled for fifteen seconds until `net` asked. Still at most every ADDR_CHECK_SECS.
        //
        // SO DOES A REQUEST THAT OPENS ONE (op 21, OP_CONNECT). With nothing open, nothing else asks: on the
        // Pi 4 a cable plugged in while idle was noticed only when `net` asked, 26 s later, and a connect
        // before that would have left from the radio's address over the cable, to be ended by its own
        // first request's check. Asked first, the connection starts on the link that carries it.
        if our_mac != [0u8; 6]
            && (badge.is_some()
                || matches!(pl.first(), Some(&0) | Some(&1) | Some(&3) | Some(&6) | Some(&12) | Some(&21) | Some(&OP_CONNECT)))
            && gs::task::epoch_secs_monotonic(&ctx) - last_addr_check_at >= ADDR_CHECK_SECS
        {
            last_addr_check_at = gs::task::epoch_secs_monotonic(&ctx);
            if let Some((true, mac, radio)) = link_addr(&ctx, pending) {
                // A DIFFERENT ACCESS POINT IS A DIFFERENT LINK TOO, and our address cannot show it: the
                // radio keeps its address when it rejoins somewhere else. Seen on a mesh where each
                // access point and band served its own subnet - a power cycle rejoined the next one along,
                // this stack kept the old lease and gateway, and every ping timed out until `net renew`
                // (`docs/wifi.md` 60). A rejoin to the SAME access point keeps the lease, as a cable put
                // back does. An unknown access point is no evidence, and the first one seen is only
                // remembered.
                let peer = if radio && mac == our_mac { link_peer(&ctx, pending) } else { None };
                let roamed_from = match (peer, link_peer_seen) {
                    (Some(now), Some(was)) if now != was => Some(was),
                    _ => None,
                };
                if !radio {
                    link_peer_seen = None;
                } else if peer.is_some() {
                    link_peer_seen = peer;
                }
                if mac != [0u8; 6] && mac != our_mac {
                    ctx.log_fmt(format_args!(
                        "net-stack: the link's address changed ({:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} -> {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}) - a different link carries the frames now; re-configuring",
                        our_mac[0], our_mac[1], our_mac[2], our_mac[3], our_mac[4], our_mac[5],
                        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]));
                    let d = run_dance(&ctx, pending, Some(&status));
                    asks.abandon(&ctx);
                    our_ip = d.our_ip; our_mac = d.our_mac; gw_mac = d.gw_mac; gw_known = d.gw_known; leased = d.leased; netmask = d.netmask; dns_server = d.dns_server; status = d.status;
                    // The access point is asked afresh on the new link, not compared with the old one's.
                    link_peer_seen = None;
                    // EVERY OPEN CONNECTION BELONGS TO THE OLD LINK: its frames carry the old link's
                    // address, its next hop is the old link's, and the peer answers the old address. Left
                    // open it stalls until its retransmissions run out; ended here, its client is refused
                    // at its next call and can start again on the new link (`backlog/fixed/139` 2).
                    let ended = tcpst.end_for_link_change();
                    if ended > 0 {
                        ctx.log_fmt(format_args!(
                            "net-stack: ended {} open connection(s) - they belonged to the old link; their clients are told at their next call", ended));
                    }
                } else if let (Some(was), Some(now)) = (roamed_from, peer) {
                    ctx.log_fmt(format_args!(
                        "net-stack: the radio rejoined through a different access point ({:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} -> {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}) - its lease and gateway may not hold there; re-configuring",
                        was[0], was[1], was[2], was[3], was[4], was[5],
                        now[0], now[1], now[2], now[3], now[4], now[5]));
                    let d = run_dance(&ctx, pending, Some(&status));
                    asks.abandon(&ctx);
                    our_ip = d.our_ip; our_mac = d.our_mac; gw_mac = d.gw_mac; gw_known = d.gw_known; leased = d.leased; netmask = d.netmask; dns_server = d.dns_server; status = d.status;
                }
            }
        }
        if badge.is_none() && leased && !gw_known
            && matches!(pl.first(), Some(&0) | Some(&1) | Some(&3) | Some(&6) | Some(&12))
            && gs::task::epoch_secs_monotonic(&ctx) - last_gw_arp_at >= RESYNC_SECS
            && link_is_up(&ctx, pending)
        {
            last_gw_arp_at = gs::task::epoch_secs_monotonic(&ctx);
            let gateway = [status[4], status[5], status[6], status[7]];
            ctx.log("net-stack: leased but the gateway never answered ARP - retrying the gateway only");
            if let Some(m) = arp_resolve(&ctx, pending, &our_ip, &our_mac, &gateway, None) {
                gw_mac = m;
                gw_known = true;
                status[8..14].copy_from_slice(&gw_mac);
                status[14] |= 1;                       // bit 0 = gateway resolved
                ctx.log_fmt(format_args!(
                    "net-stack: gateway {}.{}.{}.{} resolved on retry - {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                    gateway[0], gateway[1], gateway[2], gateway[3],
                    m[0], m[1], m[2], m[3], m[4], m[5]));
            }
        }
        if let Some((rid, right)) = badge {
            // ---- a TCP LISTENER capability ----
            if let Some(port) = tcpst.listeners.iter().find(|l| l.rid == rid && l.port != 0).map(|l| l.port) {
                // Accepting hands over authority, so it needs WRITE - the same bar as sending. A
                // read-only listener cap can be held and inspected but cannot take connections.
                let op = pl.first().copied().unwrap_or(LOP_ACCEPT);
                if op == LOP_CLOSE {
                    // Closing takes WRITE - the same bar as accepting, because both change what the
                    // machine does on the wire.
                    let closed = right & RIGHT_WRITE != 0 && tcpst.unlisten(rid);
                    if closed {
                        let _ = gs::resource::revoke(&ctx, rid);
                        ctx.log("net-stack: a listener was closed and its port released");
                    }
                    reply.send(&ctx, &[if closed { 1 } else { 0 }]);
                    reply.done(&ctx);
                    continue;
                }
                let mut granted = false;
                if op == LOP_ACCEPT && right & RIGHT_WRITE != 0 {
                    if let Some(i) = tcpst.pending_accept(port) {
                        // Mint the connection's own capability and hand it to the caller. From here
                        // the connection is a thing the client HOLDS: closing it is a revoke, and a
                        // stale handle gets `CapRevoked` from the kernel rather than a wrong answer
                        // from us (§7.10, exactly as `fs` does for a file).
                        if let Some((crid, cap)) = gs::resource::mint(&ctx, RIGHT_READ | RIGHT_WRITE | RIGHT_GRANT).ok() {
                            tcpst.conns[i].rid = crid;
                            granted = gs::cap::duplicate(&ctx, cap).ok()
                                .map(|c| { let [a, b, d, e] = tcpst.conns[i].remote_ip; reply.send_with_cap(&ctx, c, &[1, a, b, d, e]) })
                                .unwrap_or(false);
                            gs::cap::remove(&ctx, cap);
                            if !granted {
                                // The cap did not reach the client, so neither did the success
                                // reply. Put the connection back to unclaimed rather than stranding
                                // it owned by nobody, and tell the caller (§26.7).
                                tcpst.conns[i].rid = 0;
                                let _ = gs::resource::revoke(&ctx, crid);
                            }
                        }
                    }
                }
                if !granted { reply.send(&ctx, &[0]); }
                reply.done(&ctx);
                continue;
            }

            // ---- a TCP CONNECTION capability ----
            // One that has ENDED too, until it is released: what arrived before the end is still its client's to read. Left
            // out, each read was answered below by a byte 0, which the client took for data (backlog/fixed/223).
            if let Some(i) = (0..tcp::MAX_CONNS).find(|&k| tcpst.conns[k].rid == rid && rid != 0) {
                let op = pl.first().copied().unwrap_or(COP_STAT);
                tcpst.touch(&ctx, i);
                let body = if pl.len() > 1 { &pl[1..] } else { &[][..] };
                // A whole message's worth, less the tag byte the reply leads with: what one read can move.
                let mut resp = [0u8; gs::ipc::MAX_BYTES - 1];
                let n = match op {
                    // Reading takes READ; sending takes WRITE. The kernel has already checked the
                    // cap carries `right`; this enforces that the OPERATION is within it, which is
                    // the `op <= right` check `fs` makes for files.
                    // The caller may say how much it can take (`[COP_RECV, max:u16]`), and is given
                    // no more: bytes read here leave the connection, so handing over more than the
                    // caller's buffer holds would lose them (`backlog/fixed/80` G3). No length: all of it.
                    COP_RECV if right & RIGHT_READ != 0 => {
                        let max = match body {
                            [lo, hi, ..] => (u16::from_le_bytes([*lo, *hi]) as usize).min(resp.len()),
                            _ => resp.len(),
                        };
                        // A READER IS WAITING: take in what the driver holds, while frames keep coming and
                        // there is room for them, for at most RECV_DRAIN_MS - so the bytes it waits for are
                        // read in now, and the window its last read freed is told to the peer, rather than
                        // at the next scheduled poll. One poll is one batch, two full frames at most (a
                        // message is 4 KiB), so one poll per read was a download paced by this loop.
                        let t0 = gs::driver::wait::ticks(&ctx);
                        // The count starts here, at the first read, so the polls this read runs are in it.
                        if tcpst.spent.since == 0 { tcpst.spent.since = t0; }
                        let polled0 = tcpst.spent.poll_ticks;
                        let budget = ticks_ms(&ctx, RECV_DRAIN_MS);
                        // A reader whose answer is already waiting is answered at once: the stream poll keeps
                        // taking frames in between reads, so draining here as well only adds a driver round trip.
                        while tcpst.conns[i].readable() < max
                            && gs::driver::wait::ticks(&ctx).wrapping_sub(t0) < budget
                            && tcpst.conns[i].window() as usize >= tcp::MSS
                            && tcpst.conns[i].state != tcp::State::Closed
                        {
                            last_poll = gs::driver::wait::ticks(&ctx);
                            let st = NetState { our_ip, our_mac, gw_mac, gw_known, leased, dns_server, status, netmask };
                            let net = tcp::Net { our_mac, peer_mac: gw_mac, our_ip };
                            streaming = poll_step(&ctx, pending, &st, &mut tcpst, &net, &mut asks);
                            tcpst.spent.read_polls += 1;
                            // Nothing more in the driver: answer with what there is. And a reader with enough
                            // to fill its answer is not kept waiting for more.
                            if !streaming || tcpst.conns[i].readable() >= max { break; }
                        }
                        let got = tcpst.read(rid, &mut resp[..max]);
                        // Counted here, before the reply goes: the send is a copy into the reader's queue, the
                        // same for every reply, and what this measures is what a read waits on inside.
                        let sp = &mut tcpst.spent;
                        let now = gs::driver::wait::ticks(&ctx);
                        sp.reads += 1;
                        sp.read_bytes += got as u64;
                        sp.read_ticks += now.wrapping_sub(t0).wrapping_sub(sp.poll_ticks.wrapping_sub(polled0));
                        if from_stash { sp.stashed += 1; }
                        got
                    }
                    // On one that has ended this is refused, below: taking nothing would read as "no room yet".
                    COP_SEND if right & RIGHT_WRITE != 0 && tcpst.conns[i].state != tcp::State::Closed => {
                        // The bytes are in the request, or beside it when they are more than a message holds.
                        let took = if body.is_empty() {
                            let want = gs::attach::sent(&ctx, reply.cap).unwrap_or(0);
                            if parked[i].is_none() && !tcpst.conns[i].takes(want) {
                                parked[i] = Some(Parked { rid, reply, want, since: gs::driver::wait::ticks(&ctx) });
                                continue;
                            }
                            tcpst.write_beside(&ctx, rid, reply.cap)
                        } else { tcpst.write(rid, body) };
                        resp[..4].copy_from_slice(&(took as u32).to_le_bytes());
                        4
                    }
                    // ONE BYTE, NOT ZERO. An empty reply could not be sent at all until `e3fcf7ed`:
                    // the kernel refused `len == 0` on three ports, so `try_send` failed, the reply was
                    // discarded, and the caller waited out its whole deadline. Every other reply here
                    // happens to carry a byte; this one did not, and it cost five seconds per close
                    // on a Pi 4 - the close itself worked, which is why the connection was reaped
                    // 400 ms later while the client sat waiting.
                    //
                    // A status byte is the better answer anyway: the caller learns whether the close
                    // was accepted rather than inferring it from silence.
                    COP_CLOSE if right & RIGHT_WRITE != 0 => { tcpst.close(rid); resp[0] = 1; 1 }
                    COP_STAT => {
                        let c = &tcpst.conns[i];
                        let rd = c.readable().min(0xffff) as u16;
                        let un = c.unacked().min(0xffff) as u16;
                        resp[0] = c.state as u8;
                        resp[1..3].copy_from_slice(&rd.to_le_bytes());
                        resp[3..5].copy_from_slice(&un.to_le_bytes());
                        resp[5] = c.fault as u8;
                        resp[6] = c.peer_done() as u8;
                        7
                    }
                    // Sixteen little-endian u32s, in the order `gs::net::Spent` reads them: milliseconds and
                    // counts, never ticks, so the client needs no clock of this service's. A first byte of 1
                    // says it is this answer and not a refusal's `[0]`.
                    COP_SPENT if right & RIGHT_READ != 0 => {
                        let sp = &tcpst.spent;
                        let per_ms = ticks_ms(&ctx, 1).max(1);
                        let ms = |t: u64| (t / per_ms).min(u32::MAX as u64) as u32;
                        let wall = if sp.since == 0 { 0 } else { gs::driver::wait::ticks(&ctx).wrapping_sub(sp.since) };
                        let vals: [u32; 16] = [
                            ms(wall), sp.reads, ms(sp.read_ticks), sp.polls, ms(sp.poll_ticks), sp.drains,
                            ms(sp.drain_ticks), sp.frames, sp.empty, sp.sends, ms(sp.send_ticks), sp.gaps,
                            sp.gap_ms.min(u32::MAX as u64) as u32, sp.seg_ahead, sp.seg_old,
                            tcpst.conns[i].unacked().min(u32::MAX as usize) as u32,
                        ];
                        resp[0] = 1;
                        for (k, v) in vals.iter().enumerate() {
                            resp[1 + 4 * k..5 + 4 * k].copy_from_slice(&v.to_le_bytes());
                        }
                        1 + 4 * vals.len()
                    }
                    // A refused operation answers `[0]` rather than nothing, for the same
                    // reason: the caller learns what happened rather than inferring it.
                    _ => { resp[0] = 0; 1 }
                };
                reply.send(&ctx, &resp[..n]);
                reply.done(&ctx);
                continue;
            }

            // NOTHING WE OWN. A badged invocation reaching here matched no listener, no connection
            // and - below - possibly no socket either. That is either a capability whose resource we
            // have already released, or a client holding one we never minted, and both are worth
            // saying: a silent empty reply is indistinguishable from a successful no-op, which is
            // how a release that never happened looked like one that did (§26.7).
            if !sockets.iter().any(|sk| sk.rid == rid && sk.rid != 0) {
                ctx.log_fmt(format_args!(
                    "net-stack: a capability invocation named resource {} which is not a listener, a connection or a socket here - answering empty", rid));
                // Empty, and not a byte that means "nothing": a client reading a connection released while its request
                // was held would take that byte for data. Its next request is refused by the kernel.
                reply.send(&ctx, &[]);
                reply.done(&ctx);
                continue;
            }

            // Socket-cap invocation: transmit a UDP datagram through this socket. Payload =
            // [dest_ip(4), dest_port(2), data...]. Reply = the response's UDP payload, or `[0]` on none.
            // Sending needs WRITE; the kernel already checked the cap holds `right`, we enforce op<=right.
            let mut resp = [0u8; 1500];
            let n = if right & RIGHT_WRITE != 0 && pl.len() >= 6 && gw_known {
                if let Some(s) = sockets.iter().find(|s| s.rid == rid && s.rid != 0) {
                    let dip = [pl[0], pl[1], pl[2], pl[3]];
                    let dport = ((pl[4] as u16) << 8) | pl[5] as u16;
                    udp_roundtrip(&ctx, pending, &gw_mac, &our_ip, &our_mac, s.port, &dip, dport, &pl[6..], &mut resp)
                } else { None }
            } else { None };
            match n {
                // A zero-length UDP response and a refusal both answer with a single zero byte. Until
                // `e3fcf7ed` an empty reply was refused by the kernel on three ports and the caller
                // waited out its deadline; `sock` reads the byte as "nothing came back", which is
                // what it is told either way.
                Some(len) if len > 0 => { reply.send(&ctx, &resp[..len]); }
                _ => { reply.send(&ctx, &[0]); }
            }
        } else if pl.first() == Some(&2) {
            // OPEN a UDP socket: mint a delegated socket cap (READ|WRITE) and GRANT it to the client -
            // the fs `open_file` pattern (§7.10). Reply carries [1] + the embedded cap on success.
            let slot = sockets.iter().position(|s| s.rid == 0);
            let minted = slot.and_then(|sl| gs::resource::mint(&ctx, RIGHT_READ | RIGHT_WRITE | RIGHT_GRANT).ok().map(|m| (sl, m)));
            match minted {
                Some((sl, (rid, cap))) => {
                    sockets[sl] = Socket { rid, port: 40000 + sl as u16 };
                    let granted = gs::cap::duplicate(&ctx, cap).ok()
                        .map(|c| reply.send_with_cap(&ctx, c, &[1]))
                        .unwrap_or(false);
                    gs::cap::remove(&ctx, cap);        // net-stack drops its own copy; the client holds it now
                    if !granted {
                        sockets[sl].rid = 0;
                        let _ = gs::resource::revoke(&ctx, rid);
                        // The cap did not reach the client, so the success reply above didn't either.
                        // Tell the caller loudly (audit U10) instead of leaving it blocked on a reply
                        // that will never come (inv12 / VIII). A failed [0] send is fine - the caller's
                        // own reply-cap death wakes it as ReplyDead if net-stack itself then dies.
                        reply.send(&ctx, &[0]);
                    }
                }
                None => { reply.send(&ctx, &[0]); }
            }
        } else if pl.first() == Some(&22) {
            // TCP LISTEN (op 22): [22, port_hi, port_lo]. Mints a LISTENER capability and grants it
            // to the client. Reply carries [1] plus the embedded cap on success, [0] otherwise.
            //
            // The same shape as opening a UDP socket (op 2) and opening a file, because it is the
            // same mechanism: the service mints a delegated resource capability (§7.10), the kernel
            // badges every invocation with its ResourceId, and the holder's authority is the cap
            // rather than a number it was told. Closing the listener is a revoke.
            let ok = pl.len() >= 3 && gw_known;
            let port = if ok { ((pl[1] as u16) << 8) | pl[2] as u16 } else { 0 };
            let minted = if ok && port != 0 {
                gs::resource::mint(&ctx, RIGHT_READ | RIGHT_WRITE | RIGHT_GRANT).ok()
            } else { None };
            let mut granted = false;
            if let Some((rid, cap)) = minted {
                // Refused, the port or the slot may be a program's that ended without closing it: let those go and
                // ask once more.
                let listening = tcpst.listen(port, rid) || {
                    release_unheld(&ctx, &mut tcpst);
                    tcpst.listen(port, rid)
                };
                if listening {
                    granted = gs::cap::duplicate(&ctx, cap).ok()
                        .map(|c| reply.send_with_cap(&ctx, c, &[1]))
                        .unwrap_or(false);
                    if !granted { tcpst.unlisten(rid); }
                }
                gs::cap::remove(&ctx, cap);
                if !granted { let _ = gs::resource::revoke(&ctx, rid); }
            }
            if granted {
                ctx.log_fmt(format_args!("net-stack: listening on TCP port {}", port));
            } else {
                // WHY it failed, not just that it did: an unconfigured stack, a port already taken
                // and a full listener table are three different things for the operator to fix.
                ctx.log_fmt(format_args!(
                    "net-stack: cannot listen on TCP port {} - {}", port,
                    if !gw_known { "the stack is not configured yet" }
                    else if port == 0 { "port 0 is not a port" }
                    else { "that port is already taken, or every listener slot is in use" }));
                reply.send(&ctx, &[0]);
            }
        } else if pl.first() == Some(&21) {
            // TCP TRANSACT (op 21): [21, ip(4), port_hi, port_lo, request bytes...].
            // Connect, send, read until the peer closes or the budget expires, close. Reply is
            // `[status, bytes...]`: `TCP_OK` and whatever came back, or `TCP_FAILED` alone - and the
            // failure is logged with its reason rather than folded into "nothing came back" (§26.7).
            //
            // The status byte is new on 2026-10-10 (`backlog/fixed/80` D5). A failure answered with an EMPTY
            // message, which `Reply::send` `debug_assert!`s against and three ports refuse outright
            // (`backlog/fixed/66`), so on those boards a failed transaction left the caller waiting out its
            // deadline instead of hearing "failed".
            //
            // Driven inside the request, not from a background poll, because
            // `docs/net-tags-design.md` forbids unsolicited driver traffic until its phase 2/3 land.
            // That is the next step and it is recorded, not smuggled in here. (Note 2026-10-09: both
            // phases have landed and `poll_step` drives live connections between requests; this op is
            // still the one-shot transaction.)
            // 3 KiB, not 1.4 KiB: a reply that fits in ONE segment never exercises the receive
            // path's reassembly, window updates or ACK-driven advancement. The Message ceiling is
            // 4 KiB (§8.5), so this leaves headroom while guaranteeing more than one segment.
            let mut resp = [0u8; 1 + 3072];
            let n = if pl.len() >= 7 && gw_known {
                let dip = [pl[1], pl[2], pl[3], pl[4]];
                let dport = ((pl[5] as u16) << 8) | pl[6] as u16;
                // LOG THE REQUEST AS RECEIVED, not as anyone believes they typed it. On the Pi 2 the
                // console interleaves driver status with keystrokes, so a garbled line reaches here
                // as a different address entirely - and without this the log shows an outcome for a
                // destination nobody can confirm. This is the only place that knows what was
                // actually asked for.
                ctx.log_fmt(format_args!(
                    "net-stack: tcp -> {}.{}.{}.{}:{}, {} byte request",
                    dip[0], dip[1], dip[2], dip[3], dport, pl.len() - 7));
                // WHO GOES ON THE WIRE? A host on our own subnet must be addressed DIRECTLY, not
                // through the router. Sending a neighbour's traffic to the gateway makes the path
                // asymmetric - it answers us direct, so the router sees only our half of the flow and
                // drops everything after the first packet as invalid.
                //
                // AN ARP REPLY IS THE TEST on the subnet, and it needs no prefix: a host that answers is
                // on-link by definition. OFF the subnet - by the mask the DHCP server gave with the
                // address, never an assumed /24 - nothing is asked: the gateway is the answer
                // (`on_link_by_mask`), as op 23 does. With no mask, ARP decides: no answer means it is not a
                // neighbour, so the gateway is right and we fall back to it.
                let off_subnet = on_link_by_mask(&our_ip, &netmask, &dip) == Some(false);
                let peer_mac = match if off_subnet { None }
                                     else { arp_resolve(&ctx, pending, &our_ip, &our_mac, &dip, None) } {
                    Some(mac) => {
                        ctx.log_fmt(format_args!(
                            "net-stack: tcp {}.{}.{}.{} on-link at {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} - direct",
                            dip[0], dip[1], dip[2], dip[3],
                            mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]));
                        mac
                    }
                    None => {
                        // Said apart, as op 23 does: no ARP is asked for an address off the subnet.
                        ctx.log_fmt(format_args!("net-stack: tcp {}.{}.{}.{} {} - routing via the gateway",
                            dip[0], dip[1], dip[2], dip[3],
                            if off_subnet { "is off the subnet" } else { "did not answer ARP" }));
                        gw_mac
                    }
                };
                let net = tcp::Net { our_mac, peer_mac, our_ip };
                match tcp_transact(&ctx, pending, &mut tcpst, &net, dip, dport, &pl[7..], &mut resp[1..], 8_000) {
                    // A SUCCESSFUL-BUT-EMPTY transaction used to log NOTHING, while the shell told
                    // the user to "see its log for the reason". A message that points at an absent
                    // explanation is worse than silence: it sends the reader looking for something
                    // that was never written (§26.7). `tcp_transact` now reports how far the
                    // connection actually got, so "nothing came back" is always attributable.
                    Ok(0) => {
                        ctx.log_fmt(format_args!(
                            "net-stack: tcp {}.{}.{}.{}:{} returned no data - reached state '{}' \
                             ({} retransmission(s)); no fault was recorded, so the budget expired",
                            dip[0], dip[1], dip[2], dip[3], dport,
                            tcpst.last_state.name(), tcpst.last_retx));
                        ctx.log_fmt(format_args!(
                            "net-stack: tcp frames - {} offered to the state machine, {} matched a \
                             connection, {} sent",
                            tcpst.stat_seen, tcpst.stat_matched, tcpst.stat_sent));
                        // The journal, in order. Upper case = the driver answered, lower case = it
                        // did not. `SSSS` with no `A` means no acknowledgement was ever built;
                        // `SSSSaaa` means three were built and none was taken.
                        let n = tcpst.tx_n.min(tcpst.tx_log.len());
                        if let Ok(j) = core::str::from_utf8(&tcpst.tx_log[..n]) {
                            ctx.log_fmt(format_args!(
                                "net-stack: tcp transmit journal - {} (S=syn A=ack F=fin D=data, \
                                 lower case = driver did not answer)", j));
                        }
                        0
                    }
                    Ok(got) => {
                        ctx.log_fmt(format_args!(
                            "net-stack: tcp {}.{}.{}.{}:{} ok - {} byte(s)",
                            dip[0], dip[1], dip[2], dip[3], dport, got));
                        // WHERE DID THE TIME GO? Printed on success as well as failure, because a
                        // transaction that returns the right bytes slowly is a different fault from
                        // one that returns nothing, and only the failure arm could say anything at
                        // all. Measured on a Pi 2: a 10-byte reply took ~346 ms where a 2884-byte
                        // reply took ~15 ms, reproducibly, which is backwards and unexplained.
                        //
                        // The state at exit and the transmit journal separate the two candidate
                        // explanations. A journal of a few frames ending in `F`, with the state
                        // short of `Closed`, means the time was spent WAITING for the peer (its
                        // delayed acknowledgement of our FIN, which it has no data to piggyback
                        // on). A journal with repeated frames means we were RETRANSMITTING, which
                        // is a different problem entirely.
                        let n = tcpst.tx_n.min(tcpst.tx_log.len());
                        if let Ok(j) = core::str::from_utf8(&tcpst.tx_log[..n]) {
                            ctx.log_fmt(format_args!(
                                "net-stack: tcp exit state {} after {} frame(s) - {} (S=syn A=ack F=fin D=data, lower case = the driver did not take it)",
                                tcpst.last_state.name(), n, j));
                        }
                        got
                    }
                    Err(f) => {
                        ctx.log_fmt(format_args!(
                            "net-stack: tcp {}.{}.{}.{}:{} failed - {}",
                            dip[0], dip[1], dip[2], dip[3], dport,
                            match f {
                                tcp::Fault::Reset => "peer reset the connection",
                                tcp::Fault::RetxExhausted => "no acknowledgement after 6 retransmissions",
                                tcp::Fault::ConnectTimeout => "no answer to our SYN",
                                tcp::Fault::LinkChanged => "the link changed under it",
                                tcp::Fault::None => "no data and no fault (budget expired)",
                            }));
                        0
                    }
                }
            } else {
                if !gw_known { ctx.log("net-stack: tcp asked for before the stack is configured"); }
                0
            };
            // Nothing back is a failure to the caller, whatever stage it ended at: every arm above
            // that returns 0 has already said why in the log.
            resp[0] = if n > 0 { TCP_OK } else { TCP_FAILED };
            reply.send(&ctx, &resp[..1 + n]);
        } else if pl.first() == Some(&OP_CONNECT) {
            // TCP CONNECT (op 23): [23, ip(4), port_hi, port_lo]. Open a connection and hand it to the
            // caller as a capability, the way an accepted one is (op 22): from then on it is read,
            // written and closed with COP_RECV / COP_SEND / COP_CLOSE, and `poll_step` keeps it moving
            // between requests. The one-shot transaction (op 21) cannot carry a conversation, and TLS
            // is one: the client speaks, waits, speaks again (`docs/developer-services-design.md`
            // 10.3). Reply `[1, via]` with the capability (`via`: 1 the cable, 2 the radio, 0 not said), or `[0]`
            // alone with the reason in this log.
            let mut granted = false;
            if pl.len() >= 7 && gw_known {
                let dip = [pl[1], pl[2], pl[3], pl[4]];
                let dport = ((pl[5] as u16) << 8) | pl[6] as u16;
                // OFF THE SUBNET GOES TO THE GATEWAY AT ONCE (`on_link_by_mask`): the lease's mask says so, and
                // asking ARP first cost about 1.8 s on every connect to the internet, on every board
                // (backlog/93). On the subnet, or with no mask known, an address that answers ARP is on-link
                // and is reached directly, as for op 21 - but asked ONCE: a neighbour answers in
                // milliseconds, and op 21's six tries cost 12 to 18 s, longer than a client will wait.
                let by_mask = on_link_by_mask(&our_ip, &netmask, &dip);
                let on_link = if by_mask == Some(false) { None }
                              else { arp_resolve_tries(&ctx, pending, &our_ip, &our_mac, &dip, None, 1) };
                let peer_mac = on_link.unwrap_or(gw_mac);
                ctx.log_fmt(format_args!("net-stack: connect {}.{}.{}.{}:{} - {}",
                    dip[0], dip[1], dip[2], dip[3], dport,
                    if on_link.is_some() { "on-link, direct" }
                    else if by_mask == Some(false) { "off the subnet, via the gateway" }
                    else { "via the gateway" }));
                let net = tcp::Net { our_mac, peer_mac, our_ip };
                // A FULL TABLE MAY HOLD WHAT NOBODY OWNS: connections of programs that were ended without closing them.
                if !tcpst.has_free_slot() { release_unheld(&ctx, &mut tcpst); }
                // A FULL TABLE THAT IS EMPTYING IS WAITED FOR, briefly. The connection before this one is
                // often still closing when its client's next command asks for a new one - a client that
                // ran `godspeed check` and then `godspeed list available` found both slots held by
                // connections that were reaped two seconds later, and was told the table was full. A slot
                // on its way out frees itself (`any_closing`), so this polls for up to CONNECT_SLOT_WAIT_MS
                // and connects into it. A table full of connections that are NOT closing is still refused
                // at once, as before.
                if !tcpst.has_free_slot() && tcpst.any_closing() {
                    let start = gs::driver::wait::ticks(&ctx);
                    let st = NetState { our_ip, our_mac, gw_mac, gw_known, leased, dns_server, status, netmask };
                    let poll_net = tcp::Net { our_mac, peer_mac: gw_mac, our_ip };
                    while !tcpst.has_free_slot()
                        && gs::driver::wait::ticks(&ctx).wrapping_sub(start) < ticks_ms(&ctx, CONNECT_SLOT_WAIT_MS) {
                        poll_step(&ctx, pending, &st, &mut tcpst, &poll_net, &mut asks);
                        if !tcpst.has_free_slot() { gs::task::sleep_ms(&ctx, POLL_MS); }
                    }
                    let waited = gs::driver::wait::ticks(&ctx).wrapping_sub(start) / ticks_ms(&ctx, 1).max(1);
                    ctx.log_fmt(format_args!("net-stack: connect waited {} ms for a closing connection's slot - {}", waited,
                        if tcpst.has_free_slot() { "freed" } else { "still full" }));
                    if !tcpst.has_free_slot() { tcpst.log_slots(&ctx); }
                }
                match gs::resource::mint(&ctx, RIGHT_READ | RIGHT_WRITE | RIGHT_GRANT) {
                    Ok((crid, cap)) => {
                        let mut via = 0u8;
                        match tcp_open(&ctx, pending, &mut tcpst, &net, crid, dip, dport, 8_000, &mut via) {
                            Ok(_) => {
                                granted = gs::cap::duplicate(&ctx, cap).ok()
                                    .map(|c| reply.send_with_cap(&ctx, c, &[1, via]))
                                    .unwrap_or(false);
                                if granted {
                                    ctx.log_fmt(format_args!("net-stack: connected to {}.{}.{}.{}:{} for a client",
                                        dip[0], dip[1], dip[2], dip[3], dport));
                                } else {
                                    // The capability did not reach the client, so nobody holds the
                                    // connection: release it rather than leave it owned by no one.
                                    ctx.log("net-stack: connect succeeded but the capability could not be handed over - released");
                                    tcpst.forget(crid);
                                    let _ = gs::resource::revoke(&ctx, crid);
                                }
                            }
                            Err(f) => {
                                ctx.log_fmt(format_args!(
                                    "net-stack: connect to {}.{}.{}.{}:{} failed - {} (reached '{}')",
                                    dip[0], dip[1], dip[2], dip[3], dport,
                                    match f {
                                        tcp::Fault::Reset => "peer refused the connection",
                                        tcp::Fault::RetxExhausted => "no acknowledgement after 6 retransmissions",
                                        tcp::Fault::ConnectTimeout => "no answer to our SYN in time",
                                        tcp::Fault::LinkChanged => "the link changed under it",
                                        tcp::Fault::None => "the connection table is full",
                                    },
                                    tcpst.last_state.name()));
                                let _ = gs::resource::revoke(&ctx, crid);
                            }
                        }
                        gs::cap::remove(&ctx, cap);
                    }
                    Err(_) => ctx.log("net-stack: connect refused - no resource id could be minted"),
                }
            } else if !gw_known {
                ctx.log("net-stack: connect asked for before the stack is configured");
            } else {
                ctx.log_fmt(format_args!("net-stack: connect refused - {} byte(s), not [23, ip(4), port(2)]", pl.len()));
            }
            if !granted { reply.send(&ctx, &[0]); }
        } else if pl.first() == Some(&1) {
            // DNS request (byte 0 = 1, then the hostname) - net-stack-internal resolution.
            // Try the DHCP-learned server, then a public fallback (8.8.8.8). A home router may do DHCP +
            // ICMP but NOT run a DNS forwarder on its LAN IP (the T630: 192.168.4.1 answered ping but was
            // silent on 53), so fall back to a public resolver reached through the gateway.
            let mut any_reply = false;
            let mut ip = None;
            let mut frames = 0u16;    // DIAGNOSTIC: non-empty frames collected across both servers
            let mut udp = 0u16;       //   ... how many were UDP
            let mut timeouts = 0u16;  //   ... how many nic-driver requests timed out (deadline vs poll)
            if gw_known {
                // THE CLIENT'S OWN PATIENCE, halved, because this tries TWO servers.
                //
                // Byte 1 of every request's HEADER is the caller's deadline in seconds - the header the
                // dispatch above strips off `pl_raw`, so it is read there, not from `pl`. Reserve
                // `DNS_REPLY_MARGIN_SECS` so the answer still has time to travel back, then split what is
                // left between the two attempts - otherwise the first server's timeout consumes the whole
                // window and the second is asked a question nobody is waiting for.
                //
                // THIS READ `pl.get(1)`, which is the first letter of the host name: `g` is 103, so a
                // lookup of google.com waited 50.5 s per server. Invisible while a fixed twelve polls
                // bounded the wait (about 130 ms); `20e43490` made the clock the bound, and on the T630
                // on 2026-10-08 a lookup over a dead link held `net-stack` for 50 s and the shell said
                // "net-stack unavailable". A request with no header (shorter than its two bytes) says
                // nothing about its patience and gets `CLIENT_MIN_DEADLINE_SECS`.
                let header_patience = if pl_raw.len() == pl.len() + 2 { pl_raw.get(1).copied() } else { None };
                let patience = header_patience.filter(|p| *p > 0)
                                 .map(|p| p as i64).unwrap_or(CLIENT_MIN_DEADLINE_SECS);
                // What is LEFT of it: a request held in the stash has spent that much already, and a lookup
                // given the whole of it again answered a client that had stopped waiting (2026-10-18: three
                // held 1 to 3 s, each then given 8 s, each answered after its client said `OutcomeUnknown`).
                let usable_ms = ((patience - DNS_REPLY_MARGIN_SECS) * 1000 - held_ms as i64).max(1000);
                let per_server_ms = (usable_ms / 2).max(500) as u64;
                for server in [dns_server, [8, 8, 8, 8]] {
                    let mut got = false;
                    ip = dns_resolve(&ctx, pending, per_server_ms, &pl[1..], &gw_mac, &our_ip, &our_mac, &server, &mut got,
                                     &mut frames, &mut udp, &mut timeouts);
                    any_reply |= got;
                    if ip.is_some() { break; }
                }
            }
            let mut rb = [0u8; 8];
            if let Some(a) = ip { rb[0] = 1; rb[1..5].copy_from_slice(&a); }
            else if any_reply { rb[0] = 2; }   // a server replied, but no A record
            rb[5] = frames.min(255) as u8;
            rb[6] = udp.min(255) as u8;
            rb[7] = timeouts.min(255) as u8;
            reply.send(&ctx, &rb);
        } else if pl.first() == Some(&3) && pl.len() >= 5 {
            // Ping an IP (byte 0 = 3, then 4 IP bytes, then an OPTIONAL le-u16 payload size): ICMP echo,
            // no DNS. Runs HERE in the serve loop, so `ping <gateway>` proves the post-boot request path
            // and `ping 8.8.8.8` probes the internet. Reply: [alive, rtt_us(le u16), reply_ttl].
            let dip = [pl[1], pl[2], pl[3], pl[4]];
            let bytes = if pl.len() >= 7 { u16::from_le_bytes([pl[5], pl[6]]) as usize } else { 32 };
            // Check the link FIRST. With the cable out, an ICMP polls its FULL budget (~seconds) and the
            // ping looks FROZEN - one line every several seconds. A fast [2] "no link" reply keeps the
            // shell's ~1s cadence: it prints "no link" each second and RESUMES real replies the moment the
            // cable is back (the gateway MAC persists, so the ICMP just flows again). Byte 0: 1=reply,
            // 0=timeout (link up, no answer), 2=no link.
            let rb = if !link_is_up(&ctx, pending) {
                [2u8, 0, 0, 0]
            } else {
                let mut frames = 0u16;
                let mut timeouts = 0u16;
                ping_seq = ping_seq.wrapping_add(1);   // distinct per echo so a stale reply can't match
                if tsc_hz == 0 && tsc_cal_tries < TSC_CAL_TRIES {
                    tsc_cal_tries += 1;
                    tsc_hz = calibrate_tsc_hz(&ctx);
                    if tsc_hz == 0 && tsc_cal_tries == TSC_CAL_TRIES {
                        ctx.log("net-stack: TSC calibration failed 3 times - not retrying. RTT is \
                                 reported as 0 from here; ping itself is unaffected.");
                    }
                }
                match if gw_known { ping(&ctx, pending, &gw_mac, &our_ip, &our_mac, &dip, bytes, ping_seq, tsc_hz, &mut frames, &mut timeouts) } else { None } {
                    Some((rtt, ttl)) => { let r = rtt.to_le_bytes(); [1u8, r[0], r[1], ttl] }
                    // No reply: re-check the link. If it dropped DURING the poll it is "no link" (fast
                    // recovery to the 1s cadence), not a real "Request timed out" on a live link.
                    None => if link_is_up(&ctx, pending) { [0u8, 0, 0, 0] } else { [2u8, 0, 0, 0] },
                }
            };
            reply.send(&ctx, &rb);
        } else if pl.first() == Some(&6) && pl.len() >= 5 {
            // ARP (op 6, then 4 IP bytes): resolve one host's MAC. Reply [found, mac(6)]. `net arp` uses
            // it directly; `net scan` calls it across the subnet.
            let target = [pl[1], pl[2], pl[3], pl[4]];
            let rb = match arp_resolve(&ctx, pending, &our_ip, &our_mac, &target, None) {
                Some(m) => [1u8, m[0], m[1], m[2], m[3], m[4], m[5]],
                None    => [0u8; 7],
            };
            reply.send(&ctx, &rb);
        } else if pl.first() == Some(&8) {
            // RENEW (op 8): re-run the boot dance IN PLACE so a link that came up after boot - a cable
            // plugged in later - reconfigures the stack without a reboot. Nothing is special; the link
            // recovers like any restartable thing. Re-assign the mutable state, reply the FRESH status.
            ctx.log("net-stack: renew - re-running DHCP/ARP/ICMP");
            let d = run_dance(&ctx, pending, Some(&status));
            asks.abandon(&ctx);
            our_ip = d.our_ip;
            our_mac = d.our_mac;
            gw_mac = d.gw_mac;
            gw_known = d.gw_known;
            // `leased` too, as every other dance does. It was left at its old value until 2026-10-10,
            // so a renew that lost (or won) the lease left the re-DHCP and gateway-retry decisions
            // working from the previous dance's answer (backlog/fixed/80 D3).
            leased = d.leased;
            netmask = d.netmask;
            dns_server = d.dns_server;
            status = d.status;
            reply.send(&ctx, &status);
        } else if pl.first() == Some(&10) {
            // Op 10 was `date sync`, and it is GONE: the clock is the `time` service's, and it fetches the
            // network time itself through op 12 below (docs/networking.md 16). Answered rather than left to
            // fall through to the status reply, which an old caller would misread as a time.
            ctx.log("net-stack: op 10 (date sync) is retired - the `time` service syncs the clock itself now");
            reply.send(&ctx, &[0]);
        } else if pl.first() == Some(&12) {
            // UDP ASK (op 12): [wait_secs, dest_ip(4), dest_port(2), data...]. The datagram goes out now and
            // the ANSWER COMES LATER - [ASK_OK, payload] when the reply arrives, [ASK_TIMEOUT] at the
            // deadline - while this loop goes on serving everyone else. See `UdpAsk`.
            if pl.len() < 8 {
                reply.send(&ctx, &[ASK_BAD]);
            } else if !gw_known {
                reply.send(&ctx, &[ASK_NO_ROUTE]);
            } else if let Some(slot) = asks.free_slot() {
                let wait = (pl[1] as i64).clamp(1, UDP_ASK_MAX_SECS);
                let dest_ip = [pl[2], pl[3], pl[4], pl[5]];
                let dest_port = u16::from_be_bytes([pl[6], pl[7]]);
                let src_port = asks.pick_port(&ctx);
                let mut frame = [0u8; 1600];
                let n = build_udp(&mut frame, &gw_mac, &our_ip, &our_mac, src_port, &dest_ip, dest_port, &pl[8..]);
                if nic_req(&ctx, pending, &Message::from_bytes(&frame[..n]), LINK_SECS).is_none() {
                    // Never left the host - a different fault from nobody answering, so it gets its own word.
                    reply.send(&ctx, &[ASK_NOT_SENT]);
                } else {
                    // HELD, NOT ANSWERED: the reply capability now belongs to the ask, and `deliver`,
                    // `expire` or `abandon` is what answers it and gives it back. So this arm skips the
                    // `reply.done` below - that would hand back a cap the ask still needs.
                    asks.slots[slot] = Some(UdpAsk {
                        src_port, dest_ip, dest_port,
                        reply: Reply { cap: reply.cap, tag: reply.tag },
                        until_secs: gs::task::epoch_secs_monotonic(&ctx) + wait,
                    });
                    continue;
                }
            } else {
                ctx.log("net-stack: every UDP ask slot is in use - refusing one more");
                reply.send(&ctx, &[ASK_BUSY]);
            }
        } else {
            // Status request (default): reply the CURRENT state, not just the frozen record. Read the link
            // and, if it is down (cable out), clear the "gateway resolved / ping OK" flags so `net` reflects
            // reality instead of stale boot-time info - as adaptable as `ping`. gw_known is NOT cleared (the
            // gateway MAC persists, so `net`/`ping` resume on replug without re-dancing).
            //
            // NOT the never-linked sentinel, which is text and has no flags byte: its byte 14 is the `c`
            // of "cable", and zeroing it broke the 19-byte match the shell uses to recognise it, so `net`
            // on a machine booted unplugged printed `ip 108.105.110.107` and `dns 97.98.108.101` - the
            // words "link" and "able" (QEMU riscv64 with no NIC, 2026-10-04).
            let mut s = status;
            if s != NO_LINK_STATUS && !link_is_up(&ctx, pending) { s[14] = 0; }
            reply.send(&ctx, &s);
        }
        reply.done(&ctx);
    }
}
