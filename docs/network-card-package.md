# A package that drives the network card

**Status: built 2026-12-29; proven in QEMU, and on the ThinkPad X201 2026-12-30 (`backlog/fixed/190`).** Part of `backlog/178`.

## 1. The need

A package could take the network card over from `nic-driver`, and `nic-driver` was then stopped. The network stack asks for `nic-driver` by name, so the
machine had a driven card and no network. A laptop whose card is not in the system could not be given a network by anybody but us.

## 2. The package stands behind `nic-driver`

`nic-driver` keeps running, without the card, and passes frames between the network stack and the package.

```
net-stack  ->  nic-driver  ->  the package  ->  the card
```

It does this already for others. On the Pi 2 the wired network is another service's, `dwc2`, and on every board the WiFi radios are. They all answer the
same four short questions, and a package answers them too:

| Question | Answer |
|---|---|
| `0x10` | the card's address, and whether a cable is in |
| `0x11` and a frame | whether it was sent; no answer when it came without a reply capability |
| `0x12` | one frame that has arrived, or none |
| `0x13` | up to eight of them |

So the network stack, `net`, and the choice between cable and WiFi do not change.

**How `nic-driver` finds the package.** The package's contract says `net_frames = true`: it answers for the card. The supervisor then starts `nic-driver`
without the card, and with the package as one more peer, and says in the mode it starts it with that this package is the card (`supcmd::LINK_CARD`). When the package dies and is started again, `nic-driver` asks the kernel for it by the same name. The kernel does not change, and
`nic-driver` gets no new privilege.

**Who ends when.** Installing the package ends `nic-driver`, which starts again in front of it. Uninstalling it, or a package that is left down after five
restarts, ends `nic-driver` once more, and it starts with the card. A new supervisor does the same rather than guess what the old one had wired.

A package that takes the card and does not say `net_frames` stops `nic-driver`, as before: it drives the card for itself.

## 3. What a driver's author writes

Not the questions. A module of `gs::driver` answers them, and the author fills in what a card can do:

```
gs::driver::net::serve(&ctx, card)     // card: address(), link(), send(frame), receive(into)
```

`godspeed new driver mycard --pci 8086:10ea --class 020000` starts with that shape.

## 4. What the operator is asked

A network card's driver sees all that the machine sends and receives, and could change it. That is a question of its own at install, as typing is for a
keyboard's driver, and `yes` on the command line does not answer it:

```text
godspeed/mycard 0.1.0 also reaches the network card: it sees everything this machine
sends and receives over it, and could change it. An encrypted connection stays private.
Let it carry the network? [y/N]:
```

It is asked of every driver of a card of the network class, whether or not it says `net_frames`: one that took the card for itself would see as much. The
answer is kept in the package's grant as `network`, and the supervisor starts no such driver without it.

A card with a DMA arena is asked about that too, as now.

It is also asked of any package, of any kind, whose contract may send to a service that hands out frames (`nic-driver`, `dwc2`, `wifi-driver`,
`wifi-usb`): such a package needs no card to read the network. A USB driver is not among them: it holds its device and may not
send to the host, which on a Raspberry Pi 2 is also the network card (`docs/usb-device-capability-design.md`). And the package that answers for a card is `nic-driver`'s to ask and nobody else's: the
supervisor does not start another package that may send to it, whichever of the two comes second. That one is a refusal and not a question, because there
is no use for it: a program that wants the network asks `net-stack`.

## 5. The other way, and why not

The network stack could ask the package itself, which saves passing each frame through one more program.

| | Behind `nic-driver` | Asked directly |
|---|---|---|
| Programs that change | `nic-driver`, the supervisor | `net-stack`, `net`, `net speed`, `chaos` and `ask` too: each names `nic-driver` |
| WiFi beside the cable | works as now | lost: `nic-driver` is what chooses between them, and it would be stopped |
| A frame that makes no sense | refused in one place, as now | checked by the network stack as well |
| Cost of a frame | one more program to pass through | none |

**The cost, measured** in QEMU with two cores: the same card, driven by `nic-driver` and by a package, three runs of `net speed` each against a server on the
PC (`osdev test net-speed` prints both).

| KiB/s | `nic-driver` | A package behind it |
|---|---|---|
| download | 2275, 2287, 2321 | 1959, 1929, 1679 |
| upload | 1412, 1332, 1404 | 934, 918, 845 |
| first byte | 3 to 4 ms | 5 to 6 ms |

So about 16% of the download and 35% of the upload. Frames that arrive are passed up to eight at a time, and frames to send one at a time, which is the
difference. QEMU makes changing from one program to another dear, so a real machine decides whether it matters. It did on a
gigabit link: `net-stack` now hands over up to eight frames without waiting for an answer to each, and `nic-driver` passes them on the same way to a package
whose `0x10` answer says it takes them (`gs::driver::net::UNANSWERED`; backlog/fixed/217).

## 6. How much memory a card's driver can have

The kernel keeps the memory a device was first given and never gives it to anything else, because the device might still write there. It gives no larger
one until the machine restarts. `nic-driver` starts first and has 528 KiB, so a package that asks for more is refused at install, with both sizes. 528 KiB
is about 250 frames.

## 7. What it does not do

- Two network cards at once.
- A USB driver on the same controller as the WiFi dongle can reach the dongle, and is not asked about the network (`backlog/191`).
- A WiFi card's driver that a USB dongle was chosen over (`wifi hardware use usb`) does not carry the network while the dongle is out, as a board's own
  radio does: nobody tells it that the dongle is gone.
- A board with a radio of its own and a WiFi card follows those two, and not a dongle as well.

## 8. A WiFi card

The same key, `net_frames`, in the contract of a driver of a WiFi card (PCI class `0280`). It answers the four questions above and the ones of `wifi` as
well, which `lib/wifi` does for it (`godspeed_wifi::serve`), so `wifi scan`, `wifi join` and the rest work as they do for a radio built in.

A radio also says how much one connection may have on its way to it (`Station::room`, in units of 32 KiB): what its card and its driver hold between two
looks. A download moves at most that much in a round trip. A driver that says nothing is given 64 KiB; the X201's says 256, and its download doubled.

| | A wired card | A WiFi card |
|---|---|---|
| `nic-driver` | gives its card up, and stands in front | keeps its card, and follows the radio beside it: the cable first, the radio when it is out |
| What it is told | `LINK_CARD` | `LINK_RADIO`; both when both are packages |
| Name in `wifi hardware` | | `card` |
| Asked at install | the network question | the same, and `fs`, where the networks' keys are kept |

The supervisor says which package it is: in its answer to `INSTALLED` (`supcmd::RADIO`), which is how `wifi` finds it, and by giving it to `nic-driver` and
`ask` as a peer. A program's peers are fixed when it starts, so installing the radio ends `nic-driver` once, and the network is away for a moment.

A driver that keeps the networks' keys may write to `/system`, which is to be trusted with the machine (`CLAUDE.md` 14.1, recorded limitations).

QEMU has no WiFi card, so its suites show the wired half only. The WiFi half is shown on the ThinkPad X201 (`backlog/197`).
