# 189. X201: nothing showed the battery, the lid or the heat on every machine

**Status: FIXED 2026-12-29, and seen on the X201.** Part of `backlog/178`.

## What was missing

The laptop's two drivers know its battery, charger, lid, fan and temperatures. Each answered in a format of its own, and a separate package asked them by
name. So that package could be installed only where a ThinkPad's drivers were, and a driver for another laptop would not have been shown.

## What it is now

(The command was `about machine` until `backlog/fixed/243`. It is `hardware status` now, and the excerpt below says so.)

`about machine` is part of the shell, on every machine (`utilities/5_about.md`).

- **It knows no driver by name.** A driver's contract says `machine_facts = true`, which asks for nothing. The supervisor tells the shell which installed
  packages say it, and the shell asks each that runs.
- **One format, in `gs::driver::machine`.** A fact is a part, a name and a value. A byte that could move the cursor is no fact, and too many facts are said
  to be too many, not cut.
- **`N/A` is an answer:** nothing here can tell. A driver that is there and does not answer is a failure, and is named.
- **The kernel did not change.**

The separate package is gone. `godspeed check` refuses a driver that says it knows and has no `ipc_receive` to be asked on.

## What was seen

On the X201, with both drivers moved to it:

```
gsh> hardware status
power
  battery             100%, full
  voltage             12.49 V
  charger             connected
lid and cooling
  lid                 open
  fan                 3559 rpm
temperature
  processor core      46.9 C
  processor package   53.0 C
  chipset             59.0 C
  processor           52 C
```

With drivers that do not declare it, all seven rows said `N/A`. In a pipe, `where` and `select` found one value. After the battery's driver was killed, it came
back with its values.

In QEMU the shell suite checks the `N/A` rows and the pipe; no device there has such a driver. The format has four tests on every build.

## Not covered

- The drivers built into the image are not asked. None of them knows any of this today.
- Not seen: a battery in use or charging, and a closed lid.
