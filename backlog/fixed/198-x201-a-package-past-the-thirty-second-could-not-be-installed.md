# 198. X201: a package past the thirty-second could not be installed

**Status: FIXED 2026-12-30 - found while developing the WiFi card's driver.** Part of `backlog/178`.

## What was seen

A new build of a driver, installed from its file:

```
  godspeed/intel-6200 0.1.5   (unpacked from an UNPUBLISHED package file)
  /system/packages/godspeed/intel-6200/0.1.5   verified: kept here, not installed
  fetched  godspeed/intel-6200@0.1.5  godspeed/intel-6200@0.1.5 is not fetched here: `godspeed fetch godspeed/intel-6200@0.1.5` first
```

It was there, and the program had just put it there.

## The cause

Every build a developer tries stays in the store. `install` looked for the one it was asked for in the list of everything fetched, and that list holds 32.
With five drivers in development the 33rd build was past its end. A package's own versions were cut off at 16 too, with nothing said.

## The fix

`install`, `upgrade` and `list versions` read the versions of the package they were asked about and no other. One package may have 32. Past that,
`install` says that not all were read and names `godspeed cleanup`, which deletes the copies nothing uses.

`godspeed list fetched` still shows 32 at a time, and says when there are more.
