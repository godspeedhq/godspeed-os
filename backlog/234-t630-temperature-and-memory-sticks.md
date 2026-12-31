# 234. T630: how hot it is, and what its memory sticks are

**Status: OPEN - the temperature is built, and not yet seen on the T630 (`docs/processor-temperature.md`). The memory sticks come after it.** On the X201 both are packages. On the T630 neither can be, because neither part has registers in memory that a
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
