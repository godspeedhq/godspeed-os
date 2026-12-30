# 192. X201: the columns of `observe` did not line up with their headings

**Status: FIXED 2026-12-30.** Part of `backlog/178`.

Memory, its limit and the percentage shared one column with strokes between them, and the headings over figures began at the left while the figures ended at the
right. CPU% said `0%` for every program in `observe now`, which cannot measure it.

Each figure has a column of its own now (`MEMORY`, `LIMIT`, `MEM%`), and every heading sits over its column: words from the left, figures to the right. The
legend is in columns too, and CPU% is `-` where it is not measured. The columns for names went from 28 characters at most to 23, so that a row still fits a
1024-wide screen; a longer name was cut and marked.

**Since 2026-12-30 no name is cut.** `status` showed `godspeed/thinkpad-bluetooth` whole and `observe` cut it. The names column is as wide as the
longest name, and with the spare spaces between the others taken out, a name of 27 letters fits a 1024-wide screen.

`osdev test shell` checked that one column lined up, CORE. It checks all of them now, on every row.
