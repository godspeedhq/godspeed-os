# Example: e1000

A minimal, read-only driver for the Intel 82540EM ("e1000") network card: it reads the link state and
the EEPROM-loaded MAC address, logs them, and idles. The concrete counterpart to
`examples/driver-skeleton`; `services/nic-driver` is the full driver.

| Step | Code |
|------|------|
| Take the window | `gs::driver::registers(&ctx)`; `None` means no device was granted: log and idle |
| Read | `STATUS 0x0008` (bit 1 = link up), `RAL0 0x5400` + `RAH0 0x5404` (MAC), offsets into BAR0 |
| Report | `ctx.log_fmt(format_args!(..))`, bounded and heap-free (CLAUDE.md 26.6.1) |
| Idle | drain with `gs::ipc::try_recv`, then `gs::task::yield_now` |

## Testing

Its only spawn row, in `osdev test examples`, grants no device (`nic-driver` already drives the card,
and two drivers on one controller is a fault), so the test proves the degrade path:
`e1000: no Intel e1000 mapped (absent, or a different NIC) - idling`. Granted QEMU's `-device e1000`
by a row naming its class, it would log `e1000: link UP  MAC 52:54:00:12:34:56`. The MMIO path is untested here
(`examples/README.md`); `nic-driver` exercises the same `Registers::read32` every boot.

## When changing it

- The kernel grants by class, not vendor: a real driver checks the device before trusting what it reads.
- No device, a down link or a zero MAC is a result to report, never a panic.
- `contracts/e1000.toml` declares only `log_write`. To run on the card, name it with `hw_pci_class`,
  plus `hw_pci_irq` and `hw_dma` once it needs an interrupt and rings
  (`services/godspeed-pm/src/check.rs`; `docs/driver-library.md`, "The contributor's door").
- Growing it: an arena and interrupt in the contract, TX and RX rings in the arena, enable and
  `gs::driver::irq::Irq::granted(ctx).rearm(ctx)`, hand packets to the stack over IPC, and redo it all
  on every restart. `docs/networking.md` describes what `nic-driver` feeds; CLAUDE.md 6.4 the IOMMU.

See also: `examples/driver-skeleton`, CLAUDE.md 12.
