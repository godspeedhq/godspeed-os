# 250. X201: a bar for the brightness keys, and for what has a most

**Status: FIXED - 2026-12-31**

The volume keys show a line with a bar. The brightness keys showed nothing, and `hardware status` had numbers only.

**The keys.** The laptop's firmware changes the brightness by itself. `thinkpad-keys` sees the new level in the clock's memory and tells `pc-keyboard`, which puts `BRIGHTNESS_SIGNAL` (0x87) on the
console stream. The shell then asks the installed drivers how bright the screen is, so the line says what is, not what the key was meant to do:

```
brightness 12 of 15  [################----]
```

**`hardware status`** has a bar beside battery, memory, disk, sound and brightness (`utilities/58_hardware.md` 2a). `audio volume` and `display brightness` show it too. A value that names no most has no
bar, and in a pipe there are none.

A program draws the same one with `gs::io::Bar { part, whole }`.

**The first try on the X201 gave a new line at each press.** The prompt wrote over its last notice only while no other key had come, so any other key byte ended it. Home, End, Left and Right now leave
it, since they move nothing on the screen. That the brightness keys (Fn+Home, Fn+End) send Home and End too is the likely reason, and was not seen directly. The bar also lagged behind a held key,
because every driver was asked each time and the embedded controller's comes first, half a second when it does not answer, and its error landed in the line. The shell now asks the driver that told it
last, and no other driver's error is shown there.

**On the X201 after that, 2026-12-31:** one line that updates in place, single presses and held. `osdev test shell` presses the key, sends a Home, presses again, and looks for the line being written over.
