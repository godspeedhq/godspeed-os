# 249. X201: larger text on the screen, by its own key

**Status: FIXED - 2026-12-31**

A ThinkPad's Fn+Space makes what is on the screen larger under other systems. The X201's firmware does nothing by itself for it: the key leaves a mark in the clock's memory, which
`thinkpad-keys` reads (`backlog/230`).

**How it goes:** `thinkpad-keys` sees the mark and tells `pc-keyboard`, the one driver that may type. That one puts `TEXT_SIZE_SIGNAL` (0x86) on the console stream, and the shell, when it is at its
prompt, asks the `console` service for the other size. A program that has the whole screen ignores it.

**What the console does:** it draws with the larger raster of the same font, 14x32 pixels where the normal one is 9x20. Doubling the small letters would have made their edges rough. On the X201's
1280x800 that is 89 columns by 24 rows, where the normal size has 139 by 39. What is on the screen is written again at the new width: a line that was wrapped is joined and wrapped anew, what no longer
fits goes to the scrollback, and the cursor stays on its character. The size is not kept over a restart.

`services/console/src/reflow.rs` does the wrapping, and its tests run on every build.

**On the X201, 2026-12-31:** four presses, larger and normal twice, each answered at once in the log (89 by 24, 139 by 39). A list of twenty packages and a half-typed line under it stayed as they were,
larger and back. `osdev test shell` sends the same byte twice and reads both sizes.
