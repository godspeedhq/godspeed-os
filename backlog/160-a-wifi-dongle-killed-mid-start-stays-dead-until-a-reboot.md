# 160: a WiFi dongle whose driver is killed while starting it stays dead until a reboot

**Status: OPEN (2026-12-27).** Seen on the VisionFive 2, in 4 of 18 all-services storms (`backlog/155`), and on the
Pi 4 before (`backlog/fixed/83`).

## What is known

- The hub sees the dongle, resets its port, and the port comes up at high speed. The dongle then does not answer the
  command that gives it an address. Each of three tries is given up after about a quarter of a second.
- The three tries share one port reset.
- The wait is a count of looks, not a time.
- A reboot brings it back. Cutting the hub port's power did not, nor did cutting the root port's.
- Killing `wifi-usb` or `xhci` by hand 22 times did not cause it. Only the storm does, which kills them again while they
  are still starting.

## What was tried (2026-12-27)

A storm that kills only `xhci` (`chaos max-carnage xhci 60 yes verify pace 1500`) hangs the dongle in about half its
runs, in three minutes.

- **Not the pause after the address.** `xhci` asked for the descriptor at once, where USB 2.0 gives the device 2 ms and
  Linux waits 10. The pause is kept because the device is owed it; 5 of 10 storms still hung.
- **Nothing the bus can do wakes it.** Tried on a hung dongle: five seconds for the address, a suspend and a resume, the
  port disabled for five seconds, three resets in a row, and the hub's ports told to cut their power for ten seconds.
- **The chip is alive.** Register reads (vendor requests) are answered at address 0. Only standard requests are not, and
  most likely those are its 8051's to answer. `MCU_FW_DL` reads 0x05. Clearing it and restarting the 8051 did not help.
- **`wifi-usb` carried a bring-up on across a reset.** When `xhci` died in the middle, the next request reached the new
  `xhci` without an error, so the firmware was started on a chip whose power-on the reset had undone. Seen in 6 of 8 hangs
  before the end, so not the only cause. It now compares the binding before each stage and begins again.
- **The binding check did not end the hangs.** With it and the pause, 5 of 6 storms, each on a fresh boot, still hung the
  dongle, all between the firmware's start and the radio's set-up. No bring-up was carried across a reset in any of them.
- **It hangs far less without a reboot first.** Six storms in a row on a machine left running all passed, 60 kills each. The
  next one, on a fresh boot, hung it after three kills. Not explained.
- **Stopping the 8051 does not give the bus back its answers.** On a hung dongle, a trial `xhci` stopped the 8051 over
  address 0 (reg 0x0003 = 0x50, `MCU_FW_DL` = 0), reset the port and gave the address again; then the same with the 8051
  restarted. Every write succeeded and read back as written, and each time the address was still not answered.

## The Pi 2 (2026-12-28)

One of three all-services storms (`chaos max-carnage all-services 30 yes verify pace 1000`) left the dongle dead. `dwc2` was
killed while `wifi-usb` was starting. The new one bound the dongle and the efuse read back, then the firmware download failed
six times on the bus.

- `wifi-usb` asked for a replug, and `dwc2` reset the port. The dongle did not answer after it.
- **More resets of the port do not help.** The next storm that killed it was given all three `dwc2` may do, two seconds apart
  (`4eba2b80`). Each time the hub said the port was up, and the dongle did not answer. Taken out again.
- **A restart of `dwc2` brings it back,** both times: once in the next storm, 86 seconds later, and once by `restart dwc2` with
  nothing else touched, on the network again in four seconds. So here it is not dead until a reboot, as it is on the VisionFive.
  What differs from a port reset is that the whole hub is reset. That this cuts the power to its sockets is a guess.

**Decided for the Pi 2: a stuck dongle is switched off, loudly, and a replug by hand brings it back.** A trial that had `dwc2`
restart itself worked, and was dropped: it takes the disk, the cable and the keyboard away for the sake of one dongle, and
after three such restarts in a row the dongle did get stuck. Now, when `wifi-usb` says the dongle has stopped answering,
`dwc2` disables that one hub port, says so on the console, and does nothing more by itself.

- Checked with a trial `dwc2` that switches the port off on a timer: the hub reported the port disabled, `drives check` was
  clean and the cable stayed up.
- **The replug by hand works (2026-12-28).** With the ports of both the dongle and the stick switched off for an hour, both were
  pulled out and put back. The dongle was bound within half a second of being seen and joined its network 4 seconds after; the
  stick was mounted again 0.1 seconds after it was seen, and `drives check` was clean. Nothing was typed.
- Not yet seen: the port being switched off because `wifi-usb` asked.

**Every device `dwc2` serves has a limit now.** One that can be pulled out is switched off; one that cannot, or that is needed to
put things right, is tried rarely instead.

- **The disk had none:** each request to a dead stick was retried for up to 30 seconds, on the thread that also serves the
  keyboard and the network. Five failures in a row over at least two seconds, in which it answers none of its own recovery
  either, switch its port off (`Disk::given_up`). A stick that is only slow or busy is never counted, so one that says "not
  yet" for ever still costs 30 seconds a request.
- **The cable's chip had none:** after four set-ups in a row that did not help, one a minute (`REINIT_RUN`). It is soldered on.
- The keyboard had one already: four resets, then one every ten seconds.
- Checked on the Pi 2 with a trial that sent the stick's commands to an address nothing answers, and called the chip dead: the
  stick was off about two seconds after its first failure; the set-ups slowed after the fourth; the cable stayed up.
- The dongle also got stuck twice that day after a plain `restart dwc2`, with no storm running.

## The Pi 4 (2026-12-28)

The 60-kill storm on `xhci` hung the dongle here too. `xhci` switched its socket off, said so, and served everything else.
`hardware 0bda:8176 on`, `restart xhci` and a cut of the hub's port power did not bring it back. **A replug by hand did:** it was
seen at once and was on its network 3 seconds later, with nothing typed. So the recovery decided for the Pi 2 holds here.

An all-services storm hung it again: 229 kills, no panic, 14 file checks and none wrong, and one fault, that `wifi-usb` did not
come back.

**A hung dongle costs the others time.** The controller holds each try to address it for about 1.8 s, and `xhci` tries three
times in a pass, so each start of `xhci` keeps the disk and the keyboard waiting for about 6 s, twice. In that storm the disk's
longest gap was 86 s. In every log kept, of 1,254 tries that got no answer, one was followed by a try that did, so most of that
time is wasted. Not changed yet.

## The T630 (2026-12-28)

An all-services storm hung the dongle here too, in a socket of its own on the root hub: 20 rounds, 298 kills, no panic, 294 file
checks and none wrong. The one fault it left was that `wifi-usb` did not come back. Each try to address it failed at once here
(completion code 4, a transaction error) where the Pi 4 waits 1.8 s, so the disk's longest gap was 2.2 s and the network's 3.8.
**A replug by hand brought it back** at once, joined to its network with nothing typed, as on the Pi 4.

## What is left

On the Pi 2, all-services storms on the finished driver, until `wifi-usb` asks for its port to be switched off or enough have
passed without. The first (2026-12-28) passed: both devices worked after it and no port was switched off. Then the VisionFive,
where only a reboot helps:

Nothing tried in software revives it, so what remains is not to hang it. A bring-up killed after the firmware starts is the
case to look at. A normal boot is not affected: it takes a second kill while the driver is still starting.

## A warm restart does it too (Raspberry Pi 2, 2026-12-31)

In two of four restarts over the network, with the dongle joined when the machine went down, its first firmware block was refused six times over and its socket was
switched off. No kill was needed. It happened on an image from before `backlog/191`'s last step and on one with it. `hardware 0bda:8176 on` did not bring it back ("did not answer, so
it stays off"); `kill dwc2` did, both times, in under 20 s and without touching the plug: the whole bus is started again.

**Then two more, on purpose, each with WiFi carrying the network when the machine went down: both left it dead.** The same restarts with the cable carrying it were meant as
the comparison and none was made, because the dongle could not be brought back for them. So `kill dwc2` is not a sure recovery: of seven that day on a dead dongle, three brought it
back and four did not. Everything read from the chip before the download is the same on a good start and a bad one, down to the time each step takes.
