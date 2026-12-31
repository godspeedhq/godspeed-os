# 259. The scrollback is small

**Status: FIXED - 2026-12-31, on the X201.** 1 MiB and 8192 lines, as proposed, but for one thing: refused the memory, the console keeps nothing, and says
so in the log. A second, smaller history to fall back on would be a second one to look after, for a case nobody has seen.

With the history full, on the X201:

```
console: scrollback full at 8192 lines / 564759 bytes - older lines now age out
[ 8194-8230 of 8230, older lines aged out ]  [up/down] line  [PgUp/PgDn] page  [Home/End] ends  [q] quit
scrollback: saved 8230 line(s), 577838 bytes to /users/default/sb-h1.txt
```

From the command to the view was 0.58 s, and to the saved file 1.3 s. 8230 is the 8192 and the 38 rows above the cursor.

The `console` service keeps 32 KiB of what scrolled off, or 512 lines, whichever runs out first: about thirteen screens on the X201 at its normal size of text. It is small because of where it is, on
the service's stack, and not because memory is short: the service may use 8 MiB (`services/console/contracts/console.toml`).

**Proposed:** 1 MiB and 8192 lines, about 210 of those screens, in memory asked for once at the start (`gs::memory`) and never more. Refused, the service keeps what it has room for on its stack and
says so in the log, so that there is always a screen.

**Not checked:** the time on a Pi 2. PgUp and PgDn were pressed by the test suite in QEMU (`osdev test shell`), not yet on the X201.

## PgUp skipped a screen, and left an empty one

Found while this was built, and part of the same change. The view held only the lines that had left the screen. So PgUp at the prompt went back from the
line above the screen, and the screen that had been there was in neither place: not in the view, and not shown again when the view closed, which left a
blank screen with a prompt.

Now the console hands over the rows of its screen after the history, as one text. PgUp starts from what was being looked at, PgDn past the last page
closes the view, and on leaving the screen is drawn again, with the half-typed line in its place.
