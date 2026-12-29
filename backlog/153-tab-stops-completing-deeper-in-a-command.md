# 153: Tab stops completing deeper in a command, file paths above all

**Status: OPEN (2026-12-27). Very low priority. The pass over every utility was done on 2026-12-28;
what is left is under that heading.**

## What was seen

Tab completes the first words of a command and then stops doing anything. It is most noticeable where a file path is
wanted: Tab does not complete it.

## Why, from the code (not yet tried one by one)

`complete_tab` (`services/shell`) decides between a command name, a keyword and a path:

1. **A command is marked as a whole.** `NO_PATH_CMDS` names the commands that never take a path, and Tab offers none for
   them at any position. `restart` is on it, and since `restart <service> with <file>` it takes one. `with` itself
   is not offered either, and `whatis`, `repeat`, `wait` and the rest are each a decision about the whole command.
2. **A command inside a command is not looked at.** `repeat count 3 read /system/...` is completed as `repeat`, which is on
   that list. Only a `|` starts a new command for Tab.
3. **Keywords are tables of one, two and three words** (`SUBCMD_FIRST`, `SUBCMD_SECOND`, `SUBCMD_THIRD`). What comes
   after them is a path or nothing, by rule 1.

## Fixed, 2026-12-27

- `repeat [count N] [wait S] <command> ...` completes the command inside it, paths included.
- `restart <service> with <file>` completes the file, and `with` is offered on a development image, the only one that
  has it.

Each has a check, in `osdev test files` and `osdev test replace`.

## Fixed, 2026-12-28

A sweep of every utility's usage line. A command now says WHERE it takes a file (`file_here` in `services/shell`), one row
for each place, instead of whether it ever does:

- **Files that never completed:** after `hardware compare`, `fcap`, `godspeed install`, `godspeed inspect`, `events persist
  start`, and `save` in `chaos`.
- **Files hidden behind words:** `dir `, `write `, `fmt ` and `sort ` offered their keywords and no file; both are offered
  now. `copy a ` offered `recursive` where the destination goes.
- **Lists:** `delete a,b`, `mkdir a,b` and `fmt a,b` complete the name after the last comma.
- **Words after the first** never completed for a command that also has first words (`dir <path> bytes`, `hardware <device>
  off`). `to`, `post` and `yes` complete for `upload`, `download` and `seal`.
- `cd` offers folders alone.

The same sweep found output that could not be piped, and one pipe that answered the wrong question: `drives check | count`
counted the list of drives. `utilities/0_conventions.md` rule 12 has the list of what was added.

## What is left

- The name of a device after `hardware`, and of an installed utility.
- `restart` and `kill` offer a fixed list of services, which is `backlog/35`.
- A check that fails when a new utility says nothing about its places.

## The first plan

- Go through every utility in `utilities/` and write down, for each position in its usage line, whether a path, a
  keyword, a service or nothing belongs there.
- Let a command say WHERE it takes a path, rather than whether it does. `NO_PATH_CMDS` exists because Tab once listed
  files where a number belonged (`chaos max-carnage`), so that must not come back.
- Complete the inner command of the ones that run another.
- A check in the shell suite for each kind of position, and one that fails when a new utility says nothing.

`backlog/38` is a different matter: a test of path completion that sometimes times out.
