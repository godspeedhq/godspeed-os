# osdev/

The host-side developer CLI (CLAUDE.md 17): builds the x86-64 kernel and services, boots them in
QEMU, runs the test suites (CLAUDE.md 22), writes disk images and validates contracts. It is a host
binary, so it builds without `--target`:

```
cargo run -p osdev -- <command>
```

The other ports build through `scripts/board.py` (CLAUDE.md 5).

## Every build path is gated

`osdev build` (and so `osdev run`), `osdev image`, `osdev shell` and `osdev test` call
`commandment_check` first: every script in `EXTRA_CHECKS` (`src/main.rs`), then
`scripts/commandments.py --selftest` and `scripts/commandments.py`. Any failure stops the command.
Python must be on PATH as `python`. `EXTRA_CHECKS` is the one list: `scripts/build_gates.py` and
`scripts/conform.py` read it from `src/main.rs`, so a new checker is added here. Removing or weakening one
is a constitutional change (CLAUDE.md 21).

## Commands

| Command | What it does |
|---------|--------------|
| `osdev build` | Build every service, then the supervisor, then the kernel that embeds them |
| `osdev run [--smp N]` | Build `build/os.img` and boot it in QEMU; serial to `build/serial.log` |
| `osdev shell [--smp N]` | Boot the bare-metal build with the shell on stdin/stdout (Ctrl-A X quits) |
| `osdev restart <service> [--core N]` | Restart a service in a running `osdev run`, over its control channel (TCP 5555) |
| `osdev logs <service>` | Tail `build/serial.log`, printing new lines that contain `<service>:` |
| `osdev test <suite>` | Run a test suite; see below |
| `osdev image [--mode M]` | Write the UEFI image `build/os-usb.img`; `cmd_image` lists the modes |
| `osdev validate` | Validate every contract against the schema (`contracts/README.md`) |
| `osdev conform` | Forward to `scripts/conform.py` (`docs/conformance.md`) |
| `osdev mkfs <image>` | Format an image as an empty GSFS disk |
| `osdev script-disk <out> <script.gsh>` | A GSFS data disk with a script baked in, to `run` on hardware |

`osdev new`, `publish`, `status` and `caps` are `todo!()` stubs (CLAUDE.md 17).

## Test suites

`cmd_test` in `src/main.rs` is the full list; `scripts/doc_command_check.py` reads it, so a suite a
document names must exist there. The CLAUDE.md 22 categories (`identity`, `property`, `fuzz`,
`stress`, `perf`, `adv`, `chaos`, each with a `-brutal` variant) are `TestSpec` tables in
`src/validator.rs`; identity Tests 12-14 are `iommu`, `fs-restart` and `file-cap`. Shell-driven suites
(`src/shell_test.rs`) type at `gsh>` over QEMU's serial socket. `fs-all` runs the filesystem sweep
(`SUITES` in `run_fs_all_tests`; not every `fs-*` suite is in it), and `fs-model` compares
the real shell against `src/fs_model.rs`, a model that shares no code with `fs`. Package
suites install the signed fixtures in `fixtures/` (`fixtures/README.md`).

QEMU is `qemu-system-x86_64` on PATH, or on Windows its default install path (`qemu_binary` in
`src/qemu.rs`). Serial logs land under `build/tests/`. Timeouts assume KVM; without it they scale
up, or by `GODSPEED_TIMEOUT_SCALE` (`timeout_scale` in `src/qemu.rs`).

## Traps

- **The host GSFS writer must match `services/fs`.** `format_superblock` and `gsfs_add_file` in
  `src/main.rs` write the on-disk format of `docs/persistence.md`; change one, change both.
  The writer bakes only contiguous files into a fresh disk; the fragmented path is `fs`'s alone.
- **Every build mode compiles a different supervisor.** Each `cmd_build_*` calls `clean_supervisor`
  before building the supervisor, so the kernel re-embeds the right one; a new mode must do the same.
- **`build/os.img` (QEMU) and `build/os-usb.img` (hardware) are different files.** For a hardware
  image, `cargo clean --target x86_64-unknown-none` before `osdev image`: an incremental kernel can
  boot in QEMU and be refused by real UEFI firmware.

## The hardware image

`osdev image` defaults to the `bare-metal` mode: the daily-driver services with no ping, pong or
probes (probes need QEMU's control port). It needs `tools/limine/BOOTX64.EFI`, which is not committed
(take it from a Limine release). Write it with Rufus in DD mode or `dd`; serial is 115200 8N1.
