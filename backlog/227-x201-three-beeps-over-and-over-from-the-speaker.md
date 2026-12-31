# 227. X201: three beeps, over and over, from the speaker

**Status: OPEN - heard 2026-12-30, and again 2026-12-31 on an image that never touches the TPM. So the TPM is not the cause.**

Three beeps, a pause, and again, without end. `audio status` says that nothing is playing and nothing has been played since the driver started.

| What was done | The beeps |
|---|---|
| `audio mute` | go on |
| the codec's own beeper (node `0x13`) turned off and its amplifier to the lowest step | go on; it was off already |
| `audio off hard`, the controller held in reset | stop |
| the driver started again, still muted | come back |

So the sound leaves through the codec and does not come from anything GodspeedOS plays, nor, it seems, from the codec's own beeper. What is left is the codec's line for the old PC speaker, which the laptop's embedded
controller can drive. Battery, charger, fan and temperatures read normal. Lenovo's service manual has no such pattern for a machine that has started.

## The next start had none

The image it was heard on had a throwaway probe in the kernel, which mapped the TPM's registers and read three of them (`backlog/fixed/224`). The next start was of an image without the probe, the audio driver the same: one beep
from the firmware as it starts, and none after. One start of each is not proof, but it is a reason for care: the TPM's driver must listen for this when it first reads the chip.

## Heard again, 2026-12-31

On an image without the probe, half an hour after its start, soon after 60 rounds of `chaos max-carnage all-services`, a second of `audio tone` and one question
each to `ram`, `hardware status`, `display`, `stick` and `bluetooth`. `audio status`: nothing playing. The codec's own beeper (node `0x13`) shows no change.
Battery full, charger in, fan at 3758 rpm, 52 to 59 C. When it began, within that time, is not known.

## Not tried

1. The probe's image again, to see whether the beeps come back with it.
2. The charger out, the dock's USB sockets emptied, the laptop off the dock, one at a time.

## Done about it, 2026-12-31

`audio-driver` switches the built-in speaker on when something starts to play and off when it ends. So what the laptop puts on that line is not heard while GodspeedOS is quiet. What makes
the beeps is still not known, and whether they are heard again is for somebody beside the laptop to say.
