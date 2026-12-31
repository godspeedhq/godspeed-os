# 242. The sound test blamed the driver for sound QEMU had dropped

**Status: FIXED 2026-12-31.**

`osdev test audio` failed twice in two runs, on different checks: the length of the 1000 Hz tones once, the 330 Hz file and a stray sound the other time. The driver counted no gap.

## What it was

The recording had jumps in the middle of steady tones. The one at 0.629 s left the 1000 Hz wave 32 frames on, which is what losing 2048 frames leaves. The driver hands sound over
4096 frames at a time, which would leave 16.

QEMU's sound card keeps 8192 bytes, 2048 frames. When the computer it runs on is late to collect them and they are full, it throws them all away
(the output callback in its hda-codec.c). Nothing tells the guest.

## What was done

QEMU can say when it does so, and the test now asks it to. When every failure is of the recording and QEMU says it dropped sound, the test runs again from the same disk, three times at
most. Every check is as it was: a pass is a whole recording, a failure with nothing dropped is final at once, and three spoilt recordings are a failure.

## What it says now

- **Three runs as they come:** 69 passed, 0 failed, each time. In one of them QEMU dropped sound once, where no check looks.
- **With QEMU stopped for 120 ms twice a second** while it recorded: it dropped sound 17 times, and the length of the 1000 Hz tones failed, as it had by itself.
  The test said so, ran again, left alone this time, and passed, 69 of 69.
