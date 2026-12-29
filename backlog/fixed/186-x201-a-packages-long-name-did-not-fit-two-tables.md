# 186. X201: a package's long name did not fit two tables

**Status: FIXED (2026-12-29), on the X201.** Found there, true of every machine. Part of `backlog/178`.

A package runs under its publisher's name and its own, `godspeed/pc-keyboard`. Two tables were made for the system's own services, 15 characters at most:

- `chaos max-carnage` pushed that row's counts out of line.
- `observe` cut it to `godspeed/pc-key+`, with half the screen free.

The name column is now as wide as the longest name in the table, as in `status`. `observe` stops at 28, where a row is 102 characters, and marks a longer name
with a `+` as before.

Seen while there: `chaos` had room for 16 services. A 17th was passed over in silence, never attacked, and still counted in the round's
line. The X201 runs 15. There is room for 32 now, and one beyond that is named in the log as left alone.

`osdev test kinds` checks both tables with a package in them.

On the X201, `chaos max-carnage all-services 20`: 20 rounds in 16 s, 163 kills, no kernel panic. The `chaos` table lined up with
`godspeed/pc-keyboard` in it (killed 12 times), and `observe now` showed the name whole. All 15 services were running afterwards and `drives check` found
the filesystem consistent.
