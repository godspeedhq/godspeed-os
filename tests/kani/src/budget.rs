// SPDX-License-Identifier: GPL-2.0-only
//! The memory budget's arithmetic, `kernel/src/task/budget.rs` as it ships (MISCIS-Lean MEM-L6:
//! a task's `AllocMem` count never passes its limit). Every input is symbolic: any charge already made, any size a
//! task can pass (`u64::MAX` included), and any limit (`u64::MAX` included).
//!
//! **No precondition on the limit.** Until 2026-12-11 these harnesses assumed `limit < u64::MAX`: at that one
//! limit Kani found both properties false, because a wrapping rounding was taken as `u64::MAX` and a wrapping
//! sum saturated. `claim` now refuses both (`checked_add`), and the assumption is gone (backlog/90 D43).

use crate::task::budget::{claim, PAGE};

/// A granted claim keeps the task within its limit: what was charged plus the claim is at most the limit.
#[kani::proof]
fn budget_claim_stays_within_the_limit() {
    let (already, limit, size): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    if let Some(aligned) = claim(already, limit, size) {
        let total = already.checked_add(aligned);
        assert!(total.is_some(), "the charge overflowed");
        assert!(total.unwrap() <= limit);
    }
}

/// A granted claim is whole pages and covers the request, with less than a page to spare.
#[kani::proof]
fn budget_claim_is_whole_pages_covering_the_request() {
    let (already, limit, size): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    if let Some(aligned) = claim(already, limit, size) {
        assert!(aligned % PAGE == 0);
        assert!(aligned >= size);
        assert!(aligned - size < PAGE);
    }
}

/// A refusal is only ever for a claim that would pass the limit: a request that fits in whole pages is granted.
#[kani::proof]
fn budget_claim_refuses_only_past_the_limit() {
    let (already, limit, pages): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(pages <= u64::MAX / PAGE);
    let size = pages * PAGE;
    kani::assume(already <= limit && size <= limit - already);
    assert_eq!(claim(already, limit, size), Some(size));
}
