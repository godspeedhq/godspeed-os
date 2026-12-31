# 205. X201: the graphics chip, its outputs and the brightness

**Status: OPEN - outputs, monitors and brightness work, 2026-12-30, and the screen was seen to dim and come back on 2026-12-31. The dock's monitor shows the laptop's picture since the same day.** Part of
`backlog/178`.

The graphics chip is `8086:0046`, inside the first-generation Core processor, with its outputs in the chipset. Two packages in the X201 repository:
`ironlake-display`, the driver, and `display`, the command. Neither needed a change in GodspeedOS.

## On the laptop, 2026-12-30

```
OUTPUT    STATE  SHOWS      MONITOR        LIKES      SIZE_MM
built-in  on     1280x800   LP121WX3-TLC1  1280x800   261x163
VGA       off    -          -              -          -
port C    off    -          (a monitor)    3840x2160  1872x1053
```

Port C is where the dock's DisplayPort shows, with a monitor on it through an HDMI adapter. The driver reads what each monitor says of itself. A monitor's
serial number is in that too, and the driver does not look at it.

| Asked | Answered |
|---|---|
| `display brightness 40` | 91% became 40% |
| `display brightness 0` | 5%: a screen nobody can read cannot be used to set it back |
| `display brightness 101`, `display brightness x` | refused, and nothing written |
| the driver killed, twice | started again; the picture went on, 572 frames in the 9.5 s between the two starts |

The percentages are what the chip's registers read back.

Brightness was thought to need the embedded controller to accept writes, which the kernel refuses (`docs/embedded-controller.md`). It does not: this chip
makes the signal that dims the light.

The laptop's picture on the dock's monitor is `backlog/fixed/251`.

## What is left

- A picture on the VGA port, and on a DisplayPort monitor with no HDMI adapter, which needs the link to be agreed with the monitor first.
- The monitor unplugged while it shows a picture: nothing notices, and the second pipe goes on. It is off again at `display mirror off`.
- The laptop's own screen off while the dock's is on, and another picture on each.
- The screen dark when the lid is closed.
