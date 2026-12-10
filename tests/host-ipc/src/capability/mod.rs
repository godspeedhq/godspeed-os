// SPDX-License-Identifier: GPL-2.0-only
#[path = "../../../../kernel/src/capability/cap.rs"]
pub mod cap;
#[path = "../../../../kernel/src/capability/generation.rs"]
pub mod generation;
#[path = "../../../../kernel/src/capability/rights.rs"]
pub mod rights;
// The kernel's value (kernel/src/capability/delegated.rs, DELEGATED_BASE), where the endpoint ids end and
// delegated resources begin; host_test_check.py checks they agree. The rest of delegated.rs needs the capability table.
pub mod delegated {
    pub const DELEGATED_BASE: u64 = 4096;
}
