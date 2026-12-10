# tests/hardware/x86_64/

Results of the CLAUDE.md 22 categories run by hand on real x86_64: flash an image, boot it, read the
serial log. One file per category, each recording its runs and hardware. The QEMU cases in
`osdev/src/validator.rs` are the specification; these files hold results only.

## The rig

- Machine: Dell Wyse 5070, Intel Pentium Silver J5005 (Goldmont+, 4 cores).
- Boot: UEFI from USB; `osdev image --mode <M>` writes `build/os-usb.img`.
- Serial: null modem on COM1, PuTTY at 115200 8N1, logging (append) to `build/putty_serial_output.log`.
- No COM2 control link, so `WithRestart` cases cannot be driven.

## Build modes

`--mode` selects which probes the supervisor spawns: `bare-metal` (the daily-driver set, for smoke
tests and the S6/S8 soaks), `identity`, `perf`, `perf-brutal`, `stress`, `adv`, `chaos`, and
single-measurement modes (`b2-only`, `bp2-only`, `iso-*`; `s8` is the idle-only build). `cmd_image` in `osdev/src/main.rs` lists
them all.

```
osdev image --mode <M>
dd if=build/os-usb.img of=/dev/sdb bs=4M    # elevated Cygwin shell
```

Find the drive with `diskpart`, `list disk` (`/dev/sdb` is PhysicalDrive1), and start PuTTY logging
before booting. A case passes when every `expect` string of its `TestSpec` is in the log and no
`fail_on` string is. Record the result, with date and build, in the category's file.

## What cannot run here

- Identity: `WatchSerial` cases only (`WithRestart` and IR1A/IR1B need COM2; 1B needs a corrupt image).
- Property and fuzz: pending; one boot per flash makes iteration counts the constraint.
- Stress S3/S9 and perf B2/BP2: not measured, the cross-core round trip stalled. *
- Chaos: C1 partial (firmware cannot truly disable an AP); C4 skipped.

\* The files call this a Goldmont+ IPI limitation. The same symptom on the HP T630 was a software bug,
since fixed (`backlog/fixed/96-a-cross-core-reply-to-the-bsp-never-reaches-its-receiver.md`), after
which BP2 was measured there (CLAUDE.md 23.3). This machine has not been re-measured, so treat the
cause here as unconfirmed.
