# 264. A terminal's answer is taken for keys

**Status: FIXED - 2027-01-01, on the X201 and the T630.** Found on the X201 and the T630, in `scrollback`: PgUp and Down felt erratic, the page standing still for seconds and then
jumping, and then all was well.

A shell that logged each byte the view read showed 40 that no key had sent, among the presses of Down:

```
23:40:22.166  onsole: escape parser mid-sequence (state 2) at end of pass 4816
23:40:22      36 31 3b 34 3b 36 3b 37 3b 31 34 3b 32 .. 35 32 63      61;4;6;7;14;2...52c
```

That is what a terminal says when it is asked what it is, and the question is `ESC [ c`. Nothing asks it on purpose. `console` logs a line when the text it
is given stops half way through an escape sequence, and it did so at that moment, on the serial line that the half sequence was still on: `ESC [`, and then
the `c` of `console:`. The terminal on the PC answered, `scripts/board_console.py` took the answer for typing, and the board got it.

The view then drew the page again for each of the 40, moved or not: 60 ms a page on the X201, 130 on the T630. The next press waited behind them.

| Machine | Pages drawn | Of them unchanged | Lines logged half way through a sequence |
|---|---|---|---|
| X201 | 339 | 268 | 7 |
| T630 | 170 | 165 | 6 |

At the prompt the same answer would have been typed onto the line, and in `edit` into the file. It also made the board's window on the PC say that the
operator had a line half typed, which stops `board_console.py send`.

## What changes

1. `console` says it once the sequence is whole.
2. The shell reads a sequence to its end, whatever it is, in one place for the prompt, `help`, `scrollback`, `paginate`, `edit` and a yes or no question. There were
   five readers, which stopped after eight bytes or at the `?`.
3. `scrollback` draws only when the page has moved.
4. `scripts/board_console.py` does not show the terminal a question. Another terminal program will answer one, which is what 2 is for.

## After

On the X201, with the PC's window still the one that answers such a question, so that 1 to 3 were what was tried: 41 pages drawn, and every one of them had moved.
`console` was given half a sequence five times in those 33 seconds and said so each time, its `c` in place:

```
00:24:58.032  console: escape parser mid-sequence (state 2) at end of pass 153 - 1 passes so far
```

`osdev test shell` sends the answer to the view and to the prompt: 332 passed, 0 failed. On the T630, with all four: 110 pages drawn, and all 110 had moved.

**Not closed:** the kernel or any service can still log a line in the middle of what the console is printing, and one that begins with `c` asks the same question.
The shell ignores the answer.
