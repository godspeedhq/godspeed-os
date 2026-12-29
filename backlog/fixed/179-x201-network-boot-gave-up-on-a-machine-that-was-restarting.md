# 179. X201: network boot gave up on a machine that was restarting

**Status: FIXED (2026-12-29).** In `scripts/x86_netboot.py`, proven on the ThinkPad X201. Part of `backlog/178`.

## Seen

ThinkPad X201, 2026-12-29, booting one test kernel after another. `scripts/x86_netboot.py` asked the laptop to restart, and the laptop did. Its
request for a boot server went unanswered, twice, and once it went on to start Windows from its disk. The script ended with:

```
board_console: not seen in 60.0 s: rebooting
netboot: `reboot now` did not reach `rebooting` in 60 s
```

It looked at first like a frozen laptop: the console's last words were `reboot n`.

## Cause

The script typed `reboot now`, then waited up to 60 seconds to read `rebooting` before it answered anybody, and ended if it did not. The X201's
console is Intel AMT, and the laptop restarts before its last words have left. A board on a real serial line says the word in
time, which is why this was not seen on the T630 or the Wyse.

## Fix

It answers from the start, and asks for the restart at the same time. Not reading `rebooting` is now a remark and not the end.

On the X201: the word was lost again, the laptop was answered, and it reached `gsh>` with nobody touching it.

## Left

Nothing.
