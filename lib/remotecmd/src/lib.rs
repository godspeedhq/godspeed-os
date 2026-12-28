// SPDX-License-Identifier: Apache-2.0
//! What a shell serving another machine asks the service that holds the connection for (`backlog/148`).
//!
//! The shell asks and `remote` answers, one request at a time, so neither can block the other (CLAUDE.md 8.9), and
//! `remote` works on its connection only while a request of the shell's is in its hand.
//!
//! ```text
//! [START, wait_ms:u16]   ->  [OPEN, rows:u16, cols:u16]   somebody has logged in
//!                            [NOT_YET]                    nobody came; ask again
//! [KEYS,  wait_ms:u16]   ->  [OPEN, rows:u16, cols:u16, key..]   what was typed, none when nothing came in time
//! [WRITE, byte..]        ->  [OPEN, taken]                1 when the bytes were taken, 0 to offer them again
//! [DONE, status]         ->  [OPEN]                       the shell has finished: end the session, with this result
//! ```
//!
//! Both sizes are the caller's terminal as it is then. `START`'s answer ends with a command when the caller asked for one command and not a shell. Any of them answers
//! `[OVER]` when the session has ended. Numbers are little-endian.
//!
//! The `remote` command asks with `[ASK, words..]` and is answered `[OPEN, text..]`, or `[REFUSED, why..]`.
#![no_std]
#![deny(unsafe_code)]

pub const START: u8 = 1;
pub const KEYS: u8 = 2;
pub const WRITE: u8 = 3;
pub const DONE: u8 = 4;
pub const ASK: u8 = 5;

pub const OPEN: u8 = 0;
pub const OVER: u8 = 1;
pub const NOT_YET: u8 = 2;
/// Not done, and the rest of the answer says why.
pub const REFUSED: u8 = 3;

/// The most keys one [`KEYS`] answer carries.
pub const KEYS_MAX: usize = 128;
/// The most bytes one [`WRITE`] carries.
pub const WRITE_MAX: usize = 1024;
/// The longest command a caller may ask for.
pub const COMMAND_MAX: usize = 512;
/// The port listened on unless told otherwise: SSH's own.
pub const PORT: u16 = 22;
/// How much longer than a request's own wait the shell allows for the answer.
pub const MARGIN_SECS: i64 = 10;
