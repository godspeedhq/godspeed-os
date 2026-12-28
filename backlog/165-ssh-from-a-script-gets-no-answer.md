# 165. `ssh` from a script gets no answer, and never learns the result

**Status: OPEN (2026-12-28).** Fixed in the code and in a trial on a PC. Owed: the QEMU test and the VisionFive.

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

Its author has fixed both and not released it, so `services/remote/Cargo.toml` names one commit, `5f433a7a`.

- **The proof before the change:** one small server on a PC, built with each version and called by OpenSSH 10.3, 10 times a
  case. 0.6.0 failed as the board did, 20 of 20. The commit answered and gave the result the server sent, 20 of 20.
- **A command's result** is sent: 0 when it succeeded, 1 when it failed. `exit` gives 0.
- **The window's size** comes from the library, at login and when it changes, so the caller's terminal is no longer asked.
- **A shell whose caller has closed their input** ends when it next waits for a key, which could never come.
- **The ciphers' own packages moved too**, and one renamed the setting that keeps it off the vector registers. The new
  names are in `.cargo/config.toml`, and the x86 build was read for such instructions: none.

## What is not shown

The commit is about 1,600 lines on from 0.6.0, some of it in the login and key code, and has not been reviewed here. Go back to a
release when one has both fixes.
