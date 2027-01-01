# 268. `hardware` says who drives a device in the wrong column, and has no list of drivers

**Status: FIXED 2027-01-01.** Seen on the T630. A device without a driver showed `-` under DRIVER and `no driver` under STATE, and a bridge `-` and `not needed`. `-` says nothing,
`no driver` is no state, and `not needed` read as if the device might not be there.

Each column now answers its own question:

```
DEVICE    KIND               DRIVER                     STATE            DETAIL
00:00.0   host bridge        not needed                 set by firmware  AMD 1022:1576
00:08.0   encryption         none                       not in use       AMD 1022:1578
00:01.0   display (VGA)      godspeed/carrizo-display   running          AMD 1002:9874
```

`set by firmware` and not `working` or `ready`: nobody asks a bridge how it is. The words are the same in every view and in a pipe, so
`hardware inventory | where driver=none` is what has no driver. A saved report from before compares as changed.

A network card given to `nic-driver` that it has no driver for keeps `not driven`, and `hardware why` and `hardware problems` now say that; they said it was the second of its class.

## `hardware drivers`

A line for each driver that has a device on this machine, with its state, where it came from and the devices it drives, made of the rows the other views show. No word for
the kernel's own: `hardware drivers | where driver=kernel` is that. An installed package that is not running has no device, so it is not there; `godspeed list` has it.
