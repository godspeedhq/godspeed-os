// SPDX-License-Identifier: MIT OR Apache-2.0
//! A display's FRAMEBUFFER: the screen's memory the kernel granted at spawn, to the one task that owns the
//! display (CLAUDE.md 11.4, "Ownership transfers to the service when the kernel GRANTS it").
//!
//! The same grant the SDK's `ctx.framebuffer()` returns, in the shape the promise covers, as
//! [`crate::driver::registers`] is for a register window. A framebuffer is addressed in bulk - whole rows,
//! a full-screen clear - so it is a byte SLICE with its geometry, not word accessors, and the renderer above
//! it is ordinary bounds-checked Rust: a wrong offset paints nothing rather than corrupting memory. The one
//! `unsafe` it costs is in the SDK's audited layer (CLAUDE.md 18.1). [`Framebuffer`] is the SDK's type,
//! re-exported, not a wrapper, and it is not `Copy`: there is one route to those bytes.
//!
//! What it is not: a display API. Drawing, fonts, the terminal and the cursor are the `console` service's
//! (`docs/console-service.md` 9), exactly as a register's meaning is its driver's.
//!
//! ```ignore
//! let Some(mut fb) = gs::driver::framebuffer(&ctx) else {
//!     ctx.log("display: no framebuffer was granted - nothing to render");
//!     gs::ipc::park(&ctx)
//! };
//! fb.bytes_mut().fill(0);
//! ```

#[cfg(not(test))]
use godspeed_sdk::service_context::ServiceContext;

#[cfg(not(test))]
pub use godspeed_sdk::Framebuffer;

/// This task's framebuffer, or `None` when the spawn granted none: no display on the machine, or a task
/// that does not own it. Asked once - the mapping is the task's for its life, and a second handle to the
/// same bytes is what the type exists to prevent.
#[cfg(not(test))]
pub fn framebuffer(ctx: &ServiceContext) -> Option<Framebuffer> {
    ctx.framebuffer()
}
