# 253. Ctrl with + and - changes the size of the text

**Status: FIXED 2026-12-31 - pressed and seen on the X201, on its own screen and on the television.**

Larger text was one key of one laptop, Fn+Space, and two sizes. Now Ctrl and + is one size larger, Ctrl and - one smaller, and Ctrl and 0 the size a screen
begins with, from any keyboard. There are four sizes, all that the font has: 7x16, 9x20, 11x24 and 14x32 pixels a character. The line above the prompt says which:

```
text size 3 of 4  [###############-----]
```

Fn+Space still goes between normal and the largest, and shows the same line. `docs/console-service.md` has the keys and the request.

The size is kept in `/users/default/text-size` and is there again after a restart. The shell keeps it, as it keeps the history, and not the console: `fs` writes to
the console, so the console must never wait for `fs`. It is asked for after the prompt is up, which waits for no disk.

The console held 208 columns and 64 rows at most. The smallest text needs 274 by 67 on a full-HD screen without margins, so it holds 272 and 68.

## Checked

- The keys on the X201: every size from 1 to 4, on both screens. The `shell` suite presses them too: 327 passed, 0 failed.
- Kept: with size 3 saved, the shell was started again and the screen came back at `text 3 of 4, 114 cols x 32 rows`. A whole restart of the machine was not tried with it yet.
