# 168: a USB device cannot be turned off, or a stick safely removed, from the shell

**Status: OPEN (2026-12-28).** Agreed as two verbs on `hardware`, not a utility of its own. Nothing is built. It follows
`backlog/160`.

## What is wanted

- `hardware <device> off` switches off the socket one USB device is in. The others carry on.
- `hardware <device> on` switches it back on and binds the device afresh.
- For a stick, `off` is the safe removal Godspeed does not have: what is owed is written first, and only then is it off.

Turning a whole USB host off is not part of it. It would take the keyboard away, and with it the way to undo it.
`kill` and `restart` already serve a driver that misbehaves.

## What it builds on

- `dwc2` can switch off one hub port (`hub::disable_port`, `backlog/160`), seen on the Pi 2 with a stick and a dongle.
- The kernel says of every message whether its sender held `service_control` (`Message::sender_controls`), which is how the
  supervisor refuses a restart from a program that may not ask. A USB host can ask the same question, so no kernel change
  is expected.

## What has to be settled or built

1. **The devices have to be listed first.** `hardware usb` shows only devices a separate driver serves, such as the WiFi
   dongle. A keyboard or a stick is not reported by its host, so there is no name to type.
2. **`hardware` is documented as read only, always** (`utilities/58_hardware.md`). That changes, and its page must say so.
3. **What a stick needs before it is off.** `fs` has to write what it holds and stop using the disk, and say when it has. If it
   cannot, `off` fails and the stick stays on.
4. **What it refuses.** The keyboard, when it is what the command would be undone with. A chip soldered to the board, which
   has no socket. A stick with the system's own files asks first.
5. **How long off lasts.** Until `on`, a replug, a restart of the host, or a reboot; the page says so.
6. **`on` may not revive a dongle on the Pi 2,** where resetting the port has never brought a stuck one back. It says when it did not.

Order: list the devices, then `dwc2`, then `xhci` and `ehci`, each proven on its own board.
