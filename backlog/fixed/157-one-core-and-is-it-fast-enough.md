# 157. One core: it boots, and nobody has measured how well it runs

**Status: FIXED (2026-12-27).** It is quick to use on one core, and nothing in the system needed changing: the numbers are at
the end.

## What is known

- **It worked on hardware in September.** T630, Wyse, Pi 4 and Pi 2, each with `selfcheck`, a hundred rounds of `chaos`
  and hot-plug, on one core (`backlog/fixed/02`). It has not been run on a board since.
- **The same services start on 1, 4 and 16 cores** in QEMU (`osdev test cores`, `backlog/fixed/128`). That test asks
  what runs, not how fast.
- **Much has been added since:** WiFi, sound, TCP, installed packages, `console` as a service. Several drivers wait by
  asking again and again. On four cores that costs one core's time; on one core it costs everybody's.
- **No build flag is needed in QEMU or on x86** (`-smp 1`, or the firmware's own setting). The VisionFive's firmware
  always reports four, so the kernel has `riscv-single-hart`, which starts one.

## What would be good enough

A command answers as it does on four cores when nothing else runs. Under load it may be slower, by about the share of the
core it lost, and nothing may stop answering.

## One hart beside four, on the VisionFive (2026-12-27)

The same source, once as it ships and once with `riscv-single-hart`, loaded over the network one after the other. Times
are taken from the console's own time stamps, so the PC's load is not in them. Medians; files are 1.5 MB.

| | One hart | Four harts |
|---|---|---|
| Kernel's first line to the prompt | 4.0 s | 3.5 s |
| `pwd`, typed over serial until the next prompt (9 runs) | 0.14 s | 0.14 s |
| `dir /` (5 runs) | 0.34 s | 0.31 s |
| `status` (5 runs) | 0.71 s | 0.68 s |
| `ping` to the router, average of 20 | 6 ms | 5 ms |
| A file down from the PC (3 runs) | 3.9 s | 3.1 s |
| A file copied on the stick (3 runs) | 4.5 s | 4.2 s |
| A file up to the PC (3 runs) | 4.0 s | 3.3 s |

With nothing else running a command answers as it does on four, and moving a file costs about a quarter more over the
network and 6% more on the stick.

`ping` to the PC read 63 ms on one and about 32 on four, and that says nothing about Godspeed: the PC is on WiFi, and its
own `ping` to the router showed the same 100 ms steps. A second machine in a measurement is part of the measurement.

- **`selfcheck`:** 678 checks, 0 failed, 1 skipped, in 107 s on one hart and 97 s on four.
- **`chaos max-carnage all-services 30 yes verify pace 1000` on one hart:** every service the supervisor restarts came
  back, the WiFi dongle's driver with them, the disk worked again at once and the network within 0.3 s. 21 files were
  checked, none wrong, and the memory was all back. It said FAIL for one thing that was not one: `copier`, left over from
  `selfcheck`, which nothing restarts when it is killed. `chaos` now judges only what the supervisor restarts.
- **In QEMU** `osdev test cores` passes: the same 13 services on 1, 4 and 16 cores.

**Not done:** the identity suite on one core in QEMU, which has no switch for it. It passes on its usual cores, and
`selfcheck` on one real hart asks more of the machine. The Pi 2, the Pi 4 and the x86 boards have not been measured again.
