# 166. A `y` typed early answers the next question

**Status: FIXED (2026-12-28)** at `3e137498`, in QEMU, and for `remote keys wait` on the VisionFive 2. The shell is the same program on every port.

## What was wrong

The shell keeps what is typed while a command runs, and gives it to whatever reads a key next. That could be a `[y/N]` question.
So a `y` and Enter typed while something else was running answered a question nobody had seen yet, and the answer was yes.

Every question had it: `drives flash` and `drives reset`, `seal`, `godspeed trust add`, install, upgrade, uninstall and cleanup,
the grant of DMA memory, `chaos max-carnage`, and the new `remote keys wait`.

It was found by a security review of `remote keys wait` (`backlog/148`), where it was worst: the command waits up to five
minutes for a computer to call, and an early `y` would have trusted a key whose fingerprint nobody had compared.

## The fix

- **One way to ask.** Every question goes through `confirm` in the shell. It drops what was typed before, prints the question,
  and reads the answer.
- **It drops before printing, not after.** A script that replies the moment it reads the question would otherwise lose its answer.
- **`yes` on the line still answers**, for the commands that take it.
- The rule is in `utilities/0_conventions.md`, rule 10.

## The proof

`osdev test drives` types `drives reset` and a `y` while `wait 3` runs, then answers `n`.

| | The early `y` | The suite |
|---|---|---|
| Without the fix | was the answer: `drives: reset to raw` | 11 passed, 1 failed |
| With the fix | dropped; `n` was the answer | 12 passed |

`osdev test remote-shell` types a `y` before the computer calls, and the computer is still left out when the answer is `n`:
62 of 62. The same was done on the VisionFive 2 at `71892474`, twice, and the early `y` was dropped both times.

## What it does not do

- **Answering ahead on purpose no longer works.** `drives reset` takes no `yes`, so somebody has to be there.
- **A key typed after the question appears is taken as its answer**, even if it was meant for something else.
