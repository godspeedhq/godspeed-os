# 207. X201: which memory is in the slots

**Status: FIXED 2026-12-30, on the X201.** Part of `backlog/178`.

Two packages in the X201 repository: `ibex-smbus`, the driver of the chipset's bus to small chips (`8086:3b30`), and `ram`, the command.

```
SLOT    MIB  KIND           MT/S  VOLTS  PART
1      4096  DDR3 SO-DIMM   1600  1.35   CT51264BF160B.C16F
2      4096  DDR3 SO-DIMM   1600  1.35   CT51264BF160B.C16F
```

The kernel counts 7955 MiB, which is these 8192 less what the hardware keeps for itself. `MT/S` is what the stick can do, not what the machine runs it at.

It found `backlog/fixed/206`: the driver was first given another device's registers.

## The other chip on that bus

A ThinkPad keeps its serial number in a chip on the same bus (an AT24RF08, at 0x54 to 0x5f), which careless traffic corrupts for good. The driver makes
one kind of transfer, the read of a byte, to the two addresses of the memory slots. It searches for nothing, and is off the bus once it has started.
