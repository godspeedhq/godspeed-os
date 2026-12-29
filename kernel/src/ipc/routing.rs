// SPDX-License-Identifier: GPL-2.0-only
//! Routing table: EndpointId → (CoreId, Generation, Liveness, Queue) - §8.3.
//!
//! Every `send` syscall consults this table to validate the target endpoint's
//! generation and liveness before touching the queue. The generation here must
//! match the cap generation or the send returns `EndpointDead` (§8.7).
//!
//! SMP note (§7.8): a global spinlock serialises all routing table operations -
//! plain mutual exclusion, the single global lock §7.8 approves for v1 (there is
//! no `RwLock` in the kernel). The lock is never held across a
//! `block_and_reschedule` call.

use core::sync::atomic::{Ordering};
use portable_atomic::AtomicU64;

use crate::capability::generation::Generation;
use crate::ipc::endpoint::EndpointId;
use crate::ipc::message::{IpcError, Message};
use crate::ipc::queue::MessageQueue;
use crate::smp::SpinLock;

// ---------------------------------------------------------------------------
// Entry layout.
// ---------------------------------------------------------------------------

const MAX_ENDPOINTS: usize = 96; // raised from 64; 70 services hold recv endpoints at peak

#[derive(Clone, Copy, PartialEq, Eq)]
enum EndpointLiveness {
    Alive,
    Dead,
}

/// One row of the routing table.
///
/// Derives Copy only so it can be used in the const-initialised static below.
/// Never shallow-copy a live entry.
#[derive(Copy, Clone)]
struct RoutingEntry {
    valid: bool,
    id: EndpointId,
    core_id: u32,
    generation: Generation,
    liveness: EndpointLiveness,
    queue: MessageQueue,
    /// Task-slot of the task blocked on `recv` (waiting for a message).
    blocked_receiver: Option<usize>,
    /// How many tasks are blocked SENDING here (the queue was full). Their messages are in `PENDING`,
    /// one record per task; this count lets a dequeue skip the scan when nobody waits.
    waiting: u16,
    /// The call this endpoint's owner is waiting on, or 0 (CLAUDE.md 8.2, `docs/reply-design.md`). Set by
    /// `begin_call` before the request is sent and cleared by `end_call` on every exit from `Call`, so a
    /// reply is accepted only while the call it answers is still waited for.
    awaited_call: u32,
    /// The number the next `Call` awaiting on this endpoint takes. Never 0, which means "no call". Not
    /// reset on re-registration: a reply cap carries its endpoint's generation, so a reply to a dead
    /// incarnation is refused by the generation check before its number is ever compared.
    next_call: u32,
    /// The REPLY PLACE: room for exactly the one reply the owner's `Call` awaits, outside the queue's 16
    /// (8.5). A task has one call in flight, so one place is enough, and a reply can never be refused
    /// for a mailbox full of other traffic - the loss `docs/reply-design.md` decision 2 closes.
    reply: Message,
    /// Whether `reply` holds one.
    replied: bool,
    /// A message carrying a DELEGATED capability has left the queue or the reply place and its receiver has not finished
    /// installing it (`landed`): for that moment the capability is in neither place, and `in_flight` says so. One
    /// flag, because an endpoint's RECV capability is its one owner's and a task receives one message at a time.
    /// Goes with the endpoint: a dead or re-registered entry is landing nothing.
    landing: bool,
}

impl RoutingEntry {
    const fn empty() -> Self {
        Self {
            valid: false,
            id: EndpointId(0),
            core_id: 0,
            generation: Generation::INITIAL,
            liveness: EndpointLiveness::Alive,
            queue: MessageQueue::new(),
            blocked_receiver: None,
            waiting: 0,
            awaited_call: 0,
            next_call: 0,
            reply: Message::empty(),
            replied: false,
            landing: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Blocked senders (§8.4, §8.6; backlog/90 D1 and D3).
// ---------------------------------------------------------------------------

/// One task's blocked send: the endpoint it waits on, when it started waiting, and its message.
///
/// **Why per TASK, not per endpoint.** Each endpoint used to hold ONE blocked sender and ONE pending
/// message, so a second sender to a full queue overwrote the first: the first's message, and any cap
/// it carried, were destroyed and the first was never woken - a task in `BlockedOnSend` for ever
/// (backlog/90 D1). Any number of tasks may wait on one endpoint, but a task waits in at most ONE send,
/// so one record per task is the exact bound: `MAX_TASKS` records hold every possible waiter.
///
/// **The contract is unchanged.** A sender whose queue was full is woken with 0 when its message has
/// been moved INTO the queue - delivered, not "try again" - and with `EndpointDead` if the endpoint
/// dies first. Waiters are served oldest first (`seq`), so order among blocked senders is exact FIFO.
#[derive(Copy, Clone)]
struct PendingSend {
    /// The endpoint id this task is blocked sending to; 0 means it is not blocked (no endpoint is 0).
    ep: u64,
    /// When it began waiting, from `PendingSends::next_seq`; the smallest is served first.
    seq: u64,
    msg: Option<Message>,
}

struct PendingSends {
    by_task: [PendingSend; crate::task::scheduler::MAX_TASKS],
    next_seq: u64,
    /// Senders whose record `clear_waiters_for` removed when their endpoint id was registered again: their
    /// wake is owed, with `EndpointDead`, and handed to the spawn path by `take_stale_waiters` (this file never
    /// wakes a task itself). Zero is "none owed".
    stale: [bool; crate::task::scheduler::MAX_TASKS],
}

// Taken ONLY while `TABLE` is held, so the two can never be taken in the other order. Zero is a valid
// value (`ep` 0 = not blocked, `msg` None, as `TABLE`'s own zeroed `Option<Message>` slots rely on).
#[link_section = ".bss"]
static PENDING: SpinLock<PendingSends> = SpinLock::ZEROED;

/// Blocked sends dropped because their sender died while waiting (D3). Never accepted - the send had
/// not returned - so not a delivery lost, but counted and said, never silent.
static SENDS_ABANDONED: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);

/// Record `slot` as blocked sending `msg` to `table[idx]` (TABLE held).
///
/// The two cannot-happen cases below are RECORDED here and said later by `say_deferred`, on core 0's
/// tick: this runs under `TABLE` and `PENDING`, on the full-queue path of every send, and a serial line
/// printed here holds both for as long as the line takes (backlog/90 D28; the rule is stated in
/// `try_register_optional`: never print while holding the routing table).
fn block_sender(entry: &mut RoutingEntry, slot: usize, msg: &Message) {
    let mut p = PENDING.lock();
    if slot >= p.by_task.len() {
        DEFERRED_PAST_MAX.store(slot as u64 + 1, Ordering::Relaxed);
        DEFERRED_COUNT.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if p.by_task[slot].ep != 0 {
        // A task waits in one send at a time, and its death clears its record (`forget_blocked_sender`),
        // so this means a record outlived its task. Said (later); the stale record is replaced, and the
        // endpoint it named copes with a count that finds no record (`take_oldest`).
        DEFERRED_REPLACED.store(((slot as u64) << 32) | p.by_task[slot].ep as u64, Ordering::Relaxed);
        DEFERRED_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    // `routing-anomaly-test`: the first blocked send records a replaced record that did not happen, so
    // the tick is shown to say it - outside the locks this runs under (backlog/90 D28).
    #[cfg(feature = "routing-anomaly-test")]
    {
        static ONCE: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);
        if !ONCE.swap(true, Ordering::Relaxed) {
            DEFERRED_REPLACED.store(((slot as u64) << 32) | entry.id.0 as u64, Ordering::Relaxed);
            DEFERRED_COUNT.fetch_add(1, Ordering::Relaxed);
        }
    }
    let seq = p.next_seq;
    p.next_seq += 1;
    p.by_task[slot] = PendingSend { ep: entry.id.0, seq, msg: Some(*msg) };
    entry.waiting = entry.waiting.saturating_add(1);
}

/// `block_sender`'s cannot-happen cases, recorded under its locks and said by `say_deferred`: the last
/// slot past `MAX_TASKS` (plus one; 0 = none), the last replaced record (`slot << 32 | endpoint`; 0 =
/// none), and how many of either have happened since boot.
static DEFERRED_PAST_MAX: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);
static DEFERRED_REPLACED: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);
static DEFERRED_COUNT: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);

/// Say what `block_sender` recorded, holding no lock. Called from core 0's tick, so a case is said
/// within one tick of happening; two between ticks are said as the last of them and the running count.
pub fn say_deferred() {
    let past = DEFERRED_PAST_MAX.swap(0, Ordering::Relaxed);
    if past != 0 {
        crate::kprintln!("routing: task slot {} is past MAX_TASKS - its send could not be held ({} such case(s) since boot)",
            past - 1, DEFERRED_COUNT.load(Ordering::Relaxed));
    }
    let rep = DEFERRED_REPLACED.swap(0, Ordering::Relaxed);
    if rep != 0 {
        crate::kprintln!("routing: task slot {} was still recorded as sending to endpoint {} - replaced ({} such case(s) since boot)",
            rep >> 32, rep & 0xffff_ffff, DEFERRED_COUNT.load(Ordering::Relaxed));
    }
}

/// Take the OLDEST blocked sender on `entry`, clearing its record: `(slot, its message)`. TABLE held.
/// A count with no record behind it (a record replaced above) is corrected to zero, never trusted.
fn take_oldest(entry: &mut RoutingEntry) -> Option<(usize, Option<Message>)> {
    if entry.waiting == 0 {
        return None;
    }
    let mut p = PENDING.lock();
    let mut best: Option<usize> = None;
    for s in 0..p.by_task.len() {
        if p.by_task[s].ep == entry.id.0 && best.map_or(true, |b| p.by_task[s].seq < p.by_task[b].seq) {
            best = Some(s);
        }
    }
    let Some(s) = best else {
        entry.waiting = 0;
        return None;
    };
    let msg = p.by_task[s].msg.take();
    p.by_task[s].ep = 0;
    entry.waiting -= 1;
    Some((s, msg))
}

/// A slot was just freed in `entry`'s queue: move the oldest blocked sender's message into it and
/// return that sender's slot to wake (with 0 - delivered). TABLE held.
fn promote_waiter(entry: &mut RoutingEntry) -> Option<usize> {
    let (slot, msg) = take_oldest(entry)?;
    if let Some(m) = msg {
        if !entry.queue.enqueue(&m) {
            // Cannot happen - the caller freed a slot under this lock - but if it did, the sender keeps
            // waiting with its message rather than being woken to a delivery that did not happen.
            block_sender(entry, slot, &m);
            return None;
        }
    }
    Some(slot)
}

/// Pop one task blocked SENDING to `ep`, oldest first, clearing its record; `None` when none remain.
/// The kill path calls this repeatedly after `kill_endpoint` and wakes each with `EndpointDead`
/// (§8.6): the endpoint is dead, so their messages are never delivered, and their senders are told.
///
/// It searches the records, not the entry: `register` may reuse a DEAD entry for another id between
/// `kill_endpoint` and this drain, and the waiters it left must still be found and woken.
pub fn take_blocked_sender(ep: EndpointId) -> Option<usize> {
    let mut table = TABLE.lock_irq();
    let mut p = PENDING.lock();
    let mut best: Option<usize> = None;
    for s in 0..p.by_task.len() {
        if p.by_task[s].ep == ep.0 && best.map_or(true, |b| p.by_task[s].seq < p.by_task[b].seq) {
            best = Some(s);
        }
    }
    let s = best?;
    p.by_task[s].ep = 0;
    p.by_task[s].msg = None;
    drop(p);
    if let Some(idx) = find_index(&*table, ep) {
        table[idx].waiting = table[idx].waiting.saturating_sub(1);
    }
    Some(s)
}

/// The task in `slot` is dying, or its slot is being reserved for a new life: if a blocked send is recorded
/// for it, withdraw it, so a later dequeue on that endpoint cannot wake the slot's NEXT occupant (backlog/90
/// D3; at reservation too, D37, because a task killed mid-syscall can record one after its death cleared it). Its message was never accepted (the
/// send had not returned), so it is dropped - counted and said - and any cap it carried goes with it,
/// as it does for a send to an endpoint that died.
pub fn forget_blocked_sender(slot: usize) {
    let mut table = TABLE.lock_irq();
    let mut p = PENDING.lock();
    if slot >= p.by_task.len() || p.by_task[slot].ep == 0 {
        return;
    }
    let ep = EndpointId(p.by_task[slot].ep);
    p.by_task[slot].ep = 0;
    p.by_task[slot].msg = None;
    drop(p);
    if let Some(idx) = find_index(&*table, ep) {
        table[idx].waiting = table[idx].waiting.saturating_sub(1);
    }
    // Said after the table is released: a serial line is ~9 ms on the ARM ports (backlog/90 D28).
    drop(table);
    let n = SENDS_ABANDONED.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
    if n == 1 || n % 64 == 0 {
        crate::kprintln!(
            "routing: task slot {} died blocked sending to endpoint {} - its message was never delivered ({} total)",
            slot, ep.0, n);
    }
}

/// Withdraw the send `slot` is blocked in, if it is still waiting: its message is dropped and its
/// endpoint's count of waiters falls. `true` if there was one to withdraw; `false` if it had already been
/// delivered (`promote_waiter` took it) or the endpoint died. One lock decides it, so a delivery and a
/// withdrawal racing for the same message cannot both happen. Used by `CallDeadline` when its deadline
/// passes with the request still unsent (backlog/90 D4) - a withdrawal by a LIVE task, so unlike
/// `forget_blocked_sender` it is not counted or reported as an abandoned send.
pub fn withdraw_blocked_send(slot: usize) -> bool {
    let mut table = TABLE.lock_irq();
    let mut p = PENDING.lock();
    if slot >= p.by_task.len() || p.by_task[slot].ep == 0 {
        return false;
    }
    let ep = EndpointId(p.by_task[slot].ep);
    p.by_task[slot].ep = 0;
    p.by_task[slot].msg = None;
    drop(p);
    if let Some(idx) = find_index(&*table, ep) {
        table[idx].waiting = table[idx].waiting.saturating_sub(1);
    }
    true
}

/// Whether `slot` is still blocked with an undelivered send (a read; see `withdraw_blocked_send`).
pub fn is_blocked_sending(slot: usize) -> bool {
    let _table = TABLE.lock_irq();
    let p = PENDING.lock();
    slot < p.by_task.len() && p.by_task[slot].ep != 0
}

/// Clear every record naming `ep` (TABLE held). Used when an id is (re)registered: its earlier life's
/// waiters were drained by its kill path, so finding one here means a drain was missed - said loudly,
/// by the caller once it has released the table (`say_stale_waiters`, backlog/90 D28). Returns how many.
///
/// Each one's WAKE is owed, not only its record: the sender is in `BlockedOnSend` with nothing left to wake it,
/// so dropping the record left it blocked for ever (MISCIS-Lean discovery report, section 12, item 7). It is
/// marked `stale`, and the spawn path wakes it with `EndpointDead` once the table is released
/// (`take_stale_waiters`) - the outcome the kill path would have given it.
fn clear_waiters_for(ep: EndpointId) -> u32 {
    let mut p = PENDING.lock();
    let mut stale = 0u32;
    for i in 0..p.by_task.len() {
        if p.by_task[i].ep == ep.0 {
            p.by_task[i].ep = 0;
            p.by_task[i].msg = None;
            p.stale[i] = true;
            stale += 1;
        }
    }
    stale
}

/// Hand every sender whose record a re-registration removed (`clear_waiters_for`) to `wake`, once, outside both
/// locks. The spawn path calls it right after registering, with a wake of `EndpointDead`. Returns how many.
pub fn take_stale_waiters(mut wake: impl FnMut(usize)) -> u32 {
    let mut owed = [false; crate::task::scheduler::MAX_TASKS];
    {
        let _table = TABLE.lock_irq();
        let mut p = PENDING.lock();
        for i in 0..owed.len() {
            owed[i] = core::mem::replace(&mut p.stale[i], false);
        }
    }
    let mut n = 0u32;
    for (slot, &o) in owed.iter().enumerate() {
        if o { wake(slot); n += 1; }
    }
    n
}

/// Say what `clear_waiters_for` found, outside the table lock.
fn say_stale_waiters(ep: EndpointId, stale: u32) {
    if stale > 0 {
        crate::kprintln!("routing: endpoint {} registered with {} stale blocked sender(s) - each woken with EndpointDead", ep.0, stale);
    }
}

// `SpinLock::ZEROED` keeps the `unsafe` zeroing in smp/spinlock.rs (a permitted
// layer, §18.1); ipc/ stays unsafe-free (see ipc/README.md). The all-zeroes value
// is valid here: every RoutingEntry has valid=false, liveness=Alive(discriminant
// 0), generation=0, queue slots=None, blocked fields=None; lock=AtomicBool(false).
// This avoids the undef padding bytes that LLD rejects for a `.bss` symbol; Limine
// zeroes `.bss` before entry.
#[link_section = ".bss"]
static TABLE: SpinLock<[RoutingEntry; MAX_ENDPOINTS]> = SpinLock::ZEROED;

// ---------------------------------------------------------------------------
// Synchronous-CALL reply tracking (§8.6 reply-side death-wake; Commandment VIII).
// ---------------------------------------------------------------------------

/// The endpoint id each task is blocked-in-CALL awaiting a reply from (0 = no in-flight call),
/// indexed by the caller's task slot. **Bounded**: exactly one entry per task - a blocked task has at
/// most one in-flight call - so it never grows (no allocation, no list).
///
/// This is the reply-side twin of the blocked-sender records (`PENDING`). When a task makes a synchronous
/// CALL (send request + block awaiting the reply), it records the **target** endpoint here. If that
/// endpoint later dies, `take_call_waiter` finds the caller and the kill path wakes it with
/// `ReplyDead` - exactly as `kill_endpoint` returns a blocked *sender* to wake with `EndpointDead`.
///
/// Race-freedom needs no lock of its own: every read and write below happens while the
/// `TABLE` lock is held, so registration (`call_dequeue`) and the death scan (`take_call_waiter`) are
/// mutually exclusive and ordered with `kill_endpoint`'s liveness bump. A registration only happens
/// after observing the target **alive** under the lock; once `kill_endpoint` has marked it dead, a
/// later registration refuses (returns `ReplyDead`) - so no caller can register-then-miss the wake.
/// `AtomicU64` (not `static mut`) keeps `ipc/` unsafe-free (see ipc/README.md).
static CALL_AWAIT_EP: [AtomicU64; crate::task::scheduler::MAX_TASKS] =
    [const { AtomicU64::new(0) }; crate::task::scheduler::MAX_TASKS];

/// Record that `caller_slot` is now blocked-in-CALL awaiting a reply from `target` (TABLE held).
#[inline]
fn set_call_await(caller_slot: usize, target: EndpointId) {
    if caller_slot < CALL_AWAIT_EP.len() {
        CALL_AWAIT_EP[caller_slot].store(target.0, Ordering::Relaxed);
    }
}

/// The endpoint `slot` is blocked-in-CALL awaiting a reply from, or 0 if it has no call in flight.
///
/// **Reads state the kernel already keeps for correctness; it records nothing new.** `CALL_AWAIT_EP`
/// exists so a dead replier wakes its caller with `ReplyDead` (§8.6). That same record answers "why is
/// this task not progressing?", because the chain of who-awaits-whom IS the causal chain - so the
/// The `events` views read this; the kernel is not a tracer (`utilities/47_events.md`).
///
/// Relaxed, and deliberately so: this is a best-effort snapshot for an operator, on the same contract
/// as `task_stat`. A value read the instant before the awaited endpoint replies is stale, and that is
/// acceptable - the alternative is taking the `TABLE` lock on an introspection path, which would let
/// an observer perturb the thing it observes.
pub fn call_await_endpoint(slot: usize) -> u64 {
    if slot < CALL_AWAIT_EP.len() {
        CALL_AWAIT_EP[slot].load(Ordering::Relaxed)
    } else {
        0
    }
}

/// Clear `caller_slot`'s outstanding-call record (TABLE held, or a lone store on the kill path).
#[inline]
fn clear_call_await_inner(caller_slot: usize) {
    if caller_slot < CALL_AWAIT_EP.len() {
        CALL_AWAIT_EP[caller_slot].store(0, Ordering::Relaxed);
    }
}

/// Clear a task's outstanding-call record, so a stale entry cannot, after the slot is reused, make a
/// future `take_call_waiter` wake the slot's new occupant. Called from the task-kill path, and again when
/// the slot is reserved for its next life (`reserve_task_slot`, backlog/90 D37): the kill path's clear
/// alone was not enough, because a task killed in the middle of a `Call` on another core finishes that
/// system call first and can register the call again after it. A lone relaxed store, ordered before the
/// new life by the slot's `commit_task` (its Release store of the state).
pub fn clear_call_await(caller_slot: usize) {
    clear_call_await_inner(caller_slot);
}

// ---------------------------------------------------------------------------
// Public API.
// ---------------------------------------------------------------------------

pub fn init() {
    // Static is zero-initialised; nothing to do in v1.
}

/// Register a newly-created endpoint in the routing table.
///
/// Dead entries are recycled, so kill + respawn of a service does not exhaust
/// the table.
pub fn register(id: EndpointId, core_id: u32, generation: Generation) {
    let mut table = TABLE.lock_irq();
    // Endpoint ids are reclaimed and reused (ipc::free_endpoint_id, §14.2). Prefer THIS id's own
    // (now-dead) entry, so a reused id overwrites its old slot instead of creating a *second* entry
    // with the same id - `find_index` returns the first match, so a duplicate would be ambiguous.
    // Fall back to any free/dead slot for a never-seen id.
    let slot = table.iter().position(|e| e.valid && e.id == id)
        .or_else(|| table.iter().position(|e| !e.valid || e.liveness == EndpointLiveness::Dead));
    match slot {
        Some(idx) => {
            let entry = &mut table[idx];
            entry.valid            = true;
            entry.id               = id;
            entry.core_id          = core_id;
            entry.generation       = generation;
            entry.liveness         = EndpointLiveness::Alive;
            entry.queue.reset();
            entry.blocked_receiver = None;
            entry.waiting          = 0;
            entry.awaited_call     = 0;
            entry.replied          = false;
            entry.landing          = false;
            let stale = clear_waiters_for(id);
            drop(table);
            say_stale_waiters(id, stale);
        }
        // BOOT-TIME CALLERS ONLY. Spawning a task goes through `try_register` and REFUSES the spawn
        // when the table is full, because a chaos kill storm reaching this panic took the whole
        // machine down - and nothing above the kernel may do that. What is left here is the boot
        // path, where the table is empty by construction and a failure is fatal by §11.3 anyway. If
        // a new runtime caller ever needs an endpoint, it uses `try_register` and handles `false`.
        None => panic!("routing: endpoint table full at boot (MAX_ENDPOINTS={})", MAX_ENDPOINTS),
    }
}

/// How many table slots stay reserved for endpoints a service CANNOT do without.
///
/// A service's own receive endpoint is mandatory - without one it cannot be spawned at all. The
/// reply-only endpoint is a convenience: a task that has none simply awaits replies on its shared
/// endpoint, which is what every task did before reply endpoints existed.
///
/// Those two were competing for the same slots on equal terms, and the optional one was winning
/// because it is taken while slots remain. The result was a MANDATORY registration failing - "spawn
/// REFUSED - IPC routing table full" - while optional endpoints held slots they could have done
/// without. That is what broke property P5 (§8.3): under the concurrent spawn load of a probe
/// build, real services could not be spawned.
///
/// Enlarging the table is the wrong answer: each entry carries a 16-deep queue of 4 KiB messages,
/// so 96 entries is already about 6 MB of static footprint (§26.6 - the bound must stay visible and
/// affordable). Reserving part of it costs nothing and fixes the priority inversion directly.
/// Sized from the table's OWN stated peak, one line up: "70 services hold recv endpoints at peak".
/// A reserve smaller than that peak does not reserve anything - it just moves the failure later,
/// which a quarter-table reserve did: P5 passed and P7 still failed with the same "routing table
/// full" refusal, because optional endpoints could still take 72 of the 96.
const OPTIONAL_RESERVE: usize = MAX_ENDPOINTS * 3 / 4;

/// How many optional registrations have been refused. Diagnostic only - owned here, where the
/// refusal happens, so the count cannot disagree with the decision.
static REFUSED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Reply mailboxes released by WATCHED tasks that died holding one, not yet taken back (`backlog/not_required/74`).
///
/// A watched task is one the supervisor restarts (`SPAWN_FLAG_WATCHED`). Its boot instance is spawned
/// early and gets a mailbox above the reserve; its respawn comes when the table is past the reserve and
/// was refused one - every respawn, on every board image. A respawned `wifi-usb` then awaited its host's
/// replies on the endpoint the host's notices also reach, and the kernel matches a reply by sender, so a
/// notice was taken as the answer (`docs/wifi-usb.md` 19).
///
/// So the death of a watched task holding a mailbox leaves a CREDIT here, and a watched spawn the reserve
/// would refuse may spend one. A mailbox is therefore granted either above the reserve, as before, or in
/// place of one a watched task released: the respawn takes back what its dead instance held, and the
/// footprint is what boot already granted. Not keyed on any name - the kernel learns nothing about which
/// service is which, only that one watched mailbox was given back and one is being asked for. Owned here,
/// beside the decision that spends it.
static MAILBOX_CREDITS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The slots a credit may NEVER spend into, whatever the credits say: a hard floor under the reserve, kept
/// for MANDATORY endpoints - the receive endpoint every task needs to exist at all. Credits are pooled,
/// not tied to the task that banked them, so an unusual order of deaths and spawns could in principle
/// have mailboxes hold a few more slots past the reserve than boot granted; this makes that harmless
/// rather than merely unlikely. An eighth of the table.
const CREDIT_FLOOR: usize = MAX_ENDPOINTS / 8;

/// A watched task - or the supervisor, which the kernel respawns and never marks watched - died holding a
/// reply mailbox: its respawn may take one back past the reserve.
pub fn bank_mailbox_credit() {
    MAILBOX_CREDITS.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
}

/// Take one credit if there is one.
fn take_mailbox_credit() -> bool {
    MAILBOX_CREDITS
        .fetch_update(core::sync::atomic::Ordering::AcqRel, core::sync::atomic::Ordering::Acquire,
            |c| c.checked_sub(1))
        .is_ok()
}

/// How a reply mailbox was granted.
pub enum OptionalGrant {
    /// Above the reserve, as every grant was before credits.
    Free,
    /// Past the reserve, in place of one released by a service that died (watched, or the supervisor). The counts at the decision, for
    /// the caller's line, as `OptionalRefusal` carries them.
    Credit { free: usize, total: usize, reserve: usize },
}

/// Why `try_register_optional` refused, for the caller to report. The caller reports it because the
/// caller knows WHOSE endpoint it was and this table does not.
pub struct OptionalRefusal {
    /// Slots free when the decision was made.
    pub free: usize,
    /// The table's size.
    pub total: usize,
    /// The reserve the free count fell to.
    pub reserve: usize,
    /// Refusals since boot, this one included.
    pub count: usize,
}

/// `try_register` for an endpoint the caller can do WITHOUT.
///
/// Refuses once free slots fall to the reserve, so a convenience can never consume what a mandatory
/// registration needs. Degraded, not broken - and degraded in the direction that keeps services
/// spawnable.
///
/// THE REFUSAL IS RETURNED, NOT PRINTED. This printed its own line, which could not say whose endpoint
/// it refused - the table holds ids, not tasks - and printed only the first three and then every 64th.
/// On a board image that hid exactly the fact worth knowing: the refusals land on the LAST services
/// spawned, which on the radio boards are `nic-driver` and `net-stack`, and a service respawned after a
/// chaos storm could lose its reply mailbox with nothing in the log naming it (`backlog/not_required/74`). The spawn
/// path prints every refusal with the task's name instead; it is one line per spawn at most, bounded by
/// the spawn rate exactly like the `spawned OK` line beside it.
/// `watched`: the task is one that is restarted - by the supervisor, or the supervisor itself by the
/// kernel - so it may spend a credit (`MAILBOX_CREDITS`) where the reserve would refuse it.
pub fn try_register_optional(
    id: EndpointId, core_id: u32, generation: Generation, watched: bool,
) -> Result<OptionalGrant, OptionalRefusal> {
    // Count under the lock, decide outside it. The caller prints, and a serial write is ~9 ms on the
    // ARM ports and not preemptible, so it must never happen while holding the routing table, which is
    // on the path of every send. The scope here is deliberate and not stylistic.
    let free = {
        let table = TABLE.lock_irq();
        table.iter()
            .filter(|e| !e.valid || e.liveness == EndpointLiveness::Dead)
            .count()
    };
    if free <= OPTIONAL_RESERVE && free > CREDIT_FLOOR && watched && take_mailbox_credit() {
        // A watched task's mailbox, given back by its own death or a sibling's, taken back. Spent only
        // on a registration that happens: a table that has filled meanwhile refunds it.
        if try_register(id, core_id, generation) {
            return Ok(OptionalGrant::Credit { free, total: MAX_ENDPOINTS, reserve: OPTIONAL_RESERVE });
        }
        bank_mailbox_credit();
        let count = REFUSED.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
        return Err(OptionalRefusal { free: 0, total: MAX_ENDPOINTS, reserve: OPTIONAL_RESERVE, count });
    }
    if free <= OPTIONAL_RESERVE {
        // LOUD, by the caller, because a silent refusal leaves no trace of a real degradation
        // (invariant 12). The caller does fall back correctly - it awaits replies on its shared
        // endpoint - but that fallback is the very hazard the reply mailbox exists to remove (a service
        // cannot drain client traffic while waiting on the endpoint it also serves), so it is a fact an
        // operator needs rather than an implementation detail.
        //
        // IT FIRES, on every board image: two or three times at boot on the VisionFive and the Pi 4,
        // three during `selfcheck` on a bare-metal T630, more in the probe-heavy builds. The threshold
        // is unchanged, deliberately: whether those services lose anything measurable is `backlog/not_required/74`'s
        // next step, and changing the reserve is a real change with its own measurement, not a reflex.
        let count = REFUSED.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
        return Err(OptionalRefusal { free, total: MAX_ENDPOINTS, reserve: OPTIONAL_RESERVE, count });
    }
    if try_register(id, core_id, generation) { Ok(OptionalGrant::Free) } else {
        // The table filled between the count and the insert. Reported as the same refusal, so the
        // caller has one case to handle and the operator one line to read.
        let count = REFUSED.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
        Err(OptionalRefusal { free: 0, total: MAX_ENDPOINTS, reserve: OPTIONAL_RESERVE, count })
    }
}

/// `register`, but returns `false` instead of panicking when the table is full.
///
/// The spawn path uses it for a task's PRIMARY endpoint and refuses the spawn on `false`
/// (`task::spawn_service_with_image`) - a service with no mailbox cannot be talked to, but a refused
/// spawn is recoverable where a kernel panic is not. The optional reply-only endpoint goes through
/// `try_register_optional`, which also keeps a reserve for primaries. The table holds 96 entries and
/// the probe builds spawn ~178 services, so a second endpoint per task cannot be unconditional.
pub fn try_register(id: EndpointId, core_id: u32, generation: Generation) -> bool {
    let mut table = TABLE.lock_irq();
    let slot = table.iter().position(|e| e.valid && e.id == id)
        .or_else(|| table.iter().position(|e| !e.valid || e.liveness == EndpointLiveness::Dead));
    match slot {
        Some(idx) => {
            let entry = &mut table[idx];
            entry.valid            = true;
            entry.id               = id;
            entry.core_id          = core_id;
            entry.generation       = generation;
            entry.liveness         = EndpointLiveness::Alive;
            entry.queue.reset();
            entry.blocked_receiver = None;
            entry.waiting          = 0;
            entry.awaited_call     = 0;
            entry.replied          = false;
            entry.landing          = false;
            let stale = clear_waiters_for(id);
            drop(table);
            say_stale_waiters(id, stale);
            true
        }
        None => false,
    }
}

/// Return the number of endpoints currently alive in the routing table.
///
/// Used by InspectKernel query 1 (P5 property test - §8.3).
pub fn count_live_endpoints() -> u32 {
    let table = TABLE.lock_irq();
    table.iter()
        .filter(|e| e.valid && e.liveness == EndpointLiveness::Alive)
        .count() as u32
}

/// Return the current generation of `id` in the routing table, or INITIAL if not found.
///
/// Used by `ResourceInvoke` (syscall 31) to route to a delegated resource's owner at the owner
/// endpoint's current generation. (It used to seed a respawned endpoint's generation in
/// `spawn_service_with_config`; the spawn path now takes `capability::next_generation()`.)
pub fn get_generation(id: EndpointId) -> Generation {
    let table = TABLE.lock_irq();
    table.iter()
        .find(|e| e.valid && e.id == id)
        .map(|e| e.generation)
        .unwrap_or(Generation::INITIAL)
}

/// Try to enqueue `msg` on `endpoint`.
///
/// `blocked_sender_slot`: if `Some(slot)`, this is a blocking `send` - if the
/// queue is full the sender is atomically recorded as blocked (under the same
/// lock), and the caller must immediately call `block_and_reschedule`.
/// If `None`, behaves like `try_send`: returns `Err(QueueFull)` directly.
///
/// Returns:
/// - `Ok(Some(rx))` - blocked receiver woken; caller must call `wake_by_slot`.
/// - `Ok(None)` - message queued; no blocked receiver.
/// - `Err(QueueFull)` - queue full; if `blocked_sender_slot` was `Some`, the
///   sender is now recorded as blocked and must call `block_and_reschedule`.
/// - `Err(EndpointDead)` - dead endpoint or generation mismatch.
/// - `Err(ReplyDead)` - `msg` is a reply (`msg.call != 0`) to a call that is no longer awaited: it was
///   answered, gave up, or ended with its caller. Refused, never queued, and said (`say_stale_reply`).
///
/// A reply never queues and never blocks its sender: it goes to the reply place (`place_reply_locked`).
pub fn enqueue(
    endpoint: EndpointId,
    msg: &Message,
    cap_gen: Generation,
    blocked_sender_slot: Option<usize>,
) -> Result<Option<usize>, IpcError> {
    let mut table = TABLE.lock_irq();
    if msg.call != 0 {
        let placed = place_reply_locked(&mut *table, endpoint, msg, cap_gen);
        drop(table);
        if matches!(placed, Err(IpcError::ReplyDead)) {
            say_stale_reply(endpoint);
        }
        return placed;
    }
    enqueue_locked(&mut *table, endpoint, msg, cap_gen, blocked_sender_slot)
}

/// Put the reply to the awaited call in its place and hand back the waiting caller's slot to wake.
/// Anything else carrying a number - a reply to a call that is over, or a second reply to this one,
/// which a `ONCE` cap cannot send - is refused with `ReplyDead`: the call it answers is gone.
fn place_reply_locked(
    table: &mut [RoutingEntry; MAX_ENDPOINTS],
    endpoint: EndpointId,
    msg: &Message,
    cap_gen: Generation,
) -> Result<Option<usize>, IpcError> {
    let idx = find_index(table, endpoint).ok_or(IpcError::EndpointDead)?;
    check_live(&table[idx], cap_gen)?;
    let entry = &mut table[idx];
    if msg.call != entry.awaited_call || entry.replied {
        return Err(IpcError::ReplyDead);
    }
    entry.reply.copy_from(msg);
    entry.replied = true;
    Ok(entry.blocked_receiver.take())
}

/// Replies refused because the call they answer was over, since boot.
static STALE_REPLIES: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);

/// Say that a reply arrived after its call was over - the first, then every 64th. Outside the table
/// lock, as every print here (backlog/90 D28). A timed-out `CallDeadline` whose server answers late is
/// the ordinary cause; a stream of these is a server slower than its callers' deadlines.
fn say_stale_reply(endpoint: EndpointId) {
    let n = STALE_REPLIES.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
    if n == 1 || n % 64 == 0 {
        crate::kprintln!(
            "ipc: a reply to endpoint {} came after the call it answers was over - refused, its sender told ReplyDead ({} since boot)",
            endpoint.0, n);
    }
}

/// Start a `Call` awaiting on `recv`: take the endpoint's next call number and record it as the one
/// awaited. Called by `do_call` before the request is sent, so the reply, however fast, finds its call
/// waiting. A reply left in the place by an earlier call is discarded and said.
pub fn begin_call(recv: EndpointId, recv_gen: Generation) -> Result<u32, IpcError> {
    let mut table = TABLE.lock_irq();
    let idx = find_index(&*table, recv).ok_or(IpcError::EndpointDead)?;
    check_live(&table[idx], recv_gen)?;
    let entry = &mut table[idx];
    let mut n = entry.next_call.wrapping_add(1);
    if n == 0 {
        n = 1;
    }
    entry.next_call = n;
    entry.awaited_call = n;
    let stale = core::mem::take(&mut entry.replied);
    drop(table);
    if stale {
        say_stale_reply(recv);
    }
    Ok(n)
}

/// End the `Call` awaiting on `recv`, on EVERY exit from `do_call`: nothing is awaited any more, so a
/// reply arriving from now on is refused. A reply that landed after the caller stopped looking - its
/// deadline passed in the same instant - is discarded and said, never left for the next call.
pub fn end_call(recv: EndpointId) {
    let mut table = TABLE.lock_irq();
    let stale = match find_index(&*table, recv) {
        Some(i) => {
            table[i].awaited_call = 0;
            core::mem::take(&mut table[i].replied)
        }
        None => false,
    };
    drop(table);
    if stale {
        say_stale_reply(recv);
    }
}

fn enqueue_locked(
    table: &mut [RoutingEntry; MAX_ENDPOINTS],
    endpoint: EndpointId,
    msg: &Message,
    cap_gen: Generation,
    blocked_sender_slot: Option<usize>,
) -> Result<Option<usize>, IpcError> {
    let idx = find_index(table, endpoint).ok_or(IpcError::EndpointDead)?;
    check_live(&table[idx], cap_gen)?;

    if let Some(slot) = table[idx].blocked_receiver.take() {
        match table[idx].queue.enqueue(msg) {
            // The usual case: the queue was empty, a receiver was waiting - deliver and wake it.
            true => return Ok(Some(slot)),
            false => {
                // A blocked receiver whose queue is FULL. Impossible on a plain `recv`, which blocks only
                // on an empty queue - and routine on a `Call` (§8.2): the caller waits for one specific
                // reply while every other message sent to it fills its queue behind it. This branch used
                // to `.ok()` the failed enqueue and return `Ok` - the message dropped, the sender told it
                // was delivered, the receiver woken for nothing. That is a silent fallback at the kernel
                // boundary (invariant 12; §21), seen on the Pi 4 as `nic-driver BlockRecv 16/16!` with
                // every exchange timing out at exactly its bound (`backlog/fixed/65`). The interrupt path
                // (`enqueue_from_interrupt`) already put the receiver back and reported the loss; this,
                // the path every userspace `send` takes, did not. The receiver is still waiting, so it
                // stays recorded as blocked; the sender is refused exactly as it is below, and recorded
                // as blocked if it asked to be.
                table[idx].blocked_receiver = Some(slot);
                if let Some(s) = blocked_sender_slot {
                    block_sender(&mut table[idx], s, msg);
                }
                return Err(IpcError::QueueFull);
            }
        }
    }

    match table[idx].queue.enqueue(msg) {
        true => Ok(None),
        false => {
            // Queue full.
            if let Some(slot) = blocked_sender_slot {
                // Atomically record the sender as blocked under the same lock,
                // preventing a concurrent dequeue from missing the wakeup. Behind every sender
                // already waiting, never over one (backlog/90 D1).
                block_sender(&mut table[idx], slot, msg);
            }
            Err(IpcError::QueueFull)
        }
    }
}

/// Try to dequeue the oldest message from `endpoint`.
///
/// `blocked_receiver_slot`: if `Some(slot)`, this is a blocking `recv` - if
/// the queue is empty the receiver is atomically recorded as blocked (under
/// the same lock), and the caller must immediately call `block_and_reschedule`.
/// If `None`, returns `Err(QueueEmpty)` directly.
///
/// Returns:
/// - `Ok((msg, Some(tx)))` - message dequeued; blocked sender to wake.
/// - `Ok((msg, None))` - message dequeued; no blocked sender.
/// - `Err(QueueEmpty)` - queue empty; if `blocked_receiver_slot` was `Some`,
///   the receiver is now recorded and must call `block_and_reschedule`.
/// - `Err(EndpointDead)` - dead endpoint or generation mismatch.
pub fn dequeue(
    endpoint: EndpointId,
    cap_gen: Generation,
    blocked_receiver_slot: Option<usize>,
    out: &mut Message,
) -> Result<Option<usize>, IpcError> {
    let mut table = TABLE.lock_irq();
    dequeue_locked(&mut *table, endpoint, cap_gen, blocked_receiver_slot, out)
}

fn dequeue_locked(
    table: &mut [RoutingEntry; MAX_ENDPOINTS],
    endpoint: EndpointId,
    cap_gen: Generation,
    blocked_receiver_slot: Option<usize>,
    out: &mut Message,
) -> Result<Option<usize>, IpcError> {
    let idx = find_index(table, endpoint).ok_or(IpcError::EndpointDead)?;
    check_live(&table[idx], cap_gen)?;

    if !table[idx].queue.dequeue(out) {
        // Queue empty.
        if let Some(slot) = blocked_receiver_slot {
            // Atomically record the receiver as blocked under the same lock.
            table[idx].blocked_receiver = Some(slot);
        }
        return Err(IpcError::QueueEmpty);
    }

    table[idx].landing = lands(out);

    // If a sender was blocked, move the OLDEST one's message into the freed slot.
    let sender_slot = promote_waiter(&mut table[idx]);

    Ok(sender_slot)
}

/// Dequeue a CALL reply, or register the caller as blocked-in-CALL awaiting `target` (§8.6
/// reply-side death-wake). Like `dequeue` on the caller's own endpoint `recv_ep`, but with the
/// reply-side liveness guarantee that closes the hang:
///
/// 1. If the REPLY is already in `recv_ep`'s reply place, return it (`Ok`) - a delivered reply always
///    wins, even if `target` has since died. Only the reply to THIS call is ever there: it carries the
///    number `begin_call` gave the call, and `place_reply_locked` admits nothing else (CLAUDE.md 8.2,
///    `docs/reply-design.md`). Taking the bare queue head handed a blocked Call whichever message
///    arrived first - the protocol desync behind the "MALFORMED reply" line and the false root-block
///    CRC failures - and matching by sender, which replaced that, still took a late reply or a notice
///    from the server as the answer and never took a worker's.
/// 2. Else, if `target` (the would-be replier) is already dead, return `Err(ReplyDead)` at once -
///    the reply can never come, so the caller must not block.
/// 3. Else, record the caller as `blocked_receiver` of `recv_ep` AND register the outstanding call
///    against `target`, then return `Err(QueueEmpty)` so the caller blocks. A subsequent death of
///    `target` is caught by `take_call_waiter` (called from the kill path) which wakes the caller.
///
/// All three steps run under the one `TABLE` lock, so they are atomic with respect to
/// `kill_endpoint(target)` - the registration-vs-death race is closed exactly as it is for a blocked
/// sender. `Err(EndpointDead)` here means the caller's *own* endpoint died (it is being killed).
///
/// `target_gen` is the generation the request was sent at (the caller's cap to `target`). Step 2 asks
/// about THAT incarnation: an entry for `target` at any other generation is a successor that never saw
/// the request - the replier is dead (backlog/90 D5; ids are reused LIFO, so a respawn usually has the
/// same id).
pub fn call_dequeue(
    recv_ep: EndpointId,
    recv_gen: Generation,
    target: EndpointId,
    target_gen: Generation,
    caller_slot: usize,
    out: &mut Message,
) -> Result<(), IpcError> {
    let mut table = TABLE.lock_irq();

    // 1. Take an already-delivered REPLY - and only the reply to THIS call - without registering as
    //    blocked. It is in the reply place, put there only if it carried the awaited call's number
    //    (`place_reply_locked`), so nothing else the target or anyone sent can be taken for it.
    let mine = match find_index(&*table, recv_ep) {
        Some(i) => i,
        None => {
            clear_call_await_inner(caller_slot);
            return Err(IpcError::EndpointDead);
        }
    };
    if let Err(e) = check_live(&table[mine], recv_gen) {   // our own endpoint died, etc.
        clear_call_await_inner(caller_slot);
        return Err(e);
    }
    if core::mem::take(&mut table[mine].replied) {
        out.copy_from(&table[mine].reply);
        table[mine].landing = lands(out);
        clear_call_await_inner(caller_slot);
        return Ok(());
    }

    // 2. Queue empty: if the would-be replier is already dead, the reply can never arrive.
    let target_alive = matches!(
        find_index(&*table, target),
        Some(i) if table[i].liveness == EndpointLiveness::Alive && target_gen.matches(table[i].generation)
    );
    if !target_alive {
        clear_call_await_inner(caller_slot);
        return Err(IpcError::ReplyDead);
    }

    // 3. Register as blocked receiver of our own endpoint AND record the outstanding call, both under
    //    this lock - ordered with kill_endpoint(target) + take_call_waiter (the death-wake).
    if let Some(j) = find_index(&*table, recv_ep) {
        table[j].blocked_receiver = Some(caller_slot);
    }
    set_call_await(caller_slot, target);
    Err(IpcError::QueueEmpty)
}

/// Does delivering `msg` land a delegated capability (7.10)? Only those are asked about (`in_flight`), so a reply
/// capability, which most requests carry, costs its receive nothing but this.
pub fn lands(msg: &Message) -> bool {
    msg.cap_count > 0
        && msg.caps.iter().flatten().any(|c| crate::capability::delegated::is_delegated(c.resource_id))
}

/// The receiver of `ep` is done with the message it last took: its capabilities are in its table, or dropped.
/// Called after every delivery of a message that `lands`, and no other (`hand_over`, `syscall/dispatch.rs`).
/// A no-op for an endpoint that died meanwhile: its death cleared the flag.
pub fn landed(ep: EndpointId) {
    let mut table = TABLE.lock_irq();
    if let Some(idx) = find_index(&*table, ep) {
        table[idx].landing = false;
    }
}

/// Is a capability to the delegated resource `id`, in its life `gen`, in any message on its way? The first half of
/// `ResourceHeld` (CLAUDE.md 7.10); the caller looks in the tasks' tables AFTER this, never before.
///
/// **One endpoint per hold of the lock**, because every send on every core waits on it: about 14 us on the Pi 2 for
/// a full queue, against 1.5 ms for all of them (backlog/fixed/142, measured). Letting go between endpoints cannot miss
/// one, because a delegated capability never moves from one endpoint to another. Sending one takes GRANT, delivery
/// takes GRANT off it (SEC-7), so only the resource's OWNER can send one, and the owner is the caller: it is here,
/// not sending. For the same reason no blocked sender's record can hold one, and `PENDING` is not read. So it only
/// goes queue or reply place, then `landing`, then a table, which is the order this and its caller look in.
///
/// While an endpoint is `landing` the answer is yes whichever capability it is: late by a moment, never early.
pub fn in_flight(id: crate::capability::cap::ResourceId, gen: Generation) -> bool {
    (0..MAX_ENDPOINTS).any(|i| {
        let table = TABLE.lock_irq();
        let e = &table[i];
        e.valid && (e.landing || e.queue.carries(id, gen) || (e.replied && e.reply.carries(id, gen)))
    })
}

/// Withdraw `slot` as the blocked receiver of `ep`, if it is still the one recorded. A wait that ends
/// WITHOUT a message taking the registration - a `RecvTimeout` or `CallDeadline` whose deadline passed,
/// or one that failed - must call this before returning to user space: otherwise the next message for
/// `ep` asks to wake a task that is no longer waiting on it, which then returns early from whatever it
/// IS waiting in (backlog/90 D2). A no-op when the registration was consumed or is someone else's.
pub fn withdraw_receiver(ep: EndpointId, slot: usize) {
    let mut table = TABLE.lock_irq();
    if let Some(idx) = find_index(&*table, ep) {
        if table[idx].blocked_receiver == Some(slot) {
            table[idx].blocked_receiver = None;
        }
    }
}

/// Pop one task slot blocked-in-CALL awaiting a reply from `dead_ep`, clearing its record; `None`
/// when none remain. Called repeatedly from the task-kill path (after `kill_endpoint` has marked
/// `dead_ep` dead) to wake every such caller with `ReplyDead` - the reply-side twin of the
/// blocked-sender wake `kill_endpoint` returns. Bounded: at most one entry per task, so the kill
/// path's drain loop runs at most `MAX_TASKS` times. Holding `TABLE` orders this scan after every
/// registration that observed `dead_ep` alive (those happened before the liveness bump), and any
/// registration racing in after the bump refuses (sees `dead_ep` dead in `call_dequeue` step 2).
pub fn take_call_waiter(dead_ep: EndpointId) -> Option<usize> {
    let _table = TABLE.lock_irq(); // ordering with call_dequeue registration; guards the scan
    for slot in 0..CALL_AWAIT_EP.len() {
        if CALL_AWAIT_EP[slot].load(Ordering::Relaxed) == dead_ep.0 {
            CALL_AWAIT_EP[slot].store(0, Ordering::Relaxed);
            return Some(slot);
        }
    }
    None
}

/// What became of a kernel-originated enqueue. `Option<usize>` could not say, which is the point.
///
/// This used to return `Option<usize>` - "the slot to wake, if one was blocked" - and swallow the
/// enqueue result with `.ok()`. A full queue was therefore INDISTINGUISHABLE from a successful delivery
/// to a receiver that was not blocked, so a dropped message left no trace at all.
///
/// That cost a Pi 4 its storage for 53 seconds: a death notification for `xhci` was dropped, the
/// supervisor never heard, `block-driver` could not resolve the name, and `fs` sat degraded until the
/// periodic reconcile sweep noticed. The run dropped 138 notifications and said nothing about any of
/// them, so the log blamed a reconcile sweep for a failure that happened somewhere else.
///
/// DROPPING IS NOT THE DEFECT and this does not change it: the kernel must never block on a userspace
/// queue, and a bounded queue must discard something (§26.6). Being silent about it is (invariant 12).
pub enum Enqueue {
    /// Queued, and this slot was blocked awaiting it - wake it.
    Woke(usize),
    /// Queued; nobody was waiting.
    Queued,
    /// No such endpoint, or it is Dead.
    ///
    /// WHETHER THIS IS A LOSS DEPENDS ON THE CALLER, so it is reported rather than judged here. For an
    /// IRQ it is not: a driver that is gone cannot want its interrupt. For a DEATH NOTIFICATION it is,
    /// and it is the common case - `chaos` kills the supervisor too, and a death arriving while the
    /// supervisor is itself dead-and-respawning finds this. Hardware settled it: one run produced 144
    /// notifications the supervisor never received and ZERO full queues.
    NoEndpoint,
    /// DROPPED - the endpoint's queue was full. A real loss, and the caller must say so.
    QueueFull,
}

/// Kernel-internal delivery path (interrupts, death notifications). No capability or generation
/// check - the caller is the kernel, not a user task holding a capability.
///
/// Try-send semantics: if the queue is full the message is DROPPED, never blocked on, and the result
/// says so (`Enqueue::QueueFull`) for the caller to report. `Enqueue::Woke(slot)` names a receiver
/// that was blocked on `recv`, for the caller to wake with `scheduler::wake_by_slot` (which handles
/// the cross-core IPI).
pub fn enqueue_from_interrupt(endpoint: EndpointId, msg: &Message) -> Enqueue {
    let mut table = TABLE.lock_irq();
    let idx = match find_index(&*table, endpoint) {
        Some(i) => i,
        None => return Enqueue::NoEndpoint,
    };

    if table[idx].liveness == EndpointLiveness::Dead {
        return Enqueue::NoEndpoint;
    }

    if let Some(slot) = table[idx].blocked_receiver.take() {
        // A blocked receiver implies an empty queue, so this cannot fail - but if it ever did, putting
        // the receiver back matters: taking it and then not queueing anything would leave a task
        // blocked forever with nothing coming.
        return match table[idx].queue.enqueue(msg) {
            true => Enqueue::Woke(slot),
            false => {
                table[idx].blocked_receiver = Some(slot);
                Enqueue::QueueFull
            }
        };
    }

    match table[idx].queue.enqueue(msg) {
        true => Enqueue::Queued,
        false => Enqueue::QueueFull,
    }
}

/// Kernel-originated delivery that applies BACK-PRESSURE instead of dropping.
///
/// Same shape as [`enqueue_from_interrupt`] - no capability, no generation check, because the caller is
/// the kernel rather than a task holding a cap - but on a full queue it records `sender_slot` as a
/// blocked sender and returns `QueueFull`, exactly as a userspace `send` does. The caller must then
/// immediately `block_and_reschedule(BlockedOnSend)`.
///
/// This exists for the console path. Dropping on a full queue is right for an INTERRUPT (the event has
/// already happened and the driver is behind), and wrong for console output: a queue 16 deep cannot hold
/// a burst of thirty writes no matter how fast the renderer is, so the excess was lost every time
/// regardless of speed. Blocking the WRITER is the bounded-queue contract working as designed (§8.5,
/// §8.6) - the kernel itself never waits, the task that produced the output does, and it wakes with
/// `EndpointDead` if the terminal dies rather than hanging.
pub fn enqueue_from_kernel_blocking(
    endpoint: EndpointId,
    msg: &Message,
    sender_slot: usize,
) -> Result<Option<usize>, IpcError> {
    let mut table = TABLE.lock_irq();
    let idx = find_index(&*table, endpoint).ok_or(IpcError::EndpointDead)?;
    if table[idx].liveness == EndpointLiveness::Dead {
        return Err(IpcError::EndpointDead);
    }
    if let Some(slot) = table[idx].blocked_receiver.take() {
        match table[idx].queue.enqueue(msg) {
            true => return Ok(Some(slot)),
            false => {
                // A blocked receiver whose queue is full - a `Call` waiting behind a full inbox (see
                // `enqueue_locked`, `backlog/fixed/65`). The receiver keeps waiting; the writer is blocked
                // exactly as it is on the plain full path below.
                table[idx].blocked_receiver = Some(slot);
                block_sender(&mut table[idx], sender_slot, msg);
                return Err(IpcError::QueueFull);
            }
        }
    }
    match table[idx].queue.enqueue(msg) {
        true => Ok(None),
        false => {
            block_sender(&mut table[idx], sender_slot, msg);
            Err(IpcError::QueueFull)
        }
    }
}

/// Return the current queue depth for `endpoint`, or 0 if not found.
pub fn endpoint_queue_depth(endpoint: EndpointId) -> u8 {
    let table = TABLE.lock_irq();
    table.iter()
        .find(|e| e.valid && e.id == endpoint)
        .map(|e| e.queue.depth() as u8)
        .unwrap_or(0)
}

/// Messages accepted into a queue and then lost when that endpoint died.
static QUEUED_LOST: portable_atomic::AtomicU64 = portable_atomic::AtomicU64::new(0);

/// Mark the endpoint dead: bump generation, drain queue, return blocked slots.
///
/// Returns `(blocked_receiver_slot, oldest_blocked_sender_slot)` - the caller must
/// wake both (if `Some`) with `EndpointDead` via `scheduler::wake_by_slot`, then
/// drain every other blocked sender with `take_blocked_sender` the same way. Callers
/// blocked in a `Call` awaiting this endpoint are NOT returned here: the kill path
/// drains them separately with `take_call_waiter` and wakes them with `ReplyDead`.
pub fn kill_endpoint(endpoint: EndpointId) -> (Option<usize>, Option<usize>) {
    let mut table = TABLE.lock_irq();
    let idx = match find_index(&*table, endpoint) {
        Some(i) => i,
        None    => return (None, None),
    };
    table[idx].liveness   = EndpointLiveness::Dead;
    table[idx].generation = table[idx].generation.bump();

    // MESSAGES DIE WITH THE ENDPOINT, and this is where they are lost. Everything queued here was
    // ACCEPTED - the sender was told nothing was wrong, because at the time nothing was - and it goes
    // in the drain below without ever being read.
    //
    // That is the mechanism behind "supervisor: reconcile respawned X (missed death notification)": a
    // death notification is queued onto a live supervisor endpoint, the supervisor then dies, and the
    // notification is discarded here. Two earlier guesses were wrong and measurement disproved both -
    // a run with 144 such misses had ZERO full queues and ZERO sends to a dead endpoint. It was always
    // this.
    //
    // Bounded and rate-limited: an endpoint dying with a full queue is 16 messages, and a storm kills
    // many endpoints, so say the first and then every 64th.
    let discarded = table[idx].queue.len() + usize::from(table[idx].replied);
    table[idx].queue.drain();
    table[idx].replied = false;
    table[idx].landing = false;
    table[idx].awaited_call = 0;
    let rx = table[idx].blocked_receiver.take();
    // The oldest blocked sender. Any others are drained by the caller with `take_blocked_sender`,
    // which every kill path runs right after this (there can be many since backlog/90 D1).
    let tx = take_oldest(&mut table[idx]).map(|(slot, _)| slot);
    // Said after the table is released: a serial line is ~9 ms on the ARM ports, and every send on
    // every core waits on this lock (backlog/90 D28).
    drop(table);
    if discarded > 0 {
        let n = QUEUED_LOST.fetch_add(discarded as u64, core::sync::atomic::Ordering::Relaxed)
            + discarded as u64;
        if n <= discarded as u64 || n % 64 < discarded as u64 {
            crate::kprintln!(
                "kernel: endpoint {} died holding {} unread message(s) - they are LOST ({} total); a death notification among them is why a service comes back on the reconcile sweep rather than promptly",
                endpoint.0, discarded, n);
        }
    }
    (rx, tx)
}

// ---------------------------------------------------------------------------
// Private helpers.
// ---------------------------------------------------------------------------

/// Linear scan to find the index of a valid entry with the given id.
fn find_index(table: &[RoutingEntry; MAX_ENDPOINTS], id: EndpointId) -> Option<usize> {
    for (i, entry) in table.iter().enumerate() {
        if entry.valid && entry.id == id {
            return Some(i);
        }
    }
    None
}

fn check_live(entry: &RoutingEntry, cap_gen: Generation) -> Result<(), IpcError> {
    if entry.liveness == EndpointLiveness::Dead {
        return Err(IpcError::EndpointDead);
    }
    if !cap_gen.matches(entry.generation) {
        return Err(IpcError::EndpointDead);
    }
    Ok(())
}
