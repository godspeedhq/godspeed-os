# 156: `net` does not say wifi was chosen while the cable still carries the frames

**Status: FIXED (2026-12-27), seen on the VisionFive 2.**

## What was seen

On the VisionFive 2, 2026-12-27, cable in: `net use wifi` was accepted, and `net` two seconds later said
`link     up via the cable` and nothing more. It read as if the choice had been ignored.

## Why

The line was true. The dongle had carried nothing for 13 minutes, and as the link moved to it the access point sent a
deauthentication (reason 2). `wifi-usb` had joined again 1.1 s later (`backlog/fixed/154`), and until `nic-driver` found it
joined the cable carried the frames, which is the rule (`carries_cable`: a choice must not leave the machine with no
network beside a cable that works). `net` asked whether the radio was chosen only when a radio was carrying, so in that
window the choice was not said. `net use` with no word did say it.

## The change

`net` asks in both cases (`cable_words`, `services/shell`). While the cable carries for a chosen radio it says:

    link     up via the cable for now - wifi is chosen (`net use wifi`) and takes over once its radio is joined

## On the board

With the dongle's driver restarted under it, `net` every two seconds said: `down - no cable, and the radio is not joined`;
then the line above; then `up via wifi, chosen with net use wifi`.

## Left as it is

- **The first of those three was not true**: the cable was in. `nic-driver` had just lost the dongle and had not looked at
  the cable yet. It lasted under two seconds.
- **`nic-driver` gave the frames back about 5 s after the dongle had joined.** Three questions went unanswered while the
  dongle was joining, so `nic-driver` held off, tried the board's own radio and came back to the dongle at its next look.
  Nothing is lost in that time, since the cable carries.
