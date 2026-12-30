// SPDX-License-Identifier: GPL-2.0-only
//! The bytes of the attachments' places (`ipc/attach.rs`, which decides who may touch them and when).
//!
//! Every copy here is made under a `Claim`, which that file gives to one task at a time, and moves at most a page before interrupts can be
//! taken again, by the same per-port functions that copy a message and a program image.

use core::cell::UnsafeCell;
use crate::arch::imp::page_tables::PAGE_SIZE;
use crate::arch::imp::{copy_user_to_kernel, write_user_bytes};
use crate::ipc::attach::{Claim, ATTACH_MAX, PLACES};

#[repr(C, align(4096))]
struct Bytes(UnsafeCell<[u8; ATTACH_MAX]>);

// SAFETY: a place's bytes are reached only through `at`, below, with a `Claim` to them, and `ipc/attach.rs` gives out one claim to
// a place at a time, under its lock, and frees a place only when the claim is back. So two cores never use the same bytes at once.
unsafe impl Sync for Bytes {}

static BYTES: [Bytes; PLACES] = [const { Bytes(UnsafeCell::new([0; ATTACH_MAX])) }; PLACES];

/// Where byte `done` of the claimed range is, and how many may be copied from there in one go. `None` when all of it has been.
fn at(claim: &Claim, done: usize) -> Option<(*mut u8, usize)> {
    let n = claim.len().checked_sub(done)?.min(PAGE_SIZE);
    let start = claim.off().checked_add(done)?;
    if n == 0 || start.checked_add(n)? > ATTACH_MAX { return None; }
    let base = BYTES.get(claim.place())?.0.get().cast::<u8>();
    Some((base.wrapping_add(start), n))
}

/// Copy the claimed range in from the current task's memory at `src`. `false` if that memory cannot be read. Where a port's check cannot tell
/// beforehand, the fault ends the task and this does not return; its claim is then given back by `task_gone`.
pub fn copy_in(claim: &Claim, src: u64) -> bool {
    let mut done = 0;
    while let Some((to, n)) = at(claim, done) {
        if !copy_user_to_kernel(src + done as u64, to, n) { return false; }
        done += n;
    }
    done == claim.len()
}

/// Copy the claimed range out to the current task's memory at `dst`. As [`copy_in`].
pub fn copy_out(claim: &Claim, dst: u64) -> bool {
    let mut done = 0;
    while let Some((from, n)) = at(claim, done) {
        // SAFETY: `at` keeps `from..from + n` inside one place's array, whose bytes are always initialised, and the claim keeps every
        // other core out of it while it is held, which it is for the whole of this call.
        let bytes = unsafe { core::slice::from_raw_parts(from as *const u8, n) };
        if !write_user_bytes(dst + done as u64, bytes) { return false; }
        done += n;
    }
    done == claim.len()
}
