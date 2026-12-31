# 255. Settings that are forgotten at a restart

**Status: OPEN - every utility was looked through on 2026-12-31. The text size is built; the rest is below.**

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
| `net use wifi` | **no** | `nic-driver` forgets it |
| `wifi radio off`, `off hard` | **no** | the radio is on again at a boot |
| `audio off`, `off hard` | **no** | left out on purpose when it was built (`docs/audio.md`) |
| `display brightness`, `margin`, `rotate`, `mirror` | **no** | a package has nowhere to write (`backlog/254`) |

## Not settings, and staying as they are

- `hardware <device> off` is the same as pulling a device out, and is undone by plugging it in. Kept, it could leave a machine with no keyboard at every boot.
- `restart <name> with <file>` is for trying a program on a development image, and ends at a boot by design.
- The folder a prompt is in, background jobs, and a pending shutdown.
