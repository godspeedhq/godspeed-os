# GodspeedOS

> Small enough to understand. Rigorous enough to trust.

A capability-based microkernel operating system written in Rust. Every privileged action needs an explicit,
unforgeable capability; services live in isolated address spaces; failures are loud; nothing is ambient.

**[Documentation](https://godspeedhq.github.io/godspeed-os/)** · **[Standard library API](https://godspeedhq.github.io/godspeed-os/api/godspeed/)** ·
**[SDK API](https://godspeedhq.github.io/godspeed-os/api/godspeed_sdk/)** · **[Releases](https://github.com/godspeedhq/godspeed-os/releases)**

- **New here?** [GETTING_STARTED.md](GETTING_STARTED.md) takes you from nothing to a running service.
- **Writing software without building the OS?** [godspeed-cli](https://github.com/godspeedhq/godspeed-cli) makes
  and publishes a service, utility, app, driver or library, installed with `godspeed fetch` and `godspeed install`;
  [godspeed-gdcs](https://github.com/godspeedhq/godspeed-gdcs) tests driver packages.
- **Contributing?** [CONTRIBUTING.md, "Learn from a real change"](CONTRIBUTING.md#learn-from-a-real-change).

## The shape of it

```
 applications   shell  observe  chaos  edit  examples ...
 services       fs  net-stack  console  events  time ...
 drivers        block-driver  nic-driver  xhci  ehci  dwc2 ...   (userspace services)
 ------------------------------------------------------------------------------------
 trusted root   supervisor: spawns and restarts every service; itself restartable
 ==================================================================== ring 0 ========
 kernel         memory isolation · IPC · scheduling · capabilities ·
                interrupt routing · SMP routing          (MISCIS: six, and no more)
 arch/<isa>     the only code that knows the machine, behind the `arch::imp` seam
```

The kernel spawns one service, the supervisor; everything else is spawned and restarted by it, and the kernel
respawns the supervisor. Only the kernel cannot be restarted. Drivers are ordinary services holding only the
device they were granted. The law behind all of this is [CLAUDE.md](CLAUDE.md) (4.3 for the six
responsibilities, 6 for what is trusted, 7 and 8 for capabilities and IPC).

## State

| Target | Status |
|---|---|
| x86-64 (HP T630, Dell Wyse 5070) | Full OS on hardware, IOMMU-confined drivers |
| AArch64 (Raspberry Pi 4) | Full OS on hardware |
| 32-bit ARM (Raspberry Pi 2) | Full OS on hardware |
| RISC-V 64 (StarFive VisionFive 2 Lite) | Full OS on hardware, no audio output |
| RISC-V 32, LoongArch 64, s390x | Stubs: compile; the first two boot to their UART, s390x is big-endian |

Every full port is held to the same bar: `selfcheck`, `chaos max-carnage`, `selfcheck`, a USB hotplug,
`selfcheck`, with no failure, panic or wedge. [docs/multi-arch.md](docs/multi-arch.md) has the evidence and
[docs/porting.md](docs/porting.md) says how to add an ISA.

## Build and boot

**Requirements:** Rust nightly, pinned in `rust-toolchain.toml` (rustup installs it); QEMU on your PATH;
Python 3.8 or newer on your PATH as `python` (the floor is `FLOOR` in `scripts/python_floor_check.py`); an
x86_64 host (Linux, macOS or Windows). `osdev build` runs the checkers in `scripts/` and refuses to build if one cannot run.

**Limine, once.** Its binaries are not committed. From the Limine release named by `LIMINE_VERSION` in
`.github/workflows/release.yml`, copy `BOOTX64.EFI`, `limine-bios.sys` and the host tool (`limine`, or
`limine.exe` on Windows) into `tools/limine/`.

```bash
cargo run -p osdev -- build              # kernel and every service (every command: CLAUDE.md 17)
cargo run -p osdev -- run --smp 4        # boot in QEMU on four cores
cargo run -p osdev -- test identity      # the identity suite (CLAUDE.md 22)
py scripts/conform.py [--check]          # every gate; --check changes nothing (codes: docs/conformance.md)
```

**Real hardware.** `cargo run -p osdev -- image` writes `build/os-usb.img`, a UEFI image for a USB stick
(`build/os.img` is the BIOS image QEMU boots). Build it clean (`cargo clean --target x86_64-unknown-none`
first) and copy it before `osdev run` or `osdev test` rebuilds the kernel: an incrementally built kernel can
boot in QEMU and still be refused by real firmware. Flash it in DD mode and boot in UEFI mode; serial is
115200 8N1. Board images for the Pis and the VisionFive come from `py scripts/board.py pi2|pi4|visionfive`,
which ends by saying what to copy where.

## Where to read next

[CLAUDE.md](CLAUDE.md) is the constitution: when it and the code disagree, the code is wrong.
[COMMANDMENTS.md](COMMANDMENTS.md) is the same law in ten lines, [docs/README.md](docs/README.md) indexes the design
notes, [examples/README.md](examples/README.md) gives worked services in reading order, and
[GLOSSARY.md](GLOSSARY.md) the abbreviations.

```
kernel/      the microkernel; arch/<isa>/ is the only part that knows the machine
services/    system services and drivers (supervisor, fs, shell, xhci, ...)
stdlib/rust  `gs`, the standard library      sdk/rust      the layer under it: syscalls, MMIO, DMA
lib/         usb, wifi, audio, tls, ...       contracts/    the schema a service contract is checked against
osdev/       the build, run and test CLI      scripts/      the enforcement layer, and board image builds
examples/    teaching services                utilities/    one specification per shell utility
tests/       test suites and proofs           verification/ how the kernel is checked
docs/        design notes                     backlog/      open items, with their evidence
audits/      dated evidence                   milestones/   what was achieved, and when
boot/        per-board boot files             nonfree/      vendor firmware, with licence and digest
website/     the documentation site           editors/      gsh syntax highlighting
```

## Licence

Split-licensed: a copyleft core and a permissive ecosystem ([NOTICE](NOTICE), [docs/licensing.md](docs/licensing.md)).
The kernel and the supervisor are GPL-2.0-only ([LICENSE](LICENSE)). The SDK, the standard library and the libraries
under `lib/` are `MIT OR Apache-2.0`, and the services, drivers, tools, examples and documentation are Apache-2.0, so
a program written against them is free of the kernel's copyleft. Three WiFi and USB drivers and `godspeed-pm` stay
GPL-2.0-only for now; the licensing page says why. Every licence text is in [LICENSES/](LICENSES).
