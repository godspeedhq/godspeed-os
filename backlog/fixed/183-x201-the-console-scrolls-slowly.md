# 183. X201: the console scrolls slowly

**Status: FIXED (2026-12-29), on the X201.** Part of `backlog/178`.

## Seen

On the X201, scrolling was not smooth, and `observe` showed the console's queue at 16 of 16. The console had said why, once:

```
console: paint took 253512 us - far slower than this display should be; check the framebuffer memory type (pass 2099)
```

## Cause

Pixels written one at a time instead of in bursts (write-combining). The kernel's mapping of the screen allows bursts only where the firmware has asked
for them, and this laptop's 2010 BIOS does not.

## Fix

The kernel sets up a write-combining type of its own on every core and maps the screen with it, whatever the firmware did
(`kernel/src/arch/x86_64/fb.rs`, `docs/console-service.md`). The console says once what its first scroll cost.

## On the X201 (2026-12-29)

| | Before | After |
|---|---|---|
| The console's queue while `observe` ran | 16 of 16 | 1 of 16, 17 readings |
| The console's share of its core then | 10 to 20% | 0 to 1% |
| A repaint | 253 ms, the slowest | 10 ms, the first scroll |

Scrolling is smooth to the eye. The two repaints were not of the same screenful. The T630 and the Wyse, whose firmware sets write-combining up
itself, have not run this kernel.
