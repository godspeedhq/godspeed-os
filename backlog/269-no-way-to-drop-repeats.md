# 269. No way to drop repeats from a list

**Status: OPEN - 2027-01-01.** `hardware | select section` prints `pci` once for each PCI device. To ask which sections there are, or how many, there is nothing.

<!-- doc-command-ok: a mockup of a utility that is not built -->
```
gsh> hardware | select section | unique | count
4

gsh> hardware | select section | unique count
SECTION   COUNT
cpu           4
memory        1
pci          13
usb           3
```

- `unique` keeps the first of each and the order they came in. Repeats need not stand together, so nobody has to `sort` first.
- Two records are the same when every column is. `select` before it says which columns count.
- On text it is the same for lines.
- `unique count` adds a column saying how many there were of each, and is then a table like any other.
- It is a pipe stage, like `sort` and `count`, with the same bounds as theirs, and says so when something does not fit.

Its own specification goes in `utilities/` when it is built.
