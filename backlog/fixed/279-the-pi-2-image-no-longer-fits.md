# 279. The Pi 2's image no longer fits below the services

**Status: CLOSED - 2027-01-01.** Seen in QEMU (14 services, the supervisor killed and back 3 of 3) and on the Pi 2, started from the network: 15 services, the card mounted and listed, `net` with a lease and
`ping ok`, and the supervisor killed and back 3 of 3. Each return loads it from its new place.

`board.py pi2` stopped at the link: `arm32: kernel text+rodata+data reach the service context page at 0x3ff000`. Found by building all the small boards' images after two
weeks' work on the PCs; the image of 2026-12-31 11:08 was the last that fitted, with about 78 KB to spare.

**Why there is a limit.** On this port the kernel is at its physical address, and every service is linked at 0x400000 with its context page just below. Kernel memory there would be covered by
the service's own pages while it runs. So the kernel's text, constants and data must end before it, and the supervisor's image, with every other service inside, was one of the constants.

**What was done.** The supervisor's image is placed at 0x800000, where the kernel's other memory already was. The file still has it straight behind the kernel's data, and the first code to run
copies it up. Its megabytes are read-only and never executed, as they were. The kernel alone now has to end below 0x3ff000, and the supervisor's image has about 7.5 MB in the file; the link fails if it
reaches the place it is copied to.

**Not done:** nothing warns before the limit is near. The link is refused when it is passed, and only when that board's image is built.
