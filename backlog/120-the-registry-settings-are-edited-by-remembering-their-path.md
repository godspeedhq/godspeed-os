# 120. The registry settings are edited by remembering their path: `godspeed config edit`

**Status: OPEN (2026-12-13).** Asked for by the operator; nothing is built.

## What is wrong

`godspeed config` reports the settings in effect and where each came from, and its messages name the file
(`/system/services/godspeed/config`: "change them with `edit`"). To change one, the operator then types
`edit /system/services/godspeed/config` by hand. A problem in what they wrote is found only at the next `godspeed`
command, which names it by its line and refuses until it is fixed (`utilities/61_godspeed.md` 3).

## What it is

```
godspeed config edit      the settings file, opened in the editor, and checked when the editor closes
```

- **The shell does it.** `edit` is the shell's own (`cmd_edit`, `services/shell/src/main.rs`), so `godspeed config
  edit` opens the file there: no new authority, and `godspeed-pm`, a one-command program, never takes the screen.
- **Missing, it is written first** from the image's registries and every default, as the first `godspeed` command
  writes it today, so the editor opens on a filled-in file.
- **Checked on close:** the shell runs `godspeed registry` once the editor ends, so a bad line is named by its number
  before the operator walks away ("line 4: an address must start with http:// or https://"), not at the next
  command.
- `godspeed config` stays a report, pipes as records, and keeps naming the path, for scripts and for anyone who
  would rather `edit` it by hand.
- The same shape serves `net speed config edit` (backlog/119); built once, used by both.

## Done when

`godspeed config edit` opens the file, writes it first when missing, and reports the check when the editor closes;
`utilities/61_godspeed.md` and the shell's help say so; the shell test opens it, saves a bad line, and sees the
line named.
