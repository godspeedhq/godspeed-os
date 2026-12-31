# 251. X201: the laptop's picture on the dock's monitor

**Status: FIXED 2026-12-31, seen on a television on the dock's DisplayPort, through an HDMI adapter.** Part of `backlog/205`.

`display` found the monitor on the dock and could show nothing on it. Now `display mirror on` shows the laptop's own picture there too, and
`display mirror off` ends it. The packages are `ironlake-display` 0.4.1 and `display` 0.4.0, in the X201 repository. GodspeedOS did not change.

```
display mirror on
port C shows the built-in screen's picture, 1804x1014 of its 1920x1080, from 58,33
```

The adapter only passes HDMI on: the monitor's description came over port C's own two wires, and nothing answered on DisplayPort's side channel. So the
chipset's HDMI output is used, and there is no DisplayPort link to agree on.

The chip's second pipe reads the same memory as the first and enlarges it from 1280x800, so no memory was needed and `console` did not change. The order of the
steps and the registers are from Linux's `i915`. The clock, the link's fill and the timings are worked out in `chip.rs` and tested on the PC.

| Seen | Then |
|---|---|
| the first try ended at "the second pipe did not start", and was undone | the pipe says that it runs only after the link behind it does; it is looked at last |
| a television cut off the top and bottom lines | 3% is left free at each edge of a television |
| wide black strips at the sides, 16:10 on 16:9 | a picture is stretched up to 12% to fill the screen |

Both pipes drew at the same rate, 197 and 198 pictures between two looks. It was switched off and on four times, and the first pipe's registers were the same
after. The second pipe went on while its driver was replaced by a newer one.

Fn+F7 does the same as the command: `thinkpad-keys` 0.6.0 tells the display's driver. Pressed on 2026-12-31, the television went off, and on again.

What is left of the outputs is in `backlog/205`.
