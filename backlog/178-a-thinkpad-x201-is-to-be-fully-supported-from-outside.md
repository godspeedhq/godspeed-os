# 178. A ThinkPad X201 is to be fully supported, from outside the tree

**Status: OPEN (2026-12-29).** The work has begun in a repository of its own, `godspeed-os-x201`. No driver is written yet.

## What is wanted

Every part of the laptop works, with its drivers written as an outside contributor would write them: the released `godspeed`
command, `gs::driver` and the public documentation. It tests the public interface on a whole machine (CLAUDE.md 22.7). Where that
interface falls short it is fixed, not worked round.

The hardware list and the findings live in that repository. This entry holds what they ask of the OS.

## What it asks of the OS so far

1. **A package can serve as the network card, and the same for the other kinds of driver.** A package takes a device over
   and nothing uses it: `net-stack` sends to `nic-driver` by name, `fs` to `block-driver`, and the shell to the built-in audio and
   WiFi drivers (`docs/developer-services-design.md`). The operator must be able to choose the package, and it hands
   out trust, so the design comes first.
2. **A public way to reach and start a machine.** The console and network boot scripts are in `scripts/`, and the console needs Windows
   for a serial port.
3. **Devices that are neither PCI nor USB.** The built-in keyboard is one, and does nothing today: `docs/ps2-keyboard.md`
   is its design. **Done 2026-12-29**, and so is the embedded controller, which knows the lid, charger, battery and fan
   (`docs/embedded-controller.md`). Both drivers are packages, and work on the laptop.
4. **Honest words for a device nothing drives.** **Done 2026-12-29**, seen on the laptop: `hardware` says `not driven`, and `net` that the
   card has no driver. They said that its driver was running, and that there was no cable.
5. **Both EHCI controllers.** One is driven, and the device on it does not answer.

## Known about the laptop

It boots over the network and is typed on over Intel AMT (`backlog/fixed/175`). Its network chip, an Intel 82577LM (`8086:10ea`), is one
`nic-driver` does not know; its second USB controller is not driven, and the first found no device it could use. Its disk holds Windows and may be
erased, which is announced first.

## Fixed on the way

- `backlog/fixed/179`: network boot gave up on a machine that was restarting.
- `backlog/fixed/180`: network boot waited for a card with no address.

## Next

The wired card is done (`backlog/fixed/190`). Both USB controllers are next, and first a USB driver that reaches its own device alone (`backlog/191`).
