// SPDX-License-Identifier: Apache-2.0
//! Where this shell's output goes and its keys come from. Every line the shell prints and every key it reads
//! passes through here, so a shell serving another machine (`backlog/148`) differs in this file alone.
//!
//! The functions take a [`ShellCtx`], never a bare `ServiceContext`: which session it is belongs to the shell's
//! own state, and the type says so at each call.

use crate::{gs, ShellCtx};

/// Write a line.
pub fn println(ctx: &ShellCtx, s: &str) { gs::io::println(ctx, s); }

/// Write without a newline.
pub fn print(ctx: &ShellCtx, s: &str) { gs::io::print(ctx, s); }

/// Write a formatted line.
pub fn println_fmt(ctx: &ShellCtx, args: core::fmt::Arguments) { gs::io::println_fmt(ctx, args); }

/// Write formatted text without a newline.
pub fn print_fmt(ctx: &ShellCtx, args: core::fmt::Arguments) { gs::io::print_fmt(ctx, args); }

/// Wait for the next key.
pub fn key(ctx: &ShellCtx) -> u8 { ctx.inner.console_read() }

/// The next key, if one is waiting.
pub fn try_key(ctx: &ShellCtx) -> Option<u8> { ctx.inner.try_console_read() }
