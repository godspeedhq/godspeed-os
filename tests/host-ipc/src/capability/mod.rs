// SPDX-License-Identifier: GPL-2.0-only
#[path = "../../../../kernel/src/capability/cap.rs"]
pub mod cap;
#[path = "../../../../kernel/src/capability/generation.rs"]
pub mod generation;
#[path = "../../../../kernel/src/capability/rights.rs"]
pub mod rights;
// The resource table and the delegated band as they ship, so `routing::lands` and `ResourceHeld`'s owner check run
// here against the kernel's own (t18).
#[path = "../../../../kernel/src/capability/table.rs"]
pub mod table;
#[path = "../../../../kernel/src/capability/delegated.rs"]
pub mod delegated;
