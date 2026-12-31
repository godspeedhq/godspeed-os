<!-- SPDX-License-Identifier: Apache-2.0 -->
# How hot the processor is

A laptop's embedded controller or a chipset's sensor usually says it, and a driver package reads it there (`docs/embedded-controller.md`). A small desktop such as
the HP T630 has neither. Its processor says it itself, in one register, and this is how a driver is given that register and nothing beside it.

## 1. Where it is

On AMD's processors of family 15h, models 60h to 6fh (2015 to 2017), the register is `0xD8200CA4`. It is in no memory and at no I/O port of its own. The root complex, the PCI
device at 00:00.0, answers for it: its number is written to configuration register 0xB8, and its value read from 0xBC. Linux's `k10temp` driver reads the same one.

| Bits | What they say |
|---|---|
| 21 to 31 | the temperature, in eighths of a degree Celsius |
| 16 and 17, both set | the count starts 49 degrees below zero |

## 2. Why the kernel reads it

The same pair of registers reaches the processor's management controller. A driver given the pair would be given that too, and it cannot be given a part of it. So the kernel makes
the read, through `DevicePort` (CLAUDE.md 12.3), which exists for this: the device kind is `processor_temperature`, the register's number is fixed in the kernel, and there is no write and
no command. The kernel does not know what the value means, and does not wait, repeat or choose.

It is read whole, as 32 bits (`Ports::read32` in `gs::driver`). Four reads of a byte could each be of a different moment.

## 3. Where it exists

Only where 00:00.0 is `1022:1576`, the root complex it was seen on. On another machine 0xB8 belongs to something else, so there a driver that asks for the kind is not started,
and the kernel says that the machine has none.

## 4. What a driver must expect

The machine's firmware may use the same pair while the processor is stopped in its management mode, between two of the kernel's accesses. The answer is then another register's. A driver takes
an impossible temperature as possible, and asks again.

The driver for the T630 is a package, `carrizo-thermal`. It answers `hardware status`.
