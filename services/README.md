# services/

Every userspace service, one Rust crate each, written on `gs` (`stdlib/rust`). Only `supervisor`,
`probe` and `fault-test` may depend on the SDK, for the reasons in `scripts/SDK-DEPENDENCY.baseline.txt`.
Each crate's `Cargo.toml` has a one-line `description`; `ask "what is <name>?"` answers from it, and
`services/ask/build.rs` fails the build for a service without one.

`supervisor/` is the trusted root: restart and name authority, spawned and respawned by the kernel
(CLAUDE.md 6.2). Everything else here is restartable (CLAUDE.md 3, invariant 6).

## Watched and restarted

The supervisor's `MANAGED` roster is the only list of restarted services in the system. Each is spawned
with `SPAWN_FLAG_WATCHED`; the kernel reports the death of exactly those tasks and keeps no list of
service names of its own (`V-managed-watched` in `scripts/commandments.py`). A respawn is a fresh
instance, a re-init and not a resume: clients see `EndpointDead`, reacquire by name and re-derive what
they held (CLAUDE.md 14.2, 14.3).

| Service | A respawn |
|---------|-----------|
| `block-driver` | re-inits its backend; holds no persistent state |
| `fs` | re-mounts, recovering through its journal (CLAUDE.md 22 Test 13) |
| `shell` | a fresh prompt; the in-flight command is lost |
| `events` | empty volatile stores; logs never pass through it (CLAUDE.md 11.4) |
| `console` | re-maps and clears the framebuffer; `bootcon` holds the screen meanwhile |
| `time` | re-reads `/system/services/time/floor` and asks the network again |
| `control` | re-opens the operator channel the test harness drives |
| `power` | knows no lease, clock to minimum; re-reads a pending deadline from the kernel |
| `random` | gathers afresh, in some milliseconds; keeps nothing (`docs/random-numbers.md`) |
| `hw-enumerator` | re-walks the PCI bus |
| `xhci` `ehci` `ehci2` `dwc2` | the USB hosts (`ehci2` is `ehci`'s program on a PC's second USB 2.0 controller): re-init the controller and re-enumerate |
| `nic-driver` `net-stack` | re-init the link; re-configure from it |
| `wifi-driver` | adopts a running firmware or power-cycles the card, then rejoins (`docs/wifi.md`) |
| `wifi-usb` | started and stopped as its host reports the dongle (`docs/wifi-usb.md`) |
| `audio-driver` `pwm-audio` | reset the controller; the sound stops (`docs/audio.md`) |

## Started on demand, not restarted

`recorder` (`events persist`), `copier` (`background`), `server` (`serve`), `ask`, `godspeed-pm` (`godspeed`), `chaos`
(spawns `mem-pressure` and `chaos-work`), and `observe` (the shell's `observe` runs it as `observe-live` or
`observe-now`). The shell starts them, and ends `recorder`, `copier`, `server`, `ask` and `godspeed-pm` when their
work is done (`end_helper`, `drain_service_with` in `services/shell`). `recorder`, `copier` and `server` are not
restarted on purpose: a respawn would not know its target and would look alive doing nothing. `probe`
is test-only and never in a bare-metal image; `fault-test` is embedded only by the `fault-test` feature.
`remote` and `remote-shell` (`backlog/148`) are embedded only by `remote-test`, and restarted like any service.

## Boot spawn order

`service_main` in `supervisor/src/main.rs` spawns in dependency order: a service spawned before a peer
it declares has no cap to it and must reacquire by name (CLAUDE.md 14.3), a round of failure and
recovery.

1. `events`, then `console`.
2. Non-bare-metal builds: `pong` before `ping`, the build's probes, `observe`.
3. `time`, `control`, `power` (before anything that leases the clock), `random` (before every installed package), `hw-enumerator`.
4. Storage: `dwc2` where present, `block-driver`, `fs`.
5. `shell`, so the first prompt can reach the disk.
6. `xhci`, `ehci`, `wifi-driver`, the audio driver, `nic-driver`, `net-stack`, each where present.
7. Ask the USB hosts for their device reports, converge, log `supervisor: ready`.
8. Start installed packages from the disk.

## Adding a service

1. Copy `examples/00-hello` (`osdev new` is not implemented, CLAUDE.md 17).
2. Write `contracts/<name>.toml` asking only for what it needs, and a `description` in `Cargo.toml`.
3. Implement `service_main` on `gs`; `scripts/one_way_check.py` holds a new crate at zero raw SDK calls.
4. Add the crate to the workspace `Cargo.toml`.
5. Give the supervisor its image, its row (`IMAGES`, or `BUILTIN` for a driver whose contract says
   everything; `supervisor/README.md`) and a spawn call in its `service_main`. The kernel holds no image
   but the supervisor's (CLAUDE.md 14.1), so a service with no row never runs. `MANAGED` restarts a
   service, it does not start one: add it there only if it is to be restarted.
6. Run `osdev validate`.

No global mutable state, no `unsafe` (`#![deny(unsafe_code)]`, CLAUDE.md 18.2), and between two
services that send to each other at least one direction uses `try_send` (CLAUDE.md 8.9).
