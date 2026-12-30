# 196. X201: a capability cannot be sent without waiting, and a request through one finds its answer by a byte

**Status: OPEN - found 2026-12-30 by a security review of `backlog/191`. Both need a kernel change, which is for the operator to decide.**

Two gaps in what the kernel offers, met while giving a USB driver a capability to its device. Neither is new; the USB work is where they were noticed.

## 1. Sending a capability waits for room, with no bound

`send` has a form that does not wait (`try_send`). Sending a capability (`gs::ipc::send_granting`) has none. So `ehci`, giving a driver its device, and the
supervisor, telling `ehci` who the driver is, first send the same message without the capability and go on only if that was taken.

That does not reserve a place. If the first message takes the last one, the second waits until the receiver takes something. A driver that never receives, with
a helper that has filled its queue to one short, could hold `ehci`, and with it the keyboards on that controller. It ends when the driver is
stopped or uninstalled, because a sender waiting on a dead endpoint is woken. It takes two installed packages working together.

**The way:** a flag on the send that carries a capability, to answer `QueueFull` instead of waiting. The kernel already has both halves.

## 2. An answer through a resource's capability is matched by one byte

A request through a capability to a file, a socket or now a USB device is a send and then a receive. The answer is known by a tag of one byte the asker chose,
which counts up. Whoever may send to the asker can send it a message that looks like the answer. An ordinary `call` has no such gap: the kernel numbers it
and keeps its answer apart (CLAUDE.md 8.2).

It also does not wake the asker when the service dies, so the asker waits out its bound.

**The way:** `Call` through such a capability, badged as `ResourceInvoke` badges it. Then all three users lose the tag, the held messages and the wait.

## What each touches

The IPC path, so a benchmark before and after (CLAUDE.md 21), and the Lean model's send and call steps.
