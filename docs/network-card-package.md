# A package that drives the network card

**Status: OPEN, a design to be agreed (2026-12-29). Nothing here is built.** Part of `backlog/178`.

## 1. The need

A package can take the network card over from `nic-driver` today, and `nic-driver` is then stopped. The network stack asks for `nic-driver` by name, so the
machine has a driven card and no network. A laptop whose card is not in the system cannot be given a network by anybody but us.

## 2. The proposal: the package stands behind `nic-driver`

`nic-driver` keeps running, without the card, and passes frames between the network stack and the package.

```
net-stack  ->  nic-driver  ->  the package  ->  the card
```

It does this already for others. On the Pi 2 the wired network is another service's, `dwc2`, and on every board the WiFi radios are. They all answer the
same four short questions, and a package would answer them too:

| Question | Answer |
|---|---|
| `0x10` | the card's address, and whether a cable is in |
| `0x11` and a frame | whether it was sent |
| `0x12` | one frame that has arrived, or none |
| `0x13` | up to eight of them |

So the network stack, `net`, and the choice between cable and WiFi do not change.

**How `nic-driver` finds the package.** It asks the supervisor, which knows who was given the card, and gets the package's name and a capability to send to
it. When the package dies, it asks again. The kernel does not change, and `nic-driver` gets no new privilege.

## 3. What a driver's author writes

Not the questions. A module of `gs::driver` answers them, and the author fills in what a card can do:

```
gs::driver::net::serve(&ctx, card)     // card: address(), link(), send(frame), receive(into)
```

`godspeed new driver mycard --pci 8086:10ea --class 020000` would start with that shape.

## 4. What the operator is asked

A network card's driver sees all that the machine sends and receives, and could change it. That is a question of its own at install, as typing is for a
keyboard's driver, and `yes` on the command line does not answer it:

> godspeed/e1000e also drives the network card: it sees everything this machine sends and receives, and could change it. Encrypted
> connections stay private. Let it?

A card with a DMA arena is asked about that too, as now.

## 5. The other way, and why not

The network stack could ask the package itself, which saves passing each frame through one more program.

| | Behind `nic-driver` | Asked directly |
|---|---|---|
| Programs that change | `nic-driver`, the supervisor | `net-stack`, `net`, `net speed`, `chaos` and `ask` too: each names `nic-driver` |
| WiFi beside the cable | works as now | lost: `nic-driver` is what chooses between them, and it would be stopped |
| A frame that makes no sense | refused in one place, as now | checked by the network stack as well |
| Cost of a frame | one more copy each way | none |

**The cost is not measured.** The first step is to measure it in QEMU, with the card QEMU has, driven both ways. If it is too much for a gigabit card, the
answer is to pass more frames at once, not to go round.

## 6. Order of work

1. The supervisor's answer, and `nic-driver` asking it.
2. `gs::driver::net`, and a small package for QEMU's card that proves the path in a test.
3. The install question.
4. The cost, measured.
5. The driver for the X201's card (Intel 82577LM), written from the public documents.

## 7. What it does not do

- Two network cards at once.
- A package as a WiFi radio. The way is the same, and the questions about networks and passwords come on top.
