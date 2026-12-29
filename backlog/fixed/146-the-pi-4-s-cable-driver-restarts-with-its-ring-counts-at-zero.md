# 146. The Pi 4's cable driver restarts with its ring counts at zero, and the controller does not

**Status: CLOSED (2026-12-24): fixed and carded on the Pi 4.** QEMU has no GENET, so the board is the only check of it.

## Evidence (Pi 4, 2026-12-24, image `11b2de1b`)

The first `net speed` after `chaos max-carnage all-services 10`, by cable, about 15 s after the last restart of
`nic-driver`:

| | before chaos | after |
|---|---|---|
| connecting | 73 ms | 3937 ms |
| latency, the best of 5 | 60 ms | 1401 ms |
| download | 7.1 MiB/s | 2.4 MiB/s |
| segments that came again | none | 13,438 |

The driver's own counters say why. After the restart:

- **Receive:** the controller's index stood at `0x49d5` and the driver's at `0x37`, so the driver had about 18,900 old
  descriptors to walk before a new frame was read when it arrived. The two met about 35 s after the restart, during the
  download, and from there it ran at full speed.
- **Transmit:** the driver's index stood at 1 and the controller's at `0x69f3`. The controller took the difference as
  work: `tx_pkt` read `0x9a3b` when the driver had queued `0x42e`, 38,413 frames nobody asked for, and exactly
  `0x10000 - 0x69f3`.

## Why

`init_rx_ring` and `init_tx_ring` wrote 0 to both indices of each ring. One of each pair is the controller's own, and it
keeps its count whatever is written. At a cold boot that count is 0, so it only shows after a restart. U-Boot's driver
for this controller has the rule in a comment: "cannot init RDMA_PROD_INDEX to 0, so align RDMA_CONS_INDEX on it
instead", and the same for transmit. It was so from the first version of this driver, and is not from `backlog/fixed/142`.

## Fixed (2026-12-24)

- Our index of each ring is set to the controller's, so a ring starts empty wherever its count stands, and the ring's
  position is that of the descriptor the index names.
- Both DMA engines are stopped first, so the count cannot move while it is read. They were still running for the
  instance that died.
- `transmit` reads its index from the register, as `receive` does. A second copy, which started at 0, is gone.
- One line at bring-up says where each ring starts.

## The card (Pi 4, 2026-12-24, the fix on image `11b2de1b`)

`chaos max-carnage all-services 10` (80 kills, no kernel panic), then `net speed` 6 s after the prompt came back:

| | before chaos | after | once more |
|---|---|---|---|
| connecting | 73 ms | 193 ms | 176 ms |
| latency, the best of 5 | 42 ms | 40 ms | 60 ms |
| download | 7.6 MiB/s | 9.7 MiB/s | 8.2 MiB/s |
| upload | 2.0 MiB/s | 2.2 MiB/s | 1.8 MiB/s |
| segments that came again | 0 | 0 | 0 |

`nic-driver` was restarted six times and started level each time, the last at receive `0x5deb` of `0x5deb` and transmit
`0x2a13` of `0x2a13`. The controller then sent what the driver queued and no more: `0x99` frames for `0x99`.
