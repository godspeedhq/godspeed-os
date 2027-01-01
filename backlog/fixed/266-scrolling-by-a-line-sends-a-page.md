# 266. Scrolling by a line sends a whole page

**Status: FIXED 2027-01-01.** Seen on the T630. `scrollback`, `help` and `paginate` drew their page again for every move, one line or forty. What is drawn on a board's screen
goes to its serial line too, and the program waits for that.

| Machine | A page | Takes | Bytes a ms |
|---|---|---|---|
| T630, 115200 on a cable | 2150 bytes | 176 ms | 12 |
| X201, over its network | 2400 bytes | 121 ms | 20 |

A line at 115200 carries 11.5 bytes a ms, so the T630 waits for its cable and for nothing else: it paints its whole screen in 1 ms, where the X201 takes 11 to 21.
The times are the log's, several presses each, and not better than that.

## What changes

`console` learns two of a terminal's sequences, `ESC [ n L` and `ESC [ n M`, which put lines in and take them out. The three views use them for a move of up to half
a page, and draw only the lines that are new.

**What it costs:** a log line that lands on a serial terminal in the middle of a page stays there until the page is next drawn whole (PgUp, PgDn, Home, End),
where a whole page used to paint over it. And on a serial terminal with fewer rows than the board's own screen, moving up puts the new line in the wrong place until
then. The board's own screen has neither trouble.

## On the T630, 2027-01-01

A line of `hardware report | paginate`: 9 ms from the first of it in the log to the last, where a page took 176. The `shell` suite: 334 passed, none failed.
Left: somebody looking at the screen, since the log shows what was sent to it and not what it shows.
