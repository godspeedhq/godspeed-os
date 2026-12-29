// SPDX-License-Identifier: Apache-2.0
//! `chaos max-carnage ... verify`: real work under the storm, kills aimed at it, and a verdict.
//!
//! Without it a run says one thing, that the kernel is alive. With it, `chaos-work` keeps writing files and
//! asking the network and the clock while the storm runs, and the run ends PASS or FAIL on what it found: every
//! service that was running is running again, everything that worked works again, nothing it was promised was
//! lost or damaged, and the memory came back.
//!
//! The judging of the services is by the kernel's task table and `chaos-work`'s own requests, never by asking
//! the supervisor, which is one of the victims. It is asked one thing, before the storm: which services it restarts.

use crate::{slot_of, str_of, Rng, NAME_MAX};
use godspeed as gs;
use gs::driver::wait::Since;
use gs::{ipc::Message, ServiceContext};
use godspeed_supcmd::supcmd;

const MAX_BASE: usize = 32;
/// How long the work may take to show what it can do before the storm, and to finish after it.
const READY_MS: u64 = 60_000;
const FINISH_MS: u64 = 240_000;
/// A service is steady when nothing has restarted for this long.
const STEADY_MS: u64 = 5_000;
const BACK_MS: u64 = 90_000;
const STEP_MS: u64 = 25;
/// Free memory may end this much lower and still pass: a respawned service that had not yet done, at the start,
/// the work that made it ask for memory. A leak of a page a round passes it by 1000 rounds.
const FRAMES_SLACK: u64 = 1024;

/// What `chaos-work` counted for one kind of work. The order of its report.
#[derive(Clone, Copy, Default)]
struct Kind { ok: u32, failed: u32, longest_ms: u32, back_ms: u32 }

const KINDS: [&str; 4] = ["disk", "network", "clock", "fetch"];

#[derive(Clone, Copy, Default)]
struct Totals { done: bool, finishing: bool, wrong: u32, checked: u32, volume: u32, kinds: [Kind; 4] }

struct Base { name: [u8; NAME_MAX], len: usize, back_ms: Option<u32> }

pub struct Verify {
    base: [Base; MAX_BASE],
    nbase: usize,
    frames: Option<u64>,
    endpoints: Option<u32>,
    before: Totals,
    now: Totals,
    /// Kills that landed inside a write, and on a service that had only just come back.
    mid_write: u32,
    returning: u32,
}

/// Whether a killed `name` is started again: the supervisor's own list (`supcmd::MANAGED`), an installed package
/// (`publisher/name`), or the supervisor itself, which the kernel starts.
fn restarted(managed: &[u8], name: &str) -> bool {
    if name == "supervisor" || name.contains('/') { return true; }
    let mut rest = managed.get(2..).unwrap_or(&[]);
    while let Some((&len, tail)) = rest.split_first() {
        let Some(n) = tail.get(..len as usize) else { return false };
        if n == name.as_bytes() { return true; }
        rest = &tail[len as usize..];
    }
    false
}

impl Verify {
    /// Take the measure of the machine and start the work. `None` when the work could not be started, said.
    pub fn begin(ctx: &ServiceContext, fetch: &[u8]) -> Option<Verify> {
        gs::io::println(ctx, "chaos: verify - starting the work the storm will land on...");
        let _ = ctx.kill("chaos-work");
        let mut v = Verify {
            base: [const { Base { name: [0; NAME_MAX], len: 0, back_ms: None } }; MAX_BASE], nbase: 0,
            frames: ctx.inspect_kernel_free_frames(), endpoints: ctx.inspect_kernel_endpoint_count(),
            before: Totals::default(), now: Totals::default(), mid_write: 0, returning: 0,
        };
        // Only what comes back when killed is owed back. A helper the shell starts for one job (`copier`) is ended by
        // a kill for good, and one left from an earlier job was judged missing (VisionFive, 2026-12-27).
        let q = Message::from_bytes(&[supcmd::MARKER, supcmd::MANAGED]);
        let managed = gs::call::request_within(ctx, "supervisor", &q, 2).ok()
            .filter(|m| m.payload_bytes().first() == Some(&supcmd::OK));
        if managed.is_none() {
            gs::io::println(ctx, "chaos: verify - the supervisor did not say what it restarts, so every running service is judged");
        }
        for slot in 0..256u32 {
            let st = ctx.task_stat(slot);
            if !st.valid || st.state == 4 || crate::is_transient(st.name_str()) || v.nbase == MAX_BASE { continue; }
            let owed = managed.as_ref().map_or(true, |m| restarted(m.payload_bytes(), st.name_str()));
            if !owed { continue; }
            let (b, n) = (&mut v.base[v.nbase], st.name_str().len());
            b.name[..n].copy_from_slice(st.name_str().as_bytes());
            b.len = n;
            v.nbase += 1;
        }
        if !crate::start_work(ctx) {
            gs::io::println(ctx, "chaos: verify - the work could not be started, so there is nothing to verify");
            return None;
        }
        let mut start = [0u8; 256];
        start[0] = 1;
        let n = fetch.len().min(start.len() - 1);
        start[1..1 + n].copy_from_slice(&fetch[..n]);
        if !say(ctx, &start[..1 + n]) || !v.wait_done(ctx, READY_MS, false) {
            gs::io::println(ctx, "chaos: verify - the work did not report before the storm, so there is nothing to verify");
            let _ = ctx.kill("chaos-work");
            return None;
        }
        v.before = v.now;
        for (k, name) in KINDS.iter().enumerate() {
            let t = v.before.kinds[k];
            if t.ok == 0 && (k != 3 || !fetch.is_empty()) {
                gs::io::println_fmt(ctx, format_args!("chaos: verify - {} does not work before the storm, so it is not judged", name));
            }
        }
        Some(v)
    }

    /// Take in what the work has said. True when it is half way through writing a file.
    fn hear(&mut self, ctx: &ServiceContext) -> bool {
        let mut mid = false;
        while let Some(m) = gs::ipc::try_recv(ctx) {
            let b = m.payload_bytes();
            match b.first() {
                Some(1) => mid = true,
                Some(2) if b.len() >= 1 + 4 * 20 => {
                    let v = |k: usize| u32::from_le_bytes([b[1 + 4 * k], b[2 + 4 * k], b[3 + 4 * k], b[4 + 4 * k]]);
                    self.now = Totals { done: v(0) & 1 != 0, finishing: v(0) & 2 != 0, wrong: v(1), checked: v(2), volume: v(3), kinds: [Kind::default(); 4] };
                    for (k, t) in self.now.kinds.iter_mut().enumerate() {
                        *t = Kind { ok: v(4 + 4 * k), failed: v(5 + 4 * k), longest_ms: v(6 + 4 * k), back_ms: v(7 + 4 * k) };
                    }
                }
                _ => {}
            }
        }
        mid
    }

    /// One look between rounds of a random storm: kill where it hurts. Returns how many it killed.
    pub fn aim(&mut self, ctx: &ServiceContext, rng: &mut Rng) -> u64 {
        let mut killed = 0;
        if self.hear(ctx) && rng.next() & 1 == 1 {
            let victim = if rng.next() & 1 == 1 { "fs" } else { "block-driver" };
            if ctx.kill(victim).is_ok() { self.mid_write += 1; killed += 1; }
        }
        // One service, picked at random, killed if it came back within the last second.
        if self.nbase != 0 && rng.next() & 3 == 0 {
            let b = &self.base[(rng.next() % self.nbase as u64) as usize];
            let name = str_of(&b.name[..b.len]);
            if let Some(slot) = slot_of(ctx, name) {
                let st = ctx.task_stat(slot);
                if st.valid && st.restart_count != 0 && st.uptime_secs == 0 && ctx.kill(name).is_ok() {
                    self.returning += 1;
                    killed += 1;
                }
            }
        }
        killed
    }

    /// Tell the work the storm is over, once a second until it says it heard: it may have no reply mailbox of its
    /// own, and then a wait for an answer takes whatever comes. `step` counts the caller's looks.
    fn say_over(&mut self, ctx: &ServiceContext, step: u64) {
        self.hear(ctx);
        if !self.now.finishing && step % (1000 / STEP_MS) == 0 { let _ = say(ctx, &[2]); }
    }

    fn wait_done(&mut self, ctx: &ServiceContext, ms: u64, over: bool) -> bool {
        self.now.done = false;
        for step in 0..ms / STEP_MS {
            if over { self.say_over(ctx, step) } else { self.hear(ctx); }
            if self.now.done { return true; }
            if quit(ctx) { return false; }
            gs::task::sleep_ms(ctx, STEP_MS);
        }
        false
    }

    /// After the last kill. Prints the report and the verdict. `held` is what `chaos` itself allocated since
    /// `begin`, which is not a leak.
    pub fn judge(mut self, ctx: &ServiceContext, held: u64) {
        let ended = Since::now(ctx);
        gs::io::println(ctx, "chaos: verify - the storm is over, checking what it left ([q] quit)");

        // Every service back, and then none of them restarting.
        let mut last_restarts = u64::MAX;
        let mut steady = 0u64;
        for step in 0..BACK_MS / STEP_MS {
            self.say_over(ctx, step);
            let (mut restarts, mut all) = (0u64, true);
            for b in self.base[..self.nbase].iter_mut() {
                match slot_of(ctx, str_of(&b.name[..b.len])) {
                    Some(s) => {
                        restarts += ctx.task_stat(s).restart_count;
                        b.back_ms.get_or_insert(ended.elapsed_ms(ctx) as u32);
                    }
                    None => { all = false; b.back_ms = None; }
                }
            }
            steady = if all && restarts == last_restarts { steady + STEP_MS } else { 0 };
            last_restarts = restarts;
            if steady >= STEADY_MS || quit(ctx) { break; }
            gs::task::sleep_ms(ctx, STEP_MS);
        }
        let finished = self.now.done && self.now.volume != 0 || self.wait_done(ctx, FINISH_MS, true);
        let _ = ctx.kill("chaos-work");
        // Again: the storm's last request for one waits with the supervisor, and a supervisor that had just been
        // killed read it two seconds after `chaos` had tidied up (VisionFive, 2026-12-27: 7090 pages "lost").
        crate::reap_hogs(ctx);
        gs::task::sleep_ms(ctx, 500);

        let mut faults = 0u32;
        let mut fault = |what: core::fmt::Arguments| {
            faults += 1;
            gs::io::println_fmt(ctx, format_args!("  FAIL  {}", what));
        };
        gs::io::println(ctx, "=== chaos verify: report ===");
        let slowest = self.base[..self.nbase].iter().filter_map(|b| b.back_ms.map(|ms| (ms, b))).max_by_key(|(ms, _)| *ms);
        let back = self.base[..self.nbase].iter().filter(|b| b.back_ms.is_some()).count();
        if let Some((ms, b)) = slowest {
            gs::io::println_fmt(ctx, format_args!("services: {} of {} running again, the last ({}) {} ms after the storm",
                back, self.nbase, str_of(&b.name[..b.len]), ms));
        }
        for b in self.base[..self.nbase].iter().filter(|b| b.back_ms.is_none()) {
            fault(format_args!("{} did not come back - the log says why (supervisor: ...)", str_of(&b.name[..b.len])));
        }
        if back == self.nbase && steady < STEADY_MS { fault(format_args!("a service is still restarting")); }

        gs::io::println_fmt(ctx, format_args!("aimed kills: {} in the middle of a file, {} on a service just come back",
            self.mid_write, self.returning));
        for (k, name) in KINDS.iter().enumerate() {
            let (b, t) = (self.before.kinds[k], self.now.kinds[k]);
            if b.ok == 0 { continue; }
            // A back time is measured only by work that has finished; until then it reads as never.
            let back = if t.back_ms == u32::MAX { None } else { Some(t.back_ms) };
            match back {
                Some(ms) => gs::io::println_fmt(ctx, format_args!("{}: {} done, {} failed, longest gap {} ms, working {} ms after the storm",
                    name, t.ok, t.failed, t.longest_ms, ms)),
                None => fault(format_args!("{} never worked again ({} done, {} failed)", name, t.ok, t.failed)),
            }
        }
        if !finished { fault(format_args!("the work did not finish its checks")); }
        gs::io::println_fmt(ctx, format_args!("files: checked {} times, {} wrong", self.now.checked, self.now.wrong));
        if self.now.wrong != 0 { fault(format_args!("{} answer(s) were wrong - the log says which (chaos-work: WRONG)", self.now.wrong)); }
        if self.before.kinds[0].ok != 0 && finished && self.now.volume != 1 { fault(format_args!("the volume does not check clean")); }

        match (self.frames, ctx.inspect_kernel_free_frames()) {
            (Some(was), Some(is)) => {
                let is = is + held / 4096;
                gs::io::println_fmt(ctx, format_args!("memory: {} pages free before, {} after", was, is));
                if is + FRAMES_SLACK < was { fault(format_args!("{} pages did not come back", was - is)); }
            }
            _ => fault(format_args!("the kernel did not say how much memory is free")),
        }
        match (self.endpoints, ctx.inspect_kernel_endpoint_count()) {
            (Some(was), Some(is)) => {
                gs::io::println_fmt(ctx, format_args!("endpoints: {} before, {} after", was, is));
                // One more for each service is not a leak: a service started late in a boot is given no reply mailbox of
                // its own (`backlog/not_required/74`), and may be given one when it is restarted. A leak grows with the kills.
                if is > was + self.nbase as u32 { fault(format_args!("{} endpoint(s) were left behind", is - was)); }
            }
            _ => fault(format_args!("the kernel did not say how many endpoints there are")),
        }
        if faults == 0 {
            gs::io::println(ctx, "verdict: PASS");
        } else {
            gs::io::println_fmt(ctx, format_args!("verdict: FAIL ({} fault(s))", faults));
        }
    }
}

fn quit(ctx: &ServiceContext) -> bool {
    matches!(ctx.try_console_read(), Some(b'q' | b'Q'))
}

/// Tell the work something. It reads its queue between steps, and a step can wait on a dead service.
fn say(ctx: &ServiceContext, bytes: &[u8]) -> bool {
    let Ok(cap) = gs::cap::acquire(ctx, "chaos-work") else { return false };
    let told = gs::ipc::try_send_to(ctx, cap, &Message::from_bytes(bytes)).is_ok();
    gs::cap::remove(ctx, cap);
    told
}
