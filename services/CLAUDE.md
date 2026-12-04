# services/

All userspace services. Each service is a separate Rust crate that links against `sdk/rust`.

## TCB members (§6.1) - trusted root

| Service         | Role |
|-----------------|------|
| `supervisor/`   | Holds restart authority + name authority; **spawned directly by the kernel** (init removed, Phase 5). Trusted, but **restartable** (Phase 6) |

The supervisor is trusted root, but **it is restartable** (Path C / Phase 6, §6.2): when it dies (a
fault, or `chaos kill-storm supervisor`) the **kernel respawns it** - unconditionally and forever (no
bound; a bound would re-introduce the reboot and hand an attacker a DoS) - and the respawned supervisor
**reconciles**, adopting the still-running services (reacquiring each by name from the kernel directory)
instead of duplicating them. So its death is *recovered, not a reboot*. The **only unkillable component
is the kernel itself** (`{kernel}`). Pinned by §22 Test 15.

## Restartable services

**Directly auto-restarted** - the kernel notifies the supervisor of their death, which respawns them:

| Service      | Notes |
|--------------|-------|
| `block-driver/` | Restartable (Phase D); holds no persistent state; re-inits the controller on respawn |
| `fs/`        | Restartable (Phase D); re-mounts to a consistent state via its crash-consistency journal (§6.8) |
| `shell/`     | The user's interface - a crash or `kill shell` respawns a fresh prompt (in-flight command lost - a re-init, not a resume). "Nothing escapes" |
| `dwc2/` | The ARM (Pi 2) USB host driver - controller, enumeration, HID, mass storage and the smsc95xx NIC, and the host for a USB WiFi dongle: it binds the Realtek by VID:PID (configured, its bulk IN found), serves `godspeed_wifi::usbfn` for it to `wifi-usb`, tells `wifi-usb` when it binds or loses it and reports it to the supervisor, which starts and stops `wifi-usb` with it (`usbdev`), and keeps the dongle's bulk IN armed on channel 5, taken on the USB interrupt into a ring of eight transfers `wifi-usb` collects oldest first (R3b hardware-verified with one; the ring since 2026-10-22; `docs/wifi-usb.md`); and sends its frames on a bulk OUT, on the disk's bulk channel (`OP_BULK_OUT`, R5a, hardware-verified: the frames reach the air). Was `kernel/src/arch/arm/dwc2.rs` until ARM routed device IRQs to userspace (`USB_VECTOR`); that file is deleted. Since 2026-10-23 it also binds any other vendor-specific device that is high-speed, for an installed driver package that names it (`hw_usb`, `docs/developer-services-design.md` 13.1), one bound device at a time. Restartable: a respawn re-runs core bring-up and re-enumerates, which chaos exercises thousands of times per run |
| `xhci/` `ehci/` | USB host drivers - own-death respawn re-grants MMIO/DMA/IRQ caps + re-inits the controller + re-enumerates devices. `xhci` also binds the USB WiFi dongle by VID:PID and serves `godspeed_wifi::usbfn` for it to `wifi-usb` (`radio.rs`; U2a, hardware-verified on the T630: identity and control transfers both ways, the dongle brought up to its channel through it, `docs/wifi-usb.md` 25), and reports it to the supervisor and watches its root or hub port for an unplug (`usbdev`, `docs/wifi-usb.md` 27; hardware-verified on the Pi 4, U2a's bring-up through its VL805 included). U2b and U2c hardware-verified on the Pi 4, the dongle joined WPA2 through it: the bulk IN kept armed and its bulk OUTs sent one frame at a time, as `dwc2` does (`docs/wifi-usb.md` 28-30). `xhci` also binds any other vendor-specific device (interface class 0xFF) the same way, for an installed driver package that names it (`hw_usb`, 2026-10-23; `osdev test driver-packages`), one bound device at a time. `ehci` does the same since 2026-10-23, for ONE vendor-specific device behind the T630's hub or on a root port, serving its control and bulk transfers and reporting it as host `ehci` - with no notices, so `wifi-usb` is not started for a dongle there (`services/ehci/src/bound.rs`, `docs/usb-device-drivers.md` 4c). Without this, a `chaos max-carnage` that kills them in its last rounds left the keyboard dead until a lucky supervisor respawn |
| `events/`    | Stateless; a respawn starts with empty volatile stores. Logs never pass through it - `ctx.log()` writes the kernel ring and serial directly, and nothing drains that ring (CLAUDE.md 11.4) |
| `time/`      | The wall clock as a service. Restartable; a respawn re-reads the persisted floor (`/system/services/time/floor`) and its NTP server (`/system/services/time/ntp`, `utilities/2_date.md` 4.1) and re-asks the network, so the clock is re-established rather than resumed |
| `control/`   | The operator control channel (COM2 / second UART) the test harness drives. Restartable; a respawn re-opens the port |
| `hw-enumerator/` | PCI enumeration in USERSPACE (x86_64, aarch64, riscv64 - every port where configuration space is reachable; not arm32, which has no PCI). Restartable: a respawn re-walks the bus, so a death costs a rescan and nothing else |
| `nic-driver/` | The LINK FRONT END: the ethernet driver (e1000 / RTL8168 / GENET / smsc95xx / dwmac by port), and on the Pi 4 and the VisionFive also the bridge to `wifi-driver` - or to `wifi-usb`, when `wifi hardware use` chose it - over the frame ops when the cable is out - and on the Pi 2 the same bridge to the USB dongle's `wifi-usb` (R6, `docs/wifi-usb.md`), and on the PCs from the RTL8168 (`docs/wifi-usb.md` 39, hardware-verified on the T630 with the cable out) (the cable always wins - `Carrier` in `radio.rs`). Restartable; a respawn re-initialises the controller and re-establishes the link |
| `net-stack/` | ARP/ICMP/UDP-DHCP/DNS/TCP. Restartable; a respawn re-configures from the link (or stays unconfigured and RESPONSIVE if there is none) and clients reacquire by name |
| `counter/` | An `examples/` service, but the supervisor's `is_watched` names it beside `MANAGED`, so it is spawned `SPAWN_FLAG_WATCHED`, accrues restarts and is respawned like the rest. Listed here because this table's rule is that the watched set and this set agree |
| `wifi-driver/` | The Pi 4's onboard CYW43455 radio, over SDIO (`docs/wifi.md`). Restartable: a respawn re-grants its SDIO register window by device kind (`WIFI_SDIO`) and looks at the card the dead instance left. Function 2 up means a live firmware, which it adopts (below). A card that answers but has no function 2 is power-cycled through `DevicePower` and identified from CMD0 as one just powered up; the CCCR RES reset of the card's I/O side (CMD0 alone leaves an I/O card where the dead instance left it, and a CYW43455 left initialised answers no CMD5; `chaos max-carnage` found this as 397 respawns that all failed to identify) is used only where there is no power control. An empty bus - no card answering at all - gets the chip's power asserted and is identified once more. Either way it is a re-init, not a resume, so a half-finished transaction on the old instance is not inherited; the driver then reads its keys back from `/system/shared/wifi/keys` and rejoins the network last joined. **A respawn does not restart the firmware - it ADOPTS the one the dead instance left running** (the card answers CMD52 with function 2 up; the CLM it already carries is not re-sent), because adopting is cheaper than reloading and leaves the link up (`docs/wifi.md` 46); whether a host-side reset alone would recover the chip is open - those tests ran on a slow host (`docs/wifi.md` 56), and the power cycle is shown to work, not shown to be the only way. Measured: the link is back ~7 s after a kill. A firmware that has STOPPED (killed mid-upload, or not answering) gets its power cut and restored through the kernel's `DevicePower` - the grant made renewable (CLAUDE.md 12.3 amendment, `docs/wifi.md` 47) - and starts from cold. Every load holds a LEASE on the Arm clock from `power` while it runs, because the chip's firmware traps when it is uploaded with the cores at their minimum clock (`docs/wifi.md` 55, 57); a chip that does come up trapped is served as `radio down` with its reason (`wifi status` names it), recovered by `wifi radio powercycle` (one cycle per run, re-runnable). No reboot. `wifi radio off hard` cuts the chip's power and leaves it cut: the driver stays alive, answers that the chip is powered down, and `wifi radio on` restores it. Embedded on aarch64 and riscv64. On the VisionFive 2 Lite it is phases V0-V2 of the AIC8800 driver (`docs/wifi-aic8800.md`): it proves the SD host's grant and the radio's power pin, identifies the chip over its own `dw_mmc` host, reads the chip revision from its ROM, uploads the embedded patches and `fmacfw` and starts it (about 9 s) - and then the firmware's bring-up to a station interface and the same serve loop as the Pi 4's through an AIC8800 `Station` (`aic_station.rs`): `wifi scan`, `wifi join`, `/system/shared/wifi/keys`, and frames through `nic-driver`'s radio bridge (DHCP and `ping` over the radio) - hardware-verified through V6 on 2026-10-05. That loop is `godspeed_wifi::serve` since 2026-10-06, shared with `wifi-usb`; the Pi 4's and the VisionFive's check cards for the move passed the same day (the VisionFive's after a `nic-driver` dwmac fix, `docs/wifi-usb.md` 10). A bring-up that stops short answers `radio down`, reason `DOWN_NOT_BUILT`. On QEMU `virt` no window is granted and it says so |
| `wifi-usb/` | A USB WiFi dongle's driver - a Realtek RTL8188CUS (`docs/wifi-usb.md`). Holds no hardware: the USB host that enumerated the dongle (`dwc2` on the Pi 2) binds it as the radio and answers `godspeed_wifi::usbfn` for that one device. On the Pi 2 it is started by the dongle: `dwc2` reports the dongle to the supervisor (`usbdev`), which starts `wifi-usb` when it is attached and stops it, without a restart, when it leaves (`docs/usb-device-drivers.md`; hardware-verified on the Pi 2 2026-10-06: plug, unplug, replug, a kill and a supervisor respawn). `xhci` reports it the same way since 2026-10-06, and `wifi-usb` is embedded on the Pi 4 and the VisionFive too, beside their onboard radio (`docs/wifi-usb.md` 27; hardware-verified on the Pi 4, the bring-up through its `xhci` to `no bulk IN` included; receive and send through `xhci` (U2b, U2c) hardware-verified on the Pi 4, joined). Either way it asks the host once whether a dongle is bound, then blocks until the host tells it the binding changed (U1b, hardware-verified). Written on the standard library throughout (`gs::call`, `gs::ipc`, `gs::driver`). U1, hardware-verified on the Pi 2 with hot-plug both ways: reads `SYS_CFG` and `ISO_CTRL` through the host and decodes the chip. R1 and R2, hardware-verified on the Pi 2: the efuse (the dongle's MAC), the power-on, the transmit queues and the 8051 firmware (`nonfree/rtl8192cu`), each block sent exactly once (`OP_CONTROL_ONCE`, R2b) with `dwc2` re-running a stage that errors, as Linux does (R2c - its boot case hardware-verified, its replug case not yet seen). R3a, hardware-verified: the MAC, baseband and RF tables (`rtl_tables.rs`, generated from Linux) and channel 1, read back from the RF chip. R3b, hardware-verified on the Pi 2: frames from `dwc2`'s bulk IN (`usbfn::OP_BULK_IN`, told by `NOTE_BULK_IN`), read by `rtl_rx.rs` (host-tested) and `mgmt`, each network's beacon named once (`rx.rs`). R4 and R4b, hardware-verified on the Pi 2: the dongle is a `Station` (`station.rs`) under the serve loop every radio shares (`godspeed_wifi::serve`), so the shell's `wifi scan`, `wifi list` and `wifi status` answer for it - a sweep of channels 1 to 13; its peers are the USB host and `fs` (`/system/shared/wifi/keys`). R5a, hardware-verified on the Pi 2: the first frame it sends, a probe request on each channel the sweep tunes (`rtl_tx.rs`, host-tested). R5b, hardware-verified on the Pi 2: the join through authentication and association. R5c, hardware-verified on the Pi 2: the WPA2 four-way handshake through the shared supplicant, keys into the chip's CAM - JOINED. R6, hardware-verified on the Pi 2: data both ways through `nic-driver` when the cable is out, encrypted and decrypted by the chip - a DHCP lease and `ping` over the dongle. R6b, hardware-verified: `wifi radio off` and `on`, the rejoin after `on` included. R7, built: the access point's group rekey answered. R8 hardware-verified (the uplink no longer 1 Mb/s): the data rate left to the chip's firmware, within the access point's rates (`rtl8188::joined`). R9, the power-down hardware-verified (the chip comes back cold, as from a plug-in): `wifi radio off hard` and `powercycle` as the chip's own power-down, Linux's `rtl8192cu_power_off` - the firmware stopped by force if it does not answer, the USB port never touched - with the shell's restart bringing it up cold. A respawn takes back a reply mailbox a dead watched task released (the kernel's mailbox credit, `backlog/74`, `docs/wifi-usb.md` 20). An instance with none - a host notice can then arrive in place of an answer - recovers it with `usbfn::OP_SYNC` (`docs/wifi-usb.md` 19, hardware-verified with 19 restarts and `chaos max-carnage`); `dwc2` answers it, and `xhci` for both of its notices since `docs/wifi-usb.md` 30 - an instance the supervisor starts on demand has no mailbox (`backlog/74`), so there this is the ordinary path. R11, R12a, R12b and R12c hardware-verified on the Pi 2: transmit power from the efuse, a WMM association, 802.11n (MCS 0-7, short GI, aggregation declined) with the two-stream rates kept out of a one-transmitter chip's mask |
| `power/` | The machine's power policy (`docs/power.md`). Today: the Arm clock. A service that needs the cores fast asks for a LEASE of up to 30 s; while any is open the clock is at its maximum; otherwise a governor modelled on Raspberry Pi OS's `ondemand` sets it from the busiest core's load every 100 ms (`docs/power.md` 15.7; it reads the counters with `INTROSPECT`, and nothing more). A lease nobody releases expires on its own, so a holder that dies cannot pin the machine at full power. Restartable: a respawn knows of no lease and puts the clock at its minimum, and a holder whose lease died with it runs slower until it asks again. Holds `CPU_CLOCK` alone. And a shutdown's or a reboot's warnings and its tidy-up (`docs/shutdown.md`): it READS the deadline the kernel holds (query 28), warns at 1 h, 30 m, 15 m, 5 m, 1 m and each of the last ten seconds, and three seconds out cancels a copy in flight and has `fs` quiesce (ended again if the shutdown is cancelled). It holds no `POWER_OFF` - the shell does - and a respawn reads the deadline and carries on |
| `audio-driver/` | Intel High Definition Audio (`docs/audio.md`), x86 only. Interrupt-driven where the controller has MSI (the Wyse), polled where it has no interrupt (the T630), and IOMMU-confined where there is an IOMMU (the T630). Heard on both. Restartable: on its death the kernel stops the controller's bus mastering and releases its confinement (keyed on the device the spawn gave it, not its name), and a respawn resets the controller, re-surveys the codec and restarts the command rings - a re-init, not a resume, so a sound that was playing stops |
| `pwm-audio/` | The Pis' 3.5 mm jack (`docs/audio.md`, "The Pis"): PWM fed by the SoC's DMA engine, the same protocol as `audio-driver`. The kernel routes the jack's pins and starts the PWM clock as part of the grant. Restartable: a respawn resets the DMA channel and the PWM and silences the ring - until then the engine keeps looping whatever the ring last held, a short sound rather than nothing |
| `console/`   | The terminal - owns the display (`docs/console-service.md` §9). A respawn re-maps the framebuffer grant, clears it, and renders from the next byte on; scrollback is lost because it lived in the dead instance's grid (a re-init, not a resume). While it is dead the kernel's `bootcon` floor takes the screen back, so the machine is never mute |

`block-driver` must respawn before `fs` (fs's send-peer cap to it wires at spawn). The kernel notifies
the supervisor only for tasks spawned **watched** (not probes), so ordinary probe/app churn never floods it.

**The supervisor's `MANAGED` is the set, and it is the only copy.** Every service in it is spawned with
`SPAWN_FLAG_WATCHED`, and the kernel reports and counts the death of exactly those tasks - it keeps no
list of service names (`docs/audio.md`, "No service names in the kernel"). It used to keep two, and they
drifted: `time` and `control` were missing from the restart counter, so `observe` reported 0 for services
that died repeatedly. `V-managed-watched` in `scripts/commandments.py` checks the whole chain. A service
missing from the table HERE is the same drift one layer up - five managed services (`time`, `control`,
`hw-enumerator`, `nic-driver`, `net-stack`) were once absent from it. If you add a service to `MANAGED`,
add a row here.

A respawn is always a **fresh instance**: the supervisor spawns a new task with a *new* endpoint
(generation bumped) and *fresh* caps minted from the spawn request (its `IMAGES` row; CLAUDE.md 13.6) - never the dead instance's. The dead
generation goes stale, so clients get `EndpointDead` and reacquire by name (§14.3). The service never
restarts *itself* (a dead task can't); the kernel is the messenger, the supervisor the actor.

**Revived on a supervisor respawn (only)** - `ping`, `pong` (demo services, bare-metal skips them) are
not individually watched; a supervisor respawn re-runs its boot sequence and re-spawns them fresh.

## Spawned on demand, and deliberately NOT restarted

| Service | Notes |
|---------|-------|
| `recorder/` | Drains the `events` log to a file (`events persist`). The shell spawns it on demand; it is absent from the boot set AND from the supervisor's `MANAGED`, so nothing restarts it, and the whole persistence feature needed no kernel change. It is not restarted on death **on purpose**: a respawned recorder would not know its target path, so it would be alive and writing nothing while `status` said "running" - worse than dead. The capture file opens with a header and closes with a footer, so one without a footer says it died. See `services/recorder/CLAUDE.md` |
| `ask/` | Not a service: a FOREGROUND PROGRAM FOR ONE QUESTION (`utilities/60_ask.md`, `docs/ask-design.md`). The shell starts it wired to send to the shell, hands it the question, reads the answer back as one record table and ends it before the prompt returns. Read only: INTROSPECT for the task table, and send peers to the supervisor (`supcmd::MANAGED`, `EVENTS`, `DEATH`), `fs` (its drive report) and the radio drivers. Nothing restarts it and nothing of it stays running. See `services/ask/CLAUDE.md` |
| `godspeed-pm/` | The native package manager behind `godspeed` (`utilities/61_godspeed.md`), shaped like `ask`: a FOREGROUND PROGRAM FOR ONE COMMAND, started by the shell, read back as one record table, ended. Its settings live in `/system/services/godspeed/` (written with the defaults on first start); `godspeed check` reaches the registry over TLS (`sdk/tls`) on a connection held as a capability (`net-stack` op 23); `search`, `info`, `fetch`, `list` and `remove` verify packages against the registry's signed metadata with the CLI's `godspeed-package` crate and keep them under `/system/packages/`; `install` and `uninstall` ask this supervisor to start or stop one (`supcmd::INSTALL`, `UNINSTALL`; the supervisor loads it from the disk, `services/supervisor/src/installed.rs`, CLAUDE.md 14.1). Peers: the shell, `fs`, `net-stack`, `time` and the supervisor; no privilege. Named `godspeed-pm` because the standard library's crate is `godspeed`; the command typed is `godspeed` |
| `copier/` | The service behind `background` (`utilities/55_background.md`). The shell spawns it on `background copy ...` or `background delete ... recursive` and it idles until told what to do; it holds `fs`, the board's audio driver (for the "done" sound) and its log, and **no `console_push`**, so it cannot inject keystrokes. It CAN write to the console, as every task can through `log_write`; it stays off a prompt somebody is typing at by convention - it never calls `gs::io` - not because a capability stops it. Not restarted on death for the recorder's reason: a respawned copier would not know what it was copying, so it would be alive and doing nothing while `jobs` said `running`. The shell reports that death as the job being `lost`. See `services/copier/CLAUDE.md` |

**Ended when its work is done, since 2026-10-11.** `recorder` and `copier` used to stay up until reboot once
started - nothing ended them, and an idle `copier` woke every 500 ms. The shell, which started them and holds
`kill`, now ends each at the point it knows its work is over (`end_helper` in `services/shell`): `recorder` at
`events persist stop`, `copier` once its job has ended and what it said has been read back. `ask`, new the same
day, is ended as soon as its answer is in, by the drain that read it (`drain_service_with`), as every pipe
stage is.

## Supervisor spawn order

The supervisor spawns services in this order, observed on hardware (Pi 4, and the same on x86):

0. **events**, then **console** - console before anything that produces console output, so the
   display changes hands once, early, rather than mid-boot
1. In non-bare-metal builds only: **pong** (core 1) before **ping** (core 0), so ping's SEND cap is
   wired at ping's spawn time; then the probe services (184 in the full build, 16 in `identity-only`)
   and **observe**. **These come SECOND, not last.** Spawning the pair early gets cross-core IPC
   running within ~10 s of boot, and the probe loop alone takes 18-120 s on Windows TCG
   (`supervisor/CLAUDE.md`). A `bare-metal` build skips all of them
2. **time**, **control**, **power**, **hw-enumerator** - the clock, the operator channel, the power
   policy (before anything that leases the Arm clock), and bus enumeration
3. the **storage chain, in dependency order**: the USB host driver where the disk lives behind one
   (**dwc2** on arm32, **xhci** on aarch64), then **block-driver**, then **fs**. `block-driver` must
   precede `fs` because fs's send-peer cap to it wires at spawn. **wifi-usb** is not in this order: it
   starts when its USB host reports the dongle attached (after step 6's ask, or on a plug).
   *Per-port caveat:* on x86 the disk is AHCI, so no USB host is in the chain. Every USB host named in
   `block-driver`'s peers is spawned before it, so on **riscv64** `xhci` precedes `block-driver` too
4. **shell** - after storage, so the first prompt can already reach the disk
5. **wifi-driver** (where embedded), **audio-driver** or **pwm-audio** (where embedded), then
   **nic-driver** - after `wifi-driver`, which it names as a peer on the Pi 4 - then **net-stack**; on
   x86 the USB hosts (**xhci**, **ehci**) come in before these
6. Asks each reporting USB host for its device report (`usbdev::ASK`), converges, and logs
   `"supervisor: ready"`
7. Starts the installed packages from the disk (`installed.rs`, `Installed::boot`), once everything
   they could name is up

The order is a DEPENDENCY order, not a preference, and the ordering constraint is the same one §14.3
describes: a service spawned before a peer it declares comes up without a cap to it. That is survivable
- the declaration is kept and the peer is reacquired by name - but it costs a round of failure and
recovery, so the sequence above avoids it where it can be avoided.

Pong and ping start communicating within ~10 s of boot. `"supervisor: ready"` appears after all built-in spawns complete; installed packages start after it.

## Adding a new service

1. Copy `examples/00-hello` - `osdev new` is not implemented (CLAUDE.md 17).
2. Write `contracts/<name>.toml` - declare only what the service actually needs - and give the crate a
   one-line `description` in its `Cargo.toml`. It is the one place a service says what it is: `ask "what is
   <name>?"` answers from it, and `services/ask/build.rs` fails the build for a service without one.
3. Implement `service_main(ctx: ServiceContext)` on `gs` (`stdlib/rust`) - `scripts/one_way_check.py`
   holds a new crate at zero raw SDK calls. Authority comes from the spawn request, not from anything
   the service asks for at runtime (CLAUDE.md 13.6).
4. Add the crate to the workspace `Cargo.toml`.
5. Give the supervisor its image and its spawn request: the name in `EMBEDDED` (or a board list) in
   `supervisor/build.rs`, a `static ..._ELF` and an `IMAGES` row in `supervisor/src/main.rs`, and a
   spawn call in its `service_main` - plus `MANAGED` if it is to be restarted, which restarts and does
   not start. The kernel holds no image but the supervisor's (CLAUDE.md 14.1), so a service with a
   contract and no row is never started. A DRIVER goes in `BUILTIN` instead of `IMAGES` when its contract
   can say everything it needs: its contract is then its grant, read as an installed package's is
   (`docs/driver-library.md`, "The contributor's door").
6. Run `osdev validate` - must pass before any PR.

## Service rules

- No global mutable state (§3.9). Per-task state is fine; anonymous singletons are not.
- No `unsafe` in service code (§18.2). If you think you need `unsafe`, you need the kernel instead.
- Services must be restartable unless explicitly listed in the TCB (§3.6).
- A service that calls `try_send` in a loop toward another service that also sends back must use `try_send` on both sides - not blocking `send` (§8.9).
