# 246. Records had no TOML, and `paginate` did nothing without saying so

**Status: FIXED - 2026-12-31. Tried on the ThinkPad X201.**

Both were found by using the laptop.

## Records

`hardware inventory` printed TOML as text. Nothing could filter it, and it could not be had as JSON or YAML, as every other list can. Making it records showed four more faults:

| Fault | Now |
|---|---|
| there was `to json` and `to yaml`, and no `to toml` | `to toml` writes one `[[record]]` for each. An empty field is left out, since TOML has no empty value |
| `to yaml` wrote text without quotes, so a class code of `060000` was read back as a number, and `no` as false | text that YAML could read as something else is quoted |
| `to json` did not escape, so a quote mark in a name made JSON that nothing could read | quote marks, backslashes and control characters are escaped, and `from json` turns them back |
| `where state="no driver"` looked for the quote marks themselves, matched nothing and said nothing | a value may be in double quotes |

The inventory's first record is the machine itself: its architecture, its release, and whether everything is listed. A table holds eight
columns, so the manufacturer took the place of the maker of the board and the chip's revision was dropped: nothing has needed either.

From the X201:

```
gsh> hardware inventory | where state="no driver" | to toml
[[record]]
bus = "pci"
at = "00:16.3"
id = "8086:3b67"
class = "070002"
manufacturer = "Intel"
kind = "communication"
state = "no driver"
```

`hardware inventory | to json | from json | count` gives 28 there, the machine and its 27 devices.

## `paginate`

`hardware | paginate` printed the table and came back to the prompt, as if the word had done nothing. The screen has 39 lines and the table needed 33, so there was nothing to page, and
nothing said so. It says so now:

```
paginate: 32 lines - all of it fits on this screen, so there is nothing to scroll
```

Plain `hardware`, without a pipe, takes 52 lines on that laptop and does not fit. `backlog/fixed/247` is about that.

## Where

`sdk/rust/src/record.rs` (its tests run on every build), `services/shell/src/main.rs`, `utilities/31_records.md`, `utilities/52_paginate.md`, `utilities/58_hardware.md` section 2b.
