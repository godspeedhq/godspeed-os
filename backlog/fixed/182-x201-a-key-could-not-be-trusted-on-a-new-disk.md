# 182. X201: a key could not be trusted on a new disk

**Status: FIXED (2026-12-29), on the X201.** Part of `backlog/178`.

## Seen

In QEMU, 2026-12-29, installing a driver the way the X201 must, with no network. On a disk just formatted:

```
gsh> godspeed trust add godspeed ed25519:... yes
  trust  /system/services/godspeed/keys  the list of trusted keys could not be written
```

The package it signed was then refused, since its key was not trusted.

## Cause

The list is kept in `/system/services/godspeed`, and a new disk has no such folder. Other commands of the package manager make it when they
write their settings. Every test and every person had run `download` first, which is one of them. With no network there is no `download`.

## Fix

Writing the list makes its folder first (`services/godspeed-pm/src/keys.rs`). `osdev test upload` trusts a key as the first command on its new disk.

## On the X201 (2026-12-29)

The disk had just been formatted. The key was trusted as the first `godspeed` command, and the package it signed was installed.
