// SPDX-License-Identifier: GPL-2.0-only
// Host tests over the REAL kernel IPC routing code. See Cargo.toml.
#![allow(dead_code, unused_imports, unused_macros, unexpected_cfgs)]

#[macro_export]
macro_rules! kprintln {
    ($($t:tt)*) => {{ let _ = format_args!($($t)*); }};
}

pub mod arch {
    pub mod imp {
        #[inline(always)] pub fn local_irq_save() -> bool { false }
        #[inline(always)] pub fn local_irq_restore(_was: bool) {}
        // The lock wait's clock (`smp::spinlock::Wait`): no bound here, so it keeps the spin count.
        #[inline(always)] pub fn read_cycle_counter() -> u64 { 0 }
        #[inline(always)] pub fn liveness_deadline_cycles() -> u64 { 0 }

        // `interrupt/route.rs`'s controller calls, recorded so a scenario can see what the kernel asked the
        // interrupt controller to do. Nothing here decides anything: the decisions are route.rs's.
        pub mod ioapic {
            use core::sync::atomic::{AtomicBool, Ordering};
            static MASKED: [AtomicBool; 256] = [const { AtomicBool::new(true) }; 256];
            pub fn mask_vector(v: u8) { MASKED[v as usize].store(true, Ordering::Relaxed); }
            pub fn unmask_vector(v: u8) { MASKED[v as usize].store(false, Ordering::Relaxed); }
            /// Is the line masked, as the kernel last left it? Every line starts masked, as at controller init.
            pub fn is_masked(v: u8) -> bool { MASKED[v as usize].load(Ordering::Relaxed) }
        }
        pub mod interrupts {
            use core::sync::atomic::{AtomicU64, Ordering};
            static EOIS: AtomicU64 = AtomicU64::new(0);
            pub fn send_eoi() { EOIS.fetch_add(1, Ordering::Relaxed); }
            /// End-of-interrupts sent so far.
            pub fn eois() -> u64 { EOIS.load(Ordering::Relaxed) }
        }
    }
}

pub mod smp;

pub mod capability;

pub mod task {
    pub mod scheduler {
        // The kernel's value (kernel/src/task/scheduler.rs, MAX_TASKS); host_test_check.py checks they agree.
        pub const MAX_TASKS: usize = 224;
        // What `interrupt/route.rs` asks of the scheduler: the core it runs on (for a log line), and to wake the
        // driver its notification found blocked. The wake is recorded, not performed: there is no scheduler here.
        pub fn current_core_id() -> usize { 0 }
        // Whom `capability/table.rs` names in its stale-capability line.
        pub fn current_task_name() -> &'static str { "host" }
        static WOKEN: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
        pub fn wake_by_slot(slot: usize, _status: i64) { WOKEN.lock().unwrap().push(slot); }
        /// The slots woken so far, oldest first.
        pub fn woken() -> Vec<usize> { WOKEN.lock().unwrap().clone() }
    }
    // The kernel's value (kernel/src/task/mod.rs, PEER_NAME_BYTES), the name directory's longest name;
    // host_test_check.py checks they agree.
    pub const PEER_NAME_BYTES: usize = 128;
}

// The kernel's IPC module root itself, so its endpoint-id allocator (`alloc_endpoint_id`, `free_endpoint_id`) runs
// here too; its `pub mod` lines find the kernel's routing, queue, message, endpoint and names files beside it.
#[path = "../../../kernel/src/ipc/mod.rs"]
pub mod ipc;

// The kernel's interrupt routing, as it ships (backlog/90; MISCIS-Lean `Irq.lean`, `JoinIrq.lean`).
pub mod interrupt;

/// Take interrupt `irq` as the arch layer's handler would: `route::deliver`, with interrupts masked.
pub fn take_irq(irq: u8) {
    // SAFETY: `deliver` is `unsafe` for its interrupt-context contract (IF=0, an EOI owed). Here there is no
    // interrupt and no controller: the arch calls it makes are the recording stubs above, and a scenario is
    // one thread, so nothing can interleave with it.
    unsafe { interrupt::route::deliver(irq) }
}

// ---------------------------------------------------------------------------------------------
// Helpers shared by the scenarios. They model ONLY what the dispatcher does with routing's return
// values (dispatch.rs build_message stamps sender_ep; a returned slot is a task to wake). They do
// not model the scheduler; where a scenario needs the scheduler, it says so.
//
// The `file.rs:NNN` citations in the scenarios are to the tree at 537e6861, where the 2026-10-16 audit
// wrote them and each FAILED; the code has moved since, so read them there, or follow the name.
// ---------------------------------------------------------------------------------------------

use capability::generation::Generation;
use ipc::endpoint::EndpointId;
use ipc::message::Message;

/// A message as `build_message` (dispatch.rs) would build it: payload + sender_ep stamped
/// with the sending task's primary endpoint id.
pub fn msg(tag: u8, sender_ep: u64) -> Message {
    let mut m = Message::new(&[tag]).unwrap();
    m.sender_ep = sender_ep;
    m
}

/// A message as the kernel stamps one SENT by the task owning endpoint `sender_ep` at generation
/// `sender_gen` - what a reply looks like (dispatch.rs `build_message`, backlog/90 D5).
pub fn reply(tag: u8, sender_ep: u64, sender_gen: u32) -> Message {
    let mut m = msg(tag, sender_ep);
    m.sender_gen = sender_gen;
    m
}

/// A reply to call `call` (the number `routing::begin_call` gave it), as a send on the numbered reply
/// cap makes it: stamped with its real sender, and carrying the number.
pub fn answer(call: u32, tag: u8, sender_ep: u64, sender_gen: u32) -> Message {
    let mut m = reply(tag, sender_ep, sender_gen);
    m.call = call;
    m
}

pub fn ep(id: u64) -> EndpointId { EndpointId(id) }
pub fn g(n: u32) -> Generation { Generation(n) }

/// Drain an endpoint with non-blocking dequeues (None = no receiver registration), returning tags.
pub fn drain_tags(e: EndpointId, gen: Generation) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok((m, _)) = by_value::dequeue(e, gen, None) {
        out.push(m.payload_bytes()[0]);
    }
    out
}

/// The routing calls with messages by value, for the scenarios. The kernel's own take a message by reference and
/// fill one the caller owns, so that only the bytes it holds are copied; these add nothing but the buffer.
pub mod by_value {
    use crate::{capability::generation::Generation, ipc::{endpoint::EndpointId, message::{IpcError, Message}, routing}};

    pub fn enqueue(e: EndpointId, m: Message, gen: Generation, sender: Option<usize>) -> Result<Option<usize>, IpcError> {
        routing::enqueue(e, &m, gen, sender)
    }
    pub fn enqueue_from_kernel_blocking(e: EndpointId, m: Message, sender: usize) -> Result<Option<usize>, IpcError> {
        routing::enqueue_from_kernel_blocking(e, &m, sender)
    }
    pub fn enqueue_from_interrupt(e: EndpointId, m: Message) -> routing::Enqueue {
        routing::enqueue_from_interrupt(e, &m)
    }
    pub fn dequeue(e: EndpointId, gen: Generation, rx: Option<usize>) -> Result<(Message, Option<usize>), IpcError> {
        let mut m = Message::empty();
        routing::dequeue(e, gen, rx, &mut m).map(|tx| (m, tx))
    }
    pub fn call_dequeue(
        own: EndpointId, own_gen: Generation, target: EndpointId, target_gen: Generation, slot: usize,
    ) -> Result<(Message, Option<usize>), IpcError> {
        let mut m = Message::empty();
        routing::call_dequeue(own, own_gen, target, target_gen, slot, &mut m).map(|()| (m, None))
    }
}
