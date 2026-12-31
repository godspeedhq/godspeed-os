# 239. `hardware compare` read the report by its old columns

**Status: FIXED 2026-12-31.**

A report read straight back finds nothing changed, and `selfcheck` checks it. On the ThinkPad X201 everything had changed:

    changed  00:1f.3              SMBus, godspee, /ibex-smbus                        SMBus, godspeed/ibex-smbus, running
    34 changed, 0 unchanged

`hardware` makes a column as wide as what is in it since the day before, when it began to name the package that drives a device (`backlog/fixed/229`). `compare` read the saved
report at the old positions. A machine whose names are all short still passed, and QEMU is one.

## The fix

`compare` finds the columns in the report's own heading lines, so a report saved before the change is read too. `osdev test kinds` compares one with a package's name in it.
