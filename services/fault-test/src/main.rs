// SPDX-License-Identifier: GPL-2.0-only
// 18.2: `unsafe` is FORBIDDEN outside the four kernel layers and the SDK`s audited ABI.
// `unsafe_check.py` greps for it; this makes the COMPILER refuse it. `deny` rather than `forbid` for
// exactly one reason: the exported `service_main` symbol needs `#[allow(unsafe_code)]`, because a
// `#[no_mangle]` declaration is itself covered by this lint.
#![deny(unsafe_code)]
//! `fault-test` - takes one deliberate user-mode fault, so a test image PROVES the kernel kills the
//! faulting task and keeps running instead of halting the core.
//!
//! It exists because the AArch64 fault handler once parked the core on any userspace fault, and that hole
//! was invisible for the whole port: a recovery path nobody has ever seen run is indistinguishable from one
//! that does not exist. Forcing the condition is the only evidence that counts.
//!
//! What a passing run shows: this service's first line, then the kernel's `EL0 fault - killing the task`
//! (on AArch64; each port words its own), and NOT this service's second line. The machine goes on to a
//! prompt. Embedded only in the supervisor's `fault-test` build (`pi4_build.py --el0-fault-test`).
//!
//! It is its own crate so that no production service names the SDK, even in a test build: the fault
//! lived in `net-stack` until 2026-12-10 (backlog/71 step 2). The null read is the SDK's test-only
//! `adversarial` module (CLAUDE.md 18.1); everything else is `gs`. A panic would take the same read, and
//! Commandment V refuses one.

#![no_std]
#![no_main]

extern crate godspeed as gs;
use gs::ServiceContext;

#[allow(unsafe_code)] // the exported entry symbol - see the crate attribute
#[no_mangle]
pub extern "C" fn service_main(ctx: ServiceContext) -> ! {
    ctx.log("fault-test: taking a deliberate null read; the kernel must kill ME, not the machine");
    godspeed_sdk::adversarial::fault_null_read();
    ctx.log("fault-test: STILL ALIVE after a null read - the kernel did NOT fault-kill this task");
    // Only reached if the kernel failed to kill this task. Park, so the failure line above is the last
    // word and the core can still halt.
    gs::ipc::park(&ctx);
}
