# 268. `hardware` says who drives a device in the wrong column, and has no list of drivers

**Status: OPEN - 2027-01-01.** A device without a driver showed `-` under DRIVER and `no driver` under STATE, and a bridge `-` and `not needed`. `-` says nothing,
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

## Left

`hardware drivers`: a line for each driver, with its state, where it came from and the devices it drives. One driver may have several and an installed one may have
none, which a list of devices cannot show. Not a word more, such as one for the kernel's own: `where driver=kernel` is that.
