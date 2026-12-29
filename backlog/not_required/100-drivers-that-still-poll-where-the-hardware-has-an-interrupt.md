# 100. Drivers that still poll where the hardware has an interrupt

**Status: CLOSED - NO LONGER REQUIRED, 2026-12-29.** Item 1, the one with a cost, is done and on the board. Item 2 is `backlog/not_required/15`. Items 3 and 4 were waiting for a measurement that asks for them, and none has. Reopen for a machine that runs on a battery.

**Status before 2026-12-29: OPEN, 2026-12-11; item 1, the VisionFive's USB, is done (2026-12-27).** Recorded at the operator's request after a survey of what still polls. The
scheduler tick is not on this list: it is the 10 ms preemption quantum (CLAUDE.md 9.1) and polls by
design. Neither are the slow watchdog wakes inside interrupt-driven drivers (`docs/power.md` 6) nor the
bounded waits that keep every wait from hanging (CLAUDE.md 26.6). Everything below is a device whose
hardware can interrupt and whose driver does not use it.

What already waits on an interrupt: `dwc2` (Pi 2, over 50,000 interrupts counted on a card), `xhci` on the
Pi 4 and x86 (MSI, 4,530 in 121 s on the Pi 4), `ehci`, all through `gs::driver::irq`
(`docs/driver-library.md` step 4).

## The candidates, largest idle cost first

1. **`xhci` on the VisionFive (keyboard, stick, WiFi dongle). DONE 2026-12-27**, below.
2. **Wired Ethernet receive** (`dwmac` on the VisionFive, GENET on the Pi 4, e1000 and RTL8168 on x86).
   Already its own item: `backlog/not_required/15`, the receive ring drained only when `net-stack` asks. That item says
   what the fix needs (a bounded software queue in `nic-driver`, filled from a timed receive or the device
   interrupt) and that the Pi 2 took 85% loss to 4% with interrupt-driven receive. Counted here so the list
   is whole; the work is tracked there.
3. **Onboard WiFi** (`wifi-driver`: CYW43455 on the Pi 4, AIC8800 on the VisionFive). Pulls every 250 ms
   when joined and idle (`IDLE_PULL_MS`, `lib/wifi/src/serve.rs`). Its contract declines `hw_interrupt` on
   purpose and names the SDIO card interrupt as "the first thing to add if that wait ever shows in a
   measurement". Not pulled yet: no measurement has asked for it.
4. **AHCI in `block-driver`** (x86). Not yet confirmed how it waits for a command to complete; to be read
   before anything is decided. Commands finish in microseconds to milliseconds, so the value is low either
   way.

## Ruled out

- **The scheduler tick.** Tickless idle is a separate lever (`docs/power.md` 7), not a driver interrupt.
- **Making the watchdog wakes interrupt-driven.** They exist to catch a lost interrupt; removing them
  removes the self-heal.

## Item 1, on the board (2026-12-27)

The Cadence controller has its own wire to the PLIC, source 100, named `host` in the device tree. `plic.rs` reads it there
and routes it to the vector an `xhci` grant already carries. Counted in the first minute after a start, with the keyboard,
a stick and the WiFi dongle in:

| | Interrupts | Passes that polled |
|---|---|---|
| before | 0 | all, 144 a second |
| routed | 1 | all |
| completed after the enable | 933 | 11,835 |
| the driver's rule corrected | 934 | 0 |

**One interrupt and no more was the kernel's fault, and older than this item.** The port masked a delivered line and then
completed it. The PLIC silently ignores a completion for a source that is not enabled, and never forwards that source
again. QEMU takes the completion, so the PCI interrupts of 2026-10-26 passed there; no board had used one. The line is now
completed when its driver opens it, after the enable.

**The driver then still polled.** It took one keyboard report found on a pass no interrupt had begun as proof that
interrupts do not reach it. A pass begun by a message from the dongle's driver can find a report whose interrupt is a
moment behind. The proof is now two reports in a row, each found after sleeping the whole slow deadline. This is shared
code: x86 and the Pi 4 are to be seen with it.

**Typed on by hand for a minute (2026-12-27):** the USB keyboard on the VisionFive, with nothing wrong seen.

## What is left

Item 2 is `backlog/not_required/15`. Items 3 and 4 wait for a measurement that asks for them.
