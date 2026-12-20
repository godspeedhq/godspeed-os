# services/supervisor/

Restart authority and name authority (CLAUDE.md 6.1). The kernel's one direct spawn; the kernel respawns
it on death and the new instance adopts the services still running instead of duplicating them
(CLAUDE.md 6.2, 22 Test 15). It uses the SDK directly for the spawn ABI
(`scripts/SDK-DEPENDENCY.baseline.txt`).

- `src/main.rs`: the spawn tables, the boot sequence (`service_main`), the message loop
  (`handle_message`) and the reconcile sweep (`reconcile`, `converge`).
- `src/installed.rs`: installed packages from `/system/packages/`, verified and started through
  `SpawnImage` (CLAUDE.md 14.1).
- `build.rs`: which images this board embeds (`EMBEDDED` and the per-board lists) and the `has_*` cfg
  flags. Ask "does this board have X" through a flag here, never `target_arch` at the use site.
- Probes come from `services/probe/src/table.rs`; the message format is `lib/supcmd`.

## The tables

- **`IMAGES`**: one row per service started from a table (name, image, flags, memory, core, send peers,
  privileges, probe mode, hardware class). The row is the grant; the contract is the reviewed copy
  (CLAUDE.md 13.6).
- **`BUILTIN`**: drivers granted by their embedded contract, like an installed package
  (`docs/driver-library.md`, "The contributor's door"), plus `SYSTEM_ONLY`, `BOARD_PLACED` and
  `UNCONFINED` for the three things a contract cannot say.
- **`MANAGED`**: the services restarted on death, the only such list (`services/README.md`).
  `is_watched` is `MANAGED` plus the `counter` example.

## What it does

- Spawns the boot set in dependency order (`services/README.md`, "Boot spawn order") through
  `ensure_mapped` / `ensure_wired`, which adopt a running instance after a supervisor respawn. Peers are
  wired from its `name -> cap` map; clients reacquire through the kernel's name directory
  (`docs/naming-design.md`).
- Restarts a watched service on its death notice; the reconcile sweep catches a lost notice.
- Serves `supcmd` requests (`RESTART`, `SPAWN`, `INSTALL`, `HANDOVER`, ...; the list is in `lib/supcmd`).
- Starts and stops USB device drivers as the hosts report devices (`usb_matches`,
  `docs/usb-device-drivers.md`), and gives `block-driver` the host that reports a disk (`storage_report`).
- Starts installed packages after `supervisor: ready` (`Installed::boot`), at most
  `installed::RESTARTS_MAX` restarts a boot each.
- Keeps a bounded, volatile record (`DevEvents`) of device events and each watched service's last death
  cause, for `hardware events` and `ask`.

`service_control` is delegated by the `IMAGES` rows of `shell`, `chaos` and `control`, and to the test
probes (`probes::privileges_of`); no other service can kill another.
`IMAGE_SPAWN` is the supervisor's alone: it is not a privilege bit a row can name (CLAUDE.md 14.1).

## Build features

A feature picks the spawn set; `Cargo.toml` documents each. `bare-metal` (`osdev image`) is the service
set alone, with no ping/pong, `observe` or probes: the probes need QEMU's control port, and on real
hardware they stall the machine (`probe-hog` spins on core 0). The
test features (`identity-only`, `perf-only`, `stress-only`, ...) add ping/pong and a suite's probes.

Tests that restart a service wait for `supervisor: ready`, logged after every built-in spawn and before
installed packages start.
