// SPDX-License-Identifier: Apache-2.0
//! TCP over IPv4, bounded and heap-free.
//!
//! `docs/tcp-design.md` is the argument; this is the implementation. The two properties that shape
//! every line here:
//!
//!   * **No heap** (§26.6.1). A fixed connection table, fixed per-connection arenas, and a fixed
//!     number of out-of-order ranges tracked. The maximum footprint is readable off the constants
//!     below and cannot grow at runtime.
//!   * **The advertised receive window IS the free space in the receive arena.** TCP's own flow
//!     control therefore enforces §26.6 rather than fighting it, and the peer is told the exact truth
//!     about what we can hold. Telling a peer the truth about capacity is Commandment VIII at the
//!     protocol level.
//!
//! Read per §26.14: the PROTOCOL's requirements are borrowed from RFC 793/1122/6298 and from reading
//! FreeBSD as an executable datasheet. Their MODEL is refused - no mbuf chains, no sockets as file
//! descriptors, no callback timers, no global state. A connection here is a delegated resource
//! capability (§7.10), exactly as a file is.

use super::resend::Resend;
use godspeed::ServiceContext;

// ── Bounds. Every one of these is a hard ceiling, not a hint. ───────────────────────────────────

/// Connections held at once: FOUR, since 2026-12-21 (`backlog/fixed/136`). Each costs its small arenas in
/// `service_main`'s frame (about 10 KiB) and two regions beside it ([`RCV_BIG`], [`SND_BIG`]), 320 KiB.
///
/// **Why four, pulled by a failure.** A program ended with `q` does not close its connection. With two, `net speed`
/// quit mid-download and run again at once was one slot short: its download took the second, and its upload was
/// refused as "the connection table is full" (the Pi 4, 2026-12-21, `backlog/fixed/136`). The cause went with
/// backlog/fixed/142: a connect that finds the table full asks the kernel which connections nobody holds
/// ([`Tcp::release_unheld`]). Four stays, for programs that are all alive.
///
/// FOUR overflowed the 256 KiB stack at start once already (2026-10-18, a crash loop in QEMU), and as first built
/// on 2026-12-21 it would have again: the self-test ran on top of the live table's frame, 116 + 120 + 40 KiB
/// (`service_main`, `selftest`, its reset). The two now run one after the other (`serve_forever`,
/// `Tcp::reset`), so the deepest is about 160 KiB. `scripts/stack_fit_check.py` measures single frames, not a
/// path, so it did not see this: count the frames on a path when this grows.
pub const MAX_CONNS: usize = 4;
/// Per-connection send arena, the SMALL one: data handed to us that the peer has not acknowledged yet. A
/// segment cannot be dropped from here until its ACK arrives, because retransmission is reading from it. It is
/// what a connection has when the large one below could not be had, and what the startup self-test uses.
pub const SND_SMALL: usize = 2048;
/// Per-connection send arena, the LARGE one: a region asked of the kernel once per slot, beside [`RCV_BIG`]
/// ([`Tcp::give_buffers`]). It is the most this machine can have on the wire unacknowledged, so with the small
/// arena an upload moved 2 KiB a round trip: 9 KiB/s on the T630's cable and its USB radio alike (2026-12-17,
/// backlog/fixed/132). 64 KiB took the T630's cable upload to 1.8 MiB/s.
///
/// **256 KiB since 2026-12-27 (backlog/133).** 64 KiB over a far server's round trip was the limit: on the
/// VisionFive's cable an upload to Cloudflare ran at 1.7 MiB/s in all three runs with 64, and 4.1, 3.6 and 2.6 with
/// 256, the local network's unchanged and the radio's no lower. It had been tried ten days before on the T630 and
/// was slower, when every message cost the kernel five or six 4 KiB copies. `cwnd` and the peer's window still decide how much of
/// it goes out. An acknowledgement copies what is left down to the front. A ring that moved a head instead was
/// tried (backlog/133) and the T630's cable upload was 1.3 MiB/s in both runs with it, 1.6 to 1.9 in three
/// without it, so the copy stays.
pub const SND_BIG: usize = 256 * 1024;
/// Per-connection receive arena, the SMALL one: inside the connection, in `service_main`'s frame. Its FREE
/// SPACE is what we advertise as the window, so it is the most un-read data a peer can push at this machine,
/// and so how much a download moves per round trip. It is what a connection has when the large one below
/// could not be had, and what the startup self-test uses. 8 KiB, not 2: at 2 KiB a package came down at
/// 5.5 KiB/s in QEMU and 9 KiB/s on the VisionFive over WiFi and Ethernet alike (2026-10-18).
pub const RCV_SMALL: usize = 8192;
/// Per-connection receive arena, the LARGE one: pages net-stack asks the kernel for once, at start
/// ([`Tcp::give_buffers`]), one region per connection, reused for every connection that slot ever holds
/// (26.6.1: there is no free, so it is asked for once). A window this size needs the window-scale option
/// (RFC 7323), because the header's window field is 16 bits and stops at 64 KiB.
///
/// **What it is for: a download as fast as the link.** A sender may have at most one window un-acknowledged,
/// so a connection moves at most `window / round trip`: 8 KiB over a 25 ms internet path is 320 KiB/s
/// whatever the link can do. 256 KiB over Cloudflare's ~35 ms is 7.3 MiB/s, and the T630's cable download
/// reached 6.8 (2026-12-17).
///
/// **Not larger than the NIC's receive ring holds.** 1 MiB was tried (backlog/133) and the T630's download fell
/// from 6.8 MiB/s to 2.7: a window lets the sender put that much on the wire at once, the RTL8168's 256-frame
/// ring (about 370 KiB of segments) filled, the chip stopped its receiver ten times in one download, and 2,699
/// segments had to be sent again. A larger window needs the frames taken off the ring faster first.
pub const RCV_BIG: usize = 256 * 1024;
/// The most a connection over a RADIO that does not say how much it holds offers ([`Conn::small_window`]): 64 KiB, the size of the
/// region each built-in radio driver reads the chip into. One past what the unscaled field holds, so the SYN asks a scale of 1 and
/// a peer that does not scale is told 65,535 bytes.
///
/// **64 since 2026-12-21 (`backlog/fixed/136` step 1b).** At 32 KiB the window was the limit: 32 KiB a 30 to 40 ms
/// round trip is 800 KiB/s to 1.1 MiB/s, and the Pi 4's radio and the VisionFive's both measured there, the
/// window nearly shut for only 3 to 5 segments of about 15,000. The receive queue was made to hold a whole
/// superframe first (step 1a), so the bursts a larger window allows are not turned away. A burst still fits
/// one read: a superframe's length is the hardware header's 16 bits, whatever the window. It was
/// [`RCV_SMALL`], 8 KiB, before 32: a 10 MB download over the Pi 4's radio came down at 208 KiB/s, 25 s of
/// its 46 waiting for data (backlog/93, 2026-10-21).
///
/// **128 was tried on the VisionFive, 2026-12-27, and is slower** (`backlog/fixed/135`): the radio's queue turned frames
/// away, and with a queue made to hold them the download was still about half as fast, with more gaps.
pub const RCV_RADIO: usize = 64 * 1024;
/// The most a connection over a USB DONGLE's radio offers: 32 KiB, unscaled, half of [`RCV_RADIO`].
///
/// **Measured on the Pi 2 with the RTL8188CUS, 2026-12-22 (backlog/fixed/137).** At 64 KiB a download ran at 89, 66, 25 and
/// 17 KiB/s, with up to half its segments arriving ahead of a gap and one gap open 18 s; at 32 KiB, the same image
/// otherwise, 146, 166 and 157. Why the larger window loses frames there was not looked into.
pub const RCV_DONGLE: usize = 32 * 1024;
/// Out-of-order RANGES tracked while waiting for a gap to fill. A segment that arrives ahead of a gap is put
/// straight into its place in the receive arena - the window is the arena's free space, so anything in the
/// window has a place - and only its sequence range is kept here; neighbouring ranges merge. A segment that
/// would need a range past this many is dropped and the peer retransmits it, which is always-legal TCP and
/// keeps reassembly bounded.
///
/// **Why ranges, not copies.** This held four whole segments, copied aside. With a 256 KiB window one lost
/// frame is followed by up to 180 more, and all but four of them were thrown away - and with no selective
/// acknowledgement the peer then resends them one round trip at a time. Placed in the arena, the whole
/// window survives a loss, and one resent segment fills the hole.
pub const MAX_OOO: usize = 16;
/// Our side's ports for the connections we open. A start begins somewhere among them, by the clock, and not at the first: a peer
/// remembers a connection for a minute or more after it ended, and may not answer a new one between the same two ports (`backlog/fixed/214`).
const PORT_FIRST: u16 = 49152;
const PORT_SPAN: u16 = 15849;
/// Maximum segment size we announce and honour. 1460 = 1500 MTU - 20 IP - 20 TCP, the Ethernet case.
pub const MSS: usize = 1460;
/// In-order data acknowledged at most this far behind (RFC 1122 4.2.3.2 allows a delay; RFC 5681 4.2 asks for
/// at least every second full segment, which is a SHOULD, and this is past it on purpose). Eight segments, or
/// sooner when the burst pauses (`Tcp::flush_acks`): every acknowledgement is a frame handed to the driver and
/// waited on, which is milliseconds on the dwmac and 20 to 60 ms through the AIC8800, so one per two segments
/// was what paced a download on the VisionFive (2026-10-19). Out of order, a duplicate, the segment that fills
/// a hole, and a FIN are still answered at once - those acknowledgements carry news the sender acts on.
pub const ACK_EVERY: u32 = 8 * MSS as u32;
/// The largest shift RFC 7323 2.3 allows; a larger one is read as this.
const WS_MAX: u8 = 14;

/// What a peer that sent us NO maximum-segment-size option is assumed to accept (RFC 1122 §4.2.2.6).
///
/// Deliberately the conservative standard value rather than something convenient. A stack that
/// assumes 1460 from a peer that never said so is guessing about a path it cannot see, and the cost
/// of being wrong is silent: segments too large for some link in the middle are dropped, and the
/// connection stalls on retransmissions that will never succeed. Every peer worth talking to sends
/// the option, so this is the floor for the ones that do not.
pub const MSS_DEFAULT: u16 = 536;

/// Congestion control, RFC 5681.
///
/// Before this, sending was bounded only by the PEER'S advertised window - which says what the peer
/// can buffer, and nothing at all about what the path between us can carry. A stack with only that
/// bound answers its first window by putting the whole thing on the wire at once, and on a link that
/// cannot take it the result is loss, then a retransmission burst of the same size. The window is the
/// receiver's limit; the congestion window is the network's, and a correct stack respects both.
///
/// Slow start's initial window, RFC 5681 §3.1 equation 1: `min(4*SMSS, max(2*SMSS, 4380))`.
const IW_CEIL: u32 = 4380;
/// Retransmission bounds (RFC 6298 §2.4-2.5). The floor is 200 ms rather than the RFC's 1 s because
/// this is a LAN-and-QEMU stack and a one-second floor makes every lost segment feel like a hang;
/// the ceiling is the thing that actually matters for boundedness.
pub const RTO_MIN_MS: u64 = 200;
pub const RTO_MAX_MS: u64 = 8_000;
/// Retransmissions of one segment before the connection is declared dead. Bounded on purpose: a
/// retry loop with no limit is an unbounded wait wearing a disguise (§26.6).
pub const MAX_RETX: u8 = 6;
/// How long a fin-wait-2 whose client has closed it waits for the peer's FIN before its slot is let go. As
/// long as TIME_WAIT here, and inside the 4 s a connect waits for a closing slot.
pub const FIN_WAIT_2_MS: u64 = 2_000;
/// How long a connection its client CLOSED may go on sending before a connect that finds the table full takes its
/// slot. The peer decides how fast the last data goes, and every byte it accepts restarts the retransmission count,
/// so without a bound a server that reads a byte at a time holds the slot for as long as it likes (26.6).
pub const ORPHAN_MS: u64 = 15_000;
// ── Wire constants ─────────────────────────────────────────────────────────────────────────────

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;

const IP_PROTO_TCP: u8 = 6;
const ETH_LEN: usize = 14;
const IP_LEN: usize = 20;
const TCP_LEN: usize = 20;
/// Ethernet + IPv4 + TCP headers. Payload starts here.
pub const HDR: usize = ETH_LEN + IP_LEN + TCP_LEN;

// ── Sequence arithmetic ────────────────────────────────────────────────────────────────────────
//
// TCP sequence numbers WRAP, so they are compared by signed difference and never by `<`. Writing
// `a < b` on raw u32 works for 4 GiB and then silently inverts, which is the kind of bug that
// survives every test short of a long-lived connection.

#[inline]
pub fn seq_lt(a: u32, b: u32) -> bool { (a.wrapping_sub(b) as i32) < 0 }
#[inline]
pub fn seq_le(a: u32, b: u32) -> bool { (a.wrapping_sub(b) as i32) <= 0 }
#[inline]
pub fn seq_gt(a: u32, b: u32) -> bool { (a.wrapping_sub(b) as i32) > 0 }

// ── States (RFC 793 figure 6) ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Closed,
    SynSent,
    /// A peer's SYN arrived for a port we are listening on; our SYN-ACK is owed or in flight, and we
    /// are waiting for the acknowledgement that completes the handshake.
    ///
    /// The passive half of the open. Until this existed the machine could dial out and never answer,
    /// which is the difference between a client and a host.
    SynReceived,
    Established,
    /// We sent FIN, waiting for its ACK and for the peer's FIN.
    FinWait1,
    /// Our FIN is acknowledged; waiting for the peer's FIN.
    FinWait2,
    /// Peer sent FIN first; the application may still send (half-close).
    CloseWait,
    /// We sent our FIN after the peer's; waiting for its ACK.
    LastAck,
    /// Both FINs exchanged, waiting out the quiet time so a delayed duplicate cannot be mistaken for
    /// a new connection's data.
    TimeWait,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Closed => "closed", State::SynSent => "syn-sent",
            State::SynReceived => "syn-received",
            State::Established => "established", State::FinWait1 => "fin-wait-1",
            State::FinWait2 => "fin-wait-2", State::CloseWait => "close-wait",
            State::LastAck => "last-ack", State::TimeWait => "time-wait",
        }
    }
}

/// How a connection ended, so a client learns WHY rather than only that it is gone (§26.7 - a
/// failure that is reported is worth more than one that is merely detected).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    None,
    /// The peer refused, or reset an established connection.
    Reset,
    /// `MAX_RETX` retransmissions of the same segment went unacknowledged.
    RetxExhausted,
    /// The handshake did not complete inside its budget.
    ConnectTimeout,
    /// The link under it changed (`backlog/fixed/139` 2): the cable came or went and the other link, with its own
    /// address, carries the frames now. The connection's address and next hop belong to the old link, so
    /// it is ended at once rather than left to stall until its retransmissions run out.
    LinkChanged,
}

// ── A connection ───────────────────────────────────────────────────────────────────────────────

pub struct Conn {
    pub state: State,
    pub fault: Fault,
    /// The resource id of the capability this connection was minted as, so a badged invocation finds
    /// it. 0 when the slot is free.
    pub rid: u64,

    /// This connection arrived from a LISTENER rather than from `connect`, so it has no owner until
    /// a client accepts it. Distinguishes an unclaimed inbound connection from a free slot, both of
    /// which have `rid == 0`.
    pub accepted: bool,

    /// Where to address this connection's frames: the peer's own MAC when it is on-link, the
    /// gateway's when it is not.
    ///
    /// **Per CONNECTION, not per service, and that distinction cost a day of hardware debugging.**
    /// It was a single field on `Net` meaning "the gateway", which is wrong for a host on our own
    /// subnet: our half of the flow goes through the router while the peer answers us directly, the
    /// router sees one side and drops the rest, and the symptom is a handshake that reaches
    /// Established and then nothing while `ping` to the same host works. Resolving it per connection
    /// fixed that - but it was still being carried on `Net`, which is per CALL. The moment a
    /// connection outlives the request that opened it, a background poll would emit with whatever
    /// `Net` the caller happened to build, which is the gateway again. Storing it here makes that
    /// impossible rather than merely unlikely.
    pub peer_mac: [u8; 6],

    pub local_port: u16,
    pub remote_ip: [u8; 4],
    pub remote_port: u16,

    // Send sequence space (RFC 793 §3.2)
    /// Oldest unacknowledged byte.
    pub snd_una: u32,
    /// Next byte we will send.
    pub snd_nxt: u32,
    /// The peer's advertised window: how much it will accept beyond `snd_una`, in BYTES - its window field
    /// shifted by its scale ([`Conn::peer_window`]).
    pub snd_wnd: u32,
    /// Our initial send sequence, kept so `bytes_sent` can be reported without exposing raw seqs.
    iss: u32,

    // Receive sequence space
    /// Next byte we expect from the peer. This is what we ACK.
    pub rcv_nxt: u32,

    /// Unacknowledged outbound data, a ring: the `snd_len` bytes from `snd_head` on correspond to sequence numbers
    /// `snd_una .. snd_una + snd_len`. A ring because the front goes with every acknowledgement: moving the rest down each time
    /// was up to 256 KiB copied for 3 KiB sent (backlog/221).
    /// In `snd_big` when this slot has one ([`Tcp::give_buffers`]) and in `snd_small` when it does not.
    snd_small: [u8; SND_SMALL],
    snd_big: Option<godspeed::memory::Region>,
    snd_head: usize,
    snd_len: usize,

    /// Received, in-order, not yet read by the client: a ring of `rcv_len` bytes from `rcv_head`, in
    /// `rcv_big` when this slot has one ([`Tcp::give_buffers`]) and in `rcv_small` when it does not.
    rcv_small: [u8; RCV_SMALL],
    rcv_big: Option<godspeed::memory::Region>,
    rcv_head: usize,
    rcv_len: usize,

    /// Window scaling (RFC 7323), settled by the handshake: in force only when BOTH SYNs carried the option.
    /// `rcv_shift` is ours - what our window field is shifted right by - and `snd_shift` the peer's. Both 0
    /// otherwise, which is plain 16-bit windows.
    rcv_shift: u8,
    snd_shift: u8,
    /// The shift the peer's SYN offered, kept until our SYN-ACK settles whether scaling is on.
    peer_ws: Option<u8>,
    /// The most of the arena this connection may offer the peer, set before its SYN ([`Conn::small_window`]).
    rcv_limit: usize,

    /// Out-of-order ranges already in the arena, `[start, end)` in sequence numbers, beyond `rcv_nxt`.
    ooo: [(u32, u32); MAX_OOO],
    ooo_n: usize,
    /// When a gap opened in what has arrived (`ooo_n` going from none), for `Spent::gap_ms`; 0 with none.
    gap_since_ms: u64,

    // Timers, all in milliseconds of monotonic service time.
    /// When the oldest unacknowledged segment must be resent. 0 = no timer armed.
    retx_at_ms: u64,
    pub retx_count: u8,
    /// Smoothed RTT and its variation (RFC 6298). 0 srtt = no sample taken yet.
    srtt_ms: u64,
    rttvar_ms: u64,
    pub rto_ms: u64,
    /// When the segment currently being timed was sent, and which sequence it ends at. Karn's
    /// algorithm: a RETRANSMITTED segment is never used for an RTT sample, because we cannot tell
    /// which copy the ACK is for.
    rtt_timed_seq: u32,
    rtt_timed_at_ms: u64,
    rtt_timing: bool,
    /// Deadline for a state that must not last forever (handshake, TIME_WAIT).
    state_deadline_ms: u64,
    /// Set when the client has asked to close and the send buffer must drain first.
    close_pending: bool,
    /// The client CLOSED it: it will read nothing more, so what is unread, or arrives after, is no one's.
    reader_gone: bool,
    /// When its client last used it (any invocation), in this table's milliseconds: said in the log beside a slot
    /// that was released or could not be. Decides only for a connection its client closed ([`ORPHAN_MS`]).
    used_ms: u64,
    /// An acknowledgement is owed to the peer, to be sent by `poll_one` on its next pass.
    ///
    /// `on_frame` USED TO SEND IT ITSELF, and that was the last hardware bug on this branch. Doing so
    /// means calling `nic_req` from inside the handling of another `nic_req` reply, and net-stack has
    /// ONE endpoint with ONE receive slot - so the nested request/reply desyncs against the outer
    /// one, exactly as `docs/net-tags-design.md` describes. The symptom on a Pi 2: 3 SYN-ACKs
    /// matched, 8 frames handed over, 4 on the wire, and an orphaned
    /// "request had no reply cap - dropping" left behind. The ACKs were built and never transmitted,
    /// so the peer retransmitted its SYN-ACK eight times and the handshake never completed.
    ///
    /// Reacting to the peer and making our own progress are now separable, which is what
    /// `docs/tcp-design.md` said the architecture had to be before any of this was written.
    ack_due: bool,
    /// In-order bytes received since the last acknowledgement went out: owed one at [`ACK_EVERY`], or when the
    /// burst pauses ([`Tcp::flush_acks`]).
    ack_owed: u32,
    /// The window most recently ADVERTISED to the peer.
    ///
    /// Without this there is no way to notice that the window has reopened. Reading data out of the
    /// arena frees space, and a peer that was told 608 bytes stays limited to 608 until it is told
    /// otherwise - so a reply larger than the arena stalls partway and the connection then closes
    /// with the rest unread. Measured, not theorised: a 2888-byte reply arrived as 1440 bytes. In BYTES.
    last_adv: u32,

    // ── Congestion control (RFC 5681) ──────────────────────────────────────────────────────────
    /// What the PEER will accept in one segment, from its SYN's option or the RFC 1122 default.
    /// Distinct from `MSS`, which is what WE will accept: the two are independent and a correct
    /// stack sends by the smaller.
    pub snd_mss: u16,
    /// The congestion window, in bytes. The NETWORK's limit on what may be outstanding, as opposed
    /// to `snd_wnd`, which is the RECEIVER's. Sending is bounded by the smaller of the two.
    pub cwnd: u32,
    /// Slow start ends and congestion avoidance begins when `cwnd` reaches this. Starts effectively
    /// infinite: nothing is known about the path until something is lost, and guessing a limit
    /// before the first loss would be exactly the invented number 26.4 objects to.
    pub ssthresh: u32,
    pub sending: Sending,
    /// Consecutive acknowledgements that acknowledged nothing new. Three is the signal to
    /// retransmit without waiting for the timer (RFC 5681 3.2) - the peer is telling us, through
    /// the only channel it has, that it is receiving segments with a hole in front of them.
    dup_acks: u8,
    /// NewReno: the highest sequence sent when fast recovery began. Recovery ends when this is
    /// acknowledged, not when the first new acknowledgement arrives - otherwise a second loss in the
    /// same window halves the window twice for one event.
    recover: u32,
    in_recovery: bool,
    /// Set by fast retransmit, cleared when `poll_one` acts on it.
    fast_retx: bool,
    /// The peer says which pieces it holds past a hole (SACK), and what is to be sent again.
    sack_ok: bool,
    resend: Resend,
    /// Before the last slowing down: the window, the threshold, and how many segments had gone again and how many of them needlessly.
    before_loss: Option<(u32, u32, u32, u32)>,
    /// Persist timer: when to probe a window the peer has closed. 0 = not armed.
    ///
    /// A window update is a bare acknowledgement, and a bare acknowledgement is not retransmitted by
    /// anybody. So if the one that reopens a shut window is lost, the sender waits for a message
    /// that will never come and the receiver waits for data that will never be sent - a deadlock out
    /// of two correct implementations. The code here said this was missing and left the retransmit
    /// timer to cover it; the retransmit timer does not cover it, because with everything
    /// acknowledged and the window at zero there is nothing armed to retransmit.
    probe_at_ms: u64,
    probe_backoff_ms: u64,
}

impl Conn {
    pub const fn free() -> Self {
        Conn {
            state: State::Closed, fault: Fault::None, rid: 0, accepted: false, peer_mac: [0; 6],
            local_port: 0, remote_ip: [0; 4], remote_port: 0,
            snd_una: 0, snd_nxt: 0, snd_wnd: 0, iss: 0, rcv_nxt: 0,
            snd_small: [0u8; SND_SMALL], snd_big: None, snd_head: 0, snd_len: 0,
            rcv_small: [0u8; RCV_SMALL], rcv_big: None, rcv_head: 0, rcv_len: 0,
            rcv_shift: 0, snd_shift: 0, peer_ws: None, rcv_limit: RCV_BIG,
            ooo: [(0, 0); MAX_OOO], ooo_n: 0, gap_since_ms: 0,
            snd_mss: MSS_DEFAULT,
            cwnd: 0, ssthresh: u32::MAX / 2, sending: Sending { acks: 0, bytes: 0, widest: 0, told: 0, timed_out: 0, again: 0, twice: 0, undone: 0 },
            dup_acks: 0, recover: 0, in_recovery: false, fast_retx: false, sack_ok: false, resend: Resend::none(), before_loss: None,
            probe_at_ms: 0, probe_backoff_ms: 0,
            retx_at_ms: 0, retx_count: 0,
            srtt_ms: 0, rttvar_ms: 0, rto_ms: RTO_MIN_MS,
            rtt_timed_seq: 0, rtt_timed_at_ms: 0, rtt_timing: false,
            state_deadline_ms: 0, close_pending: false, reader_gone: false, used_ms: 0, ack_due: false, ack_owed: 0, last_adv: 0,
        }
    }

    /// Back to free for a new connection, KEEPING this slot's large receive arena: it was asked for once and
    /// is this slot's for good (26.6.1). `*c = Conn::free()` would drop it, and the kernel cannot be asked
    /// for it back.
    fn reset(&mut self) {
        let big = self.rcv_big.take();
        let snd = self.snd_big.take();
        *self = Conn::free();
        self.rcv_big = big;
        self.snd_big = snd;
    }

    pub fn in_use(&self) -> bool { self.state != State::Closed || self.rid != 0 }

    /// Whether the peer has said it will send no more, and all it sent has been read.
    pub fn peer_done(&self) -> bool {
        self.rcv_len == 0 && matches!(self.state, State::CloseWait | State::LastAck | State::TimeWait | State::Closed)
    }

    /// The smoothed round trip (RFC 6298), 0 before any sample: the SYN and the first data sent are timed.
    pub fn srtt_ms(&self) -> u64 { self.srtt_ms }

    /// The receive arena's size: the region, or the small arena, and no more than this connection may offer.
    fn rcv_cap(&self) -> usize {
        let have = match &self.rcv_big { Some(r) => r.len().min(RCV_BIG), None => RCV_SMALL };
        have.min(self.rcv_limit)
    }

    /// Offer the peer no more than `most` (what the radio says it holds, or [`RCV_RADIO`] or [`RCV_DONGLE`]), for a connection whose link cannot take a
    /// large window's bursts. Before the SYN: the window and its scale are settled by the handshake.
    ///
    /// **Why a link would not.** Over a radio both drivers here read the chip into fixed buffers, and a large
    /// window lets the access point send bursts the chip hands over as one transfer: 26 KiB through the
    /// VisionFive's AIC8800 (which now reads its whole queue) and superframes of 4.7 to 14 KB through the Pi 4's
    /// CYW43455, whose driver reads at most 4 KiB - so the rest stayed unread, the radio stopped, and after a
    /// `godspeed fetch` even `ping` failed (2026-10-19). Both drivers now read into a 64 KiB region (the
    /// CYW43455's `ctrl::RX_REGION`, the AIC8800's `aic::RX_REGION`), and a 7,232-byte superframe came through
    /// whole on the Pi 4, so the limit is that region rather than the 8 KiB that came before it.
    pub fn small_window(&mut self, most: usize) {
        self.rcv_limit = most;
    }

    /// The send arena's size: the region, or the small arena.
    fn snd_cap(&self) -> usize {
        match &self.snd_big { Some(r) => r.len().min(SND_BIG), None => SND_SMALL }
    }

    fn snd_arena(&self) -> &[u8] {
        let cap = self.snd_cap();
        match &self.snd_big { Some(r) => &r.bytes()[..cap], None => &self.snd_small[..] }
    }

    fn snd_arena_mut(&mut self) -> &mut [u8] {
        let cap = self.snd_cap();
        match &mut self.snd_big { Some(r) => &mut r.bytes_mut()[..cap], None => &mut self.snd_small[..] }
    }

    /// Copy out the buffered bytes from `off` on, as many as `out` holds: the caller keeps inside `snd_len`.
    fn snd_copy(&self, off: usize, out: &mut [u8]) {
        let cap = self.snd_cap();
        let at = (self.snd_head + off) % cap;
        let first = out.len().min(cap - at);
        let n = out.len();
        let ring = self.snd_arena();
        out[..first].copy_from_slice(&ring[at..at + first]);
        out[first..].copy_from_slice(&ring[..n - first]);
    }

    /// Buffer up to `n` more bytes, as far as there is room: `fill` is given where they go, in one piece or two, and how far into the `n` that piece begins. A
    /// piece it does not fill is not counted, nor what follows it. How many were taken.
    fn snd_push(&mut self, n: usize, mut fill: impl FnMut(usize, &mut [u8]) -> bool) -> usize {
        let cap = self.snd_cap();
        let n = n.min(self.snd_room());
        let at = (self.snd_head + self.snd_len) % cap;
        let first = n.min(cap - at);
        let ring = self.snd_arena_mut();
        let took = if first > 0 && !fill(0, &mut ring[at..at + first]) { 0 }
            else if n > first && !fill(first, &mut ring[..n - first]) { first }
            else { n };
        self.snd_len += took;
        took
    }

    /// The front `n` bytes are acknowledged.
    fn snd_drop(&mut self, n: usize) {
        self.snd_head = (self.snd_head + n) % self.snd_cap();
        self.snd_len -= n;
    }

    /// Whether `poll_one` has new data it may send now: some not yet sent, inside both the peer's window and
    /// `cwnd`. What a writer keeps polling for (`COP_SEND`), so what it wrote goes out at once.
    pub fn can_send(&self) -> bool {
        if !matches!(self.state, State::Established | State::CloseWait) { return false; }
        let sent_off = self.snd_nxt.wrapping_sub(self.snd_una) as usize;
        (sent_off < self.snd_len && self.allowed() > 0) || self.lost_piece().is_some()
    }

    /// How much is on its way, for the congestion window: what is lost or held by the peer is not.
    fn on_its_way(&self) -> usize { self.resend.on_its_way(self.snd_una, self.snd_nxt) as usize }

    /// How much new data BOTH windows let go now. `snd_wnd` is what the receiver can hold; `cwnd` is what the path has been shown to
    /// carry.
    fn allowed(&self) -> usize {
        let sent = self.snd_nxt.wrapping_sub(self.snd_una) as usize;
        (self.snd_wnd as usize).saturating_sub(sent).min((self.cwnd as usize).saturating_sub(self.on_its_way()))
    }

    /// The next piece to send again, if the congestion window lets it go: with nothing on its way one always may.
    fn lost_piece(&self) -> Option<(u32, usize)> {
        let (at, n) = self.resend.piece(self.snd_una.wrapping_add(self.snd_len as u32), self.smss() as u32)?;
        let out = self.on_its_way();
        (out == 0 || self.fast_retx || out + n as usize <= self.cwnd as usize).then_some((at, n as usize))
    }

    /// Whether written data is waiting that has not been sent, whether or not the windows let it go now.
    pub fn has_unsent(&self) -> bool {
        matches!(self.state, State::Established | State::CloseWait)
            && (self.snd_nxt.wrapping_sub(self.snd_una) as usize) < self.snd_len
    }

    /// Free space in the send arena: how much the next write can take.
    pub fn snd_room(&self) -> usize { self.snd_cap() - self.snd_len }

    /// Whether there is room enough to take in `n` bytes now: for all of them, or for a quarter of what the arena holds. Taking a
    /// little at a time would make many requests of one.
    pub fn takes(&self, n: usize) -> bool { self.snd_room() >= n.min(self.snd_cap() / 4) }

    fn rcv_ring(&mut self) -> &mut [u8] {
        let cap = self.rcv_cap();
        match &mut self.rcv_big { Some(r) => &mut r.bytes_mut()[..cap], None => &mut self.rcv_small[..] }
    }

    /// Free space in the receive arena, in bytes. THIS IS THE ADVERTISED WINDOW - see the module header.
    pub fn window(&self) -> u32 { (self.rcv_cap() - self.rcv_len) as u32 }

    /// The shift our SYN offers: the smallest that fits this arena's free space in the 16-bit field.
    fn our_ws(&self) -> u8 {
        let mut shift = 0u8;
        while (self.rcv_cap() >> shift) > 0xffff && shift < WS_MAX { shift += 1; }
        shift
    }

    /// The most the window field can tell the peer now, in bytes: the free space as the field can carry it.
    /// Less than [`window`](Conn::window) when the arena is larger than the field reaches - with no scaling,
    /// 64 KiB of a 256 KiB arena.
    fn advertisable(&self) -> u32 {
        ((self.window() >> self.rcv_shift).min(0xffff)) << self.rcv_shift
    }

    /// The window field to send, and recorded as what the peer was told. On a SYN the field is never scaled
    /// (RFC 7323 2.2); after it, it is the free space shifted by ours, rounded DOWN so we never offer room
    /// we do not have.
    fn adv(&mut self, syn: bool) -> u16 {
        // Every segment that tells the window acknowledges too, so nothing received is owed one any more.
        self.ack_owed = 0;
        let w = self.window();
        let (field, told) = if syn {
            let f = w.min(0xffff);
            (f as u16, f)
        } else {
            let f = (w >> self.rcv_shift).min(0xffff);
            (f as u16, f << self.rcv_shift)
        };
        self.last_adv = told;
        field
    }

    /// The peer's window, in bytes, from a segment's field: shifted by its scale, except on a SYN.
    fn peer_window(&self, field: u16, syn: bool) -> u32 {
        if syn { field as u32 } else { (field as u32) << self.snd_shift }
    }

    /// Write bytes `off` past the ring's end without counting them as received: an out-of-order segment's
    /// place, or (at 0) the next in-order bytes. How many fitted in the free space.
    fn rcv_place(&mut self, off: usize, data: &[u8]) -> usize {
        let cap = self.rcv_cap();
        let free = cap - self.rcv_len;
        if off >= free { return 0; }
        let n = data.len().min(free - off);
        let at = (self.rcv_head + self.rcv_len + off) % cap;
        let first = n.min(cap - at);
        let ring = self.rcv_ring();
        ring[at..at + first].copy_from_slice(&data[..first]);
        ring[..n - first].copy_from_slice(&data[first..n]);
        n
    }

    /// Take bytes from the ring's front; how many.
    fn rcv_pop(&mut self, out: &mut [u8]) -> usize {
        let cap = self.rcv_cap();
        let n = out.len().min(self.rcv_len);
        let head = self.rcv_head;
        let first = n.min(cap - head);
        let ring = self.rcv_ring();
        out[..first].copy_from_slice(&ring[head..head + first]);
        out[first..n].copy_from_slice(&ring[..n - first]);
        // The head moves on and never jumps back: an out-of-order segment was placed relative to it.
        self.rcv_head = (head + n) % cap;
        self.rcv_len -= n;
        n
    }

    /// Bytes the client has sent that the peer has not acknowledged.
    pub fn unacked(&self) -> usize { self.snd_len }
    /// Bytes received and waiting to be read.
    pub fn readable(&self) -> usize { self.rcv_len }
    /// Finished and its slot can go back: closed by the protocol, owned, and with nothing left that its client
    /// will read - nothing unread, or a client that has closed it and so will read nothing more.
    pub fn reapable(&self) -> bool {
        self.rid != 0 && self.state == State::Closed && (self.rcv_len == 0 || self.reader_gone)
    }
    /// Total payload bytes handed to the peer and acknowledged.
    pub fn bytes_acked(&self) -> u32 { self.snd_una.wrapping_sub(self.iss).saturating_sub(1) }

    /// RFC 6298 §2: fold one RTT sample into the smoothed estimate and recompute the RTO.
    fn rtt_sample(&mut self, r_ms: u64) {
        if self.srtt_ms == 0 {
            self.srtt_ms = r_ms;
            self.rttvar_ms = r_ms / 2;
        } else {
            let diff = if self.srtt_ms > r_ms { self.srtt_ms - r_ms } else { r_ms - self.srtt_ms };
            // rttvar = 3/4 rttvar + 1/4 |srtt - r|   ;   srtt = 7/8 srtt + 1/8 r
            self.rttvar_ms = (3 * self.rttvar_ms + diff) / 4;
            self.srtt_ms = (7 * self.srtt_ms + r_ms) / 8;
        }
        self.rto_ms = (self.srtt_ms + 4 * self.rttvar_ms).clamp(RTO_MIN_MS, RTO_MAX_MS);
    }
}

// ── A parsed segment ───────────────────────────────────────────────────────────────────────────

pub struct Seg<'a> {
    pub src_ip: [u8; 4],
    pub dst_ip: [u8; 4],
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub wnd: u16,
    /// The peer's maximum segment size, when this is a SYN that carried the option. `None` on every
    /// other segment, and on a SYN that offered nothing - which RFC 1122 says to read as 536.
    pub mss: Option<u16>,
    /// The peer's window-scale shift, when this is a SYN that carried the option (RFC 7323), at most 14.
    pub ws: Option<u8>,
    /// A SYN whose sender takes word of what is held past a hole; and, on any other segment, that word: up to four ranges (RFC 2018).
    pub sack_ok: bool,
    pub sacks: [(u32, u32); 4],
    pub payload: &'a [u8],
}

fn be16(b: &[u8]) -> u16 { ((b[0] as u16) << 8) | b[1] as u16 }
fn be32(b: &[u8]) -> u32 {
    ((b[0] as u32) << 24) | ((b[1] as u32) << 16) | ((b[2] as u32) << 8) | b[3] as u32
}

/// Parse an Ethernet frame as IPv4/TCP, or `None` if it is anything else.
///
/// Every length is checked against the frame actually received rather than against the header's own
/// claim, because the header is written by whoever is on the other end of the cable. A stack that
/// trusts a remote length field is one malformed packet away from reading someone else's memory.
pub fn parse(f: &[u8]) -> Option<Seg<'_>> {
    if f.len() < HDR { return None; }
    if f[12] != 0x08 || f[13] != 0x00 { return None; }          // not IPv4
    let ihl = ((f[ETH_LEN] & 0x0f) as usize) * 4;
    if ihl < IP_LEN || f.len() < ETH_LEN + ihl + TCP_LEN { return None; }
    if f[ETH_LEN + 9] != IP_PROTO_TCP { return None; }

    let ip_total = be16(&f[ETH_LEN + 2..ETH_LEN + 4]) as usize;
    // The IP total length may be SHORTER than the frame (Ethernet pads to 60 bytes), and a hostile
    // one may claim to be longer. Take the smaller, always.
    let ip_end = (ETH_LEN + ip_total).min(f.len());
    let t = ETH_LEN + ihl;
    if ip_end < t + TCP_LEN { return None; }

    let doff = ((f[t + 12] >> 4) as usize) * 4;
    if doff < TCP_LEN || t + doff > ip_end { return None; }
    // The peer's maximum segment size, if it offered one, its window scale, and whether it takes SACK: only ever present on a SYN, so
    // only ever looked for there. On an ordinary segment the one option read is SACK itself.
    let opts = &f[t + TCP_LEN..t + doff];
    let syn = f[t + 13] & SYN != 0;
    let (mss, ws) = if syn { (parse_mss(opts), parse_ws(opts)) } else { (None, None) };
    let sack_ok = syn && find_opt(opts, 4, 2).is_some();
    let sacks = if syn { [(0, 0); 4] } else { parse_sacks(opts) };

    let mut src_ip = [0u8; 4]; src_ip.copy_from_slice(&f[ETH_LEN + 12..ETH_LEN + 16]);
    let mut dst_ip = [0u8; 4]; dst_ip.copy_from_slice(&f[ETH_LEN + 16..ETH_LEN + 20]);

    Some(Seg {
        src_ip, dst_ip,
        src_port: be16(&f[t..t + 2]),
        dst_port: be16(&f[t + 2..t + 4]),
        seq: be32(&f[t + 4..t + 8]),
        ack: be32(&f[t + 8..t + 12]),
        flags: f[t + 13],
        wnd: be16(&f[t + 14..t + 16]),
        mss, ws, sack_ok, sacks,
        payload: &f[t + doff..ip_end],
    })
}

/// Whether a frame `parse` accepted carries a correct IPv4 header checksum AND a correct TCP checksum.
///
/// Until 2026-10-20 neither was checked on the way in, so a segment damaged between the wire and this
/// task was taken as data: TCP acknowledged it, the peer never resent it, and the damage surfaced only
/// above, as a TLS record that would not decrypt (seen on the Wyse, `backlog/93`). Dropping it instead leaves the
/// sender's retransmission to repair it, which is what the checksum is for. The lengths are the ones
/// `parse` already checked; a header claiming more bytes than arrived fails here, as it should.
/// `None` is a sound segment; `Some` names which check it failed, for the log line.
fn checksum_fault(f: &[u8]) -> Option<&'static str> {
    let ihl = ((f[ETH_LEN] & 0x0f) as usize) * 4;
    if super::checksum(&f[ETH_LEN..ETH_LEN + ihl]) != 0 { return Some("the IP header checksum is wrong"); }
    let ip_total = be16(&f[ETH_LEN + 2..ETH_LEN + 4]) as usize;
    if ip_total < ihl || ETH_LEN + ip_total > f.len() { return Some("the IP length is more than arrived"); }
    let mut src = [0u8; 4]; src.copy_from_slice(&f[ETH_LEN + 12..ETH_LEN + 16]);
    let mut dst = [0u8; 4]; dst.copy_from_slice(&f[ETH_LEN + 16..ETH_LEN + 20]);
    if tcp_checksum(&src, &dst, &f[ETH_LEN + ihl..ETH_LEN + ip_total]) != 0 { return Some("the TCP checksum is wrong"); }
    None
}

/// The IPv4 flags-and-offset word when the datagram is a FRAGMENT (more to follow, or an offset), else
/// `None`. This stack does not reassemble: `parse` reads the first fragment's leading bytes as a whole
/// segment, which before the checksum check was taken as truncated data. Told apart from damage so the
/// log says which it is (`backlog/93` item 11).
fn fragment_word(f: &[u8]) -> Option<u16> {
    let w = be16(&f[ETH_LEN + 6..ETH_LEN + 8]);
    if w & 0x3fff != 0 { Some(w) } else { None }
}

/// Up to six differing bytes, as `offset:damaged/intact` in hex, for `Tcp::compare_resend`.
struct DiffList<'a>(&'a [(usize, u8, u8)]);
impl core::fmt::Display for DiffList<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, (o, b, g)) in self.0.iter().enumerate() {
            if i > 0 { f.write_str(" ")?; }
            write!(f, "{:#x}:{:02x}/{:02x}", o, b, g)?;
        }
        Ok(())
    }
}

/// The TCP checksum: one's-complement sum over the pseudo-header, the TCP header and the payload
/// (RFC 793 §3.1). The pseudo-header is why this cannot reuse the plain IP `checksum` in `main.rs`:
/// it covers addresses that are not inside the segment, which is precisely what makes a TCP segment
/// undeliverable to the wrong host even if its own header survives intact.
fn tcp_checksum(src: &[u8; 4], dst: &[u8; 4], tcp: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut add16 = |v: u16| { sum = sum.wrapping_add(v as u32); };

    add16(be16(&src[0..2])); add16(be16(&src[2..4]));
    add16(be16(&dst[0..2])); add16(be16(&dst[2..4]));
    add16(IP_PROTO_TCP as u16);
    add16(tcp.len() as u16);

    let mut i = 0;
    while i + 1 < tcp.len() { add16(be16(&tcp[i..i + 2])); i += 2; }
    if i < tcp.len() { add16((tcp[i] as u16) << 8); }            // odd tail, padded with zero

    while (sum >> 16) != 0 { sum = (sum & 0xffff) + (sum >> 16); }
    !(sum as u16)
}

/// Read a maximum-segment-size option out of a SYN's option field, if one is there.
///
/// Walks the list properly rather than looking at the first four bytes, because the option that
/// matters is not guaranteed to be first and rarely is: Linux leads with MSS, Windows does too, but
/// a peer is entitled to put a No-Operation or a window-scale option ahead of it. A malformed list
/// stops the walk instead of being interpreted - a length byte of 0 or 1 would otherwise loop
/// forever on a frame a hostile peer controls entirely (Commandment V).
fn parse_mss(opts: &[u8]) -> Option<u16> {
    let v = find_opt(opts, 2, 4)?;
    Some(((v[0] as u16) << 8) | v[1] as u16)
}

/// Read a window-scale option (RFC 7323 2.2) out of a SYN's option field. A shift above 14 is read as 14,
/// as 2.3 says.
fn parse_ws(opts: &[u8]) -> Option<u8> {
    find_opt(opts, 3, 3).map(|v| v[0].min(WS_MAX))
}

/// The ranges a SACK option tells, `(0, 0)` for each it does not.
fn parse_sacks(opts: &[u8]) -> [(u32, u32); 4] {
    let mut out = [(0, 0); 4];
    if let Some(v) = (1..=4).rev().find_map(|n| find_opt(opts, 5, 2 + 8 * n)) {
        for (o, b) in out.iter_mut().zip(v.chunks_exact(8)) { *o = (be32(&b[..4]), be32(&b[4..])); }
    }
    out
}

/// The value bytes of the option `kind` of length `len`, walking the list as `parse_mss` describes.
fn find_opt(opts: &[u8], want: u8, want_len: usize) -> Option<&[u8]> {
    let mut i = 0;
    while i < opts.len() {
        match opts[i] {
            0 => return None,                       // End of Option List
            1 => i += 1,                            // No-Operation, one byte, no length
            kind => {
                if i + 1 >= opts.len() { return None; }
                let len = opts[i + 1] as usize;
                if len < 2 || i + len > opts.len() { return None; }
                if kind == want && len == want_len {
                    return Some(&opts[i + 2..i + len]);
                }
                i += len;
            }
        }
    }
    None
}

/// Build one Ethernet/IPv4/TCP frame into `out`, returning its length.
///
/// Returns 0 rather than panicking if the payload cannot fit, so a caller that miscounts loses a
/// segment instead of taking down the service (Commandment V: nothing above the kernel halts the
/// machine, including by panic).
#[allow(clippy::too_many_arguments)]
pub fn emit(out: &mut [u8], peer_mac: &[u8; 6], our_mac: &[u8; 6], our_ip: &[u8; 4],
            dst_ip: &[u8; 4], src_port: u16, dst_port: u16,
            seq: u32, ack: u32, flags: u8, wnd: u16, payload: &[u8]) -> usize {
    emit_opts(out, peer_mac, our_mac, our_ip, dst_ip, src_port, dst_port, seq, ack, flags, wnd, &syn_opts(flags, None, false), payload)
}

/// The options of a segment, filled to a word: how many bytes of them count.
struct Opts([u8; 40], usize);

/// A SYN's options. Announcing our maximum segment size is not a nicety: a peer that receives no option must assume 536 (RFC 1122
/// 4.2.2.6), so a stack that stays silent is asking every peer on the internet to talk to it in 536-byte pieces. We were silent.
/// Then a window scale when `ws` says one, and with `sack` that we take word of what the peer holds past a hole.
fn syn_opts(flags: u8, ws: Option<u8>, sack: bool) -> Opts {
    let mut o = Opts([0; 40], 0);
    if flags & SYN == 0 { return o; }
    let mut put = |b: [u8; 4]| { o.0[o.1..o.1 + 4].copy_from_slice(&b); o.1 += 4; };
    put([2, 4, (MSS >> 8) as u8, MSS as u8]);
    if let Some(shift) = ws { put([1, 3, 3, shift]); }     // a No-Operation first, to a word boundary
    if sack { put([1, 1, 4, 2]); }
    o
}

/// [`emit`], with the options given.
#[allow(clippy::too_many_arguments)]
fn emit_opts(out: &mut [u8], peer_mac: &[u8; 6], our_mac: &[u8; 6], our_ip: &[u8; 4],
           dst_ip: &[u8; 4], src_port: u16, dst_port: u16,
           seq: u32, ack: u32, flags: u8, wnd: u16, opts: &Opts, payload: &[u8]) -> usize {
    let opt_len = opts.1;
    let total = HDR + opt_len + payload.len();
    if total > out.len() || payload.len() > MSS { return 0; }
    for b in out[..total].iter_mut() { *b = 0; }

    out[0..6].copy_from_slice(peer_mac);
    out[6..12].copy_from_slice(our_mac);
    out[12] = 0x08; out[13] = 0x00;

    let ip = ETH_LEN;
    out[ip] = 0x45;                                              // IPv4, 20-byte header
    let ip_total = (IP_LEN + TCP_LEN + opt_len + payload.len()) as u16;
    out[ip + 2] = (ip_total >> 8) as u8; out[ip + 3] = ip_total as u8;
    // IP IDENTIFICATION AND FLAGS, MATCHED TO THE FRAME THAT DEMONSTRABLY WORKS ON A REAL LAN.
    //
    // This used to send identification 0 with the Don't Fragment bit set. Both are legal - RFC 6864
    // explicitly allows a zero id when DF is set - and QEMU never cared. On a Raspberry Pi 2 behind a
    // consumer router, a SYN built that way never reached a host on the same subnet, while `ping` to
    // that same host worked: and `ping` sends identification 1 with DF CLEAR, through the same
    // gateway MAC, from the same source, over the same driver.
    //
    // Verified from the capture rather than assumed: our TCP checksums, IP header checksums and runt
    // padding are all correct, so the header fields were the only difference left. Matching the
    // working frame is an evidence-led change, not a cargo-culted one - but it is a HYPOTHESIS about
    // that router's behaviour, and if it turns out not to be the cause this comment should say so
    // rather than be quietly deleted.
    // Derived, not threaded: the sequence number already varies per segment, so mixing it with the
    // source port gives a non-zero, changing identification without a counter to carry through ten
    // call sites. The field only has to differ between packets that could be fragments of each other.
    let ip_id = (seq as u16) ^ src_port ^ 0x1000;
    out[ip + 4] = (ip_id >> 8) as u8; out[ip + 5] = ip_id as u8;
    out[ip + 8] = 64;                                            // TTL
    out[ip + 9] = IP_PROTO_TCP;
    out[ip + 12..ip + 16].copy_from_slice(our_ip);
    out[ip + 16..ip + 20].copy_from_slice(dst_ip);
    let ipck = super::checksum(&out[ip..ip + IP_LEN]);
    out[ip + 10] = (ipck >> 8) as u8; out[ip + 11] = ipck as u8;

    let t = ip + IP_LEN;
    out[t] = (src_port >> 8) as u8; out[t + 1] = src_port as u8;
    out[t + 2] = (dst_port >> 8) as u8; out[t + 3] = dst_port as u8;
    out[t + 4] = (seq >> 24) as u8; out[t + 5] = (seq >> 16) as u8;
    out[t + 6] = (seq >> 8) as u8;  out[t + 7] = seq as u8;
    out[t + 8] = (ack >> 24) as u8; out[t + 9] = (ack >> 16) as u8;
    out[t + 10] = (ack >> 8) as u8; out[t + 11] = ack as u8;
    // Data offset in 32-BIT WORDS, so the option's four bytes are one word: 5 without, 6 with.
    out[t + 12] = (((TCP_LEN + opt_len) / 4) as u8) << 4;
    out[t + 13] = flags;
    out[t + 14] = (wnd >> 8) as u8; out[t + 15] = wnd as u8;
    out[t + TCP_LEN..t + TCP_LEN + opt_len].copy_from_slice(&opts.0[..opt_len]);
    out[t + TCP_LEN + opt_len..total].copy_from_slice(payload);

    let ck = tcp_checksum(our_ip, dst_ip, &out[t..total]);
    out[t + 16] = (ck >> 8) as u8; out[t + 17] = ck as u8;
    total
}

// ── The connection table and the state machine ─────────────────────────────────────────────────

/// A port this machine answers on.
///
/// **Deliberately not a `Conn`.** BSD gives a listener a full socket and so does most of the
/// literature, but a `Conn` here carries a 2 KiB send arena, a 2 KiB receive arena and four
/// out-of-order slots - about ten kilobytes that a listener never touches, on a service whose entry
/// frame is already a third of its stack. A listener needs a port and an owner, so that is what it
/// is: ten bytes, and `MAX_CONNS` stays available for actual connections.
#[derive(Clone, Copy)]
pub struct Listener {
    /// The port being answered on. 0 = this slot is free.
    pub port: u16,
    /// The capability this listener was minted as, so its owner can be found and so closing it is
    /// an ordinary revoke.
    pub rid: u64,
}

impl Listener {
    pub const fn free() -> Self { Listener { port: 0, rid: 0 } }
}

/// How many ports can be listened on at once. Two, as `MAX_CONNS` was until 2026-12-21: the table grew to hold a
/// connection abandoned by a program ended with `q` beside a whole run, not because more ports are listened
/// on, and each listener is checked on every inbound segment that matches no connection.
pub const MAX_LISTEN: usize = 2;

/// Everything TCP owns. Passed by `&mut` from `service_main` rather than living in a static, because
/// a service may hold no unowned global mutable state (Commandment VI, and `VI-static-mut` enforces
/// it). That also makes the footprint honest: this struct IS the memory cost of TCP here.
pub struct Tcp {
    pub conns: [Conn; MAX_CONNS],
    /// Ports this machine answers on. See `Listener`.
    pub listeners: [Listener; MAX_LISTEN],
    /// The driver's last answer had frames in it, so there may be more: no timer is judged before they are read.
    pub more_to_read: bool,
    /// The counter when a frame for this machine last came, 0 before the first: somebody is talking to it.
    pub heard: u64,
    /// Ephemeral port allocator. Starts high to stay clear of anything well known.
    next_port: u16,
    /// Cycles per millisecond, or 0 when the clock is not calibrated. `backlog/not_required/27`: a deadline built
    /// from an uncalibrated clock collapses to now, so this is read ONCE, explicitly, and its absence
    /// is reported rather than silently turned into a plausible number.
    cyc_per_ms: u64,
    /// Monotonic base, so `now_ms` counts from service start and cannot be confused with wall time.
    base_tsc: u64,
    /// Said once, when a clock is missing, so the operator learns why timers are inert.
    warned_no_clock: bool,
    /// How far the LAST transaction got, kept after its slot is released. A connection that never
    /// left `SynSent` and one that reached `Established` and was answered with nothing are the same
    /// empty reply to a client and completely different faults to diagnose.
    pub last_state: State,
    pub last_retx: u8,
    /// Frames the poll step built that the driver would not accept inside `POLL_TX_MS`.
    ///
    /// A number rather than only a log line, because the log line is said once and this is the
    /// figure the deadline should be chosen from. Zero on a board whose driver keeps up.
    pub poll_tx_slow: u32,
    /// Frames handed to `on_frame` during the last transaction, and how many of those it RECOGNISED
    /// as a segment for one of our connections. The gap between the two is the whole diagnosis when a
    /// connection stalls: frames arriving but none matching means the peer is talking to a
    /// four-tuple we do not have.
    pub stat_seen: u16,
    pub stat_matched: u16,
    /// Frames this table asked to be TRANSMITTED. If a connection reaches Established and this is
    /// still only the SYN count, the acknowledgement was never built - which is a different fault
    /// from one that was built and lost.
    pub stat_sent: u16,
    /// Segments for this machine dropped because a checksum was wrong (`checksum_fault`), since the table
    /// was made. Each is one the peer resends; logged at the first eight and every 64th.
    pub bad_checksum: u32,
    /// IPv4 fragments of a TCP segment for this machine, dropped because this stack does not reassemble
    /// (`fragment_word`), since the table was made; logged at the first eight and every 64th.
    pub fragments: u32,
    /// The payload of the last segment dropped for a wrong TCP checksum, kept so that when the sender's
    /// resend of it arrives intact the two are compared byte by byte (`compare_resend`): where the
    /// damage sits says where it was made (`backlog/93` item 11). One page, asked for at the first such
    /// drop; `damaged_len` 0 means nothing is held.
    damaged: Option<godspeed::memory::Region>,
    damaged_len: usize,
    damaged_seq: u32,
    damaged_from: ([u8; 4], u16),
    /// Where the kept payload began in its frame, which is where it began in the driver's receive buffer.
    damaged_at: usize,
    /// The drop's number (`bad_checksum` then), so the comparison names the line it answers.
    damaged_n: u32,
    /// One character per frame this transaction handed to the driver, in order, so the log can show
    /// WHICH frames were built rather than only how many.
    ///
    ///   S/A/F/D  a SYN, a bare acknowledgement, a FIN, or a segment carrying data
    ///   lower case   the same frame, where `nic_req` did NOT come back with a reply
    ///
    /// The distinction is the whole point: a stack that builds an acknowledgement and a stack whose
    /// acknowledgement never leaves look identical in a count, and they are different bugs.
    pub tx_log: [u8; 24],
    pub tx_n: usize,
    /// Where this service's time went while a connection was read (`Spent`), said when it is released.
    pub spent: Spent,
    /// A peer's connection was refused because the table was full, and nobody has looked for a slot since
    /// ([`Tcp::wants_room`]); and when it was last looked for, in this table's milliseconds.
    refused: bool,
    looked_ms: u64,
}

/// How a connection's sending went, for the line said when it ends: what tells a sender held back by losses from one whose window
/// grew too slowly. Counted, never acted on.
#[derive(Clone, Copy, Default)]
pub struct Sending {
    /// Acknowledgements of new data, and the bytes they covered.
    pub acks: u32,
    pub bytes: u64,
    /// The widest the congestion window was.
    pub widest: u32,
    /// Losses the peer's repeated acknowledgements told of, and those only the timer did.
    pub told: u32,
    pub timed_out: u32,
    /// Segments sent again.
    pub again: u32,
    /// Of those, how many the peer says it had already (D-SACK, RFC 2883); and how often that, or none being needed, took a slowing down back.
    pub twice: u32,
    pub undone: u32,
}

/// Where `net-stack`'s time goes while a connection is being read, in counter ticks, from its first read
/// to its release (`backlog/93` item 12). The polls are the service's, not one connection's: with two
/// connections open, a poll for either is counted, and the report is said when either is released. The
/// release comes about 2 s after the last read (the close and TIME_WAIT), and that time is in the report's
/// "waiting to be asked". A read of 4 KiB costs a download 250 to 550 us on the T630, where
/// a round trip and a 4 KiB copy should cost about 62 (BP1, BP9); this says which part of this service
/// holds the rest. The parts do not overlap: a read's own time leaves out the polls it ran, which are
/// counted with the polls.
#[derive(Clone, Copy, Default)]
pub struct Spent {
    /// When the first read began, or 0 before it: nothing is counted until then.
    pub since: u64,
    /// Reads answered, the bytes they carried, and the time answering them, the polls they ran left out.
    pub reads: u32,
    pub read_bytes: u64,
    pub read_ticks: u64,
    /// Polls run inside reads (`RECV_DRAIN_MS`), and reads that were served from the stash.
    pub read_polls: u32,
    pub stashed: u32,
    /// Poll steps, and all the time in them.
    pub polls: u32,
    pub poll_ticks: u64,
    /// Of the polls: asks of the driver for frames, the round trips, the frames they brought, and asks that
    /// brought none.
    pub drains: u32,
    pub drain_ticks: u64,
    pub frames: u32,
    pub empty: u32,
    /// Of the polls: frames handed to the driver to send, and the round trips.
    pub sends: u32,
    pub send_ticks: u64,
    /// The data segments that came, by where they fell: the next in sequence, ahead of a gap (something
    /// before them was lost or is late) inside the window and past it, and already had (a retransmission
    /// of what arrived). Counted, never acted on: they tell a slow sender from a lossy path.
    pub seg_next: u32,
    pub seg_ahead: u32,
    pub seg_past: u32,
    pub seg_old: u32,
    /// Gaps that opened and closed, the time the data waited behind them in all, and the longest: the
    /// time a lost segment cost before its retransmission came.
    pub gaps: u32,
    pub gap_ms: u64,
    pub gap_max_ms: u64,
    /// The window a data segment found when it came: how many came while the window we offered was under
    /// two segments, and the most unread data the arena held. A window that is often nearly shut with the
    /// arena full means the client's reads are the limit; one that stays open means the window's size is
    /// not (backlog/fixed/136, step 1). The connection's smoothed round trip, taken when it was released, is beside them:
    /// a window a round trip is the most a download can move.
    pub win_low: u32,
    pub unread_max: u32,
    pub srtt_ms: u64,
}

impl Tcp {
    pub fn new(tsc_hz: u64, now_tsc: u64) -> Self {
        Tcp {
            conns: [const { Conn::free() }; MAX_CONNS],
            listeners: [Listener::free(); MAX_LISTEN],
            more_to_read: false,
            heard: 0,
            next_port: PORT_FIRST + (now_tsc % PORT_SPAN as u64) as u16,
            cyc_per_ms: tsc_hz / 1000,
            base_tsc: now_tsc,
            warned_no_clock: false,
            last_state: State::Closed,
            last_retx: 0,
            poll_tx_slow: 0,
            stat_seen: 0, stat_matched: 0, stat_sent: 0, bad_checksum: 0, fragments: 0,
            damaged: None, damaged_len: 0, damaged_seq: 0, damaged_from: ([0; 4], 0), damaged_at: 0, damaged_n: 0,
            tx_log: [0u8; 24], tx_n: 0,
            refused: false, looked_ms: 0,
            spent: Spent { since: 0, reads: 0, read_bytes: 0, read_ticks: 0, read_polls: 0, stashed: 0, polls: 0,
                           poll_ticks: 0, drains: 0, drain_ticks: 0, frames: 0, empty: 0, sends: 0, send_ticks: 0,
                           seg_next: 0, seg_ahead: 0, seg_past: 0, seg_old: 0, gaps: 0, gap_ms: 0, gap_max_ms: 0,
                           win_low: 0, unread_max: 0, srtt_ms: 0 },
        }
    }

    /// Start this table again from nothing, as `Tcp::new` would, in its own frame. The self-test runs its
    /// sections one after another on ONE table through this, rather than a fresh `Tcp::new` each: every table
    /// is `MAX_CONNS` connections of about 10 KiB, the compiler gave each its own place in the self-test's
    /// frame, and that frame sits on `service_main`'s. With four connections the two came to 320 KiB of a
    /// 256 KiB stack (backlog/fixed/136).
    #[inline(never)]
    pub fn reset(&mut self, tsc_hz: u64, now_tsc: u64) {
        *self = Tcp::new(tsc_hz, now_tsc);
    }

    /// Milliseconds since this table was created, or `None` when there is no usable clock.
    ///
    /// `None` rather than 0: a zero here would make every deadline appear permanently due, which is
    /// the same silent-plausible-value defect `backlog/not_required/27` records one layer down.
    pub fn now_ms(&self, ctx: &ServiceContext) -> Option<u64> {
        if self.cyc_per_ms == 0 { return None; }
        Some(godspeed::driver::wait::ticks(ctx).wrapping_sub(self.base_tsc) / self.cyc_per_ms)
    }

    pub fn have_clock(&self) -> bool { self.cyc_per_ms != 0 }

    /// Keep a damaged segment's payload until its resend arrives (`damaged`). A page is asked for once;
    /// if none is given, nothing is kept and the comparison is simply never made.
    fn keep_damaged(&mut self, ctx: &ServiceContext, f: &[u8], seg: &Seg<'_>, n: u32) {
        if self.damaged.is_none() {
            self.damaged = godspeed::memory::Region::alloc(ctx, 4096).ok();
        }
        let Some(r) = self.damaged.as_mut() else { return };
        let len = seg.payload.len().min(r.len());
        r.bytes_mut()[..len].copy_from_slice(&seg.payload[..len]);
        self.damaged_len = len;
        self.damaged_seq = seg.seq;
        self.damaged_from = (seg.src_ip, seg.src_port);
        self.damaged_at = (seg.payload.as_ptr() as usize).wrapping_sub(f.as_ptr() as usize);
        self.damaged_n = n;
    }

    /// The resend of the kept segment arrived intact: say which bytes differ, at which offsets, and how
    /// many bits, then let the copy go. Offsets are in the payload; add `frame at` for the driver's
    /// buffer. Up to six differing bytes are listed as `offset:damaged/intact`.
    fn compare_resend(&mut self, ctx: &ServiceContext, good: &[u8]) {
        let Some(r) = self.damaged.as_ref() else { self.damaged_len = 0; return };
        let bad = &r.bytes()[..self.damaged_len];
        let len = bad.len().min(good.len());
        let (mut diffs, mut bits, mut first, mut last) = (0usize, 0u32, usize::MAX, 0usize);
        let mut shown = [(0usize, 0u8, 0u8); 6];
        for i in 0..len {
            if bad[i] != good[i] {
                if diffs < shown.len() { shown[diffs] = (i, bad[i], good[i]); }
                diffs += 1;
                bits += (bad[i] ^ good[i]).count_ones();
                if first == usize::MAX { first = i; }
                last = i;
            }
        }
        if diffs == 0 {
            ctx.log_fmt(format_args!(
                "net-stack: the resend of damaged segment #{} arrived intact and its first {} payload bytes match the damaged copy - the damage was outside them (lengths {} and {}), frame at {}",
                self.damaged_n, len, bad.len(), good.len(), self.damaged_at));
        } else {
            let k = diffs.min(shown.len());
            let mut list = [(0usize, 0u8, 0u8); 6];
            list[..k].copy_from_slice(&shown[..k]);
            ctx.log_fmt(format_args!(
                "net-stack: the resend of damaged segment #{} arrived intact - {} of {} payload bytes differ, {} bits, offsets {}..{} (frame at {}); {}",
                self.damaged_n, diffs, len, bits, first, last, self.damaged_at, DiffList(&list[..k])));
        }
        self.damaged_len = 0;
    }

    /// Give every slot its large receive arena ([`RCV_BIG`]) and its large send arena ([`SND_BIG`]), each
    /// asked of the kernel once. How many slots got each: a slot that did not keeps the small arena and works,
    /// slower, and the caller says so (26.7). `spare` is a region already asked for (the self-test's), used
    /// first.
    pub fn give_buffers(&mut self, ctx: &ServiceContext, mut spare: Option<godspeed::memory::Region>) -> (usize, usize) {
        let mut given = 0usize;
        let mut snd_given = 0usize;
        for c in self.conns.iter_mut() {
            if c.rcv_big.is_none() { c.rcv_big = spare.take(); }
            if c.rcv_big.is_none() {
                if let Ok(r) = godspeed::memory::Region::alloc(ctx, RCV_BIG) {
                    c.rcv_big = Some(r);
                }
            }
            if c.rcv_big.is_some() { given += 1; }
            if c.snd_big.is_none() {
                c.snd_big = godspeed::memory::Region::alloc(ctx, SND_BIG).ok();
            }
            if c.snd_big.is_some() { snd_given += 1; }
        }
        (given, snd_given)
    }

    /// Record one transmitted frame by its TCP flags, and whether the driver answered.
    ///
    /// Reads the flags out of the frame that is actually going out, not from what the caller
    /// believes it built - the two have differed on this branch already.
    pub fn note_tx(&mut self, frame: &[u8], delivered: bool) {
        if self.tx_n >= self.tx_log.len() || frame.len() < HDR { return; }
        let fl = frame[ETH_LEN + IP_LEN + 13];
        let mut ch = if fl & SYN != 0 { b'S' }
                     else if fl & FIN != 0 { b'F' }
                     else if frame.len() > HDR { b'D' }
                     else { b'A' };
        if !delivered { ch = ch.to_ascii_lowercase(); }
        self.tx_log[self.tx_n] = ch;
        self.tx_n += 1;
    }

    pub fn by_rid(&mut self, rid: u64) -> Option<&mut Conn> {
        self.conns.iter_mut().find(|c| c.rid == rid && c.rid != 0)
    }

    fn free_slot(&mut self) -> Option<usize> {
        self.conns.iter().position(|c| !c.in_use())
    }

    /// Is a slot free for a new connection now?
    /// Whether any connection has data the windows let go now ([`Conn::can_send`]): the serve loop then
    /// polls without waiting, as it does while frames arrive, and sends it (backlog/fixed/132).
    pub fn can_send_any(&self) -> bool { self.conns.iter().any(|c| c.can_send()) }

    /// Whether any connection has data on the wire not yet acknowledged: the serve loop then polls every
    /// tick rather than every `POLL_MS`, so an acknowledgement is read when it comes (backlog/fixed/132).
    pub fn in_flight(&self) -> bool {
        self.conns.iter().any(|c| matches!(c.state, State::Established | State::CloseWait) && c.snd_len > 0)
    }

    pub fn has_free_slot(&self) -> bool {
        self.conns.iter().any(|c| !c.in_use())
    }

    /// Is a slot held by a connection on its way out: our FIN sent, both FINs exchanged, or closed and not yet
    /// reaped? Each of those ends by itself within seconds (TIME_WAIT is 2 s here), so a connect that finds
    /// the table full can wait for one. `CloseWait` is not among them: it waits for its owner to close, and
    /// nothing says when that will be.
    pub fn any_closing(&self) -> bool {
        self.conns.iter().any(|c| c.in_use() && matches!(c.state,
            State::FinWait1 | State::FinWait2 | State::LastAck | State::TimeWait | State::Closed))
    }

    fn find(&mut self, lport: u16, rip: &[u8; 4], rport: u16) -> Option<&mut Conn> {
        self.conns.iter_mut().find(|c| {
            c.state != State::Closed && c.local_port == lport
                && c.remote_port == rport && &c.remote_ip == rip
        })
    }

    /// Answer on `port` from now on. Returns false if every listener slot is taken, or if that port
    /// is already being listened on - a second listener on one port would make which one receives a
    /// connection a matter of array order, which is exactly the kind of implicit behaviour §26.5
    /// refuses.
    pub fn listen(&mut self, port: u16, rid: u64) -> bool {
        if port == 0 { return false; }
        if self.listeners.iter().any(|l| l.port == port) { return false; }
        match self.listeners.iter_mut().find(|l| l.port == 0) {
            Some(l) => { l.port = port; l.rid = rid; true }
            None => false,
        }
    }

    /// Stop answering on the port this listener owns.
    ///
    /// Connections already CLAIMED from it are untouched and keep running, which is the same
    /// separation `fs` makes between a directory and the files opened from it: closing the listener
    /// closes the door, not the conversations already inside. One nobody claimed is dropped with it.
    pub fn unlisten(&mut self, rid: u64) -> bool {
        match self.listeners.iter_mut().find(|l| l.rid == rid && l.port != 0) {
            Some(l) => { let port = l.port; *l = Listener::free(); self.drop_unclaimed(port); true }
            None => false,
        }
    }

    /// Drop every connection to `port` that no client has claimed. Its listener is gone, so nobody ever could, and it
    /// would keep its slot for as long as the peer liked: four idle callers would leave this machine without a
    /// connection to give. Nor may the next listener on the port be handed callers of the one before.
    fn drop_unclaimed(&mut self, port: u16) {
        for c in self.conns.iter_mut().filter(|c| c.rid == 0 && c.accepted && c.local_port == port) { c.reset(); }
    }

    /// Is this port being listened on?
    fn listening_on(&self, port: u16) -> bool {
        self.listeners.iter().any(|l| l.port == port)
    }

    /// A connection to `port` that has completed its handshake and has not been handed to a client yet. Of `port` alone:
    /// with two listeners, one must not be handed the other's callers.
    ///
    /// `rid == 0` is what marks it unclaimed: a connection opened by `connect` is minted with its
    /// client's resource id from the start, while an accepted one has no owner until somebody takes
    /// it.
    pub fn pending_accept(&self, port: u16) -> Option<usize> {
        (0..MAX_CONNS).find(|&i| {
            let c = &self.conns[i];
            c.rid == 0 && c.accepted && c.local_port == port && matches!(c.state,
                State::Established | State::CloseWait | State::FinWait1 | State::FinWait2)
        })
    }

    /// Start an active open. Returns the slot index, or `None` when the table is full.
    ///
    /// The initial sequence number is derived from the clock rather than fixed. RFC 793 wants it
    /// unpredictable so a delayed segment from an old incarnation of the same connection cannot be
    /// accepted as current; a constant ISS makes that failure reachable on a machine that reboots
    /// fast, which this one does.
    pub fn connect(&mut self, ctx: &ServiceContext, rid: u64, dst: [u8; 4], dport: u16,
                   peer_mac: [u8; 6]) -> Option<usize> {
        let iss = (godspeed::driver::wait::ticks(ctx) as u32) ^ 0x5a5a_0000;
        let port = self.next_port;
        self.next_port = if self.next_port >= PORT_FIRST + PORT_SPAN - 1 { PORT_FIRST } else { self.next_port + 1 };
        let now = self.now_ms(ctx).unwrap_or(0);
        let i = self.free_slot()?;
        let c = &mut self.conns[i];
        c.reset();
        c.rid = rid;
        c.used_ms = now;
        c.peer_mac = peer_mac;
        c.state = State::SynSent;
        c.local_port = port;
        c.remote_ip = dst;
        c.remote_port = dport;
        c.iss = iss;
        c.snd_una = iss;
        c.snd_nxt = iss.wrapping_add(1);          // SYN consumes one sequence number
        c.rto_ms = RTO_MIN_MS;
        c.retx_at_ms = now + RTO_MIN_MS;
        c.state_deadline_ms = now + 10_000;       // a handshake that never completes must end
        Some(i)
    }

    /// Queue application data on a connection. Returns how many bytes were accepted, which may be
    /// fewer than offered: the send arena is fixed, and short-writing is how a fixed arena tells the
    /// truth instead of dropping the tail silently.
    pub fn write(&mut self, rid: u64, data: &[u8]) -> usize {
        let c = match self.by_rid(rid) { Some(c) => c, None => return 0 };
        if !matches!(c.state, State::Established | State::CloseWait) { return 0; }
        c.snd_push(data.len(), |at, to| { let end = at + to.len(); to.copy_from_slice(&data[at..end]); true })
    }

    /// [`write`](Tcp::write), of what came beside the request `reply` answers: straight from there into the send arena.
    pub fn write_beside(&mut self, ctx: &ServiceContext, rid: u64, reply: godspeed::cap::Cap) -> usize {
        let Ok(n) = godspeed::attach::sent(ctx, reply) else { return 0 };
        let c = match self.by_rid(rid) { Some(c) => c, None => return 0 };
        if !matches!(c.state, State::Established | State::CloseWait) { return 0; }
        c.snd_push(n, |at, to| { let want = to.len(); godspeed::attach::read(ctx, reply, at, to) == Ok(want) })
    }

    /// Take up to `out.len()` bytes of received data. Returns how many were copied.
    pub fn read(&mut self, rid: u64, out: &mut [u8]) -> usize {
        let c = match self.by_rid(rid) { Some(c) => c, None => return 0 };
        c.rcv_pop(out)
    }

    /// Ask for an orderly close. The FIN is not sent until the send arena has drained, so data
    /// already accepted from the client is not discarded by the act of closing.
    pub fn close(&mut self, rid: u64) {
        if let Some(c) = self.by_rid(rid) {
            // THE CLIENT HAS SAID IT WILL READ NOTHING MORE, whatever state the protocol is in. This used to act
            // only on an open connection, so one the server had already finished - `Closed`, with its last few
            // bytes (a TLS close_notify) unread - stayed owned and unread forever, and the reaper, which waits
            // for unread bytes to be taken, never released its slot. With two slots, two `godspeed` commands in
            // a row filled the table and every later connect was refused (the VisionFive over Ethernet,
            // 2026-10-18, where those bytes land before the command ends).
            c.reader_gone = true;
            c.rcv_len = 0;
            c.rcv_head = 0;
            c.ooo_n = 0;
            if c.state == State::Established || c.state == State::CloseWait {
                c.close_pending = true;
            }
        }
    }

    /// The burst has paused (a poll found nothing): every connection owed an acknowledgement for data it has
    /// taken in is given one now, rather than at the next segment that may not come.
    pub fn flush_acks(&mut self) {
        for c in self.conns.iter_mut() {
            if c.ack_owed > 0 && c.state != State::Closed { c.ack_due = true; }
        }
    }

    /// The client used connection `i` just now.
    pub fn touch(&mut self, ctx: &ServiceContext, i: usize) {
        let now = self.now_ms(ctx).unwrap_or(0);
        if let Some(c) = self.conns.get_mut(i) { c.used_ms = now; }
    }

    /// Release one connection nobody holds any more, or one its client closed [`ORPHAN_MS`] ago that has still not
    /// ended: its resource id, for the caller to revoke, how long since it was used, and whether it was closed.
    /// `None` when there is neither. `held` asks the kernel about one id.
    ///
    /// **Why one can be left.** A client that is ENDED - `q` on a download, a killed task - never closes what it
    /// held, and its capability goes with it. The kernel says so when asked (`gs::resource::held`), so a connection
    /// whose client is alive and quiet is kept however long it is quiet, and one whose client is gone is released at
    /// once. (It was a guess until backlog/fixed/142: released after 15 s unused.) A connection its client CLOSED may still
    /// be sending the last of its data, and is given that long to; closing was its last use. Nothing is sent to the peer; its
    /// next segment finds no connection and it times out on its own.
    pub fn release_unheld(&mut self, ctx: &ServiceContext, held: impl Fn(u64) -> bool) -> Option<(u64, u64, bool)> {
        let now = self.now_ms(ctx).unwrap_or(0);
        let i = (0..MAX_CONNS).find(|&i| {
            let c = &self.conns[i];
            c.rid != 0 && if c.reader_gone { now.saturating_sub(c.used_ms) >= ORPHAN_MS } else { !held(c.rid) }
        })?;
        let c = &mut self.conns[i];
        let was = (c.rid, now.saturating_sub(c.used_ms), c.reader_gone);
        c.reset();
        Some(was)
    }

    /// Was a peer refused for want of a slot since this was last asked? Then the caller releases what nobody holds,
    /// and the peer's next SYN finds the room: a machine that only LISTENS opens nothing itself, so no connect of its
    /// own would ever look. At most once a second, since a peer decides how often it is refused.
    pub fn wants_room(&mut self, ctx: &ServiceContext) -> bool {
        let now = self.now_ms(ctx).unwrap_or(0);
        if !self.refused || (self.looked_ms != 0 && now.saturating_sub(self.looked_ms) < 1_000) { return false; }
        self.refused = false;
        self.looked_ms = now.max(1);
        true
    }

    /// The same for a listener: its port is free again. Its resource id and its port.
    pub fn unlisten_unheld(&mut self, held: impl Fn(u64) -> bool) -> Option<(u64, u16)> {
        let l = self.listeners.iter_mut().find(|l| l.port != 0 && !held(l.rid))?;
        let was = (l.rid, l.port);
        *l = Listener::free();
        self.drop_unclaimed(was.1);
        Some(was)
    }

    /// Each slot, for a log line when the table stays full: its state, whether it is owned, its unread and
    /// unsent bytes, whether its client closed it, and how long since its client touched it.
    pub fn log_slots(&self, ctx: &ServiceContext) {
        let now = self.now_ms(ctx).unwrap_or(0);
        for (i, c) in self.conns.iter().enumerate() {
            ctx.log_fmt(format_args!(
                "net-stack:   slot {}: {} {}, {} unread, {} unsent, client {}, untouched {} ms",
                i, c.state.name(), if c.rid != 0 { "owned" } else { "unowned" }, c.rcv_len, c.snd_len,
                if c.reader_gone { "closed it" } else { "has not closed it" }, now.saturating_sub(c.used_ms)));
        }
    }

    /// End every open connection because the link under it changed (`Fault::LinkChanged`), and say how
    /// many. Each is closed as a peer's reset closes one: bytes already received stay readable, and the slot
    /// is reaped, its capability revoked, once its client has them, so the client's next call is refused
    /// by the kernel at once instead of waiting on a connection that can no longer move. Listeners stay:
    /// they hold a port, not an address.
    pub fn end_for_link_change(&mut self) -> usize {
        let mut ended = 0;
        for c in self.conns.iter_mut().filter(|c| c.state != State::Closed) {
            c.state = State::Closed;
            c.fault = Fault::LinkChanged;
            ended += 1;
        }
        ended
    }

    /// Release a slot outright: the capability was revoked or the client vanished.
    pub fn forget(&mut self, rid: u64) {
        if let Some(c) = self.by_rid(rid) { c.reset(); }
    }
}
// ── Proving the parts QEMU cannot reach ────────────────────────────────────────────────────────

/// Drive the state machine against frames built in memory, and report what held.
///
/// **This exists because the interesting new behaviour cannot be reached from a test that uses the
/// network.** Congestion control reacts to LOSS, fast retransmit to three duplicate acknowledgements,
/// the persist timer to a window the peer has closed - and the QEMU user-mode backend the branch is
/// tested against drops nothing, reorders nothing and never shuts its window. A guard that has never
/// been observed firing is not evidence that it works; it is evidence that nothing has asked.
///
/// So the peer is synthesised. Every frame handed to `on_frame` here is built by `emit`, the same
/// function that builds the ones that go on the wire, and read back by `parse`, the same one that
/// reads the ones that arrive - which makes this a round trip through the real encoders rather than
/// a test of a mock. No NIC is involved and nothing is transmitted.
///
/// Returns `(passed, failed)`. Each failure is logged with what it expected, because a self-test that
/// reports only a count tells you something is wrong and nothing about what.
#[inline(never)]
pub fn selftest(ctx: &ServiceContext, spare: &mut Option<godspeed::memory::Region>) -> (u32, u32) {
    let mut pass = 0u32;
    let mut fail = 0u32;
    let mut check = |ok: bool, what: &str, p: &mut u32, f: &mut u32| {
        if ok { *p += 1; } else { *f += 1; ctx.log_fmt(format_args!("tcp selftest: FAIL - {}", what)); }
    };

    // ---- the option encoder and decoder agree ----
    //
    // Round trip, not a fixed byte string: a fixed string would keep passing if both sides moved
    // together, and both sides moving together is exactly what a data-offset mistake looks like.
    let net = Net { our_mac: [2, 0, 0, 0, 0, 1], peer_mac: [2, 0, 0, 0, 0, 2], our_ip: [10, 0, 0, 1] };
    let mut buf = [0u8; 1600];
    let n = emit(&mut buf, &net.peer_mac, &net.our_mac, &net.our_ip, &[10, 0, 0, 2],
                 1234, 80, 100, 0, SYN, 2048, &[]);
    check(n == HDR + 4, "a SYN is four bytes longer than a bare header (the MSS option)", &mut pass, &mut fail);
    match parse(&buf[..n]) {
        Some(sg) => {
            check(sg.mss == Some(MSS as u16), "the MSS we emit is the MSS we parse", &mut pass, &mut fail);
            check(sg.payload.is_empty(), "a SYN's options are not mistaken for payload", &mut pass, &mut fail);
        }
        None => check(false, "a SYN carrying options parses at all", &mut pass, &mut fail),
    }
    // A segment that is NOT a SYN must carry no option and stay 20 bytes of header.
    let n2 = emit(&mut buf, &net.peer_mac, &net.our_mac, &net.our_ip, &[10, 0, 0, 2],
                  1234, 80, 100, 1, ACK, 2048, b"hi");
    check(n2 == HDR + 2, "an ordinary segment carries no options", &mut pass, &mut fail);

    // ---- the option WALKER handles what a real peer sends, and what a hostile one does ----
    check(parse_mss(&[1, 1, 2, 4, 0x05, 0xb4]) == Some(1460),
          "an MSS option behind two No-Operations is still found", &mut pass, &mut fail);
    check(parse_mss(&[3, 3, 7, 2, 4, 0x02, 0x18]) == Some(536),
          "an MSS option behind a window-scale option is still found", &mut pass, &mut fail);
    check(parse_mss(&[0, 2, 4, 0x05, 0xb4]).is_none(),
          "nothing is read past an End of Option List", &mut pass, &mut fail);
    // The two that matter for not hanging on a frame the peer controls entirely (Commandment V).
    check(parse_mss(&[2, 0, 0, 0]).is_none(), "a zero option length terminates the walk", &mut pass, &mut fail);
    check(parse_mss(&[2, 40, 0, 0]).is_none(), "an option length past the end terminates the walk", &mut pass, &mut fail);

    // ---- the congestion arithmetic ----
    let mut c = Conn::free();
    c.snd_mss = MSS as u16;
    c.cc_open();
    check(c.cwnd == IW_CEIL, "the initial window is RFC 5681's min(4*SMSS, max(2*SMSS, 4380))", &mut pass, &mut fail);
    // Slow start: one segment's worth per acknowledged segment.
    let before = c.cwnd;
    c.cc_acked(MSS as u32);
    check(c.cwnd == before + MSS as u32, "slow start grows by a segment per acknowledgement", &mut pass, &mut fail);
    let before = c.cwnd;
    c.cc_acked(5 * MSS as u32);
    check(c.cwnd == before + 5 * MSS as u32, "one acknowledgement of five segments grows it by five", &mut pass, &mut fail);
    let before = c.cwnd;
    c.cc_acked(100 * MSS as u32);
    check(c.cwnd == before + ACKED_MOST * MSS as u32, "one acknowledgement counts for no more than eight segments", &mut pass, &mut fail);
    // Congestion avoidance: far slower, but never zero. The `.max(1)` is the thing being pinned -
    // integer division gives zero once cwnd passes SMSS squared, and a window that cannot grow is a
    // stall that looks like a slow network.
    c.ssthresh = 1;
    c.cwnd = 4_000_000;
    let before = c.cwnd;
    c.cc_acked(MSS as u32);
    check(c.cwnd > before, "congestion avoidance still grows when cwnd exceeds SMSS squared", &mut pass, &mut fail);
    check(c.cwnd - before < MSS as u32, "congestion avoidance grows far slower than slow start", &mut pass, &mut fail);
    // Loss halves, with a two-segment floor.
    c.cc_lost(20_000);
    check(c.ssthresh == 10_000, "loss halves what the path is believed to carry", &mut pass, &mut fail);
    c.cc_lost(100);
    check(c.ssthresh == 2 * MSS as u32, "the floor after loss is two segments, not the halved value", &mut pass, &mut fail);

    // ---- fast retransmit, driven through the real state machine ----
    let mut t = Tcp::new(0, 0);          // no clock: timers are inert, which is what this wants
    let peer = [10, 0, 0, 2];
    let Some(i) = t.connect(ctx, 7, peer, 80, net.peer_mac) else {
        check(false, "a connection slot is available for the self-test", &mut pass, &mut fail);
        return (pass, fail);
    };
    let (lport, iss_plus1) = { let c = &t.conns[i]; (c.local_port, c.snd_nxt) };
    // The peer's SYN-ACK, built by the same encoder. Its own sequence is arbitrary.
    let pseq: u32 = 0x1000_0000;
    let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                 80, lport, pseq, iss_plus1, SYN | ACK, 8000, &[]);
    let mut sink = [0u8; 1600];
    t.on_frame(ctx, &net, &buf[..n], &mut sink);
    check(t.conns[i].state == State::Established, "the synthetic SYN-ACK establishes the connection", &mut pass, &mut fail);
    check(t.conns[i].snd_mss == MSS as u16, "the peer's advertised MSS is adopted", &mut pass, &mut fail);
    check(t.conns[i].cwnd == IW_CEIL, "the congestion window opens on establishment", &mut pass, &mut fail);

    // Queue data and put a segment on the wire, so there is something to acknowledge.
    let payload = [0x41u8; 200];
    let wrote = t.write(7, &payload);
    check(wrote == payload.len(), "the send arena accepted the self-test's data", &mut pass, &mut fail);
    // POLL UNTIL THERE IS DATA, not once. `poll_one` pays the acknowledgement owed from the SYN-ACK
    // before it sends anything of its own - deliberately, because the peer is waiting on that to
    // finish its handshake - so the first pass carries no payload. Asserting on one pass is how this
    // self-test failed the first time it ran, which is a fair demonstration that it is looking.
    let mut sent = 0usize;
    for _ in 0..4 {
        let n = t.poll_one(ctx, &net, i, &mut sink);
        if n == 0 { break; }
        if parse(&sink[..n]).map(|sg| !sg.payload.is_empty()).unwrap_or(false) { sent = n; break; }
    }
    check(sent > HDR, "a data segment reaches the wire once the owed acknowledgement is paid", &mut pass, &mut fail);
    let una = t.conns[i].snd_una;

    // Three bare, window-unchanged, nothing-new acknowledgements: the peer reporting a hole.
    let ss_before = t.conns[i].ssthresh;
    for k in 0..3 {
        let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                     80, lport, pseq.wrapping_add(1), una, ACK, 8000, &[]);
        t.on_frame(ctx, &net, &buf[..n], &mut sink);
        if k < 2 {
            check(!t.conns[i].in_recovery,
                  "one or two duplicates are NOT treated as loss (reordering is likelier)", &mut pass, &mut fail);
        }
    }
    check(t.conns[i].in_recovery, "three duplicate acknowledgements enter fast recovery", &mut pass, &mut fail);
    check(t.conns[i].ssthresh < ss_before, "entering recovery lowers the slow-start threshold", &mut pass, &mut fail);
    check(t.conns[i].retx_count == 0, "a fast retransmit is NOT counted as a timeout", &mut pass, &mut fail);
    // And it actually resends, from the hole, on the next poll.
    let again = t.poll_one(ctx, &net, i, &mut sink);
    check(again > HDR, "fast retransmit puts the missing segment back on the wire", &mut pass, &mut fail);
    if let Some(sg) = parse(&sink[..again]) {
        check(sg.seq == una, "the retransmission starts at the hole, not at snd_nxt", &mut pass, &mut fail);
    }

    // ---- segments that only overtook each other do not slow a connection down ----
    for (what, resent) in [("a segment overtaken by three others does not slow the sending down", false),
                           ("nor when it went again, once the peer says it had it", true)] {
        check(overtaken(ctx, &mut t, &net, resent) == Some(true), what, &mut pass, &mut fail);
    }

    // ---- a SYN-ACK that was lost goes again when its timer runs out ----
    // A clock of one tick a millisecond, so a timer set for 1 has run out.
    t.reset(1000, 0);
    t.listen(8080, 42);
    let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip, 55000, 8080, pseq, 0, SYN, 4096, &[]);
    t.on_frame(ctx, &net, &buf[..n], &mut sink);
    if let Some(k) = (0..MAX_CONNS).find(|&k| t.conns[k].state == State::SynReceived) {
        t.poll_one(ctx, &net, k, &mut sink);
        t.conns[k].retx_at_ms = 1;
        let n = t.poll_one(ctx, &net, k, &mut sink);
        check(parse(&sink[..n]).is_some_and(|sg| sg.flags & (SYN | ACK) == SYN | ACK),
              "a SYN-ACK that was lost goes again", &mut pass, &mut fail);
    }

    // ---- two starts do not begin at the same port ----
    let mut first = |now: u64| { t.reset(0, now); t.next_port };
    check(first(1) != first(2) && first(u64::MAX) >= PORT_FIRST,
          "a start begins at a port of its own", &mut pass, &mut fail);

    // ---- losses, through the real state machine, against a peer that keeps what it gets ----
    for (what, sack, lost, timeout, most) in [
        ("five segments lost among twenty are all sent again within two round trips, told by SACK", true, 0b0100_1001_0010_0100u32, false, 2),
        ("and with a peer that tells nothing, one a round trip", false, 0b0100_1001_0010_0100, false, 6),
        ("a timeout with everything lost sends it all again as the window opens", true, 0xF_FFFF, true, 6),
        ("and so with a peer that tells nothing", false, 0xF_FFFF, true, 6),
    ] {
        let trips = trips_to_recover(ctx, &mut t, &net, sack, lost, timeout);
        check(trips.is_some_and(|n| n <= most), what, &mut pass, &mut fail);
    }

    // A peer that offers NO option must leave us at the RFC 1122 default rather than our own 1460.
    t.reset(0, 0);
    {
        let t2 = &mut t;
        if let Some(j) = t2.connect(ctx, 8, peer, 80, net.peer_mac) {
            let (lp2, ack2) = { let c = &t2.conns[j]; (c.local_port, c.snd_nxt) };
            // Hand-built so the SYN flag is set but no option follows - `emit` always adds one.
            let m = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                         80, lp2, pseq, ack2, SYN | ACK, 8000, &[]);
            buf[ETH_LEN + IP_LEN + 12] = 0x50;                       // data offset back to 5 words
            let ip_total = (IP_LEN + TCP_LEN) as u16;
            buf[ETH_LEN + 2] = (ip_total >> 8) as u8; buf[ETH_LEN + 3] = ip_total as u8;
            buf[ETH_LEN + 10] = 0; buf[ETH_LEN + 11] = 0;
            let ck = super::checksum(&buf[ETH_LEN..ETH_LEN + IP_LEN]);
            buf[ETH_LEN + 10] = (ck >> 8) as u8; buf[ETH_LEN + 11] = ck as u8;
            let end = ETH_LEN + IP_LEN + TCP_LEN;
            buf[ETH_LEN + IP_LEN + 16] = 0; buf[ETH_LEN + IP_LEN + 17] = 0;
            let tck = tcp_checksum(&peer, &net.our_ip, &buf[ETH_LEN + IP_LEN..end]);
            buf[ETH_LEN + IP_LEN + 16] = (tck >> 8) as u8; buf[ETH_LEN + IP_LEN + 17] = tck as u8;
            let _ = m;
            t2.on_frame(ctx, &net, &buf[..end], &mut sink);
            check(t2.conns[j].state == State::Established, "a SYN-ACK with no options still establishes", &mut pass, &mut fail);
            check(t2.conns[j].snd_mss == MSS_DEFAULT,
                  "a peer that offers no MSS is assumed to accept 536, not our own 1460", &mut pass, &mut fail);

            // A data segment damaged after its checksum was made is dropped and counted, never taken
            // as data; the same segment intact is taken. Either half failing is the 2026-10-20 bug.
            let (rn, bad0) = (t2.conns[j].rcv_nxt, t2.bad_checksum);
            let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                         80, lp2, rn, ack2, ACK, 8000, b"damaged");
            buf[n - 1] ^= 0x01;
            t2.on_frame(ctx, &net, &buf[..n], &mut sink);
            check(t2.bad_checksum == bad0 + 1 && t2.conns[j].rcv_nxt == rn,
                  "a segment with a bad checksum is dropped and counted, not taken as data", &mut pass, &mut fail);
            check(t2.damaged_len == 7 && t2.damaged_seq == rn,
                  "the damaged segment's payload is kept for its resend", &mut pass, &mut fail);
            buf[n - 1] ^= 0x01;
            t2.on_frame(ctx, &net, &buf[..n], &mut sink);
            check(t2.bad_checksum == bad0 + 1 && t2.conns[j].rcv_nxt == rn.wrapping_add(7),
                  "the same segment with its checksum intact is taken", &mut pass, &mut fail);
            check(t2.damaged_len == 0, "its intact resend is compared and the kept copy let go", &mut pass, &mut fail);
            // The same bytes marked as the first IP fragment of a larger datagram (more to follow, its
            // header checksum made good) are counted as a fragment and not taken: this stack does not
            // reassemble, and a first fragment read as a whole segment is truncated data.
            let (rn2, frag0) = (t2.conns[j].rcv_nxt, t2.fragments);
            let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                         80, lp2, rn2, ack2, ACK, 8000, b"fragment");
            buf[ETH_LEN + 6] |= 0x20;
            buf[ETH_LEN + 10] = 0; buf[ETH_LEN + 11] = 0;
            let ck = super::checksum(&buf[ETH_LEN..ETH_LEN + IP_LEN]);
            buf[ETH_LEN + 10] = (ck >> 8) as u8; buf[ETH_LEN + 11] = ck as u8;
            t2.on_frame(ctx, &net, &buf[..n], &mut sink);
            check(t2.fragments == frag0 + 1 && t2.conns[j].rcv_nxt == rn2,
                  "an IP fragment is counted as one and not taken as data", &mut pass, &mut fail);
        }
    }

    // ---- PASSIVE OPEN: the machine answers a connection it did not start ----
    //
    // Driven entirely through the real entry points - `listen`, then `on_frame` with a SYN built by
    // `emit`, then `poll_one` - so this exercises the same code an inbound connection takes and not
    // a paraphrase of it.
    t.reset(0, 0);
    {
        let lst = &mut t;
        check(lst.listen(8080, 42), "a port can be listened on", &mut pass, &mut fail);
        check(!lst.listen(8080, 43), "the same port cannot be listened on twice", &mut pass, &mut fail);
        check(lst.listen(9090, 44), "a second, different port can be listened on", &mut pass, &mut fail);
        check(!lst.listen(7070, 45), "a third listener is refused - the bound is MAX_LISTEN", &mut pass, &mut fail);
        check(lst.pending_accept(8080).is_none(), "nothing is waiting to be accepted before any SYN", &mut pass, &mut fail);

        // A peer dials in. Its MAC is one we never resolved - the point being that the reply is
        // addressed from the FRAME, so no ARP is needed for an inbound connection.
        let their_mac = [0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f];
        let their_ip = [10, 0, 0, 9];
        let their_seq: u32 = 0x2000_0000;
        let n = emit(&mut buf, &net.our_mac, &their_mac, &their_ip, &net.our_ip,
                     55000, 8080, their_seq, 0, SYN, 4096, &[]);
        lst.on_frame(ctx, &net, &buf[..n], &mut sink);

        let idx = (0..MAX_CONNS).find(|&k| lst.conns[k].state == State::SynReceived);
        check(idx.is_some(), "a SYN to a listening port opens a connection", &mut pass, &mut fail);
        let Some(k) = idx else { return (pass, fail) };
        check(lst.conns[k].accepted, "the connection is marked as one we did not start", &mut pass, &mut fail);
        check(lst.conns[k].rid == 0, "and it has no owner until somebody accepts it", &mut pass, &mut fail);
        check(lst.conns[k].peer_mac == their_mac,
              "its peer MAC is taken from the frame, so no ARP is needed", &mut pass, &mut fail);
        check(lst.conns[k].rcv_nxt == their_seq.wrapping_add(1),
              "the peer's SYN consumed one sequence number", &mut pass, &mut fail);
        check(lst.pending_accept(8080).is_none(),
              "a half-open connection is NOT offered for accept", &mut pass, &mut fail);

        // The SYN-ACK is owed, not sent, and `poll_one` is what sends it.
        let n = lst.poll_one(ctx, &net, k, &mut sink);
        check(n > 0, "poll_one sends the SYN-ACK the handshake owes", &mut pass, &mut fail);
        let mut our_iss = 0u32;
        if let Some(sg) = parse(&sink[..n]) {
            check(sg.flags & SYN != 0 && sg.flags & ACK != 0,
                  "and it is a SYN-ACK, not a bare acknowledgement", &mut pass, &mut fail);
            check(sg.ack == their_seq.wrapping_add(1),
                  "acknowledging exactly the peer's SYN", &mut pass, &mut fail);
            check(sg.mss == Some(MSS as u16),
                  "carrying our maximum segment size, as every SYN must", &mut pass, &mut fail);
            our_iss = sg.seq;
        }

        // The peer completes the handshake, with data riding on the same segment - the common case.
        let n = emit(&mut buf, &net.our_mac, &their_mac, &their_ip, &net.our_ip,
                     55000, 8080, their_seq.wrapping_add(1), our_iss.wrapping_add(1),
                     ACK, 4096, b"GET /");
        lst.on_frame(ctx, &net, &buf[..n], &mut sink);
        check(lst.conns[k].state == State::Established,
              "the peer's acknowledgement completes the passive open", &mut pass, &mut fail);
        check(lst.conns[k].readable() == 5,
              "data arriving WITH that acknowledgement is delivered, not dropped", &mut pass, &mut fail);
        check(lst.pending_accept(8080) == Some(k),
              "an established inbound connection is offered for accept", &mut pass, &mut fail);
        check(lst.pending_accept(9090).is_none(),
              "and to the listener on its own port, no other", &mut pass, &mut fail);

        // A wrong acknowledgement must not complete a handshake. Fresh connection, same listener.
        let n = emit(&mut buf, &net.our_mac, &their_mac, &their_ip, &net.our_ip,
                     55001, 9090, their_seq, 0, SYN, 4096, &[]);
        lst.on_frame(ctx, &net, &buf[..n], &mut sink);
        if let Some(k2) = (0..MAX_CONNS).find(|&x| lst.conns[x].state == State::SynReceived) {
            let n = emit(&mut buf, &net.our_mac, &their_mac, &their_ip, &net.our_ip,
                         55001, 9090, their_seq.wrapping_add(1), 0xdead_beef, ACK, 4096, &[]);
            lst.on_frame(ctx, &net, &buf[..n], &mut sink);
            check(lst.conns[k2].state == State::SynReceived,
                  "an acknowledgement of something we never sent does NOT complete the handshake",
                  &mut pass, &mut fail);
        }

        // Closing the listener stops new connections without disturbing the ones a client has claimed.
        lst.conns[k].rid = 77;
        let left = (0..MAX_CONNS).find(|&x| x != k && !lst.conns[x].in_use());
        if let Some(x) = left {
            let c = &mut lst.conns[x];
            c.accepted = true; c.local_port = 8080; c.state = State::Established;
        }
        check(lst.unlisten(42), "a listener can be closed by its owner", &mut pass, &mut fail);
        check(!lst.unlisten(42), "and closing it twice is refused", &mut pass, &mut fail);
        check(lst.conns[k].state == State::Established,
              "closing the listener leaves connections already claimed from it running",
              &mut pass, &mut fail);
        check(left.is_some_and(|x| !lst.conns[x].in_use()),
              "and drops one nobody had claimed, which would keep its slot for ever", &mut pass, &mut fail);

        // A peer refused for want of a slot has one looked for, once.
        check(!lst.wants_room(ctx), "with nobody refused, no slot is looked for", &mut pass, &mut fail);
        for c in lst.conns.iter_mut() { c.state = State::Established; }
        let n = emit(&mut buf, &net.our_mac, &their_mac, &their_ip, &net.our_ip,
                     55002, 9090, their_seq, 0, SYN, 4096, &[]);
        lst.on_frame(ctx, &net, &buf[..n], &mut sink);
        check(lst.wants_room(ctx) && !lst.wants_room(ctx),
              "a peer refused because the table is full has a slot looked for, once", &mut pass, &mut fail);
    }

    // ---- the persist timer arms when the peer shuts its window ----
    t.reset(0, 0);
    let t3 = &mut t;
    if let Some(j) = t3.connect(ctx, 9, peer, 80, net.peer_mac) {
        let (lp3, ack3) = { let c = &t3.conns[j]; (c.local_port, c.snd_nxt) };
        let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                     80, lp3, pseq, ack3, SYN | ACK, 8000, &[]);
        t3.on_frame(ctx, &net, &buf[..n], &mut sink);
        t3.write(9, &payload);
        let _ = t3.poll_one(ctx, &net, j, &mut sink);
        let una3 = t3.conns[j].snd_una;
        // An acknowledgement of nothing new that SHUTS the window. Deliberately not a duplicate for
        // congestion purposes - the window changed, which RFC 5681 says disqualifies it - so this
        // also pins that the two paths do not collide.
        let n = emit(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip,
                     80, lp3, pseq.wrapping_add(1), una3, ACK, 0, &[]);
        t3.on_frame(ctx, &net, &buf[..n], &mut sink);
        check(t3.conns[j].snd_wnd == 0, "a zero-window acknowledgement is recorded", &mut pass, &mut fail);
        check(t3.conns[j].dup_acks == 0, "a window change disqualifies an acknowledgement as a duplicate", &mut pass, &mut fail);
    }

    // ---- a finished connection its client has closed goes back, unread bytes or not ----
    //
    // The reaper waits for unread bytes to be read, so a peer's last bytes are never thrown away from under a
    // client still reading. A client that has CLOSED is not reading: its connection must be released, or the
    // table fills one leftover close_notify at a time.
    t.reset(0, 0);
    t.conns[0].state = State::Closed;
    t.conns[0].rid = 9;
    t.conns[0].rcv_len = 37;
    check(!t.conns[0].reapable(), "a finished connection with unread bytes is kept while its client may read them", &mut pass, &mut fail);
    t.close(9);
    check(t.conns[0].reapable(), "and released once its client closes it", &mut pass, &mut fail);
    t.conns[0].rcv_len = 5;
    check(t.conns[0].reapable(), "even if bytes arrived after the client closed it", &mut pass, &mut fail);

    // ---- delayed acknowledgement: in-order data is acknowledged every ACK_EVERY bytes, or when the burst pauses ----
    {
        let mut c = Conn::free();
        c.state = State::Established;
        c.rcv_nxt = 0;
        t.reset(0, 0);
        t.conns[0] = c;
        let seg = [7u8; MSS];
        let mut owed_early = false;
        let mut seq = 0u32;
        for _ in 0..3 {
            deliver(&mut t.conns[0], seq, &seg);
            seq += MSS as u32;
            t.conns[0].ack_owed += MSS as u32;
            owed_early |= t.conns[0].ack_owed >= ACK_EVERY;
        }
        check(!owed_early && !t.conns[0].ack_due, "three in-order segments are not yet owed an acknowledgement", &mut pass, &mut fail);
        t.flush_acks();
        check(t.conns[0].ack_due, "and are owed one the moment the burst pauses", &mut pass, &mut fail);
        let _ = t.conns[0].adv(false);
        check(t.conns[0].ack_owed == 0, "a segment that tells the window acknowledges what was owed", &mut pass, &mut fail);
    }

    // ---- a connection nobody holds is released, and a quiet one that is held is kept ----
    // A clock of one tick per millisecond, so the counter itself is the time and a connection last used at 0
    // has been idle as long as the machine has been up. Slot 0 is just used and its holder is gone; slot 1 has been
    // quiet since boot and is held; slot 2's client closed it and it is still sending.
    t.reset(1000, 0);
    t.conns[0].state = State::Established;
    t.conns[0].rid = 5;
    t.touch(ctx, 0);
    t.conns[1].state = State::Established;
    t.conns[1].rid = 6;
    t.conns[2].state = State::FinWait1;
    t.conns[2].rid = 7;
    t.conns[2].reader_gone = true;
    t.conns[2].used_ms = u64::MAX;     // used this instant, on a clock that runs 15 "seconds" in microseconds
    let r = t.release_unheld(ctx, |rid| rid == 6);
    check(matches!(r, Some((5, _, false))) && t.conns[0].rid == 0 && t.conns[1].rid == 6,
          "the connection nobody holds is released, and the quiet one with a holder is kept", &mut pass, &mut fail);
    check(t.release_unheld(ctx, |rid| rid == 6).is_none() && t.conns[2].rid == 7,
          "a connection its client just closed is left to finish sending", &mut pass, &mut fail);
    t.conns[2].used_ms = 0;
    check(matches!(t.release_unheld(ctx, |_| true), Some((7, _, true))) && t.conns[2].rid == 0 && t.conns[1].rid == 6,
          "one closed long ago whose peer never lets it end is released", &mut pass, &mut fail);
    check(t.listen(8080, 8) && t.unlisten_unheld(|_| true).is_none() && t.unlisten_unheld(|_| false) == Some((8, 8080)) && t.listen(8080, 9),
          "a port nobody holds the listener of is free again, and one that is held is not", &mut pass, &mut fail);
    t.unlisten(9);

    // ---- the receive arena is a ring: bytes come out in order across its end ----
    let mut pat = [0u8; 6000];
    for (k, b) in pat.iter_mut().enumerate() { *b = (k * 7 + k / 251) as u8; }
    let mut c = Conn::free();
    c.state = State::Established;
    c.rcv_nxt = 1000;
    deliver(&mut c, 1000, &pat[..5000]);
    let mut got = [0u8; 6000];
    let first = c.rcv_pop(&mut got[..4000]);
    deliver(&mut c, 6000, &pat[..5000]);
    let n = c.rcv_pop(&mut got[..]);
    check(first == 4000 && n == 6000 && got[..1000] == pat[4000..5000] && got[1000..] == pat[..5000],
          "the ring gives bytes back in order across its end", &mut pass, &mut fail);

    // ---- out-of-order segments wait IN the arena, and one in-order segment releases them all ----
    let mut c = Conn::free();
    c.state = State::Established;
    c.rcv_nxt = 0;
    hold_ooo(&mut c, 3000, &pat[3000..4000]);
    hold_ooo(&mut c, 1000, &pat[1000..2000]);
    hold_ooo(&mut c, 2000, &pat[2000..3000]);
    check(c.ooo_n == 1 && c.readable() == 0, "touching out-of-order ranges merge into one, and none is readable yet", &mut pass, &mut fail);
    deliver(&mut c, 0, &pat[..1000]);
    let n = c.rcv_pop(&mut got[..]);
    check(n == 4000 && got[..4000] == pat[..4000] && c.ooo_n == 0,
          "the segment that fills the gap makes everything held behind it readable, in order", &mut pass, &mut fail);
    let mut c = Conn::free();
    // Inside the 8 KiB window, apart from each other, so it is the count that refuses and not the window.
    for k in 0..(MAX_OOO + 2) { hold_ooo(&mut c, (200 + 200 * k) as u32, &pat[..100]); }
    check(c.ooo_n == MAX_OOO, "past MAX_OOO separate ranges a segment is dropped, not held", &mut pass, &mut fail);

    // ---- window scaling (RFC 7323): offered on a SYN, read back, and the field scaled after it ----
    let mut buf = [0u8; 1600];
    let n = emit_opts(&mut buf, &[1; 6], &[2; 6], &[10, 0, 0, 1], &[10, 0, 0, 2], 5000, 80, 7, 0, SYN, 0xffff, &syn_opts(SYN, Some(3), true), &[]);
    match parse(&buf[..n]) {
        Some(sg) => check(sg.ws == Some(3) && sg.mss == Some(MSS as u16), "a SYN carries the window scale and the MSS, and both parse",
                          &mut pass, &mut fail),
        None => check(false, "a SYN with a window scale parses", &mut pass, &mut fail),
    }
    check(parse_ws(&[1, 3, 3, 20]) == Some(WS_MAX), "a scale above 14 is read as 14", &mut pass, &mut fail);
    let mut c = Conn::free();
    c.rcv_shift = 3;
    check(c.adv(false) == (RCV_SMALL >> 3) as u16 && c.last_adv == RCV_SMALL as u32,
          "after the SYN the window field is the free space shifted, and what was told is recorded in bytes", &mut pass, &mut fail);
    check(c.adv(true) == 0xffff.min(RCV_SMALL) as u16, "a SYN's window field is never scaled", &mut pass, &mut fail);
    c.snd_shift = 4;
    check(c.peer_window(100, false) == 1600 && c.peer_window(100, true) == 100, "the peer's window is read through its scale, except on a SYN",
          &mut pass, &mut fail);
    // A window update is owed when what CAN be told has grown, not when the free space has: unscaled, a big
    // arena's field is full at 64 KiB, and an update on every poll starved the data behind it.
    // With a REAL large arena: the case that broke needs one larger than the field reaches. It is asked for
    // here and handed on to the live table afterwards (`spare`), so the check costs no memory.
    let mut c = Conn::free();
    c.rcv_big = godspeed::memory::Region::alloc(ctx, RCV_BIG).ok();
    if c.rcv_big.is_some() {
        let _ = c.adv(false);                      // unscaled: the field is full at 64 KiB of 256
        check(c.advertisable().saturating_sub(c.last_adv) == 0,
              "an unscaled peer told 64 KiB of a 256 KiB arena is owed no window update", &mut pass, &mut fail);
        c.rcv_shift = c.our_ws();
        let _ = c.adv(false);
        check(c.last_adv as usize == RCV_BIG, "a scaled peer is told the whole arena", &mut pass, &mut fail);
    }
    if c.rcv_big.is_some() {
        // Over a radio the large arena offers only the radio's window, and its SYN asks no scale.
        c.reset();
        c.small_window(RCV_RADIO);
        check(c.window() as usize == RCV_RADIO && c.our_ws() == 1,
              "a connection over a radio offers 64 KiB, at a scale of 1, from the large arena", &mut pass, &mut fail);
        c.reset();
        c.small_window(RCV_DONGLE);
        check(c.window() as usize == RCV_DONGLE && c.our_ws() == 0,
              "a connection over a USB dongle's radio offers 32 KiB, unscaled", &mut pass, &mut fail);
    }
    *spare = c.rcv_big.take();

    // ---- a link change ends every open connection, loudly, and keeps what was received (backlog/fixed/139 2) ----
    t.reset(0, 0);
    let a = t.connect(ctx, 21, peer, 80, net.peer_mac);
    let b = t.connect(ctx, 22, peer, 81, net.peer_mac);
    if let (Some(a), Some(b)) = (a, b) {
        t.conns[a].state = State::Established;
        t.conns[a].rcv_len = 5;                    // bytes received and not yet read by the client
        let free = (0..MAX_CONNS).find(|&k| k != a && k != b);
        check(t.end_for_link_change() == 2, "a link change ends the two open connections and says so", &mut pass, &mut fail);
        check(t.conns[a].state == State::Closed && t.conns[a].fault == Fault::LinkChanged
              && t.conns[b].state == State::Closed && t.conns[b].fault == Fault::LinkChanged,
              "each is closed with the link change as its reason", &mut pass, &mut fail);
        check(t.conns[a].readable() == 5 && !t.conns[a].reapable(),
              "bytes received before the change stay readable, so the slot is not reaped under them", &mut pass, &mut fail);
        check(free.is_some_and(|k| t.conns[k].fault == Fault::None), "a free slot is left alone", &mut pass, &mut fail);
        check(t.end_for_link_change() == 0, "with nothing open, nothing is ended", &mut pass, &mut fail);
    } else {
        check(false, "two connection slots are available for the link-change check", &mut pass, &mut fail);
    }

    // ---- the send ring gives back what was put in, past its end many times over (backlog/221) ----
    // Uneven steps, so that the end falls inside a write, inside a copy and between them; every byte is its place in the stream.
    t.reset(0, 0);
    let c = &mut t.conns[0];
    let (mut wrote, mut acked, mut same) = (0usize, 0usize, true);
    let mut out = [0u8; 700];
    for i in 0..60 {
        let from = wrote;
        wrote += c.snd_push(900 + i * 7, |at, to| {
            for (k, b) in to.iter_mut().enumerate() { *b = ((from + at + k) % 251) as u8; }
            true
        });
        same &= c.snd_len == wrote - acked && c.snd_len <= SND_SMALL;
        let off = c.snd_len - out.len().min(c.snd_len);
        let n = c.snd_len - off;
        c.snd_copy(off, &mut out[..n]);
        same &= out[..n].iter().enumerate().all(|(k, &b)| b == ((acked + off + k) % 251) as u8);
        let drop = c.snd_len.min(850);
        c.snd_drop(drop);
        acked += drop;
    }
    check(same && acked > 10 * SND_SMALL, "the send ring keeps every byte in its place past its end", &mut pass, &mut fail);
    let len = c.snd_len;
    check(c.snd_push(100, |_, _| false) == 0 && c.snd_len == len, "a piece that could not be fetched is not sent", &mut pass, &mut fail);

    (pass, fail)
}


// ── Congestion control (RFC 5681) ──────────────────────────────────────────────────────────────

/// Four segments, of which the first arrives last, after it has gone again if `resent`. Is the connection slowed by it, and then as it was?
fn overtaken(ctx: &ServiceContext, t: &mut Tcp, net: &Net, resent: bool) -> Option<bool> {
    let (peer, pseq) = ([10, 0, 0, 2], 0x5000_0000u32);
    let (mut buf, mut out, mut sink) = ([0u8; 1600], [0u8; 1600], [0u8; 1600]);
    t.reset(0, 0);
    let i = t.connect(ctx, 7, peer, 80, net.peer_mac)?;
    let (port, first) = (t.conns[i].local_port, t.conns[i].snd_nxt);
    let mut say = |t: &mut Tcp, flags: u8, seq: u32, ack: u32, opts: &Opts| {
        let n = emit_opts(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip, 80, port, seq, ack, flags, 60000, opts, &[]);
        t.on_frame(ctx, net, &buf[..n], &mut sink);
    };
    let holds = |from: u32, to: u32| {
        let mut o = Opts([0; 40], 12);
        o.0[..4].copy_from_slice(&[1, 1, 5, 10]);
        o.0[4..8].copy_from_slice(&first.wrapping_add(from).to_be_bytes());
        o.0[8..12].copy_from_slice(&first.wrapping_add(to).to_be_bytes());
        o
    };
    say(t, SYN | ACK, pseq, first, &syn_opts(SYN, None, true));
    t.conns[i].snd_mss = 100;
    t.write(7, &[0x42; 400]);
    while t.poll_one(ctx, net, i, &mut out) > 0 {}
    let was = (t.conns[i].cwnd, t.conns[i].ssthresh);
    say(t, ACK, pseq.wrapping_add(1), first, &holds(100, 400));
    let slowed = t.conns[i].in_recovery && t.conns[i].cwnd < was.0;
    if resent { t.poll_one(ctx, net, i, &mut out); }
    say(t, ACK, pseq.wrapping_add(1), first.wrapping_add(400), &Opts([0; 40], 0));
    if resent {
        if t.conns[i].ssthresh == was.1 { return Some(false); }      // it cannot know yet
        say(t, ACK, pseq.wrapping_add(1), first.wrapping_add(400), &holds(0, 100));
    }
    let c = &t.conns[i];
    Some(slowed && c.sending.again == resent as u32 && c.cwnd >= was.0 && c.ssthresh == was.1)
}

/// The self-test's peer: twenty segments of 100 bytes go out, those in `lost` do not arrive the first time, and it answers each that does as a
/// real one would. How many round trips until all is acknowledged, or `None` past thirty.
fn trips_to_recover(ctx: &ServiceContext, t: &mut Tcp, net: &Net, sack: bool, lost: u32, timeout: bool) -> Option<u32> {
    const N: usize = 20;
    let (peer, pseq) = ([10, 0, 0, 2], 0x5000_0000u32);
    let (mut buf, mut out, mut sink) = ([0u8; 1600], [0u8; 1600], [0u8; 1600]);
    t.reset(0, 0);
    let i = t.connect(ctx, 7, peer, 80, net.peer_mac)?;
    let (port, first) = (t.conns[i].local_port, t.conns[i].snd_nxt);
    let mut say = |t: &mut Tcp, flags: u8, seq: u32, ack: u32, opts: &Opts| {
        let n = emit_opts(&mut buf, &net.our_mac, &net.peer_mac, &peer, &net.our_ip, 80, port, seq, ack, flags, 60000, opts, &[]);
        t.on_frame(ctx, net, &buf[..n], &mut sink);
    };
    say(t, SYN | ACK, pseq, first, &syn_opts(SYN, None, sack));
    (t.conns[i].snd_mss, t.conns[i].cwnd) = (100, (N * 100) as u32);
    if t.write(7, &[0x42; N * 100]) != N * 100 { return None; }
    let mut have = [false; N];
    let mut came = [false; N];
    for trip in 0..30 {
        let mut now = [0usize; 64];
        let mut n = 0;
        loop {
            let len = t.poll_one(ctx, net, i, &mut out);
            if len == 0 || n == now.len() { break; }
            let Some(sg) = parse(&out[..len]).filter(|sg| !sg.payload.is_empty()) else { continue };
            now[n] = sg.seq.wrapping_sub(first) as usize / 100;
            n += 1;
        }
        for &k in &now[..n] {
            let gone = !core::mem::replace(came.get_mut(k)?, true) && lost >> k & 1 == 1;
            if gone { continue; }
            have[k] = true;
            // The range just added to first, as RFC 2018 has it, and then the others.
            let next = have.iter().position(|h| !h).unwrap_or(N);
            let mut o = Opts([0; 40], 0);
            if sack {
                let run = |k: usize| {
                    let a = (0..=k).rev().take_while(|&x| have[x]).last().unwrap_or(k);
                    (a, (k..N).take_while(|&x| have[x]).last().unwrap_or(k) + 1)
                };
                let (mut told, mut at) = (0, N);
                let mut tell = |(a, b): (usize, usize)| {
                    if a > next && told < 4 {
                        let from = 4 + told * 8;
                        o.0[from..from + 4].copy_from_slice(&first.wrapping_add(a as u32 * 100).to_be_bytes());
                        o.0[from + 4..from + 8].copy_from_slice(&first.wrapping_add(b as u32 * 100).to_be_bytes());
                        told += 1;
                    }
                };
                tell(run(k));
                while at > 0 {
                    at -= 1;
                    if have[at] {
                        let r = run(at);
                        if r != run(k) { tell(r); }
                        at = r.0;
                    }
                }
                if told > 0 {
                    o.0[..4].copy_from_slice(&[1, 1, 5, 2 + 8 * told as u8]);
                    o.1 = 4 + 8 * told;
                }
            }
            say(t, ACK, pseq.wrapping_add(1), first.wrapping_add(next as u32 * 100), &o);
        }
        if t.conns[i].snd_una == t.conns[i].snd_nxt { return Some(trip); }
        // The self-test's clock stands still, so the timer is run out by hand.
        if timeout && trip == 0 { t.conns[i].timed_out(); }
    }
    None
}

/// Segments one acknowledgement counts for at most: RFC 9406 4.2, for a sender that does not space its segments out.
const ACKED_MOST: u32 = 8;

impl Conn {
    /// The segment size to SEND with: the smaller of what we can build and what the peer will take.
    fn smss(&self) -> usize { (self.snd_mss as usize).min(MSS).max(1) }

    /// Open the congestion window for a new connection. RFC 5681 3.1, equation 1.
    fn cc_open(&mut self) {
        let s = self.smss() as u32;
        self.cwnd = (4 * s).min((2 * s).max(IW_CEIL));
        self.ssthresh = u32::MAX / 2;
        self.dup_acks = 0;
        self.in_recovery = false;
        self.fast_retx = false;
        self.sending = Sending::default();
    }

    /// An acknowledgement of new data: grow the window.
    ///
    /// Slow start doubles it per round trip; congestion avoidance adds roughly one segment per round
    /// trip, which is the `SMSS*SMSS/cwnd` per acknowledged segment of RFC 5681 3.1. Both count the BYTES
    /// acknowledged and not the acknowledgements: a receiver that takes many segments at once answers them
    /// with one, and counted as one segment that made the window grow several times too slowly. One
    /// acknowledgement counts for at most [`ACKED_MOST`] segments, so that it lets no long burst go. The `.max(1)` on the
    /// increment is not cosmetic - integer division gives zero once `cwnd` exceeds `SMSS` squared,
    /// and a window that can never grow again is a stall that looks like a slow network.
    fn cc_acked(&mut self, acked: u32) {
        let s = self.smss() as u32;
        let acked = acked.min(ACKED_MOST * s);
        self.sending.widest = self.sending.widest.max(self.cwnd);
        if self.cwnd < self.ssthresh {
            self.cwnd = self.cwnd.saturating_add(acked);
        } else {
            let inc = (s.saturating_mul(acked) / self.cwnd.max(1)).max(1);
            self.cwnd = self.cwnd.saturating_add(inc);
        }
    }

    /// Nothing was acknowledged in time (RFC 5681 3.1). Everything sent goes again as the window opens from one segment: before
    /// 2026-12-30 only the first segment did, and each further hole waited for the timer to run out once more.
    fn timed_out(&mut self) {
        self.cc_lost(self.snd_nxt.wrapping_sub(self.snd_una));
        self.sending.timed_out += 1;
        self.cwnd = self.smss() as u32;
        self.dup_acks = 0;
        self.in_recovery = false;
        self.fast_retx = false;
        self.before_loss = None;
        self.resend.timed_out(self.snd_una, self.snd_nxt);
    }

    /// Send a lost piece again.
    fn send_again(&mut self, net: &Net, now: u64, (at, n): (u32, usize), out: &mut [u8]) -> usize {
        let from = at.wrapping_sub(self.snd_una) as usize;
        // Never past what is buffered, whatever the peer said it holds.
        if from + n > self.snd_len { return 0; }
        let mut tmp = [0u8; MSS];
        self.snd_copy(from, &mut tmp[..n]);
        self.resend.sent(at.wrapping_add(n as u32));
        self.sending.again += 1;
        self.rtt_timing = false;              // Karn: a resent segment cannot be timed
        if self.retx_at_ms == 0 { self.retx_at_ms = now + self.rto_ms; }
        let w = self.adv(false);
        emit(out, &self.peer_mac, &net.our_mac, &net.our_ip, &self.remote_ip,
             self.local_port, self.remote_port, at, self.rcv_nxt, ACK | PSH, w, &tmp[..n])
    }

    /// NOTHING WAS LOST, if all that went again since the last slowing down the peer had already, or if nothing had to go: the segments had only
    /// overtaken each other, so the window is what it was (RFC 3708, RFC 4015). On a router's path a connection's very first segments
    /// do that, and the whole transfer paid for it (`backlog/212`).
    fn undo_if_nothing_was_lost(&mut self) {
        let Some((cwnd, ssthresh, again, twice)) = self.before_loss else { return };
        if self.in_recovery || self.sending.again - again != self.sending.twice.saturating_sub(twice) { return; }
        self.cwnd = self.cwnd.max(cwnd);
        self.ssthresh = ssthresh;
        self.sending.undone += 1;
        self.before_loss = None;
    }

    /// The peer has told of a loss: halve the window once for all that is on its way, and send the first missing piece at once.
    fn recover_now(&mut self) {
        let s = self.smss() as u32;
        self.before_loss = Some((self.cwnd, self.ssthresh, self.sending.again, self.sending.twice));
        self.cc_lost(self.snd_nxt.wrapping_sub(self.snd_una));
        self.recover = self.snd_nxt;
        self.in_recovery = true;
        self.sending.told += 1;
        self.cwnd = if self.sack_ok { self.ssthresh } else { self.ssthresh.saturating_add(3 * s) };
        self.resend.first_is_lost(self.snd_una, s, self.snd_nxt);
        self.fast_retx = true;
    }

    /// Loss: halve what we believe the path carries, with a floor of two segments (RFC 5681 3.1).
    fn cc_lost(&mut self, inflight: u32) {
        let s = self.smss() as u32;
        self.ssthresh = (inflight / 2).max(2 * s);
    }
}

// ── Receiving ──────────────────────────────────────────────────────────────────────────────────

/// Append in-order payload and then drain anything the gap was blocking.
fn deliver(c: &mut Conn, seq: u32, data: &[u8]) {
    // A retransmission may overlap what we already hold; take only the new tail.
    let skip = c.rcv_nxt.wrapping_sub(seq) as usize;
    if skip >= data.len() { return; }
    let fresh = &data[skip..];
    let n = c.rcv_place(0, fresh);
    c.rcv_len += n;
    c.rcv_nxt = c.rcv_nxt.wrapping_add(n as u32);

    // Now that rcv_nxt moved, a held range may start at or before it: its bytes are already in place, so
    // taking it is counting them. Bounded: each pass removes a range, and there are at most MAX_OOO.
    let mut k = 0;
    while k < c.ooo_n {
        let (start, end) = c.ooo[k];
        if seq_le(start, c.rcv_nxt) {
            if seq_gt(end, c.rcv_nxt) {
                let more = end.wrapping_sub(c.rcv_nxt) as usize;
                c.rcv_len += more;
                c.rcv_nxt = end;
            }
            c.ooo_n -= 1;
            c.ooo[k] = c.ooo[c.ooo_n];
            k = 0;                                   // rcv_nxt moved: every range is a candidate again
        } else {
            k += 1;
        }
    }
}

/// Put an out-of-order segment in its place in the arena and record its range, or drop it if no range can
/// be had.
///
/// Dropping is not a failure here: the peer will retransmit, and refusing to grow is the whole
/// point (§26.6.1). What would be a failure is pretending to hold it - so a segment is counted as held only
/// when its range is recorded. Bytes placed without one are harmless: nothing counts them, and the
/// retransmission writes the same bytes to the same place.
fn hold_ooo(c: &mut Conn, seq: u32, data: &[u8]) {
    let win = c.window() as usize;
    let off = seq.wrapping_sub(c.rcv_nxt) as usize;
    if data.is_empty() || off >= win { return; }
    // Only what is inside the window has a place; the rest is the peer's to send again.
    let data = &data[..data.len().min(win - off)];
    // Merge with every range it touches first, so a full table still takes a segment that extends one.
    let mut start = seq;
    let mut end = seq.wrapping_add(data.len() as u32);
    let mut k = 0;
    let mut merged = false;
    while k < c.ooo_n {
        let (a, b) = c.ooo[k];
        if seq_le(a, end) && seq_le(start, b) {
            if seq_lt(a, start) { start = a; }
            if seq_gt(b, end) { end = b; }
            c.ooo_n -= 1;
            c.ooo[k] = c.ooo[c.ooo_n];
            merged = true;
        } else {
            k += 1;
        }
    }
    if !merged && c.ooo_n == MAX_OOO { return; }
    c.rcv_place(off, data);
    c.ooo[c.ooo_n] = (start, end);
    c.ooo_n += 1;
}

// ── This machine's identity on the wire ────────────────────────────────────────────────────────

/// Where frames come from and go. Passed in rather than stored, because `net-stack` re-runs its
/// configuration dance on a cable event and a cached copy here would be a second truth that drifts
/// (Commandment III).
#[derive(Clone, Copy)]
pub struct Net {
    pub our_mac: [u8; 6],
    /// The MAC to address frames to for THIS connection - the peer's own if it is on-link, the
    /// gateway's otherwise.
    ///
    /// It was `gw_mac` and was always the gateway, which is wrong for a host on our own subnet and
    /// cost a day of hardware debugging. Routing to a neighbour makes the path asymmetric: our half
    /// goes through the router while the peer answers us directly, so the router sees only one side
    /// of the flow and drops everything after the first packet. The symptom was a handshake that
    /// reached Established and then silence - the SYN through, every later segment swallowed - while
    /// `ping` to the same host worked, because ICMP is stateless and gets forwarded regardless.
    pub peer_mac: [u8; 6],
    pub our_ip: [u8; 4],
}

impl Tcp {
    /// Handle one inbound frame. Always returns 0 and writes nothing to `out`: nothing is transmitted
    /// from here (see `ack_due`). What the segment obliges us to send - an acknowledgement, a SYN-ACK -
    /// is RECORDED, and `poll_one` sends it, which keeps "react to the peer" and "make our own
    /// progress" separable, and means a flood of inbound segments cannot make this function do
    /// unbounded work.
    pub fn on_frame(&mut self, ctx: &ServiceContext, net: &Net, f: &[u8], out: &mut [u8]) -> usize {
        self.stat_seen = self.stat_seen.saturating_add(1);
        let seg = match parse(f) { Some(s) => s, None => return 0 };
        if seg.dst_ip != net.our_ip { return 0; }
        // What a dropped segment's line says beside its reason: the IP length against the bytes that
        // arrived, the flags-and-offset word, and the sequence number and payload length as parsed.
        let ip_total = be16(&f[ETH_LEN + 2..ETH_LEN + 4]);
        let frag_word = be16(&f[ETH_LEN + 6..ETH_LEN + 8]);
        if let Some(w) = fragment_word(f) {
            self.fragments = self.fragments.saturating_add(1);
            let n = self.fragments;
            if n <= 8 || n % 64 == 0 {
                let ip = seg.src_ip;
                ctx.log_fmt(format_args!(
                    "net-stack: dropped an IP fragment of a TCP segment from {}.{}.{}.{} (#{}) - offset {} bytes, {}, IP length {} of {} arrived; fragments are not reassembled",
                    ip[0], ip[1], ip[2], ip[3], n, (w & 0x1fff) as usize * 8,
                    if w & 0x2000 != 0 { "more to follow" } else { "the last" }, ip_total, f.len() - ETH_LEN));
            }
            return 0;
        }
        if let Some(why) = checksum_fault(f) {
            self.bad_checksum = self.bad_checksum.saturating_add(1);
            let n = self.bad_checksum;
            if n <= 8 || n % 64 == 0 {
                let ip = seg.src_ip;
                ctx.log_fmt(format_args!(
                    "net-stack: dropped a TCP segment from {}.{}.{}.{}:{} (#{}) - {}; IP length {} of {} arrived, flags {:#06x}, seq {}, {} payload bytes; the peer resends it",
                    ip[0], ip[1], ip[2], ip[3], seg.src_port, n, why, ip_total, f.len() - ETH_LEN,
                    frag_word, seg.seq, seg.payload.len()));
            }
            if why == "the TCP checksum is wrong" && !seg.payload.is_empty() {
                self.keep_damaged(ctx, f, &seg, n);
            }
            return 0;
        }
        if self.damaged_len != 0 && seg.seq == self.damaged_seq
            && self.damaged_from == (seg.src_ip, seg.src_port) && !seg.payload.is_empty() {
            self.compare_resend(ctx, seg.payload);
        }
        let now = self.now_ms(ctx).unwrap_or(0);

        let (lp, rip, rp) = (seg.dst_port, seg.src_ip, seg.src_port);
        // Counted BEFORE the borrow: `find` takes `&mut self`, so the counter cannot be touched
        // while `c` is alive. Asking first and incrementing on the answer keeps both.
        let matched = self.find(lp, &rip, rp).is_some();
        if matched { self.stat_matched = self.stat_matched.saturating_add(1); }

        // ---- PASSIVE OPEN: a SYN for a port we answer on ----
        //
        // No connection matches, so before dropping the segment, ask whether we are LISTENING on the
        // port it is addressed to. This is the whole of accept as far as the protocol is concerned:
        // a slot is taken, the peer's sequence space is adopted, and a SYN-ACK is owed.
        //
        // A SYN with ACK set is not an opening SYN - it is an answer to a connection we never
        // started, which RFC 793 says to reject rather than adopt. Dropping it is the narrower
        // response and costs the peer only its own timeout.
        if !matched && seg.flags & SYN != 0 && seg.flags & ACK == 0 && self.listening_on(lp) {
            // THE PEER'S MAC COMES FROM THE FRAME, not from ARP. The segment arrived from that
            // address, so it is by construction the right one to answer - no resolution, no
            // gateway-versus-on-link question, and none of the day this cost when `connect` had to
            // work it out. The source MAC of a frame that reached us is the one fact we never have
            // to ask for.
            let mut pmac = [0u8; 6];
            pmac.copy_from_slice(&f[6..12]);
            let iss = (godspeed::driver::wait::ticks(ctx) as u32) ^ 0x7a7a_0000;
            let mss = seg.mss;
            let ws = seg.ws;
            let sack_ok = seg.sack_ok;
            let wnd = seg.wnd;
            let sseq = seg.seq;
            let i = match self.free_slot() {
                Some(i) => i,
                // The table is full. Dropping is correct and deliberate: the peer retries, and by
                // then a slot may have freed. A RST would be ruder and tells it nothing useful.
                //
                // SAID OUT LOUD, though: from the peer's side a refused connection and a machine
                // that is not there look identical, and from this side it is the difference between
                // "nobody called" and "somebody called and we had no room" (§26.7).
                None => {
                    self.refused = true;
                    ctx.log_fmt(format_args!(
                        "net-stack: refused a connection from {}.{}.{}.{}:{} on port {} - the connection table is full",
                        rip[0], rip[1], rip[2], rip[3], rp, lp));
                    return 0;
                }
            };
            let c = &mut self.conns[i];
            c.reset();
            c.accepted = true;
            c.sack_ok = sack_ok;
            c.peer_mac = pmac;
            c.local_port = lp;
            c.remote_ip = rip;
            c.remote_port = rp;
            c.iss = iss;
            c.snd_una = iss;
            c.snd_nxt = iss.wrapping_add(1);       // our SYN takes one sequence number
            c.rcv_nxt = sseq.wrapping_add(1);      // ...and so does theirs
            c.snd_wnd = wnd as u32;                // a SYN's window is never scaled
            // SCALING ONLY IF THE PEER OFFERED IT: our SYN-ACK answers with ours, and both are then in force.
            if let Some(shift) = ws {
                c.peer_ws = Some(shift);
                c.snd_shift = shift;
                c.rcv_shift = c.our_ws();
            }
            if let Some(m) = mss { if m >= 88 { c.snd_mss = m; } }
            c.cc_open();
            c.state = State::SynReceived;
            c.rto_ms = RTO_MIN_MS;
            c.retx_at_ms = now + RTO_MIN_MS;
            c.state_deadline_ms = now + 10_000;    // a handshake that never completes must end
            // OWED, NOT SENT - `on_frame` never transmits. `poll_one` sends the SYN-ACK on its next
            // pass, which is the separation that cost a day of hardware debugging to find.
            c.ack_due = true;
            self.stat_matched = self.stat_matched.saturating_add(1);
            // ANNOUNCE THE ATTEMPT, not just the success. A SYN that arrives and a handshake that
            // completes are different events, and the gap between them is where a passive open
            // fails - so both are logged. Without this, "the SYN never arrived" and "the SYN
            // arrived and we never answered" are the same silence.
            ctx.log_fmt(format_args!(
                "net-stack: inbound connection from {}.{}.{}.{}:{} on port {} - answering",
                rip[0], rip[1], rip[2], rip[3], rp, lp));
            return 0;
        }

        // By index into `conns` rather than through `find`, so `spent` - a field beside it - can be counted
        // into while `c` is held (the data segments, below).
        let Some(ci) = self.conns.iter().position(|c| {
            c.state != State::Closed && c.local_port == lp && c.remote_port == rp && c.remote_ip == rip
        }) else { return 0 };
        let c = &mut self.conns[ci];

        // A RST ends the connection, and the reason is kept. Anything else about this segment is
        // moot once the peer has refused.
        if seg.flags & RST != 0 {
            c.fault = Fault::Reset;
            c.state = State::Closed;
            return 0;
        }

        let mut need_ack = false;

        if c.state == State::SynSent {
            if seg.flags & SYN != 0 && seg.flags & ACK != 0 {
                if seg.ack != c.snd_nxt {
                    // Acknowledging something we never sent. Drop the connection rather than adopt
                    // its sequence space. A RST would be politer and is deliberately not sent: this
                    // function no longer transmits at all, and a peer that acknowledged phantom data
                    // will time out on its own. Recorded as a narrowing (§26.14).
                    c.fault = Fault::Reset;
                    c.state = State::Closed;
                    return 0;
                }
                c.snd_una = seg.ack;
                c.resend = Resend::at(seg.ack);
                c.sack_ok = seg.sack_ok;
                c.rcv_nxt = seg.seq.wrapping_add(1);
                c.snd_wnd = seg.wnd as u32;            // a SYN's window is never scaled
                // Our SYN offered a scale; it is in force only if the answer carries one too (RFC 7323 2.2).
                match seg.ws {
                    Some(shift) => { c.snd_shift = shift; c.rcv_shift = c.our_ws(); }
                    None => { c.snd_shift = 0; c.rcv_shift = 0; }
                }
                // The peer's segment size is settled HERE and nowhere else: the SYN-ACK is the only
                // segment that carries it, and everything sent afterwards is sized by it. A peer
                // that offered nothing keeps the RFC 1122 default of 536 rather than our own 1460,
                // which would be a guess about a path we cannot see.
                if let Some(m) = seg.mss { if m >= 88 { c.snd_mss = m; } }
                // Slow start begins now, not at `connect`: the initial window is a multiple of the
                // segment size, and until this moment the segment size was unknown.
                c.cc_open();
                c.state = State::Established;
                c.retx_at_ms = 0;
                c.retx_count = 0;
                c.state_deadline_ms = 0;
                if c.rtt_timing && now >= c.rtt_timed_at_ms {
                    let r = now - c.rtt_timed_at_ms;
                    c.rtt_sample(r);
                    c.rtt_timing = false;
                }
                need_ack = true;
            }
            // A bare SYN here would be a simultaneous open. Not supported, and saying so is better
            // than half-handling it: the peer's retransmitted SYN will find us still in SynSent and
            // our own SYN retransmission continues, so the connection fails on its deadline rather
            // than entering a state this stack does not implement.
        } else if c.state == State::SynReceived {
            // ---- the third leg of a PASSIVE open ----
            //
            // Their acknowledgement of our SYN-ACK. It must acknowledge exactly the sequence number
            // our SYN consumed; anything else is for a connection we do not have.
            if seg.flags & ACK != 0 && seg.ack == c.snd_nxt {
                c.snd_una = seg.ack;
                c.resend = Resend::at(seg.ack);
                c.snd_wnd = c.peer_window(seg.wnd, false);
                c.state = State::Established;
                c.retx_at_ms = 0;
                c.retx_count = 0;
                c.state_deadline_ms = 0;
                ctx.log_fmt(format_args!(
                    "net-stack: connection from {}.{}.{}.{}:{} is established - waiting to be accepted",
                    rip[0], rip[1], rip[2], rip[3], rp));
                if c.rtt_timing && now >= c.rtt_timed_at_ms {
                    let r = now - c.rtt_timed_at_ms;
                    c.rtt_sample(r);
                    c.rtt_timing = false;
                }
                // The same segment may carry data, and a client that sends immediately after
                // connecting is the common case rather than an exotic one. Falling through to the
                // data path below would mean re-entering this match arm, so it is delivered here.
                if !seg.payload.is_empty() && seg.seq == c.rcv_nxt {
                    deliver(c, seg.seq, seg.payload);
                    c.ack_due = true;
                }
                if seg.flags & FIN != 0
                    && seg.seq.wrapping_add(seg.payload.len() as u32) == c.rcv_nxt {
                    c.rcv_nxt = c.rcv_nxt.wrapping_add(1);
                    c.state = State::CloseWait;
                    c.ack_due = true;
                }
            }
        } else if c.state != State::Closed {
            // ---- acknowledgement ----
            if seg.flags & ACK != 0 {
                if seq_gt(seg.ack, c.snd_una) && seq_le(seg.ack, c.snd_nxt) {
                    let acked = seg.ack.wrapping_sub(c.snd_una) as usize;
                    // `acked` may include the phantom byte of a SYN or FIN, which is not in the
                    // arena. Only real data is dropped from it.
                    let data_acked = acked.min(c.snd_len);
                    c.snd_drop(data_acked);
                    c.snd_una = seg.ack;
                    c.resend.advanced(seg.ack);
                    c.sending.acks = c.sending.acks.wrapping_add(1);
                    c.sending.bytes += data_acked as u64;
                    c.retx_count = 0;
                    // The window has moved, so a shut-window probe is no longer owed.
                    c.probe_at_ms = 0;
                    c.probe_backoff_ms = 0;

                    // ---- congestion control: an acknowledgement of new data ----
                    //
                    // In fast recovery the rule is NewReno's, and the distinction it draws is the
                    // whole reason it exists: recovery ends when everything outstanding when the
                    // loss was detected has been acknowledged, NOT at the first new acknowledgement.
                    // Ending early on a partial acknowledgement treats a second loss in the same
                    // window as a second congestion event and halves the window twice for one.
                    if c.in_recovery {
                        if seq_le(c.recover, seg.ack) {
                            c.in_recovery = false;
                            c.cwnd = c.ssthresh;
                            c.undo_if_nothing_was_lost();
                        } else if !c.sack_ok || c.before_loss.is_some_and(|b| b.2 != c.sending.again) {
                            // A partial acknowledgement: the next hole is now at `snd_una`, so
                            // retransmit from there immediately rather than waiting out the timer. If none was sent
                            // again it filled itself, and the next may too.
                            c.resend.first_is_lost(seg.ack, c.smss() as u32, c.snd_nxt);
                            if !c.sack_ok { c.fast_retx = true; }
                        }
                    } else {
                        c.cc_acked(acked as u32);
                    }
                    c.dup_acks = 0;

                    // KARN'S ALGORITHM: a sample is only valid if the segment being timed was never
                    // retransmitted. `rtt_timing` is cleared on every retransmission, so reaching
                    // here with it still set means this ACK unambiguously belongs to one send.
                    if c.rtt_timing && seq_le(c.rtt_timed_seq, seg.ack) && now >= c.rtt_timed_at_ms {
                        let r = now - c.rtt_timed_at_ms;
                        c.rtt_sample(r);
                        c.rtt_timing = false;
                    }

                    c.retx_at_ms = if c.snd_una == c.snd_nxt { 0 } else { now + c.rto_ms };

                    if c.state == State::FinWait1 && c.snd_una == c.snd_nxt {
                        c.state = State::FinWait2;
                        // ORPHANED, SO BOUNDED: our FIN is acknowledged, everything sent has arrived, and a client
                        // that closed will read nothing more - only the peer's FIN is left, and a server need not
                        // send it soon. With two slots, a fin-wait-2 that waited on it held a slot 9 to 18 s and
                        // the next `godspeed` command was refused (QEMU, 2026-10-19). As Linux bounds an orphan with
                        // its FIN timeout, this one closes after FIN_WAIT_2_MS, inside the wait a connect gives a
                        // closing slot.
                        if c.reader_gone { c.state_deadline_ms = now + FIN_WAIT_2_MS; }
                    } else if c.state == State::LastAck && c.snd_una == c.snd_nxt {
                        c.state = State::Closed;
                        return 0;
                    }
                } else if seg.ack == c.snd_una
                    && seg.payload.is_empty()
                    && seg.flags & (SYN | FIN) == 0
                    && c.peer_window(seg.wnd, false) == c.snd_wnd
                    && c.snd_nxt != c.snd_una
                {
                    // ---- a DUPLICATE acknowledgement (RFC 5681 3.2) ----
                    //
                    // All five conditions matter, and RFC 5681 lists them for a reason: an
                    // acknowledgement that carries data, or opens the window, or acknowledges
                    // something new, is doing a job of its own and is not evidence of loss. Only a
                    // bare repeat, while data is outstanding, means the peer is receiving segments
                    // with a hole in front of them.
                    c.dup_acks = c.dup_acks.saturating_add(1);
                    if c.in_recovery {
                        // Each further duplicate is one segment that has LEFT the network, so the
                        // window may open by one to keep data flowing during recovery. A peer that says
                        // what it holds is counted by that instead (`on_its_way`).
                        let s = c.smss() as u32;
                        if !c.sack_ok { c.cwnd = c.cwnd.saturating_add(s); }
                    } else if c.dup_acks == 3 && !c.resend.is_after_timeout() {
                        // FAST RETRANSMIT. Three duplicates is the point at which reordering stops
                        // being the likelier explanation, and waiting for the retransmission timer
                        // costs at least RTO_MIN_MS for something the peer has already told us
                        // about. This is the single largest practical win in this whole change on a
                        // link that drops anything.
                        c.recover_now();
                    }
                }
                // WHAT THE PEER HOLDS PAST A HOLE. More than two segments' worth of it says that the hole is a loss and
                // not a segment overtaken (RFC 6675), without waiting for three acknowledgements that look alike.
                if c.sack_ok {
                    let (from, to) = seg.sacks[0];
                    if from != to && seq_le(to, seg.ack) {
                        c.sending.twice += 1;
                        c.undo_if_nothing_was_lost();
                    }
                    for &(from, to) in &seg.sacks { c.resend.hold(c.snd_una, c.snd_nxt, from, to); }
                    let lost = c.resend.judge(c.snd_una, c.smss() as u32);
                    if lost && !c.in_recovery && !c.resend.is_after_timeout() { c.recover_now(); }
                }
                c.snd_wnd = c.peer_window(seg.wnd, seg.flags & SYN != 0);
            }

            // ---- data ----
            if !seg.payload.is_empty() && c.state != State::TimeWait {
                if self.spent.since != 0 {
                    let s = &mut self.spent;
                    if seg.seq == c.rcv_nxt {
                        s.seg_next = s.seg_next.saturating_add(1);
                    } else if seq_gt(seg.seq, c.rcv_nxt) {
                        if seq_lt(seg.seq, c.rcv_nxt.wrapping_add(c.window())) {
                            s.seg_ahead = s.seg_ahead.saturating_add(1);
                        } else {
                            s.seg_past = s.seg_past.saturating_add(1);
                        }
                    } else {
                        s.seg_old = s.seg_old.saturating_add(1);
                    }
                    let win = c.window() as usize;
                    if win < 2 * c.smss() {
                        s.win_low = s.win_low.saturating_add(1);
                    }
                    s.unread_max = s.unread_max.max((c.rcv_cap() - win) as u32);
                }
                if seg.seq == c.rcv_nxt {
                    let had_hole = c.ooo_n > 0;
                    let before = c.rcv_nxt;
                    deliver(c, seg.seq, seg.payload);
                    // IN ORDER, AND NOTHING WAS MISSING: acknowledged in a while (`ACK_EVERY`). A segment that
                    // fills a hole, or that the arena had no room for, is news and is answered now.
                    let took = c.rcv_nxt.wrapping_sub(before);
                    c.ack_owed = c.ack_owed.saturating_add(took);
                    if had_hole || took < seg.payload.len() as u32 || c.ack_owed >= ACK_EVERY {
                        need_ack = true;
                    }
                } else {
                    if seq_gt(seg.seq, c.rcv_nxt)
                        && seq_lt(seg.seq, c.rcv_nxt.wrapping_add(c.window())) {
                        hold_ooo(c, seg.seq, seg.payload);
                    }
                    // Out of order, or a duplicate below rcv_nxt (dropped, still acknowledged: the peer is
                    // retransmitting because it did not hear us, and staying silent repeats that). Both at once:
                    // the duplicate acknowledgements are how the sender learns of a loss.
                    need_ack = true;
                }
            }

            // How long the data waits behind a gap (`Spent::gap_ms`): opened when out-of-order data is first
            // held, closed when the gap is filled.
            if c.ooo_n > 0 && c.gap_since_ms == 0 {
                c.gap_since_ms = now.max(1);
            } else if c.ooo_n == 0 && c.gap_since_ms != 0 {
                let waited = now.saturating_sub(c.gap_since_ms);
                c.gap_since_ms = 0;
                if self.spent.since != 0 {
                    let s = &mut self.spent;
                    s.gaps = s.gaps.saturating_add(1);
                    s.gap_ms = s.gap_ms.saturating_add(waited);
                    s.gap_max_ms = s.gap_max_ms.max(waited);
                }
            }

            // ---- FIN, only when it is the next thing in sequence ----
            let fin_seq = seg.seq.wrapping_add(seg.payload.len() as u32);
            if seg.flags & FIN != 0 && fin_seq == c.rcv_nxt {
                c.rcv_nxt = c.rcv_nxt.wrapping_add(1);
                c.state = match c.state {
                    State::Established => State::CloseWait,
                    // Simultaneous close. Treated as TIME_WAIT rather than adding a CLOSING state:
                    // our FIN is either already acknowledged or will be retransmitted, and the quiet
                    // period is the part that matters. Recorded as a deliberate narrowing (§26.14).
                    State::FinWait1 | State::FinWait2 => {
                        c.state_deadline_ms = now + 2_000;
                        State::TimeWait
                    }
                    s => s,
                };
                need_ack = true;
            }
        }

        // OWED, NOT SENT. See `ack_due`: transmitting from here means a nested request/reply on a
        // single-slot endpoint, and the acknowledgement silently never leaves.
        if need_ack { c.ack_due = true; }
        let _ = out;
        0
    }

    /// Advance connection `i` by one step: expire a deadline, retransmit if due, or send whatever the
    /// peer's window allows. Returns a frame length in `out`, or 0.
    ///
    /// ONE frame per call, deliberately. The caller loops a bounded number of times, so a connection
    /// with a full send arena cannot hold the poll step for an unbounded stretch.
    pub fn poll_one(&mut self, ctx: &ServiceContext, net: &Net, i: usize, out: &mut [u8]) -> usize {
        let now = match self.now_ms(ctx) { Some(n) => n, None => 0 };
        let has_clock = self.have_clock();
        let c = &mut self.conns[i];
        if c.state == State::Closed { return 0; }

        // ---- deadlines ----
        if has_clock && c.state_deadline_ms != 0 && now >= c.state_deadline_ms {
            match c.state {
                State::SynSent => { c.fault = Fault::ConnectTimeout; c.state = State::Closed; return 0; }
                State::TimeWait => { c.state = State::Closed; return 0; }
                State::FinWait2 => { c.state = State::Closed; return 0; }
                _ => c.state_deadline_ms = 0,
            }
        }

        // ---- fast retransmit ----
        //
        // Before the timer below, deliberately: the whole value of fast retransmit is that it does
        // not wait for it. Three duplicate acknowledgements are the peer saying it has a hole, and
        // the hole is always at `snd_una` - so that is what goes back out, once, without touching
        // the retransmission counter. This is not a timeout and must not be counted as one, or a
        // link that reorders would close a healthy connection on `MAX_RETX`.
        if c.fast_retx {
            // Without SACK the hole at `snd_una` goes again each time, whatever went before.
            if !c.sack_ok { c.resend.again_from(c.snd_una); }
            let piece = c.lost_piece();
            c.fast_retx = false;
            if let Some(piece) = piece { return c.send_again(net, now, piece, out); }
        }

        // ---- retransmission ----
        //
        // NOT WHILE FRAMES WAIT TO BE READ: the acknowledgement may be among them. For one timeout more at the most.
        // Nor for a SYN-ACK, which is below: taken here, its timer was used up and nothing was sent (`backlog/fixed/215`).
        let due = if self.more_to_read { c.retx_at_ms + c.rto_ms } else { c.retx_at_ms };
        if c.state != State::SynReceived && has_clock && c.retx_at_ms != 0 && now >= due {
            c.retx_count += 1;
            if c.retx_count > MAX_RETX {
                c.fault = Fault::RetxExhausted;
                c.state = State::Closed;
                return 0;
            }
            // Exponential backoff, clamped. The clamp is what makes this bounded rather than
            // merely finite (§26.6).
            c.rto_ms = (c.rto_ms * 2).min(RTO_MAX_MS);
            c.retx_at_ms = now + c.rto_ms;
            c.rtt_timing = false;                         // Karn: this ACK cannot be timed

            // RFC 5681 3.1: a timeout is the strongest evidence of congestion there is, so the
            // window collapses to ONE segment and slow start begins again. Fast recovery, if it was
            // running, is abandoned - the duplicate acknowledgements it was built on have stopped
            // arriving, which is what the timeout means.
            c.timed_out();

            if c.state == State::SynSent {
                let w = c.adv(true);
                let ws = c.our_ws();
                return emit_opts(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                               c.local_port, c.remote_port, c.iss, 0, SYN, w, &syn_opts(SYN, Some(ws), true), &[]);
            }
            if let Some(piece) = c.lost_piece() { return c.send_again(net, now, piece, out); }
            // Nothing buffered, so the unacknowledged thing is our FIN.
            if matches!(c.state, State::FinWait1 | State::LastAck) {
                let w = c.adv(false);
                return emit(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                            c.local_port, c.remote_port, c.snd_nxt.wrapping_sub(1), c.rcv_nxt,
                            ACK | FIN, w, &[]);
            }
            return 0;
        }

        // ---- the SYN-ACK a passive open owes, and its retransmission ----
        //
        // Before the ordinary acknowledgement path, because in `SynReceived` there is no ordinary
        // acknowledgement to send: the peer is waiting on a SYN-ACK and nothing else will do.
        if c.state == State::SynReceived {
            let due = c.ack_due || (has_clock && c.retx_at_ms != 0 && now >= c.retx_at_ms);
            if !due { return 0; }
            if has_clock && c.retx_at_ms != 0 && now >= c.retx_at_ms {
                c.retx_count += 1;
                if c.retx_count > MAX_RETX {
                    c.fault = Fault::RetxExhausted;
                    c.state = State::Closed;
                    return 0;
                }
                c.rto_ms = (c.rto_ms * 2).min(RTO_MAX_MS);
                c.retx_at_ms = now + c.rto_ms;
            }
            c.ack_due = false;
            let w = c.adv(true);
            let ws = c.peer_ws.map(|_| c.rcv_shift);
            return emit_opts(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                           c.local_port, c.remote_port, c.iss, c.rcv_nxt, SYN | ACK, w, &syn_opts(SYN, ws, c.sack_ok), &[]);
        }

        // ---- the acknowledgement owed from the last inbound segment ----
        //
        // Before new data (a retransmission that was due has already gone out above): the peer is
        // waiting on this to complete its handshake or to release its window, and anything else we
        // might send is less urgent than the thing it is blocked on.
        if c.ack_due {
            c.ack_due = false;
            let w = c.adv(false);
            return emit(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                        c.local_port, c.remote_port, c.snd_nxt, c.rcv_nxt, ACK, w, &[]);
        }

        // ---- window update: tell the peer the arena has drained ----
        //
        // RFC 1122 4.2.2.17, and the reason it is not optional here: the advertised window IS the
        // free space in a FIXED arena, so a reply larger than the arena necessarily shuts the window
        // partway through. Once the client reads, the space is back - and a peer that is not told
        // stays throttled at the old figure until something else makes it ask. Sent when at least a
        // segment's worth has opened up, so a byte-at-a-time reader cannot turn this into a storm of
        // ACKs (the silly-window problem, from the other side).
        if matches!(c.state, State::Established | State::CloseWait | State::FinWait1 | State::FinWait2) {
            // THE THRESHOLD IS min(MSS, arena/2), not MSS (RFC 1122 4.2.2.17). With MSS 1460 and
            // a 2048-byte arena the window can NEVER reopen by a full MSS after a single segment -
            // 2048 - 1440 = 608, then 1440 - which is less than 1460. So an MSS-only threshold makes
            // this branch unreachable on exactly the buffer sizes this stack uses, and the first
            // version of it was: the fix changed nothing and the reply still arrived truncated at
            // 1440 of 2888 bytes.
            // AGAINST WHAT CAN BE TOLD, not the free space. With a peer that does not scale (QEMU's user
            // network does not), the field stops at 64 KiB of a 256 KiB arena: comparing the free space sent
            // an update on every poll, forever, and since this comes before new data the TLS ClientHello was
            // never sent at all (2026-10-18, read off the capture).
            // A LARGE ARENA WAITS FOR AN ACKNOWLEDGEMENT'S WORTH (`ACK_EVERY`). A client reads 4 KiB at a time, so
            // at one MSS every read sent an update of its own: three quarters of the frames a 25 MiB download sent
            // on the VisionFive, about 200 us each. A small arena keeps the rule above, where waiting would stall it.
            let cap = c.rcv_cap() as u32;
            let step = if cap >= 8 * ACK_EVERY { ACK_EVERY } else { (MSS as u32).min(cap / 2) };
            if c.advertisable().saturating_sub(c.last_adv) >= step {
                let w = c.adv(false);
                return emit(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                            c.local_port, c.remote_port, c.snd_nxt, c.rcv_nxt, ACK, w, &[]);
            }
        }

        // ---- the pieces that are lost, one after the other, as far as the congestion window goes ----
        if let Some(piece) = c.lost_piece() { return c.send_again(net, now, piece, out); }

        if !matches!(c.state, State::Established | State::CloseWait) { return 0; }

        // ---- new data, within the peer's window ----
        let sent_off = c.snd_nxt.wrapping_sub(c.snd_una) as usize;
        if sent_off < c.snd_len {
            // Sending by the receiver's window alone is what this stack did, and it means answering the first
            // window by putting all of it on the wire at once.
            let allowed = c.allowed();
            if allowed > 0 {
                c.probe_at_ms = 0;
                let n = (c.snd_len - sent_off).min(c.smss()).min(allowed);
                if n > 0 {
                    let mut tmp = [0u8; MSS];
                    c.snd_copy(sent_off, &mut tmp[..n]);
                    let seq = c.snd_nxt;
                    c.snd_nxt = c.snd_nxt.wrapping_add(n as u32);
                    if !c.rtt_timing {
                        c.rtt_timing = true;
                        c.rtt_timed_seq = c.snd_nxt;
                        c.rtt_timed_at_ms = now;
                    }
                    if c.retx_at_ms == 0 { c.retx_at_ms = now + c.rto_ms; }
                    let w = c.adv(false);
                    return emit(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                                c.local_port, c.remote_port, seq, c.rcv_nxt, ACK | PSH, w, &tmp[..n]);
                }
            }
            // ---- the peer's window is shut: PROBE it (RFC 1122 §4.2.2.17) ----
            //
            // This used to return 0 and say a real stack probes here. It does, and this one now
            // does, because the gap was real rather than theoretical: a window update is a bare
            // acknowledgement, nobody retransmits a bare acknowledgement, and with everything we
            // sent already acknowledged there is no retransmission timer armed to cover its loss.
            // Both sides then wait forever, each correctly.
            //
            // Only when it is the RECEIVER holding us, not the congestion window - a shut congestion
            // window is our own doing and its timer is the retransmission timer.
            if has_clock && c.snd_wnd == 0 {
                if c.probe_at_ms == 0 {
                    c.probe_backoff_ms = c.rto_ms;
                    c.probe_at_ms = now + c.probe_backoff_ms;
                } else if now >= c.probe_at_ms {
                    // Backoff, clamped, so an unresponsive peer costs a probe now and then rather
                    // than a stream of them (§26.6).
                    c.probe_backoff_ms = (c.probe_backoff_ms * 2).max(RTO_MIN_MS).min(RTO_MAX_MS);
                    c.probe_at_ms = now + c.probe_backoff_ms;
                    // ONE byte, deliberately beyond the window the peer advertised. That is what
                    // makes it a probe: the peer must answer it, either by accepting the byte (the
                    // window had reopened and the update was lost) or by repeating the zero window
                    // (it really is still full). Either answer un-sticks us.
                    //
                    // `snd_nxt` advances, because this is real data and not a ghost - an
                    // acknowledgement for it must pass the `seq_le(seg.ack, c.snd_nxt)` test above
                    // or it would be discarded as acknowledging something never sent. Advancing it
                    // also arms the retransmission timer, which is what bounds this against a peer
                    // that has silently gone away.
                    let mut b = [0u8; 1];
                    c.snd_copy(sent_off, &mut b);
                    let seq = c.snd_nxt;
                    c.snd_nxt = c.snd_nxt.wrapping_add(1);
                    if c.retx_at_ms == 0 { c.retx_at_ms = now + c.rto_ms; }
                    let w = c.adv(false);
                    return emit(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                                c.local_port, c.remote_port, seq, c.rcv_nxt, ACK, w, &b);
                }
            }
            return 0;
        }

        // ---- close, only once everything accepted from the client has been sent ----
        if c.close_pending && sent_off == c.snd_len {
            c.close_pending = false;
            let seq = c.snd_nxt;
            c.snd_nxt = c.snd_nxt.wrapping_add(1);
            c.state = if c.state == State::CloseWait { State::LastAck } else { State::FinWait1 };
            if c.retx_at_ms == 0 { c.retx_at_ms = now + c.rto_ms; }
            let w = c.adv(false);
            return emit(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                        c.local_port, c.remote_port, seq, c.rcv_nxt, ACK | FIN, w, &[]);
        }
        0
    }

    /// The SYN that opens a connection. Separate from `poll_one` because the first transmission is
    /// not a retransmission and must start the RTT timer.
    pub fn syn_frame(&mut self, ctx: &ServiceContext, net: &Net, i: usize, out: &mut [u8]) -> usize {
        let now = self.now_ms(ctx).unwrap_or(0);
        let c = &mut self.conns[i];
        c.rtt_timing = true;
        c.rtt_timed_seq = c.snd_nxt;
        c.rtt_timed_at_ms = now;
        let w = c.adv(true);
        let ws = c.our_ws();
        emit_opts(out, &c.peer_mac, &net.our_mac, &net.our_ip, &c.remote_ip,
                c.local_port, c.remote_port, c.iss, 0, SYN, w, &syn_opts(SYN, Some(ws), true), &[])
    }

    /// Say once, loudly, that timers are inert. `backlog/not_required/27`: without a calibrated clock a deadline
    /// collapses to now, so rather than pretend to a retransmission schedule this reports the
    /// limitation and keeps going with what still works (in-order delivery driven by the peer).
    pub fn warn_if_no_clock(&mut self, ctx: &ServiceContext) {
        if self.cyc_per_ms == 0 && !self.warned_no_clock {
            self.warned_no_clock = true;
            ctx.log("net-stack: tcp - NO CALIBRATED CLOCK, so retransmission and connect timeouts \
                     are INERT on this port (backlog/not_required/27). Connections still work while the peer is \
                     answering; a lost segment will not be resent.");
        }
    }
}
