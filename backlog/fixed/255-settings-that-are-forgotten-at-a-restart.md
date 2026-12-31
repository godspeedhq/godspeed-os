# 255. Settings that are forgotten at a restart

**Status: FIXED 2026-12-31.** Every setting is kept, and each was seen on the X201 over a reboot, but for one that its card cannot do (below).

## The rule

1. **What somebody sets is there again after a restart.** Whoever owns the setting keeps it, in its own file (`docs/filesystem-layout.md`).
2. **With no `fs`, a program works all the same, with its defaults.** A change takes effect and is not saved, and the command that made it says "not saved".
3. **The file is read when the program next starts and `fs` answers.** Nothing waits for `fs` without a bound, and the prompt never does.
4. **Defaults are never written over a file that could not be read.** Only a change that somebody makes is written.

## What was found

| Setting | Kept today | |
|---|---|---|
| `audio volume`, `mute`, `output`, `system sounds` | yes | `/system/services/audio-driver/settings` |
| WiFi keys, `wifi hardware use` | yes | `/system/shared/wifi/` |
| `net speed config`, `remote`, `events persist`, `godspeed config`, trust, installed packages | yes | each in its own folder |
| history | yes | `/users/default/history` |
| text size | built | `backlog/fixed/253` |
| `net use wifi` | built | `/system/shared/wifi/link`, kept by the radio's driver: `nic-driver` holds no `fs`, and asks the radio at its start |
| `wifi radio off`, `off hard` | built | `/system/shared/wifi/power-<radio>`, one for each radio |
| `audio off`, `off hard` | built | in the driver's own file, as `power off` |
| `display brightness`, `margin`, `rotate`, `mirror` | built | `/system/services/godspeed/ironlake-display/settings`, the one file that driver is given (`backlog/fixed/254`) |

## Not settings, and staying as they are

- `hardware <device> off` is the same as pulling a device out, and is undone by plugging it in. Kept, it could leave a machine with no keyboard at every boot.
- `restart <name> with <file>` is for trying a program on a development image, and ends at a boot by design.
- The folder a prompt is in, background jobs, and a pending shutdown.

## Seen on the X201, 2026-12-31

Each was set, its driver restarted, and the setting found as it was left: `audio off`, `audio off hard`, `net use wifi`, `wifi radio off`.

- **Not saved is said.** With a driver that could not write it, `net use wifi` answered "not saved". `osdev test audio` seals the settings file and looks for the same of the sound.
- **Not tried: `wifi radio off hard` over a restart.** This card's power is not under its driver's control, so the command is refused and nothing is written. It needs a board whose radio can be cut, such as the Pi 4: owed there.
- **Over a reboot of the whole machine too**, twice, on a new image: `net use wifi`, `audio off` and the text size, then `wifi radio off`.
- **Two faults found by review, fixed, and not reproduced.** A radio whose "off" could not be read, while its keys could, would have rejoined: the keys now wait
  for the rest. And `net use auto`, said before the radio had first answered, would have been undone by an older `wifi`: it is now told to the radio instead.
- A radio that was turned off is on for a moment at each start: its driver brings it up before it reads the file.
