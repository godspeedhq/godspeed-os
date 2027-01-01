# The driver library: `gs::driver`

**Status: adopted 2026-10-02, from the operator's design guidance. Five mechanisms built (`wait`,
`delay`, `irq`, and since 2026-10-19 the two grants, `registers` and `arena` with its layout); nine drivers
converted to the first three across all four ports; and since 2026-10-19 every compiled driver on the grants
(step 3), the one-way ratchet holding a new driver to them, and since 2026-10-20 every compiled driver's
arena laid out by name - no driver reaches its arena at an offset from the arena's start any more; the
offsets that remain are within a named, bounds-checked part. Since 2026-10-22 every driver that takes an
interrupt waits for it through `irq` (step 4) and a driver's remaining SDK calls are wrapped (`input`,
`power`, `device`, step 5); since 2026-10-23 `bus` reaches a USB device through its host. "Current state" below says what exists; the
method sections say how anything gets in; the dated steps are the record.**

## The principle

> Drivers may be privileged consumers of hardware authority, but they should not be privileged
> consumers of complexity.

A driver holds authority nothing else holds: a register window, a DMA arena, an interrupt, the power to
its device. That is necessary, and the capability model already bounds it. What is NOT necessary is for
every driver to also carry its own copy of the machinery around that authority - its own bounded wait,
its own clock arithmetic, its own way of saying a wait gave up. The device remains complicated. The
interface for writing a Godspeed driver does not have to be.

## The layering

```text
  application            driver
       |                    |
    gs (std)           gs::driver   <- device-neutral mechanisms only
       |                    |
       +------ SDK ---------+       <- syscalls, the audited unsafe (CLAUDE.md 18.1)
               |
             kernel                 <- MISCIS, unchanged
```

A driver reaches for `gs::driver` wherever a safe, stable mechanism exists there, and for the SDK only
where one does not yet. **Nothing here adds a kernel responsibility.** `gs::driver` is the mechanisms
the kernel already offers, in the one shape a driver should use; MISCIS (CLAUDE.md 4.3) does not move.

### What this supersedes

`docs/stdlib-design.md` ("MMIO and DMA stay in the SDK, permanently") drew the line between `gs` and
the SDK at hardware. That line is moved, not erased: hardware AUTHORITY still comes only through the
SDK's audited layer, and `unsafe` still lives only there (18.1). What moves into `gs` is the safe,
device-neutral machinery a driver builds on - one mechanism at a time, each one found in real drivers
first. `backlog/71` (the path to a v1 promise) depends on this shape. It first put `gs::driver` OUTSIDE the
covered surface, because hardware support keeps growing; on 2026-10-11 the operator put it INSIDE,
grow-only: a mechanism once built does not change, and new ones are added. So a mechanism is a promise
the day it lands, which is one more reason each one is found in real drivers first. The same decision settled the
line between the two layers: the SDK is what the kernel can do, `gs` is how a program is written, and the
test for `gs` is whether a contributor must NAME a thing and rely on it. A driver must name its register
window and its DMA arena, so those types come through `gs::driver` too, over the SDK's `Mmio` and `Dma`;
the end state is no service or driver crate depending on the SDK directly (`backlog/71`).

### A contributor's driver (operator, 2026-10-23)

**`gs::driver` is the documented way to write a driver, and the one the compatibility promise covers.** A driver
package may also call the SDK directly - it may copy what an in-tree driver does, or reach a mechanism `gs::driver`
does not have yet - and nothing refuses it: a package's authority comes from its signed contract and the operator's
answers at install, never from which library it calls, so the SDK confers nothing the contract did not grant. What
it costs is the PROMISE: the SDK is what the kernel can do, and it may change between releases where `gs::driver`
does not (grow-only, above). A package written on raw SDK calls can stop building, or stop working, on a later
release, and nothing warns its author; `scripts/one_way_check.py` reads this tree, never a contributor's package.

So the rule stands where it was for THIS tree - in-tree drivers are written on `gs::driver`, held there by the one-way
check, and are left as they are - and for a contributor it is advice with its reason, not a gate. A mechanism a
contributor had to take from the SDK is a gap in `gs::driver`, closed here when it is found in a real driver, as
every mechanism above was.

### Trying your driver on a real machine

1. Package it on the PC: `godspeed package --local`. It prints your key and the name of the `.gsp` file.
2. Put the file on the machine:

   | The machine | How |
   |---|---|
   | has a network | `download http://<your PC>/driver-0.1.0.gsp`, typed on the machine |
   | has none, perhaps because this is its network driver | `python scripts/board_console.py put driver-0.1.0.gsp`, run on the PC from this repository |

   The second sends the file over the serial console, checks every line and shows a bar at both ends. Open the console first
   (`docs/connecting.md`). 20 KB takes 6 s through a laptop's Intel AMT. It counts the bytes
   and types `download serial` on the machine for you (`utilities/65_download.md`).
3. On the machine, trust your key once, then install:

   ```
   godspeed trust add <publisher> <key>
   godspeed install driver-0.1.0.gsp
   ```
4. Kill it and use the device again: `kill <publisher>/driver`. It is started again by itself, up to five times.
5. For the next try, raise the version in `Cargo.toml` and in the contract. `godspeed install` replaces the running one.

**A device that works on one core only.** A restarted driver may land on another core. If yours works the first time and not
after a kill, compare the cores in the log (`spawned OK on core 1`). The ThinkPad X201's keyboard controller answers on core 0
alone, so its driver's contract requires it: `[placement]`, `core = 0`.

## Current state (2026-10-23)

What exists now. The dated steps after the method sections are the record of how each piece got here,
and why; read them for the reasoning, not to find out what the library contains.

**Built.**

- **`wait`** - bounded waits for a condition. `Budget` (`us` / `ms`); `until` and `until_paced`;
  `Deadline::start` (polling) and `Deadline::paced` (sleeping a pace between looks), each with
  `expired`, `pause` and `elapsed_us`; `calibrated`. On an uncalibrated clock a polling wait gets
  `UNCALIBRATED_POLLS` (200,000) looks and a paced one the paces that fit its budget. It never logs.
  `Since` (2026-10-06) is a moment KEPT across calls, which a `Deadline` cannot be because it borrows the
  context: `now`, `passed(budget)`, `elapsed_us`, and (2026-10-09) `elapsed_ms` and `elapsed_ticks`. Its
  first users were the shared WiFi serve loop and the USB dongle's channel sweep; since every service
  moved onto `gs` (2026-10-09) it is how every driver keeps a heartbeat or a backoff. Uncalibrated,
  every budget has passed, so a dwell cannot become a hang. `ticks` and `ticks_per_10ms` (2026-10-09)
  are the counter and its rate, for code that MEASURES in ticks - the SDK's key repeat, `xhci`'s segment
  counters, `dwc2`'s sleep-accuracy sweep - and are documented as never the way to write a wait.
- **`machine`** - what a driver knows about the machine it is in: battery, charger, lid, fan, how hot. Its contract says
  `machine_facts = true`, and `hardware status` asks it. Not a device class: it says nothing of how a device is driven.
- **`gs::drive`**, for a package that reads another system's files - it says how to find a file on its drive, list a folder and read,
  and every program's questions about files (`dir`, `read`, `copy`) are taken apart and answered for it. Nothing in it writes.
- **`gs::settings`**, for services too - what somebody set is there again after a restart. The contract says `settings = true` (with
  `ipc_receive`), and the program is given one file and no other: `/system/services/<publisher>/<name>/settings`, 508 bytes of text. It
  comes as a message a moment after the start, so a machine with no disk starts all the same; the program then answers "not saved" to a
  change and carries on. The supervisor has `fs` send it with a key that only those three know (`backlog/fixed/254`). Uninstalling keeps the file.
- **`net`** - a network card's driver answers for the machine's network. Its author fills in `Card`: the address, the link, send a
  frame, read one. Its contract says `net_frames = true`, and the operator is asked about it (`docs/network-card-package.md`).
- **`delay`** - holds, for gaps nothing reports the end of. `hold` spins on a calibrated clock;
  `hold_parked` sleeps first and spins the rest, for holds of tens of milliseconds. On an uncalibrated
  clock both sleep whole scheduler quanta, erring long, because a hold is a minimum.
  **`hold_parked` came in with one caller (`ehci`)**, on probation - step 1l says why. It has three
  now (checked 2026-10-09): `ehci`, `wifi-usb` (`rtl8188.rs`) and `lib/audio`'s settings retry, so
  the second driver step 1l waited for has arrived, though not the `xhci` hold it named.
- **`irq`** - waiting for a device's interrupt on the endpoint its clients also send to. `Irq::granted`,
  `routed`, `seen`; `wait(budget)` returns `Interrupt`, `Request(message)` or `Timeout`, so a request is
  handed back to be served and never dropped; `rearm` re-opens a level-triggered line (a no-op for MSI).
  With no interrupt routed the same loop is a timed wait that still serves requests. `take` (2026-10-22)
  is the same sorting without blocking, for a driver that drains its endpoint in a bounded loop. Its
  users are `audio-driver` (step 2), `pwm-audio`, which runs on the no-interrupt path, and since step 4
  (2026-10-22) `ehci`, `dwc2` and `xhci`, whose waits were hand-written until then: every driver in `services/` that
  takes an interrupt now waits for it through `irq`. The teaching example `examples/driver-skeleton` does
  not yet: its serve loop still receives with `gs::ipc::recv` and tells the interrupt apart with a stub
  `is_interrupt` of its own (recorded by Audit 23, `audits/documentation-audit.md`).

- **`registers` and `arena`** (step 3, 2026-10-19) - the two grants a driver names and relies on.
  `registers(ctx)` is the device's register window (`Registers`: `read8`..`read64`, `write8`..`write64`,
  `len`); `arena(ctx)` is its DMA arena (`Arena`: the same accesses, `phys_at`, `zero`, `len`). Both answer
  `None` when the spawn granted none. `Arena::layout` TAKES the arena and hands out named `Part`s
  (`Layout::take(name, len, align)`), each aligned on its PHYSICAL address, never overlapping, every access
  bounded to the part and a part that does not fit refused with its name (`NoRoom`). The placement is a
  pure function pinned by host tests (`cargo test --lib` in `stdlib/rust`). Both wrap the SDK's audited
  `Mmio` and `Dma`, so no `unsafe` moved. **Every compiled driver takes its grants this way** (2026-10-19),
  and `scripts/one_way_check.py` counts `ctx.mmio()`, `xhci_mmio`, `ehci_mmio` and `dma_region()`, so a new
  driver is held to zero of them from its first line.
- **`input`, `power` and `device`** (step 5, 2026-10-22) - the rest of what a driver asked the SDK for,
  each the SDK's own call wrapped. `input::push` and `input::ready` hand keystrokes to the console and say
  input is up (`CONSOLE_PUSH`); `power::set` cuts and restores the granted device's power (`DevicePower`);
  `device::board_mac`, `pci_id`, `emmc_base_clock_hz` and `pci_cfg_read` are what the kernel
  knows about a device that the driver cannot read for itself. `gs::program::mode` beside them is the mode
  a program was started in. All counted by `one_way_check.py`, every caller at zero.

- **Keys, for a keyboard driver in a package** (2026-12-29) - `godspeed-usb`, a library in this repository beside `gs`,
  turns a USB keyboard's report into characters: `hid::decode_keyboard`, `hid::KeyRepeat` for a key held down and
  `hid::is_ctrl_alt_del`. The USB drivers use it, and a driver of any other keyboard can make the same report from its own
  codes, so that a key means the same on both. Name it at the same tag as `godspeed`. It is outside the compatibility
  promise. The only keyboard driver a package may be is the keyboard controller's (`hw_device =
  "keyboard_controller"`, `docs/ps2-keyboard.md`).

- **`bus`** (2026-10-23) - a device reached through the host of the bus it is on, for a device with no registers
  of its own: `UsbDevice::granted` waits for the device its USB host gives a driver (`docs/usb-device-capability-design.md`), and `info`, `place`,
  `control_in`, `control_out`, `control_out_once`, `bulk_out`, `bulk_in`, `interrupt_in` and, for a camera's stream, `stream_start`, `stream_in` and `stream_stop` (all four on `ehci`), and `replug` ask it for the bound
  device's transfers over the function protocol (`gs::driver::bus::wire`), each bounded. One control transfer carries at most 256 bytes, and one IN on `ehci` 3584 (`wire::CONTROL_IN_MAX`), because a
  camera's configuration descriptor is longer and USB has no way to ask for the rest. A BUS, not a class: it moves transfers and knows nothing of what the device is, so the rule
  against a `driver::usb` class API stands. Its first user was a driver package (`hw_usb`,
  `docs/developer-services-design.md` 13.1); `wifi-usb` was converted to it the same day (2026-10-23) and is the
  library's proof on a real driver - **built, and not run anywhere yet**: it is started only when a host reports the
  dongle, which QEMU has none of, so every transfer it makes through `bus` is owed a hardware card. What it needed
  that a package had not: `place` (for `wifi hardware usb`), `control_out_once` (a firmware block must reach the
  chip once, section 6 of `docs/wifi-usb.md`) and `replug` (a chip that took no firmware).

**Converted** (step in brackets): `wifi-driver` (1), `genet` (1b, 1f), `xhci` (1c, 1e, 1f, 4), `lib/wifi`
(1d), `dwc2` (1g, 1h, 4), `dwmac` (1i), the x86 `nic-driver` (1j), `ahci` (1k), `ehci` (1l, 4 - **1l's own card was never run**;
`ehci` ran on it in step 4's T630 card), `wifi-usb` (`bus`, 2026-10-23; on hardware 2026-10-24: joined on the VisionFive and the Pi 2, and on the
Pi 4 stood down for a package and took the dongle back, `docs/developer-services-design.md` 13.1). `audio-driver` and
`pwm-audio` were written on the library from the start (`wait`, `delay`, `irq`).

**What a driver took from the SDK, and where it went (2026-12-08).** No driver but `console` depends on the
SDK now; `xhci`, `ehci` and `dwc2` were the last, and left it as follows:

- **The USB boot-protocol keyboard and mouse** - decoding, key repeat, the chords a keyboard signals - and the
  report a USB host sends the supervisor (`usbdev`) are the USB DOMAIN LIBRARY, `lib/usb` (`godspeed_usb::hid`,
  `godspeed_usb::usbdev`). They describe a device class and a protocol between USB hosts and the supervisor, so
  they are a domain library like `lib/wifi` and never `gs::driver`. The HID tests run on every build now
  (`scripts/host_test_check.py`), which they did not in the SDK.
- **The console signals** a keyboard pushes (Ctrl+Alt+Del, the audio chords, a device notice) are the console's
  protocol, not HID's: they stay in the SDK as `godspeed_sdk::console_signal`, because `gs::io::keys` re-exports
  them and the standard library must not depend on a domain library.
- **The function protocol** a host serves an installed driver is reached as `gs::driver::bus::wire`, where a
  contributor's driver already reaches it.
- **`ServiceContext` and `Message`** come from `gs`, which re-exports both.

**Left by hand, each with its reason in its step.**

| Site | Board | Why | Step |
|---|---|---|---|
| `dwc2`'s complete-split NYET retry | Pi 2 | a retry count of sleeps on the keyboard path | 1g |
| `dwmac`'s `rgmii_loopback_sweep` | VisionFive | compiled but never run | 1i |
| `block-driver` `sdhci.rs` | none | not compiled, so its count-bounded loops stay (1b); its window type moved to `Registers` on 2026-10-20, checked by compiling it once for the Pi 2 and taking the `mod` line back out | 1b, 3 |

**Open gaps, recorded rather than hidden.**

- Where one LOOK is a whole transfer - `dwc2`'s hub reset and `net::bulk`, `xhci`'s disk transfer - the
  uncalibrated bound of 200,000 looks can be hours. It ends, which the one-look deadlines it replaced
  did not do correctly; but no one chose it as a bound.
- `xhci`'s 55 ms reset-recovery hold still spins (`delay::hold`). It was the named candidate to make
  `hold_parked` a mechanism two drivers use; `wifi-usb` became the second instead.
- None of the boards this work was tested on is uncalibrated, so every uncalibrated path above is
  reasoned and unit-tested, not observed.

## What goes in, and what never does

The question for every part of a driver is the one that decides membership:

> **Which parts of this driver describe the device? Which parts describe a reusable Godspeed mechanism?**

| Describes the device: stays in the driver | A mechanism: candidate for `gs::driver` |
|-------------------------------------------|------------------------------------------|
| The Broadcom control protocol (BCDC)      | Waiting for hardware, bounded by time (**built: `wait`, polling or paced**) |
|                                           | Holding still for a set minimum time (**built: `delay::hold`, `delay::hold_parked`**) |
| BDC framing, firmware command ids         | Interrupt waiting (**built: `irq`**)      |
| The CLM blob, escan, `brcmf_bss_info_le`           | DMA and buffer facilities                |
| A chip's recovery sequence                | Bus access                               |
| A controller's register map and its errata | Power leases and device power/reset authority |
|                                           | Firmware access                          |
|                                           | Safe MMIO                                |

**No device-class APIs, ever.** There is no `gs::driver::wifi`, `::audio`, `::ethernet` or `::usb`. A
class API is a guess about what every device of a kind needs, made before most of them exist, and it
freezes the first device's shape into every later one. A family of devices that genuinely shares a
protocol gets a DOMAIN library outside the standard library, built on `gs::driver`: `lib/wifi` is the
first (the SDIO protocol, 802.11 frames, WPA2, the `Station` seam), and it is not part of `gs`.

## How a mechanism gets in: discovered, then tested

**Wi-Fi discovers; audio tests.** An abstraction is not designed in advance and then imposed. It is
found written out by hand - more than once, differently each time - in real drivers, moved here, and
the drivers converted to it. Then a second, INDEPENDENT kind of driver tries to use it:

- if it fits naturally, it is probably general;
- if it has to be bent, it is probably shaped like the driver it came from, and goes back.

Wi-Fi is the discovering driver because it is the newest and most complex. Audio is the planned
independent test, chosen because it shares no protocol with Wi-Fi at all - and it is to be written
WITHOUT forcing it through anything Wi-Fi-shaped.

## Unsafe

`gs` is `#![deny(unsafe_code)]`, and so is every driver. When a driver appears to need `unsafe`, that
is not a request for an exception. It is a question:

> **Which safe `gs::driver` abstraction is missing?**

The answer lands in `gs::driver`, or in the SDK's audited layer (CLAUDE.md 18.1) beneath it - never in
the driver.

## Migration: one mechanism at a time, never a rewrite

Drivers are not rewritten around a library that does not exist yet. The loop is:

1. In Wi-Fi, find ONE repeated, device-neutral interaction with the SDK.
2. Move it behind a safe `gs::driver` mechanism.
3. Convert Wi-Fi to it. Verify on hardware.
4. Repeat only where the result stays clear.

Then audio, as the independent test.

## Step 1: `gs::driver::wait` (2026-10-02)

**What was repeated.** Every driver waits for a register. Five drivers wrote that loop by hand, six
times -
`xhci`'s `spin`, `dwc2`'s `wait_until`, `genet`'s mask wait, `dwmac`'s `wait_clear` and `mdio_idle`,
`wifi-driver`'s host - and the copies disagreed:

- **`wifi-driver`'s SDIO host bounded eight of its nine waits by an ITERATION COUNT**
  (`t > 1_000_000`), which the project's own rule forbids as a timeout (CLAUDE.md 26.6: a count is not
  a duration). Its ninth, `park`, used the clock.
- **The time-bounded ones disagreed about an uncalibrated clock** (`tsc_ticks_per_10ms` reads 0). The
  network drivers fall back to a poll count; `xhci` and `dwc2` turn the zero into a one-tick budget and
  give up after a single look.

**What was built.** `stdlib/rust/src/driver/wait.rs`: a `Budget` (microsecond resolution), a
`Deadline` for loops with more than one way out, and `until(ctx, budget, cond)` for the common single
condition. It polls rather than sleeps; it never logs, because only the driver knows which wait this
was, and expiry is a `Result` the caller must handle; on an uncalibrated machine its bound is
`UNCALIBRATED_POLLS` looks, the figure the network drivers had already settled on, and it says so.

**What was converted.** `services/wifi-driver/src/host.rs`, all nine waits. The budgets were chosen
from a measurement rather than a guess: on the Pi 4 at the Arm clock's maximum one register look costs
about 250 ns (the firmware upload: ~320 completion looks per command at ~5 ms per 1 KiB command), so
the million-look count was about a quarter second and the two-million one about half. The budgets are
twice those - `CONTROL_WAIT` 500 ms, `CARD_WAIT` 1000 ms - so no wait that succeeded under the count
can expire under the clock. The poll counts the upload reports (`take_waits`) are still counted; they
are an instrument now, not the bound.

**Verified:** QEMU (Pi 4 machine): the host resets, its clock stabilises and commands complete through
the new waits; no radio is emulated, so the firmware path is for the board.

**Verified on hardware, 2026-10-02 (Pi 4).** Two sessions, nine firmware uploads (boot, six
`wifi radio powercycle`, chaos recoveries), against a session on the count-bounded waits the same day:

| | count-bounded (before) | `gs::driver::wait` (after) |
|---|---|---|
| upload, `rung 4 ok` to `firmware written` | ~3.0 s | 3.03-3.05 s |
| completion looks per upload | 186,815 - 192,020 | 44,069 - 44,663 |
| FIFO looks per upload | ~8,925 | 0 |

The time is the card's, so it did not move; each look now also reads the clock, so about a quarter as
many fit in it, as predicted. The FIFO was ready at the first look every time, which a `Deadline` that
checks before it loops reports as zero. No wait expired. `chaos max-carnage all-services` (50 rounds)
recovered the radio and the network on the new waits.

## Step 1b: `genet` on `wait` (2026-10-02)

The first driver converted that `wait` was not built from, and the right one to go second: the Pi 4's
ethernet MAC, on the board at hand, and already the closest copy to what `wait` became - a time budget
with a 200,000-look fallback when the clock is uncalibrated. Its two waits (MDIO `START_BUSY`, 100 ms;
a DMA engine reporting itself started, 100 ms) are `wait::until` now, their budgets unchanged, and the
file's own `UNCALIBRATED_POLLS` is gone in favour of the library's identical one. It fitted without
bending: a register, a mask, a budget, and the driver saying in its own words what did not happen.

What did NOT move is worth saying, because it is the next candidate rather than an oversight:
`delay_us` waits a fixed time for nothing in particular ("give the PHY a moment"), which is a different
mechanism from waiting for a condition, so it stays in the driver until it is moved as its own step.
(This said it was the only hand-rolled delay among the drivers. It is not: step 1c found two in `xhci`,
so a fixed pause IS repeated, and is the next candidate - see below. Step 1f moved it.)

**Verified:** builds for every port (`nic-driver` is one crate on all four), and on the Pi 4 the same
day: no MDIO or DMA-start wait expired, cable ping 0% loss, the cable and the radio stepping in and out
for each other, and `chaos max-carnage all-services` (50 rounds) bringing `genet` up again on all 26 of
`nic-driver`'s restarts.

**Not converted at the time, deliberately, one change at a time (since: see the later steps):**

| Driver | Board | Its wait | Note |
|---|---|---|---|
| `block-driver` (`sdhci.rs`) | none | ten count-bounded loops | **not a candidate: the file is not compiled.** `block-driver`'s `main.rs` deliberately has no `mod sdhci`, because on the Pi 2 the SD card is the boot medium and using it as storage destroyed two boot cards. Code that is never built cannot be converted and verified, so it stays as it is; this row said otherwise until 2026-10-03 |
| ~~`dwc2`~~ | Pi 2 | `wait_until` and ten more | done in steps 1g and 1h |
| ~~`nic-driver` `dwmac`~~ | VisionFive | `wait_clear`, `mdio_idle`, transmit | done in step 1i |
| ~~`lib/wifi` (`sdio.rs`)~~ | Pi 4 | function-ready | done in step 1d |

## Step 1c: `xhci` on `wait` (2026-10-02)

The test the second driver could not give: a wait that LOGS. `xhci`'s `spin` takes the register
condition in words and prints it when the wait expires, and `wait` deliberately never logs. It fitted
anyway, and the shape it fitted in is the one the module intends: `spin` stays as `xhci`'s own thin
wrapper - `wait::until` underneath, the driver's line on `Err` - so the five waits that call it
(`PORTSC.PED`, `USBSTS.HCH` both ways, `USBSTS.CNR`, `USBCMD.HCRST`) are unchanged at the call site.

It fixed one case. `spin` built its budget from `duration_cycles`, which on an uncalibrated clock floors
to one tick, so every one of those waits gave up after a single look - a controller reset that never
waited for the reset. The library bounds that case by `UNCALIBRATED_POLLS` looks.

**What `xhci` showed that is NOT converted, and why.**

- **Two fixed busy-pauses** (a 2 ms settle after `HCRST`, the reset-recovery hold after a root-port
  reset), spinning on `read_tsc` for a set time. With `genet`'s `delay_us` that is three, in two
  drivers: a fixed pause is repeated, and it is the next mechanism. It is a different one from `wait` -
  nothing is being waited FOR - and on an uncalibrated clock a pause has no honest bound at all, which
  is a question to settle when it is built, not to answer by folding it into `wait`. (Step 1f built
  it.)
- **Three deadline loops that SLEEP between polls** (the hub port probe, mass-storage spin-up, a disk
  transfer). `Deadline` would measure them, but its uncalibrated fallback counts LOOKS, and 200,000
  looks with a sleep between each is not the bound it is for a loop that spins. They stay hand-written
  until that is resolved rather than converted into something that is quietly wrong. (This census was
  wrong, corrected in step 1e: of the three, only the hub probe sleeps, and two that DO sleep were
  missed. `xhci` built five deadlines by hand.)

**Verified:** builds for every port (`xhci` is one crate on three), and on the Pi 4 on 2026-10-03: no
`spin` wait expired anywhere in the session; the controller reset cleanly all 28 times it was asked
(boot, hot-plug of the keyboard and the stick, and every restart); `chaos max-carnage all-services` (50
rounds, 344 kills) brought the keyboard and the disk back. One `dir /` just after chaos waited out
`block-driver`'s 10 s while `xhci` was re-enumerating a replugged stick - none of its own waits
expired, and the next `dir /` answered; that is the driver being busy, not a wait giving up.

## Step 1d: a PACED wait, and `lib/wifi` on it (2026-10-03)

Step 1c left a question open: a wait that sleeps between looks. `xhci` has three such loops and
`lib/wifi` a fourth (the SDIO function-ready wait, a look a millisecond for up to three seconds), so the
shape is repeated, and it is not a new mechanism - it is `wait` with a pace. `Deadline::paced(budget,
pace)` and `until_paced` sleep the pace between looks themselves, through `Deadline::pause`, and that
is what answers the question: when the wait owns the pace, its uncalibrated bound can be the number of
paces that fit the budget rather than 200,000 looks that are each a sleep apart. On such a machine the
kernel's sleep is itself only approximate, so that is a count of pauses, not a duration; it still ends.

`lib/wifi`'s two waits are on it:

- **Function ready**: three seconds, a look a millisecond, unchanged. It built its deadline by hand from
  `duration_cycles`, which on an uncalibrated clock floored to one tick: one read, then give up, and a
  reported elapsed time in ticks rather than milliseconds.
- **The card's CMD5 ready**: this was 100 asks back to back, a COUNT, however long 100 commands take on
  this bus. It is now the reference's duration - Linux's `mmc_send_io_op_cond` asks 100 times 10 ms
  apart, a second - paced the same way. A card that is ready at once, as this one has been, sees no
  difference.

`lib/wifi` now depends on the stdlib, which is the layering above: a radio is a driver and reaches for
`gs::driver` like any other. Nothing in the stdlib depends on `lib/wifi`, so there is no cycle.

`xhci`'s sleeping loops can now move, and are the next step rather than part of this one. (Step 1e
moved them.)

**Verified:** builds for every port, and on the Pi 4 on 2026-10-03: 49 function-ready waits (boot,
five `wifi radio powercycle`s, and the chaos restarts), every one READY at the first read in 1-2 ms -
the same figures as the sessions before it - and the card ready at its first CMD5 every time, so the
new pace was never needed. No wait expired. `chaos max-carnage all-services` (50 rounds, 364 kills)
recovered the radio, which rejoined and took its lease; a power cycle after it rejoined and `ping
8.8.8.8` answered 5 of 5.

## Step 1e: `xhci`'s hand-built deadlines on `wait` (2026-10-03)

Looking at them to convert them corrected step 1c's census. `xhci` built FIVE deadlines by hand, each
from `read_tsc` and `duration_cycles`, and three of them sleep:

| Loop | Budget | Sleeps | Now |
|---|---|---|---|
| hub port-status probe | `PROBE_ANSWER_MS` | 1 ms | `Deadline::paced` |
| root ports settling after a reset | `ROOT_PORT_SETTLE_MS` | 1 ms | `until_paced` |
| back-port re-scan while no keyboard is bound | `HUB_RESCAN_MS` | `IDLE_WAIT_MS` | `Deadline::paced` |
| mass storage spinning up, across `TEST UNIT READY` attempts | 20 s | no | `Deadline::start` |
| a disk transfer's completion (`msc.rs`) | `XFER_TIMEOUT_MS` | no | `Deadline::start` |

On a calibrated clock nothing changes: the budgets and the paces are the ones the loops already had.
On an uncalibrated one, each had the defect step 1c fixed in `spin` - `duration_cycles` floors to one
tick - and in two it was worse than giving up early: the spin-up deadline had passed before its first
check, so a stick was dropped without being asked once, and a disk transfer got one poll window before
it was declared dead.

One bound is long and is recorded rather than hidden: a look in the transfer wait is a whole poll window
of 4096 event-ring reads, so on an uncalibrated clock its `UNCALIBRATED_POLLS` looks are far more than
30 s. It ends, which the one-window version also did, but it ended wrongly.

`xhci` now has no hand-built deadline. What is left by hand is the two fixed busy-pauses, which wait for
nothing and are the next mechanism. (Step 1f moved them.)

**Verified:** builds for every port, and on the Pi 4 on 2026-10-03: none of the five expired - no
spin-up give-up, no transfer without a completion, no `TIMEOUT` line - across boot, the keyboard and the
stick unplugged and replugged before and after chaos, the controller resetting 42 times, the disk
found again 24 times, and `chaos max-carnage all-services` (50 rounds, 348 kills). Hub probes answered
401 of 404, as before.

One number looked like a regression and is not: the first `xhci: alive` line after chaos charged 5.9 s
of a minute to the hub segment, against a few hundred milliseconds in earlier sessions. That minute held
5 re-enumerations (the stick and keyboard out for about 6 s, re-scanned every `HUB_RESCAN_MS`), and the
pass timer is not restarted across a re-enumeration, so the whole of one is charged to the hub segment
of the pass after it. The 5.9 s is the 6 s the devices were out. It is an accounting fact about the
heartbeat that predates this step, not time spent in a probe.

## Step 1f: `gs::driver::delay` - a hold, waiting for nothing (2026-10-03)

The second mechanism, and the first that is not `wait`. Some hardware needs a gap no register reports
the end of: let a reset bit land before the next write, give a port the recovery time a specification
demands before addressing it. There is no condition to look at, so it is not a wait with a budget; it
is a duration, and `delay::hold(ctx, Budget)` holds for it.

It was repeated, three times in two drivers on the Pi 4, and the copies disagreed about the
uncalibrated clock in the direction that matters:

| Hold | Length | Uncalibrated, before |
|---|---|---|
| `genet`, after each MAC reset write (three) | 10 us | yielded once - nothing at all when nothing else was runnable |
| `xhci`, settle after `HCRST` | 2 ms | `duration_cycles` floored to one tick: no hold |
| `xhci`, reset recovery after a root-port reset | `RESET_RECOVERY_MS` | the same: no hold |

A hold is a MINIMUM - the device needs at least this long - so the safe error is too long, never too
short, and both copies erred short. That settles the question step 1c left open, "a pause has no honest
bound on an uncalibrated clock": it does not need one, because it is not bounded above, it is bounded
BELOW. `hold` spins on a calibrated clock, measured by the counter as before; on an uncalibrated one it
sleeps as many scheduler quanta as the hold needs at the constitution's nominal 10 ms (CLAUDE.md 9.1),
at least one, because the quantum is the one duration the kernel can still measure there.

It does not sleep on a calibrated clock even for `xhci`'s 55 ms recovery hold, deliberately, in this
step: the kernel's sleep floors at a quantum, so a sleeping hold changes the timing the hardware was
verified with. `ehci` already parks for the bulk of a long hold and spins the remainder, which is the
shape a long hold should have; it is one driver, and when a second does it, it belongs here.

**Not converted, and why:**

| Driver | Board | Its hold | Note |
|---|---|---|---|
| ~~`block-driver` (`ahci.rs`)~~ | x86 | two raw-cycle holds and seven iteration-count loops | done in step 1k |
| ~~`ehci`~~ | x86 | its reset delay, `wait`, the control transfer | done in step 1l |

**Verified:** builds for every port, and on the Pi 4 on 2026-10-03, with the cable in so both paths ran:
`genet` configured its MAC 22 times (boot and 21 `nic-driver` restarts under `chaos max-carnage`, 50
rounds, 343 kills) with no reset or MDIO failure, and the cable took a lease and answered ping before and
after; `xhci` reset its controller 36 times and found the disk 25 times, with no `TIMEOUT` and no
Transaction Error addressing a device, and the keyboard and stick came back from hot-plug after chaos.

## Step 1g: `dwc2` on `wait` - the first driver off the Pi 4 (2026-10-03)

The Pi 2's USB host: keyboard, hub, mass storage and the smsc95xx network adapter. The first conversion
on another board and another ISA (ARMv7), and the largest: ten hand-built deadlines, every one from
`read_tsc` and `duration_cycles`, so every one gave up after a single look on an uncalibrated clock.

| Wait | Budget | Now |
|---|---|---|
| `core::wait_until` - core reset, host mode, FIFO flushes (eight callers) | 100-500 ms | `until` |
| `chan::wait_halt` - a channel retiring its transfer | caller's | `Deadline::start` |
| `chan::wait_for_uframe` - a microframe boundary, sleeping sub-ms gaps itself | 2 ms | `Deadline::paced` |
| `chan::wait_until_at_least`, `chan::wait_uframe_abs` - the periodic split's schedule | 2 ms | `Deadline::start` |
| `hub` - a hub port finishing its reset | 200 ms | `Deadline::start` |
| `msc::bulk_xfer` - a bulk transfer, 1 ms between attempts | caller's | `Deadline::paced` |
| `msc::with_busy_retry` - a busy stick, 5 ms between attempts | caller's | `Deadline::paced` |
| `net::bulk` - an adapter transfer | caller's | `Deadline::start` |

On a calibrated clock nothing changes: the budgets and the paces are the ones the loops had.
`wait_for_uframe` is paced although it sleeps its own sub-millisecond gaps rather than calling
`pause`: on an uncalibrated clock each of those sleeps is a whole scheduler quantum, and the pace is what
keeps its bound to the two looks a 2 ms budget holds rather than 200,000 of them.

Two bounds are long on an uncalibrated clock and recorded rather than hidden, as `xhci`'s transfer wait
was: in the hub reset wait a look is a whole control transfer, and in `net::bulk` a whole channel
attempt, so the library's look count is far more than their budgets. They end; before, they ended after
one look.

**Not converted, and why:**

- **`chan::halt`** spins on a COUNT (`t > 100_000`), the defect itself. It takes no `ServiceContext`,
  because it runs from `program` / `program_ping` before every transfer, so converting it means threading
  `ctx` through the channel API. That is a change of its own and is left for one. (Step 1h made it.)
- **The complete-split NYET retry** counts 500 attempts with a 1 ms sleep between. It is a retry budget
  on the keyboard's control path, and the count is of sleeps, not of spins.
- **Plain sleeps, rate timers and the heartbeat** (`core.rs` settles, `hub.rs` and `enumerate.rs`
  address gaps, `main.rs`'s pass budget and back-offs) wait for no condition and are not waits.

**Verified:** builds for every port (`dwc2` is the Pi 2's alone), and on the Pi 2 on 2026-10-03: `dwc2`
came up 25 times (boot and the restarts under `chaos max-carnage all-services`, 50 rounds, 301 kills),
each through the converted core reset; no wait expired - no core-reset failure, no hub port that did
not finish its reset, no channel that never halted, no split given up. The keyboard, the stick and the
smsc95xx all came back: `dir /` and `ping 8.8.8.8` (0% loss) after chaos, and again after the keyboard
and the stick were unplugged and replugged. The three "dwc2 answered op 0x01 while we asked 0x12" lines
`nic-driver` prints when the stick is pulled are older than this step (the 2026-10-02 Pi 2 log has them).

## Step 1h: `dwc2`'s `chan::halt` on `wait` (2026-10-03)

The one `dwc2` wait step 1g left: `halt` spun until the core retired a channel, bounded by 100,000
register reads - a count, the defect itself. It runs from `program` / `program_ping` before every
transfer, which is why it had no `ServiceContext`; those two, `halt` and `net::arm_in` now take one, and
every caller already held it.

**The budget is chosen not to be shorter than the count.** How long 100,000 peripheral reads take on the
Pi 2 was never measured, and a budget that ran out before a halt that used to land would abandon the
channel - the exact failure `halt` exists to prevent (a request left in the core's few-entry queue,
which once stopped transmit forever). So `HALT_WAIT` is 50 ms: the count at about 0.5 us a read, an
upper estimate. The change can only wait longer, and only when a halt is not landing anyway. A shorter
figure needs a measurement.

Expiry stays quiet, as it was: this runs before every transfer, and the transfer that follows reports
the channel's state itself. Making it loud is a separate decision about a hot path.

`wait::until` looks at the condition before it starts the deadline, so a channel already idle (the usual
case) or one that retires at the first look costs no clock read at all.

**Verified:** builds for every port, and on the Pi 2 on 2026-10-03: `dwc2` came up 22 times (boot and
`chaos max-carnage all-services`, 50 rounds, 285 kills) with no channel that never halted, no split
given up and no hub reset left unfinished; `ping 8.8.8.8` answered with 0% loss before chaos, after it
(14 of 14) and after the keyboard and the stick were unplugged and replugged both before and after
chaos, and `dir /` listed the stick each time.

## Step 1i: `dwmac` on `wait` (2026-10-03)

The VisionFive 2 Lite's ethernet MAC - a third ISA (RISC-V 64) and a second MAC after `genet`. Like
`genet` it was already time-bounded and already honest about the uncalibrated case; unlike `genet` it
wrote that case out three times, as a separate loop beside each timed one, with two different ceilings:

| Wait | Budget | Uncalibrated, before | Now |
|---|---|---|---|
| `mdio_idle` - the MDIO master idle | `MDIO_US` | its own 20,000 looks | `until` |
| `wait_clear` - the DMA soft reset clearing | `RESET_US` | 200,000 looks | `until`, its time from `Ok` |
| transmit - the engine handing a descriptor back | `TX_US` | 200,000 looks, and the write-back NOT kept | `Deadline::start` |

The file's own two uncalibrated ceilings, the `per_10ms` field and the tick helper
are gone; the bring-up line that says the machine is uncalibrated now asks `wait::calibrated`. One
behaviour changed, on an uncalibrated machine only: the transmit wait now records the descriptor's
write-back there too, which the separate loop had dropped, so a failed send can say why on every
machine. MDIO's uncalibrated ceiling rises from 20,000 looks to the library's 200,000; on such a
machine either is a count, not a time.

**Not converted:** the turnaround wait in `rgmii_loopback_sweep` counts 20,000 spins, but the sweep is
compiled and deliberately not run (`let _ = rgmii_loopback_sweep;`). Code that is not run cannot be
converted and verified, so it is left, with a note at the place it is not called.

**Verified:** builds for every port, and on the VisionFive 2 Lite on 2026-10-03: `nic-driver` started
28 times (boot and `chaos max-carnage all-services`, 50 rounds, 339 kills) and found its PHY over MDIO
every time, with no MDIO wait that did not go idle; the 8 starts that lived long enough to reach the DMA
reset all cleared it in 1 us; no transmit failed, and `ping 8.8.8.8` answered with 0% loss before chaos
and after it. The other 20 starts were killed while waiting up to 5 s for the PHY to renegotiate after
its own reset, which comes before the DMA reset by design (`wait_for_link`), not a wait that failed.

## Step 1j: the x86 `nic-driver` (RTL8168 and e1000) on `wait` and `delay` (2026-10-03)

The first x86 driver, and the first of three there, done one at a time (`ahci` and `ehci` follow). Five
of its six waits:

| Wait | Before | Now |
|---|---|---|
| RTL8168 reset self-clearing | 300,000 yields - a count | `until`, `RESET_WAIT` |
| e1000 reset self-clearing | 1,000,000 yields - a count, and its expiry silent | `until`, `RESET_WAIT`, expiry logged |
| RTL8168 quiesce before the reset | yields until `read_tsc() < end` | `delay::hold` |
| RTL8168 and e1000 transmit confirmed | yields until `read_tsc() < end` | `await_tx`: `Deadline::start`, yielding between looks |

**The reset budget is Linux's, with headroom.** A count of yields is no time at all - on the T630 50,000
of them took over two seconds, so the RTL bound was over twelve seconds and the e1000's over forty -
and `r8169` polls the same bit 100 times 100 us apart. `RESET_WAIT` is 100 ms, ten times that. The three timed loops compared the counter with a
plain `<`, which a counter wrapping mid-wait ends at once; the library compares a wrapping difference.

`await_tx` keeps the yield between looks, because a send that has not landed at the first look is
usually microseconds away and the core is better given back. On an uncalibrated machine its bound is
the library's look count, and a look a yield apart is not a time either; recorded, as the sleeping
loops were before the pace existed.

**Not converted: the RX poll** (`RX_POLL_MAX`, 8,000 yields, in two places). It does not wait on the
hardware for a condition it will reach - it waits for TRAFFIC, which may never come, and the figure was
tuned on the T630 to stay under `net-stack`'s request deadline (50,000 yields took longer than it). A
time bound there is right, but choosing it needs that deadline and a measurement together, so it is left
for a step of its own rather than guessed.

**Settled 2026-10-16: the RX poll is gone, not converted.** The measurement came from the T630: on
`main`, `op 9 to nic-driver timed out on the first attempt - reacquired, and the retry was answered`
21 times in five `tcp` runs, each a second lost, because 8,000 yields on a busy core outlast
`net-stack`'s 1 s deadline. No time bound was the right one, because the poll waited for traffic, which
is the caller's to wait for: the e1000, GENET and dwmac drains never waited, and `net-stack` paces its
empty polls. The RTL8168's single-frame read and batch drain now return what the ring holds, as they do.
Hardware-verified on the T630 the same day (`30932658`): five `tcp 1.1.1.1 80` runs, `godspeed check`,
`ping 8.8.8.8` 5/5 and `ping 192.168.4.1` 10/10, with no op 9 timeout and no capless request in the boot,
against 21 timeouts in five runs on `main`'s image an hour earlier. And on the Wyse 5070 the same day, on
two images (`30932658`, then `0eac178f`): no op 9 timeout in any `tcp`, `godspeed check` or `ping`, nor
through a ten-round `chaos max-carnage all-services` on the second.

**Verified:** builds for every port, and in QEMU on 2026-10-03 for the e1000: `osdev test shell` 215 passed, 0 failed (the two skips are the EHCI flood, which this QEMU has no controller for); the e1000 came up 6 times, its reset never failed to self-clear, and ARP, ping to the gateway and continuous `ping` passed through it, as did `chaos max-carnage`. And on the T630 (RTL8168) the same day: the RTL8168 reset self-cleared on all 20 starts (boot and `chaos max-carnage all-services`, 50 rounds, 337 kills), no transmit timed out, and `ping 8.8.8.8` answered 4 of 4 before chaos and after it.

## Step 1k: `ahci` on `wait` and `delay` (2026-10-03)

The x86 SATA disk, and the first conversion where the budgets had to be DERIVED rather than kept,
because most of what it had were not durations at all:

| Wait | Before | Now |
|---|---|---|
| command engine stopping (CR, FR) - three sites | 1,000,000 MMIO reads | `until`, `ENGINE_STOP_WAIT` 500 ms (AHCI 1.3.1 10.1.2) |
| PHY link up after COMRESET, BSY clear after it | 1,000,000 reads each | `until`, `LINK_WAIT` |
| port idle before a command | 2,000,000 reads | `until`, `CMD_IDLE_WAIT` 1 s |
| command slot clearing | 5,000,000 reads | `until`, `CMD_DONE_WAIT` 5 s |
| boot link waits and task-file ready (three) | `400_000_000` raw counter cycles | `until`, `LINK_WAIT` 300 ms |
| COMRESET DET hold (two) | `4_000_000` raw counter cycles | `delay::hold`, `COMRESET_HOLD` 2 ms |

**The command budgets come from the caller's deadline.** `fs` gives every block request 30 s and
`issue_io` makes up to three attempts with a port recovery between them, so one attempt has to fit in
under ten seconds or a failing disk is reported to nobody - `fs` has already given up. 1 s idle, 5 s
command and about 1.6 s of recovery (an engine stop and a full COMRESET) is about 7.6 s an attempt and
23 s for three. The counts they replace could not promise that: at a microsecond an MMIO read, three
attempts of seven million reads is 21 s before any recovery.

**The raw cycle counts were durations only on the T630.** 400,000,000 cycles is 200 ms on its ~2 GHz
counter and longer on a slower one; `LINK_WAIT` is 300 ms, which keeps every board at or above what it
had. The COMRESET hold is 2 ms, twice the spec's minimum, as the old count was on the T630.

`issue` and `identify` now take a `ServiceContext`; every caller already held one. Expiry behaves as
before everywhere: the port-bring-up waits proceed after their bound and leave the command that follows
to report the port, and the command waits return the same errors they did.

**Not converted here:** `block-driver`'s `xhciblk.rs` (the Pi 4 and VisionFive disk, through `xhci`)
builds its capacity deadline by hand. It is the same crate on other boards, so it is left for a step
that is tested on them.

**Verified:** builds for every port, and in QEMU on 2026-10-03 on an `ich9-ahci` disk: `osdev test fs-restart` 11 passed, 0 failed - GSFS flashed, a file written and read, `fs` killed, re-mounted and the file read back. (`osdev test shell` passed too, 215 of 215, but it attaches no SATA disk, so it does not count here.) And on the T630 the same day, on its Samsung SATA SSD: `block-driver` brought the port up and IDENTIFYd the disk on all 24 starts (boot and `chaos max-carnage all-services`, 50 rounds, 347 kills), no command timed out, waited on a busy port, failed or needed a retry, and after chaos `selfcheck` ran 524 with 0 failed, its filesystem check finding 17 files consistent with nothing to repair.

## Step 1l: `ehci` on `wait`, and `delay::hold_parked` (2026-10-03)

The last x86 driver. It also adds `delay::hold_parked` with ONE caller, which departs from step 1f's
condition ("when a second does it, it belongs here") and from this library's own rule that a mechanism
is found written out more than once. Recorded rather than hidden: it was moved so `ehci` could drop its
last hand-built timing loop, and it is on probation until a second driver parks. `xhci`'s 55 ms
recovery hold is the candidate. (This step first said `ehci` was the second driver to need a long hold
and so met step 1f's condition. `xhci` is the other long hold, and it still spins; the 2026-10-03 audit
caught the claim.)

**`delay::hold_parked`.** `ehci`'s own reset delay (delay_cycles, now gone) slept through a USB
reset timing (100 ms reset hold, 20 ms recovery, 50 ms debounce) and spun out only what the sleep left, because spinning all of it read
100% of a core in `observe` with nothing plugged in - the rescan loop holds on every turn. A MINIMUM
allows the late wake a sleep can give; the spin covers an early one. That is now
`delay::hold_parked`, and `ehci`'s eleven reset timings call it. It is a separate call from `hold`
rather than a change to it, so `xhci`'s 55 ms recovery hold, verified spinning on the Pi 4, keeps the
timing it was verified with; moving it to the parked hold is a step of its own.

| Wait | Before | Now |
|---|---|---|
| reset hold, recovery, debounce (eleven sites) | `200_000_000` / `40_000_000` / `100_000_000` raw counter cycles | `delay::hold_parked`, 100 / 20 / 50 ms |
| `wait` - a register bit | 250 ms, ended by `read_tsc() >= end` | `await_hw` |
| a control transfer's status qTD | `2_000_000_000` raw cycles (~1 s on the T630), ended by `>=` | `await_hw`, 1 s |

`await_hw` keeps the shape both waits already had - yield for the first 2 ms, then park between looks
(a 1 ms sleep, one scheduler quantum in practice) - on two PACED deadlines, one for the budget and one
for the spin phase. The spin phase's has to be paced: as first written it was a polling deadline,
which on an uncalibrated clock never expires, so every look was a yield and the budget's 250 or 1,000
paced looks were spent yielding - ending the wait far short of its budget. The audit caught it before
any hardware ran it; paced, the spin phase ends after two looks and the rest park. The comparisons it
replaced were `read_tsc() >= end` against a `wrapping_add`, which a counter wrapping mid-wait ends at
once. The raw cycle counts were the intended times only on the T630's ~2 GHz counter; they are those
times now on every board.

**Verified:** builds for every port. On the T630, NOT YET.

## Step 2: `gs::driver::irq` - interrupt waiting, tested by audio (2026-10-03)

**Where it came from.** Three drivers wait for their interrupt by hand - `xhci`, `ehci` and `dwc2` - and
each idles the same way: a timed receive on its endpoint, then a decision about what woke it. The
kernel's notification is a one-byte message naming the vector; anything else on the endpoint is a
client's request. The copies' own comments record what getting that wrong cost:

- **`dwc2` took a request and dropped it** whenever it had no disk, so `block-driver` - blocked in
  request/reply - hung before its first log line, and `fs` with it. A receive consumes; it does not peek.
- **`xhci` counted every wake as an interrupt**, so with a disk attached its "waking on interrupts" line
  was set by disk requests and proved nothing about MSI.
- **A receive deadline of zero blocks forever**, so a budget that rounds to zero turns the watchdog
  into a hang.

`irq::Irq::wait` is that loop once: it returns `Interrupt`, `Request(message)` or `Timeout`, and a
request comes back to the caller to be served. Its deadline is never zero (a host test pins it, with
the uncalibrated case floored to one scheduler quantum, the answer `duration_cycles` already gives).
With no interrupt routed it is a timed wait that still serves requests, so a driver keeps one loop.

**The test was audio, which none of the three resembles.** `audio-driver` refills a ring of sound when
the HD Audio stream says a period has played: each buffer descriptor asks for an interrupt on
completion, and the driver asks for a vector in its spawn row (`hwclass::pci_irq`). It fit without
bending - the refill loop's wait became `irq.wait(watchdog)`, and the three outcomes are three arms: the
interrupt clears the stream's status and re-arms, a request is refused (the driver has no protocol
until A4), a timeout counts a watchdog wake. The idle loop uses the same wait, which also passes over a
late interrupt raised while the stream was stopping instead of treating it as a request.

**Verified in QEMU** (`build/audio_irq_qemu.log`): the kernel routed MSI vector `0x30` to the HD Audio
controller, the tone played with 0 underruns, and the refill ran on **13 interrupts and 0 watchdog
wakes** - the same in the instance the supervisor restarted after a kill, which got the same vector
back. The prediction was 12, the periods the tone fills (11.7, rounded up); 13 twice is not explained
yet. The likely cause is the stream's position lagging its interrupt, so the twelfth look reads just
short of the tone, and that is a hypothesis until the position at each interrupt is logged.

**Not done: `xhci`, `ehci` and `dwc2` are still hand-written.** Converting them is the step that proves
the library replaced its sources rather than joined them, and each needs its own hardware (the T630
and the Pi 2), so it is its own work, one driver per step.

## Step 3: the grants - `registers`, `arena` and its layout (2026-10-19)

**Why now.** `backlog/71` put `gs::driver` inside the v1 promise, grow-only, and named the end of step 2:
no driver reaching past the standard library for its grants. Eleven drivers still took them with the
SDK's `ctx.mmio()` and `ctx.dma_region()`, 22 call sites, and the CLI's `driver` template did too.

**What was repeated, measured.** Across those drivers: about 640 arena accesses, 107 `phys_at` calls
turning an offset into the address a device is given, 33 hand-kept offset constants and TWO asserts
between them checking that nothing overlapped. The day this was built, the RTL8168's 24 receive buffers
filled its arena to the last 4 KiB and one of those two asserts was all that kept its counters out of a
buffer. That is a mechanism written out by hand seven times, which is this library's test for membership.

**Decided by the operator, 2026-10-19.**

- **The names are what the grants are to a driver author: `Registers` and `Arena`.** Not `Window` (the
  kernel's word for how a grant is made) and not `Mmio` / `Dma` (the SDK's, which would make the
  mechanism's name the promise).
- **The arena comes with its layout, on this branch,** rather than after every driver had its grants.

**The decisions inside it, and why.**

- **Alignment is of the PHYSICAL address**, because that is what the device checks. On a page-aligned
  arena the two agree up to 4 KiB; past that, or on an arena that is not page-aligned, only the physical
  one is right. A host test pins an arena whose base is only 64-aligned.
- **`layout` takes the arena.** Once laid out, it is reached only through its parts, so the parts are the
  only description of where things are. `Arena` is not `Copy` for the same reason; a `Part` is, because
  copies of a part are views of the same bytes.
- **Every part access is bounded to the part,** and an access past it ends the driver naming the part -
  as an access past the arena always did (SEC-4), one boundary earlier. A ring index running off its
  ring is caught at the ring.
- **A refusal is a sentence the driver can log as it stands**: ``the arena (64 KiB) has no room for
  `tally` (64 bytes, aligned to 64, after 64 KiB)``. What to do then stays the driver's.
- **A physical end that would wrap the address space is refused.** No real grant looks like that; the
  host test that found the gap is why the check exists.

**AHCI first** (x86; GENET on the Pi 4 is the second, unlike, driver). Its four parts - the command list,
the received FIS, the command table and the data - are taken with AHCI's alignments and land exactly
where its hand-placed offsets were: `command list at 0x0, received FIS at 0x400, command table at 0x500,
data at 0x1000 (36864 of 65536 bytes)`, logged once at start. One check was added while converting it:
a command's byte count is now checked against the data part before the PRDT tells the device to move
that many, because nothing on the CPU side can stop the device once it is told. QEMU: `osdev test files`
270/0, `fs-restart` 11/0, `fs-ioretry` 5/0, `fs-journal` 11/0. Seen on the T630 at `27201c83` (the layout line
above, the disk mounted and a `godspeed fetch` written to it); owed: a card on the Wyse.

**GENET second** (the Pi 4, `4e0c733d`). Its arena is two page-aligned parts, the receive buffers at 0x0 and
the transmit buffers at 0xC000 of its 64 KiB, where the hand-placed offsets put them; the layout's refusal
replaces the const assert that checked they fit, and an arena that does not fit is said with the part's name
and served as no arena at all. Owed: a card on the Pi 4.

**The e1000 and the RTL8168 third** (`nic-driver`, one arena shape for both). Five parts - the TX ring, one
TX frame buffer, the RX ring, the 24 RX buffers and the tally - page-aligned but the tally (64), landing where
the offsets were: `tx ring at 0x0, tx buffer at 0x1000, rx ring at 0x2000, rx buffers at 0x3000, tally at
0xf000 (61504 of 65536 bytes)`, logged once. The assert that the buffers and the tally fit went with the
offsets, and four entries left Commandment III's duplicate-constant debt with them (`dwmac` keeps its own).
QEMU (the e1000): `osdev test download` 13/0, `godspeed` 166/0, `shell` 276/0. Owed: the RTL8168 on the T630
and the Wyse.

**`audio-driver` fourth.** Four parts at HDA's 128-byte alignment, the sound page-aligned: `CORB at 0x0, RIRB
at 0x400, buffer descriptors at 0xc00, sound at 0x1000 (69632 of 98304 bytes)`. Its own size check
(`ARENA_NEEDED`) is the layout's refusal now, so an arena too small says which part did not fit. QEMU: `osdev
test audio` 69/0, the WAV read back. Owed: a card on the Wyse and the T630.

**`xhci` fifth, its grants only.** Its register window and arena come through `gs::driver` (`Registers`,
`Arena`) on every port, and the arena is still reached at its offset constants: its layout - shared controller
structures, its per-device slices, the scratchpad and the disk's region, with the hub probe deliberately
inside the ERST page - is the next step, and the largest of any driver. QEMU: `osdev test iommu` 1/1 (the
keyboard bound through the confined domain) and, on RISC-V `virt` with a USB disk behind `qemu-xhci`, `drives
flash data`, a write read back and `drives check` with 0 bad. Built for the Pi 4 and the VisionFive. Owed:
a card on any board with a USB keyboard - every board but the Pi 2 has one behind `xhci`.

**`dwc2` sixth, its grants only** (the Pi 2). The same change as `xhci`'s, across its nine files; its arena,
whose layout is per channel and per device, stays at its offsets for now. It found a gap in a build check:
`scripts/arm_build.py` proves a hardware image carries the VideoCore bus alias by finding the `orr` that
applies it, and it matched three fixed bytes - one register allocation, `orr r2, r2, #0xC0000000`. Moved onto
`gs::driver`, the compiler chose `orr r3, r0, ...` and the check said the alias was missing. It now matches
the instruction by its fields, any registers and condition; a `--qemu` build still verifies as having none.
QEMU (`raspi2b`, `arm_run.py --usb --usbdisk`): the keyboard connected, `drives flash data`, a write read back,
`drives check` 0 bad. Owed: a card on the Pi 2.

**`ehci` seventh, its grants only** (x86; the T630's keyboard sits behind its hub). No suite attaches an EHCI
controller, so it was booted by hand on q35 with QEMU's `usb-ehci` and a `usb-kbd`: the reset, the port reset
and the control transfers through the arena (the device descriptor, the address, the configuration) ran, and
the log matched the code before the change line for line, both stopping at `Get_Hub_Descriptor failed`
because the driver takes the high-speed device for the hub the T630 has. QEMU cannot model that hub: its
`usb-hub` is full speed and will not attach to EHCI. Owed: a card on the T630, with step 1l's.

**`pwm-audio`, `dwmac` and `wifi-driver` last, their grants only.** The same type change; none of them runs
in QEMU (no jack, no dwmac, no radio is granted there), so each is built for its boards - the Pis, the
VisionFive, the Pi 4 and the VisionFive - and owes its card. With them no compiled service or example takes a
grant from the SDK, and `one_way_check.py` counts the four grant calls, shown to fail on a `ctx.mmio()`
planted in `examples/e1000` and pass once it was removed.

**The remaining five arenas laid out by name (2026-10-20).** Each logs its layout once at start, and each
part landed where its constant was, with one exception, said below.

- **`pwm-audio`**: two parts, the control blocks at 0x0 and the ring at 0x1000. Its size check (`ARENA_NEEDED`)
  is the layout's refusal; the bus address the DMA engine is given is computed from a part's physical address.
  QEMU `raspi2b`: the layout line, then the pacing check refusing QEMU's unpaced DMA model as before.
- **`dwmac`**: four parts, the rings at 0x0 and 0x100, the buffers from 0x1000 and 0x3000. A MAC that will not
  come up hands its grant back to try again on a cable; the parts are `Copy`, so it hands the parts back.
  Built only: QEMU has no dwmac.
- **`ehci`**: two parts, one control transfer's structures (its QH, three qTDs, the setup packet and the
  data buffer, at their offsets within the part) at 0x0, and the poll slots at 0x400. Booted by hand as
  before: the same lines, stopping at the same `Get_Hub_Descriptor failed`.
- **`dwc2`**: eleven parts in a new `parts.rs`, one per buffer the controller is pointed at, so the pairwise
  const asserts between them are gone. **The exception:** the hub's status buffer sat at 0x300, on the
  mass-storage CBW, which none of those asserts covered; it is at 0x280 now, since two parts cannot share
  bytes. QEMU `raspi2b`: the keyboard, a USB disk written and read back, `drives check` ok.
- **`xhci`**: twelve parts - the DCBAA, the command and event rings, the ERST with the hub probe in its own
  part at the tail of the ERST's page (0x3f00, where it was), the input context, the data and config buffers,
  the six device slices as one part (the slice helpers address within it), the scratchpad array and its
  256 pages, and the disk's region, which `msc` reaches as its own part. They fill the 292-page arena
  exactly. QEMU: `osdev test iommu` 1/1, the keyboard bound; RISC-V `virt` with a USB disk, `drives flash
  data`, a write read back, `drives check` 0 bad.

Each owes the card its grants step already owed; none adds one.

## Step 4: the interrupt waits of `ehci`, `dwc2` and `xhci` on `irq` (2026-10-22)

Step 2 built `irq` from these three drivers' hand-written copies and left the copies in place: a driver's
wait is its structure, and changing one is owed a card on its board. This step moves them.

**One addition first, found in two of them.** `dwc2` and `xhci` both drain their endpoint without blocking -
a bounded loop of `try_recv` - and block only at the end of a pass, so a burst of requests is served in one
pass. Each drain picked the interrupt out by hand. `Irq::take` is that drain's receive: the interrupt or a
request, or `None` when nothing is queued, sorted by the same test `Irq::wait` makes, so the two cannot
disagree. `dwc2` once dropped an interrupt in a drain as a capless request and left its line masked for
good; that test now lives in one place.

- **`ehci`**: its interrupt-driven wait is `Irq::wait`. Only the interrupt is acked and re-armed; the drain
  that acked and re-armed on any message is gone, and a message that is not the interrupt is dropped as it
  was, since nothing sends this driver a request it answers. Its vector constant is deleted: the driver names
  no vector.
- **`dwc2`**: all three receives - the no-disk drain, the block drain and the end-of-pass wait - go through
  one `Irq` (`take`, `take`, `wait`), and so does the loop a `dwc2` with no hardware runs. Its vector constant
  and its hand-written test of it are deleted.
- **`xhci`**: the main loop's wait is `Irq::wait`, and the one-request drain after it is `Irq::take`, which
  now counts an interrupt that arrives mid-pass instead of handing it to the block server as a capless
  message. It still never re-arms, as before: its interrupt is an MSI. The three idle drains where nothing is
  enumerated answer radio requests "no device" and never wait for an interrupt, so they stay `try_recv`.

No kernel change and no new authority.

**Hardware, 2026-10-22, all at `dff477a3`, each with `chaos max-carnage all-services 100` and `selfcheck`, no
kernel panic on any:**

The operator hot-plugged the keyboard on every board, and each driver found it again.

- **VisionFive 2 Lite (`xhci`):** keyboard and stick through the hub, re-found after two port moves; cable
  download 1.9 MiB/s, checked; 100 rounds; selfcheck 600/0, 1 skipped (registry not reachable). Its heartbeat
  says `0 MSI`, as it did before: this port has no PLIC, so the card shows the timeout and request paths, not
  the interrupt.
- **Pi 2 (`dwc2`):** keyboard, disk, cable (`ping` answered, two downloads checked); the USB interrupt count
  climbs past 50,000, so the interrupt path is the one taken; 100 rounds; selfcheck 659/0, 1 skipped (no PCI).
- **Pi 4 (`xhci`):** MSI count 1,018 at 61 s and 4,530 at 121 s; three downloads checked; 100 rounds;
  selfcheck 600/0, 1 skipped. It also printed the `polling input at the 10ms tick` line, which the card did
  not predict; that line is decided by a report found on a pass no interrupt woke, which this step did not
  change, and it has been printed on boots before it. Whether the Pi 4 printed it before is not checked.
- **HP T630 (`ehci`, with `xhci` beside it):** `irq: FIRST delivery of vector 0x29` reaches `ehci`, so its
  interrupt arm ran; its heartbeat still says `polling yes (interrupt does not cover HID)`, as it did on
  2026-10-08 and 2026-10-10 - the low-speed keyboard behind the hub completes without the interrupt. Two
  downloads checked (3.2 and 4.4 MiB/s); 100 rounds; selfcheck 666/0. `xhci` woke on MSI.
- **Dell Wyse 5070 (`xhci`):** MSI count 648 and then 1,303 a minute later after the chaos run; three
  downloads checked (1.8 to 2.2 MiB/s); the keyboard re-found after two disconnects before the run and after
  each kill in it; 100 rounds; selfcheck 666/0. It printed the same 10 ms poll fallback line as the Pi 4.

## Step 5: a driver's remaining SDK calls, wrapped (2026-10-22)

**The operator's decision**, when the branch was to close: what a driver still called the SDK for directly
comes through `gs::driver` as well - "just an interface that wraps the hard stuff" - so a driver has one API
to learn. That is a different route from the one this document gives for a MECHANISM (found repeated, then
built). These are not mechanisms a driver writes out; each is one kernel call that a driver must name and
rely on, which is the test `gs` already applies (`backlog/71`), and the same reasoning that brought the
grants in at step 3.

- **`input`**: `push` (`console_push`, the keyboard drivers' 12 calls) and `ready` (`signal_input_ready`,
  `xhci`'s 3).
- **`power`**: `set` (`device_power`, `wifi-driver`'s 6). It keeps the SDK's answer: `true` only on a pin
  read back at the level asked for.
- **`device`**: `board_mac` (`dwc2`), `pci_id` (`nic-driver` 2, and the shell's `hardware` list),
  `emmc_base_clock_hz` (`wifi-driver`, and `block-driver`'s uncompiled `sdhci.rs`), `pci_cfg_read`
  (`hw-enumerator`).
- **`gs::program::mode`** (`probe_mode`), for `pwm-audio`, `observe` and `probe`. Not a driver's: a mode is
  any program's, so it is in `program`.

Each wrapper is `#[inline(always)]` over the SDK call, so the code a driver runs is the code it ran.
`one_way_check.py` counts all eight SDK methods from today: 34 call sites converted, every crate at zero, and
a new crate held there. No kernel change, no new authority, no `unsafe`.

**And the CLI's driver template, conformed the same day.** `godspeed new driver` generated a driver on the SDK's
`ctx.mmio()` with a wait counted in sleeps; it is on `gs::driver::registers` and `wait::until` now
(`godspeed-cli`). `osdev test kinds` installs one package of each kind the CLI makes - service, utility, app, driver,
built from the templates untouched - and sees each do its job, the driver driving QEMU's `edu`: 19/0.

## The contributor's door: every driver granted by its contract (2026-12-04)

**The operator's rule:** MISCIS stays exactly as it is, and everything else is bolted on, our own drivers
included, through the same door a contributor's driver uses. The code half of that was already true: every
driver is on `gs::driver`, and the one-way ratchet holds them there. The half that was not true is how a driver
gets its AUTHORITY.

**The door.** A contributor's driver states what it needs in its contract. The supervisor reads that contract
with one reader (`check::contract`, `services/godspeed-pm/src/check.rs`) and turns it into a spawn request by
one set of rules (`installed::device_grant` and `installed::memory_limit`, `services/supervisor/src/installed.rs`):
a PCI device by class, its interrupt, a DMA arena of at most 2 MiB, peers, memory, a preferred core. No privilege
bit, no address, no vector.

**The side entrance, which is closing.** Our own drivers were started from rows written by hand in the
supervisor (`IMAGES`, and a USB host table retired 2026-12-06), each its own privilege word, peer list, device word and arena size. Their
contracts existed, but as copies `contract_check.py` compared against the rows. So a built-in driver could be
given things no contract can ask for, and nothing measured how many did.

**What moves.** A driver whose contract can say everything its row said moves to the supervisor's `BUILTIN`
table: its name, its image and its contract, embedded as text and read at spawn by the same reader and rules as
an installed package's. Its row is deleted. Three gates hold the move:

- `contract_check.py` stops reconciling it (there is one declaration now) and instead refuses any key in its
  contract that the reader does not act on. The list of keys is read from `check.rs` itself, so the gate and the
  reader cannot disagree. A key the reader ignores would be a claim of authority the driver is never given.
- `commandments.py` (`VII-service-grants`) reads the grant from the contract and names the contract as the
  grantor. The pin does not change when a driver moves, which is how the move proves it gave the driver exactly
  what its row did.
- `site_check.py` counts `BUILTIN` among the programs the supervisor starts.

**What still differs, by design, and the whole of it:** a built-in driver's image is in the supervisor rather
than on the disk, so it is approved by whoever built the image rather than by an answer at install; it is in
`MANAGED`, so it is restarted for ever rather than five times; and system-only authority (item 3 below), which a
built-in's contract declares and the supervisor honours only where its `SYSTEM_ONLY` table names that driver.
The first two are said in the `BUILTIN` comment, the third beside `SYSTEM_ONLY`.

One change reached contributors in the same step: `[placement] core` is read now, for an installed package as
for a built-in driver, as a PREFERENCE that falls back to round-robin.

### The checklist a driver moves by

1. Its contract is its grant: a `BUILTIN` row, and no row in `IMAGES` (or in the USB host table, while there was one).
2. Every key in its contract is one the supervisor reads (`contract_check.py`).
3. No privilege bit. A driver that needs one waits for a decision on that bit: a contract key a contributor can
   ask for too, behind an operator question at install, or system-only with its reason recorded here. Decided so
   far: `PCI_CFG` is system-only (operator, 2026-12-04). It reads ANY device's configuration space, which is bus
   discovery, the system's job; a driver for one device is told where its own device is and needs no more.
   `hw-enumerator` is its one holder, and the only exception this checklist has. `CONSOLE_PUSH` was system-only until
   2026-12-29. A package may now ask for it (`console_push = true`) as the driver of the keyboard controller and as
   nothing else, and the operator is asked about it by itself (CLAUDE.md 14.1).
4. No device a contract cannot name. Decided (operator, 2026-12-04): a FIXED device - a block on the board no bus
   enumerates - is named by KIND, `hw_device`, and that is open to contributors, approved at install like a PCI
   class. The schema already had the key and every such driver's contract already used it; the supervisor's
   reader now acts on it (`audio_pwm`, `wifi_sdio`, `framebuffer`, `dwc2`, `nic`, `xhci`, `ehci`), the kernel
   resolves the window from what it knows of the board as it always did, and a package that names a kind takes
   that device over from its in-tree driver exactly as for a PCI class. A device that answers at I/O PORTS has no
   window to map; its registers are `gs::driver::ports`, one access at a time through the kernel, which refuses a
   command that would reach past the device (2026-12-29, `docs/ps2-keyboard.md`). The first is a PC's keyboard
   controller, kind `keyboard_controller`.
5. No board word (`mode`) and no `build.rs` fact deciding its grant. A driver that must tell boards apart asks
   the board: InspectKernel query 30, `gs::driver::device::soc` (operator, 2026-12-04), which names the
   system-on-chip - BCM2836, BCM2711, JH7110 or none - from what each port is built for or reads from its device
   tree. It names a chip, never an instruction set, and a contributor's driver gets the same answer.
6. Its pin in `COMMANDMENTS.baseline.toml` is unchanged by the move, or the difference is recorded.
7. QEMU first, then a card on all five boards: every move changes the supervisor, which runs on all of them.

### Where each driver stands

| Driver | Lines | What keeps it out | State |
|---|---|---|---|
| `audio-driver` | 2,217 | nothing: a PCI class, its interrupt, a 96 KiB arena, `fs` | **moved**; QEMU: `osdev test audio` 69/0 (a first run missed one check by one block of silence, 8 of the 9 needed, and passed on the re-run); cards: not yet |
| `hw-enumerator` | 392 | nothing, once `PCI_CFG` was decided system-only (item 3): its contract declares it and the supervisor's `SYSTEM_ONLY` honours it for this driver alone; a package that asks is refused at install | **moved**; QEMU: the x86 suites, and the RISC-V `virt` boot finds its 1 device; cards: not yet |
| `pwm-audio` | 989 | nothing, once a device kind was opened (item 4) and the board came from query 30 (item 5) | **moved**; its board word and `build.rs` fact deleted; QEMU: `raspi2b` picks the Pi 2's settings by query 30 (QEMU has no PWM, so no jack comes up), `raspi4b` boots; cards: not yet |
| `wifi-usb` | 4,878 | nothing, once its peers were decided (option A below): its contract lists every host that can serve the dongle and `fs`, and the supervisor grants the ones the image holds a program for (`image_holds`), for every built-in driver | **moved** (2026-12-05, branch `feat/drivers-door`); `board::WIFI_USB_PEERS` deleted; started when a host it is wired to reports the dongle, and since 2026-12-06 that dongle is its contract's (`hw_usb = "0bda:8176"`, `usb_matches`), not a row in the supervisor's text - branch `feat/wifi-usb-door`; GDCS `S1.device` passes it; QEMU: see the commit; cards: not yet |
| `nic-driver` | 5,729 | nothing, once both notes below were decided: its contract names the PCI class AND the `nic` kind, given the kind on a system-on-chip (query 30) and the class elsewhere (`DeviceGrant::on`, open to contributors too); its peers where the image holds them; `hw_dma = "528KiB"`; and it asks for confinement, as every contract does | **moved** (2026-12-05, branch `feat/drivers-door`); its peer constant and its two board facts (is the NIC on PCI, is there a radio bridge) deleted; the Commandment VII pin lost `hw:BAR_AUTO`, which named which window of the device, not an authority; **merged into `feat/v1-groundwork` 2026-12-06 ahead of the T630 card, on the operator's word; CLAUDE.md 6.4 amended the same day to say it asks for confinement and the RTL8168 card is owed**; QEMU: see the commit; cards: not yet |
| `block-driver` | 2,626 | nothing, once both notes below were settled for it (operator, 2026-12-06, option B): the SATA controller by PCI class with `hw_confine = false`, honoured because the supervisor's `UNCONFINED` records why; and its USB host by REPORT (`hw_usb_class = "08"`), given only while that host has a disk bound and never where the machine has the SATA controller; core 1, moved to 2 on a `dwc2` board (`BOARD_PLACED`) | **moved** (2026-12-06, branch `feat/block-door`); its row, the board's peer constant and its `build.rs` board table deleted - it chooses AHCI or the USB disk at run time by what it was given; both keys system-only, refused for a package; the Commandment VII pin unchanged; QEMU: see the section below; cards: not yet, on all five boards |
| `wifi-driver` | 11,444 | nothing, once a device kind was opened (item 4): `wifi_sdio`, its peers `fs` and `power`, core 3; its contract dropped the raw address it carried (`hw_mmio`), which no contract is granted by | **moved** (2026-12-05, branch `feat/drivers-door`); QEMU: `raspi4b` boots, the radio's window and power control granted by kind as before, no radio in QEMU; cards: not yet |
| `console` | 1,785 | nothing, once a device kind was opened (item 4) and its core decided (operator, 2026-12-06): the supervisor's placement on a `dwc2` board wins over the contract's preference, recorded beside `SYSTEM_ONLY` as `BOARD_PLACED` | **moved** (2026-12-06, branch `feat/drivers-door`); its contract says core 0 and the Pi 2 places it on 3, as before; QEMU: `raspi2b` spawns it on core 3 with its framebuffer; cards: not yet |
| `ehci` | 2,027 | nothing, once CONSOLE_PUSH was decided system-only (see `dwc2`): the `ehci` kind, `hw_dma = "64KiB"`, its peers `events` and `supervisor`, core 3 | **moved** (2026-12-06, branch `feat/drivers-door`); its peer constant deleted; the vector its contract wrote removed; still in `SDK-DEPENDENCY.baseline.txt`; QEMU: `osdev test driver-packages` 38/0, `ehci` spawned with its 64 KiB arena, binding and reporting the suite's stick; cards: not yet |
| `xhci` | 8,623 | nothing, once CONSOLE_PUSH was decided system-only (see `dwc2`) and a contract may name a PCI class with its interrupt AND a kind: the class with `hw_pci_irq` on a PC, the `xhci` kind on a system-on-chip, whose interrupt is the kernel's for that board (`DeviceGrant::on`; the combination was refused until 2026-12-06); `hw_dma = "1376KiB"`; its peers where the image holds them | **moved** (2026-12-06, branch `feat/drivers-door`); the last host, so the USB host table is gone; its peer constant and the board fact choosing its interrupt deleted; still in `SDK-DEPENDENCY.baseline.txt`; QEMU: see the commit; cards: not yet |
| `dwc2` | 7,978 | nothing, once a device kind was opened (item 4) and CONSOLE_PUSH decided (operator, 2026-12-06): system-only, declared `console_push = true`, honoured for the USB hosts `SYSTEM_ONLY` names and refused for a package; its arena `hw_dma = "128KiB"`; the vector its contract wrote (`hw_interrupt`) removed, since the kind carries it | **moved** (2026-12-06, branch `feat/drivers-door`); its peer constant deleted; still in `SDK-DEPENDENCY.baseline.txt`; QEMU: `raspi2b` spawns it on core 0 with its 128 KiB arena, the USB keyboard enumerates, and `caps dwc2` shows `console_push`; cards: not yet |

### Open for the operator: what differs by board (written 2026-12-04)

A contract is one file for every board. Three drivers are given different things on different boards today, each
by a `board::` constant in the supervisor that `build.rs` decides:

| Driver | What differs | Today, per board |
|---|---|---|
| `wifi-usb` | its USB host | `dwc2` on the Pi 2, `xhci` everywhere else; `fs` always |
| `block-driver` | the host its disk is behind, and its core | `dwc2` (Pi 2), `xhci` (Pi 4, VisionFive), none (PCs, AHCI); `events` always; core 2 where there is a `dwc2`, else 1 |
| `nic-driver` | its peers, and its device | peers `dwc2`, `wifi-driver`, `wifi-usb`, `events` in the combinations each board has; device a PCI class on the PCs, the SoC NIC by kind elsewhere |

Every one of those contracts already lists the UNION of its peers (`wifi-usb`: `dwc2`, `xhci`, `fs`), because
`contract_check.py` reconciled them against the union.

**Option A - the union, granted where it exists.** The contract lists every peer the driver can have, and the
supervisor grants the ones this image holds a program for, as a declared peer that is not running is already
handled. No new key. Measured against today's tables, it gives:

- `wifi-usb`: exactly today's grant on every board. No board holds both `dwc2` and `xhci`.
- `nic-driver`: exactly today's peers on every board.
- `block-driver`: today's grant on four boards, and ONE MORE on the PCs - a send capability to `xhci`, which it
  never uses, because their disk is AHCI. A grant that buys nothing is standing authority a compromise inherits
  (3.1, 26.9), and the `VII-service-grants` pin would NOT show it: it reads the union, as it does today.

**Option B - a peer named by role.** The contract says `ipc_send = ["@storage-host"]` and the supervisor resolves
the role to the board's host. Exact on every board, but it is a new contract concept, open to contributors or not,
and it puts a board-shaped word back in a contract under another name.

**Option C - per-board sections in the contract** (`[board.pi2]`). Rejected here, not offered: it is the board
word item 5 removed, moved into the contract.

**The device and the core, separately.** `nic-driver` names a PCI class on the PCs and the `nic` kind elsewhere,
and `device_grant` refuses a contract that names both. And `block-driver`'s core differs by board for a hardware
reason (the Pi 2's `dwc2` timing; since 2026-12-30 it prefers core 2 on every board), while a contract's `[placement] core` is one number. Two
ways to settle each: let a contract name a class AND a kind, meaning "whichever this board has", and let the
supervisor's own placement rule for a `dwc2` board stand over a contract's preference (it is a preference since
2026-12-04); or leave both drivers out of the door until there is a third case.

**Recommendation.** A for `wifi-usb` and `nic-driver` now - both are exact. For `block-driver`, A plus one
recorded line: the PCs' unused `xhci` capability is accepted and named beside `SYSTEM_ONLY`, or `block-driver`
waits. `nic-driver`'s device: class-or-kind, which is a reader change only. `block-driver`'s core: the
supervisor's `dwc2` placement wins over a contract's preference, recorded beside it.

### Open for the operator: a driver the IOMMU must not confine (written 2026-12-04)

A contributor's driver with a PCI device is always spawned asking for confinement; whether it happens is the
kernel's, per device (6.4). Two in-tree drivers are spawned NOT asking, and no contract key can say that:

- `block-driver`: the AHCI controller keeps a stale DMA pointer from the firmware, and confinement faults it
  (CLAUDE.md 6.4, `DEVICE_WHY`). Measured, on the T630.
- `nic-driver`: its row asks for no confinement and NO REASON IS RECORDED - `DEVICE_WHY` says so in as many words.

On every board but the two x86 ones nothing is confined anyway, so this decides one thing: whether a driver may
turn DOWN confinement on a machine that could give it - kernel-equivalent reach where it need not have it (6.4).

**Option 1 - system-only, like `PCI_CFG`.** A contract key (`hw_confine = false`), honoured only for drivers
`SYSTEM_ONLY` names with their reason; a package asking for it is refused at install. Recommended for
`block-driver`: the reason is real, measured, and about firmware no contributor's driver should need to mirror.

**Option 2 - open, behind an install question.** A contributor's driver may ask, and the operator is told that
this driver will reach all of memory even on a machine that can confine it. Honest, but it is a question nobody
can answer well, and the DMA question already asked is the weaker form of it.

**Option 3 - confine it.** For `nic-driver` first: no reason is recorded, so try it. QEMU (`osdev test iommu`
runs q35 with `amd-iommu`; the e1000), then the T630 (RTL8168). The Wyse has no AMD-Vi, so nothing is confined
there whatever the row asks. If it works, `nic-driver` needs no key and its row's `false` was never a decision.
If it faults, the fault is the reason, and it joins `block-driver` under option 1.

**Recommendation.** Option 3 for `nic-driver`, then option 1 for whatever is left. Option 2 is not recommended.
**Decided (operator, 2026-12-04): as recommended**, here and in the note above - the union where the image holds
the peer for `wifi-usb` and `nic-driver`, `block-driver` held rather than given an unused capability, no
per-board sections and no peers by role, no install question that lets a package refuse confinement.

#### `nic-driver` confined, in QEMU (2026-12-04)

The change is one word: `hwclass::pci(0x02_00_00, BAR_AUTO, false)` to `true` in the supervisor's row. Not in
the tree: CLAUDE.md 6.4 says `nic-driver` is spawned `confine=false`, and that amendment is made with the
hardware result, not ahead of it.

**The instrument, and a finding about QEMU.** CLAUDE.md 22 (Test 12) said QEMU's `amd-iommu` does not enforce
translation faults. It does, once asked: its `dma-remap` property is OFF by default, and with it off a device's
DMA never reaches the IOMMU at all. With `-device amd-iommu,dma-remap=on` every DMA is translated, and QEMU's
trace events `amdvi_translation_result` and `amdvi_page_fault` show each one. (Test 12 now runs that way and
asserts the live fault: its amendment of the same day, `backlog/90` E8.)

**The negative control.** The kernel's `iommu-fault-test` build confines a device to an EMPTY domain. With it, the
e1000's first DMA faulted: 144 `amdvi_page_fault` events, the kernel's own fault report (`iommu faults: ...
other=128 (dev=0x10 ...)`), and ping 0 of 4. So the instrument sees a DMA outside the arena.

**The result.** On q35 with `amd-iommu,dma-remap=on` and an e1000, `nic-driver` confined to its 132-page arena:
a DHCP lease, `ping count 300` 300 of 300, `kill nic-driver` (the kernel releases the domain, the supervisor
restarts it, the kernel confines it again), and ping 4 of 4 after. 2,167 translations, every one inside the arena,
131 of its 132 pages touched (the last is slack), and 0 page faults. The confinement selftest and Test 12 pass
with it (`osdev test iommu`).

**What it does not show.** The e1000 is not the RTL8168, and that chip is the open question: confined, the
`kind-rtl` package's RTL8168 on the T630 made one read the IOMMU refused, at `0x99300`, on two cards, placed and
not explained (`osdev/fixtures/README.md`). That address is below the kernel and outside any arena, which is the
shape of `block-driver`'s stale firmware pointer. So the T630 card decides it, and it is owed after the five
cards already owed for the moves above, as its own flash. Predicted, falsifiably: the network comes up and
`ping` answers, with no `iommu faults: ... other=` count rising; a refused read at a fixed low address instead
would be the reason this note asks for, and `nic-driver` would take option 1 with it.

### `block-driver`'s USB host from the device report (2026-12-06)

The last driver to move, and the one the two notes above held back. **Decided (operator, 2026-12-06): option B** -
"its USB host should come from the device report", rather than an unused `xhci` capability on the PCs (option A)
or `block-driver` left as the one hand-written row (option C).

**How it works.** A USB host reports the disk it serves to the supervisor, as it already reported the dongle: a
second `usbdev` report, `STORAGE` (`[MARKER, 'B', present, host]`), sent by `xhci` at the end of each enumeration pass
whose disk state changed and by `dwc2` on its boot enumeration, a plug and an unplug, and by both when asked
(`usbdev::ASK`). `ehci` binds no disk and sends none. The supervisor keeps each host's last report, and grants
`block-driver` a host its contract names (`hw_usb_class = "08"`, `ipc_send`) only while that host reports a disk
bound - and none at all where the machine has the SATA controller the same contract names, asked of `hw-enumerator`
(no answer is not taken as absent). A capability is given at spawn, so a change is a restart: the supervisor kills
`block-driver` and the ordinary restart path starts it with the hosts as they are now; `fs` reacquires it and mounts
on its next request. A supervisor that adopts a running `block-driver` asks the kernel which host the driver holds
(`usb_hosts_held`) and restarts it only if that is not the one it should: its own respawn does not take the disk
away, and a driver started just before a supervisor died is not left without one (`backlog/fixed/144`).

**What the driver does with it.** It chooses at run time by what it was given (`service_main`): a register window is
the SATA controller, a USB host among its peers is the stick, neither is no disk. Its `build.rs` board table, which
chose by instruction set, is gone, and both backends are compiled everywhere.

**The other half, confinement (option 1 above).** `hw_confine = false` is a contract key now, honoured only for a
built-in the supervisor's `UNCONFINED` names with its reason, and refused for a package. `block-driver` is the one.

**Both keys are system-only.** `godspeed-pm`'s check refuses a package that asks for either, so it is refused at
`godspeed verify`, at install and at every start.

**What it costs, recorded rather than hidden (26.7).**

- On a board whose disk is a stick, every boot starts `block-driver` with no disk and restarts it a moment later, when
  the host's first report arrives: one "block-driver died, restarting - killed by supervisor" line per boot, and a
  plug or an unplug is another. `fs` mounts on its next request, so nothing waits on it.
- A supervisor that dies and is respawned while the stick is being pulled adopts a `block-driver` that still holds
  the host, and leaves it: the driver answers "no disk", and serves the stick when it is back.
- `dwc2` reports at the moment of a change, with no retry of a report the supervisor's queue refused (it says so);
  `xhci` repeats it at the next pass.

**Found on the way.** `xhci`'s idle drains dropped a block request without taking its reply capability, so a few
such requests filled the kernel's queue of unclaimed capabilities with dead callers' and later answers went to the
wrong caller (`services/xhci/src/radio.rs`, `answer_absent`). They answer `STATUS_NO_DISK` now, as `dwc2` does.

**QEMU.** x86: `osdev test identity` 24/0, `fs-restart` 11/0 (AHCI, passthrough, the 64 KiB arena), `driver-packages`
38/0, `kinds` 20/0, `iommu` (Test 12) 9/9. RISC-V `virt` with a stick behind `qemu-xhci`: no disk at boot, then given
`xhci` on its report; format, write, read; the stick removed through the monitor, `block-driver` relieved of `xhci`,
storage unavailable; put back, given `xhci` again, the file reads back. Pi 2 (`raspi2b`) with a stick: core 2, given
`dwc2`, format, write, read. Pi 4: no USB controller in QEMU, no disk, boots. VisionFive: builds. **Cards: owed on all
five boards** - storage on every one, since the disk path changed everywhere, and a plug and an unplug on the boards
whose disk is a stick.

### The audio test's silence, measured (2026-12-04)

`osdev test audio` judged the muted tone by counting whole 100 ms blocks of silence in QEMU's recording, at
least 9. Moving `audio-driver` showed it failing one run in two, and the commit before the move failed the same
check one run in six. Measured to the sample, the mute was identical every time - 956 to 997 ms of exact zeros -
and what varied was where that silence started against the fixed 100 ms grid: starting 92 to 96 ms into a block
it covered 9 whole blocks, starting 1.5 or 5.6 ms in it covered 8. The tones before it drift by a few
milliseconds from run to run, so the check passed or failed by alignment. It now measures the longest run of
exact digital zero and asks for 900 ms (`wav_longest_silence_ms` in `osdev/src/shell_test.rs`), which the mute
meets on every recording kept and a mute that let sound through would not.
