# sdk/rust/

The GodspeedOS SDK, crate `godspeed-sdk` (`godspeed_sdk`): the layer between a program and the kernel.
It holds the syscall wrappers, the `ServiceContext` every entry point receives, and the audited `unsafe`
that CLAUDE.md 18.1 designates. Its one dependency is `lib/supcmd`, the supervisor's message format,
re-exported from `service_context`.

**Programs are not written against this crate. They are written on `gs`**, the standard library
(`stdlib/rust`, crate `godspeed`), which depends on this one. Start at `GETTING_STARTED.md` and
`website/src/stdlib.md`. A crate may list `godspeed-sdk` only if `scripts/SDK-DEPENDENCY.baseline.txt`
names it with a reason (`scripts/sdk_dependency_check.py`), and `scripts/one_way_check.py` refuses a raw
SDK call that `gs` covers, naming the `gs` call to use (`--report` lists them). Where `gs` lacks
something, the gap is closed in `gs`, not by reaching past it.

## What is where

- `service_context.rs` - `ServiceContext`: logging, named capabilities, requests, spawning,
  introspection, the hardware grants, and `SpawnRequest` (the `SpawnImage` ABI, CLAUDE.md 14.1).
- `ipc.rs`, `capability.rs` - `Message` (at most 4 KiB, CLAUDE.md 8.5), send/recv/call, `CapHandle`.
- `syscall.rs` - `raw_syscall`, one per ISA, `pub(crate)` so no program can name it.
- `mmio.rs`, `dma.rs`, `memory.rs` - safe access to a granted register window, DMA arena, or this
  task's own pages (18.1).
- `adversarial.rs` - test-only fault and fuzz primitives (18.1); the panic handler also dies through it.
- `record.rs` - `Table`, the typed value a pipe carries (`docs/records.md`, `docs/pipes.md`), with its
  renderers and its binary codec. `gs::record` re-exports it unchanged. A program joins a record pipe by
  `encode`-ing a `Table` into the pipe (`examples/roster`); overflow is loud, never silent.
- `trace.rs` - IPC trace emission; a program traces only if its spawn request gave it a send cap to
  `events`.
- `console_signal.rs`, `usbfn.rs` - shared numbers: console signals a keyboard driver pushes and the
  shell acts on, and the USB function protocol's numbers (`gs::driver::bus` speaks them; `godspeed_wifi::usbfn`
re-exports them).

## What a program reaches here directly

What `gs` does not wrap, chiefly `ctx.log` and `ctx.log_fmt(format_args!(..))` (the kernel floor, CLAUDE.md
11.4; `log_fmt` renders through a 256-byte stack buffer and a longer line ends `...`) and spawning, plus
the few calls `one_way_check.py`'s `REPLACEMENT` table does not yet name (some power and clock calls).
`spawn(name)` and `spawn_on(name, core)` ask the supervisor and need it as a send peer, failing with
`Error::NotFound` otherwise; `spawn_image` needs `IMAGE_SPAWN`, which only the supervisor holds.

## Rules for changing it

- `#![no_std]` and no allocator; `std` only under `cargo test`. Memory beyond the stack is `alloc_mem`,
  within the spawn request's limit (CLAUDE.md 10.2).
- `unsafe` only in the files 18.1 names, plus the grandfathered call sites in `service_context.rs` and
  `ipc.rs` (18.5); `scripts/unsafe_check.py` holds the counts against `audits/unsafe-audit.md`.
- A new syscall is one more call site here and none in any program; give it a `gs` wrapper and add the
  SDK method to `one_way_check.py`'s `REPLACEMENT` table.
- Not here: a filesystem or network API (`gs::fs`, `gs::net`), threads, a heap, USB HID decoding
  (`lib/usb`), or 802.11 (`lib/wifi`).
