# MISCIS-Lean

A mathematical model of MISCIS, the six responsibilities of the GodspeedOS kernel (`CLAUDE.md` 4.3), written in
[Lean 4](https://lean-lang.org/), with machine-checked proofs of what the kernel guarantees, and explicit records
of what it does not.

**Lean is not part of GodspeedOS.** Nothing here is built into an image, no GodspeedOS build reads this folder,
and the operating system builds and runs without Lean installed. The proofs live beside the code they describe so
that a kernel change and the model's update can be one pull request.

## Status

| Phase | State |
|---|---|
| 1. Discovery | done: [`docs/discovery.md`](docs/discovery.md), reviewed 2026-12-06 |
| 2. Foundations | done: the capability state, every capability step, boot |
| 3. Capabilities (first milestone) | done, machine-checked: see below |
| 4. IPC | done for queues and waits, and for which message a `Call` returns (IPC-L5), machine-checked: see below (order is not modelled) |
| 5-7 | not started |

**What is machine-checked** (all at GodspeedOS `d30c6dc7`, every theorem resting only on Lean's three standard
axioms):

- an invariant of eight parts holds in **every state the kernel can reach from boot**, over every capability
  operation an adversarial userspace can perform (`inv_reachable`);
- a stale capability (one whose resource has moved on) **never authorises anything again**, whatever happens
  next, including the id being freed and reused (`stale_never_valid`, `ended_never_valid`);
- **only the supervisor ever holds IMAGE_SPAWN**, the authority to start arbitrary code (`only_supervisor_holds_image_spawn`);
- at most one live supervisor (`at_most_one_supervisor`);
- the stable gate resources never change, which is what makes the kernel's generation-free privilege check sound
  (`stable_fixed`);
- rights never widen on a copy, a transfer or a mint (`derive_sub`, `narrowRecv_sub`, `resourceMint_sub`).

And for IPC (Phase 4, a separate model; every theorem rests on `ipcInv_reachable`):

- no queue ever holds more than sixteen messages (`queue_bounded`);
- a task blocked sending is never orphaned: its message is held, on a live endpoint whose queue is full
  (`blocked_sender_not_orphaned`);
- nothing ever waits on a dead endpoint, whether sending to it, receiving on it or awaiting its reply
  (`no_wait_on_dead`);
- no receiver sleeps beside a message (`no_lost_wakeup`);
- re-registering an endpoint id never finds a blocked sender on it (`reregister_finds_no_sender`).

And for the reply side of `Call` (IPC-L5, `MISCIS/Reply.lean`, a third model; both rest on `rInv_reachable`):

- a `Call` that returns hands back a message sent by the **incarnation it called**: never another endpoint's,
  never a dead predecessor's on a reused id (`call_returns_called_incarnation`);
- `ReplyDead` is never premature: once it applies, nothing from that incarnation ever reaches the caller
  (`replyDead_final`).

And one thing that is **not** true, shown by reachable runs in `Tests/Reply.lean`: a `Call` does not always return
its own answer. The kernel matches a reply by who sent it, not by the reply cap it came on, so a late reply to an
earlier, timed-out call, or an ordinary message from the target, is returned instead; and a reply sent by a worker
the reply cap was moved to is never returned at all. `docs/discovery.md` (status, 2026-12-07) has both.

**What that does not mean.** These are facts about the MODEL. That the model matches the Rust is established by
source review and traceability (every definition names the code it models), not by a tool. Capabilities and IPC
are modelled, each on its own; the other four are not yet, and joining the two is open (AUX-1). [`docs/limitations.md`](docs/limitations.md) is the full
list, and [`docs/proof-register.md`](docs/proof-register.md) tracks every obligation from the discovery report.

## Reading it

Start with [`docs/mathematical-model.md`](docs/mathematical-model.md): it explains the model and each proof in
plain English, with the mathematics introduced as it is needed. Then the files, in this order:

| File | What it is |
|---|---|
| `MISCIS/Basic.lean` | the vocabulary: bounds, rights, capabilities, resource records, the stable ids |
| `MISCIS/State.lean` | the kernel's capability state, the two checks it makes (`Valid`, `Holds`), boot |
| `MISCIS/Capabilities.lean` | every step that changes who holds what (`Step`), and reachability |
| `MISCIS/Proofs/Capabilities.lean` | the invariant, its proof for every step, and the milestone theorems |
| `MISCIS/IPC.lean` | endpoints, their queues and the tasks waiting on them (`IpcStep`) |
| `MISCIS/Proofs/IPC.lean` | the IPC invariant, its proof for every step, and the IPC theorems |
| `MISCIS/Reply.lean` | the reply side of `Call`: generations, stamps, and which message a call returns (`RStep`) |
| `MISCIS/Proofs/Reply.lean` | its invariant, and the two reply theorems |
| `Tests.lean`, `Tests/IPC.lean`, `Tests/Reply.lean` | non-vacuity: interesting states are reachable, and each invariant can fail |
| `Audit.lean` | which axioms each theorem rests on |

## Running it

Lean is installed with [elan](https://github.com/leanprover/elan); `lean-toolchain` pins the exact version
(4.36.0), so `elan` fetches it on first use. There are no other dependencies.

```bash
bash verification/miscis-lean/scripts/check.sh
```

builds everything, refuses any `sorry`, `admit` or declared `axiom`, and refuses a theorem that rests on any axiom
beyond the three standard ones. CI runs the same script (`.github/workflows/verify-miscis.yml`).

On Windows it runs in WSL, beside Kani and Creusot (`verification/README.md`).
