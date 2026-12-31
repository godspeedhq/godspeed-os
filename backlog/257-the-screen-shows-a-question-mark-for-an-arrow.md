# 257. The screen shows a question mark for an arrow

**Status: OPEN - seen on the X201 on 2026-12-31, the fix is below.**

`echo 3 | write /users/default/text-size` prints `piped 2 bytes → /users/default/text-size` on the serial line, and on the machine's own screen a `?` stands where the arrow is.

The same is so for `copy`, `move`, `rename`, `write append` and `write prepend`, which print the arrow, and for `…`, which 27 lines of the shell print, most of them help.

**Why:** the screen draws letters from a font that holds plain ASCII, and box lines itself. `cell_for_codepoint` in `services/console/src/render.rs` turns anything else into `?`, so that it
is seen and not dropped. The font has neither character in any of its ranges.

**The fix:** the messages say `->` and `...`, as others here already do. Drawing the two in the screen was looked at and is not needed: it is code for the sake of two characters
that plain ones say as well.

Not covered: letters with accents, in the name of a file for one. The font has them; a cell of the screen is one byte, which has no room left for them beside the box lines.
