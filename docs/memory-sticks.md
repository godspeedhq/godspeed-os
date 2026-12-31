<!-- SPDX-License-Identifier: Apache-2.0 -->
# What the memory sticks say they are

Each memory stick carries a small chip that describes it: its size, its speed, its voltage. The chips are on a slow bus of two wires, and the chipset has a controller for it. On an Intel laptop
such as the ThinkPad X201 that controller has registers in memory, and a driver package is given them. On an AMD chipset it answers at I/O ports only, and this is how a driver is given it there.

## 1. Why the kernel makes the access

A port cannot be handed to a program, so `DevicePort` (CLAUDE.md 12.3) makes each access. What stands behind these ports is larger than the part: the same controller can write to a stick, and a wrong byte
ruins one for good. So the kernel holds what may be started, and it is one thing: **the read of one byte of one of four sticks**. The kernel sets the read bit itself.

## 2. What a driver can do

The device kind is `memory_sticks`, and `gs::driver::ports` gives it.

| Call | What it does |
|---|---|
| `command(1)` | asks for the bus. False while the machine's own small controller has it |
| `write(n)` | says which byte is wanted. Only while the bus is ours: without it, `gs` ends the driver |
| `command(0x50)` to `command(0x53)` | starts the read of that byte from the stick in that place. False while one is under way |
| `status()` | bit 0: under way. Bit 1: done. Bits 2 to 4: nobody answered, two spoke at once, or it failed |
| `read()` | the byte that came |
| `command(2)` | gives the bus back |

Any other command is refused and said in the log. The driver does the waiting, and the kernel none.

The turn matters: the chipset has a small controller of its own that may use the same bus. A driver that dies while it has the turn does not keep it, because the kernel gives the bus back. The kernel holds one lock for each access and for that, and an access looks whether its driver is dead first,
so an access that was under way on another core cannot take the bus again after.

A restart of the machine in the middle of a read does leave the bus taken, because the mark is the chipset's and outlives it (seen on the T630). The next start of a driver takes it, reads, and gives it back.

## 3. Where it exists

On AMD's `1022:790b`, revisions 0x49 to 0x50, whose set-up is read through the ports 0xCD6 and 0xCD7. Those are Linux's facts (`i2c-piix4`). The HP T630 has revision 0x4a, and its two sticks were read there on 2026-12-31. Newer makes answer
elsewhere and are not covered. The bus must be switched on and set to the first of its four, and the kernel changes neither: a machine whose firmware left it otherwise has no such device.

## 4. What cannot be read

A DDR4 stick has 512 bytes and shows 256 at a time. The size, the speed and the voltage are in the first half. **Who made it, and its part number, are in the second**, and turning to that half is a write on
the bus, to an address all the sticks listen to. It changes nothing that lasts, but it is a write, so it is not in the list. Until that is decided otherwise a driver leaves those two out.
