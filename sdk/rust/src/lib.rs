// SPDX-License-Identifier: MIT OR Apache-2.0
//! GodspeedOS service SDK.
//!
//! The layer under `gs`: the typed wrappers around kernel syscalls, and every `unsafe` line outside the
//! kernel. A program is written on `gs` (`stdlib/rust`), which is built on this crate; only the
//! supervisor, `probe` and `fault-test` depend on it directly (`scripts/SDK-DEPENDENCY.baseline.txt`).
//! The libraries beside it, which are not the SDK, live in `lib/`.
//!
//! # A service, whole
//!
//! Everything a service is fits in one picture, and it is worth having in your head before reading
//! any module here.
//!
//! ```text
//!   contracts/ping.toml         what the service ASKS for, in writing
//!     ipc_send    = ["pong"]
//!     ipc_receive = ["ping"]
//!     log_write   = true
//!            │
//!            │   the supervisor spawns it with a spawn REQUEST (its spawn
//!            │   row, held to this contract by contract_check), and the
//!            │   KERNEL mints exactly what that request grants. Not one more.
//!            │   The kernel never reads the contract (CLAUDE.md 13.6).
//!            ▼
//!   ┌──────────────────────────────────────────────────────────┐
//!   │  ServiceContext        the only door to the outside      │
//!   │                                                          │
//!   │  ctx.log(..)      ctx.try_send(..)     ctx.recv()        │
//!   │  ctx.alloc_mem(..)   ctx.spawn(..)     ctx.mmio()        │
//!   └──────────────────────────────────────────────────────────┘
//!            │
//!            ▼
//!   fn service_main(ctx) -> !      a loop that never returns
//! ```
//!
//! Three consequences, and they are the whole model:
//!
//! - **What the spawn request did not grant, the service cannot do.** There is no ambient authority to
//!   fall back on: no root, no inherited handles, no global namespace. A call whose capability was
//!   never granted returns `CapNotHeld` - it does not fail late or half-succeed.
//! - **`ServiceContext` is the only way out.** Everything crossing the boundary goes through it, so
//!   the answer to "what can this service reach?" is its spawn request plus this type, and nothing
//!   else needs reading to be sure. (The contract is where a reviewer reads that request, and the
//!   checkers hold the two together.)
//! - **Failure is a value, never a surprise.** `EndpointDead`, `CapRevoked`, `AllocDenied` are
//!   ordinary `Result`s a service is expected to handle: a peer that died is reacquired by name and
//!   the work retried. Services are killed and restarted routinely, including by the chaos suite, so
//!   this path is the common one rather than the exception.
//!
//! `examples/ping` is the whole of the above in about forty lines, contract included.
//!
//! # Where the unsafe lives
//!
//! Service code contains none. §18.1 designates `syscall.rs`, `mmio.rs`, `dma.rs` and
//! `adversarial.rs`; in practice the largest holder is `service_context.rs` (77 lines) with `ipc.rs`
//! (8), both recorded as GRANDFATHERED FLOORS by §18.5's 2026-09-12 amendment and the three
//! amendments after it (`audits/unsafe-audit.md` has the counts) - nearly all of them are
//! `unsafe { raw_syscall(..) }` call sites, and they may rise only by a §18.5 amendment. Every block carries a SAFETY
//! argument. (This said the unsafe "is confined to `syscall.rs`, `mmio.rs` and `dma.rs`", which left
//! the largest holder unnamed.) `scripts/unsafe_check.py` fails the build on an `unsafe` in any
//! service, which is what keeps that true rather than merely intended.

// `no_std` for the real (target) build; under `cargo test` we build for the host with
// `std` so the pure-logic modules (e.g. `hid`) can have unit tests.
#![cfg_attr(not(test), no_std)]

pub mod adversarial;
pub mod capability;
pub mod dma;
pub mod console_signal;
pub mod ipc;
pub mod memory;
pub mod mmio;
pub mod record;
pub mod service_context;
/// IPC trace emission - the client half of the trace ring `events` holds (`utilities/47_events.md`).
pub mod trace;
pub mod usbfn;
pub(crate) mod syscall;

pub use capability::{CapHandle, CapError};
pub use dma::Dma;
pub use ipc::{Message, IpcError};
pub use mmio::{Framebuffer, Mmio};
pub use record::{Table, Value, RecordSink, parse_predicate};
pub use service_context::{ServiceContext, TaskStat, CapInfo, Datetime, ClockSource, ReqOutcome, DeadlineOutcome};

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Cap(CapError),
    Ipc(IpcError),
    NotFound,
    InvalidArgument,
    /// A spawn named a task that is already running: one name is one task (`spawn_image`).
    AlreadyRunning,
}

impl From<CapError> for Error {
    fn from(e: CapError) -> Self { Error::Cap(e) }
}

impl From<IpcError> for Error {
    fn from(e: IpcError) -> Self { Error::Ipc(e) }
}

/// A panicking service must DIE, not spin.
///
/// This was `loop {}`, and that one line quietly disabled the whole recovery model. `panic = "abort"`
/// means a panic reaches here; spinning in ring 3 means the task never dies, and everything downstream
/// depends on death:
///
///   - the endpoint's generation is never bumped, so a peer blocked in `call` NEVER receives
///     `ReplyDead` (8.6) - the failure-truth Commandment VIII exists to deliver simply never arrives;
///   - the kernel never notifies the supervisor, so the service is NEVER restarted, however carefully
///     it was added to the watched set;
///   - nothing prints, so an operator sees a service that is "running" and answering nothing;
///   - the liveness watchdog cannot help - the task is preempted normally, so the CORE is fine.
///
/// A panic in `fs`, `block-driver` or a USB driver therefore converted the entire storage chain into a
/// permanent silent hang. That is the Rule Above The Rules inverted: the one thing nothing above the
/// kernel may do is wedge the machine, and this made a panic do exactly that.
///
/// So: say what happened, then FAULT deliberately. There is no self-terminate syscall (a service
/// cannot ask to be killed), and a ring-3 fault is the sanctioned way a task ends - the kernel kills
/// it, reclaims its frames, bumps its endpoint generation and notifies the supervisor, which is
/// precisely the path a page-faulting service already takes. `adversarial::fault_null_read` exists for
/// this exact purpose and carries the SAFETY argument, so the unsafe stays in the module 18.1 permits
/// it in rather than appearing here.
///
/// The log comes first and is deliberately short: `log` truncates at 256 bytes, and a panic message
/// with a long file path can exceed that.
#[cfg(not(test))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // `ServiceContext` is a zero-sized handle (`_private: ()`) whose methods read the kernel-written
    // context block, so one can be made here without threading it through the panic path.
    let ctx = crate::service_context::ServiceContext::for_panic();
    ctx.log_fmt(format_args!("PANIC in service: {}", info));
    ctx.log("service panicked - faulting so the kernel kills and the supervisor restarts it");
    crate::adversarial::fault_null_read();
    // Unreachable on a conforming kernel: the fault above kills this task. If a kernel ever failed to,
    // spinning is still wrong but it is what is left - and the two lines above already said so.
    loop {}
}
