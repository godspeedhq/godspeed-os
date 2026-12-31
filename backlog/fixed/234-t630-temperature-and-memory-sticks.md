# 234. T630: how hot it is, and what its memory sticks are

**Status: CLOSED 2026-12-31 - on the T630: `carrizo-thermal` says how hot the processor is, `carrizo-sticks` which memory is in the slots.** On the X201 both are packages. On the T630 neither can be, because neither part has registers in memory that a
driver could be given.

| Part | Where it answers | What a driver needs |
|---|---|---|
| the processor's temperature | an indirect register, 0xD8200CA4, reached by writing its number to 0xB8 of the host bridge 00:00.0 and reading 0xBC (`k10temp.c` in Linux) | one read of one register |
| the memory sticks' description | the SMBus controller 00:14.0, at I/O ports whose base is in a register of the chipset at 0xFED80300 (`i2c-piix4.c`) | reads from the sticks, at 0x50 to 0x53 |

**What stands behind each door is larger than the part.** The same pair of registers in the host bridge reaches the processor's own management controller, and the
same SMBus writes the sticks' description, which a wrong byte ruins for good. So the whole door cannot be given to a driver, and this is the shape
`DevicePort` (59) already has: the kernel makes the access, and holds a list of what stays within the device.

**The design, with no new system call:**

1. **Temperature.** A device kind whose status read is that one register. There is nothing to write and no list to keep.
2. **Memory sticks.** A device kind whose registers are the SMBus controller's, where the only address taken is 0x50 to 0x53 with the read bit, and the only
   operation started is the read of a byte. The driver does the waiting.

Each adds facts to `arch/x86_64/device_port.rs` and a kind to the contract schema. No wait, no retry and no choice goes into the kernel (CLAUDE.md 4.4).

**Decided 2026-12-31: the temperature is read whole.** The system call already returned 64 bits, and only a type inside the kernel cut its answer to a byte. That type is wider now. Four reads of
a byte could each be of a different moment.

The security processor 00:08.0 is `backlog/not_required/237`.

## The temperature, on the T630, 2026-12-31

`carrizo-thermal` 0.1.0, a driver package. `hardware status` shows it as `processor`.

| When | It said |
|---|---|
| Just started | 64.6 C |
| Idle, six times in a minute and a half | 64.3, then 64.2 C |
| After 1.4 GiB of random numbers were made, written and checked | 65.7 C |
| 70 seconds later | 64.8 C |

The driver was killed and came back with 64.2 C. On the X201, whose processor has no such register, it is not started. No thermometer was held against it.

## The memory sticks: what was found first

The bus controller is `1022:790b` revision `0x4a` (`hardware 00:14.0`, which shows a chip's revision since then). Linux's `i2c-piix4` reaches that make through the two ports 0xCD6 and 0xCD7,
which say where the controller's own ports are.

## The memory sticks, on the T630, 2026-12-31

`carrizo-sticks` 0.1.1, a driver package, through the device kind `memory_sticks` (`docs/memory-sticks.md`):

```
carrizo-sticks: slot 1: 4096 MiB, DDR4 SO-DIMM, 2400 million transfers a second, 1.2 V
carrizo-sticks: slot 2: 4096 MiB, DDR4 SO-DIMM, 2400 million transfers a second, 1.2 V
carrizo-sticks: ready, 2 memory stick(s), 8192 MiB
```

The checksum in each stick's description is right. The speed is what the stick can do, not what the machine runs it at. Killed, the driver came back and read both again. It was killed after it had
given the bus back, so the kernel giving it back in the middle of a read was not seen then (`backlog/fixed/263` has it).

QEMU: `adv` 20/0, `kinds` 38/0. No machine in QEMU has this bus.

**Left out:** who made a stick and its part number, which take a write on the bus (`docs/memory-sticks.md` 4). `ram` cannot ask this driver yet (`backlog/262`).
