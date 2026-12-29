# 180. X201: network boot waited for a card with no address

**Status: FIXED (2026-12-29).** In `scripts/x86_netboot.py`, proven on the ThinkPad X201. Part of `backlog/178`.

## Seen

ThinkPad X201, 2026-12-29. Run without `--mac`, `scripts/x86_netboot.py` restarted the laptop and then ignored it for 100 seconds:

```
x86_netboot: it did not take the kernel in 100 s
```

## Cause

Without `--mac` the script types `net` and reads the network card's address from the answer. GodspeedOS has no driver for this laptop's card, so
`net` prints `00:00:00:00:00:00`. The script took that as the address, and waited for a machine that does not exist.

## Fix

An address of zeros ends the script before the machine is restarted. It says there is no driver for the card, and where else the address can be
found.

On the X201: it said so, and the laptop was not restarted.

## Left

Nothing here. That `net` says "no cable" where there is no driver is `backlog/178`, item 4.
