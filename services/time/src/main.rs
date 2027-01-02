// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
#![no_std]
#![no_main]
//! `time` - the wall clock as a SERVICE, not a kernel responsibility.
//!
//! **Why this exists.** §4.3 names six kernel responsibilities and timekeeping is not among them, yet
//! `kernel/src/clock.rs` and `kernel/src/wallclock.rs` held the epoch conversion, the plausibility
//! window, the clock's provenance and its floor - 327 lines of policy in ring 0 (finding C1-6).
//!
//! **What actually moved, because the sentence above reads as a clean removal and it was partial**
//! (Audit 7, 2026-09-23). `wallclock.rs` is DELETED: the provenance and the floor - which reading to
//! believe, and what to refuse to go below - are POLICY, they are this service's, and they left.
//! `kernel/src/clock.rs` REMAINS, holding `epoch_secs` (the packed-RTC-to-Unix conversion) and the
//! 2020..2100 plausibility window, both pure functions over values the arch RTC reader already has.
//! They stay because the kernel's own uptime accounting consumes them before any service exists, so
//! moving them would make a kernel fact depend on a restartable service - the §11.4 argument, one
//! layer along. They are arithmetic and constants rather than judgement, which is the line §26.10
//! actually draws; but two of the four things this paragraph names are still in ring 0 and saying
//! otherwise would be the tidier claim rather than the true one.
//!
//! **What the kernel keeps, and why.** The x86 CMOS RTC answers on port I/O (0x70/0x71), which a
//! service cannot reach; on ARM the equivalent is an MMIO register the kernel already maps. So the
//! kernel keeps the REGISTER READ - a hardware fact, like enumerating PCI - and this service owns what
//! the read MEANS: converting it, deciding whether to believe it, remembering where it came from, and
//! refusing to go backwards. Transport in the kernel, interpretation in a service, the same split that
//! took USB out of the kernel.
//!
//! **What it owns.** The current epoch, its source (RTC or network), when it was last synced, and the
//! floor. All of that is state with an owner: this task. None of it is a `static`.
//!
//! **Slice 1 of 3** (the C1-6 commandment walk; see `audits/userspace-audit.md` Audit 11): the service exists and owns the policy, reading the
//! raw RTC through the kernel query that already exists. Slice 2 moves the shell and `net-stack` onto
//! it; slice 3 deletes the kernel's two modules, the `SetClock` syscall and the wall-clock queries -
//! the first time in this audit a pinned kernel surface gets SMALLER. (Note 2026-10-09: all three
//! slices are done, with `kernel/src/clock.rs` kept as the paragraph above records, and since
//! 2026-10-01 this service also runs the NTP exchange itself - `net-stack` no longer calls it.)

mod ntp_file;

use godspeed::{ipc::Message, ServiceContext};

use godspeed as gs;

/// The protocol. One byte of opcode, because the reply shape differs per op and a shared opcode space
/// is how two protocols on one endpoint collide (the lesson from `dwc2` serving block and frames).
pub const OP_NOW: u8 = 1; // -> [ok, epoch(8, le), source, age(8, le)]  age = -1 when never synced
/// RETIRED 2026-10-01, answered `[0]`. It let any client of this service set the clock; the only caller was
/// `net-stack` pushing an SNTP result, and this service now fetches and checks that result itself.
pub const OP_SET: u8 = 2;
pub const OP_FLOOR_GET: u8 = 3; // -> [ok, floor(8, le)]
/// RETIRED 2026-10-16, answered `[0]`. It let any client of this service raise the clock floor to any
/// value, and the floor only ever rises and is persisted, so one message could push the machine's date
/// years ahead for good (`docs/developer-services-design.md` 3.3). Its only caller was the shell seeding
/// the floor from `/system/services/time/floor` - this service's own file, which it already reads itself.
/// The floor is now set by this service alone: from that file, and from the clock readings it takes.
pub const OP_FLOOR_SET: u8 = 4;
/// Fetch the network time NOW (`date sync`). -> `[1]` once a query is on its way (or already was), `[0]` if it
/// could not be sent. The answer is NOT waited for: the caller watches the sync age in `OP_NOW` change.
pub const OP_SYNC: u8 = 5;

pub const SRC_UNSET: u8 = 0;
pub const SRC_RTC: u8 = 1;
pub const SRC_NTP: u8 = 2;
/// The clock started from the persisted floor (`/system/services/time/floor`) - no RTC and no network yet. It is a real
/// reading, and knowing it came from the floor is what stops it being mistaken for a synced one.
pub const SRC_FLOOR: u8 = 3;

/// The plausible-epoch window: 2020-01-01 .. 2100-01-01.
///
/// A reading outside it is not a clock, it is a misread - and believing one is how a machine ends up
/// reporting a file from 1970 or 4383 days of uptime. Carried across from the kernel unchanged.
const MIN_PLAUSIBLE: i64 = 1_577_836_800;
const MAX_PLAUSIBLE: i64 = 4_102_444_800;

/// Everything this service owns. One struct, one owner, no statics (Invariant 9).
struct Clock {
    /// Last epoch we were willing to believe. 0 = nothing believed yet.
    last: i64,
    /// Where `last` came from.
    source: u8,
    /// Monotonic seconds at the last network sync, for reporting sync age.
    synced_at: i64,
    /// Monotonic seconds at the moment `last` was established. THE CLOCK ADVANCES FROM HERE.
    ///
    /// Without this the clock did not tick. `now` took the hardware reading, and on a board with no RTC
    /// that reading is implausible, so it fell back to `last` - which it then only ever replaced with
    /// something LARGER. Nothing produced anything larger, so `last` stayed exactly where it was set.
    /// `date sync` fetched the true time, stored it, reported success, and `date` returned that same
    /// second for the rest of the boot. The clock was correct once and frozen thereafter.
    ///
    /// A wall clock with no RTC is a base plus elapsed time, and this is the base's other half.
    base_mono: i64,
    /// The clock never reads below this. Persisted by whoever holds storage, handed back on boot.
    floor: i64,
}

impl Clock {
    const fn new() -> Self {
        Self { last: 0, source: SRC_UNSET, synced_at: 0, base_mono: 0, floor: 0 }
    }

    /// Reject a reading that moved BACKWARDS or jumped more than a day forward.
    ///
    /// A CMOS misread on an in-range year slips past a plausibility check but not past this: time does
    /// not run backwards, and a real clock does not gain a day between two reads seconds apart. Ported
    /// from the kernel's `clock::deglitch_epoch` unchanged, because it was already right - it was only
    /// in the wrong place.
    fn deglitch(&self, raw: i64) -> i64 {
        if self.last == 0 {
            return raw;
        }
        if raw < self.last || raw > self.last + 86_400 {
            return self.last;
        }
        raw
    }

    /// The current epoch: the network's, once there is one, and the time since; then the machine's own clock; then the persisted floor; then nothing.
    ///
    /// The machine's own clock came first until 2027-01-01, so on a PC the network's time was forgotten at the next reading. The T630, whose own is 56
    /// minutes fast, said the wrong time and `ntp` beside it (`backlog/fixed/289`).
    fn now(&mut self, ctx: &ServiceContext) -> i64 {
        let mono = gs::task::epoch_secs_monotonic(ctx);
        let raw = gs::task::datetime(ctx).epoch_secs();

        // 1. A HARDWARE RTC, where there is one and the network has said nothing. Firmware may have left it at any time at all, or in
        //    the time of some zone. An implausible reading is not a clock, it is a misread.
        if self.source != SRC_NTP && (MIN_PLAUSIBLE..MAX_PLAUSIBLE).contains(&raw) {
            let v = self.deglitch(raw).max(self.floor);
            self.last = v;
            self.base_mono = mono;
            if self.source == SRC_UNSET {
                self.source = SRC_RTC;
            }
            return self.last;
        }

        // 2/3. NO RTC to go by, so the clock is a base plus the time elapsed since it was set - from the network
        //      if we have been told, otherwise from the persisted floor. This is the half that was
        //      missing: without it the reading never moved off whatever set it.
        if self.last == 0 && self.floor > 0 {
            self.last = self.floor;
            self.base_mono = mono;
            self.source = SRC_FLOOR;
        }
        if self.last == 0 {
            return 0;                       // 4. nothing to believe yet, and saying 0 says exactly that
        }
        let elapsed = (mono - self.base_mono).max(0);
        (self.last + elapsed).max(self.floor)
    }

    /// Accept a network reading (SNTP). Refused if implausible - a bad server does not get to move the
    /// clock to 1970, and saying so is better than silently ignoring it.
    fn set_network(&mut self, ctx: &ServiceContext, epoch: i64) -> bool {
        if !(MIN_PLAUSIBLE..MAX_PLAUSIBLE).contains(&epoch) {
            ctx.log_fmt(format_args!(
                "time: refusing network epoch {} - outside the plausible window", epoch));
            return false;
        }
        self.last = epoch;
        self.source = SRC_NTP;
        self.synced_at = gs::task::epoch_secs_monotonic(ctx);
        // RE-BASE. `now` advances from (`last`, `base_mono`), so a new reading without a new base would
        // be instantly re-aged by however long the service had been up.
        self.base_mono = self.synced_at;
        ctx.log_fmt(format_args!("time: wall clock set from the network ({})", epoch));
        // The floor is not lowered for it: whoever can answer for the time server could otherwise turn the clock back to when an old certificate was good.
        if epoch < self.floor {
            ctx.log_fmt(format_args!("time: that is {} s before the earliest time recorded on this machine, which is kept until then. If the network is right, \
                delete /system/services/time/floor and restart `time`", self.floor - epoch));
        }
        true
    }
}

/// `slow-replies` (TEST BUILDS ONLY): hold the reply, so `osdev test quit` sees a slow service in QEMU.
#[cfg(feature = "slow-replies")]
fn slow_reply(ctx: &ServiceContext) {
    gs::task::sleep_ms(ctx, 2500);
}

fn reply(ctx: &ServiceContext, cap: gs::cap::Cap, body: &[u8]) {
    #[cfg(feature = "slow-replies")]
    slow_reply(ctx);
    let _ = gs::ipc::reply(ctx, cap, &Message::from_bytes(body));
}

/// Where the clock floor lives on disk: this service's own folder (`docs/filesystem-layout.md`), which it
/// creates before each write - a folder is made by its owner at first use.
const FLOOR_DIR: &[u8] = b"/system/services/time";
const FLOOR_PATH: &[u8] = b"/system/services/time/floor";
/// fs opcodes this service uses. The wire format is [tag, op, path_len, path.., data..].
const FS_OP_WRITE: u8 = 10;
const FS_OP_READ: u8 = 11;
const FS_OP_MKDIR_P: u8 = 18;
const FS_OK: u8 = 0;
/// A READ of a path that does not exist (`fs`'s own `FS_NOTFOUND`). Its writes say "not found" as an
/// `FS_ERR` instead, so this is a READ's answer only.
const FS_NOTFOUND: u8 = 2;
/// Telling `fs` the wall clock: `[FS_CLOCK_PUSH, epoch:i64]`, one way, no reply capability.
/// Mirrors `FS_CLOCK_PUSH` in `fs`, where the reasoning for it being a push is written out.
const FS_CLOCK_PUSH: u8 = 0xC1;

/// Our NTP query's correlation tag, echoed by `net-stack` at byte 0 of its op-12 answer. Distinct from the
/// floor tags and from 0, for the same reasons they are.
const TAG_NTP: u8 = 0xE1;

/// `net-stack`'s UDP ask (op 12): `[tag, patience_secs, 12, wait_secs, ip(4), port(2), datagram..]`, answered
/// `[tag, status, payload..]` when the reply arrives - while it goes on serving everyone else.
const NS_OP_UDP_ASK: u8 = 12;
const NS_ASK_OK: u8 = 1;
/// How long `net-stack` holds the ask open for the server's answer.
const NTP_WAIT_SECS: u8 = 3;
/// How long WE wait before treating the query as lost - `net-stack` restarted and took the ask with it, or
/// its answer was dropped. Past this a new query may go out; an answer to the old one is then refused by
/// its nonce, so a late arrival cannot be mistaken for the new question's answer.
const NTP_GIVE_UP_SECS: i64 = 8;
// THE SERVER ASKED IS A SETTING, `/system/services/time/ntp` (`ntp_file`), and no longer a constant here:
// changing it is editing a file, not rebuilding the image (2026-10-16). Read at start, with the floor's
// paced retries, and again at every `date sync`; until the file has answered either way nothing is asked,
// so a server the operator replaced is never asked once at boot. See `NtpCfg`.

/// Seconds between the NTP epoch (1900) and the Unix epoch (1970).
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// One NTP query in flight. The NONCE binds the answer to this question (RFC 4330 section 5): it goes out
/// in the transmit timestamp and a real server echoes it in the originate timestamp, so a stray or forged
/// datagram, or the late answer to a question already given up on, does not set the clock.
#[derive(Clone, Copy)]
struct NtpAsk {
    nonce: [u8; 8],
    sent_at: i64,
}

/// Which NTP server to ask, as far as the settings file has said.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NtpCfg {
    /// `fs` has not answered the read yet: nothing is asked.
    Unread,
    /// The server to ask: the file's, or the default when there is no file (one is then written) or no
    /// disk to hold one.
    Use([u8; 4]),
    /// The file does not say one address. Nothing is asked until it does - a typo is never quietly
    /// replaced by the default - and the log says which line, once.
    Refused,
}

/// Ask `fs` for the NTP setting. Non-blocking: the answer arrives later, tagged.
fn ntp_cfg_load(ctx: &ServiceContext) -> bool {
    let mut req = [0u8; 64];
    req[0] = TAG_NTP_CFG_READ;
    req[1] = FS_OP_READ;
    req[2] = ntp_file::PATH.len() as u8;
    req[3..3 + ntp_file::PATH.len()].copy_from_slice(ntp_file::PATH);
    fs_send_noblock(ctx, &req[..3 + ntp_file::PATH.len()])
}

/// Write the default setting where there is none, so the file shows the server in effect. Non-blocking;
/// the folder first, as for the floor.
fn ntp_cfg_write_default(ctx: &ServiceContext) -> bool {
    let mut dir = [0u8; 64];
    dir[0] = TAG_FLOOR_DIR;
    dir[1] = FS_OP_MKDIR_P;
    dir[2] = FLOOR_DIR.len() as u8;
    dir[3..3 + FLOOR_DIR.len()].copy_from_slice(FLOOR_DIR);
    if !fs_send_noblock(ctx, &dir[..3 + FLOOR_DIR.len()]) {
        return false;
    }
    let mut req = [0u8; 256];
    req[0] = TAG_NTP_CFG_WRITE;
    req[1] = FS_OP_WRITE;
    req[2] = ntp_file::PATH.len() as u8;
    let off = 3 + ntp_file::PATH.len();
    req[3..off].copy_from_slice(ntp_file::PATH);
    let end = off + ntp_file::DEFAULT_FILE.len();
    req[off..end].copy_from_slice(ntp_file::DEFAULT_FILE);
    fs_send_noblock(ctx, &req[..end])
}

/// The setting from an `fs` READ reply, logging what was decided, or `None` when the reply settles
/// nothing and the paced retries go on. A missing file is the default, and is written so it shows; a file
/// that does not say one address is refused, by line.
///
/// ONLY `FS_NOTFOUND` IS "NO FILE". Any other refusal - storage not up yet, a read that failed - may be
/// a file that exists, and writing the default then would overwrite the operator's setting.
fn ntp_cfg_adopt(ctx: &ServiceContext, p: &[u8]) -> Option<NtpCfg> {
    let path = core::str::from_utf8(ntp_file::PATH).unwrap_or("?");
    if p.len() <= R_STATUS || (p[R_STATUS] == FS_OK && p.len() < R_READ_DATA) {
        return None;
    }
    if p[R_STATUS] == FS_NOTFOUND {
        let [a, b, c, d] = ntp_file::DEFAULT;
        let wrote = ntp_cfg_write_default(ctx);
        ctx.log_fmt(format_args!("time: no {} - asking the default NTP server {}.{}.{}.{}{}", path, a, b, c, d,
                                 if wrote { ", and writing it there so the file shows it" } else { "" }));
        return Some(NtpCfg::Use(ntp_file::DEFAULT));
    }
    if p[R_STATUS] != FS_OK {
        return None;
    }
    Some(match ntp_file::parse(&p[R_READ_DATA..]) {
        Ok(ip) => {
            ctx.log_fmt(format_args!("time: NTP server {}.{}.{}.{}, from {}", ip[0], ip[1], ip[2], ip[3], path));
            NtpCfg::Use(ip)
        }
        Err(why) => {
            match why {
                ntp_file::Bad::Empty => ctx.log_fmt(format_args!(
                    "time: {} names no server - no network time until it holds one IPv4 address, then `date sync`", path)),
                ntp_file::Bad::NotAnAddress(n) => ctx.log_fmt(format_args!(
                    "time: {} line {} is not an IPv4 address - no network time until it is, then `date sync`", path, n)),
                ntp_file::Bad::TwoAddresses(n) => ctx.log_fmt(format_args!(
                    "time: {} line {} is a second server, and one is asked - no network time until it names one, then `date sync`", path, n)),
                ntp_file::Bad::NotText => ctx.log_fmt(format_args!(
                    "time: {} is not text - no network time until it holds one IPv4 address, then `date sync`", path)),
            }
            NtpCfg::Refused
        }
    })
}

/// Send an NTP query to `server` through `net-stack`, without waiting. `Some` if it went.
fn ntp_ask(ctx: &ServiceContext, server: [u8; 4]) -> Option<NtpAsk> {
    let nonce: [u8; 8] = {
        let hi = gs::task::hw_random(ctx).unwrap_or((gs::driver::wait::ticks(ctx) >> 13) as u32);
        let lo = gs::task::hw_random(ctx).unwrap_or(gs::driver::wait::ticks(ctx) as u32);
        let (h, l) = (hi.to_be_bytes(), lo.to_be_bytes());
        [h[0], h[1], h[2], h[3], l[0], l[1], l[2], l[3]]
    };
    let mut req = [0u8; 10 + 48];
    req[0] = TAG_NTP;
    req[1] = NTP_WAIT_SECS + 2;                   // our patience, for net-stack's stash
    req[2] = NS_OP_UDP_ASK;
    req[3] = NTP_WAIT_SECS;
    req[4..8].copy_from_slice(&server);
    req[8..10].copy_from_slice(&123u16.to_be_bytes());
    let ntp = &mut req[10..];
    ntp[0] = 0x23;                                // LI 0, version 4, mode 3 (client)
    ntp[40..48].copy_from_slice(&nonce);          // transmit timestamp = the nonce
    if send_noblock(ctx, "net-stack", &req) {
        Some(NtpAsk { nonce, sent_at: gs::task::epoch_secs_monotonic(ctx) })
    } else {
        None
    }
}

/// The Unix time in an NTP answer to `ask`, or why there is none. The checks are the ones `net-stack`
/// made when it ran this exchange, moved here with it: a server reply (mode 4), a synchronised clock
/// (LI != 3), a real stratum (1..15, 0 is a kiss-of-death), and OUR nonce echoed as the originate
/// timestamp. Plausibility is `Clock::set_network`'s, as it always was.
fn ntp_answer(ask: &NtpAsk, ntp: &[u8]) -> Result<i64, &'static str> {
    if ntp.len() < 48 { return Err("too short to be NTP"); }
    if ntp[0] & 0x07 != 4 { return Err("not a server reply"); }
    if ntp[0] >> 6 == 3 { return Err("the server says its own clock is unsynchronised"); }
    if ntp[1] == 0 || ntp[1] > 15 { return Err("a kiss-of-death or impossible stratum"); }
    if ntp[24..32] != ask.nonce { return Err("not the answer to our question (nonce mismatch)"); }
    let secs = u32::from_be_bytes([ntp[40], ntp[41], ntp[42], ntp[43]]) as u64;
    if secs <= NTP_UNIX_OFFSET { return Err("a transmit time before 1970"); }
    Ok((secs - NTP_UNIX_OFFSET) as i64)
}

/// Correlation tags for this service's own `fs` requests.
///
/// `fs` echoes the tag byte back, which is what lets the main loop recognise ITS OWN replies among the
/// requests it is serving - and that is what makes the floor I/O below non-blocking. A client request
/// arrives carrying a reply cap; an `fs` reply arrives without one and with one of these tags.
///
/// Distinct from 0 on purpose: 0 is what a caller sends who has not thought about tags, and it is also
/// `FS_OK`, a collision that has already hidden one bug in this file.
const TAG_FLOOR_READ: u8 = 0xF1;
const TAG_FLOOR_WRITE: u8 = 0xF2;
const TAG_FLOOR_DIR: u8 = 0xF3;
/// The NTP setting's read and its default's write (`ntp_file`). Its folder is the floor's, so the folder's
/// answer is `TAG_FLOOR_DIR`'s too.
const TAG_NTP_CFG_READ: u8 = 0xF4;
const TAG_NTP_CFG_WRITE: u8 = 0xF5;
/// How often to retry loading the floor while it has not been loaded yet.
const FLOOR_RETRY_MS: u64 = 2_000;
/// How long between NTP queries, while we still have no network time.
///
/// PURSUING THE TIME IS THIS SERVICE'S JOB, and since 2026-10-01 it does all of it. `net-stack` used to
/// run the exchange and push the result here, waiting for our answer inside the loop every one of its
/// clients is queued behind - a `ping` could sit behind a time server. Now this service builds the
/// query, sends it through `net-stack`'s op 12 (a UDP datagram whose answer comes back when it arrives),
/// and checks the answer itself. Neither service waits on the other: the query is a non-blocking send
/// with a reply cap, `net-stack` never calls this service, and so there is no cycle for §8.9 to forbid.
///
/// Bounded by its own success: once the clock is network-set the queries fall back from every 20 s to
/// every `RESYNC_SECS` (an hour), so a machine that syncs at boot sends one or two and then one an hour.
const SYNC_NUDGE_SECS: i64 = 20;
/// How long between network syncs once we already HAVE one.
///
/// Owning the clock does not stop at getting it once. A reading fetched at boot drifts, and a service
/// that fetched it once and never looked again is trusting a number that ages - so it re-checks, just
/// far less often than when it has nothing. Twenty seconds is the rhythm of a service with no answer;
/// an hour is the rhythm of one keeping a good answer good.
const RESYNC_SECS: i64 = 3_600;
/// How long to sleep between wake-ups once the clock is settled.
///
/// While there is no clock this service wakes every `FLOOR_RETRY_MS` because it has work to do. Once it
/// has one there is almost nothing to do, and waking every two seconds for an hour to notice that
/// nothing changed is exactly the noise the operator asked to avoid. A minute is far below the resync
/// interval, so nothing is late, and it costs sixty times less.
const SETTLED_WAKE_MS: u64 = 60_000;
/// How many times to retry PERSISTING the floor before giving up until the clock is set again.
///
/// Bounded, and the bound is the point. The first version of this retried forever: with `fs` answering
/// slower than the deadline it produced an fs write every two seconds for the life of the machine, a log
/// line for each, and - because this service is single-threaded - a `date` that waited behind it. That
/// is not persistence, it is a storm (26.6: bounded behaviour, and a retry that never stops is not
/// bounded). Three attempts covers `fs` still mounting; past that the honest answer is to say so once.
const FLOOR_STORE_TRIES: u32 = 3;
/// How stale the persisted floor may get before it is rewritten, in seconds.
///
/// The floor used to be written ONLY on a network sync, which made it as stale as the uptime since that
/// sync. A board that synced at boot, ran six hours and rebooted with no network came back six hours
/// behind - on top of however long it was powered off, which nothing can measure. The bound was correct
/// and needlessly loose.
///
/// Refreshing caps the avoidable half at this interval: a reboot then resumes within ten minutes of the
/// last known time, plus the unknowable off-period. It cannot do better than that and does not pretend
/// to - see `SRC_FLOOR`, this is a lower bound, not a clock.
///
/// REQUEST-DRIVEN, not a timer. The check rides on `OP_NOW`, which `date`, `observe` and every file
/// timestamp already ask for, so an idle machine writes nothing and this service keeps its property of
/// having no periodic wake-up. Ten minutes is one flash write an hour under any normal use.
const FLOOR_REFRESH_SECS: i64 = 600;

/// `fs` replies `[tag, status, ...]`: the correlation tag it was given, THEN the status byte.
///
/// Both indices matter and getting them wrong is silent, because a tag of 0 - which this service once sent -
/// equals `FS_OK` - so reading the tag as the status "succeeds" no matter what actually happened.
/// That is exactly what the first version did, in both directions.
const R_TAG: usize = 0;
const R_STATUS: usize = 1;
/// A READ reply is `[tag, status, len:u32 LE, bytes..]`, so the file's bytes start here.
const R_READ_DATA: usize = 6;

/// Send a request to `fs` WITHOUT waiting for the reply. **Non-blocking, not fire-and-forget:** the
/// reply is matched by tag in the main loop and a failure is retried there (bounded), so the floor does
/// get written - it just never holds anything up while it happens.
///
/// **This is the whole point of the file.** The wall clock lives in memory; `fs` is only where a copy is
/// kept for the next boot. A service that owns an in-memory answer must never become unable to give it
/// because a disk is slow - and this service is single-threaded, so any blocking call here is exactly
/// that. Earlier versions waited 2 s, then 8 s, then 1 s for `fs`; every one of them was a window in
/// which `date` had no answer despite the answer being known, and the 8 s version made `date` need
/// several attempts.
///
/// So the request goes out with a reply cap and the loop carries straight on. `fs` replies whenever it
/// can; that reply lands in this service's own queue like any other message, is recognised by its tag,
/// and is handled there. If `fs` is absent, slow, or never answers at all, the only consequence is that
/// the floor is not written - the clock keeps answering instantly throughout.
fn fs_send_noblock(ctx: &ServiceContext, req: &[u8]) -> bool {
    send_noblock(ctx, "fs", req)
}

/// [`fs_send_noblock`] to any peer: the request goes out carrying a reply cap and nothing waits for the
/// answer, which arrives tagged in the main loop. `SendWithCap` answers `QueueFull` rather than blocking,
/// so a busy peer costs a failed attempt, never a stall.
fn send_noblock(ctx: &ServiceContext, peer: &str, req: &[u8]) -> bool {
    // ACQUIRE `fs` BY NAME, do not expect it to have been wired at spawn.
    //
    // This service starts BEFORE `fs` does (the supervisor spawns the clock early, because everything
    // else wants to timestamp), so at spawn there was no `fs` endpoint to wire a send-peer cap to and
    // the contract's peer entry resolves to nothing - permanently. That is why the floor had never once
    // been written on any boot: not a protocol fault, not a slow disk, simply no cap to send on.
    //
    // The kernel name directory is the answer to exactly this (§14.3): ask for the peer when you need
    // it, not when you started. Cached by the SDK after the first success. A handle held across a
    // restart of the peer is NOT refreshed by itself: a send on it fails, and the reacquire below is
    // what replaces it. (`fs` here and throughout; `ntp_ask` sends to `net-stack` the same way.)
    let target = match gs::ipc::peer(ctx, peer) {
        Some(t) => t,
        None => {
            if !gs::cap::reacquire(ctx, peer) { return false; }
            match gs::ipc::peer(ctx, peer) { Some(t) => t, None => return false }
        }
    };
    let Ok(self_grant) = gs::cap::self_grant(ctx) else { return false };
    let Ok(reply_cap) = gs::cap::duplicate_once(ctx, self_grant) else { return false };
    // The reply cap is CONSUMED by `fs` when it answers. If the send itself fails, reclaim it here so a
    // dead `fs` cannot leak one cap-table slot per attempt (§8.5: a transfer that failed leaves the cap
    // with the sender, and it is the sender's job to notice).
    if gs::ipc::send_granting(ctx, target, reply_cap, &Message::from_bytes(req)).is_err() {
        gs::cap::remove(ctx, reply_cap);
        // A HELD CAP CAN GO STALE, and that is not the same as not having one.
        //
        // The reacquire above only runs when there is NO handle. A handle we already hold keeps being
        // used after `fs` restarts, because the generation bumped underneath it - so every attempt
        // fails identically and the next one, two seconds later, fails the same way. On hardware that
        // was `cap::get: ResourceId(102) gen mismatch ... liveness=Alive` repeating every two seconds
        // for the rest of the boot: `fs` alive and well, and this service posting to its previous life.
        //
        // §14.3 is explicit that a client reacquires by name after a restart. Doing it only on absence
        // covers the peer that never existed and misses the peer that came back, which is the far more
        // common case under chaos.
        if !gs::cap::reacquire(ctx, peer) {
            return false;
        }
        let Some(target) = gs::ipc::peer(ctx, peer) else { return false };
        let Ok(reply_cap) = gs::cap::duplicate_once(ctx, self_grant) else { return false };
        if gs::ipc::send_granting(ctx, target, reply_cap, &Message::from_bytes(req)).is_err() {
            gs::cap::remove(ctx, reply_cap);
            return false;
        }
    }
    true
}

/// Ask `fs` for the persisted floor. Non-blocking: the answer arrives later, tagged.
fn floor_load(ctx: &ServiceContext) -> bool {
    let mut req = [0u8; 64];
    req[0] = TAG_FLOOR_READ;
    req[1] = FS_OP_READ;
    req[2] = FLOOR_PATH.len() as u8;
    req[3..3 + FLOOR_PATH.len()].copy_from_slice(FLOOR_PATH);
    let n = 3 + FLOOR_PATH.len();
    fs_send_noblock(ctx, &req[..n])
}

/// Adopt a floor from an `fs` READ reply. Returns true if this reply settles the question either way -
/// a value adopted, or a definite "no such file" - so the caller stops asking.
fn floor_adopt(ctx: &ServiceContext, clock: &mut Clock, p: &[u8]) -> bool {
    // Check the STATUS byte, not the tag. `p[R_TAG]` is the tag and `FS_OK` is 0, so testing the first
    // byte passes unconditionally and reports success for a missing file - the bug this file had.
    if p.len() <= R_READ_DATA || p[R_STATUS] != FS_OK {
        return true;                              // fs answered "no file": settled, nothing to adopt
    }
    // The file is the epoch in ASCII. It starts AFTER the 4-byte length the read reply carries; parsing
    // from index 1 read a length byte as a digit and always failed.
    let mut v: i64 = 0;
    let mut any = false;
    for &b in &p[R_READ_DATA..] {
        if !b.is_ascii_digit() { break; }
        v = v.saturating_mul(10).saturating_add((b - b'0') as i64);
        any = true;
    }
    if !any {
        return true;                              // present but unreadable: settled, not retryable
    }
    if v > clock.floor {
        clock.floor = v;
        ctx.log_fmt(format_args!("time: adopted clock floor {} from {}", v,
                                 core::str::from_utf8(FLOOR_PATH).unwrap_or("?")));
    }
    true
}

/// Persist the floor, so the next boot starts no earlier than this moment. Non-blocking.
fn floor_store(ctx: &ServiceContext, epoch: i64) -> bool {
    let mut num = [0u8; 24];
    let mut i = num.len();
    let mut v = if epoch < 0 { 0u64 } else { epoch as u64 };
    if v == 0 { i -= 1; num[i] = b'0'; }
    while v > 0 { i -= 1; num[i] = b'0' + (v % 10) as u8; v /= 10; }
    let digits = &num[i..];

    // The folder first. `fs` serves one request at a time, in order, so the write below finds it made; a
    // folder that could not be made shows up as the write's refusal, which is what is reported.
    let mut dir = [0u8; 64];
    dir[0] = TAG_FLOOR_DIR;
    dir[1] = FS_OP_MKDIR_P;
    dir[2] = FLOOR_DIR.len() as u8;
    dir[3..3 + FLOOR_DIR.len()].copy_from_slice(FLOOR_DIR);
    if !fs_send_noblock(ctx, &dir[..3 + FLOOR_DIR.len()]) {
        return false;
    }

    let mut req = [0u8; 64];
    req[0] = TAG_FLOOR_WRITE;
    req[1] = FS_OP_WRITE;
    req[2] = FLOOR_PATH.len() as u8;
    req[3..3 + FLOOR_PATH.len()].copy_from_slice(FLOOR_PATH);
    let off = 3 + FLOOR_PATH.len();
    req[off..off + digits.len()].copy_from_slice(digits);
    let n = off + digits.len();
    fs_send_noblock(ctx, &req[..n])
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // DECLARE THIS SERVICE'S NAME, once. Identity is not ambient - a service cannot ask what it is
    // called - so a traced service says. Without it every event reads `?` in the caller column, and
    // worse, every METRIC published lands under a BLANK owner: the metric key is (owner, name), so
    // ten unnamed services all collide into one row and their counters interleave. Observed as a
    // single `msgs.received 1920` belonging to nobody.
    gs::trace::as_name(&ctx, "time");
    ctx.log("time: starting - the wall clock is a service now (C1-6)");
    let mut clock = Clock::new();

    // Take a first reading so `date` answers immediately rather than after the first request.
    let first = clock.now(&ctx);
    ctx.log_fmt(format_args!("time: serving; first reading {} (source {})", first, clock.source));

    // RECONCILE IN THE BACKGROUND, AFTER THE SYSTEM IS UP.
    //
    // The Pi 2 has no RTC, so the only sources of truth are the persisted floor and the network - and
    // neither may hold up a boot. Nothing waits for this: services start, the prompt answers, and the
    // clock resolves itself afterwards if it can.
    //
    // While the floor is still unread this loop waits with a TIMEOUT so it wakes to retry; `fs` starts
    // after this service, so the first attempts are expected to fail and are not errors. Once the floor
    // is adopted (or the retries are spent) it reverts to a plain blocking `recv` and costs nothing at
    // all. Bounded, self-terminating, and confined to the service that owns the clock - as opposed to
    // the shell polling for it in front of the keyboard, which is what this replaces.
    let mut floor_settled = false;                // has fs answered the READ, either way?
    let mut store_left = 0u32;                    // writes still owed (0 = nothing to persist)
    let mut store_epoch = 0i64;                   // the value those writes are for
    let mut tries_left = 15u32;                   // ~30 s of asking, then stop
    let mut ntp_cfg = NtpCfg::Unread;             // the NTP server, as `/system/services/time/ntp` says
    let mut cfg_tries = 15u32;                    // the same ~30 s for that file, then the default
    let mut sync_after_read = false;              // `date sync` re-read the file: ask once it answers
    let mut last_nudge = i64::MIN / 2;            // monotonic second the last NTP query went out
    let mut nudge_ok: Option<bool> = None;        // did the last query reach net-stack? None = never tried
    let mut ntp: Option<NtpAsk> = None;           // the NTP query in flight, if any
    let mut ntp_said: Option<&'static str> = None; // the last NTP outcome logged, so a repeat stays quiet
    let mut no_cap: u32 = 0;                      // capless messages seen (a flood, usually)
    let mut beat = gs::driver::wait::Since::now(&ctx); // when the heartbeat below last ran
    loop {
        // (Two earlier designs, both superseded by "ALWAYS a timed wait" below: waking only while a floor
        // read or write was outstanding, and then only while the clock was unsynced. Once settled the
        // loop now wakes every `SETTLED_WAKE_MS`, so a re-sync is never waiting on somebody to ask.)
        let unsynced = clock.source != SRC_NTP;
        // WHEN IS THE NEXT NETWORK CHECK DUE? Two rhythms, because two situations: with no clock at all
        // this service asks often, and with a good one it asks rarely to keep it good. It never stops
        // asking - a clock fetched once at boot drifts, and never looking again is trusting a number
        // that ages.
        let mono_top = gs::task::epoch_secs_monotonic(&ctx);
        let interval = if unsynced { SYNC_NUDGE_SECS } else { RESYNC_SECS };
        let sync_due = mono_top - last_nudge >= interval;
        // ALWAYS a timed wait, never an indefinite block. The clock is never "settled" in the sense of
        // finished - it settles into a slower rhythm.
        //
        // Gating the timer on outstanding work was right when this service only reacted; it is wrong
        // now that it maintains something. The moment a sync succeeded every condition went false, the
        // loop blocked on `recv`, and the next re-sync could only happen if somebody happened to ask
        // the time - which on an idle machine is never. A clock that maintains itself has to wake up.
        // ---- TELL `fs` THE TIME, so a file can carry a date ----
        //
        // A PUSH, not an answer to a question, and the direction is the whole design. `fs` serves
        // clients on the endpoint it would have to await a reply on, so a request/reply the other
        // way could dequeue a client's request and mistake it for the answer (`backlog/fixed/31`, one
        // service over, days of debugging). And this service already sends to `fs`, so a call back
        // from `fs` would be the mutual-send shape §8.9 forbids.
        //
        // `try_send` with no reply capability: nothing is awaited, an `fs` that is busy or absent
        // costs nothing, and the message is recognisable to `fs` precisely BECAUSE it carries no cap
        // (its `FS_CLOCK_PUSH`). Sent on the ordinary loop tick - a stamp a few seconds stale is
        // exactly as useful, and `fs` stops believing a reading it has carried too long anyway.
        // NOT gated on being network-synced. A machine that has never seen the network still knows
        // something: the floor adopted from `/system/services/time/floor`, which only ever moves forward. A file
        // stamped from the floor carries an approximate but HONEST date, and that is strictly better
        // than "unknown" - which is reserved for a machine that genuinely has no idea.
        {
            let now = clock.now(&ctx);
            if now > 0 {
                let mut push = [0u8; 9];
                push[0] = FS_CLOCK_PUSH;
                push[1..9].copy_from_slice(&now.to_le_bytes());
                if gs::ipc::try_send(&ctx, "fs", &Message::from_bytes(&push)).is_err() {
                    // A stale cap after an `fs` restart presents as a failed send, not as silence
                    // (§14.3). Reacquire and let the next tick carry it - never retry in a loop here.
                    let _ = gs::cap::reacquire(&ctx, "fs");
                }
            }
        }
        let wake_ms = if unsynced || (!floor_settled && tries_left > 0) || store_left > 0 || ntp_cfg == NtpCfg::Unread {
            FLOOR_RETRY_MS
        } else {
            SETTLED_WAKE_MS
        };
        // THE HEARTBEAT RUNS ON ELAPSED TIME, NOT ON SILENCE. It used to run only when `recv_within_ms`
        // returned `None` - two seconds with NO message at all - so a client asking the time every second or
        // two kept a respawned `time` from ever sending its floor read or its first NTP query: the Pi 4's
        // `selfcheck` polled `date epoch` once a second for 20 s after killing `time` and the clock stayed
        // unset the whole time, then was set two seconds after the polling stopped (2026-10-27). Asking the
        // time must never be what stops the clock being found. So wait at most what is left of the beat, and
        // when the beat is due run it, then handle whatever arrived.
        let waited = gs::ipc::recv_within_ms(&ctx, wake_ms.saturating_sub(beat.elapsed_ms(&ctx)).max(1));
        if beat.elapsed_ms(&ctx) >= wake_ms {
            beat = gs::driver::wait::Since::now(&ctx);
            'beat: {
                // A pending WRITE first: the clock is already known, and this is the copy that
                // survives a power cycle.
                //
                // Retrying HERE, on the timer, is what makes this reliable rather than best-effort.
                // A write whose reply says "failed" is retried from the reply arm below; a write
                // whose SEND failed - `fs` not spawned yet, or dead and not yet respawned - has no
                // reply coming at all, so without this it would be attempted once and silently
                // never again. That is the difference between "we tried" and "it gets written".
                // KEEP THE PERSISTED FLOOR FRESH, on this service's own heartbeat.
                //
                // The refresh used to ride on `OP_NOW`, which meant it only happened if somebody
                // asked the time. A machine left alone therefore persisted nothing, and a reboot
                // resumed from however old the last question was. Owning the clock includes owning
                // the copy that survives a power cut, and that cannot depend on being asked.
                //
                // Only the network's time. A floor-derived reading would just rewrite what it was handed, an unset one has nothing to write, and
                // the machine's own clock may be fast: recorded, it would hold the right time off at every start after.
                // Never before the recorded one has been read, which a write would lose.
                if floor_settled && store_left == 0 && clock.source == SRC_NTP {
                    let reading = clock.now(&ctx);
                    if reading > 0 && reading - store_epoch >= FLOOR_REFRESH_SECS {
                        store_epoch = reading;
                        store_left = FLOOR_STORE_TRIES;
                        let _ = floor_store(&ctx, store_epoch);
                    }
                }
                // A QUERY NOBODY ANSWERED is given up on, so a new one can go - see `NTP_GIVE_UP_SECS`.
                if let Some(a) = ntp {
                    if gs::task::epoch_secs_monotonic(&ctx) - a.sent_at >= NTP_GIVE_UP_SECS {
                        ntp = None;
                        if ntp_said != Some("lost") {
                            ntp_said = Some("lost");
                            ctx.log("time: the NTP query got no answer at all (net-stack restarted, or the answer was lost) - asking again");
                        }
                    }
                }
                // ASK FOR THE TIME, since nobody else will - see `SYNC_NUDGE_SECS`. Through `net-stack`'s
                // op 12, which sends the datagram and goes on serving: nothing waits on the answer, here or
                // there, so a `ping` never queues behind a time server.
                //
                // THE SETTING FIRST. Until its file has answered nothing is asked; with no answer in
                // the floor's ~30 s there is no disk to hold one, so there is nothing to honour and the
                // default is asked, said once.
                if ntp_cfg == NtpCfg::Unread && cfg_tries > 0 {
                    cfg_tries -= 1;
                    let _ = ntp_cfg_load(&ctx);
                    if cfg_tries == 0 {
                        ntp_cfg = NtpCfg::Use(ntp_file::DEFAULT);
                        ctx.log("time: fs gave no answer for /system/services/time/ntp - asking the default NTP server, 162.159.200.123");
                    }
                }
                if let (true, None, NtpCfg::Use(server)) = (sync_due, ntp, ntp_cfg) {
                    ntp = ntp_ask(&ctx, server);
                    let ok = ntp.is_some();
                    // ONLY A SENT QUERY COUNTS AGAINST THE INTERVAL: a failed send is retried at the
                    // heartbeat, not rewarded with the full twenty seconds (see `SYNC_NUDGE_SECS`).
                    if ok {
                        last_nudge = gs::task::epoch_secs_monotonic(&ctx);
                    }
                    if nudge_ok != Some(ok) {
                        nudge_ok = Some(ok);
                        ctx.log(if ok {
                            "time: asking the network for the time (NTP, through net-stack)"
                        } else {
                            "time: cannot reach net-stack to ask for the network time - retrying"
                        });
                    }
                }
                if store_left > 0 && !floor_store(&ctx, store_epoch) {
                    store_left -= 1;
                    if store_left == 0 {
                        ctx.log("time: cannot reach fs to persist the clock floor - the next boot starts with no floor (the clock itself is set and unaffected)");
                    }
                    break 'beat;
                }
                if !floor_settled && tries_left > 0 {
                    tries_left -= 1;
                    // Send the READ and carry straight on - the answer arrives as a tagged message
                    // below. Nothing here waits on `fs`.
                    if !floor_load(&ctx) && tries_left == 0 {
                        ctx.log("time: no persisted clock floor on disk - the clock stays unset until the network sets it");
                    }
                }
            }
        }
        let req = match waited {
            Some(m) => m,
            None => continue,
        };
        // OUR OWN fs REPLY, or a client request? A client request carries a reply cap; a reply to the
        // non-blocking floor I/O does not, and carries one of our tags. Handling it here - in the
        // ordinary receive loop - is what lets the floor be written reliably without ever blocking an
        // answer: the acknowledgement is read, and a failure is retried, on the same loop that serves
        // `date`.
        let cap = match gs::ipc::take_sent_cap(&ctx) {
            Some(c) => c,
            None => {
                let p = req.payload_bytes();
                match p.first().copied() {
                    Some(TAG_FLOOR_READ) => {
                        floor_settled = floor_adopt(&ctx, &mut clock, p);
                    }
                    // A LATE ANSWER to an earlier paced read changes nothing once the setting is decided. At
                    // boot the reads go out every 2 s while `fs` is still mounting, queue there, and are all
                    // answered together; adopting each wrote the default three times for one decision.
                    // Only a `date sync` re-read is taken after that.
                    Some(TAG_NTP_CFG_READ) if ntp_cfg != NtpCfg::Unread && !sync_after_read => {}
                    Some(TAG_NTP_CFG_READ) => {
                        if let Some(cfg) = ntp_cfg_adopt(&ctx, p) {
                            ntp_cfg = cfg;
                        }
                        // `date sync` waited for this answer, so it asks the server the file names NOW.
                        if sync_after_read && ntp_cfg != NtpCfg::Unread {
                            sync_after_read = false;
                            if let (None, NtpCfg::Use(server)) = (ntp, ntp_cfg) {
                                ntp = ntp_ask(&ctx, server);
                                if ntp.is_some() {
                                    last_nudge = gs::task::epoch_secs_monotonic(&ctx);
                                    ntp_said = None;
                                }
                            }
                        }
                    }
                    Some(TAG_NTP_CFG_WRITE) => {
                        if p.len() <= R_STATUS || p[R_STATUS] != FS_OK {
                            ctx.log("time: fs refused the default NTP setting's file - the default server is still asked; the file just does not show it");
                        }
                    }
                    // THE ANSWER TO OUR NTP QUERY, from `net-stack`'s op 12: `[tag, status, datagram..]`.
                    Some(TAG_NTP) => {
                        let Some(a) = ntp else {
                            // A query we already gave up on. Its nonce could not match a new one anyway;
                            // dropping it here just says so earlier.
                            continue;
                        };
                        ntp = None;
                        let status = p.get(1).copied().unwrap_or(0);
                        let outcome: Result<i64, &'static str> = if status != NS_ASK_OK {
                            Err(match status {
                                2 => "no NTP answer in time",
                                3 => "no route yet (the network is not configured)",
                                4 => "net-stack had no free slot for the query",
                                5 => "the network was reconfigured while the query was out",
                                6 => "the query never left the host",
                                _ => "net-stack refused the query",
                            })
                        } else {
                            ntp_answer(&a, &p[2..])
                        };
                        match outcome {
                            Ok(epoch) => {
                                ntp_said = None;
                                if clock.set_network(&ctx, epoch) {
                                    // The clock just became known: persist the floor, handed to the loop so
                                    // nothing waits on the disk (see `floor_store`).
                                    // Not before the recorded one has been read: the network may answer before
                                    // the disk does, and a write now would put an earlier time in its place. It is
                                    // asked for again, and the heartbeat writes once it is known.
                                    if floor_settled {
                                        store_epoch = clock.now(&ctx);
                                        store_left = FLOOR_STORE_TRIES;
                                        let _ = floor_store(&ctx, store_epoch);
                                    } else {
                                        tries_left = tries_left.max(3);
                                    }
                                    last_nudge = gs::task::epoch_secs_monotonic(&ctx);
                                }
                            }
                            // SAID ONCE PER CHANGE: a cable left out answers "no route" every twenty
                            // seconds, and the log should say it once, not three times a minute.
                            Err(why) => if ntp_said != Some(why) {
                                ntp_said = Some(why);
                                ctx.log_fmt(format_args!("time: no network time - {}; asking again", why));
                            },
                        }
                    }
                    // The folder's answer. Nothing to do with it: the write that follows says whether
                    // the floor landed, and a folder that is not there is why it did not.
                    Some(TAG_FLOOR_DIR) => {}
                    Some(TAG_FLOOR_WRITE) => {
                        if p.len() > R_STATUS && p[R_STATUS] == FS_OK {
                            ctx.log_fmt(format_args!("time: clock floor {} recorded", store_epoch));
                            store_left = 0;       // acknowledged: nothing further owed
                        } else if store_left > 0 {
                            // `fs` answered and said no (read-only mount, no space, no disk). Count it
                            // and let the timer wake retry - immediately re-sending would spin against
                            // a service that has just told us it cannot.
                            store_left -= 1;
                            if store_left == 0 {
                                // Once, at the end, naming the CONSEQUENCE rather than the attempt: the
                                // clock is correct right now; only the next boot's head start is lost.
                                ctx.log("time: fs refused the clock floor - the next boot starts with no floor (the clock itself is set and unaffected)");
                            }
                        }
                    }
                    _ => {
                        // RATE-LIMITED, because the sender chooses how often this happens.
                        //
                        // A message with no reply cap is what a flood looks like (`chaos flood-storm`
                        // sends exactly that), and this logged one line per message: 839 of them in a
                        // single overnight run. On this port a serial write is an un-preemptible
                        // syscall of roughly 9 ms per line, so that is ~7 s of the core spent
                        // announcing that someone is shouting at us - the report becoming a bigger
                        // problem than the thing reported.
                        //
                        // Still LOUD (invariant 12), just not once per event: the first few say it is
                        // happening, then a running count at widening intervals says it still is.
                        no_cap = no_cap.saturating_add(1);
                        if no_cap <= 3 || no_cap % 1000 == 0 {
                            ctx.log_fmt(format_args!(
                                "time: {} request(s) with no reply cap - dropping (cannot answer without one)",
                                no_cap));
                        }
                    }
                }
                continue;
            }
        };
        let p = req.payload_bytes();
        if p.is_empty() {
            reply(&ctx, cap, &[0]);
            continue;
        }
        match p[0] {
            OP_NOW => {
                let now = clock.now(&ctx);
                // KEEP THE FLOOR FRESH, on the back of a question somebody was already asking. See
                // `FLOOR_REFRESH_SECS`. Only the network's time, as above, and only when
                // nothing is already owed, so this never competes with the retry machinery.
                if floor_settled && store_left == 0 && clock.source == SRC_NTP
                    && now > 0 && now - store_epoch >= FLOOR_REFRESH_SECS {
                    store_epoch = now;
                    store_left = FLOOR_STORE_TRIES;
                    let _ = floor_store(&ctx, store_epoch);
                }
                // The age is APPENDED, not squeezed in: every existing reader checks `len >= 10` and
                // indexes 0..10, so a longer reply is compatible by construction. The alternative -
                // a second opcode - would make "when was this set" a separate round trip from "what
                // is it", and the two can then disagree.
                //
                // -1 means NEVER SYNCED, which is not the same as "synced 0 seconds ago". Collapsing
                // the two would let a clock that was never set read as freshly authoritative.
                let age = if clock.source == SRC_NTP { gs::task::epoch_secs_monotonic(&ctx) - clock.synced_at }
                          else { -1 };
                // Byte 18, appended the same way: 1 when the NTP setting is REFUSED and no re-read of it is
                // pending, so no network time will be asked until the file is fixed. `date sync` reads it to
                // say that at once, rather than waiting out its bound and blaming the cable. While a
                // `date sync` re-read is outstanding it is 0, since the file may just have been fixed.
                let mut out = [0u8; 19];
                out[0] = 1;
                out[1..9].copy_from_slice(&now.to_le_bytes());
                out[9] = clock.source;
                out[10..18].copy_from_slice(&age.to_le_bytes());
                out[18] = u8::from(ntp_cfg == NtpCfg::Refused && !sync_after_read);
                reply(&ctx, cap, &out);
            }
            OP_SET => {
                ctx.log("time: OP_SET is retired - this service fetches and checks the network time itself");
                reply(&ctx, cap, &[0]);
            }
            OP_SYNC => {
                // `date sync`: ask NOW rather than at the next twenty-second tick. Answered at once - the
                // caller watches the sync age in `OP_NOW` change, so nothing here waits on the network.
                //
                // A floor that never loaded - `fs` slower than the ~30 s of retries at boot - is read
                // again here, because asking for the time is when it matters: a fetched time is checked
                // against it. This replaces the shell's old seed, which read this same file itself and
                // sent the value back over `OP_FLOOR_SET` (retired above). Non-blocking, like every
                // floor read; the answer arrives tagged and a few more timed retries follow.
                if !floor_settled {
                    let _ = floor_load(&ctx);
                    if tries_left == 0 {
                        tries_left = 3;
                    }
                }
                //
                // The NTP setting is re-read too, so an edit to `/system/services/time/ntp` takes effect
                // here without a restart. The query then waits for that answer (`TAG_NTP_CFG_READ`
                // asks), or it would go to the server the file named before the edit. Only when the read
                // cannot be sent at all is the server already known asked straight away.
                let reread = ntp.is_none() && ntp_cfg_load(&ctx);
                if reread {
                    sync_after_read = true;
                    ntp_said = None;         // an operator asked: say the outcome again even if it repeats
                } else if let (None, NtpCfg::Use(server)) = (ntp, ntp_cfg) {
                    ntp = ntp_ask(&ctx, server);
                    if ntp.is_some() {
                        last_nudge = gs::task::epoch_secs_monotonic(&ctx);
                        ntp_said = None;     // an operator asked: say the outcome again even if it repeats
                    }
                }
                reply(&ctx, cap, &[u8::from(reread || ntp.is_some())]);
            }
            OP_FLOOR_GET => {
                let mut out = [0u8; 9];
                out[0] = 1;
                out[1..9].copy_from_slice(&clock.floor.to_le_bytes());
                reply(&ctx, cap, &out);
            }
            OP_FLOOR_SET => {
                ctx.log("time: OP_FLOOR_SET is retired - the clock floor is set only by this service, from its own file");
                reply(&ctx, cap, &[0]);
            }
            other => {
                ctx.log_fmt(format_args!("time: unknown op {} - answering, not ignoring", other));
                reply(&ctx, cap, &[0]);
            }
        }
    }
}
