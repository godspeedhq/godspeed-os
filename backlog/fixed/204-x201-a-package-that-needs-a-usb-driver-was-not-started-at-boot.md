# 204. X201: a package that needs a USB device's driver was not started at boot

**Status: FIXED 2026-12-30, on the laptop.** Part of `backlog/178`.

## What was seen

```
supervisor: installed godspeed/upek-finger 0.2.1 checked from disk - it starts when a USB host reports its USB device 147e:2016
supervisor: installed godspeed/bluetooth 0.1.1 NOT started: it requires godspeed/thinkpad-bluetooth, which is not running
```

Half a second later the driver ran, and nothing tried the other again. `godspeed list installed` said "NOT running" of a command, which worked all the same
when typed. A service in its place would have stayed down until the next boot, and that one would have gone the same way.

## What was done

- The supervisor keeps which packages were left waiting, and tries them again each time a USB device's driver starts.
- A utility or an app waits for nothing at boot, because it does not run then. Typed, it says itself what does not answer.

## On the laptop

A small service that requires the fingerprint reader's driver, installed for this and removed afterwards, over a restart:

```
04:38:20.586 supervisor: installed godspeed/waits-for-usb 0.1.0 NOT started: it requires godspeed/upek-finger, which is not running. It is started if that one starts for its USB device
04:38:20.979 supervisor: installed godspeed/upek-finger 0.2.1 started (49624 bytes, 0 peer(s), its USB device by a capability from its host, checked from disk)
04:38:20.979 waits-for-usb: started
```
