// SPDX-License-Identifier: Apache-2.0
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it, which catches what a
// grep cannot - unsafe produced by a macro, or spelled across lines. `deny` rather than
// `forbid` for exactly one reason: the exported `service_main` symbol needs
// `#[allow(unsafe_code)]`, because a `#[no_mangle]` declaration is itself covered by this
// lint (a colliding symbol is a soundness hole). `forbid` cannot be relaxed even there.
#![deny(unsafe_code)]
//! `chaos` - the system-stress orchestrator, spawned on demand by the shell's `chaos max-carnage`
//! command. It exists so the SHELL can be a chaos target: the loop that kills and resurrects services
//! cannot live inside the shell (a shell killing itself dies on round one), so it lives here, in a
//! separate task. `chaos` is the one program a run never kills - it excludes ITSELF from its victim
//! pool the way the loop used to exclude "shell". The two untouchables during a run are `chaos` and
//! the kernel; everything else, the shell included, is fair game and recovers.
//!
//! It claims exclusive console input (the foreground primitive, syscall 40) so a resurrected shell
//! polling the keyboard cannot swallow its `q`-to-quit, runs the carnage loop, and on `q` ensures a
//! live shell exists, releases the foreground, and self-terminates so a finished run leaves nothing
//! behind. You watch the per-service kill/flood counts climb and the shell's `gsh>` blink out and back.
//!
//! `max-carnage` takes an explicit TARGET: `all` aims kill/flood at random live services, a service
//! name aims them at THAT service every round. Attacks split two ways: AIMED (kill-storm, flood-storm)
//! are directed at a victim and shown as per-service table rows; SYSTEM-WIDE (mem-pressure = chaos's own
//! alloc_mem, spawn-storm = mem-pressure tasks) pressure the shared allocator + task pool, so they cannot be aimed
//! at one service and show as a single `system:` footer line. It does NOT track "recovered": that would
//! mean asking the (also pummeled) supervisor for ground truth mid-storm. The one truth it fetches is the
//! live victim list (for "all-services"). Each round it logs a one-line trail to the serial: the panel
//! overwrites itself, so the SERIAL log is the scrolling history for troubleshooting. `q` to abort must
//! come from the SERIAL console - chaos kills the USB keyboard drivers, so the kernel-owned UART is the
//! only surviving input (a loud `[y/N]` warning precedes the run).

#![no_std]
#![no_main]

mod verify;

use godspeed as gs;
use gs::{ServiceContext, ipc::Message};
/// The longest task name the kernel holds; a victim's name is kept whole, never cut, so the kill names it.
use gs::cap::NAME_MAX;
use core::fmt::Write as _;

// Tuning - mirrors the shell's former max-carnage, bounded (§26.6).
const RECOVER_SECS: i64 = 8;        // wall-clock bound (RTC, portable) for the handoff's shell-wait
const POLL_EVERY: u32 = 64;         // yields between clock polls in the handoff wait
const MAX_CAND: usize = 32;         // bounded snapshot of live killable tasks per round
const MAX_SVC: usize = 32;          // distinct services in the aggregate tally: a laptop runs 15, and each package is one more
const SETTLE_SECS: i64 = 1;            // the console hand-back beat (clock-bounded, see PACE_SECS)
const SHELL_SETTLE_YIELDS: u32 = 200_000; // hard cap on that beat if the clock never advances
// Iteration backstops for the two loops whose only escape was a WALL-CLOCK deadline. The Pi 2 has no
// RTC, so `datetime().epoch_secs()` is frozen at 0 there and `now - t0 >= N` is never true - the bound
// reads as bounded and is not. Both loops still wait on TRUTH (a message arrived; a live shell exists),
// which is Commandment VIII; these only cap how long the ESCAPE can take when that truth never comes.
// A yield count advances on any hardware, which is the whole point (the same reason `timer::delay_us`
// keeps a spin cap next to its time bound).
const HANDOFF_MAX_YIELDS: u32 = 200_000;  // the post-run wait for a live shell to hand the console to
const ARGWAIT_MAX_YIELDS: u32 = 50_000;   // the startup wait for the shell's argument message
// The between-rounds beat - bounded by the clock, because a yield COUNT is not a duration.
//
// This was `3000` yields, tuned where a yield is cheap. A yield costs a full scheduler quantum whenever
/// the yielding task is the only runnable one - which is exactly the state chaos creates, with every
/// service killed and mid-restart - so on the Pi 2 (100 Hz) those 3000 yields are 30.03 SECONDS, and
// only on the rounds where everything else happens to be blocked. That is why the pauses looked random,
// why they clustered on exactly 30.0 s, and why the operator repeatedly took a healthy machine for a
// wedged one and reached for the power switch.
//
// The harness was measuring itself in units whose cost it does not control (Commandment VIII: a proxy
// is not the truth). The beat is now bounded by the CLOCK, so it is the same beat on every arch. (It is
// SLEPT in `PACE_CHUNK_MS` chunks. The yield cap it replaced, `PACE_YIELDS`, was left declared and
// unread until 2026-10-10, `backlog/fixed/80` V9.)
/// The beat between rounds, in MILLISECONDS.
///
/// This was one SECOND, which made a 100-round run take 100 seconds of almost pure waiting. Seconds
/// were never the intended granularity - they were the granularity `epoch_secs_monotonic` offered, and
/// the beat inherited it when the pace was moved off a yield count onto the clock. Fixing "a count is
/// not a duration" made the beat correct on every arch and, on this one, four times slower than the
/// count it replaced.
///
/// 250 ms is still a beat a person can read a log at, and turns 100 rounds of carnage from ~100 s into
/// ~25 s. The point of the pause is to keep the serial log legible and let a killed service actually
/// get restarted before the next round - neither needs a whole second.
const PACE_MS: u64 = 250;
/// Slept in chunks so `q` still lands promptly - the abort must not wait out a whole beat.
const PACE_CHUNK_MS: u64 = 25;
const MEMP_CHUNK: usize = 64 * 1024; // one mem-pressure round allocs this (held; chaos's limit bounds it)
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]; // matches the `date` utility

// Chaos DISCOVERS its victims by scanning the live task table each round - it never hardcodes a service
// list. A hardcoded set goes stale the moment the running set changes (a driver the hardware lacks, like
// `ehci` on a box with no EHCI controller; or a newly added service), producing phantom "kills" of a
// service that was never alive. The only names the scan skips are chaos's OWN untouchables: `chaos`
// itself (a self-kill would end the run) and the transient tasks it spawns as attacks (`mem-pressure`,
// including the spawn-storm). Everything else that is live is fair
// game - and NOTHING is protected-last: the supervisor is a normal victim at any point, because the
// fixed-point robustness must recover from ANY kill order (Test 15 / Cmd II - let Chaos try its
// hardest); random destruction is the honest stress.
// C2-1: `observe*` USED TO BE EXCLUDED HERE, and it was the one real service escaping Maximum Carnage.
// The prefix caught the transient viewer tasks (`observe-now`, `observe-live`) and, with them, the
// `observe` SERVICE itself - so a whole service never faced the storm while every suite reported green.
// Naming the two transients explicitly would not have fixed it either: chaos does not spawn those, so
// they are not its apparatus, and "no service escapes" admits no third category. Killing a task that is
// already exiting is harmless - the scan skips Dead and invalid slots a few lines above - so the
// exclusion was buying nothing that the liveness check does not already buy.
//
// What remains is chaos's OWN apparatus, and the commandment check DERIVES both rather than reading
// them here: `chaos` itself (a self-kill ends the run, so the storm would stop measuring anything) and
// whatever chaos spawns (`mem-pressure`, its ammunition). Add a name to this function that chaos
// neither is nor spawns and the build fails.
fn is_transient(name: &str) -> bool {
    name == "chaos" || name == "mem-pressure" || name == "chaos-work"
}

// A tiny xorshift64 PRNG - there is no std rng in no_std. Seeded from the RTC start time (varies run to
// run; the TSC is broken on the T630 so we do NOT seed from it) and advanced every round, so the random
// subset differs both run-to-run and round-to-round. Bounded, no heap.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self { Rng(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed }) }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.0 = x; x
    }
}

/// Kill every `mem-pressure` task there is. Bounded, so a kill racing a respawn cannot spin forever.
fn reap_hogs(ctx: &ServiceContext) {
    let mut g = 0u32;
    while slot_of(ctx, "mem-pressure").is_some() && g < 512 {
        let _ = ctx.kill("mem-pressure"); g += 1;
    }
}

/// Start the work a `verify` run storms. Here, beside the `mem-pressure` spawn, because this file is where the
/// Commandment II check reads what `chaos` starts, and so may leave out of the storm.
fn start_work(ctx: &ServiceContext) -> bool { ctx.spawn("chaos-work").is_ok() }

fn str_of(b: &[u8]) -> &str { core::str::from_utf8(b).unwrap_or("?") }

/// Slot of the live task named `name`, or None.
fn slot_of(ctx: &ServiceContext, name: &str) -> Option<u32> {
    for slot in 0..256u32 {
        let st = ctx.task_stat(slot);
        if st.valid && st.state != 4 /* Dead */ && st.name_str() == name { return Some(slot); }
    }
    None
}

/// A bounded frame buffer. The whole panel is built into one of these, then flushed in a couple of
/// `gs::io::print`s (not one per line), in <=240-byte chunks broken AT A NEWLINE: `gs::io::print`
/// caps at 256 bytes (BOTH the SDK `console_write` under it and the kernel syscall), and a chunk must
/// never split a CSI escape / line across two writes. NOTE: do NOT collapse this to one whole-panel write to "stop flicker" - the
/// per-round redraw showing the counters change IS the intended feedback, not a rendering bug, and a
/// >256B write is silently dropped by the SDK cap so the panel vanishes (tried 2026-06-27, reverted).
struct FrameBuf { buf: [u8; 4096], len: usize }
impl FrameBuf {
    fn new() -> Self { Self { buf: [0; 4096], len: 0 } }
    fn flush(&self, ctx: &ServiceContext) {
        let mut s = 0;
        while s < self.len {
            let mut e = (s + 240).min(self.len);
            if e < self.len {
                let mut b = e;
                while b > s && self.buf[b - 1] != b'\n' { b -= 1; }
                if b > s { e = b; }
            }
            if let Ok(st) = core::str::from_utf8(&self.buf[s..e]) { gs::io::print(ctx, st); }
            s = e;
        }
    }
}
impl core::fmt::Write for FrameBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() { if self.len < self.buf.len() { self.buf[self.len] = b; self.len += 1; } }
        Ok(())
    }
}

/// When this run STARTED, in wall-clock terms, worked out after the fact.
///
/// A chaos run usually begins before the clock is known: this board has no RTC, so the time only
/// arrives when SNTP lands, which may be after the storm is already going. The report used to say
/// "clock not set" for the whole run because it sampled the clock ONCE, at the start, and a reading
/// taken before the answer existed can never improve.
///
/// It does not have to. `elapsed` comes from the MONOTONIC counter, which is real from boot and
/// unaffected by the wall clock being set later, so the moment anybody knows the time the start follows
/// from it: `started = now - elapsed`. One late answer recovers a fact from before it was knowable.
///
/// **Asking `time` is not depending on it.** The existing note here is right that chaos must not depend
/// on that service - it kills it thousands of times a run, and a blocking request to a service it has
/// just killed is a wedge. So this is bounded, tolerates every failure by returning `None`, and is only
/// asked while the answer is still unknown. Once learned it is cached and never asked again, so a
/// successful run makes at most a handful of requests and a `time` that stays dead costs one bounded
/// wait per report and changes nothing else.
///
/// It asks `time` rather than reading `datetime()` because the wall clock BELONGS to that service since
/// clock slice 3 - it is the one that knows the RTC, the network reading and the persisted floor, and
/// in that order. Reading the raw RTC here would be a second, worse answer to a question somebody else
/// already owns (Commandment III).
fn learn_wall_offset(ctx: &ServiceContext) -> Option<i64> {
    // ACQUIRE BY NAME FIRST. Chaos's only declared peer is `supervisor` - it reaches every other service
    // through the kernel's name directory, which is how it can kill things it was never wired to. So a
    // name-addressed request finds nothing until the cap is acquired, and the first version of this
    // silently failed on every call: the report kept saying the clock was not set while `date` was
    // showing the time perfectly, because chaos had no way to ask. `gs::cap::reacquire` fills the cache
    // the name-addressed call reads.
    //
    // It is re-acquired rather than cached across calls on purpose: chaos kills `time` constantly, so a
    // handle held from a previous round is usually stale, and this runs at most a handful of times
    // before the answer is known and it stops asking altogether.
    if !gs::cap::reacquire(ctx, "time") {
        return None;
    }
    // OP_NOW = 1 -> [ok, epoch(8 LE), source, age(8 LE)]
    let r = gs::call::request_within(ctx, "time", &Message::from_bytes(&[1u8]), 1).ok()?;
    let p = r.payload_bytes();
    if p.len() < 10 || p[0] == 0 {
        return None;
    }
    let mut e = [0u8; 8];
    e.copy_from_slice(&p[1..9]);
    let now = i64::from_le_bytes(e);
    // A clock that is not set answers 0, and 0 minus an elapsed is not a start time.
    // The OFFSET, taken at one instant: wall clock minus monotonic. Any past or present moment's wall
    // time is then that moment's monotonic reading plus this, which is what keeps `started` and
    // `elapsed` from ever contradicting each other.
    if now >= 1_577_836_800 { Some(now - gs::task::epoch_secs_monotonic(ctx)) } else { None }
}

/// Write a compact, bounded duration ("45s", "1m23s", "2h05m", "3d04h") into the frame: a chaos run can
/// span days, so cascade d/h/m/s and show the two most-significant units. The seconds are a monotonic
/// elapsed (or an extrapolation of one), so the value is plausible by construction.
fn write_dur(f: &mut FrameBuf, secs: u64) {
    if secs >= 86400 { let _ = write!(f, "{}d{:02}h", secs / 86400, (secs % 86400) / 3600); }
    else if secs >= 3600 { let _ = write!(f, "{}h{:02}m", secs / 3600, (secs % 3600) / 60); }
    else if secs >= 60 { let _ = write!(f, "{}m{:02}s", secs / 60, secs % 60); }
    else { let _ = write!(f, "{}s", secs); }
}

/// One flood pass: get-or-reuse a cached SEND cap to `name`, then burst `try_send` (never blocking
/// `send`, §8.9) until the queue saturates, the service dies, or we hit the burst cap. Returns
/// `(sent, saturated, died)`, or None if unreachable. Reclaims the dead cap BEFORE clearing the cache,
/// else a long run leaks a slot per flood-death and fills the 64-slot cap table.
///
/// A DEATH and a full queue are different answers and `gs::Error` keeps them apart: `Unreachable` is
/// the endpoint gone (dead, or the cap no longer valid - either way it will never take another message,
/// so it is reclaimed), `Busy` is a live service that is saturated, and anything else stops the burst
/// with the cap kept.
fn flood(ctx: &ServiceContext, name: &str, cache: &mut Option<gs::cap::Cap>) -> Option<(u32, bool, bool)> {
    const BURST: u32 = 64; // > queue depth (16) so saturation shows
    let h = match *cache {
        Some(h) => h,
        None => match gs::cap::acquire(ctx, name) { Ok(h) => { *cache = Some(h); h } Err(_) => return None },
    };
    let msg = Message::from_bytes(&[0x01]); // minimal benign payload; the target drains + drops it
    let (mut sent, mut sat, mut died) = (0u32, false, false);
    while sent < BURST {
        match gs::ipc::try_send_to(ctx, h, &msg) {
            Ok(())                      => sent += 1,
            Err(gs::Error::Busy)        => { sat = true; break; }
            Err(gs::Error::Unreachable) => { died = true; gs::cap::remove(ctx, h); *cache = None; break; }
            Err(_)                      => break,
        }
    }
    Some((sent, sat, died))
}

/// Acknowledge `q` the instant it is read, before unwinding the run.
///
/// The abort itself always worked, but it was SILENT: a round is seconds long on slow hardware (a
/// service respawn on the Pi 2 drags in USB storage re-init), so the operator pressed q, saw nothing
/// change for ten-plus seconds, and reasonably concluded the key was being ignored. The report that
/// eventually appeared looked like the run finishing early rather than the abort landing. One line at
/// the moment of the keypress is the difference between "it works" and "it appears not to".
fn ack_quit(ctx: &ServiceContext) {
    gs::io::print(ctx, "\r\n  aborting at the next safe point...\r\n");
}

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    // The shell launcher sends the round count (always > 0 - the shell requires an explicit count) right
    // after spawning us. Wait briefly (RTC-bounded) for it BEFORE claiming the foreground - the shell is
    // still live to send it. If it never arrives (e.g. the launcher's send failed) rounds stays 0 and the
    // run is a safe no-op (there is no uncapped default), so we never storm unconfigured.
    let mut rounds: u64 = 0;
    let mut tbuf = [0u8; 128];   // target string; may be a comma-separated list, so sized for a bounded list
    let mut tlen = 0usize;
    // The seed, when the shell sends one, or None for one drawn here. The message is
    // `rounds u32 | seed_from u8 | seed u64 | target`, written by the shell's `chaos_launch` - both ends
    // ship in one image, so the layout changed with both of them. `seed_from` says whose the seed is:
    // 1 the operator's (`seed <n>`), 2 drawn by the shell so it could record it before the storm
    // (`/system/utilities/chaos/last-run`), 0 none.
    let mut given_seed: Option<u64> = None;
    let mut seed_drawn_by_shell = false;
    // `| verify u8 | pace_ms u16 | fetch_len u8 | fetch` sits between the seed and the target: whether to run real
    // work under the storm and judge it (`verify.rs`), the beat between rounds (0 = `PACE_MS`), and what that work
    // is to fetch over the network, as `chaos-work` reads it.
    let mut verify = false;
    let mut pace_ms = PACE_MS;
    let mut fetch = [0u8; 255];
    let mut fetch_len = 0usize;
    {
        let t0 = gs::task::epoch_secs_monotonic(&ctx);
        let mut aw = 0u32;
        loop {
            if let Some(msg) = gs::ipc::try_recv(&ctx) {
                let b = msg.payload_bytes();
                if b.len() >= 4 { rounds = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64; }
                if b.len() >= 13 && (b[4] == 1 || b[4] == 2) {
                    let mut s = [0u8; 8];
                    s.copy_from_slice(&b[5..13]);
                    given_seed = Some(u64::from_le_bytes(s));
                    seed_drawn_by_shell = b[4] == 2;
                }
                if b.len() >= 17 {
                    verify = b[13] != 0;
                    let p = u16::from_le_bytes([b[14], b[15]]);
                    if p != 0 { pace_ms = p as u64; }
                    let rest = &b[17..];
                    fetch_len = (b[16] as usize).min(rest.len());
                    fetch[..fetch_len].copy_from_slice(&rest[..fetch_len]);
                    let target = &rest[fetch_len..];
                    tlen = target.len().min(tbuf.len());
                    tbuf[..tlen].copy_from_slice(&target[..tlen]);
                }
                break;
            }
            if gs::task::epoch_secs_monotonic(&ctx) - t0 >= 2 { break; }
            aw += 1;
            if aw >= ARGWAIT_MAX_YIELDS { break; }   // RTC-free hardware: the clock above never moves
            gs::task::yield_now(&ctx);
        }
    }
    // The TARGET, which the shell requires (`0cb8985b`): "all-services" = a RANDOM subset of the live set
    // each round (the honest chaos-monkey storm; supervisor is a normal victim, nothing protected-last); a
    // service name = aim every round at THAT one; a comma-list = kill every listed one each round. (This
    // said "all-services" was a full even sweep of every service each round, which the line below
    // contradicts and the logs do too: a 100-round run on the T630 swept between 4 and 12 a round.) mem-pressure + spawn-storm are system-wide in all modes.
    let target: &str = if tlen == 0 { "random" } else { str_of(&tbuf[..tlen]) };
    // all-services = the RANDOM whole-set storm (a random subset each round). The shell now REQUIRES a target
    // (a bare max-carnage is refused there), so tlen==0 should not occur; keep it -> random defensively.
    let target_random = tlen == 0 || target == "all-services";
    let target_all = target == "all-services";     // kept for the serial-only abort warning messages
    // A comma-separated target ("nic-driver,net-stack") is a MULTI-TARGET run: EVERY listed service is
    // killed each round (semantics B - the cascade stress). Parse it once into a bounded fixed array.
    const MAX_TLIST: usize = 8;
    let mut tlist: [[u8; NAME_MAX]; MAX_TLIST] = [[0u8; NAME_MAX]; MAX_TLIST];
    let mut tlist_len: [usize; MAX_TLIST] = [0usize; MAX_TLIST];
    let mut ntlist = 0usize;
    let target_list = target.contains(',');
    if target_list {
        for seg in target.split(',') {
            if seg.is_empty() || ntlist >= MAX_TLIST { continue; }
            let sb = seg.as_bytes(); let l = sb.len().min(NAME_MAX);
            tlist[ntlist][..l].copy_from_slice(&sb[..l]); tlist_len[ntlist] = l; ntlist += 1;
        }
    }
    // Three keyboard-abort cases. all-services storms EVERY driver, so the keyboard dies for sure (serial
    // only). A single USB host driver (xhci/ehci/ehci2) kills the keyboard ONLY if it is the controller yours is
    // on - we cannot know which (two controllers + hot-plug make detection unreliable), so we state the
    // proviso honestly rather than guess. Anything else leaves the keyboard alive (plain keyboard `q`).
    let target_usb = target.split(',').any(|s| matches!(s, "xhci" | "ehci" | "ehci2"));

    // Take the keyboard so a resurrected shell cannot steal our `q`. This is the moment the shell goes
    // "muted" for the duration of the run (unclaimed is the normal state, so this changes nothing else).
    ctx.claim_console_foreground();
    // chaos owns the screen now: the foreground gate sends every backgrounded task's console output to
    // serial only, so the muted shell can no longer smear our display. Clear it for a fresh canvas.
    gs::io::print(&ctx, "\x1b[2J\x1b[H");

    // Per-service aggregate tally (bounded; constant memory regardless of round count).
    let mut sv_name:    [[u8; NAME_MAX]; MAX_SVC] = [[0u8; NAME_MAX]; MAX_SVC];
    let mut sv_nlen:    [usize;    MAX_SVC] = [0usize;    MAX_SVC];
    let mut sv_killed:  [u64;      MAX_SVC] = [0u64;      MAX_SVC]; // AIMED, per-service
    let mut sv_flooded: [u64;      MAX_SVC] = [0u64;      MAX_SVC]; // AIMED, per-service
    let mut sv_floodcap:[Option<gs::cap::Cap>; MAX_SVC] = [None; MAX_SVC];
    // Why a service's flood column is N/A rather than a misleading 0: 0 = floodable (show the count),
    // 1 = reply-style (we kill it instead - flooding corrupts its reply stream), 2 = no acquirable send
    // endpoint (acquire_send_cap returned None). Discovered at runtime, not hardcoded.
    let mut sv_flood_na: [u8; MAX_SVC] = [0u8; MAX_SVC];
    let mut nsv = 0usize;

    let (mut round, mut killed, mut flooded, mut mempr, mut spawns) = (0u64, 0u64, 0u64, 0u64, 0u64);
    // Of `spawns`, the ones refused. The count above is what chaos FIRED, deliberately; this is what the
    // system did with it, so a run in which NO mem-pressure task ever ran says so instead of reading as a
    // pass (a Pi 2 run refused 982 of 1000 for want of a page-table root, `docs/wifi-usb.md` 47).
    let mut spawns_refused = 0u64;
    // Wall-clock start (RTC, year-guarded): the datetime for the "started HH:MM:SS" readout, and its epoch
    // for elapsed + the linear ETA (a pure extrapolation of elapsed over round progress, no outside truth).
    // `datetime()` is the kernel's RAW RTC. Machines without one (the Pi) read zero here, and since
    // clock slice 3 the wall clock lives in the `time` service, which chaos deliberately does not
    // depend on - it may have just killed it. So an unset clock is REPORTED as unset below rather than
    // rendered as 1970. Elapsed and the ETA ride the monotonic clock and are unaffected either way.
    let start_dt = gs::task::datetime(&ctx);
    let start_epoch = start_dt.epoch_secs();
    // How the wall clock relates to the monotonic counter, ONCE ANYBODY KNOWS. See `learn_wall_offset`.
    // ASK BEFORE THE STORM, WHILE THE SYSTEM IS STILL CALM.
    //
    // This only ever asked from inside the report loop, which runs while chaos is killing `time` several
    // times a second - so it kept meeting a freshly respawned instance that had not synced yet, got "no
    // clock" every time, and printed "clock not set yet" for a six minute run whose clock was correct
    // throughout. The one moment `time` is reliably healthy is right now, before the first round.
    //
    // Elapsed is zero here, so "now minus elapsed" is simply now.
    // CACHE THE OFFSET, NOT THE START TIME.
    //
    // `started` and `elapsed` must agree - they describe the same instant from two directions - and
    // storing them as two independent facts let them drift: a report showed `elapsed 3s`, then `elapsed
    // 0s` with `started` unchanged, which is arithmetically impossible for one run and means the two
    // were cached from different moments.
    //
    // They cannot disagree if only ONE thing is remembered. What is genuinely worth caching is neither
    // of them: it is the OFFSET between the wall clock and the monotonic counter, which is a property of
    // the machine and does not change while the clock holds. Both displayed values are then derived from
    // the same `start_mono`, so they are consistent by construction rather than by care.
    let mut wall_offset: Option<i64> = if start_dt.year >= 2000 {
        Some(start_epoch - gs::task::epoch_secs_monotonic(&ctx))
    } else {
        learn_wall_offset(&ctx)
    };
    // ELAPSED is measured on the MONOTONIC clock, not this wall-clock stamp: the wall clock is settable
    // (SNTP sets it on the RTC-less Pi), so a sync landing mid-run would make `now - start` jump by the
    // whole correction and report an absurd elapsed/ETA. The datetime above is kept for the "started ..."
    // readout, which is exactly what a wall clock IS for.
    let start_mono = gs::task::epoch_secs_monotonic(&ctx);
    // Seed the random-storm PRNG. Advanced each round so the subset differs round-to-round; only read
    // in the `target_random` branch.
    //
    // The seed must not rest on the wall clock alone. On a machine with no RTC the clock reads ZERO at
    // boot, so every term above was zero and every run drew the SAME "random" sequence - a chaos gate
    // that replays one scripted order while reporting that it randomised. Failure to vary is invisible
    // by construction here: the output looks equally random each time, and only comparing two runs
    // shows it. So mix three independent sources and require none of them:
    //   - the hardware RNG where the SoC has one (the Pi's BCM2835; ungated, entropy grants nothing),
    //   - the monotonic counter, which is real from boot even with no clock at all,
    //   - the wall clock, when it happens to be set.
    //
    // AND IT IS SAID. A seed nobody can see makes a run nobody can name: a break at round 400 million
    // could be reported only as "somewhere". So the seed is printed when the run starts and again in its
    // report, and `seed <n>` sets it. What that buys is stated with it, because it is easy to overclaim:
    // a seed replays the DRAWS, not the run. One draw is made per LIVE service per round, and which are
    // live depends on restart timing across cores, so two runs on one seed part ways at the first round
    // whose timing differs. It narrows a report to one run's decision stream; it does not make a break
    // repeat on demand.
    let seed = given_seed.unwrap_or((start_epoch as u64)
        ^ ((start_dt.minute as u64) << 24) ^ ((start_dt.second as u64) << 40)
        ^ ((gs::task::hw_random(&ctx).unwrap_or(0) as u64) << 8)
        ^ ((start_mono as u64) << 17));
    let mut rng = Rng::new(seed);
    if target_random {
        gs::io::println_fmt(&ctx, format_args!(
            "chaos: seed {} ({}) - `chaos max-carnage all-services <n> seed {}` replays these draws, not this run's timing",
            seed, if given_seed.is_none() || seed_drawn_by_shell { "drawn" } else { "given" }, seed));
    } else if given_seed.is_some() && !seed_drawn_by_shell {
        gs::io::println(&ctx, "chaos: a seed has no effect on an aimed run - only `all-services` draws at random");
    }

    // Reap ORPHANED mem-pressure tasks left by a PRIOR chaos run that was itself killed mid-run before
    // its end-of-run cleanup (below) could reap them (audit L5). chaos cannot clean up after its own
    // death (a dead task runs nothing), so the next run adopts the orphans and frees them + their held
    // memory here, at the start - the run-boundary reap that the killed run's end-boundary reap missed.
    // Bounded (a kill racing a respawn cannot spin forever); a no-op when there are none.
    {
        let mut g = 0u32;
        while slot_of(&ctx, "mem-pressure").is_some() && g < 512 {
            let _ = ctx.kill("mem-pressure"); g += 1;
        }
        if g > 0 { ctx.log_fmt(format_args!("chaos: reaped {} orphaned mem-pressure task(s) from a prior killed run", g)); }
    }

    // The work under the storm, and its aimed kills' own draws, so `verify` does not change which services a seed picks.
    let mut held = 0u64;   // what this task allocated and still holds, which the verdict must not call a leak
    let mut aimed = Rng::new(seed ^ 0xA5A5_5A5A_C3C3_3C3C);
    let mut checking = if verify { verify::Verify::begin(&ctx, &fetch[..fetch_len]) } else { None };
    // Asked to verify and unable to: the storm alone would end looking like the run that was asked for.
    if verify && checking.is_none() { rounds = 0; }

    'carnage: loop {
        // `q` aborts (round boundary; also polled between each kill/flood in the sweep below, so one q
        // press aborts within a sub-step rather than lagging a whole round). The kernel buffers the
        // keypress across input-driver churn, so it is caught here.
        if let Some(b) = ctx.try_console_read() { if b == b'q' || b == b'Q' { ack_quit(&ctx); break; } }
        if round >= rounds { break; } // the bounded run is complete (rounds is always > 0 - the shell requires it)

        round += 1;

        // Pick this round's victims. For "all-services", a coin flip per live task (about half, at least
        // one), skipping only chaos's own apparatus (`is_transient`: chaos and its mem-pressure tasks -
        // `observe*` is NOT skipped, see the C2-1 note there); for a comma list, every listed service; for
        // a single target, that one. (This said "one sweep over EVERY live service, evenly", which the
        // random subset below contradicts.)
        let mut cand: [([u8; NAME_MAX], usize); MAX_CAND] = [([0u8; NAME_MAX], 0usize); MAX_CAND];
        let mut ncand = 0usize;
        if target_random {
            // DYNAMIC victim set: SCAN the live task table (no hardcoded service list - a driver the
            // hardware lacks simply isn't found, so it can't be phantom-killed) and take a RANDOM subset
            // this round - vary WHICH and HOW MANY, each live non-transient service in with ~50%
            // probability (a fresh PRNG draw). Supervisor included at any point - no protected-last.
            for slot in 0..256u32 {
                if ncand >= MAX_CAND { break; }
                let st = ctx.task_stat(slot);
                if !st.valid || st.state == 4 /* Dead */ { continue; }
                let nm = st.name_str();
                if is_transient(nm) { continue; }
                if (rng.next() & 1) == 1 {
                    let b = nm.as_bytes(); let l = b.len().min(NAME_MAX);
                    cand[ncand].0[..l].copy_from_slice(&b[..l]); cand[ncand].1 = l; ncand += 1;
                }
            }
            // If the coin flips picked nothing, take the first live victim so a round is never a no-op.
            if ncand == 0 {
                for slot in 0..256u32 {
                    let st = ctx.task_stat(slot);
                    if !st.valid || st.state == 4 { continue; }
                    let nm = st.name_str();
                    if is_transient(nm) { continue; }
                    let b = nm.as_bytes(); let l = b.len().min(NAME_MAX);
                    cand[0].0[..l].copy_from_slice(&b[..l]); cand[0].1 = l; ncand = 1;
                    break;
                }
            }
        } else if target_list {
            // Multi-target: every listed service is a candidate this round (all killed below).
            for t in 0..ntlist {
                if ncand < MAX_CAND {
                    let l = tlist_len[t];
                    cand[ncand].0[..l].copy_from_slice(&tlist[t][..l]); cand[ncand].1 = l; ncand += 1;
                }
            }
        } else {
            let tb = target.as_bytes(); let l = tb.len().min(NAME_MAX);
            cand[0].0[..l].copy_from_slice(&tb[..l]); cand[0].1 = l; ncand = 1;
        }

        // Per sweep: FLOOD every floodable victim and KILL every reply-style one (shell/fs can't be flooded
        // - it corrupts their reply stream - so a kill is how they get hit). A floodable victim is then
        // killed too: always in a random or list run, and in a single-target run whenever the rotor
        // `kill_pick` lands on it - which, with one candidate, is every round.
        let kill_pick = if ncand > 0 { ((round - 1) % ncand as u64) as usize } else { usize::MAX };
        let (mut sweep_killed, mut sweep_flooded) = (0u64, 0u64);
        for c in 0..ncand {
            // Poll q between each kill/flood: a round can take seconds (services respawn), so checking
            // only at the round top made one q press lag a whole round. Now one press aborts within a
            // sub-step. (`break 'carnage` exits the round loop; the kernel buffers the key across churn.)
            if let Some(b) = ctx.try_console_read() { if b == b'q' || b == b'Q' { ack_quit(&ctx); break 'carnage; } }
            let nl = cand[c].1;
            let mut nbuf = [0u8; NAME_MAX]; nbuf[..nl].copy_from_slice(&cand[c].0[..nl]);
            let name = str_of(&nbuf[..nl]);

            // Find-or-add this service's tally slot (its kill + flood counts + cached flood cap share it).
            let mut idx = None;
            for s in 0..nsv { if sv_name[s][..sv_nlen[s]] == nbuf[..nl] { idx = Some(s); break; } }
            if idx.is_none() && nsv < MAX_SVC {
                sv_name[nsv][..nl].copy_from_slice(&nbuf[..nl]); sv_nlen[nsv] = nl;
                idx = Some(nsv); nsv += 1;
            }
            let Some(s) = idx else {
                ctx.log_fmt(format_args!("chaos: {} is LEFT ALONE - the table holds {} services and is full", name, MAX_SVC));
                continue;
            };

            if name == "shell" || name == "fs" {
                // Reply-style: KILL every sweep. The kill bumps the endpoint generation, so reclaim any
                // cached flood cap (RECLAIM, don't drop) or a long run fills the 64-slot cap table.
                let _ = ctx.kill(name);
                killed += 1; sv_killed[s] += 1; sweep_killed += 1;
                sv_flood_na[s] = 1;
                if let Some(h) = sv_floodcap[s].take() { gs::cap::remove(&ctx, h); }
            } else {
                // Floodable: FLOOD every sweep...
                match flood(&ctx, name, &mut sv_floodcap[s]) {
                    // Reset na to 0 on success: a floodable service the rotor just killed can be mid-restart
                    // on the next sweep and briefly fail acquire_send_cap (na=2 below); without this reset the
                    // column would stay "N/A (no-ep)" forever while the count keeps climbing - a lying cell.
                    Some(_) => { flooded += 1; sv_flooded[s] += 1; sweep_flooded += 1; sv_flood_na[s] = 0; }
                    None    => { if sv_flood_na[s] == 0 { sv_flood_na[s] = 2; } } // no endpoint right now
                }
                // ...and KILL it: when the rotor lands here (a single target - every round, as it is the
                // only candidate), OR always in a multi-target list run (semantics B) or the RANDOM storm
                // (every service the round PICKED goes down this round).
                if c == kill_pick || target_list || target_random {
                    let _ = ctx.kill(name);
                    killed += 1; sv_killed[s] += 1; sweep_killed += 1;
                    if let Some(h) = sv_floodcap[s].take() { gs::cap::remove(&ctx, h); }
                }
            }
        }

        // SYSTEM-WIDE, once per sweep: chaos allocs a chunk of its OWN memory and fires one mem-pressure
        // spawn. Count what chaos FIRED (one of each, every sweep), CONSISTENT with the kill-storm/flood-
        // storm columns above (also fired-counts) - so all four climb with the rounds. The system's RESPONSE
        // bounds the effect, NOT the counter: chaos's own alloc plateaus at its contract memory limit (later
        // allocs return AllocDenied), and only the FIRST mem-pressure TASK runs: it holds its memory until
        // the cleanup below, and the kernel refuses every later spawn as `already running`, since one name is
        // one task. So `N spawns (N-1 refused)` is the designed report, not a fault, and the supervisor's line
        // for each refusal says `AlreadyRunning`.
        // The system holding IS the point; the offense is what we count.
        // (Reclaimed at cleanup below.)
        if ctx.alloc_mem(MEMP_CHUNK).is_ok() { held += MEMP_CHUNK as u64; }
        mempr += 1;
        if ctx.spawn("mem-pressure").is_err() { spawns_refused += 1; }
        spawns += 1;

        // Redraw the per-service TABLE in place. We build the whole frame into one buffer and flush it in
        // a couple of writes (not ~one per line), so the framebuffer redraws without flicker. Home the
        // cursor (NOT `\x1b[J`, which blanks the screen and flickers); each line erases to its end
        // (`\x1b[K`) so a shorter value overwrites cleanly. The table only GROWS (a service appends the
        // first time chaos hits it), so the in-place redraw never leaves a stale row below it. The table
        // shows only what chaos FIRED - the kills + floods it itself counted - plus the global spawn count.
        let mut f = FrameBuf::new();
        let _ = write!(f, "\x1b[H");
        let _ = write!(f, "  C H A O S   max-carnage    target: {}    ({})\x1b[K\r\n",
            target, if target_all || target_random { "'q' to quit via SERIAL" } else { "'q' to quit" });
        // rounds is always > 0 - the shell requires an explicit count; there is no uncapped run.
        let pct = round * 100 / rounds; // round is 1..=rounds, so pct is 1..=100
        let _ = write!(f, "  round {} / {} ({}%)\x1b[K\r\n", round, rounds, pct);
        // Wall-clock status line: when it began, how long it has run, and a linear ETA (no outside truth -
        // a pure extrapolation of elapsed over round progress). until-q has no total, so remains is n/a.
        let elapsed = (gs::task::epoch_secs_monotonic(&ctx) - start_mono).max(0) as u64;
        // Say "clock not set" rather than render a zero date as if it were a time.
        //
        // This board has no RTC, so before SNTP lands the wall clock is epoch 0 and this printed
        // "Thu 1970-01-01 00:00:00" - a fiction with the shape of a fact. `elapsed` is unaffected: it
        // comes from the MONOTONIC counter, which is real from boot, so the run's own timing stays
        // honest either way. Report what is known, and say so when something is not (§26.7).
        // ASK ONCE THE CLOCK EXISTS, then never again. See `learn_wall_offset` for why chaos may ask
        // the `time` service without depending on it.
        if wall_offset.is_none() {
            wall_offset = learn_wall_offset(&ctx);
        }
        match wall_offset {
            // Derived from the SAME `start_mono` the elapsed above uses, so the two always agree.
            Some(off) => {
                let d = gs::task::Datetime::from_epoch_secs(start_mono + off);
                let _ = write!(f, "  started {} {:04}-{:02}-{:02} {:02}:{:02}:{:02}  |  elapsed ",
                    WEEKDAYS[(d.weekday() as usize) % 7], d.year, d.month,
                    d.day, d.hour, d.minute, d.second);
            }
            None => { let _ = write!(f, "  started (clock not set yet)  |  elapsed "); }
        }
        write_dur(&mut f, elapsed);
        if rounds > 0 && round > 0 {
            let _ = write!(f, "  |  remains ~");
            write_dur(&mut f, elapsed * rounds.saturating_sub(round) / round);
        } else {
            let _ = write!(f, "  |  remains n/a");
        }
        let _ = write!(f, "\x1b[K\r\n");
        // The first column is as wide as the longest name: a package's has its publisher in it.
        let w = sv_nlen[..nsv].iter().copied().fold(16, usize::max);
        let _ = write!(f, "  {:-<r$}\x1b[K\r\n", "", r = w + 36);
        let _ = write!(f, "  {:<w$} {:>10} {:>11}\x1b[K\r\n", "service", "kill-storm", "flood-storm");
        for s in 0..nsv {
            let nm = str_of(&sv_name[s][..sv_nlen[s]]);
            // flood cell: a LOUD N/A (with the reason) where flooding does not apply, else the count. A
            // bare 0 reads as "tried, got nothing"; this says "not applicable, and why".
            match sv_flood_na[s] {
                1 => { let _ = write!(f, "  {:<w$} {:>10} {:>11}\x1b[K\r\n", nm, sv_killed[s], "N/A (reply)"); }
                2 => { let _ = write!(f, "  {:<w$} {:>10} {:>11}\x1b[K\r\n", nm, sv_killed[s], "N/A (no-ep)"); }
                _ => { let _ = write!(f, "  {:<w$} {:>10} {:>11}\x1b[K\r\n", nm, sv_killed[s], sv_flooded[s]); }
            }
        }
        let _ = write!(f, "  {:-<r$}\x1b[K\r\n", "", r = w + 36);
        let _ = write!(f, "  flood N/A: reply = killed instead (reply-style); no-ep = no send endpoint\x1b[K\r\n");
        let _ = write!(f, "  system:  mem-pressure {}   spawn-storm {}\x1b[K\r\n", mempr, spawns);
        if target_all || target_random {
            let _ = write!(f, "  kernel: ALIVE   abort: 'q' in the SERIAL console (keyboard dead)\x1b[K\r\n");
        } else if target_usb {
            let _ = write!(f, "  kernel: ALIVE   abort: 'q' on the keyboard, or SERIAL if it's on {}\x1b[K\r\n", target);
        } else {
            let _ = write!(f, "  kernel: ALIVE   abort: 'q' (keyboard alive)\x1b[K\r\n");
        }
        f.flush(&ctx);
        // Per-round line to the kernel LOG (serial + ring buffer, NOT the in-place framebuffer panel), so
        // the SERIAL LOG keeps a scrolling history of the storm for troubleshooting. The CSI panel above
        // overwrites itself in place each round; without this the serial would show only the latest frame.
        // This records the per-round ATTACK + victim - the trail the operator relies on.
        ctx.log_fmt(format_args!(
            "chaos round {}: swept {} svc, {} flooded, {} killed, +mem +spawn", round, ncand, sweep_flooded, sweep_killed));

        // Pace the round. With the recovery wait gone the loop would otherwise spin in milliseconds,
        // flooding the serial log and outrunning the eye. Yield a modest beat, still polling `q` (from the
        // SERIAL console - the keyboard is a chaos target) so an abort lands promptly.
        // SLEEP the beat, do not spin it. The old loop yielded up to 200 000 times to burn one second,
        // which pegs a core for the whole run and inflates CORE_TOTAL_TICKS - the observer distorting
        // what it observes, the same trap the shell's muted branch documents. Sleeping in short chunks
        // keeps `q` responsive (worst case one chunk, not one beat) and leaves the CPU to the services
        // being tortured, which is the thing under test.
        let mut waited = 0u64;
        while waited < pace_ms {
            if let Some(v) = checking.as_mut() {
                if target_random { killed += v.aim(&ctx, &mut aimed); }
            }
            if let Some(b) = ctx.try_console_read() { if b == b'q' || b == b'Q' { ack_quit(&ctx); break 'carnage; } }
            gs::task::sleep_ms(&ctx, PACE_CHUNK_MS);
            waited += PACE_CHUNK_MS;
        }
    }

    // The live per-service TABLE above IS the report - the user wanted the end to LOOK like the table, not
    // switch to a separate screen. So leave the final frame in place (no `\x1b[2J`) and just append one
    // summary line below it (which also carries the substrings the shell test greps for).
    gs::io::println(&ctx, "=== chaos max-carnage: report ===");
    if target_random {
        gs::io::println_fmt(&ctx, format_args!("seed: {}", seed));
    }
    gs::io::println_fmt(&ctx, format_args!(
        "total: {} rounds, {} kills, {} flooded, {} mem-pressure, {} spawns ({} refused). kernel: alive (this command returned).",
        round, killed, flooded, mempr, spawns, spawns_refused));
    // Later spawns are EXPECTED to be refused, as already running, while the first one holds its memory; every one refused
    // means none ever ran, and the memory-pressure dimension of this run was not exercised at all.
    if spawns != 0 && spawns_refused == spawns {
        gs::io::println(&ctx, "NOTE: every mem-pressure spawn was refused - no memory-pressure task ran, so that dimension was not exercised (see the kernel log for why).");
    }

    // Reclaim any flood caps still cached, so the run leaves the cap table as it found it.
    for c in sv_floodcap.iter_mut() { if let Some(h) = c.take() { gs::cap::remove(&ctx, h); } }
    // The sweep fired one mem-pressure spawn per sweep (the spawn-storm dimension) and only the first ran,
    // since the rest were refused as already running; reclaim ALL the same: kill until none remain, not
    // just once, so a task that outlives one kill (or a prior run's orphan) cannot leak its held memory. Bounded so a kill racing a respawn cannot spin forever. This runs BEFORE the shell-wait
    // below, so freeing the task pool lets a killed shell respawn into a slot.
    reap_hogs(&ctx);

    if let Some(v) = checking { v.judge(&ctx, held); }

    // HANDOFF - the order is load-bearing. Our last kill may have just taken the shell, so FIRST wait
    // (bounded) for a live shell to hand the keyboard back to, THEN release the foreground so that shell
    // resumes reading, THEN self-terminate so a finished run leaves no chaos task behind. Releasing
    // before a live shell exists would leave a window with no keyboard owner.
    let t0 = gs::task::epoch_secs_monotonic(&ctx);
    let mut k = 0u32;
    while slot_of(&ctx, "shell").is_none() {
        gs::task::yield_now(&ctx); k += 1;
        if k % POLL_EVERY == 0 && gs::task::epoch_secs_monotonic(&ctx) - t0 >= RECOVER_SECS { break; }
        // THE hang. Without this, a run that ends with no live shell spins here forever on any board
        // without an RTC - and because the release below never runs, the console stays claimed by a
        // task that will never finish: no prompt, no overlay, nothing. The foreground made that
        // failure visible; it did not create it (before, the gate was hardwired open, so a stuck
        // owner cost nothing). A missed handoff must degrade to "release anyway", never to a wedge.
        if k >= HANDOFF_MAX_YIELDS {
            gs::io::println(&ctx, "chaos: no live shell after the run - releasing the console anyway");
            break;
        }
    }
    // Cosmetic hand-off pacing, NOT a completion wait (Commandment VIII): the live-shell TRUTH is
    // already established by the bounded slot_of loop above. This fixed pad only smooths the console
    // hand-back so our "done" line and the shell's redrawn prompt do not interleave; skipping it risks
    // at worst a momentary cosmetic glitch, never incorrectness. Deliberately time-based, not a truth-wait.
    // Clock-bounded for the same reason as the round beat: 4000 yields is a blink where a yield is cheap
    // and ~40 s on the Pi 2, where a lone runnable task pays a full quantum per yield. Cosmetic pacing
    // should cost a moment on every machine, not most of a minute on one.
    let settle_t0 = gs::task::epoch_secs_monotonic(&ctx);
    for k in 0..SHELL_SETTLE_YIELDS {
        gs::task::yield_now(&ctx);
        if k % POLL_EVERY == 0 && gs::task::epoch_secs_monotonic(&ctx) - settle_t0 >= SETTLE_SECS { break; }
    }
    // Print our last line FIRST, then release. The muted shell only draws its prompt once it regains the
    // foreground, so releasing BEFORE this printed "done" made the shell's `gsh>` land before the text
    // (the "switches screen, press Enter to see the prompt" glitch). done -> release -> the shell draws a
    // clean prompt right below.
    gs::io::println(&ctx, "chaos: done - foreground returned to the shell");
    ctx.release_console_foreground();

    // Self-terminate so chaos does not linger in the task list (`observe` showed a parked chaos long
    // after a run). The kernel's kill syscall now switches away on a self-kill (handle_kill ->
    // current_task_is_dead -> yield_current), so this never returns - no "no running task" panic (the
    // bug that forced the earlier park-and-reap). The park is an unreachable safety net for `-> !`.
    let _ = ctx.kill("chaos");
    gs::ipc::park(&ctx);
}
