# 185. X201: Tab did not complete `about sbom`

**Status: FIXED (2026-12-29), on the X201.** Part of `backlog/178`.

`about s` and Tab did nothing. `about` was in two of the shell's completion tables, and the one asked first offers `version` and `help` alone.
Looking at it showed a second fault: `godspeed` has 17 words and Tab had room for 16, `version` and `help` included, so `check` and those two were
dropped with nothing said.

Both are fixed, and the shell does not build if a command is in both tables or has more words than there is room for. `osdev test shell` presses Tab on
three of the words that were missing.

Used on the X201 on the same day: `about s` and Tab gave `about sbom`.
