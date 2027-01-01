# 278. RISC-V: a PCI driver's registers began four bytes in

**Status: FIXED - 2027-01-01, in QEMU, the only machine it touched.** Found by `osdev test fs-all`, suite `cross-isa`. Kernel, `kernel/src/arch/riscv64/mod.rs`.

The low four bits of a PCI register window's address say what kind of window it is. x86 and the Pi 4 take them off before they record the address; RISC-V
recorded them with it. A spawn ignored them, because it mapped the page the address is in and told the driver that its window began where the page does.

`backlog/fixed/206` made the place inside the page count, for the X201's small windows, and from 2026-12-30 a RISC-V driver was given a window that began at
`0x40000004` in place of `0x40000000`. `xhci` read a controller with no sockets, and the machine had no disk:

```
spawn[mmio]: 'xhci' BAR 0x40000004 -> VA 0x100000004, 16384 bytes, the BAR's own size
xhci: v0x0800 slots=15 ports=0 ctx_size=32 dboff=0x1000 rtsoff=0x0 max_scratch=0
```

**Who was hit.** QEMU's RISC-V machine, whose USB controller is on PCI. Not the VisionFive, whose `xhci` and network card are parts of its chip and have their
addresses from the device tree. No release has it.

**Three things are mended:**

1. RISC-V records the address alone.
2. `cross-isa` said "riscv64 MOUNTED a volume" and "wrote and read back its own file" with no disk there: it looked for words that were in the command it had typed.
   It looks for the answer now.
3. `fs-unplug` refused to run after a build for the VisionFive, which leaves its kernel at the same path. It builds its own, as `cross-isa` does.

With the fix the controller answers as it should and the disk is there:

```
spawn[mmio]: 'xhci' BAR 0x40000000 -> VA 0x100000000, 16384 bytes, the BAR's own size
xhci: v0x0100 slots=64 ports=8 ctx_size=32 dboff=0x2000 rtsoff=0x1000 max_scratch=0
```

`fs-unplug` passes 8 of 8 and `cross-isa` 12 of 12. Run `cross-isa` as `osdev test cross-isa`: the script alone boots the x86 image the last suite left, and after
`fs-lyingflush` that is one which loses writes on purpose.
