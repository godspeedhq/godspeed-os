# osdev/

Host-side developer CLI (§17). Builds for the developer's machine, not the kernel target.

## Commands

| Command                     | What it does |
|-----------------------------|-------------|
| `osdev new <name>`          | **NOT IMPLEMENTED** (`todo!()`, panics). Copy `examples/00-hello` instead |
| `osdev build`               | Build kernel + all services for the bare-metal target |
| `osdev run [--smp N]`       | Boot in QEMU with N cores (default 4) |
| `osdev publish [service]`   | **NOT IMPLEMENTED** (`todo!()`, panics) |
| `osdev restart <service>`   | Restart a service in the running OS |
| `osdev logs <service>`      | Tail service log output |
| `osdev status <service>`    | **NOT IMPLEMENTED** (`todo!()`, panics). The shell's `status` does this |
| `osdev caps <service>`      | **NOT IMPLEMENTED** (`todo!()`, panics). The shell's `caps` does this |
| `osdev test identity`       | Run §22 identity test suite (24 cases: Tests 1-10 each A/B, IR1A/B, and Tests 11 and 15 one case each) |
| `osdev test identity-brutal` / `property-brutal` / `fuzz-brutal` / `stress-brutal` | Brutal variants: 6 identity (incl. 2/8/16-core SMP escalation), BP1-BP10 property, BF1-BF8 fuzz, BS1-BS10 stress (`validator.rs`) |
| `osdev test property`       | Run property tests (P1-P10) |
| `osdev test fuzz`           | Run fuzz tests (F1-F8) |
| `osdev test stress`         | Run stress tests (S1-S10) |
| `osdev test perf`           | Run performance benchmarks (B1-B10) ✅ 10/10 |
| `osdev test perf:<ID>`      | Run a single benchmark (e.g. `perf:B2`) |
| `osdev test perf-brutal`    | Run brutal performance benchmarks (BP1-BP10) ✅ 10/10 |
| `osdev test adv`            | Run adversarial / red-team tests (A1-A17) |
| `osdev test adv-brutal`     | Run brutal adversarial tests (BA1-BA10) ✅ 10/10 |
| `osdev test chaos`          | Run chaos / partial-failure tests (C1-C7, plus C1B single-core boot: 8 cases) |
| `osdev test chaos-brutal`   | Run brutal chaos tests (BC1-BC7) ✅ 7/7 |
| `osdev test shell`          | Scripted shell suite with no disk (`shell_test::run`): help, cores, status, an unknown command, and much more besides - `trace`, `hardware`, `events`, `chaos`, `net`, `wifi`, `observe`, `serve`/`sock` over a hostfwd (272 passed and 2 skipped, 2026-10-13) |
| `osdev test files`          | Files/records/pipes/`result`/`run`/`assert` over a RAW AHCI disk, plus a directory larger than one LIST_DIR reply block - listed, searched, copied and piped in full (265 checks, 2026-10-13) |
| `osdev test edit`           | Full-screen `edit` text editor (bounded piece table - files of any size): small-file open/type/backspace/newline/save (^S)/quit (^Q)/`read`-back, edit-existing, quit-with-discard, no-arg usage; **large-file** (pre-baked multi-window `/big.txt`) windowed open + insert-at-start + PageDown mid-file insert + streaming save, verified by reading the saved bytes back off the disk. 15 checks |
| `osdev test fs-corrupt`     | GSFS0008 integrity + backup superblock: corrupt the primary superblock (→ **recovers from the backup**), both copies (→ loud "no filesystem"), a root directory block (→ loud dir-CRC mismatch, no garbage), and a file **data block** (→ loud data-CRC mismatch, read refused); asserts no panic (§3.12). 14 checks |
| `osdev test fs-check`       | fsck / `drives check` (Phase G): boot a disk whose superblock free count was drifted host-side (both copies, CRC re-stamped); `drives check` rebuilds the correct free count + bitmap from the tree, reports 0 bad and says a repair was NEEDED, the file survives. 9 checks |
| `osdev test fs-ioretry`     | block I/O retry (Phase H): `io-error-test` build forces the first read/write commands to fail; block-driver retries + recovers the transient (boot self-test read succeeds, fs round-trips), no panic. 5 checks |
| `osdev test fs-large`       | Large files: write + read a 200 KiB file in streaming chunks (WriteNew/WriteAt/ReadAt), then re-verify it across a reboot on the same disk (boot 1 writes, boot 2 re-reads). Proves the streaming path + durability |
| `osdev test fs-frag`        | Extent lists / fragmentation (Phase I, GSFS0008): a `frag-test` build fills a small disk, deletes every other file to scatter free space into ~2-block gaps, then writes a 20-block file that can't fit contiguously - forcing the fragmented (`ITYPE_FILE_FRAG`) extent-list path; asserts it became fragmented, reads back exactly, and the extent list survives a reboot. 11 checks |
| `osdev test fs-journal`     | Crash-consistency: (1) a `journal-crash-test` build halts right after a transaction's commit record is durable; the next boot's mount REPLAYS it from the journal (file recovered exactly). (2) a normal build REJECTS a journal commit with a bad CRC (no replay, mounts clean). 11 checks |
| `osdev test file-cap`       | File-as-capability (§7.10, P2 / §22 Test 14): boot bare-metal + AHCI disk, create a file, run the shell `fcap <file>` self-check - open the file as a real kernel cap, read/write THROUGH it, non-escalation at the kernel layer (RO cap's WRITE invoke → CapInsufficientRights) AND the fs layer (write op under a read-validated badge → FS_DENIED), forged-handle rejected, revoke-on-close and on rename, an append-only cap that writes forward but not back, and the same properties through `gs::cap`. 16 checks |
| `osdev test shutdown`     | `docs/shutdown.md` over a RAW AHCI disk, all at the prompt: `shutdown status`, `10m`, `jobs`, a LATER one refused, `cancel`, a countdown quit with `q` and one backgrounded with `b`, `background` refused in the last minute, then the deadline left to fall due - the kernel fires it, `power` counts down and has `fs` quiesce, and QEMU must switch itself off within 5 s of it (ACPI S5, no halt fallback, no panic). Also `shutdown 0` refused for what it is, a 70 s countdown that warns at 1m without announcing itself again, and a cancel after the tidy-up that lets a write straight through; on serial, no log line joined onto the shell's open countdown line, and no request for a `copier` that is not running. And `reboot` on the same deadline (2026-10-15): status, a 10m one in `jobs` (with `no other jobs` under it), a later one refused, a shutdown refused while it is pending and the other way round, a countdown quit, and a plain `reboot` that falls due, tidies up and comes back to a prompt. 56 checks |
| `osdev test fs-compat`      | GSFS0008 feature-flag policy (Phase L): three disks each carry an unknown bit in a different superblock feature mask (CRC re-stamped) - an unknown `incompat` bit → mount REFUSED loudly; an unknown `ro_compat` bit → mount READ-ONLY (reads work, writes refused); an unknown `compat` bit → mount NORMALLY. Proves the format can evolve past 0008 without a reformat. 12 checks |
| `osdev test fs-scrub`       | Read-only integrity sweep (Phase K): a disk with one clean file + one whose data block was flipped host-side; `drives scrub` reports `1 bad`, a second scrub still reports `1 bad` (proves it's read-only - repaired nothing), the clean file is untouched, no panic. 6 checks |
| `osdev test fs-djournal`    | Opt-in data journaling (Phase J): a `data-journal-test` build issues a **journaled** `write_at` (`OP_WRITE_AT_J`) that halts right after its commit record - the chunk's data lives only in the journal, home blocks still zero - and the next boot REPLAYS the data home. A correct read proves the journal supplied it (a zero block fails the data CRC), so the chunk was crash-atomic, not torn. 7 checks |
| `osdev test fs-model`       | **The independent oracle** (`docs/gsfs-carnage.md` §3.2): drives a seeded random operation sequence through the real shell on a real disk AND through `osdev/src/fs_model.rs`, a model written from `utilities/*.md` that shares no code with `fs`. Compares Ok/Err per operation, then every file's bytes and every directory's name set at the end, then `drives check`. Fixed default seed; explore with `fs-model:<seed>:<ops>`. Found `seal` idempotence documented nowhere on its first run |
| `osdev test fs-tear-detect` | **Proves the content detector fires.** `churn tear` writes a well-formed block of a DIFFERENT generation into a churn file - perfect CRCs, perfect tree, perfect accounting, lying content. Asserts `churn verify` says TORN and names byte 508, WHILE `drives check` and `drives scrub` both still say clean. A check never observed failing is not evidence. 8 checks |
| `osdev test audio`          | The `audio` utility end to end (`utilities/57_audio.md`): two boots on one formatted disk with QEMU's HD Audio device. Every built verb answered at the prompt, the driver killed and restarted over the control channel (DMA quiesced, settings read back), QEMU quit through its monitor so the WAV is whole, and the WAV READ: about 3.2 s of 1000 Hz tone, a level that follows the volume, silence when muted. Boot 2: the volume back from `/system/services/audio-driver/settings` |
| `osdev test driver-packages` | What a driver package is given beyond `kinds`' registers, interrupt and DMA arena: `kind-nic` takes the e1000 over from `nic-driver` (stood down, kept down through a reconcile sweep, given back on uninstall) and `kind-usb` drives QEMU's FTDI serial adapter behind `xhci` through `gs::driver::bus` - its identity, its descriptor, a line out by bulk OUT and a line in by bulk IN over a TCP-socket serial port; then the supervisor killed while `kind-usb` runs, the adapter unplugged and plugged back in through QEMU's monitor (the respawned supervisor still knows the device, the package stops and starts again), and `net-stack` no longer sending on `nic-driver`'s old capability once it is back; then `kind-stick` reads QEMU's mass-storage stick's INQUIRY through `ehci` (built with `bind-any-class` for this suite only), and `kind-rtl` is asked its DMA question and, on the e1000, says it is not an RTL8168 and touches nothing; and a high-speed keyboard `ehci` does not bind is moved off address 0, so a stick plugged in after it is read as itself and bound; and `kind-cfg`, which asks for the system-only `pci_cfg`, is refused at install and never runs. 38 checks |
| `osdev test fs-restart`     | §22 Test 13 (Phase D): fs survives its own restart. Shell writes a file, `KILL fs` over the control channel, supervisor respawns fs, fs re-mounts + re-registers, the shell reacquires fs by name and reads the file back; then the shell itself and `events` are killed and must come back (a fresh prompt that answers); no panic. 11 checks |
| `osdev test script`         | Two paths: (1) bake `scripts/smoke.gsh` into a GSFS disk and `run /smoke.gsh` (host-baked-file path, incl. a piped assert); (2) `selfcheck` - run the shell-embedded extensive suite (the eleven parts under `scripts/selfcheck/`, baked into the shell and run in order) IN MEMORY. Both assert `ran N, failed 0`; the suite prints ONE tally for all eleven parts. Also covers `selfcheck <part>` and a name that is not a part. The embedded suite isn't a disk file because `run` reads a script into the shell's fixed `SCRIPT_MAX` buffer (7112 bytes); rodata is not bounded by it. |
| `osdev mkfs <image>`        | Format a disk image as GSFS0008 (empty) |
| `osdev script-disk <out> <script.gsh>` | Build a flashable GSFS data disk with `<script>` baked in as `/<basename>` - `dd` it to the data drive, boot, `run /<basename>` (the hardware self-check) |
| `osdev validate`            | Validate all contracts against the JSON schema |
| `osdev conform [--check] [--selftest] [--list] [--explain CODE]` | The front door to the enforcement layer: fix what is decidable, report the rest (`docs/conformance.md`) |
| `osdev test <other>`        | This table is not the whole list: `cmd_test` in `src/main.rs` also dispatches `iommu` (§22 Test 12), `download` (HTTPS throughput, measured, against a public speed-test server, with a packet capture in `build/tests/download.pcap`), `blockdev`, `fs-all` and the other `fs-*` suites, `reply-dead`, `trace`, `examples`, `counter`, `jobs`, `chaos-repro[:rounds[:iters]]`, `cross-isa` and more. An unknown name prints `unknown test suite` and exits 2, having run nothing |
| `osdev shell [--smp N]`     | Boot in QEMU with the interactive shell on stdin/stdout (bare-metal build - no probe services; type `help` at `gsh>` prompt; Ctrl-A X to quit) |
| `osdev image`               | Build with `bare-metal` supervisor + create UEFI-bootable `build/os-usb.img` (GPT + ESP + BOOTX64.EFI) |
| `osdev image --mode perf`   | Same image, `perf-only` supervisor (B1-B10 probes) |
| `osdev image --mode perf-brutal` | Same image, `perf-brutal-only` supervisor (BP1-BP10 probes) |
| `osdev image --mode identity` | Same image, `identity-only` supervisor (WatchSerial identity tests) |
| `osdev image --mode fuzz`   | Same image, `fuzz-only` supervisor (§22 F1-F8 + BF1-BF8 self-run over serial; F3/BF3 need test-bad-elf, F4 is host-only) |

## Files

| File             | Responsibility |
|------------------|---------------|
| `src/main.rs`    | CLI parsing (`clap`), dispatch to handlers |
| `src/validator.rs`| Contract validation + the `TestSpec`-table suites (identity, property, fuzz, stress, perf, adversarial, chaos, and their brutal variants) |
| `src/shell_test.rs` | The interactive suites driven over a serial socket: `shell`, `files`, `edit`, `fs-restart`, `file-cap`, `fs-check`, `fs-scrub`, `fs-compat`, `script`, `audio` and most other `fs-*` suites |
| `src/fs_model.rs` | The independent filesystem oracle `osdev test fs-model` compares against |
| `src/crc32.rs`   | CRC32 for the GSFS images osdev writes (the GPT uses its own `gpt_crc32` in `disk_image.rs`) |
| `src/qemu.rs`    | QEMU launch helpers (`spawn_for_test`, `spawn_for_test_custom`) - file-based serial (`-serial file:`) on all platforms |
| `src/disk_image.rs` | UEFI GPT disk image creation: protective MBR, GPT headers (CRC32), EFI System Partition (FAT32), `BOOTX64.EFI`, `limine.conf`, `kernel.elf` |

### GSFS host-side writer (`src/main.rs`)

`format_superblock` writes an empty GSFS0008 (superblock + free bitmap + root dir), and
`gsfs_add_file` bakes a file into it (allocate a contiguous extent, write content, add a root
`file_record`, update the free count) - always a contiguous `ITYPE_FILE` file, since it only ever
bakes into a fresh disk (the fragmented extent-list path is `fs`-only) - a host-side mirror of the
`fs` write path, kept in lockstep
with the on-disk format documented at the top of `main.rs` and in `docs/persistence.md` §6.4. This
is what lets `osdev script-disk` ship a `.gsh` suite to hardware: bake → `dd` to the data drive →
boot → `run /suite.gsh`. `osdev test script` proves the loop end to end (incl. piped asserts a
script file can carry but on-device typing can't).

## Build

```
cargo build -p osdev
```

No `--target` flag - this is a host binary.

## QEMU path

osdev expects `qemu-system-x86_64` to be on PATH (or at the configured path). On Windows: `C:\Program Files\qemu\qemu-system-x86_64.exe`. Serial output goes to a file (`build/serial.log` for `osdev run`, which `osdev logs` tails; a per-test log under `build/tests/` for the `TestSpec` suites) or to a TCP socket the interactive suites read; only `osdev shell` uses stdio.

## Iteration loop (§17)

```
edit → osdev build → osdev restart <service> → osdev logs <service>
```

`publish` is a `todo!()` stub, so the loop does not pass through it.

Only the changed service restarts; the kernel and other services keep running.

## Bare-metal USB image (`osdev image`)

Creates a UEFI-bootable disk image at `build/os-usb.img` for writing to a USB drive.

> **⚠️ Deliver a CLEAN image.** An incrementally-built kernel can boot under QEMU yet be **rejected
> by real UEFI firmware** - the machine simply will not pick up the USB. To hand hardware a reliable
> image: `cargo clean --target x86_64-unknown-none`, then `osdev image`. **Booting in QEMU is not
> proof the on-hardware image is good; a clean build is.** See README "Flashing to real hardware".
>
> The *clobbering* half of this warning no longer applies, and the reason is worth knowing: `osdev
> run` / `osdev test` write `build/os.img` (BIOS, for QEMU) while `osdev image` writes
> `build/os-usb.img` (UEFI, for hardware). They are two files, "named apart from the QEMU image on
> purpose" (`disk_image.rs:304`), so a QEMU run can no longer overwrite the image you are about to
> flash. Copying it aside first is no longer necessary - only the clean build is.

**Build mode:** Uses `supervisor/bare-metal` feature - the daily-driver set (shell, block-driver, fs, the drivers and the rest), and NOT ping or pong: the image settles at a quiet `gsh>` prompt, and the demo is started on demand with `spawn pong` then `spawn ping`. Probe services are excluded because they require the QEMU control port (COM2/TCP:5555) to complete and would stall indefinitely on real hardware.

**Image layout:**

```
build/os-usb.img (64 MiB, GPT)
  Protective MBR (LBA 0)
  Primary GPT header (LBA 1)
  GPT partition entries (LBA 2-33)
  EFI System Partition - FAT32 (LBA 2048-131038)
    EFI/BOOT/BOOTX64.EFI   ← Limine UEFI bootloader
    limine.conf             ← timeout: -1, kernel_path: boot():/kernel.elf
    kernel.elf              ← kernel binary
  Secondary GPT entries (LBA 131039)
  Secondary GPT header (LBA 131071)
```

**Prerequisites:** `tools/limine/BOOTX64.EFI` must be present (download from Limine 12.x release zip). The file is not committed (`tools/` is gitignored).

**Writing to USB (Windows):** Use Cygwin `dd` in an elevated shell:
```
dd if=build/os-usb.img of=/dev/sdb bs=1M
```
where `/dev/sdb` corresponds to the target `PhysicalDriveN`. Use `diskpart` → `list disk` to identify the drive number first.

**Serial console:** Connect at 115200 8N1. On successful boot, expect:
```
smp: 4 cores ready
supervisor: ready
gsh>
```
(The cross-core ping/pong lines appear only after `spawn pong` and `spawn ping` at the prompt.)
