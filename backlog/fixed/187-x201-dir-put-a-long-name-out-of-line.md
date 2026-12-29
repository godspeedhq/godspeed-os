# 187. X201: `dir` put a long name out of line

**Status: FIXED (2026-12-29), on the X201.** Found there, true of every machine. Part of `backlog/178`.

The name column of `dir` was 20 characters. A package file such as `pc-keyboard-0.2.0.gsp` is 21, and pushed its type, size and date to the right of
the others.

The column is now as wide as the longest name in the listing, and never narrower than 20. A name is at most 38 characters, so the longest row is 78 and fits
a screen of 80. `dir` asks for the listing twice, once to measure and once to print, and measures at most 512 names.

`osdev test files` checks that every row is in line with the heading. On the X201, a folder of ten files with nine such names lines up.
