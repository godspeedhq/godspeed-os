# Example: driver-skeleton

An annotated TEMPLATE for a userspace device driver; read `src/main.rs` top to bottom. The register map
is illustrative and drives no real device. For real registers see `examples/e1000`; for production
drivers `services/block-driver`, `services/xhci` and `services/ehci`.

A driver is a service with three more grants, made by the kernel at spawn for the device the spawn
request names: a register window, a DMA arena and an interrupt. A request never supplies an address or
a vector (CLAUDE.md 12.3, 14.1). Every access goes through `gs::driver`, so the crate has no `unsafe`
(CLAUDE.md 18.1, 18.2).

| Phase | `gs` |
|-------|------|
| Acquire | `gs::driver::registers`, `gs::driver::arena`, `Arena::layout`, `Layout::take` |
| Bring up | `Registers::read32`/`write32`, `Part::zero`/`phys`, `gs::driver::irq::Irq::granted(ctx).rearm(ctx)` |
| Serve | `gs::ipc::recv`, then handle and re-arm |
| Degrade | `gs::ipc::try_recv` + `gs::task::yield_now`: log, idle, keep draining the endpoint |

`is_interrupt` and `handle_request` are placeholders: a real driver tells an interrupt from a request
by a kernel-set badge or the endpoint it arrived on.

## Testing

`cargo build -p driver-skeleton` checks an adaptation compiles. `osdev test examples` runs it with no
device granted, so it logs `no device mapped - idling (degraded)`; that degrade path is what is tested.

## When changing it

- To adapt: copy the folder, add it to the root `Cargo.toml` workspace members, replace the
  register map, and fill in `bring_up` and `handle_request`.
- `bring_up` runs on every spawn, restarts included, and assumes nothing survived.
- Poll for a bit or an event with a bound, never a guessed sleep, so a dead device fails loudly.
- The arena is the driver's own; results leave over IPC. Without an IOMMU a DMA driver is in the TCB
  (CLAUDE.md 6.4; `milestones/hardware/iommu-and-dma.md`).
- The contract's `hw_mmio` and `hw_interrupt` are read by nothing at spawn. A driver that runs names its
  device with the keys `services/godspeed-pm/src/check.rs` acts on: `hw_pci_class` (+ `hw_pci_irq`,
  `hw_dma`), `hw_device`, `hw_usb` or `hw_usb_class`. That contract is then the grant, for an installed package or a
  `BUILTIN` row alike (`docs/driver-library.md`, "The contributor's door"). No kernel change.

See also: `examples/e1000`, `docs/iommu.md`, CLAUDE.md 12.
