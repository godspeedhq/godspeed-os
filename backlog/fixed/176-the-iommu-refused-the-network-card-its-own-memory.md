# 176. The IOMMU refused the network card its own memory

**Status: FIXED (2026-12-29).** In the kernel (`kernel/src/arch/x86_64/iommu.rs`), proven on the T630.

## Seen

T630, 2026-12-29. After `chaos kill-storm nic-driver 10`, run just after a speed test and as a background job started, the last
`nic-driver` received nothing for 15 s, until it was killed again. The kernel said why:

```
iommu faults: xhci=0 (last 0x0) ehci=0 (last 0x0) other=43 (dev=0x100 0x5b4c030) overflow=0 code=0x2 ... rw=0 pr=0
```

- The addresses, 0x5acb000 and 0x5b4c030, are INSIDE the arena the driver was given (0x5ac9000 to 0x5b4d000): its receive ring and
  its counters. The kernel had just walked the new table and found the arena mapped.
- `pr=0`: the IOMMU read an entry as not present. So it was not seeing the table the kernel had built.
- The driver restarted its receiver 28 times, which could not help. `net` went on saying `ping ok` and `lease ok`.

## Cause

**The kernel switched the IOMMU's coherent bit off.** The T630's firmware hands the IOMMU over with it set
(`control=0x20000000c00`, bit 10). Turning translation on wrote the whole register with three bits of our own, and so cleared it.
Reads the IOMMU makes of its tables then need not see what the processor's cache still holds: a table just written could be read
as it was before, with nothing present. Linux sets the bit always, and adds to the register instead of replacing it.

## Fix

What the firmware set is kept, and the coherent bit is set whatever it left.

## Proof, on the T630

The recipe: a fresh network boot, `net speed`, a background job, `chaos kill-storm nic-driver 10`. Afterwards, were there refusals,
and did frames arrive?

| kernel | fresh boots | refused its own memory, and deaf |
|---|---|---|
| without the fix | 10 | 6 |
| with it | 11 | 0 |

The run that found it is not counted. On a machine that had already been through a storm the fault did not show in 22 tries, so only
fresh boots count here.

## Also corrected, and not the cause

The command that makes the IOMMU forget everything it kept for a device gives the size by the first zero bit of an address, and ours
was all ones, with no zero bit in it. It is now what Linux and Xen send. The fault came back with this corrected and the coherent bit
still off: that is the kernel in the table's first row.

## Left

- `net` says `ping ok` from an earlier answer while nothing is arriving.
- One refusal at every network boot is right and stays: the card still points at memory the firmware's network boot used (0x9c000), and
  the IOMMU stops it.
