# 167. The first `net use wifi` after a boot is refused, with the dongle joined

**Status: FIXED (2026-12-28)** at `d808ad9b`.

## What was seen

The Pi 2 at `088a164a`, cable in, the USB dongle joined since three seconds after boot. `net use wifi` answered
`net: no radio answers, so nothing was changed`. The same command some minutes later worked.

It also hid itself: the speed tests after it ran over the cable, and were nearly taken for the dongle's.

## Why

`nic-driver` starts before the dongle's service, so the kernel has no address to give it for `wifi-usb`. It looks a silent
radio up by name only after three questions in a row have failed. Two had failed at boot; the choice asked twice, the first of
those was the third failure, and the second fell in the second of rest that follows it.

With the cable in nothing else asks the radio, so the first choice was the first to find out.

## The fix

The choice looks the radio up by name before it asks. All four network drivers share the code (`services/nic-driver/src/radio.rs`).

## The proof

The Pi 2 at `d808ad9b` and the Pi 4 at `89b5277f`, both network-booted, cable in: the first `net use wifi` after the boot was
accepted. The VisionFive 2 accepted it too
(`1bda3d5a`). So did the T630 (`23f29660`), on
which the cable was out.
