/-
  MISCIS/Capabilities.lean - C, the capability responsibility: every way the kernel changes who holds what.

  `Step s s'` means "the kernel can go from state s to state s' in one step". Each constructor (one `|` line)
  is one kind of step, named for the system call or kernel action it models, with the conditions the kernel
  checks before taking it. The arguments a constructor takes (which task, which slot, which name) are chosen by
  an ADVERSARY: any task may make any call with any arguments at any time. That is the threat model of the
  discovery report (section 3 of docs/threat-model.md): nothing assumes userspace is correct.

  WHERE THE KERNEL HAS A CHOICE the proofs do not depend on (which free slot `insert` takes, the exact
  generation an ending resource gets), the step takes it as an argument constrained the way the code constrains
  it. The model then allows MORE behaviours than the kernel has, never fewer, so a safety property proved for
  the model holds for every behaviour the kernel can actually produce.

  ATOMICITY. Each step is one indivisible change. The kernel takes each of these under its locks
  (`capability/table.rs` GLOBAL_RESOURCES, the per-task table having one writer); the places where the code
  splits a check from its use are listed in docs/assumptions.md, and none of them is a capability-table step.
-/
import MISCIS.State

namespace MISCIS
open Rights

/-- SEC-7, `capability/delegated.rs:125-140` (`narrow_embedded_for_receiver`): a delegated capability (a file,
a socket) arrives WITHOUT GRANT, so only its owner decides who else gets one. Every other capability arrives
unchanged. -/
def narrowRecv (c : Cap) : Cap :=
  if isDelegated c.rid then { c with rights := Rights.without c.rights GRANT } else c

/-- The copy `Call` sends: its reply cap with ONCE added (`do_call`, `numbered.rights | Rights::ONCE`). `false` is
an ordinary `SendWithCap`. The kernel also stamps the copy with the call's number (`Capability::call`), which this
model abstracts: the reply side models the number (`MISCIS/ReplyTag.lean`), and Creusot proves the kernel's
narrowing and copying keep it (`narrow_for_grant`, `without_grant`, `derived`). -/
def onceIf (once : Bool) (c : Cap) : Cap :=
  { c with rights := if once then c.rights ||| ONCE else c.rights }

/-- What an installed capability becomes in the child (`narrow_installed`, `capability/delegated.rs`, backlog/fixed/122):
without GRANT, unless the spawn asks for grantable peers (`SPAWN_FLAG_PEERS_GRANT`), and a delegated one without
GRANT either way (SEC-7). The flag is not modelled, so either form is allowed. -/
def InstallCopy (c0 c : Cap) : Prop :=
  c = narrowRecv c0 ∨ c = { c0 with rights := Rights.without c0.rights GRANT }

/-! ## What a spawn may put in a child's table

`spawn_service_with_image`, `task/mod.rs:1492-2548`. The child's table is not chosen freely: each capability in
it must come from one of these rules. The kernel fills the table in a fixed order; the model accepts ANY table
whose every entry follows a rule, which includes the kernel's. -/

/-- One capability a spawn may give the child. `s`: the state before; `t`: the spawner; `e`, `g`: the child's new
endpoint and its generation; `P`: the privileges the request names. -/
def ChildEntry (s : State) (t : TaskId) (e : ResId) (g : Nat) (P : List ResId) (c : Cap) : Prop :=
  -- every task: LOG_WRITE (`task/mod.rs:1592`)
  c = ⟨LOG_WRITE, WRITE, 0⟩ ∨
  -- its own endpoint: receive, and send to itself (`task/mod.rs:1697-1706`)
  c = ⟨e, RECV, g⟩ ∨ c = ⟨e, SEND ||| GRANT, g⟩ ∨
  -- DEVICE_POWER, by the device class it is granted, with no capability presented (`task/mod.rs:1924-1936`)
  c = ⟨DEVICE_POWER, WRITE, 0⟩ ∨
  -- DEVICE_PORT, the same, for a device reached through I/O ports (`DevicePort`, syscall 59)
  c = ⟨DEVICE_PORT, WRITE, 0⟩ ∨
  -- a privilege the request names (each checked below against what the spawner holds with GRANT)
  (∃ p ∈ P, c = ⟨p, privRight p, 0⟩) ∨
  -- an "install": a copy of a capability the spawner holds with GRANT and without ONCE
  -- (`syscall/dispatch.rs` SpawnImage installs; CLAUDE.md 8.2 note 2026-11-02), narrowed as it arrives
  -- (`narrow_installed`, `capability/delegated.rs`, backlog/fixed/122)
  (∃ i c0, Valid s t i GRANT c0 ∧ ¬ Rights.has c0.rights ONCE ∧ InstallCopy c0 c) ∨
  -- a send peer named in the request, resolved through the directory at the generation it has now, with or
  -- without GRANT (`task/mod.rs:2005-2035`). NOT checked against anything the spawner holds: discovery report
  -- section 12; the authority comes from holding IMAGE_SPAWN.
  (∃ n r rec, s.dir n = some r ∧ s.res r = some rec ∧
     (c = ⟨r, SEND, rec.gen⟩ ∨ c = ⟨r, SEND ||| GRANT, rec.gen⟩))

/-- The privileges a spawn request may name: those the supervisor can delegate, or the console read
(`privileges_caller_lacks`, `task/mod.rs:1070-1094`; the console flag, `syscall/dispatch.rs:1097-1102`), each only
if the spawner holds it with GRANT. -/
def PrivsOK (s : State) (t : TaskId) (P : List ResId) : Prop :=
  ∀ p ∈ P, (p ∈ delegatable ∨ p = CONSOLE_READ) ∧ Holds s t p GRANT

/-- The supervisor's table, from the kernel's catalogue (`service_privileges`, `task/mod.rs:1146-1215`;
`task/mod.rs:1838-1848`): the authority no spawner gave it. -/
def SupEntry (e : ResId) (g : Nat) (c : Cap) : Prop :=
  c = ⟨LOG_WRITE, WRITE, 0⟩ ∨ c = ⟨SPAWN, WRITE, 0⟩ ∨ c = ⟨IMAGE_SPAWN, WRITE, 0⟩ ∨
  c = ⟨INTROSPECT, READ, 0⟩ ∨ c = ⟨SERVICE_CONTROL, WRITE, 0⟩ ∨ c = ⟨ACQUIRE_ANY, WRITE, 0⟩ ∨
  c = ⟨e, RECV, g⟩ ∨ c = ⟨e, SEND ||| GRANT, g⟩ ∨
  -- GRANT-only: it may pass these on and may not use them (`SUPERVISOR_DELEGATABLE`, and the console read)
  (∃ p, (p ∈ delegatable ∨ p = CONSOLE_READ) ∧ c = ⟨p, GRANT, 0⟩)

/-- Is endpoint id `e` free to be given to a new task: never registered, or ended (Dead) and owned by no live
task (the free list, `ipc/mod.rs:43-107`). -/
def EpFree (s : State) (e : ResId) : Prop :=
  isEndpoint e ∧ (s.res e = none ∨ ∃ rec, s.res e = some rec ∧ rec.live = .dead) ∧
  ∀ v, (s.tasks v).live = true → (s.tasks v).ep ≠ some e

/-! ## Death

`kill_task_by_slot`, `task/scheduler.rs:2993-3263`, as it touches capability state: the task's endpoint record
ends (Dead, at a generation above its own taken from the counter, `ended_generation`,
`capability/table.rs:278`), the delegated resources it owns end too (`release_owner`,
`capability/delegated.rs:224`), its names leave the directory (`ipc/names.rs`), and the task is gone. -/

/-- The resource table after `t` dies, given the ending generation `ge` of its endpoint and `dg r` of each
delegated resource it owned. -/
def killRes (s : State) (t : TaskId) (ge : Nat) (dg : ResId → Nat) : ResId → Option Rec :=
  fun r =>
    match (s.tasks t).ep with
    | none => s.res r
    | some e =>
      -- `mark_dead_resource` changes a REGISTERED record and does nothing to an absent one
      if r = e then (s.res r).map (fun _ => ⟨ge, .dead⟩)
      else if s.owner r = some e then (s.res r).map (fun _ => ⟨dg r, .dead⟩)
      else s.res r

def killState (s : State) (t : TaskId) (ge c' : Nat) (dg : ResId → Nat) : State :=
  { tasks   := upd s.tasks t Task.empty
    res     := killRes s t ge dg
    counter := c'
    dir     := fun n => if (s.tasks t).ep.isSome ∧ s.dir n = (s.tasks t).ep then none else s.dir n
    owner   := fun r => if (s.tasks t).ep.isSome ∧ s.owner r = (s.tasks t).ep then none else s.owner r }

/-- The conditions on the generations a death takes: each ending record moves strictly up, the counter only
moves up, the endpoint's ending generation is one the counter has issued, and nothing reaches 2^32 (the kernel
panics first, `capability/generation.rs:35`, and a panicked kernel takes no more steps). -/
def KillGens (s : State) (t : TaskId) (ge c' : Nat) (dg : ResId → Nat) : Prop :=
  s.counter ≤ c' ∧ c' ≤ GEN_LIMIT ∧
  (∀ e, (s.tasks t).ep = some e → ∀ rec, s.res e = some rec → rec.gen < ge ∧ ge < c') ∧
  (∀ e r, (s.tasks t).ep = some e → s.owner r = some e → ∀ rec, s.res r = some rec →
     rec.gen < dg r ∧ dg r < GEN_LIMIT)

/-! ## The steps -/

inductive Step : State → State → Prop where
  /-- Every REFUSED call (each leaves the capability state as it was), and every step of the other five
  responsibilities that does not touch capability state. Which steps those are is obligation AUX-1, not yet
  discharged: docs/limitations.md. -/
  | refuse (s : State) : Step s s

  /-- `DeriveCap` (29), `syscall/dispatch.rs:1496`: copy a capability held with GRANT, not ONCE, into a free
  slot, adding ONCE if asked. -/
  | derive (s : State) (t : TaskId) (i j : Slot) (c : Cap) (once : Bool) :
      Valid s t i GRANT c → ¬ Rights.has c.rights ONCE → (s.tasks t).caps j = none →
      Step s (s.setCap t j (some { c with rights := if once then c.rights ||| ONCE else c.rights }))

  /-- `RemoveCap` (15): a task empties one of its own slots. -/
  | remove (s : State) (t : TaskId) (i : Slot) :
      (s.tasks t).live = true → Step s (s.setCap t i none)

  /-- An accepted send on a ONCE capability spends it: only ONCE is left, the slot stays occupied
  (`spend_once`, `capability/table.rs:42`). The message itself is IPC's (not yet modelled). -/
  | spendOnce (s : State) (t : TaskId) (k : Slot) (e : Cap) :
      Valid s t k SEND e → Rights.has e.rights ONCE →
      Step s (s.setCap t k (some { e with rights := ONCE }))

  /-- `SendWithCap` (11), and the reply capability of `Call`/`ResourceInvoke`: a capability held with GRANT
  MOVES to the task that owns the target endpoint, narrowed by SEC-7. Modelled as one step from the sender's
  table to the receiver's (the queue between them is IPC's): docs/assumptions.md. `once` is `Call`'s: the copy
  that travels is one-shot (`onceIf`). -/
  | transfer (s : State) (t u : TaskId) (k i j : Slot) (e g : Cap) (once : Bool) :
      Valid s t k SEND e → Valid s t i GRANT g → i ≠ k →
      (s.tasks u).live = true → (s.tasks u).ep = some e.rid →
      ((s.setCap t i none).tasks u).caps j = none →
      Step s ((s.setCap t i none).setCap u j (some (narrowRecv (onceIf once g))))

  /-- The same transfer, when the receiver cannot take it (its pending list or table is full): the capability
  leaves the sender and is dropped, said in the log (`install_received_caps`, `syscall/dispatch.rs:420-440`). -/
  | transferDrop (s : State) (t : TaskId) (k i : Slot) (e g : Cap) :
      Valid s t k SEND e → Valid s t i GRANT g → i ≠ k →
      Step s (s.setCap t i none)

  /-- `AcquireSendCap` (10), `syscall/dispatch.rs:1399-1480`: a SEND capability to a named endpoint, at the
  generation the name pointed to, if the name was declared at spawn or the caller holds ACQUIRE_ANY. GRANT is
  added only for an ACQUIRE_ANY holder that asks (SEC-6). -/
  | acquire (s : State) (t : TaskId) (j : Slot) (n : Name) (r : ResId) (rec : Rec) (m : Rights) :
      (s.tasks t).live = true →
      (n ∈ (s.tasks t).peers ∨ Holds s t ACQUIRE_ANY WRITE) →
      s.dir n = some r → s.res r = some rec →
      (m = SEND ∨ (m = SEND ||| GRANT ∧ Holds s t ACQUIRE_ANY WRITE)) →
      (s.tasks t).caps j = none →
      Step s (s.setCap t j (some ⟨r, m, rec.gen⟩))

  /-- `ResourceMint` (30), `syscall/dispatch.rs:1852-1905` and `delegated::allocate_for`: a holder of
  RESOURCE_MINT with an endpoint takes a free id in the delegated band, registers it Alive (at 0 the first time,
  one above its last generation on reuse), owns it, and receives a capability masked to READ|WRITE|GRANT. -/
  | resourceMint (s : State) (t : TaskId) (j : Slot) (e r : ResId) (m : Rights) (g : Nat) :
      (s.tasks t).live = true → Holds s t RESOURCE_MINT WRITE → (s.tasks t).ep = some e →
      isDelegated r → s.owner r = none →
      ((s.res r = none ∧ g = 0) ∨ (∃ rec, s.res r = some rec ∧ g = rec.gen + 1)) →
      g < GEN_LIMIT →
      (s.tasks t).caps j = none →
      Step s { (s.setRes r ⟨g, .alive⟩).setCap t j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩) with
               owner := upd s.owner r (some e) }

  /-- `ResourceRevoke` (32), `delegated::revoke_owned`: the owner of a delegated resource ends it (Revoked, at a
  generation taken from the counter and above its own, `ended_generation`) and frees its band slot. -/
  | resourceRevoke (s : State) (t : TaskId) (e r : ResId) (rec : Rec) :
      (s.tasks t).live = true → (s.tasks t).ep = some e → s.owner r = some e →
      s.res r = some rec → rec.live = .alive →
      s.counter < GEN_LIMIT → rec.gen + 1 < GEN_LIMIT →
      Step s { s.setRes r ⟨max (rec.gen + 1) s.counter, .revoked⟩ with
               counter := s.counter + 1, owner := upd s.owner r none }

  /-- A task dies: by `Kill` (8, a SERVICE_CONTROL holder), by `Exit` (57), or by a fault. The model does not
  require the gate: ANY live task may die at ANY step, which is the strongest assumption about faults. -/
  | kill (s : State) (t : TaskId) (ge c' : Nat) (dg : ResId → Nat) :
      (s.tasks t).live = true → KillGens s t ge c' dg →
      Step s (killState s t ge c' dg)

  /-- `SpawnImage` (52), `syscall/dispatch.rs:961-1281` then `spawn_from_image`: the caller presents SPAWN with
  WRITE and holds IMAGE_SPAWN; a dead slot `u` becomes a live task named `nm` (never the supervisor's name) with
  a fresh endpoint at the counter's next generation, a table every entry of which follows `ChildEntry`, and the
  spawner receives SEND|GRANT to the child's endpoint. -/
  | spawn (s : State) (t u : TaskId) (i j : Slot) (sc : Cap) (e : ResId) (nm : Name) (peers : List Name)
      (P : List ResId) (ct : Slot → Option Cap) :
      Valid s t i WRITE sc → sc.rid = SPAWN → Holds s t IMAGE_SPAWN WRITE →
      (s.tasks u).live = false → u ≠ t →
      EpFree s e → s.counter + 1 < GEN_LIMIT → nm ≠ SUPERVISOR_NAME →
      PrivsOK s t P → (∀ k c, ct k = some c → ChildEntry s t e s.counter P c) →
      (s.tasks t).caps j = none →
      Step s { tasks   := upd (upd s.tasks u ⟨true, false, ct, peers, some e⟩) t
                            { s.tasks t with caps := upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) }
               res     := upd s.res e (some ⟨s.counter, .alive⟩)
               counter := s.counter + 1
               dir     := upd s.dir nm (some e)
               owner   := s.owner }

  /-- The kernel creates the supervisor: at boot (`spawn_supervisor`, `task/mod.rs:2571`) and after its death
  (`poll_supervisor_respawn`, `task/mod.rs:2646`). Only when no supervisor is alive; its table is the
  catalogue's. -/
  | supervisor (s : State) (u : TaskId) (e : ResId) (ct : Slot → Option Cap) :
      (∀ v, (s.tasks v).live = true → (s.tasks v).isSup = false) →
      (s.tasks u).live = false → EpFree s e → s.counter + 1 < GEN_LIMIT →
      (∀ k c, ct k = some c → SupEntry e s.counter c) →
      Step s { tasks   := upd s.tasks u ⟨true, true, ct, [], some e⟩
               res     := upd s.res e (some ⟨s.counter, .alive⟩)
               counter := s.counter + 1
               dir     := upd s.dir SUPERVISOR_NAME (some e)
               owner   := s.owner }

/-- `Star Step s s'`: s' is reached from s in zero or more steps. -/
inductive Star : State → State → Prop where
  | refl (s : State) : Star s s
  | tail {s s' s'' : State} : Star s s' → Step s' s'' → Star s s''

/-- Joining two runs end to end. -/
theorem Star.tail_trans {s s' s'' : State} (h1 : Star s s') (h2 : Star s' s'') : Star s s'' := by
  induction h2 with
  | refl => exact h1
  | tail _ hstep ih => exact Star.tail ih hstep

/-- A state the kernel can actually be in: reached from boot. -/
def Reachable (s : State) : Prop := Star init s

end MISCIS
