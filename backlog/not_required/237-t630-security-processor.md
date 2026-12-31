# 237. T630: the security processor

**Status: CLOSED 2026-12-31 - not required.** `hardware` lists 00:08.0, `1022:1578`, as `encryption`, with no driver. It is the processor inside AMD's processor that
checks the firmware.

Linux's driver for these (`drivers/crypto/ccp/sp-pci.c`, 6.12) lists ten of AMD's and not this one, and AMD has published nothing for it that was found. GodspeedOS does its
encryption on the main processor and asks nothing of this part. It is left alone.
