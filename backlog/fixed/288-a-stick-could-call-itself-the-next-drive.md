# 288. A stick could call itself the next drive in use

**Status: CLOSED 2027-01-01** (`023ae29e`) - found the same day by an automated review of `e4bb3dcb`, the first version with the mark.

`/system` is on the drive in use, and with it the record of whose packages this machine trusts. So which drive that is has to be the operator's choice.

## The two faults

- **At the start.** `drives use` marks the chosen drive "in use from the next start", and a start made whichever single drive had that mark the one in use. Anybody can write the mark on a stick. Left in the machine over a restart, it took the place of the machine's own drive.
- **When `block-driver` starts again.** `fs` looked for the mark where the drive had been, and any drive in use in some machine has it. Another drive put in that place in the meantime was taken for the first, with the first one's files still open.

## The fix

Each volume has a number of its own, in the superblock after its sum, where there were zeros. Formatting gives it one, and an older volume is given one when it is next in use. Nothing is formatted again for it.

- `drives use` has the drive in use name the one that is to follow it. At the start the mark counts only on the drive that is named. Any other is left as it is, and the log says so.
- With no drive in use, as when the power went while one took over from another, a drive that was in use may still name it. Otherwise none is in use, and that is said.
- After a restart of `block-driver` the drive must have the same number.

## Shown

- In QEMU (`osdev test drives`): a drive that calls itself next is not believed and it is said, the one in use stays, and not a byte of the other is changed.
- On the X201: its drive, formatted by an older version, came up in use with everything on it, and again after `block-driver` was restarted under it.

## What it does not cover

- A copy of the whole drive, block by block, has its number too. Both are then marked, none is in use, and it is said (`docs/drives.md`).
- A stick that is marked as in use already can still do that much: with two marked, none is in use until `drives use` chooses. The machine asks, and trusts neither.
- The number comes from the processor's count of ticks. It is not a secret, only one that whoever prepares a stick elsewhere does not know.
- Exchanging a drive while `block-driver` restarts is not tested. QEMU is not asked to do it, and no board has been.
