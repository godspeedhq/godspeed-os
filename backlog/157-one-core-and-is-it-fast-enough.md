# 157. One core: it boots, and nobody has measured how well it runs

**Status: OPEN (2026-12-27).** Boot Godspeed on one core and say, in numbers, whether it is still quick to use.

## What is known

- **It worked on hardware in September.** T630, Wyse, Pi 4 and Pi 2, each with `selfcheck`, a hundred rounds of `chaos`
  and hot-plug, on one core (`backlog/fixed/02`). It has not been run on a board since.
- **The same services start on 1, 4 and 16 cores** in QEMU (`osdev test cores`, `backlog/fixed/128`). That test asks
  what runs, not how fast.
- **Much has been added since:** WiFi, sound, TCP, installed packages, `console` as a service. Several drivers wait by
  asking again and again. On four cores that costs one core's time; on one core it costs everybody's.
- **No build flag is needed in QEMU or on x86** (`-smp 1`, or the firmware's own setting). The VisionFive's firmware
  always reports four, so the kernel has `riscv-single-hart`, which starts one.

## Steps

- [ ] A. QEMU, `-smp 1`: `osdev test cores`, then the identity suite's tests that do not need a second core.
- [ ] B. The VisionFive on one hart beside the same image on four: time to the prompt, a key's echo, a file copied, the
  cable's speed to the PC, `ping`, the idle share of the core, and `selfcheck`.
- [ ] C. `chaos ... verify` on one hart.
- [ ] D. Whatever is far worse than its share: find who holds the core, and fix that.

## What would be good enough

A command answers as it does on four cores when nothing else runs. Under load it may be slower, by about the share of the
core it lost, and nothing may stop answering.
