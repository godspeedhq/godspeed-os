// SPDX-License-Identifier: GPL-2.0-only
// A real directory, so the relative `#[path]` resolves on Linux as well as Windows (tests/kani says why): an inline
// module's path is taken from a folder of its name, and Linux will not walk `..` out of a folder that does not exist.
#[path = "../../../../kernel/src/interrupt/route.rs"]
pub mod route;
