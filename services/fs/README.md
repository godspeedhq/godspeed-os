# services/fs/

The filesystem service: GSFS, a hierarchical, crash-consistent filesystem on the disk `block-driver`
serves. Restartable, not in the TCB: on death it re-mounts through its journal and clients reacquire it
by name and retry (CLAUDE.md 6.1, 14.3, 22 Test 13). The design is `docs/persistence.md` 6; how it is
attacked is `docs/gsfs-carnage.md`.

`src/main.rs` is the whole service. `src/crc32.rs` (CRC32, IEEE 802.3) is also in `osdev/src/crc32.rs`,
so a host-baked image checksums exactly as `fs` does: both must give the same answers.

## Protocols

- **Down, to `block-driver`**: the block protocol (`services/block-driver/README.md`). Every request
  carries a one-byte tag the driver echoes (`block_rpc`), so an out-of-order reply is detected. The
  `OP_*` values must match the driver's.
- **Up, to clients**: through `gs::fs` (`stdlib/rust/src/fs.rs`), whose `OP_*` values must match the
  ones in `src/main.rs`, which are the full list. Each request is self-contained; large files stream in
  chunks (`OP_WRITE_NEW`, `OP_WRITE_AT`, `OP_READ_AT`).
- **Files as capabilities**: `OP_OPEN` mints a delegated resource and replies with the cap;
  `serve_filecap` resolves the kernel-set badge and refuses an op above its right (CLAUDE.md 7.10,
  22 Test 14).
- `OP_QUIESCE` flushes and refuses writes for `QUIESCE_SECS` before a shutdown (`docs/shutdown.md`).

## On-disk format

The magic `GSFS0008` is frozen; the format evolves through the superblock's compat, ro_compat and
incompat feature masks (`docs/persistence.md` 6.15, `osdev test fs-compat`). Every block but the free
bitmap self-verifies on read, and a bad magic or CRC is a loud mount refusal, never a reformat
(CLAUDE.md 3, invariant 12). The bitmap is a derived view, rebuilt from the tree by `OP_CHECK`.

## Crash consistency

Every metadata mutation is one journaled transaction, sealed by a checksummed commit record; `recover`
replays a committed one on mount and discards a torn one. A transaction is bounded by `TXN_CAP` and
fails loudly past it. The guarantee needs a backend that honours `OP_FLUSH` at the journal barriers;
`durable_or_warn` says once per mount when it does not (CLAUDE.md 6.1). In-memory state is bounded;
directories and the bitmap are read on demand.

## Known limitations

- The root directory block has no backup; losing it means a reformat. Deliberate for now: a backup
  written in the same transaction dies in the same power cut (CLAUDE.md 26.2). The superblock does have
  one, at the last LBA, and heals from it on mount.
- Scrub (Phase K, `OP_SCRUB`, `drives scrub`) detects bit rot but cannot repair it, and runs only when
  asked. `OP_CHECK` (`drives check`) is the one that repairs.

## Testing

`osdev test fs-all` runs every fs suite; each is also its own subcommand (`fs-restart`, `fs-journal`,
`file-cap`, `fs-lyingflush`, ...). The `Cargo.toml` features are fault injectors and self-tests: several
write the disk or hang the service on purpose, so none belongs in an image someone uses.
