// SPDX-License-Identifier: GPL-2.0-only
//! The memory budget's arithmetic (CLAUDE.md 10.2, 10.3), apart from the per-task records it reads, so that
//! `tests/kani` can check it: an `AllocMem` never charges past the task's limit, the charge is whole pages that
//! cover the request, and nothing overflows, whatever size a task asks for (MISCIS-Lean MEM-L6).

/// The page size a claim is rounded up to.
pub const PAGE: u64 = 4096;

/// `AllocMem`'s claim of `size` bytes on a task that has `already` charged against `limit`.
///
/// `Some(aligned)`: `size` rounded up to whole pages, and `already + aligned <= limit`, so the caller charges
/// `aligned`. `None`: the claim would pass the limit (`AllocDenied`), or the arithmetic would wrap - a size whose
/// rounding wraps, or a charge whose true sum passes `u64::MAX` - which is refused at every limit, `u64::MAX`
/// included (backlog/90 D43). So a granted size plus `PAGE - 1` never wraps either, which `handle_alloc_mem`'s
/// page count relies on.
pub fn claim(already: u64, limit: u64, size: u64) -> Option<u64> {
    let aligned = size.checked_add(PAGE - 1)? & !(PAGE - 1);
    if already.checked_add(aligned)? > limit { return None; }
    Some(aligned)
}
