# 238. Packages past the thirty-second were left out

**Status: FIXED 2026-12-31.**

`selfcheck`'s packages part ran on the ThinkPad X201 for the first time, once it could make a key (`backlog/fixed/224`), and failed three checks there that pass on every other machine:

    FAIL  godspeed verify | where package contains selfcheck- | assert contains intact
    FAIL  assert ok godspeed upgrade godspeed/selfcheck-service yes
    FAIL  godspeed list installed | where package=godspeed/selfcheck-service | assert contains 1.2.0

The laptop keeps more fetched versions than any other: it is where the drivers are written. `godspeed-pm` read the first 32 into a list, in folder order, and `list fetched`,
`verify`, `list updates` and `cleanup` worked on that list. What came after was not there. `upgrade` said "the registry did not list it", and `verify` said "32 checked, 0 damaged",
which reads as everything.

## The fix

- `list fetched`, `verify` and `cleanup` take the versions one at a time as they are found, so there is no list to run out.
- `list updates`, and so `upgrade`, keeps the newest version of each package, for 64 packages, and says when there are more.
- An answer is a table with 4 KiB of text, and `verify` said the same sentence on every row, so the first try filled it: the rows from there on were empty, and so was the one that
  says whether the command worked. `Table::intern` now keeps a text once however many rows say it, and `godspeed-pm` keeps room for its last row and says how many rows did not fit.
- The bounds that remain are 32 versions of one package, 32 packages of one publisher and 16 publishers. Each says so when it is passed; two of them did not.
