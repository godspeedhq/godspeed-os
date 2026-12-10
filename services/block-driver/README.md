# services/block-driver/

The disk driver: it moves 512-byte sectors for `fs` over the block protocol below and knows nothing of
files. Restartable, not in the TCB: it holds no persistent state, so a death is a supervisor restart and
`fs` reacquires it by name and retries (CLAUDE.md 6.1, 14.3).

## The backend follows the grant

A `BUILTIN` driver: `contracts/block-driver.toml` is its whole grant (`docs/driver-library.md`, "The
contributor's door"). `service_main` picks the backend from what it was given, never from the board:

- **A SATA controller** (PCI class `010601`): `ahci.rs`, the PCs. Register reference: `docs/ahci.md`.
- **Otherwise a USB host among its peers**: `usbdisk.rs` over `xhciblk.rs`. The supervisor gives it the
  host only while that host reports a disk, so it starts with none and is restarted with one.
- **Neither**: capacity 0 and every other op refused, which `fs` reads as "no disk".

`sdhci.rs` is not compiled in and must not become a fallback: on the Pi 2 the SD card is the boot
medium, and GSFS's superblock at LBA 0 would overwrite its partition table (`docs/pi2-deploy.md`).

**Not confined.** The T630's firmware leaves the SATA controller a stale DMA pointer that confinement
faults, so the contract says `hw_confine = false` and the supervisor's `UNCONFINED` records why.
`block-driver` is trust-critical on every machine (CLAUDE.md 6.4).

AHCI writes are flushed only on `OP_FLUSH`, which `fs` sends at its journal barriers; `issue_io` retries
up to `MAX_IO_ATTEMPTS` with `recover_port` between, then fails loudly.

## Block protocol (fs <-> block-driver)

The constants live in `src/main.rs`, and `services/fs` must match them.

```
Request : [tag:u8, op:u8, (op fields)]
Reply   : [tag:u8, status:u8, (op fields)]
OP_READ_BLOCK   = 1  [lba:u64 LE]                              -> [status, (OK: 512 bytes)]
OP_WRITE_BLOCK  = 2  [lba:u64 LE, 512 bytes]                   -> [status]
OP_CAPACITY     = 3  []                                        -> [STATUS_OK, sectors:u64 LE]
OP_WRITE_ZEROS  = 4  [lba:u64 LE, count:u64 LE]                -> [status]
OP_FLUSH        = 5  []                                        -> [status]
OP_WRITE_BLOCKS = 6  [lba:u64 LE, count:u8, count x 512 bytes] -> [status]
OP_READ_BLOCKS  = 7  [lba:u64 LE, count:u8]                    -> [status, (OK: count x 512 bytes)]
STATUS_OK = 0, STATUS_ERR = 1, STATUS_UNREACHABLE = 2
```

- The tag is `fs`'s correlation byte, echoed unread.
- A run is at most `WRITE_RUN_MAX` / `READ_RUN_MAX` blocks, so it fits one 4 KiB message.
- `STATUS_UNREACHABLE` (USB backend only) answers a flush that reached no device. Keep it distinct from
  `STATUS_ERR`, which `fs` reads as the device refusing the barrier (CLAUDE.md 6.1).
- Through `xhci` a write run may be held and gathered, so `STATUS_OK` means held; a failed write is
  reported at the next `OP_FLUSH`.

## Testing

`osdev test blockdev`, `blockdev-reboot`, and the fs suites under `osdev test fs-all`. The `Cargo.toml`
features are test-only fault injectors (`io-error-test` for `osdev test fs-ioretry`, `lying-flush-test`
for `osdev test fs-lyingflush`, `write-tap`, ...; `docs/gsfs-carnage.md`).
