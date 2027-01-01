# 273. X201: the card reader does not show itself

**Status: OPEN - 2027-01-01.** Part of `backlog/178`.

`hardware` lists no card reader. ThinkWiki gives the X201 a Ricoh one (`1180:e822`, a standard SD host controller) on PCI. Nothing of that ID is there.

What the laptop says of its PCI bridges (`hardware <bridge> debug`):

| Bridge | Buses | Link | Behind it |
|---|---|---|---|
| `00:1c.0` | 0d | none (link status `0x1001`: width 0) | nothing answers |
| `00:1c.3` | 05 to 0c | none | nothing; it can tell of a card put in, so it is most likely the ExpressCard slot |
| `00:1c.4` | 02 | up | the WiFi card |

On an X220 the reader is `0d:00.0`. So the place for it is here and the chip is not answering: switched off in the firmware's set-up, or asleep until a card is in the slot.

## To find out, at the laptop

1. F1 as it starts, Security, I/O Port Access: whether the memory card slot is enabled.
2. The machine started with a card in the slot, and `hardware pci` read again.

If it then appears, the driver is a small one: `block-driver` has one for this kind of controller on the Pi 2 (`sdhci.rs`), and the public specification is the same.
