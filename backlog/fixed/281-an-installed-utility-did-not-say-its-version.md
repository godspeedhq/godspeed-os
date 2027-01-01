# 281. An installed utility did not say its version

**Status: CLOSED 2027-01-01.** Seen on the T630 (`hdmi-sound version`) and the X201 (`ram version`).

Every command answers `version`, and prints its name and version above its `help` (`utilities/0_conventions.md`, rules 5 and 6). The built-in ones did, all 76
asked on the X201 and the T630. The seven installed ones did not:

```
gsh> ram version
usage: ram    what memory is in each slot
godspeed/ram: ended with status 1
```

The shell now answers `version` for an installed utility or app from what the package manager checked, and prints the name and version above its `help`. So nobody
who writes one has to.

The same look found a path on a disc printed with one `/` after the drive. It is `disc://` now, as in a web address, and `1://` by number. `disc:/` is answered with the right form and not taken, so there is one way for every drive.
