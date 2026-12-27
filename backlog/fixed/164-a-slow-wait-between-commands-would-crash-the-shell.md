# 164: a slow wait between commands would crash the shell

**Status: FIXED (2026-12-27, `d4aaf3cd`), not yet seen to print.** Found by reading the code. Nobody has reported it, and no
test reaches it.

## What was wrong

A wait that lasts over 2 seconds prints `[q] quit` through `say_quit` in `services/shell/src/main.rs`. Inside a command that is
the command's one notice. With no command running it was to print the line itself, and it called itself instead, for ever. The
shell would have run out of stack and been restarted: a fresh prompt, with the line being typed lost.

It came in on 2026-10-17 (`cafe1ffc`), when every hand-made `[q] quit` was replaced by a call to `say_quit`, including the one
inside `say_quit`.

It needs a slow wait while no command is running, such as an audio key pressed when the audio driver does not answer. That is
rare, which is why it lasted.

## The fix

With no command running it prints `[q] quit`.

## What is not shown

The line has not been seen to print between commands. That needs a driver that does not answer a key's request, which no test
sets up.
