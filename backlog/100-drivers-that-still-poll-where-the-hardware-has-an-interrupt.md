# 100. Drivers that still poll where the hardware has an interrupt

**Status: OPEN, 2026-12-11.** Recorded at the operator's request after a survey of what still polls. The
scheduler tick is not on this list: it is the 10 ms preemption quantum (CLAUDE.md 9.1) and polls by
design. Neither are the slow watchdog wakes inside interrupt-driven drivers (`docs/power.md` 6) nor the
bounded waits that keep every wait from hanging (CLAUDE.md 26.6). Everything below is a device whose
hardware can interrupt and whose driver does not use it.

What already waits on an interrupt: `dwc2` (Pi 2, over 50,000 interrupts counted on a card), `xhci` on the
Pi 4 and x86 (MSI, 4,530 in 121 s on the Pi 4), `ehci`, all through `gs::driver::irq`
(`docs/driver-library.md` step 4).

## The candidates, largest idle cost first

1. **`xhci` on the VisionFive (keyboard, stick).** Wakes about 96 times a second for ever; its heartbeat
   says `0 MSI ... 96 passes/s` (VisionFive card, 2026-12-11). The contract says why
   (`services/xhci/contracts/xhci.toml`): the kind's interrupt is "none on the VisionFive, where this driver
   polls". The board HAS the controller to deliver it: `kernel/src/arch/riscv64/plic.rs` (since
   2026-10-26) prints `plic 0xc000000, 136 sources, a supervisor context for 4 hart(s)` on that card. But
   it routes only PCI INTx through the host bridge's `interrupt-map`, and says it does not route the SoC's
   own peripherals, "none of their drivers asks". The step: give the `xhci` kind on that board its PLIC
   source, read from the device tree as the rest of `plic.rs` is, and let `xhci` take the `Irq` wait it
   already runs on the Pi 4. A kernel change, so QEMU first; QEMU's `virt` has no such controller, so the
   card is the proof. Open question first: whether the Cadence controller's interrupt reaches the PLIC
   directly or through the PCIe bridge's own interrupt block.
2. **Wired Ethernet receive** (`dwmac` on the VisionFive, GENET on the Pi 4, e1000 and RTL8168 on x86).
   Already its own item: `backlog/15`, the receive ring drained only when `net-stack` asks. That item says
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

## Next step

Item 1. It is the largest standing cost on any board, needs no design decision, and reuses the wait code
`xhci` already runs elsewhere.
