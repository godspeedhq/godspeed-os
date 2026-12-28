// SPDX-License-Identifier: GPL-2.0-only
//! The kernel's size limits, as they ship (`kernel/src/task/limits.rs`), so the spawn-request harnesses check
//! the decoder against the kernel's real `PEER_NAME_BYTES` and `MAX_SEND_PEERS` rather than a copy of them.

#[path = "../../../../kernel/src/task/limits.rs"]
mod limits;
pub use limits::{MAX_SEND_PEERS, PEER_NAME_BYTES};
// The memory budget's arithmetic (`budget.rs` at the crate root has its harnesses).
#[path = "../../../../kernel/src/task/budget.rs"]
pub mod budget;

// `capability/table.rs` names the task whose call held a stale cap in its log line (backlog/fixed/86). `kprintln`
// formats nothing here, so the name is never read; this is the same stub `kernel/src/lib.rs` gives the host tests.
pub mod scheduler {
    pub fn current_task_name() -> &'static str { "" }
}
