# 226. No file larger than about 116 MB can be made

**Status: OPEN - found 2026-12-30 by `generate` (`backlog/225`), confirmed on the ThinkPad X201.**

    gsh> generate 130MiB to /gen-2.bin
    fs: request op 24 answered FS_ERR (20 byte reply) - no device I/O error was seen
    generate: bitmap write failed - 0 of 136314880 bytes were accepted for /gen-2.bin

The disk had 457,647 MiB free.

## Why

`fs` takes the space of a whole file when it is created, in one transaction with its directory entry. A transaction stages at most 56 blocks (`TXN_CAP`), and one block of the free-space map stands for
4,096 blocks, which hold 2 MB of a file. So at about 116 MB the transaction is full. Replacing a file takes the new space and gives back the old in the same transaction, so there the two share the
56; deleting gives back in one too. This was written nowhere, and the largest file any test made was smaller.

A file with too little room fails in the same way and with the same wrong reason: the map is marked before anything has counted whether there is enough.

## What was done (2026-12-30)

`docs/persistence.md` 6.12 has the design. In short:

1. `fs` first works out where a file would go and marks nothing, so too little room is "no space" and is known before anything has changed.
2. The space of a file larger than about 32 MB is marked straight on the disk, outside the transaction: before the one that names the file commits, and after the one that takes the name away has. A cut in between
   leaves blocks that belong to nothing, and `drives check` gives them back. The first plan was to do it in several transactions; this is fewer writes and one rule.
3. A smaller file goes on as it did, in one transaction.

Found on the way and mended: an empty file's one block was never written, so `drives check` called the file damaged; and after an abandoned change `fs` could take the free count for saved when it was not.

In QEMU (`osdev test generate`, 71 checks): 200 MiB made and good, replaced by 150 MiB, deleted; it took the 412,826 blocks it needs and every one came back. `osdev test fs-tear-large` cuts the power at every write of
making, replacing, copying and deleting, in a build where every file is marked the way a large one is.

On the ThinkPad X201's own disk: 4 GiB made in 140 s, 29.1 MiB/s; checked, every byte good, about 36 MiB/s; deleted, and 4128 MiB came back, which is the file and its checksums. 300 MiB replaced by 200 MiB
and good. `drives check` after it all: 0 bad, nothing to repair.

## Done when

A file of several GiB is made, checked, replaced and deleted on a real disk, and the free space afterwards is what it was before. Killing `fs` in the middle of the reserving and of the giving back leaves a
volume that `drives check` finds sound.
