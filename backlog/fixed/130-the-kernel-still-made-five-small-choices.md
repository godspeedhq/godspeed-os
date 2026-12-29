# 130. The kernel still made five small choices for services

**Status: FIXED (2026-12-14), QEMU-verified; carded on the T630 (2026-12-16) and the VisionFive, Pi 4 and Pi 2
(2026-12-17).** Recorded in `backlog/fixed/129` as what was left, and taken up on the operator's
word ("Go ahead") after deciding which kernel rules stay and which go.

## What is wrong

CLAUDE.md 26.10: the kernel is mechanism, not policy. A rule is policy when the kernel decides between two things a
service asked for, or decides FOR a service. Five such choices remained:

1. **A spawn that asks for 0 memory got 64 MiB** (`task/mod.rs`, `spawn_service_with_image`). A value chosen for
   the caller.
2. **A second pending shutdown or reboot of the same kind: earliest wins** (`task/scheduler.rs`, `dispatch.rs`
   PowerOff). The kernel resolved a conflict between two holders. Its reason ("nobody can postpone what somebody
   else asked for") does not hold, since any holder may cancel and set again.
3. **On riscv64 a NIC or xHCI by kind preferred a card on the bus** (`arch/riscv64`, `nic()` and `xhci()`), and
   fell back to the SoC's controller. A choice between two devices.
4. **The Pis' audio PWM clock divider** (AUDIO_PWM_DIVI, 2 on the Pi 2 and 6 on the Pi 4) was a rate the kernel
   chose for `pwm-audio`.
5. **Round-robin placement** (`resolve_spawn_core`): a spawn with no core, or whose preferred core was not up, was
   placed by the kernel.

## What stays, and why (not policy)

Respawning the supervisor (6.2: the recovery anchor cannot die with what it recovers), the 10 ms quantum (9.1:
preemption needs a length), the queue depth of 16 and the reply place (8.5: kernel memory the kernel must size), and
the bounds on the kernel's own waits and tables (26.6: they protect the kernel from its callers). Each is the
kernel's rule about its own resources, not a decision made for a service.

## The fix (as built, 2026-12-14)

1. **Memory.** `SpawnImage` refuses a memory limit of 0, and says so: "memory limit 0: the spawner names a size".
   The kernel's own two spawns already passed a size.
2. **Shutdown.** A pending action is one slot (`scheduler::power_arm`): a second set while one is pending is
   refused, the kernel log says which was kept, and the shell says "one is already pending, in N, and is kept"
   and to cancel first. Moving one is a cancel and a set.
3. **Kinds.** The `nic` and `xhci` kinds carry a BDF, as `ehci` already did. The supervisor names it from
   `hw-enumerator` (`kind_device_for`); a BDF of 0 names the controller soldered to the SoC, answered by two new
   seam members on every port, `pci::nic_on_soc` and `pci::xhci_on_soc`. riscv64's `nic()` and `xhci()` now find a
   device by class only. The Pi 4's xHCI kind had the same first-of-the-class choice and is fixed by the same
   change.
4. **Audio clock.** The spawn request (version 4) carries `hw_clock_hz`, set from `pwm-audio`'s contract. The
   operator chose one rate for both boards, 125 MHz. The kernel derives the divider from PLLD (500 MHz on the Pi 2,
   /4; 750 MHz on the Pi 4, /6) and refuses a rate no integer divider makes exactly. The field is refused on any
   other kind, and an AudioPwm grant whose rate is refused fails the spawn rather than starting the driver with no
   window. The Pi 2 moves from 250 MHz to 125 MHz.
5. **Placement.** The kernel places a spawn on the core named or refuses with `PlacementInvalid`; it keeps no
   round-robin and no longer reads `SPAWN_FLAG_CORE_STRICT`. The supervisor's `place` names every core: required as
   given, preferred while ready, otherwise the next ready core in turn, with a log line when a preference moves.
   Its cursor lives in the name-cap map, another in the installed-package table, and a probe seeds one from its name.
   InspectKernel query 31 answers the k-th ready core, because ready ids need not be 0..count; it shares one SDK
   call site with query 8, so the SDK's unsafe floor did not rise.

CLAUDE.md 4.4, 9.2, 12.3, 13.2 and 14.1 are amended, with the text in `docs/constitution-history.md`.

## Evidence

Builds: x86 (`osdev build`, every gate), `board.py pi2`, `pi4` and `visionfive`.

QEMU, 2026-12-14, one at a time:

- `osdev test identity`: 24 of 24, Test 10C (a required core that is absent is refused, never moved) among them.
- `osdev test cores`: the same 13 services on 1, 4 and 16 cores, none refused for its core. On one core the
  supervisor's fallback is said for each preference, e.g. "events's preferred core 2 is not ready - placing it on
  core 0 instead (9.2 preference)".
- `osdev test kinds`: 20 of 20. `osdev test driver-packages`: 38 of 38. `osdev test audio`: 69 of 69.
- `osdev test shutdown`: 58 of 58, with the new checks that a LATER and a SOONER request are both refused and the
  pending one kept.
- riscv64 `virt`, 4 harts (`riscv_build.py --release`, `riscv_run.py --net`): reaches `gsh>`; `nic-driver` started
  by class on core 1.
- Pi 2 (`arm_run.py --release`): reaches `gsh>`; "audio: jack pins 40/45 on PWM0, PWM clock PLLD/4 = 125000000 Hz".
  The jack does not come up in QEMU, whose PWM is not paced, as the driver says.
- Pi 4 (`pi4_run.py`): reaches `gsh>`, no panic; `nic-driver` granted GENET by kind with BDF 0. QEMU's `raspi4b` has
  no PWM1 and no VL805, so the jack and the xHCI kind wait for the card.

A note on the riscv64 run: `board.py visionfive` leaves a VisionFive-configured ELF where `riscv_run.py` looks, and
it does not boot in `virt`; rebuild with `riscv_build.py --release` before a QEMU run.

HP T630, 2026-12-16, image `df08321e` built clean (`board.py x86`), cable in:

- 17 tasks on cores 0-3, none refused, no preference moved.
- `ehci` was granted the EHCI at 00:12.0, named by the supervisor and set up by the boot path that now prepares
  every EHCI (`backlog/fixed/129`): "*** boot KEYBOARD on hub port 3 ***", and every command below was typed on it.
- `nic-driver` granted the RTL8168 by class: DHCP 192.168.4.24, ping to the gateway, NTP, `net dns example.com`
  answered 172.66.147.243, and the TCP selftest passed.
- `shutdown 5m`, then `shutdown 2`: "refused - one is already pending, in 4m 56s, and is kept", and the kernel
  said "'shell' asked for 120 s; one is already pending (in 296 s) and is kept". `shutdown cancel` cleared it.
- Not changed here, and already recorded: `ehci` polls input at the 10 ms tick because the legacy INTx does not
  reach the kernel on this board (`backlog/fixed/11`), and the RTL8168's idle receiver restarts after 1 s
  without a frame (`nic-driver`, since replaced, `backlog/fixed/171`).

The other three boards, 2026-12-17, image `0ba68d1e` (which contains `df08321e`):

- VisionFive 2 Lite (item 3): the DWMAC granted by kind and probed; on the cable, `net speed` 3.5 MiB/s down and
  1.0 MiB/s up (`backlog/fixed/135`).
- Pi 4 (items 3 and 4): "audio: jack pins 40/41 on PWM1, PWM clock PLLD/6 = 125000000 Hz"; `xhci` came up on the
  VL805; `nic-driver` drove GENET, `net speed` 3.1 MiB/s down on the cable (`backlog/fixed/136`).
- Pi 2 (item 4): "audio: jack pins 40/45 on PWM0, PWM clock PLLD/4 = 125000000 Hz"; `selfcheck` ran 669, failed 0.
