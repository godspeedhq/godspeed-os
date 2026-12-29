# 184. X201: `restart --core` is not used for a package

**Status: OPEN (2026-12-29).** Fixed; its test in QEMU is `osdev test kinds`. Found on the X201, true of every machine. Part of `backlog/178`.

`restart godspeed/pc-keyboard --core 2` started the package on core 1, and nothing said that the core asked for was not used. Two faults:

- The shell's form is `restart <name> [core]`, a bare number. A word that is no number was taken as no core given.
- With the right form, the supervisor looked for a built-in of that name, found none and said it failed. The package was then started by its
  own death notice, wherever its contract or the next turn put it.

Now the shell refuses a word that is no core. The supervisor starts the package from the disk on the core asked for, which is required
(CLAUDE.md 14.4), and this is not counted among the five restarts of a package that dies. A core the machine has not got is refused, and the package
goes back to where its contract says.
