// SPDX-License-Identifier: GPL-2.0-only
//! Per-core round-robin scheduler - §9.1, §9.3.
//!
//! Each core has a static run queue of up to MAX_TASKS slots.  Tasks are
//! pinned to cores at enqueue time and never migrate (§9.1).  The 10 ms
//! preemption quantum is enforced by each core's local timer (the local APIC on
//! x86-64); `yield` is advisory (§9.3).
//!
//! Cross-core wakeups (§8.4, §9.4): `wake_by_slot` sends a WAKE_RECEIVER
//! IPI when the target task lives on a different core.

use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use portable_atomic::AtomicU64;

use crate::arch::imp::context_switch::{switch_context, TaskContext};
use crate::capability::cap::{CapError, Capability};
use crate::capability::rights::Rights;
use crate::capability::table::CapTable;
use crate::ipc::endpoint::EndpointId;
use crate::ipc::message::Message;
use crate::ipc::routing;
use crate::smp::percpu::{num_cores, PerCore, PerCoreMut};
use crate::smp::SpinLock;
use crate::smp::names::NameTable;
use crate::task::state::TaskState;

// ---------------------------------------------------------------------------
// Flat task table (all cores share one array; tasks are pinned by TASK_CORE).
// ---------------------------------------------------------------------------

pub const MAX_TASKS: usize = 224;

/// Sentinel meaning "no task running" (scheduler idle loop active).
const IDLE: usize = MAX_TASKS;

static mut TASK_CTX:   [MaybeUninit<TaskContext>; MAX_TASKS] =
    [const { MaybeUninit::uninit() }; MAX_TASKS];
static mut TASK_CAP:   [MaybeUninit<CapTable>; MAX_TASKS] =
    [const { MaybeUninit::uninit() }; MAX_TASKS];
/// Per-task state stored as AtomicU8 so `wake_by_slot` (cross-core write)
/// and `block_and_reschedule` (CAS) are race-free (§8.4 lost-wakeup fix).
static TASK_STATE: [AtomicU8; MAX_TASKS] =
    [const { AtomicU8::new(TaskState::Dead as u8) }; MAX_TASKS];
/// Bytes of a task name the kernel keeps (`TASK_NAMES` below). Bounded and flat (26.6): a fixed 32
/// bytes per slot, no heap, no interner, no lifetimes.
const TASK_NAME_MAX: usize = crate::task::PEER_NAME_BYTES;

/// Per-task NAME, OWNED rather than borrowed.
///
/// This was `[&'static str; MAX_TASKS]`, which quietly required every task name to be a string
/// literal compiled into the kernel - and that is why the kernel held a `service_config` row per
/// service (it now holds one, `supervisor`): a caller-supplied name had nowhere to live. Owning the bytes is what lets a SPAWNER name
/// the task it is spawning (`docs/probe-params-design.md`).
///
/// The table is `smp::names::NameTable`: atomic bytes, read by COPY. A slot is reused, so a name
/// borrowed out of it could change in the hand of the code printing it (backlog/90 D24); `task_name`
/// returns a `TaskName` instead, which reads as a `&str` and cannot.
static TASK_NAMES: NameTable<MAX_TASKS, TASK_NAME_MAX> = NameTable::new();

/// A task's name, copied out of its slot (`smp::names::Name`).
pub type TaskName = crate::smp::names::Name<TASK_NAME_MAX>;

/// This slot's name, or `""` for a slot that has none.
pub fn task_name(slot: usize) -> TaskName { TASK_NAMES.get(slot) }

/// The name of the task this core is running, or `""` when it runs none.
pub fn current_task_name() -> TaskName { TASK_NAMES.get(current_task_slot()) }

/// Charge the counter ticks since this core was last here to the task it has run since then, or to nobody when it was idle.
///
/// Called by the core itself, with interrupts off, at every switch and every timer tick, so the time is COUNTED and not sampled. It was one count for
/// whoever a timer tick found, and a tick that came due inside the kernel was taken after it: work that ends in a wait, which is what a service does
/// with a message, was found idle (`backlog/fixed/275`).
#[inline]
fn charge_time(cid: usize) {
    let now = crate::arch::imp::read_cycle_counter();
    let since = CORE_CHARGED_TO.get(cid).0.swap(now, Ordering::Relaxed);
    let task = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
    if since == 0 || task >= MAX_TASKS { return; }
    let ran = now.saturating_sub(since);
    CORE_ACTIVE_TICKS.get(cid).0.fetch_add(ran, Ordering::Relaxed);
    TASK_RUN_TICKS[task].fetch_add(ran, Ordering::Relaxed);
}

/// Is core `cid` still using `slot` - either running it, or not yet finished leaving it?
///
/// The kill path's spin-wait asks this before reclaiming a task's stack and page tables. It used to
/// ask only about `CORE_CURRENT`, which a core releases one step before it stops USING the task. See
/// `CORE_LEAVING` for the window that opened and what fell into it.
fn core_still_using(cid: usize, slot: usize) -> bool {
    CORE_CURRENT.get(cid).load(Ordering::SeqCst) == slot
        || CORE_LEAVING.get(cid).0.load(Ordering::SeqCst) == slot as u64
}

/// Stop claiming the task this core is running, and start claiming that it is still LEAVING it.
///
/// **Every release but one goes through here so that no site can forget the second half; the abort of a
/// claim is `core_abort_claim`.** The first attempt
/// at this fix hand-placed the claim at the two `CORE_CURRENT = next` sites I had found by reading -
/// and there are FOUR, plus a dozen more that release to `IDLE`, several of them `Relaxed` against a
/// killer that reads `SeqCst`. Finding call sites by eye is exactly the method that produced the bug.
///
/// So this reads what it is about to release rather than being told, which makes it correct at a site
/// nobody remembered to think about, so long as `CORE_CURRENT` names the task being left. After an aborted
/// claim it names `next`, which is why those sites use `core_abort_claim` (backlog/90 D7). `IDLE` released as `IDLE` is harmless: it matches no slot, so the
/// killer's wait ignores it.
#[inline]
fn core_release_current(cid: usize, to: usize) {
    charge_time(cid);
    let leaving = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
    #[cfg(feature = "wake-trace")]
    wake_trace::note_run(to);
    // ORDER MATTERS AND SO DOES SeqCst: the killer must not be able to observe the release without
    // also observing the claim, or it concludes nobody is using a task this core is still standing on.
    CORE_LEAVING.get(cid).0.store(leaving as u64, Ordering::SeqCst);
    CORE_CURRENT.get(cid).store(to, Ordering::SeqCst);
}

/// Give up a claim on `next` while still standing on `prev`: the abort of the switch-in handshake.
///
/// Claim leaving `prev`, then release `CORE_CURRENT` to `IDLE`. A second `core_release_current` here read
/// `next` - published a moment earlier - as the task being left, so it claimed leaving `next` and dropped
/// `prev`, while the core was still on `prev`'s stack and translating through its root: a concurrent kill
/// of `prev` then found no core using it and freed both (backlog/90 D7). Correct whether or not `next` was
/// published, since `prev` is the task this core is on either way.
#[inline]
fn core_abort_claim(cid: usize, prev: usize) {
    charge_time(cid);
    #[cfg(feature = "wake-trace")]
    wake_trace::note_run(IDLE);
    CORE_LEAVING.get(cid).0.store(prev as u64, Ordering::SeqCst);
    CORE_CURRENT.get(cid).store(IDLE, Ordering::SeqCst);
}

/// `claim-abort-test`: abort site `site`'s claim of `next` once, as a kill that won the race would, and
/// put `next` back to Ready so it still runs (backlog/90 D7). Test builds only.
#[cfg(feature = "claim-abort-test")]
fn claim_abort_force(site: u8, next: usize) -> bool {
    static FORCED: AtomicU8 = AtomicU8::new(0);
    let bit = 1u8 << site;
    if FORCED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        let _ = TASK_STATE[next].compare_exchange(
            TaskState::Running as u8, TaskState::Ready as u8, Ordering::SeqCst, Ordering::SeqCst);
        return true;
    }
    false
}

/// `claim-abort-test`: after a forced abort, say whether this core still claims the task it is on.
#[cfg(feature = "claim-abort-test")]
fn claim_abort_report(site: &str, cid: usize, prev: usize) {
    let leaving = CORE_LEAVING.get(cid).0.load(Ordering::SeqCst);
    if leaving == prev as u64 {
        crate::kprintln!("claim-abort-test: {} abort on core {} still claims leaving slot {}", site, cid, prev);
    } else {
        crate::kprintln!("claim-abort-test: {} abort on core {} claims leaving {} - slot {} it is ON is UNCLAIMED", site, cid, leaving, prev);
    }
}

/// This core has re-entered the scheduler, so whatever it was leaving, it has left.
///
/// The first provable moment: re-entry means the previous `switch_context` completed, so the core is
/// on a different stack and in a different address space. Called at every scheduler entry rather than
/// after each `switch_context` call, because the switch into a FRESH task never returns - it `sret`s
/// to user through the trampoline - so "after the call" is a point some paths never reach.
#[inline]
fn core_finished_leaving(cid: usize) {
    CORE_LEAVING.get(cid).0.store(IDLE as u64, Ordering::SeqCst);
}

/// Per-task DECLARED SEND-PEERS, recorded at spawn.
///
/// The kernel authorises `AcquireSendCap` for a name a service DECLARED as a peer, so a service can
/// reacquire a peer that restarted (14.2/14.3) without holding the broad ACQUIRE_ANY. That check used
/// to read `service_config` - the kernel catalogue - which silently answers "declares nothing" for a
/// service whose config has moved to the supervisor (step C). The effect was a supervisor-owned
/// service being permanently unable to reacquire a restarted peer: `ping` looping
/// "reacquire failed, retrying next tick" forever after `pong` moved core.
///
/// So the kernel records what it was ACTUALLY wired with, which is the honest source anyway - the
/// wiring, not a declaration it has to look up somewhere. Bounded and flat (26.6): one row per
/// (task, peer) slot, in `smp::names::AtomicNameSet`, whose atomic bytes need no `unsafe`.
static TASK_PEERS: crate::smp::names::AtomicNameSet<
    { MAX_TASKS * crate::task::MAX_SEND_PEERS },
    { crate::task::PEER_NAME_BYTES }> = crate::smp::names::AtomicNameSet::new();

/// Record this task's declared send-peers. Called from the spawn path, with the slot reserved.
///
/// SAFE, deliberately: `AtomicNameSet` stores every byte atomically, so this needs no `unsafe` and
/// `task/scheduler.rs` stays at its 18.5 grandfathered floor.
pub fn set_task_peers(slot: usize, peers: &[&str]) {
    if slot >= MAX_TASKS { return; }
    for i in 0..crate::task::MAX_SEND_PEERS {
        TASK_PEERS.set(slot * crate::task::MAX_SEND_PEERS + i,
                       peers.get(i).copied().unwrap_or(""));
    }
}

/// Did this task declare `peer` as a send-peer at spawn?
pub fn task_declares_peer(slot: usize, peer: &str) -> bool {
    if slot >= MAX_TASKS || peer.is_empty() { return false; }
    (0..crate::task::MAX_SEND_PEERS)
        .any(|i| TASK_PEERS.matches(slot * crate::task::MAX_SEND_PEERS + i, peer))
}

static TASK_VALID: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// Which core each task is pinned to (set at enqueue time; immutable after).
///
/// Atomic, Relaxed: written by the spawning core and read by every core's scheduler, so as a `static mut`
/// it was a data race in the language's terms however the hardware behaved (backlog/90 D24). The ORDER is
/// still `TASK_VALID`'s and `TASK_STATE`'s Release/Acquire; a Relaxed load or store is the same instruction
/// the plain access was, on every port.
static TASK_CORE: [core::sync::atomic::AtomicU32; MAX_TASKS] = [const { core::sync::atomic::AtomicU32::new(0) }; MAX_TASKS];
/// Wakeup result written by `wake_by_slot`; returned by `block_and_reschedule`. Written by the WAKING core
/// and read by the woken task's, so atomic for the same reason (D24); published by the `TASK_STATE`
/// Release store that follows it and read after the Acquire that sees it.
static TASK_WAKEUP_ERR: [portable_atomic::AtomicI64; MAX_TASKS] =
    [const { portable_atomic::AtomicI64::new(0) }; MAX_TASKS];
/// Last message received by each task (filled by `store_recv_message`).
static mut TASK_RECV_BUF: [Option<Message>; MAX_TASKS] =
    [const { None }; MAX_TASKS];
/// Whether each task runs in ring-3 (true) or ring-0 (false).
static mut TASK_IS_USER: [bool; MAX_TASKS] = [false; MAX_TASKS];
/// Top of each ring-3 task's kernel stack (used to set TSS.rsp0 and
/// PER_CORE_SYSCALL.kernel_rsp before every switch to that task).
/// Zero for ring-0 tasks.
static TASK_KERNEL_STACK_TOP: [AtomicU64; MAX_TASKS] =
    [const { AtomicU64::new(0) }; MAX_TASKS];

/// Per-service-NAME restart counter. The first spawn of a name yields 0; each later spawn yields the
/// previous value + 1 (saturating at u64::MAX). Bounded to `NAME_RESTART_MAX` distinct names - past
/// that a name is untracked (reads 0) and we say so loudly (§26.7). Transient per-command utility
/// services (greet, roster, ...) also land here, but `observe`/`status` only ever show persistent
/// services, whose value is the true restart count.
const NAME_RESTART_MAX: usize = 64;

struct NameRestart {
    name:  [u8; TASK_NAME_MAX],
    len:   u8,
    count: u64,
}

struct NameRestartTable {
    entries: [NameRestart; NAME_RESTART_MAX],
    len:     usize,
}

impl NameRestartTable {
    const fn new() -> Self {
        Self {
            entries: [const { NameRestart { name: [0u8; TASK_NAME_MAX], len: 0, count: 0 } }; NAME_RESTART_MAX],
            len:     0,
        }
    }
}

static NAME_RESTART: SpinLock<NameRestartTable> = SpinLock::new(NameRestartTable::new());

/// `next_restart_count` for the spawn path, which writes it into the new task's context
/// (`ServiceContextData::instance`): which life of `name` the task about to start is.
pub(crate) fn restart_count_of(name: &str) -> u64 {
    next_restart_count(name)
}

/// Restart count to stamp on a (re)spawn of `name`: the value accrued by `bump_name_restart` at this
/// service's prior DEATHS. A name that never died - including every transient utility, which is never
/// bumped - reads 0. READ-ONLY: the increment happens at death and only for the restartable set, so
/// re-running a transient command (observe-*, greet, ...) is NOT a restart ("RESTARTS = it blew up,
/// not it was legitimately closed").
fn next_restart_count(name: &str) -> u64 {
    if name.is_empty() {
        return 0;
    }
    let tbl = NAME_RESTART.lock_irq();
    for i in 0..tbl.len {
        if &tbl.entries[i].name[..tbl.entries[i].len as usize] == name.as_bytes() {
            return tbl.entries[i].count;
        }
    }
    0
}

/// Record that restartable service `name` died (and will be respawned): bump its per-name restart
/// count. Called ONLY from the death path, for a task spawned `SPAWN_FLAG_WATCHED` (the supervisor's
/// managed set) or the supervisor itself. Transient utilities the shell re-invokes are not watched and
/// never bumped, so they never show a restart. The respawn reads the new count via
/// `next_restart_count`; the first death of a name records count 1.
fn bump_name_restart(name: &str) {
    if name.is_empty() {
        return;
    }
    let mut tbl = NAME_RESTART.lock_irq();
    for i in 0..tbl.len {
        if &tbl.entries[i].name[..tbl.entries[i].len as usize] == name.as_bytes() {
            tbl.entries[i].count = tbl.entries[i].count.saturating_add(1);
            return;
        }
    }
    if tbl.len < NAME_RESTART_MAX {
        let len = tbl.len;
        let b = name.as_bytes();
        let n = b.len().min(TASK_NAME_MAX);
        let mut nb = [0u8; TASK_NAME_MAX];
        nb[..n].copy_from_slice(&b[..n]);
        tbl.entries[len] = NameRestart { name: nb, len: n as u8, count: 1 };
        tbl.len = len + 1;
    } else {
        crate::kprintln!(
            "scheduler: NAME_RESTART table full ({} names) - '{}' restart count not tracked",
            NAME_RESTART_MAX, name
        );
    }
}
/// A task's SECOND endpoint - its reply mailbox - so death can reclaim it.
///
/// It leaked, and the leak PANICKED THE KERNEL. The reply endpoint is allocated at spawn, but only
/// the primary was ever recorded, so `kill_task` reclaimed one of the two and the other stayed
/// registered forever. Under a chaos storm - twelve supervisor respawns, each respawning the
/// services beneath it - the 96-entry routing table filled and `register` panicked. Nothing above
/// the kernel may take the kernel down, so a userspace kill storm must not be able to exhaust this
/// table at all; that is what this array restores.
static TASK_REPLY_ENDPOINT: [AtomicU64; MAX_TASKS] =
    [const { AtomicU64::new(0) }; MAX_TASKS];

/// Read and CLEAR a task's recorded reply endpoint, for a spawn that failed half-way and must give
/// it back. Read-and-clear so the same endpoint cannot be reclaimed twice.
pub fn take_task_reply_endpoint(slot: usize) -> Option<crate::ipc::EndpointId> {
    if slot >= MAX_TASKS { return None; }
    ep_from_u64(TASK_REPLY_ENDPOINT[slot].swap(0, Ordering::Relaxed))
}

/// Record a task's reply endpoint so `kill_task` can reclaim it. `None` clears it.
pub fn set_task_reply_endpoint(slot: usize, endpoint: Option<crate::ipc::EndpointId>) {
    if slot < MAX_TASKS {
        TASK_REPLY_ENDPOINT[slot].store(ep_to_u64(endpoint), Ordering::Relaxed);
    }
}
/// The recv endpoint owned by each task (None if the task has no endpoint). `AtomicU64` (0 = None;
/// endpoint ids start at 100, so 0 is never a real recv endpoint) so the accessors stay unsafe-free.
static TASK_ENDPOINT: [AtomicU64; MAX_TASKS] =
    [const { AtomicU64::new(0) }; MAX_TASKS];

/// The generation `TASK_ENDPOINT[slot]` was registered at, read once at `commit_task` (the endpoint
/// is registered before it). The send path stamps it into every message so a Call can tell a reply
/// from this incarnation from one sent by an earlier owner of the same id (backlog/90 D5).
static TASK_ENDPOINT_GEN: [core::sync::atomic::AtomicU32; MAX_TASKS] =
    [const { core::sync::atomic::AtomicU32::new(0) }; MAX_TASKS];

/// Encode/decode `Option<EndpointId>` as the `u64` held in a `TASK_ENDPOINT` slot.
#[inline] fn ep_to_u64(e: Option<EndpointId>) -> u64 { match e { Some(EndpointId(id)) => id, None => 0 } }
#[inline] fn ep_from_u64(v: u64) -> Option<EndpointId> { if v == 0 { None } else { Some(EndpointId(v)) } }

/// Each slot's `recv_timeout` wake deadline, expressed in **BSP timer ticks** (`MONOTONIC_TICKS`),
/// not TSC cycles - `0` = disarmed. Ticks, not cycles, because the deadline is set on the task's
/// core but evaluated by core 0's scan, and AMD cores need not share a TSC (a TSC deadline set on
/// core 1 can never be reached by core 0's TSC - this is exactly what wedged the first blocking
/// build: the driver never woke). `MONOTONIC_TICKS` is a single counter advanced only by the BSP,
/// so any core compares the same clock. Granularity is one quantum (~10 ms) - plenty for an I/O
/// wake. The owning task clears its entry on every `recv_timeout` return path.
static TASK_WAKE_DEADLINE: [AtomicU64; MAX_TASKS] =
    [const { AtomicU64::new(0) }; MAX_TASKS];

/// Monotonic timer-tick counter advanced once per quantum **by the BSP only** (core 0), which
/// ticks reliably even when other cores idle. The core-independent clock the timed-wake (§12)
/// measures deadlines against - see `TASK_WAKE_DEADLINE`. Distinct from `CORE_TOTAL_TICKS` (which
/// is per-core and counts yields too).
static MONOTONIC_TICKS: AtomicU64 = AtomicU64::new(0);

/// Current BSP tick count (the timed-wake clock).
pub fn monotonic_ticks() -> u64 {
    MONOTONIC_TICKS.load(Ordering::Relaxed)
}

/// Convert a `recv_timeout` duration in TSC cycles to a count of BSP ticks (≥1), for arming a
/// timed wake on the core-independent clock. Falls back to 1 tick if the quantum isn't calibrated.
pub fn cycles_to_ticks(cycles: u64) -> u64 {
    let q = crate::arch::imp::boot::tsc_ticks_per_quantum();
    if q == 0 { 1 } else { (cycles / q).max(1) }
}

/// Convert a cycle count to MICROSECONDS, for the sub-tick sleep path.
///
/// `cycles_to_ticks` above floors everything shorter than a quantum to one whole tick, which is the
/// right answer for a tick-based wake and the wrong answer for a caller that asked for 125 us. This
/// keeps the resolution the caller actually requested; the arch decides whether it has hardware that
/// can honour it.
pub fn cycles_to_us(cycles: u64) -> u64 {
    let q = crate::arch::imp::boot::tsc_ticks_per_quantum(); // cycles per 10 ms
    if q == 0 { return 0; }                                  // uncalibrated: no honest conversion
    cycles.saturating_mul(10_000) / q
}

/// Called by x86's wake IPI stub before `timer_tick_from_irq`. A wake is not a tick (backlog/90 D12), so it
/// marks the entry as one; it also counts the wake when `wake-trace` is built.
pub extern "C" fn wake_ipi_taken() {
    next_entry_is_not_a_tick();
    #[cfg(feature = "wake-trace")]
    wake_trace::note_taken(current_core_id());
}

/// Per core: is the entry about to run `timer_tick_from_irq` something OTHER than this core's periodic
/// timer? Set by the arch just before such an entry and taken (cleared) at the top of the handler.
///
/// backlog/90 D12: the tick clock (`MONOTONIC_TICKS`) advanced on EVERY core-0 entry to the handler,
/// whatever caused it, so a wake IPI on x86 or a sub-tick wake on arm32 counted as 10 ms that had not
/// passed - at a thousand cross-core wakes a second a `shutdown 10m` fell due in under a minute, and every
/// sleep, `recv_timeout` and CallDeadline ran short with it. Such an entry still reschedules (that is why it
/// enters here); it does not advance the clock, scan the deadlines, or re-arm a one-shot timer, which on
/// x86's TSC-deadline mode would push the core's next real tick back.
static ENTRY_NOT_A_TICK: PerCore<AtomicBool> = PerCore::new();

/// Mark this core's next `timer_tick_from_irq` entry as not a timer tick (see `ENTRY_NOT_A_TICK`).
/// For an arch's non-timer entries; a no-op before the per-core state exists.
pub extern "C" fn next_entry_is_not_a_tick() {
    if ENTRY_NOT_A_TICK.initialised() {
        ENTRY_NOT_A_TICK.get(current_core_id()).store(true, Ordering::Relaxed);
    }
}

/// WAKE TRACE - feature `wake-trace`, OFF by default, a diagnostic for `backlog/93`.
///
/// perf-brutal's BP2 (a cross-core round trip) came out at 1.03 timer ticks on the Wyse and 68 us on
/// the T630, so the question is where a cross-core wake waits. Three counts answer it, each split so
/// that the halves can disagree:
/// - wake IPIs SENT to each core by `wake_by_slot`, and TAKEN by that core's handler (x86 only: only its
///   wake stub calls `wake_ipi_taken`, so elsewhere `taken` and the delivery times read 0);
/// - the time from the oldest untaken send to the handler (delivery), and from the wake of a BLOCKED
///   task to a core claiming it to run (the whole wait, scheduling included);
/// - how far `MONOTONIC_TICKS` moved against the cycle counter, because on x86 the wake handler runs
///   `timer_tick_from_irq`, so a wake taken on core 0 may advance the tick clock as a tick does.
///
/// Fixed `[_; 8]` per-core arrays, a cores-beyond-8 blind spot this diagnostic accepts and states.
/// Printed by core 0 every 500 of its ticks, only when something was sent since the last report.
#[cfg(feature = "wake-trace")]
pub mod wake_trace {
    use core::sync::atomic::{AtomicU32, Ordering};
    use portable_atomic::AtomicU64;
    use super::MAX_TASKS;

    const CORES: usize = 8;
    /// Bucket upper bounds, microseconds; the last bucket is everything at or above 15 ms.
    const BOUNDS_US: [u64; 5] = [50, 200, 1_000, 5_000, 15_000];

    static SENT: [AtomicU32; CORES] = [const { AtomicU32::new(0) }; CORES];
    static TAKEN: [AtomicU32; CORES] = [const { AtomicU32::new(0) }; CORES];
    /// Cycle count of the oldest send the core has not yet taken; 0 = none pending.
    static SENT_AT: [AtomicU64; CORES] = [const { AtomicU64::new(0) }; CORES];
    /// Cycle count at which a BLOCKED task was woken cross-core; 0 = not waiting to run.
    static WOKEN_AT: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];

    struct Histogram { buckets: [AtomicU32; 6], max_us: AtomicU64 }
    impl Histogram {
        const fn new() -> Self {
            Histogram { buckets: [const { AtomicU32::new(0) }; 6], max_us: AtomicU64::new(0) }
        }
        fn note(&self, cycles: u64) {
            let us = super::cycles_to_us(cycles);
            let i = BOUNDS_US.iter().position(|&b| us < b).unwrap_or(BOUNDS_US.len());
            self.buckets[i].fetch_add(1, Ordering::Relaxed);
            self.max_us.fetch_max(us, Ordering::Relaxed);
        }
    }
    static DELIVER: Histogram = Histogram::new();
    static RUN: Histogram = Histogram::new();

    static LAST_SENT_TOTAL: AtomicU32 = AtomicU32::new(0);
    static LAST_REPORT_CYCLES: AtomicU64 = AtomicU64::new(0);
    static LAST_REPORT_TICKS: AtomicU64 = AtomicU64::new(0);

    /// `wake_by_slot` is about to send a wake IPI to `core` for `slot`; `was_blocked` says the task was
    /// blocked, so its wait to run is worth timing (a task already running is not waiting).
    pub fn note_send(core: usize, slot: usize, was_blocked: bool) {
        let now = crate::arch::imp::read_cycle_counter();
        if core < CORES {
            SENT[core].fetch_add(1, Ordering::Relaxed);
            let _ = SENT_AT[core].compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        }
        if was_blocked && slot < MAX_TASKS {
            WOKEN_AT[slot].store(now, Ordering::Relaxed);
        }
    }

    /// The wake IPI's handler is running on `core`.
    pub fn note_taken(core: usize) {
        if core >= CORES { return; }
        TAKEN[core].fetch_add(1, Ordering::Relaxed);
        let at = SENT_AT[core].swap(0, Ordering::Relaxed);
        if at != 0 {
            DELIVER.note(crate::arch::imp::read_cycle_counter().saturating_sub(at));
        }
    }

    /// A core is claiming `slot` to run it.
    pub fn note_run(slot: usize) {
        if slot >= MAX_TASKS { return; }
        let at = WOKEN_AT[slot].swap(0, Ordering::Relaxed);
        if at != 0 {
            RUN.note(crate::arch::imp::read_cycle_counter().saturating_sub(at));
        }
    }

    fn line(name: &str, h: &Histogram) {
        let b: [u32; 6] = core::array::from_fn(|i| h.buckets[i].load(Ordering::Relaxed));
        crate::kprintln!(
            "wake-trace: {} us <50 {} | <200 {} | <1000 {} | <5000 {} | <15000 {} | more {} | max {}",
            name, b[0], b[1], b[2], b[3], b[4], b[5], h.max_us.load(Ordering::Relaxed));
    }

    /// Core 0's tick. Reports every 500 of them, and only after a send since the last report.
    pub fn maybe_report(ticks: u64) {
        if ticks % 500 != 0 { return; }
        let ncores = crate::smp::percpu::num_cores().min(CORES); // ids, not a count of ready cores (D17)
        let total: u32 = (0..ncores).map(|c| SENT[c].load(Ordering::Relaxed)).sum();
        if total == LAST_SENT_TOTAL.swap(total, Ordering::Relaxed) { return; }
        let now = crate::arch::imp::read_cycle_counter();
        let then = LAST_REPORT_CYCLES.swap(now, Ordering::Relaxed);
        let ticks_then = LAST_REPORT_TICKS.swap(ticks, Ordering::Relaxed);
        if then != 0 {
            crate::kprintln!(
                "wake-trace: the tick clock moved {} ticks in {} ms (one tick is 10 ms)",
                ticks.saturating_sub(ticks_then), super::cycles_to_us(now.saturating_sub(then)) / 1000);
        }
        for c in 0..ncores {
            crate::kprintln!("wake-trace: core {} wake IPIs sent {} taken {}",
                c, SENT[c].load(Ordering::Relaxed), TAKEN[c].load(Ordering::Relaxed));
        }
        line("send to handler", &DELIVER);
        line("wake to run", &RUN);
    }
}

/// Arm a timed wake for `slot` at absolute BSP-tick `deadline` (0 disarms).
pub fn set_wake_deadline(slot: usize, deadline: u64) {
    if slot < MAX_TASKS {
        TASK_WAKE_DEADLINE[slot].store(deadline, Ordering::Relaxed);
    }
}

/// Disarm any timed wake for `slot`.
pub fn clear_wake_deadline(slot: usize) {
    if slot < MAX_TASKS {
        TASK_WAKE_DEADLINE[slot].store(0, Ordering::Relaxed);
    }
}

// ---- The pending power action (`PowerOff` with a delay, CLAUDE.md 12.3, `docs/shutdown.md`) ----
//
// ONE deadline for the whole machine, in BSP ticks (the clock every timed wake uses, never the wall clock:
// `time` sets that from the network, and a spoofed clock must not move a shutdown), and what falls due at it:
// turn the machine off, or reboot it. 0 = none pending. It is the kernel's own scheduled action, not a
// service's state: the kernel holds it so that it survives the death of every service that asked for it or
// counts it down - and it is gone at reboot, as all kernel memory is. It is ONE SLOT: a request while one is
// pending, of either kind, is refused and the pending one kept, so the kernel never chooses between two holders'
// times (it kept the earlier until 2026-12-14, a choice made for them: 26.10, backlog/fixed/130). Any holder of the
// right for its kind may cancel it, and set again. Every change is logged by the syscall with who.

/// The pending action, as `(the BSP tick it falls due at) << 1 | (1 for a reboot, 0 for a power-off)`; 0 =
/// none. One word, so a set, a cancel and the tick that fires it each see the time and the kind together.
static POWER_PENDING: AtomicU64 = AtomicU64::new(0);
/// The furthest ahead a power action may be set: one a day away is a calendar's job (`docs/shutdown.md` 3).
pub const POWER_OFF_MAX_SECS: u64 = 24 * 3600;
/// A tick is a scheduler quantum, 10 ms (9.1).
const POWER_OFF_TICKS_PER_SEC: u64 = 100;

/// What `power_arm` and `power_disarm` found.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PowerChange {
    /// Done: this request is now the pending one, or the pending one is cancelled.
    Done,
    /// Nothing changed: one of the same kind is already pending (arm), or none is pending (disarm).
    Unchanged,
    /// Refused: the action pending is the other kind.
    OtherKind,
}

/// Set the power action `secs` from now - a reboot when `reboot` - unless one is already pending, of either kind.
pub fn power_arm(secs: u64, reboot: bool) -> PowerChange {
    let at = MONOTONIC_TICKS.load(Ordering::Relaxed)
        .saturating_add(secs.saturating_mul(POWER_OFF_TICKS_PER_SEC)).max(1);
    let word = (at << 1) | reboot as u64;
    let mut cur = POWER_PENDING.load(Ordering::Acquire);
    loop {
        if cur != 0 {
            return if (cur & 1 == 1) != reboot { PowerChange::OtherKind } else { PowerChange::Unchanged };
        }
        match POWER_PENDING.compare_exchange(cur, word, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return PowerChange::Done,
            Err(seen) => cur = seen,
        }
    }
}

/// Cancel the pending action of this kind.
pub fn power_disarm(reboot: bool) -> PowerChange {
    let mut cur = POWER_PENDING.load(Ordering::Acquire);
    loop {
        if cur == 0 {
            return PowerChange::Unchanged;
        }
        if (cur & 1 == 1) != reboot {
            return PowerChange::OtherKind;
        }
        match POWER_PENDING.compare_exchange(cur, 0, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return PowerChange::Done,
            Err(seen) => cur = seen,
        }
    }
}

/// Whole seconds until the pending action, rounded up, and whether it is a reboot; `None` when none is pending.
pub fn power_pending() -> Option<(u64, bool)> {
    let word = POWER_PENDING.load(Ordering::Acquire);
    if word == 0 {
        return None;
    }
    let left = (word >> 1).saturating_sub(MONOTONIC_TICKS.load(Ordering::Relaxed));
    Some(((left + POWER_OFF_TICKS_PER_SEC - 1) / POWER_OFF_TICKS_PER_SEC, word & 1 == 1))
}

/// Reset the machine: the end of a pending reboot falling due, called by the BSP tick. The serial line goes
/// straight to the wire first, for the reason `power_off_now` gives - a queued line is never drained after a
/// reset. The reset itself is `Reboot`'s (`hardware_reset`), which says so if the SoC fails to reset.
pub fn reboot_now(why: core::fmt::Arguments) -> ! {
    crate::arch::imp::serial_enter_panic_mode();
    crate::kprintln!("reboot: {}", why);
    crate::kprintln!("reboot: hardware reset");
    crate::arch::imp::tx_ring_flush_blocking();
    crate::arch::imp::hardware_reset()
}

/// Turn the machine off now, or halt every core where the hardware cannot: the end of `PowerOff`, called by
/// the syscall and by the BSP tick when a pending one falls due.
///
/// THE ORDER IS THE PANIC PATH'S, because the outcome is the same - nothing will run again - and a line that
/// is queued and never drained is a line never said. The screen is taken back from `console` (which is about
/// to stop) and serial output goes straight to the wire BEFORE the arch is asked, so whatever it says reaches
/// someone. The arch returns only when the hardware did not turn off, with the reason; then every core halts.
/// A halt asked for is not a crash, and the last line says so.
pub fn power_off_now(why: core::fmt::Arguments) -> ! {
    crate::bootcon::reclaim_for_panic();
    crate::arch::imp::serial_enter_panic_mode();
    crate::kprintln!("power-off: {}", why);
    crate::arch::imp::tx_ring_flush_blocking();
    let reason = crate::arch::imp::power_off();
    crate::kprintln!("power-off: {}", reason);
    crate::kprintln!("power-off: every core is halting - it is safe to switch the machine off");
    crate::arch::imp::tx_ring_flush_blocking();
    crate::arch::imp::halt_all_cores()
}

/// Advance the BSP tick clock, fire the machine's pending power action if it has fallen due (`power_off_now` or
/// `reboot_now`, neither of which returns), and wake every task whose `recv_timeout` deadline has passed.
/// Called from the **BSP** (core 0) timer ISR - the BSP ticks reliably even when other cores
/// idle, so it is the dependable driver of all timed wakes. Cheap: a scan of `MAX_TASKS` relaxed
/// loads, almost all zero. Only wakes a task still `BlockedOnRecv` (one that already returned
/// cleared its deadline; the state guard also avoids reviving one that moved on). The wake
/// result is 0 - the woken `recv_timeout` re-checks its own deadline and returns the timeout.
///
/// **BSP-driven, tick-clocked, by design (§9, §12).** Earlier attempts each failed on real SMP
/// hardware (both invisible under QEMU TCG, which serialises cores and keeps TSCs in lockstep):
/// a core-0 scan comparing a TSC deadline set on core 1 never fired (unsynchronised TSCs - the
/// driver never woke at all); a per-core scan on the task's own core fired only when that core's
/// timer did, but an idle AP's timer is unreliable on this hardware (the driver woke, but
/// rarely → seconds of input lag). The cure is to (1) measure deadlines in BSP **ticks** via a
/// single `MONOTONIC_TICKS` counter, so any core compares one clock, and (2) drive the scan from
/// the BSP, which always ticks. The wake just CASes the task `Ready`; an idle AP's busy
/// `sti`-spin idle loop re-checks `pick_next` every iteration and picks it up immediately, so no
/// cross-core IPI is needed for correctness (the IPI in `wake_by_slot` only shortens the latency).
pub fn scan_timed_wakes() {
    let now = MONOTONIC_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    // The pending power action, if it has fallen due. Claimed by compare-exchange, so a cancel that races the
    // tick either wins (nothing happens) or loses (the machine goes off or resets), never both.
    let word = POWER_PENDING.load(Ordering::Acquire);
    if word != 0 && now >= word >> 1
        && POWER_PENDING.compare_exchange(word, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok()
    {
        if word & 1 == 1 {
            reboot_now(format_args!("the pending reboot fell due"));
        }
        power_off_now(format_args!("the pending power-off fell due"));
    }
    for slot in 0..MAX_TASKS {
        let deadline = TASK_WAKE_DEADLINE[slot].load(Ordering::Relaxed);
        // BlockedOnSend too: `CallDeadline` arms its deadline before the request is sent, so a call
        // blocked SENDING to a full queue is woken at its deadline as one blocked awaiting the reply is
        // (backlog/90 D4). Only a deadline-armed wait sets one, and each clears it on return.
        let st = TASK_STATE[slot].load(Ordering::Relaxed);
        if deadline != 0
            && now >= deadline
            && (st == TaskState::BlockedOnRecv as u8 || st == TaskState::BlockedOnSend as u8)
        {
            TASK_WAKE_DEADLINE[slot].store(0, Ordering::Relaxed);
            wake_by_slot(slot, 0);
        }
    }
}

/// Saved user-space RSP for each ring-3 task.  Updated whenever the task is
/// switched away from mid-SYSCALL so the SYSRETQ exit path sees the correct
/// per-task RSP instead of another task's value written to PER_CORE_SYSCALL.
static mut TASK_USER_RSP: [u64; MAX_TASKS] = [0u64; MAX_TASKS];

/// Pending received cap slots for each task, filled when handle_recv
/// processes a message that contained embedded capabilities (§7.6, §8.5).
const MAX_PENDING_RECV_CAPS: usize = 4;
static mut TASK_PENDING_RECV_CAPS: [[u32; MAX_PENDING_RECV_CAPS]; MAX_TASKS] =
    [[0u32; MAX_PENDING_RECV_CAPS]; MAX_TASKS];
static mut TASK_PENDING_RECV_CAP_COUNT: [usize; MAX_TASKS] = [0; MAX_TASKS];
// Delegated-resource badge of the most recently recv'd message (§7.10, file-as-capability).
// Set by handle_recv when it delivers a kernel-badged (file-cap-invoke) message; read+cleared
// by the LastRecvBadge syscall. Packed `(badge_right << 32) | badge_id`; 0 = no badge.
static TASK_LAST_BADGE: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];

/// The PCI BDF this task's driver was given at spawn, or `0xFFFF` for a task that drives no device.
///
/// **The kill path used to look this up by NAME.** It carried a `match task_name { "xhci" => …,
/// "ehci" => …, "nic-driver" => …, _ => AHCI_BDF }` so it could quiesce the right controller when a
/// driver died - which is the kernel holding a table of which service drives which device, the exact
/// knowledge step D exists to remove. It also could not be right for a fifth driver: anything not in
/// that list fell through to the AHCI arm and quiesced the disk controller on the death of a service
/// that had nothing to do with it.
///
/// The spawn already resolved a BDF for this task. Remembering it costs one word per slot and makes
/// the kill path work for any driver, named or not, without the kernel knowing what any of them is.
static TASK_HW_BDF: [core::sync::atomic::AtomicU32; MAX_TASKS] =
    [const { core::sync::atomic::AtomicU32::new(0xFFFF) }; MAX_TASKS];

/// Record the device a spawning task was given. `0xFFFF` means none.
pub fn set_task_hw_bdf(slot: usize, bdf: u32) {
    if slot < MAX_TASKS { TASK_HW_BDF[slot].store(bdf, Ordering::Relaxed); }
}

/// The device this task was given at spawn, or `0xFFFF`.
pub fn task_hw_bdf(slot: usize) -> u32 {
    if slot < MAX_TASKS { TASK_HW_BDF[slot].load(Ordering::Relaxed) } else { 0xFFFF }
}

/// Another live task, not `excluding`, that was given device `bdf` - the one case being a live handover
/// (`SPAWN_FLAG_HANDOVER`), whose successor is granted the same device while its predecessor still runs.
/// Asked before a device is quiesced, so ending one of the two never stops the device under the other.
pub fn other_live_holder_of_bdf(bdf: u32, excluding: usize) -> Option<usize> {
    (0..MAX_TASKS).find(|&i| i != excluding
        && TASK_VALID[i].load(Ordering::Acquire)
        && TASK_HW_BDF[i].load(Ordering::Relaxed) == bdf
        && TaskState::from(TASK_STATE[i].load(Ordering::Acquire)) != TaskState::Dead)
}

/// Another live task, not `excluding`, granted device `kind` - as `other_live_holder_of_bdf`, for the
/// fixed devices a kind names (the display, above all).
pub fn other_live_holder_of_kind(kind: u32, excluding: usize) -> Option<usize> {
    (0..MAX_TASKS).find(|&i| i != excluding
        && TASK_VALID[i].load(Ordering::Acquire)
        && TASK_HW_KIND[i].load(Ordering::Acquire) == kind
        && TaskState::from(TASK_STATE[i].load(Ordering::Acquire)) != TaskState::Dead)
}

/// Quiesce the device a task was given, as its death or its failed spawn gives it up: stop its bus
/// mastering and release its IOMMU confinement. Not while another live task holds it (a live handover):
/// that one is driving it now, and clearing its bus master would stop its DMA mid-flight. Said, since
/// it is the one time a device outlives the task it was given to.
pub fn quiesce_device_of(slot: usize, bdf: u32) {
    if bdf == 0xFFFF {
        // A device soldered to the SoC has no bus-master bit and no IOMMU here to revert, so nothing generic
        // stops its DMA: that takes the device's own registers, which are its driver's, not the kernel's
        // (4.4). What bounds it is the permanent reserve - the arena is never freed, so a DMA still running
        // can reach only memory its next driver is given and resets - and that next driver's reset. Said,
        // never silent (MISCIS-Lean discovery report, section 12, item 4; recorded, 26.7).
        if slot < MAX_TASKS {
            let k = TASK_HW_KIND[slot].load(Ordering::Acquire);
            crate::arch::imp::device_port::release(k);
            if k == crate::task::kind::DWC2 || k == crate::task::kind::NIC || k == crate::task::kind::AUDIO_PWM {
                crate::kprintln!(
                    "kill: device kind {} is on the SoC, with no bus master to clear - its DMA is left running, inside its reserved arena, until its next driver resets it",
                    k);
            }
        }
        return;
    }
    if let Some(other) = other_live_holder_of_bdf(bdf, slot) {
        crate::kprintln!(
            "kill: device {:#x} left running - slot {} still drives it (a live handover)", bdf, other);
        return;
    }
    crate::arch::imp::pci::clear_bus_master(bdf);
    let _ = crate::arch::imp::iommu::release_device(bdf);
}

/// Whether this task's death is reported to the supervisor and counted as a restart - the SPAWNER's
/// request (`SPAWN_FLAG_WATCHED`), recorded at every spawn. This replaced two lists of service names: the
/// kernel no longer knows which services matter, only which tasks it was asked to watch.
static TASK_WATCHED: [core::sync::atomic::AtomicBool; MAX_TASKS] =
    [const { core::sync::atomic::AtomicBool::new(false) }; MAX_TASKS];

/// The device kind this task was granted (`task::kind`, 0 for none or a PCI device), recorded at every
/// spawn. Lets the kernel find "the task granted the display" without a name for it.
static TASK_HW_KIND: [core::sync::atomic::AtomicU32; MAX_TASKS] =
    [const { core::sync::atomic::AtomicU32::new(0) }; MAX_TASKS];

pub fn set_task_watched(slot: usize, watched: bool) {
    if slot < MAX_TASKS { TASK_WATCHED[slot].store(watched, Ordering::Release); }
}
pub fn task_watched(slot: usize) -> bool {
    slot < MAX_TASKS && TASK_WATCHED[slot].load(Ordering::Acquire)
}
pub fn set_task_hw_kind(slot: usize, kind: u32) {
    if slot < MAX_TASKS { TASK_HW_KIND[slot].store(kind, Ordering::Release); }
}
pub fn task_hw_kind(slot: usize) -> u32 {
    if slot < MAX_TASKS { TASK_HW_KIND[slot].load(Ordering::Acquire) } else { 0 }
}

/// The bus device (BDF) each task was GRANTED, DMA or not; `0xFFFF` for none. Written on every spawn, so a reused
/// slot never inherits it. InspectKernel 14 and 15 answer for it (backlog/fixed/129). Not `TASK_HW_BDF`, which holds only
/// a device whose bus mastering was turned on, for the kill path to quiesce: a registers-only device has none.
static TASK_DEVICE: [core::sync::atomic::AtomicU32; MAX_TASKS] =
    [const { core::sync::atomic::AtomicU32::new(0xFFFF) }; MAX_TASKS];
pub fn set_task_device(slot: usize, bdf: u32) {
    if slot < MAX_TASKS { TASK_DEVICE[slot].store(bdf, Ordering::Release); }
}
pub fn task_device(slot: usize) -> u32 {
    if slot < MAX_TASKS { TASK_DEVICE[slot].load(Ordering::Acquire) } else { 0xFFFF }
}

/// The receive endpoint of the live task granted device `kind`, if there is one. A device kind has at
/// most one holder - a window is granted once - so the first live match is the only one.
pub fn live_endpoint_of_kind(kind: u32) -> Option<EndpointId> {
    for i in 0..MAX_TASKS {
        if TASK_VALID[i].load(Ordering::Acquire)
            && TASK_HW_KIND[i].load(Ordering::Acquire) == kind
            && TaskState::from(TASK_STATE[i].load(Ordering::Acquire)) != TaskState::Dead
        {
            return ep_from_u64(TASK_ENDPOINT[i].load(Ordering::Relaxed));
        }
    }
    None
}

/// The device this task was given, READ AND RESET to `0xFFFF` in one step.
///
/// The record is written only by a DMA driver's spawn, so a slot later reused by any other task would
/// otherwise INHERIT the device of whoever held it before. While the kill path quiesced by service name
/// that was invisible; keyed on the record, a probe dying in a slot `xhci` once held would stop the LIVE
/// `xhci` controller. So the kill path takes the record, and a failed spawn takes it too.
pub fn take_task_hw_bdf(slot: usize) -> u32 {
    if slot < MAX_TASKS { TASK_HW_BDF[slot].swap(0xFFFF, Ordering::Relaxed) } else { 0xFFFF }
}

/// `now_epoch_monotonic()` seconds captured at each task's spawn. Per-service uptime = `now_epoch_monotonic()
/// - this` (surfaced by `task_stat`), both on the one deglitched monotonic timeline. It was a packed RTC
/// datetime, which needed an `epoch_secs()` conversion and - fatally - read 0 on a board with no RTC (the
/// Pi 2), zeroing every task's uptime there. now_epoch_monotonic is cntpct/timer_hz on ARM (real seconds
/// since boot) and the deglitched RTC epoch on x86, so the delta is portable real seconds without a raw
/// tick-counter (whose rate is platform-dependent and not always known to the kernel). The "now" read is
/// DEGLITCHED so a transient CMOS misread can no longer inflate uptime to thousands of days (the "4987d"
/// bug). A restart is a fresh spawn, so uptime resets - "since the last (re)start".
static TASK_SPAWN_DT: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];

// ---------------------------------------------------------------------------
// Per-task memory budget (§10.3, §22 Tests 7A/7B).
// ---------------------------------------------------------------------------

/// Base virtual address for task-requested dynamic allocations (AllocMem syscall).
/// Placed well above the ELF load region (~2 MiB), user stack (≤ 0x8000_0000),
/// and ServiceContextData page (0x3ff000) to avoid collisions.
/// Where a task's `alloc_mem` region begins. Must sit ABOVE the loaded image and BELOW the user
/// stack, in a range the kernel maps nothing into (the arch identity map is copied into every service
/// address space, and `map_in_active_tables` refuses to overwrite a live section).
///
/// **This is word-size dependent, and getting that wrong cost real corruption.** The value was a flat
/// `0x1_0000_0000` - 4 GiB, comfortably above everything on a 64-bit target. On a 32-bit address space
/// that address DOES NOT EXIST: the mapping path takes `virt as u32`, so 2^32 truncated to **0** and
/// every allocation mapped from VA 0 upward. A task with a 32 MiB limit therefore walked straight
/// through its own image at 0x0040_0000 and mapped a NO_EXEC data page over its own TEXT - after which
/// the next instruction fetch took a permission fault at its own entry. Observed nine times in one
/// carnage run, byte-identical, as `mem-pressure` faulting at pc 0x0040002c; also behind `supervisor`
/// faulting into its rodata at 0x0040_3000 and `fs` faulting at 0x0000_1000.
///
/// Same class as the arm32 `resource_invoke` truncation: a 64-bit constant that a 32-bit port silently
/// narrows. On 32-bit the region sits at 1.25 GiB - clear of the 1 GiB RAM identity map and the
/// peripheral window below it, and clear of `USER_STACK_TOP` (0x8000_0000) above.
///
/// THE LAST TWO ARCH CONDITIONALS IN THE NEUTRAL KERNEL, AND THEY STAY. `shared_surface_check.py`
/// counts these, which is right - they are measured, not exempt - but they are not the leak the rest
/// of the sweep removed. A 32-bit address space cannot hold a 4 GiB virtual address, so this is not
/// an ISA question standing in for something else: the address width IS the question, asked of the
/// property that answers it. There is no seam member that would improve it, because the choice is
/// about the neutral kernel's own address-space layout rather than about any hardware.
///
/// **And on 64-bit, 4 GiB was not above everything either** (2026-10-18). RISC-V maps physical RAM at its
/// own addresses (`hhdm=0x0`) into every address space, and the VisionFive 2 Lite's 8 GiB of RAM runs from 1
/// GiB to 9 GiB - over 4 GiB. Every `AllocMem` there failed on its first page (`AlreadyMapped`, now said by
/// `handle_alloc_mem`): the supervisor could not hold a package's image, and `chaos mem-pressure` never
/// allocated. QEMU's `virt` with 256 MiB at 2 GiB never reached 4 GiB, so nothing saw it; with `-m 4G` it
/// fails the same way. An 8 GiB Pi 4 would too. 64 GiB is above the RAM of every board this runs on, inside
/// every 64-bit port's user range (AArch64's 39-bit, 512 GiB; RISC-V Sv39's lower 256 GiB; x86's 128 TiB),
/// and clear of the fixed `XHCI_MMIO_VA` (4 GiB) and `XHCI_DMA_VA` (8 GiB) windows.
#[cfg(target_pointer_width = "64")]
pub const TASK_HEAP_VA_START: u64 = 0x10_0000_0000; // 64 GiB
#[cfg(target_pointer_width = "32")]
pub const TASK_HEAP_VA_START: u64 = 0x5000_0000;   // 1.25 GiB

/// What arming a SUB-TICK one-shot wake concluded.
///
/// Neutral, though only one arch can do anything but `Full` today. It was `arch/arm/irq.rs`'s enum,
/// and `syscall/dispatch.rs` matched on it under `#[cfg(target_arch = "arm")]` - so the sleep path
/// had an ARM-shaped hole in a neutral file, and every other port silently took the tick backstop
/// with nothing saying it could do better. The concept is not ARM's: "the arch may be able to wake a
/// task sooner than the next tick; if it cannot, fall through" is a scheduler question, and an arch
/// with a comparator (x86's TSC-deadline, RISC-V's `stimecmp`) answers it the day someone wires one.
pub enum Armed {
    /// Registered; the caller should block and will be woken by the compare interrupt.
    Pending,
    /// The requested time ELAPSED while we were arming it. The caller must NOT block.
    ///
    /// This is the whole short-sleep bug that produced the type. The compare fires on EQUALITY, and
    /// on the Pi 2 every System Timer access is an uncached Device read, so programming a 125 us
    /// deadline can itself take longer than 125 us. The counter is then already past the value
    /// written, the match never happens, and the task waits out the 10 ms tick backstop instead.
    /// Measured on hardware exactly as that predicts - 2000 us sleeps land within 28 us, 125 us
    /// sleeps average 8160 us.
    ///
    /// Returning immediately is not an approximation, it is the correct answer: the caller asked to
    /// wait 125 us and 125 us has passed.
    Elapsed,
    /// No capacity, or this arch has no sub-tick timer at all; the caller falls back to the tick.
    Full,
}

/// Bytes dynamically allocated so far by each task (via AllocMem).
static mut TASK_ALLOC_BYTES:   [u64; MAX_TASKS] = [0u64; MAX_TASKS];
/// Maximum bytes each task may allocate (set from contract at spawn).
static mut TASK_LIMIT_BYTES:   [u64; MAX_TASKS] = [0u64; MAX_TASKS];
/// Next virtual address available for dynamic allocation in each task's space.
static mut TASK_NEXT_ALLOC_VA: [u64; MAX_TASKS] = [0u64; MAX_TASKS];
/// Counter ticks each task has run for (`charge_time`).
static TASK_RUN_TICKS: [AtomicU64; MAX_TASKS] =
    [const { AtomicU64::new(0) }; MAX_TASKS];

// ---------------------------------------------------------------------------
// Per-core scheduler state.
// ---------------------------------------------------------------------------

/// Index of the task currently running on each core (IDLE if none).
static CORE_CURRENT: PerCore<AtomicUsize> = PerCore::new();
/// AtomicU64 padded to one 64-byte cache line to prevent false sharing between
/// per-core ISR hot-path writes on different cores (`lock xadd` on adjacent
/// elements would otherwise bounce the same cache line between cores).
#[repr(align(64))]
struct CachePaddedU64(AtomicU64);

/// Counter ticks each core spent on a task (not idle): `charge_time`.
static CORE_ACTIVE_TICKS: PerCore<CachePaddedU64> = PerCore::new();
/// The counter when each core's time was last charged; 0 before the first.
static CORE_CHARGED_TO: PerCore<CachePaddedU64> = PerCore::new();
/// The scheduler quanta each core has had: a timer tick or a yield. A count, not a time.
static CORE_TOTAL_TICKS: PerCore<CachePaddedU64> = PerCore::new();
/// TSC at each core's last scheduler tick - the cross-core LIVENESS heartbeat. A core stamps this every
/// tick; every OTHER core checks it each tick and, if a core has made no progress for far longer than a
/// quantum (a stuck IF=0 loop, or a lost/never-re-armed TSC-Deadline when the Goldmont+ APIC
/// power-gates), PANICS loudly instead of letting the machine freeze silently (invariant 12 / §26.7).
/// The kernel is the last-resort recovery anchor (§6.3); if IT stalls silently nothing recovers it, so
/// it must at minimum fail LOUD. `0` = that core has not ticked yet (still booting) - not a stall.
/// Has a core already panicked for a liveness wedge? See the guard in the watchdog below.
static WEDGE_PANICKED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The task a core is still LEAVING - published while it has stopped claiming `prev` but has not yet
/// stopped using it.
///
/// **Closing a window the reclaim's own safety comment says is closed and is not.** That comment
/// reads: "the spin-wait above guarantees every other core has loaded a *different* CR3 since last
/// running this task". The guarantee it needs is about CR3. The guarantee it actually has is about
/// `CORE_CURRENT`. Those two diverge, and the gap is this:
///
/// ```text
///   1. CAS TASK_STATE[next]: Ready -> Running      claims `next`
///   2. CORE_CURRENT[cid] = next                    STOPS claiming `prev`
///   3. fence + re-check                            completes the handshake for `next`
///   4. prepare_ring3_switch(cid, next)
///   5. switch_context(TASK_CTX[prev], ...)         STILL on prev's kernel STACK,
///                                                  STILL translating through prev's satp
/// ```
///
/// A kill of `prev` arriving between 2 and 5 sees `CORE_CURRENT[cid] != prev`, concludes no core is
/// running it, and reclaims it: `reclaim_user_frames` frees the page tables the hart is translating
/// through, and `free_kstack` frees the stack it is executing on - which the next spawn reallocates.
/// The handshake at 1-3 is correct and protects `next` perfectly; nothing protected `prev`.
///
/// The symptom is a core that goes silent rather than faulting, because the casualty is the reporting
/// machinery itself: a trap taken from S-mode runs on whatever stack it finds, so once that stack is
/// another task's, the handler corrupts it further instead of reporting anything. It was found on
/// riscv64, where a bad physical access hangs rather than faults, but the race is arch-neutral and
/// every port has it - the others merely fail more loudly, or have not been chaos-tested at the same
/// point in the window.
///
/// So a core now claims BOTH: the task it is going to, and the task it has not finished leaving. The
/// killer waits for either. Cleared on re-entry to the scheduler, which is the first moment the core
/// is provably off the old stack and out of the old address space.
static CORE_LEAVING: PerCore<CachePaddedU64> = PerCore::new();
/// Kernel output each core has written with interrupts off, the kill-path wait's second sign of life.
/// See `note_output_progress`.
static CORE_OUTPUT: PerCore<CachePaddedU64> = PerCore::new();

static CORE_LAST_TICK_TSC: PerCore<CachePaddedU64> = PerCore::new();
/// This core's interrupt count and idle-halt count AT its last progress stamp (`CORE_LAST_TICK_TSC`).
///
/// The liveness panic printed the interrupt count SINCE BOOT, and its comment says that count is what
/// tells the two wedges apart: a core that stopped receiving its timer, and a core that receives it
/// but whose handler skips the stamp. A since-boot total cannot do that - it is nonzero in both, and
/// on the T630 on 2026-10-08 it read 57444 for an idle core 2 that had been dark for 3 s, which says
/// nothing either way. The panic now subtracts these, so it reports what arrived AFTER the last stamp:
/// 0 interrupts means the timer stopped reaching the core; any more means the stamp is being skipped.
/// The halt count says the same of the idle path: a core that halted after its last stamp and took
/// nothing since went to sleep with no wake armed.
static CORE_IRQS_AT_STAMP: PerCore<CachePaddedU64> = PerCore::new();
static CORE_HALTS_AT_STAMP: PerCore<CachePaddedU64> = PerCore::new();
/// A wake that arrived for a task which was RUNNABLE at the time, and so left no other trace.
///
/// The block-then-wake handshake detects a racing wake by CAS: `block_and_reschedule` moves the task
/// Running -> Blocked, and a wake that got there first has already moved it Running -> Ready, so the
/// CAS fails and the task does not block. That works only while the task stays Running, and a
/// PREEMPTION erases it. Concretely, for a synchronous `Call` on one core:
///
///   1. `call_dequeue` finds no reply yet and registers the caller as the endpoint's blocked_receiver.
///      The caller is still RUNNING - it has not reached `block_and_reschedule`.
///   2. A timer interrupt preempts it: Running -> Ready. Its peer runs and replies. The enqueue TAKES
///      the blocked_receiver registration and wakes the caller - which is already Ready, so the wake
///      is a no-op and leaves no record.
///   3. The caller is rescheduled, Ready -> Running, and resumes exactly where it left off: at
///      `block_and_reschedule`. The CAS Running -> Blocked now SUCCEEDS, because the state it would
///      have tripped over was consumed by the ordinary preemption in step 2.
///
/// It blocks with its reply already sitting in the queue and its registration already consumed, so
/// nothing is left to wake it. This flag is the missing record: set on every wake regardless of the
/// target's state, and consumed by `block_and_reschedule`, which then declines to block and lets the
/// caller re-check. Same race exists for a plain `recv`, and the same flag covers it.
static TASK_WAKE_PENDING: [core::sync::atomic::AtomicBool; MAX_TASKS] =
    [const { core::sync::atomic::AtomicBool::new(false) }; MAX_TASKS];

/// How many times this core has HALTED in the idle path.
///
/// Diagnostic, and the one fact that separates the two remaining explanations for a slow `Call`. The
/// idle lost-wakeup fix removed the dominant case, but a few calls still block once and wait almost
/// exactly a second - the same signature. Either the core halted during that wait and a wake was
/// still lost (a second hole, in a path the fix does not cover), or it never halted at all and the
/// second is something else entirely wearing the same clothes. Sampling this across a call answers
/// it outright instead of by argument.
static CORE_IDLE_HALTS: PerCore<CachePaddedU64> = PerCore::new();

/// Halts this core has taken in its idle path since boot. See `CORE_IDLE_HALTS`.
pub fn core_idle_halts(core_id: usize) -> u64 {
    CORE_IDLE_HALTS.get(core_id).0.load(Ordering::Relaxed)
}

/// When a core last found that it had itself been away, as `read_cycle_counter` counts: no core is judged on the time
/// before it (`clock::silent_for`). `0` = never.
static LIVENESS_AWAY_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Record that this core is running, and answer the moment recorded.
///
/// A core that was away itself cannot say that another is stuck: whatever held it may have held them all. So every
/// core is then given a fresh start, said once for each time, by the first core back. It is done HERE, where the last
/// moment is replaced, because a yield may be the first thing a core does when it comes back, and the tick after it
/// would find nothing wrong with itself.
fn stamp_progress(cid: usize) -> u64 {
    let now = crate::arch::imp::read_cycle_counter();
    let own_last = CORE_LAST_TICK_TSC.get(cid).0.swap(now, Ordering::Relaxed);
    let deadline = crate::arch::imp::liveness_deadline_cycles();
    if deadline > 0 && crate::clock::was_away(now, own_last, deadline)
        && LIVENESS_AWAY_UNTIL.swap(now, Ordering::Relaxed) <= own_last
    {
        crate::kprintln!("kernel: core {} did not run for {} counter ticks, more than half of the {} allowed; \
                          every core is given a fresh start", cid, now.saturating_sub(own_last), deadline);
    }
    now
}

/// Has the liveness watchdog announced itself? Only so the arming line is printed once, not per tick.
static LIVENESS_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Sticky round-robin scan pointer per core (§9.1, §9.3).
///
/// `pick_next` starts scanning from `CORE_RR_SLOT[cid]` rather than
/// `CORE_CURRENT[cid]+1`.  After selecting task at slot X it advances to
/// (X+1) % MAX_TASKS.  This guarantees that every slot is visited in turn
/// before the pointer wraps back to an earlier slot, preventing high-numbered
/// task slots (e.g. ping at slot 185) from being permanently starved by a
/// dense band of ready tasks at lower slots (the root cause of 8B flakiness).
static CORE_RR_SLOT: PerCore<AtomicUsize> = PerCore::new();

/// Per-core immediate-schedule hint set by `wake_by_slot`.
///
/// When a task is woken via cross-core IPC, its slot is stored here so
/// `pick_next` can schedule it on the very next call rather than waiting for
/// the round-robin pointer to naturally wrap around to it.  Without this hint,
/// a just-woken task can be starved for an entire RR cycle by a dense band of
/// Ready tasks at lower slot indices that keep the RR pointer pinned below the
/// woken slot (root cause of the BP2 hardware hang).
///
/// Sentinel: `MAX_TASKS` = no hint pending.  Written with Release by
/// `wake_by_slot` so the Ready state written before the hint is visible to
/// `pick_next`'s subsequent Acquire load of TASK_STATE.
static CORE_WAKE_HINT: PerCore<AtomicUsize> = PerCore::new();

/// Test-only: fire the kill-path ABANDON exactly once, so that path is observed rather than assumed.
///
/// The abandon path replaced a `panic!` (`backlog/fixed/48`). The race that reaches it needs a core wedged
/// inside a masked window and does not occur under QEMU, so without this the code shipped having
/// never run. `iommu-fault-test` exists for the same reason and is the precedent.
///
/// ONCE rather than always: shrinking the budget outright makes every cross-core kill abandon, which
/// leaks every slot and proves nothing about whether the machine carries on. One abandon, then normal
/// behaviour, answers the question that matters.
#[cfg(feature = "kill-abandon-test")]
static ABANDON_PROBE_FIRED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// How often, in spin iterations, the kill-path wait re-sends its WAKE_RECEIVER IPI.
///
/// It used to be sent once before the loop and never again, so a core that missed it was never
/// poked a second time (`backlog/fixed/48`). Re-poking a core that is merely slow costs one IPI.
const WAKE_RESEND_SPINS: u32 = 4096;

/// How many extra budget windows the kill-path wait will grant a core that is PROVING PROGRESS.
///
/// The wait extends only while the other core's interrupt tally is still moving, so this is not a
/// longer timeout - it is a different question being asked. Bounded so that a core which advances
/// its tally while never scheduling cannot hold this one forever (26.6): the total wait is at most
/// `(1 + MAX_WAIT_EXTENSIONS)` windows.
const MAX_WAIT_EXTENSIONS: u32 = 4;

/// Slots whose kill gave up waiting for another core to let go of them (the ABANDONED path in
/// `kill_task_by_slot`). Each is Dead with its endpoints, ids, routes and name already gone, and still
/// holds its frames, page-table root, kernel stack and slot. `retry_abandoned_kills` gives those back once
/// no core uses it: until 2026-11-03 nothing did, and every abandon was lost until reboot (backlog/90 D14).
static ABANDONED: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// How many slots `ABANDONED` marks, so the retry costs one load when there are none.
static ABANDONED_COUNT: AtomicUsize = AtomicUsize::new(0);

const PENDING_KSTACK_CAP: usize = 8;
/// Per-core queue of kernel stack tops awaiting deferred free after a self-kill.
///
/// When a task kills itself (CORE_CURRENT[core] == slot), RSP is still on that
/// task's kernel stack K_a.  Freeing K_a immediately risks a concurrent alloc +
/// crash on K_a while this core is still executing - KERNEL PF from stack
/// corruption.  Instead, the kstack free is deferred, and so is the slot's release
/// (`CORE_PENDING_SLOT`): the slot stays Dead and valid until this core has left it.
///
/// The queue is drained by `drain_pending_kstack`, called from:
/// - `timer_tick_from_irq` (every ~10 ms, RSP is on the CURRENT live task's kstack)
/// - the scheduler `run()` loop (RSP is on the per-core BSS scheduler stack)
///
/// Safety: draining only happens when RSP is NOT on any pending kstack.
/// The self-kill path runs with IF=0 (interrupt gate / syscall context) from
/// kill_task_by_slot through yield_current's switch_context.  After switch_context
/// RSP is on a different stack; IF=1 is restored in the incoming task.  The timer
/// ISR can only fire after that point, by which time RSP is not on K_a.
///
/// Atomics, read and written by the owning core only, so a drain or a kill reaches an entry with no
/// raw pointer (and no `unsafe`); the single-owner rule is what keeps the count and the entries in step.
static CORE_PENDING_KSTACK: PerCore<[AtomicU64; PENDING_KSTACK_CAP]> = PerCore::new();
static CORE_PENDING_KSTACK_LEN: PerCore<AtomicUsize> = PerCore::new();

/// Per-core PML4 frame (physical address) awaiting deferred free after a self-kill.
///
/// Root cause of KERNEL PF under concurrent load (6B, 8A failures):
/// In the self-kill path the dying task's CR3 is still active on this core
/// when reclaim_user_frames hands the PML4 frame to free_frame.  Another
/// core can immediately alloc that frame (for a new PageTable::new) and
/// write_volatile-zero it.  If this core then suffers a TLB miss on a kernel
/// VA (e.g. reading a .rodata format string), the hardware page-walker reads
/// the now-zeroed PML4 → PML4[511] = 0 → "not present" → KERNEL PF.
///
/// Fix: skip freeing the PML4 frame during the reclaim loop for self-kills;
/// store it here and release it in drain_pending_kstack, which is called from
/// the scheduler loop and timer tick - both run with a different CR3.
///
/// AtomicU64 (not static mut) so reads and writes at call sites are safe.
/// The value is always written by one core and read by the same core, so
/// Relaxed/Release/Acquire ordering is sufficient.
static CORE_PENDING_PML4: PerCore<AtomicU64> = PerCore::new();

/// Per-core task slot a self-kill left RESERVED, released by `drain_pending_kstack` once the core is off it
/// (backlog/90 D10). `IDLE` = none.
///
/// A self-kill used to release its slot (`TASK_VALID = false`) at once, while the core was still running
/// in that slot - `CORE_CURRENT` still named it, and the switch away had not happened. A spawn on another
/// core could take the slot in that window and fill it, and the dying core's switch-out then read the slot
/// as a live task: it saved the dead task's registers into the new task's `TASK_CTX`, so the new task's
/// first run was the dead one resumed, holding the new task's capabilities. Held here, the slot stays Dead
/// and valid until the core has left it - `wake_by_slot` will not revive a Dead slot and a second kill
/// bails on one - and only then can a spawn take it.
static CORE_PENDING_SLOT: PerCore<AtomicUsize> = PerCore::new();

/// Per-core place to discard a context that will never be resumed.
///
/// A Dead task with nothing else runnable is switched away from into this rather than
/// `TASK_CTX[slot]`, because its registers will never be read. Also the target of the
/// `!TASK_VALID[prev]` branches, which a self-kill no longer reaches: its slot stays
/// valid until the core has left it (`CORE_PENDING_SLOT`, backlog/90 D10). Never used
/// as a load source.
static CORE_DEAD_CTX: PerCoreMut<TaskContext> = PerCoreMut::new();

/// Saved context for each core's idle scheduler loop.
static CORE_SCHED_CTX: PerCoreMut<TaskContext> = PerCoreMut::new();

/// Has this core entered `run()` and recorded the page-table root its idle context comes back to?
///
/// **Until it has, it runs no task** (`backlog/fixed/158`). A core announces itself ready, and may have its interrupts
/// on, a moment before it reaches `run()`. A wake landing in that moment switched it into a task with the idle
/// root still zero, which `switch_context` reads as "keep the root that is live". So it came back to idle on
/// the TASK's root, went on into `run()`, and `run()` recorded that one as the idle root. Nothing was wrong
/// until the task was killed and its root freed and reused: the core's next switch to idle installed it, and
/// the core stopped without a word. Found on the VisionFive 2, where the core prints a line in that gap.
static CORE_CAN_IDLE: PerCore<AtomicBool> = PerCore::new();

/// Initialise the owner-mutable per-core scheduler arenas (§26.6.1, `smp::percpu`). Call ONCE at boot
/// (`main`, right after `smp::percpu_init` sets the width) - before any core enters `run()`. The
/// contexts start zeroed (`run()` seeds CR3); the pending-kstack lists start empty.
pub fn init_arenas(n: usize) {
    // Zeroed via the arch primitive so no register name leaks into neutral code (arch/README.md).
    const ZERO_CTX: TaskContext = TaskContext::ZERO;
    CORE_PENDING_KSTACK.init_with(n, |_| core::array::from_fn(|_| AtomicU64::new(0)));
    CORE_DEAD_CTX.init_with(n, |_| ZERO_CTX);
    CORE_SCHED_CTX.init_with(n, |_| ZERO_CTX);
    CORE_CAN_IDLE.init_with(n, |_| AtomicBool::new(false));
    CORE_CURRENT.init_with(n, |_| AtomicUsize::new(IDLE));
    ENTRY_NOT_A_TICK.init_with(n, |_| AtomicBool::new(false));
    CORE_ACTIVE_TICKS.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_CHARGED_TO.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_TOTAL_TICKS.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_LAST_TICK_TSC.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_IRQS_AT_STAMP.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_HALTS_AT_STAMP.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_LEAVING.init_with(n, |_| CachePaddedU64(AtomicU64::new(IDLE as u64)));
    CORE_OUTPUT.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_IDLE_HALTS.init_with(n, |_| CachePaddedU64(AtomicU64::new(0)));
    CORE_RR_SLOT.init_with(n, |_| AtomicUsize::new(0));
    CORE_WAKE_HINT.init_with(n, |_| AtomicUsize::new(MAX_TASKS));
    CORE_PENDING_KSTACK_LEN.init_with(n, |_| AtomicUsize::new(0));
    CORE_PENDING_PML4.init_with(n, |_| AtomicU64::new(0));
    CORE_PENDING_SLOT.init_with(n, |_| AtomicUsize::new(IDLE));
}


// ---------------------------------------------------------------------------
// Helper: identify the current core.
// ---------------------------------------------------------------------------

/// Read the local APIC ID register and look up the assigned core index.
///
/// Must only be called after `init_local_apic` on this core.
pub fn current_core_id() -> usize {
    crate::smp::core::lapic_to_core_id(crate::smp::core::current_lapic_id()) as usize
}

// ---------------------------------------------------------------------------
// Public API.
// ---------------------------------------------------------------------------

/// Return the calling core's ID (0-based).
pub fn current_core() -> usize { current_core_id() }

/// Count one piece of kernel output written by the calling core, for the kill-path wait.
///
/// That wait decides whether a core that has not released a slot is slow or wedged by watching its
/// interrupt tally, and a core printing a long report with interrupts masked moves no tally. An AArch64
/// EL0 fault report is that case: it goes out on the raw UART from the exception handler, IRQs off, and
/// on the Pi 4 it takes about 2.6 s against a 2.5 s window. Three times in two chaos runs a kill of the
/// faulting task abandoned its slot while that core was still printing the report and said the core
/// was "wedged" (`backlog/fixed/48`). A core writing output is executing, so the wait counts this as progress
/// too. Still bounded by `MAX_WAIT_EXTENSIONS`: a core that prints forever without scheduling is
/// abandoned after the last window, as before.
///
/// Safe to call from any context: a relaxed add on the caller's own slot, and nothing before the
/// per-core arenas exist or on a core index outside them.
pub fn note_output_progress() {
    if !CORE_OUTPUT.initialised() { return; }
    let c = current_core_id();
    if c < crate::smp::percpu::num_cores() {
        CORE_OUTPUT.get(c).0.fetch_add(1, Ordering::Relaxed);
    }
}

// SMP spinlock for the task-slot table - concurrent spawns on different cores
// (e.g. supervisor on Core 0 and a prop-p2 respawn on Core 3) both scan
// TASK_VALID; the scan-and-set must be atomic across cores.
static TASK_SLOT_LOCKED: AtomicBool = AtomicBool::new(false);

#[inline]
fn task_slot_lock() {
    while TASK_SLOT_LOCKED
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

#[inline]
fn task_slot_unlock() {
    TASK_SLOT_LOCKED.store(false, Ordering::Release);
}

/// Reserve a free task slot, pinned to `core_id`.
///
/// Marks the slot VALID (but state remains Dead) so subsequent calls to
/// `task_cap_init_empty` and `commit_task` can use it.  The slot will not
/// be scheduled until `commit_task` sets its state to Ready.
///
/// Returns `None` if all slots are occupied.
pub fn reserve_task_slot(core_id: u32) -> Option<usize> {
    // IRQ-safe: TASK_SLOT_LOCKED is also taken from the kill path (which runs in the timer ISR), so the
    // hold must mask interrupts - else a task preempted mid-reserve holds it and the pinned supervisor
    // respawn deadlocks reserving its own slot. without_interrupts is a safe smp/ call (no task/ unsafe).
    let slot = crate::smp::without_interrupts(|| {
        task_slot_lock();
        // SAFETY: lock held; exclusive access to TASK_VALID/TASK_CORE across all cores.
        let result = unsafe {
            let mut found = None;
            for i in 0..MAX_TASKS {
                if !TASK_VALID[i].load(Ordering::Acquire) {
                    // SEC-25 (SMP-port contract, kernel/src/arch/README.md), fixed by the ARM port: write
                    // TASK_CORE (the data) BEFORE TASK_VALID (the Release flag that publishes it), and the
                    // TASK_VALID readers load with Acquire. This establishes happens-before so a weak-
                    // ordered core (Cortex-A7) that observes VALID==true also sees the data it guards; on
                    // x86 (TSO) an Acquire load / Release store is identical codegen to Relaxed (a plain
                    // mov), so this is behaviour-neutral there.
                    TASK_CORE[i].store(core_id, Ordering::Relaxed);
                    // SEC-35: a task slot must not inherit the previous occupant's pending caps.
                    //
                    // `TASK_PENDING_RECV_CAP_COUNT` was never reset across task lives, so a respawned
                    // task started with entries queued by the DEAD one. `pop_pending_recv_cap` is
                    // FIFO, so the next `take_pending_cap()` returned a cap the new instance never
                    // asked for - and `fc_open` trusts what it is handed. That is the file-capability
                    // escalation seen once after a chaos run: `fcap`'s "read-only" handle named an
                    // earlier open's READ|WRITE cap, so a write under it succeeded.
                    //
                    // Reset HERE, where a slot is claimed, because that is the one point every task
                    // life begins at - a reset on the death path would be missed by any death that
                    // does not run it (a kill from another core, a panic-adjacent teardown).
                    TASK_PENDING_RECV_CAP_COUNT[i] = 0;
                    // And the rest of the previous life's wait state, for the same reason (backlog/90 D3):
                    // a deadline it armed and never cleared - a kill does not run the wait's tidy-up - would
                    // wake this task early from a wait it never timed, and a badge from its last receive would
                    // make this task's first ordinary message read as a file-capability invocation.
                    TASK_WAKE_DEADLINE[i].store(0, Ordering::Relaxed);
                    TASK_LAST_BADGE[i].store(0, Ordering::Relaxed);
                    TASK_WAKE_PENDING[i].store(false, Ordering::Relaxed); // one spurious re-check at most, but not its own
                    TASK_VALID[i].store(true, Ordering::Release);
                    found = Some(i);
                    break;
                }
            }
            found
        };
        task_slot_unlock();
        result
    })?;
    // And the previous life's two IPC records, which the kill path clears but cannot clear for good
    // (backlog/90 D37, MISCIS-Lean discovery item 28). The kill clears the call it awaited and its blocked
    // send early, then waits for its core to let it go - and a task killed in the middle of a system call
    // on another core finishes that call first, with interrupts masked, and can register either again.
    // Nothing cleared them afterwards, so the slot's next task began awaiting the dead one's reply (a
    // `ReplyDead` wake it never asked for, when that endpoint died) or holding its blocked send (the dead
    // task's message promoted into a queue, and this task woken for it). Cleared HERE, where every life
    // begins, for the reason SEC-35 gives above. After the slot lock, not under it: `forget_blocked_sender`
    // takes the routing table and says what it dropped, and nothing may print under a lock the tick takes
    // (D28). The slot is Dead until `commit_task`, and every waker skips a Dead slot, so nothing between
    // the claim and these two lines can act on the records.
    crate::ipc::routing::clear_call_await(slot);
    crate::ipc::routing::forget_blocked_sender(slot);
    Some(slot)
}

/// Initialise the CapTable for a reserved slot **in-place in BSS** and return
/// a mutable reference to it.
///
/// Using `write_bytes(0)` avoids placing a 1 536-byte `CapTable` on the
/// caller's kernel stack (which would corrupt the timer-interrupt return
/// address saved at K0T-200 - the rip=0 root cause).
///
/// # Safety
/// * `slot` must have been reserved via `reserve_task_slot`.
/// * IF=0 (syscall context).
/// * `Option<Capability>` None is represented as all-zero bytes in Rust's
///   enum layout for variants without niches; this is verified by the existing
///   diagnostic that confirmed the corruption IS a zero-write.
pub unsafe fn task_cap_init_empty(slot: usize) -> &'static mut CapTable {
    // SAFETY: slot is reserved; write_bytes zeros all Option<Capability> discriminants
    // to 0 (= None) with no intermediate kstack allocation.
    unsafe {
        core::ptr::write_bytes(
            TASK_CAP[slot].as_mut_ptr() as *mut u8,
            0,
            core::mem::size_of::<CapTable>(),
        );
        TASK_CAP[slot].assume_init_mut()
    }
}

/// Release a previously-reserved slot without committing (called on spawn error).
pub fn release_task_slot(slot: usize) {
    // IRQ-safe: see reserve_task_slot (TASK_SLOT_LOCKED is also taken in the timer ISR's kill path).
    crate::smp::without_interrupts(|| {
        task_slot_lock();
        TASK_VALID[slot].store(false, Ordering::Release);
        task_slot_unlock();
    });
}

/// Finalise a reserved task slot: write context + metadata and mark Ready.
///
/// # Safety
/// * `slot` must have been reserved and its CapTable initialised.
/// * IF=0 (syscall context).
pub unsafe fn commit_task(
    slot:             usize,
    name:             &str,
    ctx:              TaskContext,
    is_user:          bool,
    kernel_stack_top: u64,
    endpoint_id:      Option<EndpointId>,
) {
    // SAFETY: slot is reserved; IF=0 prevents concurrent modification.
    unsafe {
        TASK_CTX[slot].write(ctx);
        TASK_NAMES.set(slot, name);
        TASK_SPAWN_DT[slot].store(crate::arch::imp::rtc::now_epoch_monotonic().max(1).max(0) as u64, Ordering::Relaxed);
        TASK_IS_USER[slot]          = is_user;
        // Arch hook: on ARM a user task's syscalls must run atomically (the timer skips preempting it
        // in SVC), which needs the slot recorded arch-locally. No-op on x86 (it reads TASK_IS_USER).
        if is_user { crate::arch::imp::note_user_task(slot); }
        TASK_KERNEL_STACK_TOP[slot].store(kernel_stack_top, Ordering::Relaxed);
        TASK_ENDPOINT[slot].store(ep_to_u64(endpoint_id), Ordering::Relaxed);
        TASK_ENDPOINT_GEN[slot].store(
            endpoint_id.map(|e| crate::ipc::routing::get_generation(e).0).unwrap_or(0), Ordering::Relaxed);
        // TASK_STATE must be last: once Ready is visible to other cores, every
        // other field in this slot must already be correctly set.  A concurrent
        // kill_task_by_slot that observes Ready will immediately read
        // TASK_IS_USER and TASK_KERNEL_STACK_TOP; if those still hold the
        // previous occupant's values the kill frees the wrong kernel stack.
        // Release ordering publishes all preceding stores before this one.
        TASK_STATE[slot].store(TaskState::Ready as u8, Ordering::Release);
    }
}

/// Add a task to the run queue, pinned to `core_id`.
///
/// Legacy single-call path kept for kernel-internal use.  New spawn code
/// should use `reserve_task_slot` + `task_cap_init_empty` + `commit_task`
/// to avoid a 1 536-byte `CapTable` on the kernel stack.
#[allow(dead_code)]
pub fn enqueue(
    name:             &str,
    ctx:              TaskContext,
    caps:             CapTable,
    core_id:          u32,
    is_user:          bool,
    kernel_stack_top: u64,
    endpoint_id:      Option<EndpointId>,
) {
    // SAFETY: called from BSP before any AP scheduler starts.
    unsafe {
        for i in 0..MAX_TASKS {
            if !TASK_VALID[i].load(Ordering::Acquire) {
                TASK_CTX[i].write(ctx);
                TASK_CAP[i].write(caps);
                TASK_STATE[i].store(TaskState::Ready as u8, Ordering::Relaxed);
                TASK_NAMES.set(i, name);
                TASK_SPAWN_DT[i].store(crate::arch::imp::rtc::now_epoch_monotonic().max(1).max(0) as u64, Ordering::Relaxed);
                TASK_VALID[i].store(true, Ordering::Release);
                TASK_CORE[i].store(core_id, Ordering::Relaxed);
                TASK_IS_USER[i]          = is_user;
                TASK_KERNEL_STACK_TOP[i].store(kernel_stack_top, Ordering::Relaxed);
                TASK_ENDPOINT[i].store(ep_to_u64(endpoint_id), Ordering::Relaxed);
                return;
            }
        }
        panic!("scheduler: run queue full");
    }
}

// ---------------------------------------------------------------------------
// Per-task capability access - used by syscall dispatch (§8.2, §7.5).
// ---------------------------------------------------------------------------

/// Set which task slot is "current" on a core. Used by a minimal/direct-entry bring-up (e.g. the ARM
/// port's first service run) that enters a task without going through `scheduler::run`'s pick loop, so
/// that `current_task_lookup_cap` and the user-copy path resolve to the right task. Arch-neutral.
///
/// # Contract (not `unsafe` - the store itself is a safe atomic write, no UB is possible)
/// `slot` should be a reserved, valid task slot (or `IDLE`), and the core should not be concurrently
/// running the scheduler pick loop for a different task; violating this mis-attributes syscalls, not
/// memory-unsafe.
pub fn set_current_task(core_id: u32, slot: usize) {
    charge_time(core_id as usize);
    CORE_CURRENT.get(core_id as usize).store(slot, Ordering::SeqCst);
}

/// Validate and return a copy of the capability at `slot` in the current
/// task's table (`CapTable::get`: held, generation current, right present).
pub fn current_task_lookup_cap(slot: usize, right: Rights) -> Result<Capability, CapError> {
    let cid  = current_core_id();
    // SAFETY: IF=0 in syscall context; CORE_CURRENT is stable for this core.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
            TASK_CAP[cur].assume_init_ref().get(slot, right)
        } else {
            Err(CapError::CapNotHeld)
        }
    }
}

/// Return true if the current task holds a capability on `rid` carrying `right` - WITHOUT a
/// generation check (`CapTable::holds_resource`), so it is for the stable gate resources only.
/// Used to gate the syscalls that cannot pass a cap-slot (the introspection reads, `Kill`, `Reboot`,
/// the device syscalls and more - `syscall/README.md`). See `docs/introspection-capability.md`.
pub fn current_task_holds_resource(
    rid: crate::capability::ResourceId,
    right: Rights,
) -> bool {
    let cid = current_core_id();
    // SAFETY: IF=0 in syscall context; CORE_CURRENT is stable for this core.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
            TASK_CAP[cur].assume_init_ref().holds_resource(rid, right)
        } else {
            false
        }
    }
}

/// The generation of the current task's endpoint (0 if it has none), as recorded at spawn.
pub fn current_task_endpoint_gen() -> u32 {
    let cid = current_core_id();
    let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
    if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
        TASK_ENDPOINT_GEN[cur].load(Ordering::Relaxed)
    } else {
        0
    }
}

/// Return the current task's own recv endpoint id, if it has one. Used by `ResourceMint`/
/// `ResourceRevoke` (§7.10) to record/check the owner of a delegated resource, and by the send path
/// to stamp `sender_ep` (`build_message`).
pub fn current_task_endpoint() -> Option<EndpointId> {
    let cid = current_core_id();
    let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
    if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
        ep_from_u64(TASK_ENDPOINT[cur].load(Ordering::Relaxed))
    } else {
        None
    }
}

/// Remove the capability at `slot` from the current task's table (GRANT).
pub fn current_task_remove_cap(slot: usize) -> Option<Capability> {
    with_current_table(|t| t.remove(slot)).flatten()
}

/// Use up the current task's one-shot cap in `slot`, if that is what it is (`CapTable::spend_once`).
pub fn current_task_spend_once(slot: usize) {
    with_current_table(|t| t.spend_once(slot));
}

/// The current task's own capability table, or `None` if no task is current.
fn with_current_table<R>(f: impl FnOnce(&mut CapTable) -> R) -> Option<R> {
    let cid = current_core_id();
    // SAFETY: the CURRENT task's own table - it is running, so `commit_task` has written and published
    // it, and only this core touches it, inside this task's own syscall (IF=0, CORE_CURRENT stable for
    // this core). The SAFETY text these three accessors lacked (backlog/90 D24).
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
            Some(f(TASK_CAP[cur].assume_init_mut()))
        } else {
            None
        }
    }
}

/// Read the rights of the cap at `slot` without validating the generation.
///
/// Used by `QueryCapRights` (syscall 14) - read-only, no side effects.
pub fn current_task_read_cap_rights(slot: usize) -> Option<Rights> {
    let cid = current_core_id();
    // SAFETY: the CURRENT task's own table - it is running, so `commit_task` has written and published
    // it, and only this core touches it, inside this task's own syscall (IF=0, CORE_CURRENT stable for
    // this core). The SAFETY text these three accessors lacked (backlog/90 D24).
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
            crate::capability::cap_read_rights(TASK_CAP[cur].assume_init_ref(), slot)
        } else {
            None
        }
    }
}

/// Call `f` for every capability held by every currently-valid task.
///
/// It has no caller: `invariants::assertions::assert_cap_table_consistent` (§7.8), which it was
/// written for, now walks the slots itself through `for_each_cap_of`, because it must tell the
/// caller's own table from everyone else's (backlog/90 D24). Must not be called
/// from a spawn or kill path while TASK_SLOT_LOCKED is held by this core.
pub fn for_each_active_cap<F: FnMut(&Capability)>(mut f: F) {
    // Delegates to `for_each_cap_of` (which holds the single SAFETY block) so the
    // task/ unsafe count does not grow. Best-effort snapshot: a concurrent
    // spawn/kill may be seen inconsistently for one iteration, acceptable for
    // invariant-assertion use only.
    for slot in 0..MAX_TASKS {
        for_each_cap_of(slot, &mut f);
    }
}

/// Is there a task in `slot` whose capability table may be read (the `for_each_cap_of` test)?
///
/// VALID and COMMITTED. `TASK_VALID` is set when a slot is RESERVED, before `task_cap_init_empty` zeroes
/// the table and the spawn fills it; it publishes the slot's claim, not its contents. What publishes the
/// table is `commit_task`'s Release store of `Ready`, after every field is written - and until then the
/// state reads `Dead`, as it does at boot and after a death. So a reader that tested `TASK_VALID` alone
/// could walk a table being zeroed or filled, or a dead tenant's (backlog/90 D24).
pub fn task_valid(slot: usize) -> bool {
    slot < MAX_TASKS
        && TASK_VALID[slot].load(Ordering::Acquire)
        && TaskState::from(TASK_STATE[slot].load(Ordering::Acquire)) != TaskState::Dead
}

/// Iterate the held capabilities of the task in `slot` (any task, not just the
/// current one). Best-effort read-only snapshot for introspection (the `caps`
/// command via `TaskCaps`): a concurrent spawn/kill may be seen inconsistently,
/// which is acceptable for display. Same posture as `for_each_active_cap` and
/// `task_stat`. No-op for a slot `task_valid` refuses (empty, reserved but not yet committed, or Dead).
pub fn for_each_cap_of<F: FnMut(&Capability)>(slot: usize, mut f: F) {
    if !task_valid(slot) { return; }
    // SAFETY: `task_valid` observed the slot committed - a non-Dead state, read Acquire, which pairs with
    // `commit_task`'s Release store of `Ready` made after the table was written. (This said `TASK_VALID`
    // published the table; it is set at RESERVATION, before the table is zeroed, so it did not - D24.)
    // The table is a static, so its bytes are always initialised; what this read can still see is the
    // owner inserting or removing a cap on its own core, which is why it is a best-effort snapshot.
    unsafe { TASK_CAP[slot].assume_init_ref() }.for_each_slot(&mut f);
}

/// Does any live task's table hold a capability to the resource `id` in its life `gen`? The second half of
/// `ResourceHeld` (CLAUDE.md 7.10), after `ipc::routing::in_flight` said none is on its way.
///
/// It reads the tables with no lock, and is not the best-effort snapshot `for_each_cap_of` is for display: a
/// capability put in a table before `in_flight` found its endpoint no longer `landing` is seen here, because that
/// flag is cleared and read under the routing lock. None can be put in one afterwards, since only the caller could
/// send it. One being REMOVED as this reads may still be seen, which is late, never early.
pub fn any_task_holds(id: crate::capability::cap::ResourceId, gen: crate::capability::generation::Generation) -> bool {
    let mut held = false;
    for slot in 0..MAX_TASKS {
        for_each_cap_of(slot, |c| held |= c.names(id, gen));
        if held { return true; }
    }
    false
}

// What `LastRecvBadge` returns, and its two sender bits, are `ipc::message`'s: pure, so `cargo test -p kernel --lib`
// pins them there.
use crate::ipc::message::pack_last_recv;

/// Record the delegated-resource badge of a just-delivered message, and whether its sender held `SERVICE_CONTROL`,
/// for the current (receiving) task (§7.10). An unbadged message from a sender without it stores 0, so nothing
/// from an earlier receive is ever read as this one's. Packed so the `LastRecvBadge` syscall returns it in one
/// register.
pub fn set_last_recv_badge(badge_id: u64, badge_right: u8, sender_controls: bool, sender_packages: bool) {
    let cid = current_core_id();
    let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
    if cur < MAX_TASKS {
        TASK_LAST_BADGE[cur].store(pack_last_recv(badge_id, badge_right, sender_controls, sender_packages), Ordering::Relaxed);
    }
}

/// Take (and clear) the current task's last-recv badge. Returns the packed value (0 = none).
pub fn take_last_recv_badge() -> u64 {
    let cid = current_core_id();
    let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
    if cur < MAX_TASKS {
        TASK_LAST_BADGE[cur].swap(0, Ordering::Relaxed)
    } else {
        0
    }
}

/// Push a cap slot into the current task's pending-received-caps buffer.
///
/// Called by the receive paths when they install an embedded cap into the receiver's
/// table. The slot is retrieved by the service via syscall 12 (TakePendingCap). Holds at
/// most `MAX_PENDING_RECV_CAPS`, and returns whether `cap_slot` was recorded: the caller
/// takes back a cap whose slot could not be, rather than leave it installed where the
/// service will never learn of it (`backlog/fixed/80` K4).
pub fn push_pending_recv_cap(cap_slot: u32) -> bool {
    let cid = current_core_id();
    // SAFETY: IF=0 in syscall context; single core writer.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS {
            let count = TASK_PENDING_RECV_CAP_COUNT[cur];
            if count < MAX_PENDING_RECV_CAPS {
                TASK_PENDING_RECV_CAPS[cur][count] = cap_slot;
                TASK_PENDING_RECV_CAP_COUNT[cur]   = count + 1;
                return true;
            }
        }
    }
    false
}

/// Pop the next pending cap slot from the current task's buffer.
/// Returns `None` if no pending caps remain.
pub fn pop_pending_recv_cap() -> Option<u32> {
    let cid = current_core_id();
    // SAFETY: IF=0 in syscall context; single core writer.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS {
            let count = TASK_PENDING_RECV_CAP_COUNT[cur];
            if count > 0 {
                let slot = TASK_PENDING_RECV_CAPS[cur][0];
                // Shift remaining entries left.
                for i in 0..count - 1 {
                    TASK_PENDING_RECV_CAPS[cur][i] = TASK_PENDING_RECV_CAPS[cur][i + 1];
                }
                TASK_PENDING_RECV_CAP_COUNT[cur] = count - 1;
                return Some(slot);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Memory budget API (§10.3, §22 Tests 7A/7B).
// ---------------------------------------------------------------------------

/// Set the memory budget for `slot` at spawn time.
///
/// Seeds alloc_bytes to the task's base footprint (`base_bytes` = mapped binary + user stack + ctx)
/// so MEM_USED reflects real occupancy, not just dynamic `alloc_mem` (which most no-heap services
/// never call). `alloc_mem` then adds on top, all bounded by `limit`. Also seeds the first heap VA.
pub fn set_task_memory_budget(slot: usize, limit: u64, base_bytes: u64) {
    if slot >= MAX_TASKS { return; }
    // SAFETY: called from spawn path with IF=0; single writer for this slot.
    unsafe {
        TASK_ALLOC_BYTES[slot]   = base_bytes;
        TASK_LIMIT_BYTES[slot]   = limit;
        TASK_NEXT_ALLOC_VA[slot] = TASK_HEAP_VA_START;
    }
}

/// Reserve `size` bytes from the current task's memory budget.
///
/// Returns the virtual address at which the caller should map the new pages,
/// or `None` if the allocation would exceed the task's limit (AllocDenied).
///
/// `size` is rounded up to a 4 KiB page boundary before the budget check so
/// that the VA region is always page-aligned.
pub fn current_task_claim_alloc(size: u64) -> Option<u64> {
    let cid = current_core_id();
    // SAFETY: IF=0 in syscall context; single core writer.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur >= MAX_TASKS || !TASK_VALID[cur].load(Ordering::Acquire) { return None; }

        // The arithmetic is `budget::claim`, in a file of its own so Kani checks it (whole pages, never past
        // the limit, no overflow for any size).
        let already = TASK_ALLOC_BYTES[cur];
        let limit   = TASK_LIMIT_BYTES[cur];
        let aligned = super::budget::claim(already, limit, size)?;

        let va = TASK_NEXT_ALLOC_VA[cur];
        TASK_ALLOC_BYTES[cur]   = already.saturating_add(aligned);
        TASK_NEXT_ALLOC_VA[cur] = va.saturating_add(aligned);
        Some(va)
    }
}

/// Return the bytes dynamically allocated so far by the current task.
///
/// Used by InspectKernel query 0 (P4 property test - §10.3).
pub fn current_task_alloc_bytes() -> u64 {
    let cid = current_core_id();
    // SAFETY: IF=0 in syscall context; single core reader for this slot.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur >= MAX_TASKS || !TASK_VALID[cur].load(Ordering::Acquire) { return 0; }
        TASK_ALLOC_BYTES[cur]
    }
}

/// Raw task stat snapshot for a given slot. Used by TaskStat syscall (16).
pub struct TaskStatRaw {
    pub valid:       bool,
    pub state:       u8,
    pub core:        u32,
    pub mem_used:    u64,
    pub mem_limit:   u64,
    pub name:        TaskName,
    pub restart_count: u64,
    pub queue_depth: u8,
    pub run_ticks:   u64,
    pub uptime_secs: u64,
    /// The endpoint this task OWNS (0 = none). Already read here to compute `queue_depth`; exposing it
    /// costs nothing and is what lets a reader map an awaited endpoint back to the task that owns it,
    /// which is the whole of the blocked-chain walk (`utilities/46_trace.md`).
    pub endpoint:    u64,
}

/// Return a best-effort snapshot of task state at `slot`.
///
/// Called from the TaskStat syscall (16) handler. Consistent with the same
/// best-effort snapshot contract used by `for_each_active_cap`.
pub fn task_stat(slot: usize) -> TaskStatRaw {
    if slot >= MAX_TASKS {
        return TaskStatRaw { valid: false, state: 0, core: 0, mem_used: 0, mem_limit: 0,
                             name: TaskName::empty(), restart_count: 0, queue_depth: 0, run_ticks: 0, uptime_secs: 0,
                             endpoint: 0 };
    }
    // SAFETY: read-only snapshot of static arrays; all reads are individually
    // naturally-atomic on x86_64 (u64/u32/pointer-width). Best-effort consistency
    // is acceptable - same contract as for_each_active_cap.
    unsafe {
        let endpoint = ep_from_u64(TASK_ENDPOINT[slot].load(Ordering::Relaxed));
        let queue_depth = match endpoint {
            Some(ep) => routing::endpoint_queue_depth(ep),
            None     => 0,
        };
        TaskStatRaw {
            valid:       TASK_VALID[slot].load(Ordering::Acquire),
            state:       TASK_STATE[slot].load(Ordering::Acquire),
            core:        TASK_CORE[slot].load(Ordering::Relaxed),
            mem_used:    TASK_ALLOC_BYTES[slot],
            mem_limit:   TASK_LIMIT_BYTES[slot],
            name:        task_name(slot),
            // DERIVED, not stored (Commandment III): the restart lineage's one truth is NAME_RESTART
            // (the per-name counter). A live instance's count IS its name's count - so we recompute it
            // here rather than cache a per-slot copy that could drift from the source.
            restart_count: next_restart_count(&task_name(slot)),
            queue_depth,
            run_ticks:   TASK_RUN_TICKS[slot].load(Ordering::Relaxed),
            uptime_secs: {
                // Seconds since spawn, both timestamps on the SAME deglitched MONOTONIC clock
                // (now_epoch_monotonic). The stamp used to be a packed RTC datetime, which forced an
                // epoch_secs() conversion and read 0 on a board with no RTC (the Pi 2) - so every task's
                // uptime was 0 there. now_epoch_monotonic is cntpct/timer_hz on ARM (seconds since boot)
                // and the deglitched RTC epoch on x86, so `now - spawn` is correct on both. saturating_sub
                // floors a backwards read; the monotonic timeline caps it at the system uptime intrinsically
                // (a task can't spawn before boot). 0 if never stamped (empty slot / spawned at second 0).
                // 0 means UNSTAMPED (an empty slot), and only that.
                //
                // It used to also mean "spawned during the first second of boot", because the stamp
                // is seconds-since-boot and every boot service spawns inside that window. On a board
                // with no RTC that is every service, every boot: they all read a spawn of 0, hit this
                // guard, and reported an uptime of 0 FOREVER - which is what `observe` shows. The
                // stamp is now floored to 1 at the two sites that write it, so a real spawn is never
                // confused with an empty slot, at a cost of at most one second on a task that started
                // in the first second of the machine's life.
                let spawn = TASK_SPAWN_DT[slot].load(Ordering::Relaxed);
                if spawn == 0 { 0 } else {
                    (crate::arch::imp::rtc::now_epoch_monotonic().max(0) as u64).saturating_sub(spawn)
                }
            },
            // Already loaded above to compute `queue_depth` - exposing it costs no extra read.
            endpoint: endpoint.map_or(0, |ep| ep.0),
        }
    }
}

/// Counter ticks the given core has spent on a task (not idle), as of its last switch or timer tick.
pub fn core_active_ticks(core: usize) -> u64 {
    if core >= num_cores() { return 0; }
    CORE_ACTIVE_TICKS.get(core).0.load(Ordering::Relaxed)
}

/// The scheduler quanta of the given core since boot: a timer tick or a yield. A count, not a time.
pub fn core_total_ticks(core: usize) -> u64 {
    if core >= num_cores() { return 0; }
    CORE_TOTAL_TICKS.get(core).0.load(Ordering::Relaxed)
}

/// Insert a capability into the current task's table (incoming GRANT).
pub fn current_task_insert_cap(cap: Capability) -> Result<usize, CapError> {
    let cid = current_core_id();
    // SAFETY: the CURRENT task's own table - it is running, so `commit_task` has written and published
    // it, and only this core touches it, inside this task's own syscall (IF=0, CORE_CURRENT stable for
    // this core). The SAFETY text these three accessors lacked (backlog/90 D24).
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS && TASK_VALID[cur].load(Ordering::Acquire) {
            TASK_CAP[cur].assume_init_mut().insert(cap)
        } else {
            Err(CapError::CapNotHeld)
        }
    }
}

// ---------------------------------------------------------------------------
// Ring-3 switch preparation.
// ---------------------------------------------------------------------------

/// Update per-core SYSCALL data and TSS.rsp0 before switching to a ring-3 task.
///
/// Must be called (with IF=0) immediately before every `switch_context` whose
/// incoming task is a ring-3 task.  This ensures:
///   • `PER_CORE_SYSCALL[cid].kernel_rsp` → correct kernel stack for SYSCALL.
///   • `TSS[cid].rsp0`                   → correct kernel stack for hardware
///                                          interrupts that hit ring-3 code.
///
/// # Safety
/// IF must be 0.  `slot` must be a valid ring-3 task slot.
unsafe fn prepare_ring3_switch(core_id: usize, slot: usize) {
    // §9.1 (static placement): `pick_next` only ever returns a slot whose
    // TASK_CORE equals the running core, so a task is never resumed on a core it
    // is not pinned to. Assert it as the executable form of the invariant - a
    // mismatch here means the scheduler attempted a forbidden mid-execution
    // migration (§3.11), which is a kernel logic bug, not a recoverable state.
    crate::invariants::assertions::assert_no_mid_execution_migration(
        TASK_CORE[slot].load(Ordering::Relaxed), core_id as u32,
    );

    let ksp = TASK_KERNEL_STACK_TOP[slot].load(Ordering::Relaxed);

    // The syscall stack must start well below K0T, NOT at K0T (Bug 2).
    //
    // Both the timer ISR (via TSS.rsp0 → K0T) and the syscall path enter at the
    // top of the kstack; if the syscall chain runs there too, the timer ISR's
    // context-switch path - which descends much deeper than once assumed: canary
    // measurement showed it zero-writing down to ~K0T-504 - clobbers a suspended
    // recv syscall's return address, causing the intermittent rip→kstack #PF.
    //
    // `ud2_syscall_entry` switches RSP to this value before calling the handler,
    // so the whole syscall chain lives below it. K0T-2048 leaves ~1.5 KiB of guard
    // over the measured timer reach (K0T-504); the deepest syscall (~4.6 KiB for a
    // 4 KiB Message) still fits comfortably in the 64 KiB kstack below K0T-2048.
    let syscall_rsp = ksp - 2048;

    // SAFETY: syscall_slot(core_id) points at this core's arena slot (or the BSP bootstrap pre-arena);
    // single writer (this core), per the per-core single-owner invariant.
    unsafe {
        (*crate::arch::imp::syscall_entry::syscall_slot(core_id)).kernel_rsp = syscall_rsp;
        // Restore per-task user RSP so SYSRETQ loads the correct stack pointer for
        // this task, not the value left by the last task that ran on this core.
        (*crate::arch::imp::syscall_entry::syscall_slot(core_id)).user_rsp =
            TASK_USER_RSP[slot];
    }
    // TSS.rsp0 stays at K0T so hardware interrupts (timer ISR) still enter at the top.
    // SAFETY: set_tss_rsp0 writes only to TSS_PER_CORE[core_id].rsp0.
    unsafe { crate::arch::imp::boot::set_tss_rsp0(core_id, ksp) };
}

/// Enter the scheduler loop on the calling core. Never returns.
pub fn run(core_id: u32) -> ! {
    let cid = core_id as usize;

    // Seed the scheduler context's CR3 with the current value.  `switch_context`
    // never saves CR3 (only loads it), so without this, switching back to the
    // scheduler context after `block_and_reschedule` would load CR3=0 and
    // triple-fault on the next instruction fetch.
    // SAFETY: run() is called once per core before any task switch; CORE_SCHED_CTX[cid] exclusively accessible.
    unsafe {
        let cr3 = crate::arch::imp::read_page_table_base();
        (*CORE_SCHED_CTX.as_mut_ptr(cid)).cr3 = cr3;
    }
    // From here an interrupt may switch this core into a task, because it can switch back.
    CORE_CAN_IDLE.get(cid).store(true, Ordering::Release);

    // Arm the TSC-Deadline timer now that cr3 is seeded.  The arm was deferred
    // from init_local_apic to here so that any timer ISR firing after this point
    // will find a valid CORE_SCHED_CTX[cid].cr3 and can safely call pick_next
    // → switch_context without loading a garbage page table.
    if crate::arch::imp::boot::TSC_DEADLINE_MODE.load(Ordering::Relaxed) {
        // SAFETY: ring-0; TSC-Deadline was confirmed in init_local_apic
        // (TSC_DEADLINE_MODE=true implies CPUID check passed and
        // TSC_TICKS_PER_QUANTUM > 0); cr3 seeded above.
        unsafe { crate::arch::imp::boot::rearm_tsc_deadline() };
    }

    loop {
        // Coming round the loop proves the previous switch completed: this core is off
        // whatever it was leaving. See `CORE_LEAVING`.
        core_finished_leaving(cid);
        // Free any deferred kstack from a prior self-kill on this core.
        // RSP is on CORE_SCHED_CTX's stack (per-core BSS), not any kstack.
        drain_pending_kstack(cid);
        // And any kill another core gave up on, once its core has let go (backlog/90 D14).
        retry_abandoned_kills();

        // Path C / Phase 6: respawn the supervisor here if it died - an IF=1 scheduling point, NOT the
        // timer ISR. `spawn_supervisor` is a full ~22 ms service spawn, which when this was written also
        // issued all-core TLB shootdowns (that broadcast is gone, `backlog/fixed/80` K20); running it from the
        // Core-0 timer ISR (IF=0, where it used to live, via process_pending) wedged the box under a
        // storm: Core 0 could not take other cores' IPIs while stuck in the IF=0 spawn - the exact hazard process_pending's own
        // comment warns about (it bounds the COM2 drain for the same reason). Here CORE_CURRENT is IDLE
        // and interrupts are enabled (the prior iteration's `sti`/`wait_for_interrupt`), so the spawn
        // participates in cross-core IPI protocols normally. Runs every scheduler iteration on Core 0,
        // so it is prompt even under load (the idle branch a busy core never reaches). One relaxed
        // atomic load when the supervisor is healthy.
        if cid == 0 {
            crate::task::poll_supervisor_respawn();
        }

        // Compiler barrier: force a reload of all scheduler statics (TASK_STATE,
        // TASK_VALID, TASK_CORE) on every iteration.  Without this, the compiler
        // is free to cache the pick_next result across the `sti; hlt` boundary
        // because it sees no intervening writes in this compilation unit.
        // The IPI handler on a remote core writes TASK_STATE, which the
        // compiler cannot observe without this barrier.
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);

        match pick_next(cid) {
            Some(next) => {
                // SAFETY: IF disabled around the switch to prevent preemption.
                unsafe {
                    crate::arch::imp::disable_interrupts();
                    // V3 (kernel-audit-2): claim `next` with a CAS, not an
                    // unconditional store, so a cross-core kill that stored Dead
                    // between pick_next and here is not overwritten (mirrors the
                    // next==prev timer path). Then complete the Dekker handshake
                    // with kill_task_by_slot, which does: store Dead; SeqCst fence;
                    // load CORE_CURRENT. Here we publish CORE_CURRENT, fence, and
                    // re-read STATE: if a concurrent kill won the pick->publish race
                    // - and may have missed our publish and already freed `next`'s
                    // page tables - `abort` skips the switch rather than load a freed
                    // CR3. All accesses are SeqCst so the two sides cannot both miss
                    // each other's store (store-buffer / Dekker), so at least one of
                    // {kill waits for us, we observe Dead} holds; both are safe.
                    let mut abort = TASK_STATE[next]
                        .compare_exchange(
                            TaskState::Ready as u8,
                            TaskState::Running as u8,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        )
                        .is_err();
                    if !abort {
                        core_release_current(cid, next);
                        core::sync::atomic::fence(Ordering::SeqCst);
                        abort = TASK_STATE[next].load(Ordering::SeqCst)
                            != TaskState::Running as u8
                            || !claimed_is_ours(next, cid);
                    }
                    if !abort {
                        if TASK_IS_USER[next] {
                            prepare_ring3_switch(cid, next);
                        }
                        let sched    = CORE_SCHED_CTX.as_mut_ptr(cid);
                        let next_ctx = TASK_CTX[next].assume_init_ref() as *const TaskContext;
                        // Leaving idle: back to the 10 ms quantum before running real work.
                        crate::arch::imp::boot::rearm_quantum_timer();
                        switch_context(sched, next_ctx);
                        // Execution returns here after the task is preempted and
                        // the scheduler loop is re-entered.
                    }
                    // Shared tail (switched, or aborted): leave CORE_CURRENT off
                    // `next` so a racing kill's spin-wait proceeds, then re-loop.
                    core_release_current(cid, IDLE);
                    crate::arch::imp::enable_interrupts();
                }
            }
            None => {
                // Phase 2a - SLOW THE IDLE TICK (docs/power.md §14). With no ready tasks this core
                // has nothing to preempt, yet its timer still fires ~100x/s purely to re-arm
                // itself. Re-arm at ~1 s instead, so it wakes ~1x/s and sleeps deep in between.
                //
                // Why slowing (not stopping) is the right shape:
                //  - The watchdog needs NO change. The slow tick still stamps CORE_LAST_TICK_TSC,
                //    and ~1 s is far under the cross-core wedge threshold (~3 s), so an idle core
                //    still reads as alive while a genuinely wedged core (no ticks at all) is still
                //    caught. Stopping the tick would make those two indistinguishable.
                //  - It stays a lost-wake safety net: a missed WAKE_RECEIVER IPI is recovered on
                //    the next ~1 s re-poll of the run queue, instead of parking the core forever.
                //
                // CLOSE THE LOST-WAKEUP WINDOW BEFORE HALTING.
                //
                // `pick_next` just said there is nothing to run. Between that answer and the halt
                // below, interrupts were ENABLED - so a wake arriving in the gap (a cross-core
                // WAKE_RECEIVER IPI, a device IRQ that queues a message) is taken and CONSUMED
                // here, and the halt then sleeps through the event it was just told about. Nothing
                // wakes the core until its next timer tick, and an idle core's tick is deliberately
                // slowed to about a second - so one lost wake costs about a second.
                //
                // Not a hypothesis. Instrumenting `Call` printed, repeatedly,
                //     call: slot 6 waited 1000079 us across 1 blocks
                // ONE block and a flat ~1.000 s: a timer, not contention. It also explains the
                // symptom that made no sense - that file operations were FASTER when the machine
                // was BUSY - because a busy core never reaches this arm, so the race needs an idle
                // core to happen at all. And `slow_idle` is gated on `cid != 0`, so only the APs
                // slow their tick, which is why `fs` and `block-driver` (core 1) crawled while the
                // shell and console (core 0) stayed responsive.
                //
                // The fix is the standard one, and closing this window is why `sti; hlt` exists:
                // mask, RE-CHECK under the mask, and let the halt unmask atomically. An interrupt
                // raised after the re-check is latched while masked and delivered the instant the
                // halt unmasks, so it cannot be slept through. Whether that is sound is a property
                // of the silicon, so the arch is asked rather than assumed - see
                // `idle_mask_before_halt`.
                if crate::arch::imp::interrupts::idle_mask_before_halt() {
                    crate::arch::imp::disable_interrupts();
                    if pick_next(cid).is_some() {
                        // Work arrived in the window. Do not halt - go round and run it.
                        crate::arch::imp::enable_interrupts();
                        continue;
                    }
                }

                // Excluded: the BSP (it drives MONOTONIC_TICKS, scan_timed_wakes and the console
                // UART polling, which must stay ~100 Hz), and any core that cannot halt (a Goldmont+
                // sti-spin core gains nothing from a slower timer, so its behaviour is untouched).
                let slow_idle = cid != 0 && crate::arch::imp::interrupts::idle_can_halt();
                if slow_idle {
                    crate::arch::imp::boot::rearm_idle_timer();
                } else if crate::arch::imp::interrupts::idle_can_halt() {
                    // The BSP is excluded from the SLOW idle tick above (it must keep driving
                    // MONOTONIC_TICKS, scan_timed_wakes and the UART polling at full rate) - but it is
                    // still about to HALT. On a one-shot timer that means halting on a deadline that is
                    // already in flight, and if that deadline was consumed the core never wakes.
                    //
                    // NEVER HALT WITHOUT A FRESHLY ARMED WAKE. This was invisible while services
                    // spin-yielded, because the BSP never actually reached idle; once they started
                    // blocking, the AMD T630 panicked ~5 s after boot with core 0 dark for 3 s - the
                    // liveness watchdog correctly catching exactly the lost-wake it was written for.
                    crate::arch::imp::boot::rearm_quantum_timer();
                }
                // No ready tasks; re-enable interrupts and loop.
                // `wait_for_interrupt` issues only `sti` - no PAUSE, no HLT.
                // On Goldmont+, both are "low-power hints" that allow firmware
                // C-state promotion, power-gating the LAPIC and dropping timer
                // ticks and IPIs.  The compiler_fence above forces a fresh reload
                // of TASK_STATE on every iteration so wakeups from other cores
                // are always visible.
                CORE_IDLE_HALTS.get(cid).0.fetch_add(1, Ordering::Relaxed);
                crate::arch::imp::wait_for_interrupt();
                // Woke - by the slow idle timer, a WAKE_RECEIVER IPI, or a device IRQ. Restore the
                // normal preemption quantum so a task picked on the next iteration is preemptible
                // on schedule instead of running until the ~1 s idle deadline. (A timer wake has
                // already re-armed the quantum inside the ISR; this covers the IPI/IRQ wake, and
                // is harmlessly idempotent.)
                if slow_idle {
                    crate::arch::imp::boot::rearm_quantum_timer();
                }
            }
        }
    }
}

/// # Safety
/// Must only be called from the timer ISR with interrupts disabled (IF=0).
/// The interrupted RIP/CS/RSP are passed from `timer_isr_stub` via rdi/rsi/rdx;
/// they are unused now that the ring-3 bring-up diagnostics are removed.
#[no_mangle]
pub extern "C" fn timer_tick_from_irq(_interrupted_rip: u64, _interrupted_cs: u64, _interrupted_rsp: u64) {
    // EVIDENCE FIRST, before any handling. The liveness watchdog's whole diagnostic value rests on
    // being able to say whether a dark core is still TAKING interrupts (its handler is being skipped)
    // or has stopped receiving them (its timer died) - and it can only say that if the count is
    // stamped on arrival rather than on completion. A no-op on arches that count every IRQ in their
    // own dispatcher; on x86 there is no such funnel, so the timer path stamps it here (vector 32).
    crate::arch::imp::note_irq(32);
    let cid = current_core_id();
    // Is this the core's periodic timer, or another entry that only reschedules (backlog/90 D12)? Taken
    // here, once, so a mark never outlives the entry it was set for.
    let a_tick = !(ENTRY_NOT_A_TICK.initialised() && ENTRY_NOT_A_TICK.get(cid).swap(false, Ordering::Relaxed));
    // Re-entry proves the previous switch completed: this core is off whatever it was
    // leaving, so release that claim. See `CORE_LEAVING`.
    core_finished_leaving(cid);
    // A11-1: EVERY core checks the panic flag, on the tick every core takes.
    //
    // The A10-1 fix put this check in `uart_rx_poll`, whose only caller is the `cid == 0` branch
    // below - so a panic parked the panicking core and core 0, and the remaining APs kept scheduling
    // until the liveness watchdog fired ~10 s later and reported a WEDGE, which is not what happened.
    // The doc comment on `halt_all_cores` asserted a mechanism that did not exist.
    //
    // Seventh instance this cycle of a guard whose trigger cannot occur in the failing case, and the
    // worst placed: §19 and §6.2 require a panic to stop the MACHINE, and a kernel that keeps
    // scheduling after one is the silent-corruption case those sections exist to forbid.
    //
    // Cheap: one relaxed load per core per tick, on a path that already runs.
    crate::arch::imp::panic_halt_check();
    // A core whose id matches no ready core is running as core 0; say so, once (backlog/90 D28).
    crate::smp::core::check_this_core_known();
    // Free any deferred kstack from a prior self-kill on this core.
    // RSP is now on the current task's kstack, not the dead task's, so
    // freeing the pending kstack is safe.  IF=0 (interrupt gate).
    drain_pending_kstack(cid);
    // SAFETY: IF=0 throughout (interrupt gate clears IF on entry).
    unsafe {
        crate::arch::imp::boot::apic_send_eoi();

        // TSC-Deadline mode is one-shot: re-arm immediately after EOI.
        // In periodic mode this is a no-op (TSC_DEADLINE_MODE stays false).
        // SAFETY: IF=0; ring-0; TSC_DEADLINE_MODE=true implies TSC-Deadline
        // was verified at init_local_apic time and TSC_TICKS_PER_QUANTUM > 0.
        // Only on a real tick: re-arming on a wake would push this core's next tick back (D12).
        if a_tick && crate::arch::imp::boot::TSC_DEADLINE_MODE.load(Ordering::Relaxed) {
            crate::arch::imp::boot::rearm_tsc_deadline();
        }

        // Poll the console UART's RX on every core-0 timer tick. The idle branch
        // can't be relied on when core 0 always has ready tasks. On x86, COM1
        // polling replaces IRQ 4 (fully masked by PIC). (COM2, the control channel,
        // is no longer polled here: the `control` service reads it through
        // `InspectKernel` query 21.)
        if cid == 0 {
            // H1: surface any IOMMU translation fault - a confined device's DMA blocked outside its
            // granted arena (§6.4). Cheap when quiet (a head/tail compare). This is ISOLATION
            // reporting, so it runs on its own here rather than inside the COM2 control channel it
            // used to share a function with (C1-6).
            crate::arch::imp::iommu::drain_event_log();
            crate::arch::imp::uart_rx_poll();
            // Advance the BSP tick clock + wake any task whose recv_timeout deadline elapsed
            // (§12 timed-wait). BSP-driven because the BSP ticks reliably while APs idle; the
            // wake is tick-clocked so it's valid cross-core. See scan_timed_wakes. Only on a real tick: a
            // wake or sub-tick entry is not 10 ms of time (backlog/90 D12).
            if a_tick {
                scan_timed_wakes();
                // An interrupt notification skipped or dropped under queue pressure is owed, not lost:
                // send it now if its queue has room (backlog/90 D18).
                crate::interrupt::route::retry_missed();
                // What the send path recorded rather than printed under its locks (backlog/90 D28).
                crate::ipc::routing::say_deferred();
            }
            #[cfg(feature = "wake-trace")]
            wake_trace::maybe_report(monotonic_ticks());
        }

        let prev = CORE_CURRENT.get(cid).load(Ordering::Relaxed);

        // Accumulate CPU utilisation counters.
        CORE_TOTAL_TICKS.get(cid).0.fetch_add(1, Ordering::Relaxed);

        // LIVENESS WATCHDOG (invariant 12 / §26.7 - the constitutionally-complete answer to the silent
        // Wyse wedge). Stamp this core's progress, then check every OTHER core: a core that has made no
        // forward progress for far longer than a quantum has STOPPED - for ANY reason (a stuck IF=0
        // loop, a lost/never-re-armed TSC-Deadline when the Goldmont+ APIC power-gates, a wait nothing
        // wakes). Rather than let the machine freeze silently, the first core to notice PANICS LOUDLY,
        // naming the stalled core, how long it has been dark, and what it was running. The kernel is the
        // last-resort recovery anchor (§6.3): if it stalls silently nothing recovers it, so it must at
        // minimum fail loud. Armed only once the TSC quantum is calibrated (real hardware, TSC-Deadline
        // mode); QEMU's periodic tick has no calibrated rate (0), so it is skipped - and a normal
        // critical section is milliseconds, so the ~3 s deadline cannot false-fire.
        let now = stamp_progress(cid);
        // What this core had taken at this stamp, so a panic can say what came AFTER it (see
        // `CORE_IRQS_AT_STAMP`). Two relaxed stores per tick; the reader is a panic.
        let (irqs_now, _) = crate::arch::imp::core_irq_debug(cid as u32);
        CORE_IRQS_AT_STAMP.get(cid).0.store(irqs_now as u64, Ordering::Relaxed);
        CORE_HALTS_AT_STAMP.get(cid).0.store(CORE_IDLE_HALTS.get(cid).0.load(Ordering::Relaxed), Ordering::Relaxed);
        // The deadline comes from the ARCH, in the same units as `read_cycle_counter`, because the two
        // must agree and only the arch knows both. It used to be derived here from
        // `tsc_ticks_per_quantum() * 300`, which silently disabled the whole watchdog on any arch whose
        // quantum figure is a stub - and arm32's is `0`. So the Pi 2 ran with NO liveness defence at all:
        // a chaos run wedged the machine for 20-30 s at a time and then permanently, and the machine that
        // is supposed to fail LOUD (invariant 12) went silent instead, which is what made it
        // undiagnosable. `0` still means "this arch cannot say" and still disables the check - but that
        // is now a deliberate per-arch answer rather than a side effect of an unrelated constant.
        let deadline = crate::arch::imp::liveness_deadline_cycles();
        // Every core that IS ready, by id: a count is not an id range, so `0..ready_count()` skipped a
        // ready core above a gap and looked at a dead one inside it (backlog/90 D17).
        let ncores = crate::smp::percpu::num_cores();
        // SAY whether the watchdog is on, once, the first time it arms. A safety net that is silently
        // absent is worse than one that is absent loudly: arm32 ran without this check for the whole
        // port and nothing ever said so, which is exactly how a wedge came to be undiagnosable. One line
        // at boot makes "is the machine currently defended, and by what margin?" answerable from the log
        // rather than from reading the source (§26.4).
        if deadline > 0 && !LIVENESS_ARMED.swap(true, Ordering::Relaxed) {
            crate::kprintln!("kernel: liveness watchdog ARMED - a core dark for {} counter ticks panics", deadline);
        }
        if deadline > 0 {
            let away_until = LIVENESS_AWAY_UNTIL.load(Ordering::Relaxed);
            for other in 0..ncores {
                if other == cid || !crate::smp::core::is_ready(other as u32) { continue; }
                let last = CORE_LAST_TICK_TSC.get(other).0.load(Ordering::Relaxed);
                // Saturating: if now < last (small cross-core TSC skew, or it stamped a hair ago)
                // this reads 0, never a spurious huge delta - so skew cannot false-fire the panic.
                let dark = crate::clock::silent_for(now, last, away_until);
                if last != 0 && dark > deadline {
                    let stuck_task = CORE_CURRENT.get(other).load(Ordering::Relaxed);
                    // Report the overrun as a MULTIPLE of the deadline rather than in quanta: the
                    // quantum figure is precisely what is unavailable on some arches, and a panic message
                    // must not depend on the thing whose absence disabled this check in the first place.
                    // The IRQ tally is what tells a reader WHICH wedge this is: a frozen count
                    // means the core is not taking interrupts at all, a climbing one means it is and
                    // the tick inside the handler is being skipped. Same symptom, opposite causes.
                    // One since-boot reading shows neither - frozen and climbing need two - which is why
                    // the panic now prints the count since the core's last stamp (`CORE_IRQS_AT_STAMP`).
                    let (irqs, last_src) = crate::arch::imp::core_irq_debug(other as u32);
                    // SINCE THE LAST STAMP, which is the reading that separates the two causes; the
                    // since-boot total above cannot (see `CORE_IRQS_AT_STAMP`). The count is a u32
                    // on every arch, so the difference is taken in u32 and survives a wrap.
                    let irqs_at = CORE_IRQS_AT_STAMP.get(other).0.load(Ordering::Relaxed) as u32;
                    let irqs_since = irqs.wrapping_sub(irqs_at);
                    let halts_since = CORE_IDLE_HALTS.get(other).0.load(Ordering::Relaxed)
                        .wrapping_sub(CORE_HALTS_AT_STAMP.get(other).0.load(Ordering::Relaxed));
                    // SAY "IDLE" WHEN IT WAS IDLE. `CORE_CURRENT` holds `IDLE` (== MAX_TASKS) when a
                    // core has nothing to run, and printing that as "last running task slot 224" sent
                    // a reader hunting a task that does not exist - 224 is not a slot, it is the
                    // sentinel meaning there was no task. The two cases want opposite investigations:
                    // a real slot points at a service that stopped yielding, `idle` points at the
                    // core's own wakeup path.
                    let what = if stuck_task == IDLE { "IDLE (no task)" } else { "task slot" };
                    let slot_num = if stuck_task == IDLE { 0 } else { stuck_task };
                    // NAME THE TASK. "task slot 2" sends a reader to cross-reference a number
                    // against a boot log they may not still have; the name is the fact they need.
                    let stuck_name = if stuck_task == IDLE { TaskName::empty() } else { task_name(stuck_task) };
                    // ONE REPORTER. A dark core is visible to EVERY neighbour at once and each
                    // independently decides to announce it, so the last two captures printed the
                    // panic twice and the second began mid-line of the first:
                    //
                    //   kernel: hart stages at halt (stage/irqs) -KERNEL PANIC: panicked at ...
                    //
                    // A report that can be interleaved is unreadable exactly when it matters, and on
                    // a wedged machine it is the only report there will be. Losing this exchange
                    // means a neighbour is already saying it; stop rather than talk over it.
                    if WEDGE_PANICKED.swap(true, Ordering::AcqRel) {
                        // Stop here. Not `halt_all_cores` - that is the winner's job and calling it
                        // twice is the interleaving being prevented. A plain spin needs nothing from
                        // the arch seam and costs nothing: this core is inside a trap with interrupts
                        // masked on a machine that is already being taken down.
                        loop {
                            core::hint::spin_loop();
                        }
                    }
                    panic!(
                        "LIVENESS WEDGE: core {} made NO progress for {} counter ticks ({}x the {} \
                         allowed); it was running {} {} '{}'; since its last stamp it has taken {} timer \
                         interrupts and halted {} times in idle ({} timer interrupts since boot, last vector \
                         {:#010x}); detected by core {}. No forward progress = loud stop.",
                        other, dark, dark / deadline, deadline, what, slot_num, stuck_name, irqs_since,
                        halts_since, irqs, last_src, cid
                    );
                }
            }
        }
        // (The per-core "hb:" tick heartbeat that lived here was a diagnostic for the Wyse wedge hunt;
        // removed now that the wedge is fixed and the cross-core LIVENESS WATCHDOG above is the permanent
        // progress defense. It printed every ~2 s forever - idle console spam with no remaining purpose.)
        // The time up to here, so a task that runs for long is counted while it does and not only when it stops.
        charge_time(cid);

        // Not in `run()` yet: nothing to come back to, so no switch. The loop picks whatever is Ready as its
        // first act, so a wake that lands here is not lost. See `CORE_CAN_IDLE`.
        if !CORE_CAN_IDLE.get(cid).load(Ordering::Acquire) { return; }

        // Path C / Phase 6: the supervisor respawn is NO LONGER pinned here. The old code returned
        // (suppressing the switch) so the ~22 ms spawn ran uninterrupted - but that STARVED any Core-0
        // task holding a lock the spawn needed, deadlocking it under load (§22 Test 15). The respawn is
        // now ROUND-ROBINED instead: see the in-progress RESUME block just after the CAS below, plus the
        // preempt via the normal switch when prev == IDLE (the spawn currently running). Its locks are
        // IRQ-safe, so the spawn is only ever preempted BETWEEN holds; a lock-holder gets a quantum and
        // releases, then the spawn resumes and acquires.

        // CAS instead of store: if a cross-core kill wrote Dead between our
        // load and this transition, the CAS fails and Dead is preserved.
        // An unconditional store(Ready) would silently overwrite Dead, causing
        // kill_task_by_slot's CORE_CURRENT spin-wait to never exit.
        if prev < MAX_TASKS && TASK_VALID[prev].load(Ordering::Acquire) {
            let _ = TASK_STATE[prev].compare_exchange(
                TaskState::Running as u8,
                TaskState::Ready as u8,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }

        // Path C / Phase 6 (round-robin respawn): if a supervisor respawn is IN PROGRESS and a TASK is
        // running here, switch it OUT to the scheduler context (CORE_SCHED_CTX) - where the preempted
        // spawn was saved - so the spawn gets THIS quantum and RESUMES. `prev` was set Ready by the CAS
        // above, so it is rescheduled. Combined with the preempt path (when prev == IDLE the spawn is
        // running, and the normal switch below saves it into CORE_SCHED_CTX and runs a ready task), this
        // round-robins the spawn with ready tasks: a lock-holder runs and releases, the spawn resumes and
        // acquires - no pin, no deadlock, no strand. Mirrors the pending switch-to-scheduler-context below.
        if cid == 0 && crate::task::supervisor_respawn_in_progress() && prev < MAX_TASKS {
            // Capture prev's user RSP now (other tasks run before prev is rescheduled, overwriting it).
            if TASK_VALID[prev].load(Ordering::Acquire) && TASK_IS_USER[prev] {
                TASK_USER_RSP[prev] =
                    (*crate::arch::imp::syscall_entry::syscall_slot(cid)).user_rsp;
            }
            let current_ctx: *mut TaskContext = if !TASK_VALID[prev].load(Ordering::Acquire) {
                // prev's slot was released - discard into CORE_DEAD_CTX (never resumed).
                CORE_DEAD_CTX.as_mut_ptr(cid)
            } else {
                TASK_CTX[prev].assume_init_mut() as *mut TaskContext
            };
            core_release_current(cid, IDLE);
            let sched_ctx: *const TaskContext = CORE_SCHED_CTX.as_ptr(cid);
            switch_context(current_ctx, sched_ctx);
            // Resumes here when prev is next scheduled (after the spawn yields its quantum back).
            return;
        }

        let next = match pick_next(cid) {
            Some(i) => i,
            None => {
                // If the current task was killed (state=Dead) and no other task
                // is runnable, switch to the scheduler idle context so that
                // kill_task_by_slot's spin-wait on CORE_CURRENT sees us leave.
                // Without this, the ISR returns to the dead task, CORE_CURRENT
                // never changes, and the spin-wait deadlocks.
                // Check STATE alone (not TASK_VALID): STATE=Dead is the signal, whether
                // or not the slot has been released yet.
                let is_dead = prev < MAX_TASKS
                    && TASK_STATE[prev].load(Ordering::Relaxed) == TaskState::Dead as u8;
                if is_dead {
                    core_release_current(cid, IDLE);
                    // Save into CORE_DEAD_CTX: a Dead task is never resumed, so its
                    // registers need not be kept. CORE_DEAD_CTX is never used as a
                    // load source.
                    let dead_ctx = CORE_DEAD_CTX.as_mut_ptr(cid);
                    let sched_ctx = CORE_SCHED_CTX.as_ptr(cid);
                    switch_context(dead_ctx, sched_ctx);
                    // Unreachable: dead tasks are never rescheduled.
                } else {
                    // Restore Running only if we changed the state to Ready above.
                    // CAS fails if state is Blocked* or Dead, leaving it untouched.
                    if prev < MAX_TASKS && TASK_VALID[prev].load(Ordering::Acquire) {
                        TASK_STATE[prev]
                            .compare_exchange(
                                TaskState::Ready as u8,
                                TaskState::Running as u8,
                                Ordering::Relaxed,
                                Ordering::Relaxed,
                            )
                            .ok();
                    }
                }
                return;
            }
        };

        // Path C / Phase 6: if a supervisor respawn is pending, land Core 0 in the SCHEDULER context
        // (run()'s loop) instead of switching to `next`, so the heavy ~22 ms spawn runs from run()'s
        // loop top with IF=1 - NEVER here in the IF=0 ISR, where it can't take other cores' IPIs and
        // wedged the box under a storm (the architectural proof; see
        // scheduler::run). `next` is left untouched (still Ready), so
        // pick_next re-picks it after the respawn. `prev` was set Ready by the CAS above, so it too is
        // rescheduled. This mirrors the is_dead switch above, but saves `prev` (it is live) so it resumes.
        if cid == 0 && crate::task::supervisor_respawn_pending() {
            if prev >= MAX_TASKS {
                // Already in the scheduler context - just return; run()'s loop top will respawn.
                return;
            }
            // Save prev's user RSP (mirror the normal switch below): other tasks run before prev is
            // rescheduled, overwriting PER_CORE_SYSCALL.user_rsp, so capture it now.
            if TASK_VALID[prev].load(Ordering::Acquire) && TASK_IS_USER[prev] {
                TASK_USER_RSP[prev] =
                    (*crate::arch::imp::syscall_entry::syscall_slot(cid)).user_rsp;
            }
            let current_ctx: *mut TaskContext = if !TASK_VALID[prev].load(Ordering::Acquire) {
                // prev's slot was released - discard into CORE_DEAD_CTX (never resumed).
                CORE_DEAD_CTX.as_mut_ptr(cid)
            } else {
                TASK_CTX[prev].assume_init_mut() as *mut TaskContext
            };
            core_release_current(cid, IDLE);
            let sched_ctx: *const TaskContext = CORE_SCHED_CTX.as_ptr(cid);
            switch_context(current_ctx, sched_ctx);
            // Resumes here when prev is next scheduled (after run()'s loop top did the respawn).
            return;
        }

        if next == prev {
            // CAS: if kill wrote Dead between pick_next and here, preserve Dead.
            // On CAS failure the next timer tick's is_dead branch will switch
            // CORE_CURRENT to IDLE and release the kill spin-wait.
            let _ = TASK_STATE[prev].compare_exchange(
                TaskState::Ready as u8,
                TaskState::Running as u8,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            return;
        }

        // V3 (kernel-audit-2): claim `next` with a CAS (mirror the next==prev path
        // above) so a cross-core kill's Dead is not overwritten; then complete the
        // Dekker handshake with kill_task_by_slot (store Dead; SeqCst fence; load
        // CORE_CURRENT) by publishing CORE_CURRENT, fencing, and re-reading STATE.
        // If a kill won the pick->publish race it may have already freed `next`'s
        // page tables, so `abort_to_sched` re-routes prev to the scheduler context
        // rather than let switch_context load a freed CR3. All accesses SeqCst so
        // the two sides cannot both miss each other's store.
        let mut abort_to_sched = TASK_STATE[next]
            .compare_exchange(
                TaskState::Ready as u8,
                TaskState::Running as u8,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err();
        if !abort_to_sched {
            core_release_current(cid, next);
            core::sync::atomic::fence(Ordering::SeqCst);
            abort_to_sched =
                TASK_STATE[next].load(Ordering::SeqCst) != TaskState::Running as u8
                || !claimed_is_ours(next, cid);
            #[cfg(feature = "claim-abort-test")]
            if prev < MAX_TASKS && claim_abort_force(0, next) { abort_to_sched = true; }
        }
        if abort_to_sched {
            // Leave CORE_CURRENT off `next` so the racing kill's spin-wait proceeds, still claiming `prev`.
            core_abort_claim(cid, prev);
            #[cfg(feature = "claim-abort-test")]
            if prev < MAX_TASKS { claim_abort_report("timer", cid, prev); }
            if prev >= MAX_TASKS {
                // Core was idle (in run()'s loop) - nothing to switch out; return to it.
                return;
            }
            // else: fall through and switch `prev` (set Ready by the CAS at the top
            // of the tick) to the scheduler context via the shared switch below.
        }

        // Save BEFORE prepare_ring3_switch so we capture the value from the last
        // SYSCALL entry for `prev`, not the value prepare_ring3_switch writes for `next`.
        if prev < MAX_TASKS && TASK_VALID[prev].load(Ordering::Acquire) && TASK_IS_USER[prev] {
            TASK_USER_RSP[prev] =
                (*crate::arch::imp::syscall_entry::syscall_slot(cid)).user_rsp;
        }

        // On abort we do not enter `next`; only prepare the ring-3 switch when we
        // are actually switching to it.
        if !abort_to_sched && TASK_IS_USER[next] {
            prepare_ring3_switch(cid, next);
        }

        let current_ctx: *mut TaskContext = if prev >= MAX_TASKS {
            CORE_SCHED_CTX.as_mut_ptr(cid)
        } else if !TASK_VALID[prev].load(Ordering::Acquire) {
            // The slot is no longer valid, which a self-kill no longer causes: it
            // keeps the slot until this core has left it (D10). Saved into
            // CORE_DEAD_CTX so TASK_CTX[prev] is not written. CORE_DEAD_CTX is
            // never resumed.
            CORE_DEAD_CTX.as_mut_ptr(cid)
        } else {
            TASK_CTX[prev].assume_init_mut() as *mut TaskContext
        };

        // Normal path: switch into `next`. Abort path (a kill won the race, or the claim was given back): switch
        // `prev` to the scheduler context instead, where it is rescheduled - never
        // loading `next`'s possibly-freed page table. (prev >= MAX_TASKS already
        // returned above, so current_ctx here is a real task ctx, distinct from the
        // scheduler ctx - never the same-pointer switch the contract forbids.)
        let next_ctx: *const TaskContext = if abort_to_sched {
            CORE_SCHED_CTX.as_ptr(cid)
        } else {
            TASK_CTX[next].assume_init_ref() as *const TaskContext
        };

        if !abort_to_sched { leaving_idle_restore_quantum(prev); }
        switch_context(current_ctx, next_ctx);
    }
}

/// Advisory yield: mark the current task Ready and reschedule.
/// Also called from the IPI handler for cross-core WAKE_RECEIVER (§9.4).
pub fn yield_current() {
    // `kstack-overflow-test`: the 2000th yield recurses on its task's kernel stack until it runs into the
    // guard page, so the double fault that follows is shown to be REPORTED rather than to reset the
    // machine (backlog/90 D20). Test builds only.
    #[cfg(feature = "kstack-overflow-test")]
    {
        static YIELDS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
        if YIELDS.fetch_add(1, Ordering::Relaxed) == 2000 {
            crate::kprintln!("kstack-overflow-test: recursing on this task's kernel stack until it overflows");
            fn deeper(n: u64) -> u64 {
                let pad = core::hint::black_box([n; 64]);
                if n == 0 { pad[1] } else { deeper(n - 1).wrapping_add(pad[2]) }
            }
            let _ = core::hint::black_box(deeper(core::hint::black_box(1_000_000)));
        }
    }
    crate::arch::imp::disable_interrupts();

    let cid = current_core_id();
    // Re-entry proves the previous switch completed: this core is off whatever it was
    // leaving, so release that claim. See `CORE_LEAVING`.
    core_finished_leaving(cid);

    // SAFETY: IF=0.
    unsafe {
        let prev = CORE_CURRENT.get(cid).load(Ordering::Relaxed);

        // Count each scheduler quantum (yield or timer) for CPU utilisation.
        CORE_TOTAL_TICKS.get(cid).0.fetch_add(1, Ordering::Relaxed);
        // A yield IS forward progress - stamp the liveness heartbeat too, so the cross-core watchdog
        // (timer_tick_from_irq) never mistakes a heavily-yielding core (one making progress via syscalls
        // rather than timer preemption) for a stalled one.
        let _ = stamp_progress(cid);
        // The time up to here, so a task that runs for long is counted while it does and not only when it stops.
        charge_time(cid);

        // CAS: preserve Dead if a cross-core kill races with this transition.
        if prev < MAX_TASKS && TASK_VALID[prev].load(Ordering::Acquire) {
            let _ = TASK_STATE[prev].compare_exchange(
                TaskState::Running as u8,
                TaskState::Ready as u8,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }

        let next = match pick_next(cid) {
            Some(i) => i,
            None => {
                // Same Dead-detection as timer_tick_from_irq: if the current task
                // was killed with no other runnable task, switch to the scheduler
                // so kill_task_by_slot's spin-wait can exit.
                // Check STATE alone (not TASK_VALID): STATE=Dead is the signal, whether
                // or not the slot has been released yet.
                let is_dead = prev < MAX_TASKS
                    && TASK_STATE[prev].load(Ordering::Relaxed) == TaskState::Dead as u8;
                if is_dead {
                    core_release_current(cid, IDLE);
                    // Save into CORE_DEAD_CTX: a Dead task is never resumed, so its
                    // registers need not be kept.
                    let dead_ctx = CORE_DEAD_CTX.as_mut_ptr(cid);
                    let sched_ctx = CORE_SCHED_CTX.as_ptr(cid);
                    switch_context(dead_ctx, sched_ctx);
                    // Unreachable: dead tasks are never rescheduled.
                } else {
                    // CAS: don't overwrite Dead if kill raced between is_dead
                    // check and this restore.
                    if prev < MAX_TASKS && TASK_VALID[prev].load(Ordering::Acquire) {
                        TASK_STATE[prev]
                            .compare_exchange(
                                TaskState::Ready as u8,
                                TaskState::Running as u8,
                                Ordering::Relaxed,
                                Ordering::Relaxed,
                            )
                            .ok();
                    }
                    crate::arch::imp::enable_interrupts();
                }
                return;
            }
        };

        // Path C / Phase 6: route a pending supervisor respawn from the YIELD path too, not only the
        // timer ISR (mirror of timer_tick_from_irq's pending block). `poll_supervisor_respawn` runs at
        // run()'s loop top (an IF=1 point); Core 0 reaches it by BLOCKING or via the timer ISR routing.
        // Under `chaos max-carnage` the foreground task never blocks - it paces with `yield_cpu`, whose
        // `yield_current` has its own pick_next+switch and never reaches the run loop - so recovery would
        // hinge SOLELY on the timer ISR, which the storm starves on real hardware (slow tick + long IF=0
        // console writes + IPI/shootdown pressure), draining the live set to 0 with no respawn. Driving
        // the respawn from the storm's own hot path (yield) makes recovery un-starvable: `next`/`prev`
        // stay Ready and are re-picked after the run-loop top runs poll. Zero cost when healthy (one
        // relaxed load). Skipped when already in the scheduler context (prev == IDLE).
        if cid == 0 && prev < MAX_TASKS && crate::task::supervisor_respawn_pending() {
            if TASK_VALID[prev].load(Ordering::Acquire) && TASK_IS_USER[prev] {
                TASK_USER_RSP[prev] =
                    (*crate::arch::imp::syscall_entry::syscall_slot(cid)).user_rsp;
            }
            let current_ctx: *mut TaskContext = if !TASK_VALID[prev].load(Ordering::Acquire) {
                CORE_DEAD_CTX.as_mut_ptr(cid)   // prev's slot was released - discard (never resumed)
            } else {
                TASK_CTX[prev].assume_init_mut() as *mut TaskContext
            };
            core_release_current(cid, IDLE);
            let sched_ctx: *const TaskContext = CORE_SCHED_CTX.as_ptr(cid);
            switch_context(current_ctx, sched_ctx);
            // Resumes here when prev is next scheduled (after run()'s loop top did the respawn).
            return;
        }

        if next == prev {
            // CAS: preserve Dead if kill raced between pick_next and here.
            let _ = TASK_STATE[prev].compare_exchange(
                TaskState::Ready as u8,
                TaskState::Running as u8,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            crate::arch::imp::enable_interrupts();
            return;
        }

        // SEC-1: claim `next` with the Dekker handshake (CAS Ready->Running, publish
        // CORE_CURRENT SeqCst, fence, re-read STATE) - identical to timer_tick_from_irq.
        // If a cross-core kill won the pick->publish race it may have already freed
        // `next`'s page tables, so `abort_to_sched` re-routes prev to the scheduler
        // context rather than let switch_context load a freed CR3. yield/block were the
        // two switch-in sites missing the handshake that run()/timer_tick already carry.
        let mut abort_to_sched = TASK_STATE[next]
            .compare_exchange(
                TaskState::Ready as u8,
                TaskState::Running as u8,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err();
        if !abort_to_sched {
            core_release_current(cid, next);
            core::sync::atomic::fence(Ordering::SeqCst);
            abort_to_sched =
                TASK_STATE[next].load(Ordering::SeqCst) != TaskState::Running as u8
                || !claimed_is_ours(next, cid);
            #[cfg(feature = "claim-abort-test")]
            if prev < MAX_TASKS && claim_abort_force(1, next) { abort_to_sched = true; }
        }
        if abort_to_sched {
            // Leave CORE_CURRENT off `next` so the racing kill's spin-wait proceeds, still claiming `prev`.
            core_abort_claim(cid, prev);
            #[cfg(feature = "claim-abort-test")]
            if prev < MAX_TASKS { claim_abort_report("yield", cid, prev); }
            if prev >= MAX_TASKS {
                // Core was idle - nothing to switch out; return to it.
                crate::arch::imp::enable_interrupts();
                return;
            }
            // else fall through and switch `prev` (set Ready by the CAS above) to the
            // scheduler context via the shared switch below.
        }

        // Save BEFORE prepare_ring3_switch so we capture the value from SYSCALL
        // entry, not the value prepare_ring3_switch is about to write for `next`.
        if prev < MAX_TASKS && TASK_VALID[prev].load(Ordering::Acquire) && TASK_IS_USER[prev] {
            TASK_USER_RSP[prev] =
                (*crate::arch::imp::syscall_entry::syscall_slot(cid)).user_rsp;
        }

        // On abort we do not enter `next`; only prepare the ring-3 switch when actually
        // switching to it.
        if !abort_to_sched && TASK_IS_USER[next] {
            prepare_ring3_switch(cid, next);
        }

        // Save the current execution state.
        // Three cases:
        //   prev >= MAX_TASKS  → scheduler idle context (save to CORE_SCHED_CTX)
        //   TASK_VALID=false   → a released slot (save to CORE_DEAD_CTX, must not
        //                        write TASK_CTX[prev]); a self-kill does not land
        //                        here, since its slot stays valid until this core
        //                        has left it (D10)
        //   live or self-killed task → save to TASK_CTX[prev]
        // Saving a kstack RSP into CORE_SCHED_CTX would corrupt the scheduler's
        // BSP stack pointer, causing a KERNEL PF on the next scheduler resume.
        // CORE_DEAD_CTX is never used as a load source (dead tasks not resumed).
        let current_ctx: *mut TaskContext = if prev >= MAX_TASKS {
            CORE_SCHED_CTX.as_mut_ptr(cid)
        } else if !TASK_VALID[prev].load(Ordering::Acquire) {
            CORE_DEAD_CTX.as_mut_ptr(cid)
        } else {
            TASK_CTX[prev].assume_init_mut() as *mut TaskContext
        };
        // Normal: switch into `next`. Abort (a kill won the race, or the claim was given back): switch `prev` to the
        // scheduler context instead, never loading `next`'s possibly-freed page table.
        let next_ctx: *const TaskContext = if abort_to_sched {
            CORE_SCHED_CTX.as_ptr(cid)
        } else {
            TASK_CTX[next].assume_init_ref() as *const TaskContext
        };

        if !abort_to_sched { leaving_idle_restore_quantum(prev); }
        switch_context(current_ctx, next_ctx);
        crate::arch::imp::enable_interrupts();
    }
}

/// Restore this core's preemption timer when it stops being idle.
///
/// THE IDLE TIMER LEAKED, and it made the whole machine run at 1 Hz. An idle core slows its tick to
/// about a second to save power, and the idle loop restores the 10 ms quantum on the line AFTER its
/// halt returns. But the halt does not always return: the timer interrupt can pick a runnable task
/// and `switch_context` straight from the scheduler context INTO that task, so the idle loop is
/// never resumed and the restore is never reached. The core then runs real work with a ONE SECOND
/// preemption period.
///
/// Everything that followed is that one fact. A Ready task waits up to a second for its turn, so an
/// `fs` write of 17 block round trips took 17 to 19 seconds; the serial log lands on integer-second
/// boundaries because the whole machine advances on that tick; and it is WORSE WHEN THE MACHINE IS
/// QUIET because the slow timer can only be armed by going idle in the first place. The instrumented
/// `Call` reported `0 core halts` across a one-second wait, which is what finally placed it: the core
/// was not asleep and had not lost a wake - it was awake, and simply not preempting.
///
/// So the restore belongs at every point the core leaves idle, not only on the path that happens to
/// return to the idle loop. Idempotent and cheap (one LAPIC write), and a no-op on every arch whose
/// `rearm_*` pair is a stub.
#[inline]
fn leaving_idle_restore_quantum(prev: usize) {
    if prev >= MAX_TASKS {
        crate::arch::imp::boot::rearm_quantum_timer();
    }
}

/// Return the slot index of the currently-running task on this core.
///
/// Returns `IDLE` (== MAX_TASKS) if the scheduler loop is active.
pub fn current_task_slot() -> usize {
    // Before the per-core arenas exist no task has run: `IDLE`, so an early kernel fault's report names
    // no task rather than faulting on the unallocated arena.
    if !CORE_CURRENT.initialised() {
        return IDLE;
    }
    let cid = current_core_id();
    CORE_CURRENT.get(cid).load(Ordering::Relaxed)
}

/// True if the calling task's own slot is Dead - i.e. it just killed itself via the kill syscall. Lets
/// `handle_kill` switch away after a self-kill (the tail `kill_current` already uses) instead of
/// returning into a dead task, whose next syscall would panic "no running task" in block_and_reschedule.
pub fn current_task_is_dead() -> bool {
    TASK_STATE[current_task_slot()].load(Ordering::Acquire) == TaskState::Dead as u8
}

/// True if the current task on this core is actively **Running** (as opposed to blocked, or the core
/// idling with `IDLE`). The ARM timer gate uses this: it must skip preemption only for a task genuinely
/// *executing* a syscall - a task blocked in `recv`/`console_read` has voluntarily yielded, so the tick
/// must still run (to drain input and reschedule the woken task). `IDLE == MAX_TASKS` is out of range,
/// so the bounds check also makes an idling core "not running".
pub fn current_task_is_running() -> bool {
    let slot = current_task_slot();
    slot < MAX_TASKS && TASK_STATE[slot].load(Ordering::Relaxed) == TaskState::Running as u8
}

/// Wake the task at `slot` with the given result code.
///
/// If the task lives on a different core, sends a WAKE_RECEIVER IPI to that
/// core so it exits `hlt` and can reschedule (§8.4, §9.4).
/// Is `slot` blocked in a send right now? For the one waker that must not wake anything else: a sender whose
/// blocked-send record a re-registration removed (`ipc::routing::take_stale_waiters`).
pub fn is_blocked_on_send(slot: usize) -> bool {
    slot < MAX_TASKS && TASK_STATE[slot].load(Ordering::Acquire) == TaskState::BlockedOnSend as u8
}

pub fn wake_by_slot(slot: usize, result: i64) {
    // SAFETY: IF=0 from IPC/syscall path.
    unsafe {
        if slot < MAX_TASKS && TASK_VALID[slot].load(Ordering::Acquire) {
            // Do not revive a task that kill_task_by_slot has already marked Dead.
            let first = TASK_STATE[slot].load(Ordering::Acquire);
            if first == TaskState::Dead as u8 { return; }
            TASK_WAKEUP_ERR[slot].store(result, Ordering::Relaxed);
            // Record the wake BEFORE the state CAS below, and unconditionally - including when the
            // target is already Ready, which is exactly the case the CAS cannot represent. See
            // `TASK_WAKE_PENDING`.
            TASK_WAKE_PENDING[slot].store(true, Ordering::Release);

            // CAS retry loop: transition any non-Dead state → Ready.
            //
            // On real SMP hardware, block_and_reschedule (core A) and
            // wake_by_slot (core B) can race on TASK_STATE[slot]:
            //
            //   Core A loads Running, Core B loads Running.
            //   Core A's CAS(Running→Blocked) wins.
            //   Core B's CAS(Running→Ready) fails - state is now Blocked.
            //
            // Without a retry, Core B silently returns and the task stays
            // Blocked forever (confirmed on real hardware; never observed on
            // QEMU TCG because TCG serialises cores).  The retry loop re-reads
            // the updated state (Blocked) and CAS(Blocked→Ready) succeeds.
            //
            // The loop terminates because: Dead terminates early; Ready
            // terminates as "already woken"; every other state (Running,
            // BlockedOnRecv, BlockedOnSend) either has its CAS succeed or
            // transitions to Dead/Ready on the next iteration.
            let mut current = first;
            loop {
                if current == TaskState::Dead as u8 { return; }
                if TaskState::from(current) == TaskState::Ready { break; }
                match TASK_STATE[slot].compare_exchange(
                    current,
                    TaskState::Ready as u8,
                    Ordering::Release,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        break;
                    }
                    Err(new) => {
                        current = new;
                        core::hint::spin_loop();
                    }
                }
            }

            let task_core = TASK_CORE[slot].load(Ordering::Relaxed) as usize;
            let my_core   = current_core_id();

            if task_core != my_core {
                // Cross-core wakeup: the target core's pick_next may be deep into
                // its RR scan and far from `slot`.  Set the hint so pick_next
                // returns `slot` on the very next call, ahead of the RR scan.
                // Same-core wakeups do NOT set the hint: the RR scan will reach
                // the just-readied slot naturally within a few picks, and setting
                // the hint for same-core tasks (e.g. BP1's 6↔7 loop) would cause
                // pick_next to always bypass the scan and return the most recently
                // woken same-core task, starving all other slots indefinitely.
                //
                // CAS instead of store: only install hint when no hint is pending.
                // If a different slot's hint is already set (e.g. hint=8 for
                // BP2-sender when pong tries to overwrite with hint=5 for ping),
                // leave the existing hint alone.  This slot is already Ready (CAS
                // above); if the hint fires for the other slot first, the RR scan
                // on the immediately-following pick_next call will find this slot
                // (it starts from RR_SLOT which hint-fires advance past the hinted
                // slot, keeping the scan pointer near this slot's index).
                CORE_WAKE_HINT.get(task_core)
                    .compare_exchange(MAX_TASKS, slot, Ordering::Release, Ordering::Relaxed)
                    .ok();
                #[cfg(feature = "wake-trace")]
                wake_trace::note_send(task_core, slot,
                    first != TaskState::Ready as u8 && first != TaskState::Running as u8);
                // APIC is initialised; task_core is a ready core (outer unsafe).
                crate::smp::ipi::send_ipi(
                    task_core as u32,
                    crate::smp::ipi::vectors::WAKE_RECEIVER,
                );
            }
        }
    }
}

/// Find the slot of a live task by name. Returns `None` if not found or dead.
pub fn find_task_by_name(name: &str) -> Option<usize> {
    find_task_by_name_excluding(name, usize::MAX)
}

/// Find a live task named `name` in any slot but `exclude`.
///
/// The exclusion exists for ONE caller: the kill path, asking whether some OTHER instance still
/// answers to the name it is about to unregister. `find_task_by_name` cannot serve there - it returns
/// the FIRST match, the dying task's own slot may still read non-Dead at that point, and it may sit at
/// a lower index than the duplicate being looked for, so the first match can be the caller itself and
/// the duplicate go unseen.
///
/// Written as the general form with `find_task_by_name` delegating to it, rather than as a second
/// function, DELIBERATELY: a separate copy would have needed its own `unsafe` block, and this file's
/// unsafe count is a grandfathered floor (§18.5) that may fall but not rise. A diagnostic does not
/// earn a constitutional amendment. Same single scan, same `unsafe`, one more parameter.
pub fn find_task_by_name_excluding(name: &str, exclude: usize) -> Option<usize> {
    // SAFETY: read-only scan; caller holds no locks.
    unsafe {
        for i in 0..MAX_TASKS {
            if i != exclude
                && TASK_VALID[i].load(Ordering::Acquire)
                && task_name(i) == name
                && TaskState::from(TASK_STATE[i].load(Ordering::Acquire)) != TaskState::Dead
            {
                return Some(i);
            }
        }
    }
    None
}

/// Finish every self-kill this core has left: free its deferred kernel stacks and page-table root, then
/// release its slot.
///
/// Safe to call from timer_tick_from_irq (IF=0, RSP on the current live task's
/// kstack or TSS.rsp0 of the incoming timer frame - either way, NOT on any
/// pending dead kstack) and from the scheduler run() loop (RSP on the per-core
/// BSS scheduler stack).
///
/// Must NOT be called while RSP is on one of the pending kstacks.  This is
/// guaranteed by the self-kill invariant: the window from kill_task_by_slot to
/// yield_current's switch_context runs with IF=0, so the timer cannot fire
/// during that window; after switch_context RSP is on a different stack.
///
/// The whole drain runs with interrupts masked (backlog/90 D8). `run()` calls it with interrupts on, and
/// the timer calls it too, on the same core: a tick between the load of a count or root and its clear
/// drained the same entries a second time, so a stack or root freed by the tick - and perhaps handed out
/// again - was freed once more by `run()`. Masked, the two can never interleave; the mask is a no-op from
/// the timer, which runs with interrupts off, and the drain is bounded by `PENDING_KSTACK_CAP`, one root and one slot.
fn drain_pending_kstack(cid: usize) {
    let was_enabled = crate::arch::imp::local_irq_save();
    #[cfg(feature = "drain-reentry-test")]
    drain_reentry_probe(cid, was_enabled);
    let n = CORE_PENDING_KSTACK_LEN.get(cid).load(Ordering::Relaxed);
    if n != 0 {
        // Clear before processing so a later drain sees an empty queue.
        CORE_PENDING_KSTACK_LEN.get(cid).store(0, Ordering::Relaxed);
        for i in 0..n {
            let kstack = CORE_PENDING_KSTACK.get(cid)[i].load(Ordering::Relaxed);
            // SAFETY: RSP is NOT on this kstack (see above).  kstack is the top
            // of a `KSTACK_SIZE` stack allocated from the kstack pool.
            if kstack != 0 { super::free_kstack(kstack); }
        }
    }

    // Free any deferred PML4 frame from a prior self-kill.  By the time this
    // runs the core has switched to a different CR3, so freeing the old PML4
    // frame no longer risks a concurrent zeroing race (see CORE_PENDING_PML4).
    // AtomicU64 load/store: no unsafe needed here.
    // `pml4-pending-test`: the drain leaves a pending root alone, so every self-kill on a core after
    // the first finds one still there and the kill path's own free of it is exercised (backlog/90 D9). Test only.
    #[cfg(feature = "pml4-pending-test")]
    let pml4_phys = 0u64;
    #[cfg(not(feature = "pml4-pending-test"))]
    let pml4_phys = CORE_PENDING_PML4.get(cid).load(Ordering::Acquire);
    if pml4_phys != 0 {
        CORE_PENDING_PML4.get(cid).store(0, Ordering::Relaxed);
        // SAFETY: pml4_phys was the task's own page-table root; CR3 has since been switched away so no
        // core's page-walker will read from it. Arch-neutral root free (x86: free_frame; ARM: arena L1
        // slot) - the deferred (self-kill) twin of the immediate free in the kill path.
        unsafe {
            crate::arch::imp::page_tables::free_page_table_root(pml4_phys);
        }
    }
    // The slot last, once its stack and root are back: from here a spawn may take it (D10).
    let pending_slot = CORE_PENDING_SLOT.get(cid).swap(IDLE, Ordering::AcqRel);
    if pending_slot < MAX_TASKS {
        release_dead_slot(pending_slot);
    }
    #[cfg(feature = "drain-reentry-test")]
    DRAIN_BUSY.fetch_and(!(1u64 << (cid % 64)), Ordering::Relaxed);
    crate::arch::imp::local_irq_restore(was_enabled);
}

/// Release a dead task's slot to `reserve_task_slot`. Interrupts masked (both callers), so the slot lock
/// cannot be re-entered by the tick.
fn release_dead_slot(slot: usize) {
    task_slot_lock();
    TASK_VALID[slot].store(false, Ordering::Release);
    task_slot_unlock();
}

/// `selfkill-release-test`: say, once, whether a self-killed slot is free for a spawn while this core is
/// still on it (backlog/90 D10). Test builds only.
#[cfg(feature = "selfkill-release-test")]
fn selfkill_release_report(cid: usize, slot: usize) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if CORE_CURRENT.get(cid).load(Ordering::SeqCst) == slot && !SAID.swap(true, Ordering::Relaxed) {
        if TASK_VALID[slot].load(Ordering::Acquire) {
            crate::kprintln!("selfkill-release-test: slot {} stays reserved while core {} is still on it", slot, cid);
        } else {
            crate::kprintln!("selfkill-release-test: slot {} is FREE for a spawn while core {} is still on it", slot, cid);
        }
    }
}

/// `drain-reentry-test`: cores inside `drain_pending_kstack`, one bit each.
#[cfg(feature = "drain-reentry-test")]
static DRAIN_BUSY: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "drain-reentry-test")]
static DRAIN_PROBED: AtomicBool = AtomicBool::new(false);

/// `drain-reentry-test`: say if this drain began inside another on the same core, and once, the first time
/// `run()` drains a pending stack, hold the drain for a hundredth of the watchdog's allowance - several
/// ticks - so a tick that could enter it would (backlog/90 D8). Test builds only.
#[cfg(feature = "drain-reentry-test")]
fn drain_reentry_probe(cid: usize, was_enabled: bool) {
    let bit = 1u64 << (cid % 64);
    if DRAIN_BUSY.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
        crate::kprintln!("drain-reentry-test: the drain was RE-ENTERED on core {} - a stack could be freed twice", cid);
        return;
    }
    if was_enabled
        && CORE_PENDING_KSTACK_LEN.get(cid).load(Ordering::Relaxed) != 0
        && !DRAIN_PROBED.swap(true, Ordering::Relaxed)
    {
        crate::kprintln!("drain-reentry-test: holding a drain on core {} across several ticks", cid);
        let t0 = crate::arch::imp::read_cycle_counter();
        let hold = crate::arch::imp::liveness_deadline_cycles() / 100;
        while crate::arch::imp::read_cycle_counter().wrapping_sub(t0) < hold {
            core::hint::spin_loop();
        }
        crate::kprintln!("drain-reentry-test: the held drain on core {} finished", cid);
    }
}

/// The longest death notice: a name, NUL, `K` and the killer's name (each name at most TASK_NAME_MAX bytes).
const DEATH_NOTE_MAX: usize = 2 * TASK_NAME_MAX + 16;

/// Build the death notice for `name` into `note`, returning its length: the name, a NUL, then how
/// it ended - `K` and the name of the task that called `kill`, `F`, the fault kind and the address
/// (8 bytes LE), or `E` and the status the task gave `Exit` (4 bytes LE). The supervisor reads the name up
/// to the NUL (CLAUDE.md 6.2, amendment 2026-10-11; `E`, 14.5 amendment 2026-10-17).
fn death_note(name: &str, cause: crate::task::Cause, note: &mut [u8; DEATH_NOTE_MAX]) -> usize {
    let nb = name.as_bytes();
    let mut n = nb.len().min(TASK_NAME_MAX);
    note[..n].copy_from_slice(&nb[..n]);
    note[n] = 0;
    n += 1;
    match cause {
        crate::task::Cause::Killed { by } => {
            note[n] = crate::task::death::KILLED;
            n += 1;
            let killer = task_name(by);
            let kb = killer.as_bytes();
            let k = kb.len().min(TASK_NAME_MAX);
            note[n..n + k].copy_from_slice(&kb[..k]);
            n + k
        }
        crate::task::Cause::Fault { kind, addr } => {
            note[n] = crate::task::death::FAULT;
            note[n + 1] = kind;
            note[n + 2..n + 10].copy_from_slice(&addr.to_le_bytes());
            n + 10
        }
        crate::task::Cause::Exited { status } => {
            note[n] = crate::task::death::EXITED;
            note[n + 1..n + 5].copy_from_slice(&status.to_le_bytes());
            n + 5
        }
    }
}

/// Kill a task by slot: mark Dead, kill its endpoint (if any), notify blocked tasks. `cause` is how it
/// ended, said in the death notice when the supervisor watches it (`task::death`).
pub fn kill_task_by_slot(slot: usize, cause: crate::task::Cause) {
    retry_abandoned_kills();
    // Serialize the TASK_VALID check against concurrent kills and spawns.
    // Two cores calling kill_task_by_slot(slot) simultaneously would otherwise
    // both pass the !TASK_VALID guard, both reach free_kstack, and double-free
    // the kernel stack.  The slot can also be claimed by reserve_task_slot between
    // free_kstack and TASK_VALID=false, causing the second
    // killer to free a live kernel stack → KERNEL PF.
    //
    // Fix: hold task_slot_lock while checking TASK_VALID and while atomically
    // claiming the kill (TASK_STATE=Dead).  Release the lock before the long
    // cleanup so spawn on other cores can proceed concurrently.
    //
    // IRQ-safe, as `reserve_task_slot` and `release_task_slot` are: the tick takes this lock too
    // (`release_dead_slot`, from `drain_pending_kstack`), so a tick landing while this core held it would
    // spin on it for ever. Every caller today already runs with interrupts masked - the `Kill` and `Exit`
    // system calls and the user-fault handlers - so the mask is a no-op for them; it makes the lock's
    // safety the lock's own, rather than every future caller's to remember (MISCIS-Lean discovery,
    // 2026-12-07).
    let claimed = crate::smp::without_interrupts(|| {
        task_slot_lock();
        // Lock held; exclusive access to TASK_VALID/TASK_STATE across all cores.
        // All accesses below are atomic loads/stores - no unsafe required.
        {
            if slot >= MAX_TASKS || !TASK_VALID[slot].load(Ordering::Acquire) {
                task_slot_unlock();
                return false;
            }
            let s = TASK_STATE[slot].load(Ordering::Acquire);
            if s == TaskState::Dead as u8 {
                // Another core is already killing this slot - bail.
                task_slot_unlock();
                return false;
            }
            // Atomically claim this kill: set Dead under the lock so no concurrent
            // call can also proceed past this point for the same slot.
            // SeqCst (not Release): this store is one half of the Dekker handshake with
            // the scheduler's pick-then-commit (V3, kernel-audit-2). The scheduler does
            // store(CORE_CURRENT=next, SeqCst); fence; load(STATE, SeqCst); this side
            // does store(STATE=Dead, SeqCst); load(CORE_CURRENT, SeqCst) in the spin
            // below. With all four accesses in the single SeqCst total order, the two
            // sides cannot both miss each other, so a kill can never free a task's page
            // tables while a core is committing a switch into it.
            TASK_STATE[slot].store(TaskState::Dead as u8, Ordering::SeqCst);
        }
        task_slot_unlock();
        true
    });
    if !claimed {
        return;
    }

    // SAFETY: IF=0 or lock-free path; TASK_VALID[slot] and Dead state claimed above.
    unsafe {

        // STOP IT FIRST (backlog/90 D14, the zombie window). A task killed while running on another core
        // went on running user code and making syscalls, with every capability it held, until the stop
        // IPI sent after the whole teardown below - or, where none was sent, its core's next tick. Sent
        // here, straight after the Dead claim, the core leaves it within an IPI's latency, while the
        // teardown is still starting. The later send stays: the wait for the core to let go re-sends.
        {
            let my_core = current_core_id();
            for cid in 0..num_cores() {
                if cid != my_core && core_still_using(cid, slot) {
                    crate::smp::ipi::send_ipi(cid as u32, crate::smp::ipi::vectors::WAKE_RECEIVER);
                }
            }
        }

        // Capture identity before any slot state changes.
        // A copy, held for the whole death path: the slot is freed below and may be reused (D24).
        let task_name_copy = crate::task::scheduler::task_name(slot);
        let task_name: &str = &task_name_copy;
        let task_ep   = ep_from_u64(TASK_ENDPOINT[slot].load(Ordering::Relaxed));

        // If this task was itself blocked in a synchronous CALL, drop its outstanding-call record so
        // that - once this slot is reused - a later death of the endpoint it was awaiting cannot
        // spuriously wake the slot's new occupant with ReplyDead (§8.6 reply-side death-wake).
        crate::ipc::routing::clear_call_await(slot);

        // ...and likewise if it was blocked SENDING (backlog/90 D3): withdraw it, so a dequeue on that
        // endpoint cannot later wake the slot's next occupant.
        crate::ipc::routing::forget_blocked_sender(slot);

        // If this task owned the console foreground (a TUI app like `chaos`), release it so a dead owner
        // cannot leave the system muted forever, and wake any shell parked in a muted blocking read.
        // Unconditional (before the endpoint cleanup) since the owner need not have an endpoint; the
        // if-owner guard is a cheap no-op for the common case of a non-owner death.
        crate::arch::imp::release_console_foreground_if_owner(slot as u32);

        // DEVICE-KEYED STATE FIRST, before anything announces the death or frees an id (backlog/90 D14).
        // The death is published below - the name cleared, the supervisor told - and a fast respawn then
        // installs its OWN confinement and bus mastering. Released after that, as it was, the old
        // instance's teardown cleared the new one's bus master and reverted its DTE to passthrough: a
        // driver that logged "confined" and ran unconfined with its DMA stopped. And an IRQ route is keyed
        // on an endpoint id, so it must go before the id can be handed to someone else.
        let reply_ep = ep_from_u64(TASK_REPLY_ENDPOINT[slot].load(Ordering::Relaxed));
        {
            // DMA quiesce is the cure for the chaos `max-carnage` page-table corruption (the round-4286
            // KERNEL PF): under kill/respawn churn a driver's DMA frames are freed and REUSED (as a page
            // table, say), and the controller's still-live engine - EHCI's periodic schedule, an in-flight
            // AHCI command - scribbles into them. Clearing Bus-Master-Enable before the frame reclaim below
            // stops new DMA, and in-flight transactions drain during the rest of the kill. KEYED ON THE
            // DEVICE THIS TASK WAS GIVEN (`TASK_HW_BDF`, TAKEN so a reused slot cannot inherit it), not on
            // a list of names - a fifth DMA driver died mastering until somebody remembered to add it.
            // `quiesce_device_of` also (H1) reverts the IOMMU DTE and frees the I/O page table for ANY
            // confined device, and skips one another live task still holds (a live handover).
            quiesce_device_of(slot, take_task_hw_bdf(slot));

            // The display likewise. The terminal died, so nothing renders it: hand the screen back to the
            // kernel's floor until the respawned instance takes it (invariant 12) - the task granted the
            // DISPLAY, not whatever is called `console`. Here and not after the death is announced: a fast
            // respawn takes the screen at its own spawn, and a later reclaim took it back from under it.
            // Not while another live task holds it (a live handover's successor).
            if task_hw_kind(slot) == crate::task::kind::FRAMEBUFFER
                && other_live_holder_of_kind(crate::task::kind::FRAMEBUFFER, slot).is_none()
            {
                crate::bootcon::reclaim_on_death();
            }

            // Interrupt routes BY ENDPOINT, not by name: a hardcoded name list missed `dwc2` and every
            // ARM USB restart left its old claim ("IRQ 41 already routed - overwriting"). The routing
            // table maps line -> owning endpoint, so ask it; `unregister_endpoint` also MASKS each line, so
            // a reused id cannot inherit the dead driver's interrupts.
            let mut released = 0;
            if let Some(ep) = task_ep { released += crate::interrupt::route::unregister_endpoint(ep); }
            if let Some(rep) = reply_ep { released += crate::interrupt::route::unregister_endpoint(rep); }
            if released > 0 {
                crate::kprintln!(
                    "kill_task: slot={} '{}' released {} IRQ route(s)", slot, task_name, released);
            }
        }

        // Kill the task's endpoint if it has one.
        // The reply mailbox dies with its task. Reclaiming only the primary is what filled the
        // routing table and panicked the kernel - see `TASK_REPLY_ENDPOINT`.
        if let Some(rep_id) = reply_ep {
            let (rx, tx) = crate::ipc::routing::kill_endpoint(rep_id);
            if let Some(s) = rx { if s != slot { wake_by_slot(s, -7); } }
            if let Some(s) = tx { if s != slot { wake_by_slot(s, -7); } }
            // Every other sender blocked on it (backlog/90 D1: there can be many). Before the id is freed.
            while let Some(s) = crate::ipc::routing::take_blocked_sender(rep_id) {
                if s != slot { wake_by_slot(s, -7); }
            }
            crate::capability::table::mark_dead_resource(
                crate::capability::cap::ResourceId::from(rep_id));
            TASK_REPLY_ENDPOINT[slot].store(0, Ordering::Relaxed);
            // A watched task's mailbox is owed back to its respawn (`routing::MAILBOX_CREDITS`,
            // `backlog/not_required/74`): the reserve would refuse it, and the respawn needs it as much as the boot
            // instance did. `TASK_WATCHED` still holds this task's value - it is only set by a spawn.
            // The supervisor too: the kernel respawns it, so it is not watched, and its respawn needs its
            // mailbox back like any other (the spawn side says the same, `task::spawn`).
            if task_watched(slot) || task_name == "supervisor" {
                crate::ipc::routing::bank_mailbox_credit();
            }
            // RECLAIM THE ID, exactly as the primary endpoint's is reclaimed below. Without this a
            // spawn took TWO ids and a death gave ONE back, so every restart leaked one id and a
            // sustained restart storm marched the counter into the delegated/file-cap band and
            // PANICKED the kernel - which is the one thing nothing above the kernel may cause.
            // Found by BS5 (5000 kill/respawn cycles), which died at ~1744 with
            // "endpoint id space exhausted". The bound existed and was loud; what was missing was
            // the other half of the reclaim it was guarding.
            //
            // Unlike the primary, this id is safe to free RIGHT HERE: the ordering care taken below
            // is about the NAME directory, and a reply endpoint has no name. `kill_endpoint` has
            // already marked its routing entry Dead and bumped its generation, so a reused id is
            // seeded strictly above it and a stale cap still fails (14.2, 7.5).
            crate::ipc::free_endpoint_id(rep_id);
        }

        if let Some(ep_id) = task_ep {
            // Bump generation in routing table and wake any blocked tasks.
            let (rx_slot, tx_slot) = crate::ipc::routing::kill_endpoint(ep_id);
            // Skip waking `slot` itself: the killed task's rx/tx slot is often
            // its own slot (the task was blocked on recv of its own endpoint).
            // Calling wake_by_slot(slot, -7) would overwrite the Dead state with
            // Ready, causing the scheduler to re-animate the dying task with its
            // freed page tables - the root cause of the use-after-free cascade.
            if let Some(s) = rx_slot { if s != slot { wake_by_slot(s, -7); } }
            if let Some(s) = tx_slot { if s != slot { wake_by_slot(s, -7); } }
            // Every other blocked sender, oldest first (backlog/90 D1: there can be many now).
            while let Some(s) = crate::ipc::routing::take_blocked_sender(ep_id) {
                if s != slot { wake_by_slot(s, -7); }
            }

            // Reply-side death-wake (§8.6, Commandment VIII): wake every caller blocked in a
            // synchronous CALL awaiting a reply from this now-dead endpoint, with ReplyDead (-12) -
            // the twin of the blocked-sender EndpointDead wake just above. kill_endpoint has already
            // bumped this endpoint's generation/liveness, so no new caller can register against it;
            // take_call_waiter drains the callers that registered while it was alive, one per loop
            // (bounded by one entry per task). Skip `slot` itself defensively (as rx/tx do).
            while let Some(waiter) = crate::ipc::routing::take_call_waiter(ep_id) {
                if waiter != slot { wake_by_slot(waiter, -12); }
            }

            // Mark resource dead in global cap table so generation check fails.
            let resource_id = crate::capability::cap::ResourceId::from(ep_id);
            crate::capability::table::mark_dead_resource(resource_id);

            // Reclaim every delegated resource this service owned (§7.10). A restartable
            // owner (e.g. `fs`, Phase D) gets a fresh endpoint id on respawn and would never
            // free the old instance's file resources, so without this they orphan in the band
            // and leak its capacity on every restart. Each is marked Dead, so a client's stale
            // file cap fails its next use with EndpointDead - the same signal as any dead owner.
            let reclaimed = crate::capability::delegated::release_owner(ep_id.0);
            if reclaimed > 0 {
                crate::kprintln!("delegated: reclaimed {} resource(s) from dead endpoint {}",
                    reclaimed, ep_id.0);
            }

            // Stop this name resolving to the now-dead endpoint (§14.2), BEFORE freeing the id. The
            // ORDER here is load-bearing. free_endpoint_id makes ep_id reusable, and a fresh instance
            // on another core can immediately alloc it and re-register the SAME name to that id. If we
            // freed first and unregistered second, this dead instance's unregister - which matches only
            // the (now-reused) id - would clear the LIVE new entry, so the name vanishes from the
            // directory and clients get "storage unavailable" though the service is alive (the
            // post-max-carnage bug: the endpoint-id guard alone is NOT enough once ids are reused).
            // Unregistering while the id is still ours, then freeing, means a reused id can never clear
            // the new instance's entry (free is the barrier: nobody can alloc the id until after the
            // unregister). The supervisor's reconcile then sees the name MISSING and respawns the
            // service, instead of adopting a stale dead entry - the original reason this exists
            // (fs/block-driver staying dead after a storm killed them while the supervisor was
            // mid-respawn, their death-notifications lost). Normal restarts are unaffected: the service
            // re-registers on respawn; clients briefly see a lookup miss and retry.
            // WHAT IT DID, not just that it ran. The endpoint-id guard above is what makes a duplicate
            // instance survivable, and until now nothing said whether it was working. On the Pi 2 a
            // `block-driver` that was alive the whole time became unreachable by name after a storm,
            // and the only way to tell whether the guard had been defeated was to infer it from the
            // wreckage minutes later. Now the moment reports itself.
            //
            // Silent in a healthy run: a routine death clears its own entry with nothing else alive
            // under that name, and says nothing.
            let outcome = crate::ipc::names::unregister_endpoint(task_name, ep_id);
            let live_twin = find_task_by_name_excluding(task_name, slot);
            match outcome {
                // THE BUG, caught in the act: the name has just stopped resolving while a live task
                // still answers to it. Every client that reacquires by name now fails, and the service
                // they are failing to reach is running perfectly - which is why the symptom always
                // points at the wrong place.
                crate::ipc::names::UnregisterOutcome::Cleared if live_twin.is_some() => {
                    crate::kprintln!(
                        "ipc::names: '{}' UNREGISTERED by dying endpoint {:?} (slot {}) while slot {} is STILL ALIVE under that name - the name now resolves to NOTHING and clients cannot reach the live instance",
                        task_name, ep_id, slot, live_twin.unwrap());
                }
                // The guard doing its job: a stale duplicate died after a newer instance claimed the
                // name. Reported because it means two instances existed, which is itself a defect
                // worth counting even though this half of it is handled.
                crate::ipc::names::UnregisterOutcome::KeptNewer(current) => {
                    crate::kprintln!(
                        "ipc::names: '{}' kept - dying endpoint {:?} (slot {}) is stale, the name belongs to {:?}",
                        task_name, ep_id, slot, current);
                }
                // EVERY clear, not only the anomalous ones. The anomaly detector above stayed silent
                // through an outage in which `block-driver` was demonstrably alive and its name
                // demonstrably did not resolve - so the mutation that removed it was, by the detector's
                // reckoning, ORDINARY. That is precisely the case with no record.
                //
                // A name directory has three mutations - registered, cleared, evicted - and until all
                // three are on the wire, "the name is gone" is a state with no history. One line per
                // service death is the same order as the `kill_task` line beside it, and the transport
                // now carries the volume without losing anything.
                crate::ipc::names::UnregisterOutcome::Cleared => {
                    crate::name_trace!("ipc::names: '{}' cleared by its own dying endpoint {:?} (slot {})",
                        task_name, ep_id, slot);
                }
                crate::ipc::names::UnregisterOutcome::NotFound => {
                    // Already gone before this death ran. Worth saying: it means something ELSE removed
                    // it, and that something is what an outage would be looking for.
                    crate::kprintln!("ipc::names: '{}' was ALREADY absent when endpoint {:?} (slot {}) died - something else removed it",
                        task_name, ep_id, slot);
                }
            }

            // (The IRQ routes of both endpoints were released at the top of the kill, before any id
            // could be freed - backlog/90 D14.)

            // Reclaim the endpoint id itself for reuse (§14.2). Its routing entry is Dead and its
            // resource generation is bumped, so handing the id out again is safe: the next endpoint to
            // take it is seeded at a strictly higher generation (task::spawn), so a stale cap to this
            // dead endpoint still fails. Without this the id counter only climbs and a sustained
            // restart storm (`chaos max-carnage`) exhausts the [100, DELEGATED_BASE) band and panics.
            crate::ipc::free_endpoint_id(ep_id);
            // And the slot stops naming it. The slot stays valid until the reclaim below - for ever, before
            // an abandoned kill was retried - and `TaskStat` read this as the dead task's endpoint, with the
            // queue depth of whoever took the id next (backlog/90 D14).
            TASK_ENDPOINT[slot].store(0, Ordering::Relaxed);
        }

        // How many death notifications the supervisor never received. A COUNT, not a resource: it
        // only grows, and what it costs is promptness, which the reconcile sweep eventually restores.
        static DEATH_NOTIFY_DROPPED: portable_atomic::AtomicU64 =
            portable_atomic::AtomicU64::new(0);
        /// Deaths that reached no supervisor at all, because its endpoint was gone at that instant.
        static DEATH_NOTIFY_UNHEARD: portable_atomic::AtomicU64 =
            portable_atomic::AtomicU64::new(0);
        use core::sync::atomic::Ordering;

        // RESTART count (the observe RESTARTS column): only the restartable/managed set accrues a
        // restart when it dies + gets respawned. A transient utility the shell re-invokes (observe-*,
        // greet, ...) is never bumped, so it never shows a restart - RESTARTS means "blew up and was
        // recovered", not "legitimately closed". The respawn reads the new count via next_restart_count.
        // WATCHED, NOT NAMED. This was a list of service names (two lists, this and the notification set
        // below, about nineteen names between them), and every service added to the
        // supervisor's roster had to be added here too - `time` and `control` were missed once, and a
        // storm that killed them 41 times showed 0 restarts in `observe`. The SUPERVISOR now says, in the
        // spawn request, which tasks it manages (`SPAWN_FLAG_WATCHED`), so the kernel holds no roster and
        // cannot disagree with one. The supervisor itself is the one name the kernel knows, because the
        // kernel spawns and respawns it.
        if task_watched(slot) || task_name == "supervisor"
        {
            bump_name_restart(task_name);
        }

        // Restartable-service death notification. These are restartable userspace services (not
        // trusted root): when one dies, notify the supervisor over its death-notification endpoint so
        // it respawns the service IMMEDIATELY - its own death, not only a lucky supervisor respawn.
        // The set is every task spawned `SPAWN_FLAG_WATCHED` - the supervisor's `MANAGED` roster - and
        // the kernel names none of them. It was once a named set (`fs`, `block-driver`, `shell`, the USB
        // drivers, `events`), and a driver missing from it stayed dead after a storm until a lucky
        // supervisor respawn. `fs` re-mounts via its journal (Phase C); clients reacquire by name via the
        // kernel directory (§14.3). "Nothing escapes" - every service recovers; the kernel is the only
        // unkillable thing. Gated to WATCHED tasks so ordinary probe/app churn never floods the supervisor.
        // `enqueue_from_interrupt` is the kernel→endpoint path (no cap needed); wake the supervisor.
        // (The two notes below are history from when this was a list of names; they are why it is not.)
        // C5-1: `dwc2` was MISSING from this set, and it is the ARM32 USB host - storage, keyboard and
        // networking all ride on it. It was spawned and never watched, so its death took all three down
        // until reboot: a service made special by omission rather than by decision, which is the version
        // of that violation nobody argues for and everybody ships.
        // `time` and `control` were MISSING here for exactly as long as they existed - the same
        // omission as `dwc2` above, committed in the same session that wrote the comment warning about
        // it. Hardware showed it plainly: a 100-round storm killed `time` 41 times and `control` 47,
        // and not one line said "died, restarting". They came back only when the supervisor's periodic
        // reconcile noticed ("missed death notification"), so between the kill and that sweep the wall
        // clock and the operator channel were simply gone - and `observe` reported ZERO restarts for
        // both, because the counter tracks the notification path. A service that recovers by luck reads
        // as a service that never fell over.
        //
        // The rule is now one fact in one place: the supervisor marks what it manages WATCHED, and
        // `V-managed-watched` checks that chain. Two lists describing one fact is the shape that caused
        // this, and it was the third time (ARM_SERVICES vs arm_built was the second).
        // Reported to the supervisor because the supervisor ASKED, at spawn, to hear of this task's death -
        // not because its name is on a list here. See the restart counter above.
        //
        // HOW IT ENDED rides the same notice, after the name and a NUL: `K` and the name of the task that
        // called `kill`, or `F`, the fault kind and the address (8 bytes LE). The supervisor reads the
        // name up to the NUL, as it always read the whole notice (CLAUDE.md 6.2, amendment 2026-10-11).
        if task_watched(slot) {
            let mut note = [0u8; DEATH_NOTE_MAX];
            let n = death_note(task_name, cause, &mut note);
            if let (Some(sup_ep), Ok(msg)) = (
                crate::ipc::names::lookup("supervisor"),
                crate::ipc::message::Message::new(&note[..n]),
            ) {
                match crate::ipc::routing::enqueue_from_interrupt(sup_ep, &msg) {
                    crate::ipc::routing::Enqueue::Woke(sup_slot) => wake_by_slot(sup_slot, 0),
                    crate::ipc::routing::Enqueue::Queued => {}
                    // THE SUPERVISOR WAS NOT THERE TO HEAR IT. Its endpoint is dead or unregistered -
                    // it is itself dead-and-respawning, which `chaos` causes constantly - so the
                    // notification is lost and the service comes back only on the reconcile sweep.
                    //
                    // This, not a full queue, is what actually happens: a run that produced 144 of
                    // these produced ZERO full queues. The first version of this code reported only
                    // the full-queue case and stayed silent on this one, which is the case that occurs.
                    crate::ipc::routing::Enqueue::NoEndpoint => {
                        let n = DEATH_NOTIFY_UNHEARD.fetch_add(1, Ordering::Relaxed) + 1;
                        if n == 1 || n % 64 == 0 {
                            crate::kprintln!(
                                "kernel: death of '{}' UNHEARD - the supervisor endpoint is gone ({} so far); the reconcile sweep will respawn it, not promptly",
                                task_name, n);
                        }
                    }
                    // THE ONE MESSAGE THAT SAYS A SERVICE DIED, DISCARDED. The supervisor's queue is
                    // 16 deep and a storm can fill it, so this will happen - the kernel must not block
                    // on a userspace queue. What it must not do is stay quiet: the service comes back
                    // only when the periodic reconcile sweep notices, tens of seconds later, and
                    // without this line that delay has no stated cause.
                    //
                    // Rate-limited to the first and then every 64th, because a storm that drops one
                    // notification drops many, and a per-drop line would flood the very channel the
                    // warning has to be read on.
                    crate::ipc::routing::Enqueue::QueueFull => {
                        let n = DEATH_NOTIFY_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
                        if n == 1 || n % 64 == 0 {
                            crate::kprintln!(
                                "kernel: death notification for '{}' DROPPED - supervisor queue full ({} so far); it will be respawned by the reconcile sweep, not promptly",
                                task_name, n);
                        }
                    }
                }
            }
        }

        // Path C / Phase 6: the supervisor is restartable - the KERNEL is its recovery anchor (the
        // one thing that cannot die, §3.7). Flag a respawn for `poll_supervisor_respawn` at the Core-0
        // scheduler loop top (NOT inline: we are mid-teardown of this very task). The new instance re-registers its
        // endpoint in `ipc::names`, so death notifications re-point to it automatically, and it
        // reconciles live services on boot. (§6.2 amended - supervisor death is no longer a panic.)
        if task_name == "supervisor" {
            crate::kprintln!("kernel: supervisor died");
            crate::task::flag_supervisor_respawn();
        }

        // (The dying task's device was quiesced at the top of the kill, before its death was published -
        // backlog/90 D14. The frame reclaim below still runs after it, which is the order max-carnage needs.)

        // SMP safety: spin until no other core has CORE_CURRENT[c] == slot.
        //
        // A core may have selected this slot from pick_next (observing STATE=Ready)
        // before our STATE=Dead store propagated.  That core has set
        // CORE_CURRENT[c]=slot and is about to call switch_context, loading this
        // task's cr3.  We must not free the page-table frames until that core has
        // moved on (CORE_CURRENT[c] changes to a different task), because after
        // switch_context the core is in kernel mode with the shared higher-half
        // mappings - it will load the new cr3 next, and kernel code does not
        // touch user-half frames.  Bounded by one preemption quantum (~10 ms).
        //
        // We skip the calling core: either it holds a different slot (the common
        // cross-core kill path), or this is kill_current where the caller switches
        // away immediately after returning - in both cases the skip is safe.
        //
        // Send a WAKE_RECEIVER IPI to any core currently running the dead task so
        // it immediately calls yield_current → detects Dead → switches to the
        // scheduler, allowing the spin-wait below to exit before the next timer
        // tick (otherwise we spin up to one full 10 ms quantum).  The IPI is sent
        // after STATE=Dead is visible (SeqCst fence above), so the receiving core
        // will observe the Dead state in its yield_current Dead-detection branch.
        {
            let my_core = current_core_id();
            for cid in 0..num_cores() {
                if cid != my_core && core_still_using(cid, slot) {
                    // cid is a valid core index (loop bound); APIC mapped (outer unsafe).
                    crate::smp::ipi::send_ipi(
                        cid as u32,
                        crate::smp::ipi::vectors::WAKE_RECEIVER,
                    );
                }
            }
        }
        {
            let my_core = current_core_id();
            for cid in 0..num_cores() {
                if cid == my_core { continue; }
                // BOUNDED, AND IT NAMES THE BLOCKER. This was an unbounded spin, which is a 26.6 violation in
                // the one place that can least afford it: the wait runs inside a syscall with interrupts
                // masked, so a core that never releases the slot does not merely delay this kill - it takes
                // this core out too. A capture showed exactly that, and the cost was diagnostic as much as
                // operational: the liveness watchdog then fired against the WAITER, reporting "core 0 made no
                // progress" about a core whose only fault was waiting correctly for one that had already died.
                //
                // A quarter of the liveness deadline, so this fires FIRST and gets to say the useful thing -
                // which core is holding what - rather than leaving the watchdog to blame the wrong one.
                let budget = crate::arch::imp::liveness_deadline_cycles() / 4;
                let mut t0 = crate::arch::imp::read_cycle_counter();
                // The other core's interrupt tally when this window opened. If it MOVES, that core is
                // taking interrupts - it is alive and slow, not stuck - and the right answer is to wait
                // longer, not to declare it wedged. `core_irq_debug` is the same seam member the
                // liveness watchdog reads.
                let (mut irqs_at_window, _) = crate::arch::imp::core_irq_debug(cid as u32);
                // And its OUTPUT tally: a core printing a fault report with interrupts masked moves no
                // interrupt count but is plainly running (`note_output_progress`).
                let mut output_at_window = CORE_OUTPUT.get(cid).0.load(Ordering::Relaxed);
                let mut extensions: u32 = 0;
                let mut spins: u32 = 0;
                // Test-only, decided ONCE per cross-core wait and NOT dependent on the race it
                // probes for - the first placement was inside the loop, behind the very condition
                // QEMU cannot produce, so it never fired.
                #[cfg(feature = "kill-abandon-test")]
                let forced = !ABANDON_PROBE_FIRED.swap(true, Ordering::SeqCst);
                #[cfg(not(feature = "kill-abandon-test"))]
                let forced = false;
                loop {
                    // Compiler + hardware barrier: reload CORE_CURRENT[cid] from
                    // memory on every iteration; do not use a cached register value.
                    // SeqCst load (V3): the other half of the Dekker handshake with
                    // the scheduler's store(CORE_CURRENT=next, SeqCst) - all four
                    // conflicting accesses are SeqCst so the two sides cannot both
                    // miss each other. (The fence is now redundant but harmless.)
                    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                    if !forced && !core_still_using(cid, slot) { break; }

                    // RE-SEND THE WAKE. It used to be sent once, before this loop, and never again: a
                    // core that missed it - or that was not running to take it - was never poked a
                    // second time. Re-poking a merely-slow core costs nothing.
                    spins = spins.wrapping_add(1);
                    if spins % WAKE_RESEND_SPINS == 0 {
                        // SAFETY: cid is a valid core index (loop bound); APIC mapped (outer unsafe).
                        crate::smp::ipi::send_ipi(
                            cid as u32,
                            crate::smp::ipi::vectors::WAKE_RECEIVER,
                        );
                    }

                    if forced || (budget > 0 && crate::arch::imp::read_cycle_counter().wrapping_sub(t0) > budget) {
                        let (irqs_now, last_src) = crate::arch::imp::core_irq_debug(cid as u32);
                        let output_now = CORE_OUTPUT.get(cid).0.load(Ordering::Relaxed);
                        let progressing = irqs_now != irqs_at_window || output_now != output_at_window;
                        if !forced && progressing && extensions < MAX_WAIT_EXTENSIONS {
                            // ALIVE AND SLOW. It has taken interrupts inside this window, so it is
                            // running - it simply has not reached a scheduling point yet. Open a fresh
                            // window rather than condemning it. Bounded by MAX_WAIT_EXTENSIONS so this
                            // cannot become the unbounded spin it replaced (26.6).
                            // SAY SO. A wait that needed extending is the interesting case - it is
                            // the difference between "the race never happened" and "the race happened
                            // and was absorbed", and without this line a clean run cannot distinguish
                            // them. Bounded by MAX_WAIT_EXTENSIONS, and silent whenever the first
                            // window suffices, which is nearly always.
                            crate::kprintln!(
                                "kill: waiting longer for core {} to release slot {} - it IS progressing (irqs {}->{}, output {}->{}), window {} of {}",
                                cid, slot, irqs_at_window, irqs_now, output_at_window, output_now,
                                extensions + 2, MAX_WAIT_EXTENSIONS + 1,
                            );
                            irqs_at_window = irqs_now;
                            output_at_window = output_now;
                            t0 = crate::arch::imp::read_cycle_counter();
                            extensions += 1;
                            continue;
                        }

                        // FAIL THE KILL, NOT THE MACHINE.
                        //
                        // This used to `panic!`, which took the whole machine down because one core
                        // would not let go of one slot - reachable from userspace through an ordinary
                        // supervisor kill, which CLAUDE.md 22 forbids absolutely: nothing above the
                        // kernel may panic the kernel. Reproduced on a Raspberry Pi 4 at chaos round
                        // 943 of 1000 with no host load (backlog/fixed/48).
                        //
                        // So: put the reclaim off and leave the slot un-freed. The task is already
                        // Dead and its endpoints are already torn down, so it cannot run and cannot be
                        // messaged; what waits is only the MEMORY, and only for this one task. The slot
                        // stays VALID, so it shows in `status` until it is given back, and it is marked
                        // in `ABANDONED`: the next kill, or the next pass of any core's scheduler loop,
                        // finishes it once that core has let go (`retry_abandoned_kills`, backlog/90
                        // D14). A kill of it again could not have: it is Dead, and a kill of a Dead slot
                        // returns at once.
                        //
                        // The report says which core, which slot, and - the part the old panic could
                        // not say - whether that core was taking interrupts at all, so a reader can
                        // tell a wedged core from a slow one without re-deriving it.
                        crate::kprintln!(
                            "kill: ABANDONED slot {} - core {} still using it after {} ticks x{} window(s) (CORE_CURRENT={}, CORE_LEAVING={}, its irqs {}->{} last_src={}, output {}->{}). {}. The task is Dead and unreachable; its frames are held and the slot stays visible in `status` until that core lets go, when a later kill or scheduler pass gives them back. The machine continues - a kill that cannot finish fails the kill, not the kernel.",
                            slot, cid, budget, extensions + 1,
                            CORE_CURRENT.get(cid).load(Ordering::SeqCst),
                            CORE_LEAVING.get(cid).0.load(Ordering::SeqCst),
                            irqs_at_window, irqs_now, last_src, output_at_window, output_now,
                            if !progressing {
                                "That core took NO interrupts and wrote no output in the last window, so it is wedged rather than slow"
                            } else {
                                "That core is still taking interrupts or writing output, so it is alive but never reached a scheduling point"
                            },
                        );
                        if !ABANDONED[slot].swap(true, Ordering::AcqRel) {
                            ABANDONED_COUNT.fetch_add(1, Ordering::AcqRel);
                        }
                        return;
                    }
                    core::hint::spin_loop();
                }
            }
        }

        reclaim_dead_slot(slot, task_name);
    }
}

/// The second half of a kill: give back a dead task's frames, page-table root, kernel stack and slot.
/// `kill_task_by_slot` calls it once no other core is running or leaving the task; `retry_abandoned_kills`
/// calls it for a kill whose wait gave up, once that core has let go (backlog/90 D14). Either way the
/// caller owns the slot: it is Dead, its endpoints and ids are gone, and no one else will reclaim it.
fn reclaim_dead_slot(slot: usize, task_name: &str) {
    // Only now: a core still leaving the task could be copying an attachment, and its place must not go to another call until
    // that has stopped (`ipc/attach.rs`).
    crate::ipc::attach::task_gone(slot);
    // SAFETY: the slot is Dead and owned by this caller (above), and no other core is running it or
    // leaving it, so its context, page tables and kernel stack are no one's but this core's to free.
    unsafe {
        // Detect self-kill before reclaim so we can defer the PML4 frame.
        //
        // Self-kill PML4 race (root cause of 6B/8A KERNEL PF):
        //   In the self-kill path this core's CR3 is still the dying task's
        //   PML4.  If we free the PML4 frame here, another core's
        //   PageTable::new() can immediately alloc + write_volatile-zero it.
        //   The hardware page-walker on this core then reads a zeroed PML4 on
        //   any TLB miss (e.g. reading a .rodata format string) → KERNEL PF.
        //
        //   Fix: skip freeing the PML4 frame in the self-kill path; store it
        //   in CORE_PENDING_PML4[my_core] and release it in drain_pending_kstack
        //   (called from the scheduler loop / timer tick) where CR3 has already
        //   been switched to a different page table.
        let my_core = current_core_id();
        let is_self_kill = CORE_CURRENT.get(my_core).load(Ordering::Relaxed) == slot;

        // Reclaim all user-space frames: walk the page table and return each
        // frame to the allocator (§10.5).
        //
        // TLB coherence (§10.5). The spin-wait above guarantees no other core is
        // running this task or still leaving it (`core_still_using`, which reads
        // CORE_CURRENT and CORE_LEAVING). Leaving runs the outgoing switch to
        // the end, and every port's switch invalidates on its own core: x86
        // writes CR3 (no PCID, no global user pages), ARMv7 issues TLBIALL when
        // TTBR0 changes, RISC-V issues sfence.vma after writing satp, and
        // AArch64 flushes on every switch. Idle cores on x86, ARMv7 and RISC-V
        // run on the kernel root, so no core can still walk this space.
        //
        // AArch64 is the exception to that last sentence: an idle core keeps the
        // dead root in TTBR0 and may walk it speculatively, so its
        // `free_page_table_root` invalidates inner-shareable (`tlbi vmalle1is`)
        // before the root goes. No software broadcast exists or is needed; the
        // one that sat in smp/ipi.rs had no caller and was deleted (`backlog/fixed/80`
        // K20). A broadcast here would also be dangerous: a remote core spinning
        // IF=0 cannot acknowledge one, and the caller would spin with it.
        let freed_frames: usize;
        if TASK_IS_USER[slot] {
            let cr3 = TASK_CTX[slot].assume_init_ref().cr3;
            if cr3 != 0 {
                let pml4_phys = cr3 & !0xFFF_u64;
                // SAFETY: cr3 is the task's PML4 set at spawn and immutable
                // until now.  Task is Dead; all other cores have moved past this
                // slot (spin-wait above); no core will load this cr3 hereafter.
                // reclaim_user_frames frees every user frame INLINE except the PML4 root, and
                // returns the count (no fixed buffer - it no longer leaks large allocations).
                let freed = crate::arch::imp::page_tables::reclaim_user_frames(cr3);
                if is_self_kill {
                    // Defer the PML4 frame: our CR3 still points to it, and freeing it now lets
                    // another core zero it (PageTable::new) while we hold that CR3, causing a
                    // TLB-miss → zeroed PML4 → KERNEL PF (see CORE_PENDING_PML4).
                    //
                    // ONE slot per core, so a second self-kill here before the drain OVERWROTE the first
                    // root, which then was never freed: a frame on x86, one of 32 static L1 slots on arm32,
                    // lost until reboot (backlog/90 D9). A second self-kill on this core is proof the core
                    // already switched off the first task - it is running, and dying, on another root - so
                    // the root the swap hands back is no longer loaded here, and no other core loads a dead
                    // task's root after the wait above. Free it now.
                    if pml4_phys != 0 {
                        let prev = CORE_PENDING_PML4.get(my_core).swap(pml4_phys, Ordering::AcqRel);
                        if prev != 0 && prev != pml4_phys {
                            crate::arch::imp::page_tables::free_page_table_root(prev);
                            static SAID: AtomicBool = AtomicBool::new(false);
                            if !SAID.swap(true, Ordering::Relaxed) {
                                crate::kprintln!("kill_task: a second self-kill on core {} before the drain - the first's page-table root freed here, not lost (further ones are not logged)", my_core);
                            }
                        }
                    }
                } else if pml4_phys != 0 {
                    // Not a self-kill: no core is running or leaving this task, so free the page-table
                    // root now (AArch64's free invalidates first, for the idle core that still has it
                    // installed - see the TLB note above). Arch-
                    // neutral: on x86 the root is a general frame (free_frame); on ARM it is an arena L1
                    // slot returned to the arena. Handing an ARM arena L1 to free_frame corrupted the
                    // frame bitmap (the `alloc_frame returned kernel-range frame` panic).
                    crate::arch::imp::page_tables::free_page_table_root(pml4_phys);
                }
                freed_frames = freed;
            } else {
                freed_frames = 0;
            }
        } else {
            freed_frames = 0;
        }
        crate::kprintln!("kill_task: slot={} '{}' freed {} frames", slot, task_name, freed_frames);

        // Kstack free and slot release.
        //
        // Self-kill: RSP is on K_a (page-fault ISR pushed to TSS.RSP0 = K_a).
        // Freeing K_a immediately lets another core alloc K_a for a new task
        // that crashes, pushing its ISR frame to K_a while this core is still
        // executing there - corrupting both stacks (KERNEL PF).
        //
        // Fix: enqueue the kstack pointer, and the slot itself (`CORE_PENDING_SLOT`,
        // backlog/90 D10), for release at the next timer tick or scheduler idle loop,
        // where RSP is on a different stack. The slot was released here until
        // 2026-10-31, and a spawn that took it before this core switched away had
        // the dead task's registers saved over its own context.
        //
        // Context save: the slot stays valid until then, so yield_current saves the
        // dead task's registers into TASK_CTX[slot], which no one else can hold yet,
        // or into CORE_DEAD_CTX when nothing else is runnable.
        //
        // Cross-kill: this core's RSP is on the supervisor's kstack, not K_a.
        // Free immediately and release the slot now.
        if is_self_kill {
            // Self-kill: defer the kstack free and the slot's release.
            if TASK_IS_USER[slot] {
                let kstack = TASK_KERNEL_STACK_TOP[slot].load(Ordering::Relaxed);
                if kstack != 0 {
                    let len = CORE_PENDING_KSTACK_LEN.get(my_core).load(Ordering::Relaxed);
                    if len < PENDING_KSTACK_CAP {
                        CORE_PENDING_KSTACK.get(my_core)[len].store(kstack, Ordering::Relaxed);
                        CORE_PENDING_KSTACK_LEN.get(my_core).store(len + 1, Ordering::Relaxed);
                    } else {
                        // Queue full. This freed `kstack` - the stack this core is STANDING ON, since a
                        // self-kill runs on the dying task's own kernel stack (backlog/90 D9). Every
                        // queued stack, on the other hand, belongs to an EARLIER self-kill on this core,
                        // and the core has switched off each of them to reach this one. So those are
                        // freed, and this one queued in their place.
                        for i in 0..len {
                            let old = CORE_PENDING_KSTACK.get(my_core)[i].load(Ordering::Relaxed);
                            if old != 0 { super::free_kstack(old); }
                        }
                        CORE_PENDING_KSTACK.get(my_core)[0].store(kstack, Ordering::Relaxed);
                        CORE_PENDING_KSTACK_LEN.get(my_core).store(1, Ordering::Relaxed);
                    }
                }
            }
            // Keep the slot until this core is off it (D10): `drain_pending_kstack` releases it, at the next
            // scheduler entry or tick on this core. A slot an EARLIER self-kill here left is released now -
            // the core switched off it to reach this one, as with the stacks above.
            let earlier = CORE_PENDING_SLOT.get(my_core).swap(slot, Ordering::AcqRel);
            if earlier < MAX_TASKS {
                release_dead_slot(earlier);
            }
            #[cfg(feature = "selfkill-release-test")]
            selfkill_release_report(my_core, slot);
            return;
        }

        // Cross-kill: free kstack immediately (RSP is on a different kstack).
        if TASK_IS_USER[slot] {
            // SAFETY: Cross-kill - our RSP is on the supervisor's kstack, not K_a.
            super::free_kstack(TASK_KERNEL_STACK_TOP[slot].load(Ordering::Relaxed));
        }

        // Release the slot under the lock.  Re-store Dead to guard against a
        // concurrent wake_by_slot that may have set state=Ready between the
        // top-of-function store and now.
        task_slot_lock();
        TASK_STATE[slot].store(TaskState::Dead as u8, Ordering::Release);
        TASK_VALID[slot].store(false, Ordering::Release);
        task_slot_unlock();
    }
}

/// Finish each abandoned kill whose core has let go of its slot (`ABANDONED`, backlog/90 D14). Called at
/// the top of every kill and from every core's scheduler loop, where the kill's own reclaim may run - not
/// from the tick, which interrupts whatever is running. One load when nothing is abandoned.
fn retry_abandoned_kills() {
    if ABANDONED_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let was_enabled = crate::arch::imp::local_irq_save();
    for slot in 0..MAX_TASKS {
        if !ABANDONED[slot].load(Ordering::Acquire) {
            continue;
        }
        // Every core, this one too: a Dead slot is never picked again, so once none holds it none will.
        if (0..num_cores()).any(|cid| core_still_using(cid, slot)) {
            continue;
        }
        if !ABANDONED[slot].swap(false, Ordering::AcqRel) {
            continue; // another core is finishing it
        }
        ABANDONED_COUNT.fetch_sub(1, Ordering::AcqRel);
        let name = task_name(slot);
        crate::kprintln!("kill: slot {} '{}' released by its core - finishing its abandoned kill", slot, &*name);
        reclaim_dead_slot(slot, &name);
    }
    crate::arch::imp::local_irq_restore(was_enabled);
}

/// Park the current task: block it indefinitely with no waker. Used by idle
/// services once their work is done - they must
/// not busy-`yield`, which keeps their core off the idle (halt) path and pegs it
/// at 100%. Parking lets the core reach the scheduler idle loop and halt (cool)
/// where ARAT/TSC-Deadline allow it. Reuses block_and_reschedule; nothing wakes a
/// parked task in v1 (the supervisor's death-notification loop is future work).
pub fn park_current() -> i64 {
    block_and_reschedule(TaskState::BlockedOnRecv)
}

/// Block the currently-running task and switch to the next ready task.
///
/// Returns the wakeup result code (0 = success, negative = IpcError).
/// Re-enables interrupts before returning.
///
/// The caller must have already recorded the blocking reason in the routing
/// table (under its spinlock) *before* calling this function. The routing
/// spinlock must be released *before* this call.
pub fn block_and_reschedule(state: TaskState) -> i64 {
    // SAFETY: IF=0 (caller ensures this; double-cli is a no-op).
    unsafe {
        crate::arch::imp::disable_interrupts();

        let cid  = current_core_id();
        // Re-entry proves the previous switch completed: this core is off whatever it was
        // leaving, so release that claim. See `CORE_LEAVING`.
        core_finished_leaving(cid);
        let slot = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        assert!(slot < MAX_TASKS && TASK_VALID[slot].load(Ordering::Acquire),
                "block_and_reschedule: no running task");

        // A wake already arrived - do not block on top of it. See `TASK_WAKE_PENDING` for the race
        // this closes (a preemption between registering as blocked_receiver and blocking here
        // consumes the registration and leaves the CAS below nothing to trip over).
        //
        // RECV ONLY, deliberately. A blocked SENDER is woken because the kernel DELIVERED its
        // message from its blocked-send record (`routing::PENDING`); declining to block would skip that delivery and
        // silently drop the request, turning a latency bug into a lost message. A blocked receiver
        // has no such side effect - its caller loops and re-checks the queue, which is precisely what
        // it should do.
        //
        // Returns 0, never the stored wake result: a stale error from an earlier wake would abort a
        // healthy call. Zero means "something changed, look again", and the re-check discovers the
        // real terminal condition for itself - a dead peer still surfaces as ReplyDead there.
        if state == TaskState::BlockedOnRecv
            && TASK_WAKE_PENDING[slot].swap(false, Ordering::AcqRel)
        {
            crate::arch::imp::enable_interrupts();
            return 0;
        }

        // Atomically transition Running → Blocked.
        //
        // If wake_by_slot already set state to Ready (between the routing-table
        // unlock and here), compare_exchange sees Running→Ready mismatch and
        // fails → we return immediately instead of overwriting Ready with
        // Blocked (lost-wakeup prevention, §8.4).
        //
        // AcqRel on success, Acquire on failure: in both cases we synchronise
        // with wake_by_slot's Release store so TASK_WAKEUP_ERR is visible.
        if TASK_STATE[slot].compare_exchange(
            TaskState::Running as u8,
            state as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ).is_err() {
            // CAS failed: wake_by_slot already set state to Ready (lost-wakeup prevention).
            crate::arch::imp::enable_interrupts();
            return TASK_WAKEUP_ERR[slot].load(Ordering::Relaxed);
        }

        let current_ctx = TASK_CTX[slot].assume_init_mut() as *mut TaskContext;

        // Save user_rsp before switching away: the SYSRETQ exit on resume must
        // load this task's RSP, not the value another task wrote to PER_CORE_SYSCALL.
        if TASK_IS_USER[slot] {
            TASK_USER_RSP[slot] =
                (*crate::arch::imp::syscall_entry::syscall_slot(cid)).user_rsp;
        }

        match pick_next(cid) {
            Some(next) => {
                // SEC-1: Dekker handshake claiming `next` (mirror timer_tick_from_irq)
                // so a cross-core kill that already freed next's page tables makes us
                // switch `slot` to the scheduler context instead of loading a freed CR3.
                let mut abort_to_sched = TASK_STATE[next]
                    .compare_exchange(
                        TaskState::Ready as u8,
                        TaskState::Running as u8,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_err();
                if !abort_to_sched {
                    core_release_current(cid, next);
                    core::sync::atomic::fence(Ordering::SeqCst);
                    abort_to_sched =
                        TASK_STATE[next].load(Ordering::SeqCst) != TaskState::Running as u8
                        || !claimed_is_ours(next, cid);
                    #[cfg(feature = "claim-abort-test")]
                    if claim_abort_force(2, next) { abort_to_sched = true; }
                }
                if abort_to_sched {
                    // A kill won the race or the claim was given back: release its spin-wait (CORE_CURRENT off `next`), still
                    // claiming `slot`, and switch the now-Blocked `slot` to the scheduler context,
                    // exactly as the None branch does - `slot` resumes here when later woken.
                    core_abort_claim(cid, slot);
                    #[cfg(feature = "claim-abort-test")]
                    claim_abort_report("block", cid, slot);
                    let sched = CORE_SCHED_CTX.as_mut_ptr(cid);
                    switch_context(current_ctx, sched);
                } else {
                    if TASK_IS_USER[next] {
                        prepare_ring3_switch(cid, next);
                    }
                    let next_ctx = TASK_CTX[next].assume_init_ref() as *const TaskContext;
                    switch_context(current_ctx, next_ctx);
                }
            }
            None => {
                core_release_current(cid, IDLE);
                let sched = CORE_SCHED_CTX.as_mut_ptr(cid);
                switch_context(current_ctx, sched);
            }
        }

        crate::arch::imp::enable_interrupts();
        TASK_WAKEUP_ERR[slot].load(Ordering::Relaxed)
    }
}

/// Store `msg` as the last received message for the current task.
pub fn store_recv_message(msg: Message) {
    let cid = current_core_id();
    // SAFETY: CORE_CURRENT[cid] and TASK_RECV_BUF are written only by this core's scheduler path.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS {
            TASK_RECV_BUF[cur] = Some(msg);
        }
    }
}

/// Take (consume) the last received message for the current task.
pub fn take_recv_message() -> Option<Message> {
    let cid = current_core_id();
    // SAFETY: CORE_CURRENT[cid] and TASK_RECV_BUF are written only by this core's scheduler path.
    unsafe {
        let cur = CORE_CURRENT.get(cid).load(Ordering::Relaxed);
        if cur < MAX_TASKS {
            TASK_RECV_BUF[cur].take()
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Private helpers.
// ---------------------------------------------------------------------------

/// Is the task this core has just claimed pinned to THIS core? `false` - and the claim given back - when it is
/// not, which is always a bug: a task runs only on the core it was spawned on (9.1), and switching into one
/// pinned elsewhere would run it on two cores at once (backlog/90 D11, `backlog/fixed/95`).
///
/// A slot can be killed, freed and reused between `pick_next` and the claim: the pick is three separate loads,
/// the claim is a CAS on the state alone, and a kill does not wait for a core until that core publishes the
/// slot. Checked AFTER the claim is published and fenced, because only from then on must a kill wait for this
/// core, so the task read here is the task claimed. A claim of a reused slot pinned to this core is a claim of
/// a Ready task this core may run, and passes. A mismatch gives the claim back through `wake_by_slot` (Ready
/// again, or Dead if killed meanwhile, and its own core woken) and the caller aborts the switch as when a kill
/// wins. Said on the first occurrence and every power of two after.
///
/// This guard was in the tree on 2026-10-26 and reverted, because `osdev test shell` then wedged at supervisor
/// respawns 5 times in 7; those wedges were `backlog/49`'s clock-lock deadlock, fixed 2026-10-31.
fn claimed_is_ours(next: usize, cid: usize) -> bool {
    let pinned = TASK_CORE[next].load(Ordering::SeqCst);
    // `stale-claim-test`: the first claim after boot reads as pinned to another core, so the give-back is
    // shown to leave the task runnable (backlog/90 D11). Test builds only.
    #[cfg(feature = "stale-claim-test")]
    let pinned = {
        static FAKED: AtomicBool = AtomicBool::new(false);
        if crate::smp::percpu::num_cores() > 1 && !FAKED.swap(true, Ordering::Relaxed) {
            ((cid + 1) % crate::smp::percpu::num_cores()) as u32
        } else { pinned }
    };
    if pinned == cid as u32 {
        return true;
    }
    wake_by_slot(next, 0);
    static SEEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    let n = SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        crate::kprintln!(
            "sched: core {} claimed slot {}, which is pinned to core {} - claim given back, switch skipped ({} so far)",
            cid, next, pinned, n);
    }
    false
}

/// Round-robin scan for the next Ready task pinned to `core_id`.
///
/// Uses `CORE_RR_SLOT` as a sticky scan pointer that advances *past* the
/// selected slot after each pick.  This guarantees every slot in [0, MAX_TASKS)
/// is visited before the pointer wraps, preventing high-numbered slots from
/// being permanently starved by a dense band of ready tasks at lower indices
/// (§9.1 - no service may monopolise a core; §9.3 - yield is advisory).
///
/// Before the RR scan, checks `CORE_WAKE_HINT`: if a task was just woken by
/// `wake_by_slot` it is returned immediately without scanning, so a recently
/// woken task cannot be starved by the current RR position.
fn pick_next(core_id: usize) -> Option<usize> {
    // Fast path: schedule the just-woken task immediately.
    let hint = CORE_WAKE_HINT.get(core_id).load(Ordering::Acquire);
    if hint < MAX_TASKS {
        // Clear the hint regardless - if the slot turns out not to be
        // schedulable the RR scan below will find something else.
        CORE_WAKE_HINT.get(core_id).store(MAX_TASKS, Ordering::Relaxed);
        // hint < MAX_TASKS; all three are atomic arrays, so no unsafe is needed (TASK_CORE since D24).
        let v = TASK_VALID[hint].load(Ordering::Acquire);
        let s = TASK_STATE[hint].load(Ordering::Acquire);
        let c = TASK_CORE[hint].load(Ordering::Relaxed);
        let ready = v
            && TaskState::from(s) == TaskState::Ready
            && c == core_id as u32;
        if ready {
            // Do NOT advance CORE_RR_SLOT here.
            //
            // Advancing RR from the hint path resets the scan pointer to
            // (hint+1) on every hint fire.  When a frequently-woken slot
            // (e.g. supervisor at slot 1) fires hint repeatedly, RR is
            // continually reset to 2, and any task at a higher slot index
            // is never reached by the RR scan between hint firings.
            //
            // The RR scan path below advances the pointer correctly after
            // each scan-selected pick.  The hint path's sole job is to
            // return the just-woken slot immediately; it must not disturb
            // the scan state.
            return Some(hint);
        }
    }

    let start = CORE_RR_SLOT.get(core_id).load(Ordering::Relaxed);
    for i in 0..MAX_TASKS {
        let idx = (start + i) % MAX_TASKS;
        // Acquire: sees the Ready write from wake_by_slot's Release store.
        // idx < MAX_TASKS; all three are atomic arrays, so no unsafe is needed (TASK_CORE since D24).
        let (v2, s2, c2) = (
            TASK_VALID[idx].load(Ordering::Acquire),
            TASK_STATE[idx].load(Ordering::Acquire),
            TASK_CORE[idx].load(Ordering::Relaxed),
        );
        let ready = v2
            && TaskState::from(s2) == TaskState::Ready
            && c2 == core_id as u32;
        if ready {
            // Advance past the selected slot so the next call starts after it.
            CORE_RR_SLOT.get(core_id).store((idx + 1) % MAX_TASKS, Ordering::Relaxed);
            return Some(idx);
        }
    }
    None
}
