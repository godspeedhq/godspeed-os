# sdk/rust/ - edit-time traps

- Put new `unsafe` only in `syscall.rs`, `mmio.rs`, `dma.rs`, `memory.rs` or `adversarial.rs`, and update
  that file's row in `audits/unsafe-audit.md`; any other file, or a grandfathered count that rises, fails
  `scripts/unsafe_check.py` (a rise needs a CLAUDE.md 18.5 amendment).
- Give every `unsafe` block a `// SAFETY:` comment (CLAUDE.md 18.3; enforced by review, not a script).
- Give a new public item that ordinary services use a `gs` route, or `scripts/stdlib_gap_check.py` fails.
- Changing or removing anything `gs` re-exports from here (`record::Table` and its methods, `CapHandle`,
  ...) fails `scripts/surface_check.py` until `--accept-break "<reason>"` records it (docs/compatibility.md).
- Start every new `.rs` file with `// SPDX-License-Identifier: Apache-2.0`, or `scripts/spdx_check.py` fails.
- Keep the crate `no_std` with no allocator; memory beyond the stack is `alloc_mem` (CLAUDE.md 26.6.1).

More: README.md in this directory.
