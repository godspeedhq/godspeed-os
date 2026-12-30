# 205. X201: the graphics chip, its outputs and the brightness

**Status: OPEN - outputs, monitors and brightness work, 2026-12-30; nobody has looked at the brightness, and no picture is changed yet.** Part of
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

## What is left

- Somebody has to look at the screen while `display brightness 20` runs.
- The brightness keys. They are the embedded controller's, and which keys arrive at the keyboard driver is not known.
- A picture on the VGA port and on the dock. The driver would have to set the outputs' clocks, the pipe and the DisplayPort link by itself, and the
  `console` would have to draw at another size.
- The screen dark when the lid is closed.
