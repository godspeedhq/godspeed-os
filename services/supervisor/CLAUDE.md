# services/supervisor/

Restart + name authority. TCB member (§6.1, trusted) - but **restartable** (Path C / Phase 6): the
kernel respawns it on death, so its failure is recovered, not a reboot. The kernel is the only
unkillable thing. Spawned directly by the kernel (init removed, Phase 5).

## Responsibilities

- Spawn the services in its `IMAGES` table per placement rules (§9.2); there is no manifest file. A driver in its
  `BUILTIN` table is spawned from its embedded contract instead, by the reader and rules an installed package's
  goes through (`docs/driver-library.md`, "The contributor's door").
- Start a USB device's driver when its host reports the device attached, and stop it - without a restart -
  when the host reports it gone (`usb_matches`, read from the built-in contracts that name `hw_usb`; `UsbState`, `docs/usb-device-drivers.md`; the hosts `dwc2`, `xhci` and
  `ehci`, each report naming its host, and each host's report taken for what that host has bound only; a driver is
  stopped only once every host it is wired to has reported, `UsbState::gone`).
  An installed driver package that names the device (`hw_usb`) comes first (`Installed::usb_report`).
- Start installed packages from the disk (`installed.rs`, CLAUDE.md 14.1 amendments), a driver package with its one
  device; a device an in-tree driver drives is taken over and that driver kept down while the package holds it
  (`Installed::holds`, asked by the death notice, the reconcile sweep and `supcmd::MANAGED`).
- Monitor services for death (via kernel death-notification endpoint).
- Kill and restart failed services.
- Expose `kill` and `restart` API (§14.4).
- Log all lifecycle events.
- Keep a bounded record of what happens to the devices it drives - a driver's death and restart, a USB
  device attached or removed (`DevEvents`, the newest 32) - and answer it as `supcmd::EVENTS` for
  `hardware events`. Volatile: a respawned supervisor starts an empty record and says from when.
- Keep how each watched service last ended, from the kernel's death notice (`name NUL 'K' killer`,
  `name NUL 'F' kind addr`, CLAUDE.md 6.2 amendment 2026-10-11, or `name NUL 'E' status`, 14.5) - the
  newest per name, in `DevEvents` beside the device record - and answer it as `supcmd::DEATH` for `ask`. Volatile, like that record.
  The "died, restarting" line ends with the cause (` - killed by shell`, ` - memory fault at 0x0`,
  ` - exited with status N`).
- Answer `supcmd::MANAGED` with the services it keeps running now (`managed_answer`), so `ask` calls a
  service down by the same rule the reconcile sweep would bring it back by.

## Build features

The supervisor has mutually exclusive spawn-set features:

| Feature            | Spawns                                  | Used by                          |
|--------------------|-----------------------------------------|----------------------------------|
| *(none)*           | pong + ping + all 184 probe services    | `osdev run` (full QEMU build)    |
| `identity-only`    | pong + ping + 16 identity probe services | `osdev test identity`            |
| `perf-only`        | pong + ping + B1-B10 perf probes        | `osdev test perf`                |
| `perf-brutal-only` | pong + ping + BP1-BP10 brutal probes    | `osdev test perf-brutal`         |
| `stress-only`      | pong + ping + S1-S10 stress probes      | `osdev image --mode stress`      |
| `adv-only`         | pong + ping + A1-A17 adversarial probes | `osdev image --mode adv`         |
| `chaos-only`       | pong + ping + C2-C7 chaos probes        | `osdev image --mode chaos`       |
| `fuzz-only`        | pong + ping + F1/F2/F5/F6/F7/F8 + BF1/BF2/BF5/BF6/BF7/BF8 fuzz probes | `osdev image --mode fuzz` |
| `bare-metal`       | the full service set, NO probes and NO ping/pong/observe - rests at a quiet `gsh>` | `osdev image` (USB boot) |

The `bare-metal` feature exists because probe services require the QEMU control port (COM2/TCP:5555) to complete. Without it, probe-4b-send blocks permanently, and probe-hog runs `loop {}` starving core 0. On real hardware these probes would stall the system indefinitely.

**Bare-metal also skips ping/pong/observe** so the USB image boots to a calm, static `gsh>` prompt instead of an endless `pong: received`/`observe:` scroll - the right resting state for a usable OS with a display. ping and pong are demo services spawnable on demand from the shell (`spawn pong` then `spawn ping`). The §23 cross-core demo still runs under `osdev run`/QEMU.

Introspection is reached through shell **commands**, not raw spawn: `observe` (live full-screen view, `q` to quit) and `observe now` (one-shot frame). The bare `observe` *service* (probe_mode 0) is the `osdev run` serial-streaming build - it scrolls forever and ignores `q`, so the shell refuses `spawn observe`/`observe-now`/`observe-live` and points the user at the commands instead.

## Spawn order in `service_main`

The kernel spawns the supervisor **directly** (Path C / Phase 5 - init is removed). The supervisor
spawns **events first** (moved from init), then console, then pong/ping and the probes, then the
services it wires from its `name → cap` map (the full order is `services/CLAUDE.md`, "Supervisor spawn
order"). Names resolve via the kernel's directory (`ipc::names` + `AcquireSendCap`). The
probe spawn loop takes
18-120 s on Windows TCG; spawning pong/ping early ensures cross-core IPC between them is established
within ~10 s of boot.

```
service_main():
  1. spawn("events")              ← moved here from init (Phase 5); not TCB, retry once
  2. spawn("console")             ← before anything that produces console output
  3. spawn("pong") on core 1      ← pong must precede ping (SEND cap wired at spawn)
  4. spawn("ping") on core 0      ← both skipped in a bare-metal build
  5. spawn the probe set, then the service set from the name→cap map (no kernel name resolution)
  6. log("supervisor: ready"), then start the installed packages from the disk (`Installed::boot`)
  7. loop: drain the queue (death notices, operator commands, USB device reports), then the reconcile sweep
```

`"supervisor: ready"` appears after **all** built-in spawns complete (installed packages are started just after it). Identity tests that trigger a service restart use this string as the `wait_for` gate to ensure the restart fires only when supervisor is safely in its receive loop - no restart-mid-spawn conflict.

## Who holds `service_control`

The supervisor holds `service_control`, and DELEGATES it in the spawn requests of three services -
`shell` (`kill`, `restart`), `chaos` (its storms) and `control` (the operator channel) - and of every
test probe (`probes::privileges_of`, which kill their victims; absent from a bare-metal image). No
other service can kill another. The kernel refuses any privilege the supervisor does not itself hold, so this passes the
authority on rather than minting it (CLAUDE.md 13.6, 14.1). This is the enforcement mechanism for §3.1
(no ambient authority) at the service lifecycle level: a service kills only if its `IMAGES` row says so.

## Placement on restart (§9.2, §14.4)

When supervisor calls `restart(name, placement_override)`:
- If `placement_override` is `Some(n)`: requires core `n`; fails with `PlacementInvalid` if that core is unavailable.
- If `placement_override` is `None`: re-evaluates from the service's `IMAGES` row (its preferred core, which `contract_check.py` reconciles with the contract) - same rules as initial spawn.
- **The previous core is NOT remembered.** A service on core 1 that is restarted without an override may land on core 2.

## Restart flow

```mermaid
sequenceDiagram
    participant Ctrl as Control channel (COM2)
    participant Sup as Supervisor
    participant K as Kernel
    participant NewSvc as New Service (gen N+1)

    Ctrl->>Sup: RESTART <name> <core> (supcmd)
    Sup->>K: kill <name> - generation bumped, queue drained, memory reclaimed
    Sup->>K: spawn <name> from its IMAGES row on <core>, gen N+1 caps
    NewSvc->>K: register endpoint name (gen N+1)
    Sup->>Ctrl: status (OK / FAILED)
```

## Failure semantics (§6.2)

Supervisor death = **kernel respawn** (Path C / Phase 6), not a reboot. The kernel is the supervisor's
recovery anchor - when it dies (a fault, or `chaos kill-storm supervisor`), the kernel respawns it
unconditionally and forever (no bound - a bound would re-introduce the reboot and be a DoS). The
respawned supervisor reconciles: it adopts the still-running services (reacquiring each by name from
the kernel directory) instead of duplicating them, and respawns any that died. The only unkillable
component is the kernel itself (`{kernel}`). Pinned by §22 Test 15.

## API (§14.4)

```rust
supervisor.kill(service_name)                              -> Result<()>
supervisor.restart(service_name, placement_override?)      -> Result<()>
```

Both require the `service_control` capability (the supervisor, and those it delegates it to above).
