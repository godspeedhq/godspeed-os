# Utility: `fields` - plain text given columns

**Status:** Built (`backlog/fixed/216`), verified in QEMU (`osdev test files`) and on the ThinkPad X201, HP T630 and Raspberry Pi 2 (`selfcheck data`).

    <text> | fields "<drawing>"

Most commands here answer in records already, and `where` and `select` work on those (`utilities/31_records.md`). This is for text that
came as text: a log, or a file from another machine. `awk` and `cut` answer with its name. Its neighbour is `replace` (`utilities/70_replace.md`).

Draw one line, with a name wherever a value is:

    gsh> events log boot | fields "name: text" | where name=ehci | select text
    gsh> read /log.txt | fields "[date time] name: text" | where name=ehci | select time text

- **A name** is a word of lower case letters, digits and `_` that starts with a letter. At most 8, as many as a table has columns.
- **All else must be in the line as drawn**: brackets, colons, and words with a capital in them (`KERNEL PANIC: why`).
- A space stands for any number of spaces or tabs, so padded columns read the same. Spaces round the whole line do not count.
- A name takes as little as it can, up to what is drawn after it. The last takes the rest of the line.
- A line that is not like the drawing is left out, and how many were is said. Empty lines are not counted.
- After `fields "..." | where`, Tab offers the names in the drawing.

**A table holds 160 rows and 4 KiB of text, and a log is longer.** A `where` straight after `fields` is asked before a line is kept, so the
lines it turns down take up no room. When the rest still does not fit, `fields` says how many of how many are in the table.

## Limits

- **A pipe carries 16 KiB of text** (`docs/pipes.md`) and says when it cut some off. So `events log boot`, up to 32 KiB, is read as far as its
  first 16.
- A `|` cannot be drawn: the shell divides the line there, in quotes or not.
- A log line here has no time in it, so `select time` needs a log that does, such as the one `scripts/board_console.py` writes on the PC.
