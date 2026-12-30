# 222. A late answer from the network driver is taken for the answer to something else

**Status: OPEN - found 2026-12-30 on the Raspberry Pi 2.**

A download broke off after 1.7 MiB. `net-stack` had logged that the link's address had changed, to `ea:05` and the first four bytes of its own. `ea 05`
is 1514, low byte first: the length of a full frame. It had read a batch of received frames as the answer to "what is your address?".

It then did what a changed link asks for: dropped the address and began again with DHCP, under an address that is not the card's. The
connection was lost, and nothing could reach the machine for 35 s, until the next check put it right.

## Why

`net-stack` asks `nic-driver` two ways, `nic_req` and `nic_drain_ms`, and both take the next message without a reply capability as the answer. An
ask for frames that ran out of time is still answered, later. If the next question is already waiting, that is its answer. `nic_status_req` empties the queue
first, which does not help with one that has not come yet. The Pi 2 meets it because its disk and its network share one USB controller, and `fs` had
just been held up for 0.74 s.

The kernel already ties a reply to its question (CLAUDE.md 8.2): `Call` waits for the reply to that call, and one that comes after is
refused. `nic_req_inner` records that `Call` stopped the Pi 2's network once, for a reason never found. That was before a reply carried its call's number.

## What to do

1. Make it happen on purpose, in QEMU: a driver that answers one ask for frames later than `net-stack` waits.
2. Ask with `Call` on both paths, and try the Pi 2 first, since that is where it failed.
3. If it fails there again, find out why.

A check that an answer looks like an address is not the fix: it would leave every other question open to the same mistake.
