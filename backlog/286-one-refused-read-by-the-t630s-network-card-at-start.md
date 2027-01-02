# 286. T630: the network card makes one read that the IOMMU refuses, at each start

**Status: OPEN.** 2027-01-01. Nothing fails that is known of: the card works, and the read was refused, which is what the IOMMU is for.

```
iommu faults: ... other=1 (dev=0x100 0x94000) overflow=0 code=0x2
```

- Device `0x100` is 01:00.0, the RTL8168. Seen at two starts on 2027-01-01, each time one read, and at the same address. That it is the same one says it is not chance.
- The same again at a third start, 2027-01-01 23:14, after the machine had been without power for two hours: nothing was left over from the run before.
- `0x94000` is in the first MiB, and no arena is there.
- **A guess, not checked:** both starts were over the network, so the firmware had just used this card, and may have left it with an address of its own that it reads once more when the driver starts it.
- To tell: start the T630 from a USB stick, where the firmware does not use the card. If the line says `other=0`, that was it.
- An installed package on the same card made one refused read too (`docs/developer-services-design.md`), which was never explained, and may be this.
