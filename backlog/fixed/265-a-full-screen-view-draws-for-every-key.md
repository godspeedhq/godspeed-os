# 265. A full-screen view draws a page for every key waiting

**Status: FIXED 2027-01-01.** Seen on the T630. Found on the T630 in `scrollback`, with `backlog/fixed/264` out of the way. Down pressed quickly went on scrolling after the last
press, and `q` was not obeyed until it had finished:

```
00:33:39.599 to 00:33:42.676   20 moves of -1, 154 ms each, back to back
```

A page is 155 ms there, and quick presses come faster than that. The view drew one page for each key and only then took the next, so the keys waited in a
line with `q` at its end. `help` and `paginate` were written the same way.

The first page is drawn whatever is waiting: `events ipc`, with a `q` typed ahead, otherwise ended having shown nothing.

## What changes

A view takes every key that is waiting and then draws once. A held or a quickly pressed key moves several lines a page where the screen is slow, and keeps up.

**Not changed:** `edit`, which draws for each key too. Nobody has seen it fall behind.

## On the T630, 2027-01-01

Six page presses and a `q` sent at once: one page more was drawn, and the prompt was back 10 ms after it. In the `shell` suite thirty presses at once draw 1 page.
Left: the same with arrows held and pressed on a keyboard.
