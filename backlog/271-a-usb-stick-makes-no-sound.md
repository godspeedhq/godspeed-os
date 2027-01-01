# 271. A USB stick, a keyboard and a mouse make no sound when they are plugged in

**Status: OPEN - 2027-01-01.** Part of `backlog/178`.

A USB device plugged in or pulled out gets a line on the screen (`backlog/fixed/209`). The rising and the falling pair of tones (`docs/audio.md`) come only with a device the
supervisor starts a driver for, such as the WiFi dongle. A stick, a keyboard, a mouse, and a device nothing drives are silent.

## Wanted

- The same two sounds for every USB device, in one place: the supervisor, which every USB host already tells what it has bound.
- Nothing at start-up, and nothing when a host is only restarted: what was there before has not arrived.
- Nothing for a device `hardware <device> off` switched off.
- No new switch: `audio system sounds off` is for these too, and so are mute and the volume.
- The sound never delays anything, and no driver waits for it (`OP_SOUND` has no answer).

To look at: a hub with several devices on it is one plug, and the audio driver already plays one sound in half a second at most.

## Built 2027-01-01

The supervisor compares each host's list of devices with the one before (`plug_sound`), and no longer asks for a sound as it starts or stops a driver. What a host lists in
the first 10 s after its first list was there already. `osdev test driver-packages` pulls a stick out and plugs it in with no driver for it, and reads that both were asked
for. To be heard on a machine: a stick, a keyboard and the dongle, each once in and once out.

In QEMU a keyboard and a mouse on `xhci` and a stick on `ehci`, each pulled out and plugged in, made the supervisor ask for the right sound each time, and a start with all of them in made none.
