# 247. Plain `hardware` did not fit a screen

**Status: FIXED - 2026-12-31. On the ThinkPad X201 it takes 29 lines, was 52.**

On the ThinkPad X201, plain `hardware` took 52 lines and its screen has 39. Each of six sections had its own heading and column names, four cores that were all the same had four lines, and six
bridges that need no driver had six.

**Decided:**

- One heading, with the section as the first column, said once.
- Cores that are all in the same state are one line.
- What needs no driver is a count, naming the command that lists it.
- The interrupt line is left out, since `hardware pci` and `hardware interrupts` show it.
- Nothing is worked out or guessed. What a device does not say is left out.

**Not changed:** a section asked for by name, `hardware report`, and `hardware` in a pipe, which has a record for every device. `hardware compare` reads a saved `hardware report`, and says so when
it is given anything else.

## Where

`hw_overview` in `services/shell/src/main.rs`, and `utilities/58_hardware.md` section 2.
