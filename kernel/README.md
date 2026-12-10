# kernel/

The kernel crate: a bare-metal `#![no_std]` binary, built once per ISA. `arch::imp` aliases the one
directory under `src/arch/` being built. Its scope is the six responsibilities of CLAUDE.md 4.3 and
nothing in 4.4; a module beyond the `mod` list at the top of `src/main.rs` needs a reason from 4.3.

## Build and test

```bash
py scripts/board.py pi2|pi4|visionfive|x86             # a bootable image for any port
cargo build -p kernel --target x86_64-unknown-none     # x86-64 alone; osdev does this for you
cargo test -p kernel --lib                             # host tests (src/lib.rs)
```

Each port has its own linker script (`kernel*.ld`), chosen in `build.rs`. `src/lib.rs` compiles the
pure logic for the host; `tests/host-ipc` runs the real routing and naming files there. Mutation
survivors are a ratchet in `mutants-survivors.txt` (`scripts/mutants_check.py`).

## Where things live

| Module | CLAUDE.md | `unsafe` |
|---|---|---|
| `arch/<isa>` | 4.1, 11, 12 | permitted (see `kernel/src/arch/README.md`) |
| `memory/`, `capability/`, `smp/` | 10, 7, 9 | permitted |
| `ipc/`, `invariants/`, `bootcon/`, `log.rs`, `clock.rs`, `elf_flags.rs` | 8, 22, 11.4 | none |
| `task/`, `syscall/`, `interrupt/`, `main.rs`, `loader.rs` | 9, 14, 8.2, 12 | grandfathered |

## Before you change it

- **`unsafe`** (CLAUDE.md 18): new blocks go in a permitted layer, usually `arch/`, behind a safe
  `fn`, each with a `// SAFETY:` comment. The grandfathered counts are frozen in
  `audits/unsafe-audit.md`; `scripts/unsafe_check.py` fails on any increase.
- **`bootcon/` is not a terminal** (CLAUDE.md 11.4). It draws ASCII and discards escapes; the terminal
  is the `console` service. It has no `unsafe`: the arch hands it the framebuffer as a slice, and owes
  `arch::imp::fb_commit` to publish a written rectangle. The kernel stops drawing when the framebuffer
  is granted (`release`) and takes it back on that task's death (`reclaim_on_death`) or a panic
  (`reclaim_for_panic`).
- **The operator control channel is a service**, `services/control`. The kernel only hands out COM2
  bytes through `InspectKernel` query 21 (INTROSPECT-gated, since a read consumes the byte) and the
  gated `FireIrq` syscall.
- **A panic halts every core** (CLAUDE.md 6.2, 19): `KERNEL PANIC: {info}` to serial and the log ring,
  then `halt_all_cores()`. The reason is not kept across a reboot.
