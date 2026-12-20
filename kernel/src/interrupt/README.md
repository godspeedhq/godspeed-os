# kernel/src/interrupt/

Routes a hardware interrupt to the userspace driver that owns it (CLAUDE.md 12.2). `route.rs` holds
`IRQ_TABLE` (vector -> `EndpointId`): `deliver` masks a level-triggered line, queues a notification on the driver's
endpoint and sends the EOI; the driver re-opens a level line with `IrqUnmask`. Everything after the
notification (MMIO, DMA, protocol) is the driver's.

When the driver's queue is half full, `deliver` records the notification as owed instead, and
`retry_missed` (core 0's tick) sends it once there is room: a masked level line stays shut until its
driver hears of it.

## Before changing it

- **Every hold of `IRQ_TABLE` uses `lock_irq`**: `deliver` takes it in an ISR. Touch the interrupt
  controller and log outside the lock.
- **The EOI fires on every path**, discard and full queue included, or the line stays shut.
- **Routes come only from the spawn path**, for vectors the kernel derived from the device class; nothing
  a spawner sends names a vector (12.3, 14.1). A driver's death unregisters and masks its lines;
  its respawn's `register` unmasks them again.
- **`IrqUnmask` is gated by the route**: `registered_endpoint(irq)` must be the caller's endpoint.

An interrupt that arrives before its driver registers is discarded (a recorded limitation). The
`irq-miss-test` kernel feature skips each vector's first notification, so every boot of a test build
exercises the retry.
