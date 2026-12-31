# A laptop's embedded controller

**Status: BUILT 2026-12-29, and working on a ThinkPad X201.** Part of `backlog/178`. The driver is a package, kept in the laptop's own repository,
and `hardware status` shows what it knows (`utilities/58_hardware.md`).
Not seen yet: a battery in use or charging, and a closed lid.

## 1. What it is

A laptop has a small second processor, the **embedded controller**, that works while the main one is off. It knows whether the lid is open, whether the
charger is in, how full the battery is, some temperatures and the fan's speed. It also runs the fan and the charging.

It is on no bus. The processor reaches it through two I/O ports: data at 0x62, and status and commands at 0x66. Its registers are read one byte at a
time: the command 0x80, the register's number, then the value, each when the status says that the chip is ready.

## 2. The kernel's part

The device kind `embedded_controller`, and no new syscall: `DevicePort` (59) serves it as it serves the keyboard controller (CLAUDE.md 12.3). What the kernel
holds is facts, in `kernel/src/arch/x86_64/device_port.rs`: the two ports, and the one command allowed.

| Command | What it does | |
|---|---|---|
| 0x80 | read a register | allowed |
| 0x81 | write a register | refused: a register can stop the fan |
| 0x82, 0x83 | make the chip wait for its caller, and stop | refused: not needed |
| 0x84 | take the next event | refused: the firmware may want it |
| any other | | refused |

The order of the bytes, the waiting and the meaning of a register are the driver's. A command that is refused is logged.

**There is an embedded controller where port 0x66 does not read as all ones.** The firmware describes the chip in bytecode, which this kernel does not
interpret, so there is no second word on it. On a machine without one a driver's start is refused.

## 3. What reading alone costs

- **A second battery, and the battery's history.** On a ThinkPad sixteen registers show one page of facts at a time, and choosing the page is a write. The page the
  firmware leaves chosen is the first battery's charge and voltage, so those can be read.
- **The keyboard's light**, which is a write.
- **Events.** The driver has to ask whether the lid has closed. It is not told.

Allowing 0x81 for some registers would mean that the kernel follows which register a byte is for. That was built and tried for the light on 2026-12-31, with
0x84 for the Fn keys, and not kept: on the X201 the firmware does the light by its key, and no event ever came (`backlog/230`).

## 4. The firmware uses the chip too

The machine's firmware may talk to the chip while the main processor is stopped in its management mode, between two bytes of a driver's. A driver must take a
nonsense answer as possible, and ask again.

## 5. What the X201 answered

| | |
|---|---|
| The commands 0x81, 0x82, 0x84 and 0xFF, tried by the driver | each refused by the kernel |
| 255 registers, twice, three seconds apart | the same but for three, none of them used |
| Lid, charger, battery, fan, processor | open, connected, 100% at 12.49 V, 3568 rpm, 50 C |
| The driver on each of the four cores | the same answers. The keyboard's chip answers on the first core alone |
| The driver killed | back, with the same answers |

## 6. Beside it: the keys the firmware marks in the clock's memory

A ThinkPad's firmware flips a bit in the clock's battery-backed memory for some of its own keys. The embedded controller tells nobody of them on this laptop
(`backlog/230`). They are a device kind of their own, `key_memory`, so that a driver of one is not given the other.

| | |
|---|---|
| The five bytes | 0x65, 0x66, 0x67, 0x6C and 0x6E |
| Choosing one | `Ports::command` with its address. Any other is refused: the same memory holds the time and the firmware's settings |
| Reading it | `Ports::read` |
| Writing | refused |
| Where it exists | where the firmware's tables name the maker `LENOVO` and the model `TP-6Q`, which is an X201. Another machine may keep anything there |

No interrupt says that a key was pressed, so a driver looks a few times a second.

## 7. What is not covered

- A machine with the chip at other ports, which the ACPI tables may say.
- Any port of GodspeedOS but x86-64.
- A test in QEMU, which has no such chip. Build-time assertions hold the list of commands.
