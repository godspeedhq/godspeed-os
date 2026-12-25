# 129. The kernel still chose devices, and confinement, for drivers

**Status: CLOSED (2026-12-14), T630 carded 2026-12-16 (see `backlog/fixed/130`, Evidence).** Found by the inventory the operator asked for after `backlog/fixed/127` step 3 ("would
the kernel have any policy left?"), and taken up on the operator's word: "Start fixing them".

## What is wrong

CLAUDE.md 26.10: the kernel is mechanism, not policy. Step 3 of `backlog/fixed/127` stopped the kernel choosing a PCI
device when a spawn named only a class. Three choices of the same kind remained, each reached by another path:

1. **Which EHCI `ehci` drives (x86).** Its contract names the device KIND `ehci`, not a PCI class, and the kernel
   resolved the kind to the first EHCI on the bus (`pci::ehci()`, first of class 0x0C0320). The boot path set up
   that same first controller's interrupt (MSI, or legacy INTx through the IOAPIC), its firmware handoff and its
   FLR report. On a machine with two EHCIs the second was never set up and could never be driven.
2. **Whether a device kind is confined by the IOMMU.** For a PCI class the spawner says (`HW_PCI_CONFINE`); for a
   kind the kernel decided (an xHCI by kind was confined, anything else not). `ehci`'s contract
   could not say what it needed, and its passthrough was a kernel rule nobody could read in its contract.
3. **InspectKernel 14 and 15 answered for the first NIC on the bus.** `nic-driver` reads query 14 to learn which
   chip it drives. Granted the second card on a two-NIC machine, it was told the first card's identity.

## The fix

1. The EHCI kind carries the BDF the supervisor names, from `hw-enumerator`'s answer for class 0x0C0320, exactly as
   a PCI class does (`HwClass::Ehci { bdf }`); a spawn with none named, or naming a device that is not an EHCI, is
   refused and said. The boot path sets up EVERY EHCI alike (interrupt, FLR report), and the spawn re-aims and
   hands off the named one. The kind stays a kind because its interrupt is the kernel's fixed EHCI vector on MSI
   or legacy INTx, which the generic PCI path does not route; moving it to a class is that work, and not needed
   to remove the choice.
2. A device kind carries the confinement bit as a class does, and the kernel reads it. `ehci`'s contract says
   `hw_confine = false`, and the supervisor's `UNCONFINED` records why, beside `block-driver`.
3. Queries 14 and 15 answer for the device THE CALLER was granted (`scheduler::task_device`), 0 when it holds none. The
   supervisor's "is a NIC on the bus" comes from `hw-enumerator`, and the shell's `net` no longer prints a line
   the kernel can no longer give it (`hardware pci` lists the bus).

## Left, recorded (26.7)

- **A kind on riscv64 still prefers a card on the bus.** A NIC or xHCI by kind resolves to the bus's controller
  when the scan finds one, and to the SoC's otherwise. On the boards this runs on there is one of each, so nothing
  is chosen between two; on a board with two it would be.
- **Small values the kernel supplies:** a 64 MiB memory limit for a spawn that asks for 0 (the supervisor always
  asks), and the Pis' audio PWM clock divider (a rate chosen for `pwm-audio`).
- **The EHCI changes need an x86 card.** QEMU has no EHCI keyboard test; the T630's EHCI is on legacy INTx, and the
  boot route and the spawn re-aim are what this changed.

## Closed 2026-12-14

Built as above, in QEMU on one tree: `osdev test identity` 25 passed; `driver-packages` 38 passed (its e1000
package reads its own card through query 14, and its USB stick runs on the named EHCI); `kinds` 20 passed;
`audio` 69 passed; `cores` passed. The first `driver-packages` run found that query 14 read the DMA-only device
record, so a registers-only package was told 0; queries 14 and 15 read a record of every granted device now
(`scheduler::task_device`). CLAUDE.md 6.4 and 12.3 amended.

**Owed:** a T630 card for the EHCI keyboard, whose controller is on legacy INTx: boot now routes every EHCI, and
the spawn re-aims the named one.
