# 165. `ssh` from a script gets no answer, and never learns the result

**Status: FIXED (2026-12-28), carded on the VisionFive 2** at `e82f5fcb`.

## What was wrong

Found by logging in to the VisionFive 2 (`backlog/148`), with `remote` on `sunset` 0.6.0:

| | Input left open | Input closed, as in a script |
|---|---|---|
| One command after the address | answers, ends with 255 | **prints nothing**, ends with 255 |

Closed: 11 of 11 logins printed nothing. `osdev test remote-shell` kept the input open, so it passed.

## Why

Both are the library's, read in its source. When the caller's input ended it ended its own output at once, so what came
after was thrown away. And it closed the connection with no goodbye and no result, which `ssh` reports as 255.

## The fix

Its author has fixed both and not released it, so `services/remote/Cargo.toml` names one commit, `a1e07b5f` (2026-11-29).

- **The proof before the change:** one small server on a PC, built with each version and called by OpenSSH 10.3, 10 times a
  case. 0.6.0 failed as the board did, 20 of 20. The commit answered and gave the result the server sent, 20 of 20.
- **Not the newest, `5f433a7a`, which was tried first.** It answered too, and `osdev test remote-shell` then saw a session
  die in the middle of typing. A change of 2026-12-01 (`1c165511`) takes the larger of two numbers where it needs the smaller, so once
  500 or so bytes have been typed the caller is told there is room for four billion more, and `ssh` gives up. The correction is
  offered to the author (pull request 96) and not taken yet. The commit used is the one just before it.
- **A command given while a session closes is answered.** `remote keys add` typed as a session ended was put aside with the
  connection and dropped with it, a fault of our own that the same run found. `close_held` in `gs::net` hands such messages back.
- **A command's result** is sent: 0 when it succeeded, 1 when it failed. `exit` gives 0.
- **The window's size** comes from the library, at login and when it changes, so the caller's terminal is no longer asked.
- **A shell whose caller has closed their input** ends when it next waits for a key, which could never come.
- **The setting that keeps the ciphers off the vector registers** has another name in the next release of one of them. Both
  names are in `.cargo/config.toml`, and the x86 build was read for such instructions: none.

## The proof

- **QEMU:** `osdev test remote-shell` 51 of 51, with 4 KB typed into one session.
- **VisionFive 2**, called from a PC: 5 of 5 commands answered with the input closed and 5 of 5 with it open, each ending with 0 in
  0.4 to 1.0 s. A command that fails ends with 1, `exit` with 0, and a stranger's key is refused.
- **Window size**, from a real terminal: `help` filled 40, then 30, then 50 rows as the window changed.

A shell whose caller has closed their input ends with 255, since it has no result to give.

## What is not shown

The commit adds about 570 lines to 0.6.0 and has not been reviewed here line by line. Go back to a
release when one has both fixes.
