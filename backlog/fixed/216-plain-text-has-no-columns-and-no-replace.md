# 216. Plain text cannot be given columns, or have words replaced

**Status: CLOSED 2026-12-30.** The shell's tables have `where`, `select`, `sort`, `sum`, `min`, `max` and `avg`
(`utilities/31_records.md`), and only a command that makes a table, or `from json`, can feed them. A line of plain text, such as a log's, can be found with
`match` and counted, and that is all. Elsewhere this is the work of `sed`, `awk` and `cut`. Two small commands would do it here, and neither is a language.

## What a log looks like

A line is the name of who said it, a colon, and what was said:

```text
ehci: no MSI/MSI-X capability - controller uses legacy INTx (IOAPIC routing needed)
ehci: legacy INTx routed via IOAPIC candidates [11 ,16..=23] -> vector=0x29 dest_apic=0
allocator: frame bitmap 286 KiB x2 covers 2342912 frames (9152 MiB), carved at phys 0x1fbf71000
```

**It has no time in it.** The times in `build/serial_output.log` are put there by the PC (`scripts/board_console.py`):

```text
[2026-12-30 13:25:27.169] allocator: frame bitmap 286 KiB x2 covers 2342912 frames (9152 MiB), ...
```

## `fields`: text becomes a table

It is given a line drawn with names where the values are. A name takes what is there; everything between the names must be there as written.

```text
events log boot | fields "name: text" | where name=ehci | select text
read /log.txt | fields "[date time] name: text" | where name=ehci | select time text
```

The second is for a file with times in it, such as the PC's. It would show:

```text
TIME          TEXT
13:25:27.169  legacy INTx routed via IOAPIC candidates [11 ,16..=23] -> vector=0x29 dest_apic=0
```

- A name takes as little as it can, up to what follows it in the drawing. The last takes the rest of the line, so a colon in the text is only text.
- Names are lower case letters, digits and `_`; at most 8, as many as a table has columns.
- **A line that does not fit is left out, and how many were is said at the end.** Left out silently, it would look as if it had not been there.

## `replace`: one text for another

```text
read /log.txt | replace "ehci" "usb"
```

Every place on every line, exactly as written: no patterns, as `match` has none. It makes text and changes no file; `| write /new.txt` does that.

## To settle when it is built

- **A table holds 160 rows and 4 KiB of text** (`REC_MAX_ROWS`, `REC_ARENA`). A boot is some 590 lines, and the kernel keeps 32 KiB of it, so a log does not
  fit. The lines a `where` turns down must not take up room: either `fields` hands over a line at a time, or a `where` straight after it is asked before a
  row is kept. What still does not fit is said, as for every table today.
- Both are stages of a pipe only, as `where` is.
- `sed`, `awk` and `cut` become hints (`FOREIGN_HINTS`), as `grep` is: `replace`, `fields` and `fields`.
- Should a log line carry the time since the start? It would make the first example above answer "when", at the cost of 10 or so letters a line in a ring of
  16 KiB, and it is a kernel change. To be decided on its own.

## Settled when it was built, 2026-12-30

- A `where` straight after `fields` is asked before a line is kept. A line turned down takes up no room.
- A space drawn stands for any number, so padded columns read the same as single spaces. A word with a capital in it is text, not a name.
- The rule for a match is the table's own (`text_matches`, `sdk/rust/src/record.rs`), so `where` after `fields` cannot disagree with `where` elsewhere.
- **A pipe carries 16 KiB, and the boot record is up to 32.** So `events log boot | fields` reads the first half, and says so. A `|` cannot be drawn.
- The time in a log line was left alone: it is a kernel change, for its own decision.

The commands' pages are `utilities/69_fields.md` and `utilities/70_replace.md`.

## On the machines, 2026-12-30

`selfcheck data`'s lines for both, and those around them, ran 28 of 28 on the ThinkPad X201, the HP T630 and the Raspberry Pi 2. On the laptop:

```text
gsh> events log boot | fields "name: text" | where name=ehci | select text
pipe: producer output exceeded the pipe buffer (truncated)
fields: 9 lines not like the drawing, left out
text
no MSI/MSI-X capability - controller uses legacy INTx (IOAPIC routing needed)
driver starting (instance 0)
```

(Two of its eight rows.) Running it there found three things:

- **Only the first row was kept.** `fields` handed the table a row wider than the table, which it refuses, as it does when it is full. Fixed.
- **`selfcheck data` by itself failed 19 statements.** The folder it writes in was made by the part before it. It makes its own now.
- **One new check asked for the wrong text**, `"time":"..."` where `to json` puts a space after the colon.

**Recorded limit:** a pipe carries 16 KiB and the boot record holds 32, so a question put to a long boot record is answered from its first half. The pipe
says that it was cut.
