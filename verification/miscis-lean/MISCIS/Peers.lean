/-
  MISCIS/Peers.lean - who can send to whom (CAP-L12, backlog/fixed/122).

  `MISCIS/Grants.lean` answers "who can ever hold a privilege?" from the pinned grants. This file asks the same of
  an endpoint: who can ever hold a capability to `block-driver`'s? The answer cannot be a fixed list, because an
  endpoint capability can MOVE: every task holds SEND|GRANT to its own endpoint (that is how a reply capability is
  made), the supervisor receives SEND|GRANT to every child it spawns, and an ACQUIRE_ANY holder may ask the
  directory for one. Whoever holds one with GRANT may hand it to any task it can send to. So the honest statement is
  about provenance: a task holds a live capability to an endpoint because of what it was spawned as, or because
  another task that held it with GRANT gave it one.

  A `PState` is the kernel's capability state with four ghosts beside it, none of which a step reads:
  - `row`: the spawn row each task came from (as in `GState`);
  - `cmd`: whether it was started by the supervisor's SPAWN command, whose caller chooses its peers (never
    `supervisor`; how a shell pipe is wired);
  - `nm`: the name each endpoint was last spawned under, so a capability to it can be read as "to `fs`";
  - `obtained`: what each task came to hold at runtime that its spawn does not explain (`Justified`), keyed by
    endpoint, generation and whether with GRANT.

  `PStep` is a kernel step (`pstep_gstep`: each is a `GStep`, so a `Step`), with the assumption about the supervisor
  and the kernel's spawn that `scripts/grant_table_check.py` reads in the source, beside Grants' one:

    a spawn names only peers its row pins, or (on command) any but `supervisor`, or (a probe, a package) any but
    `supervisor`; and the endpoint capabilities it puts in the child are to those peers, with GRANT only for a row
    with PEERS_GRANT.

  The second half is the kernel's (`spawn_service_with_image`: a peer is minted for a requested name through the
  directory, with GRANT only under `SPAWN_FLAG_PEERS_GRANT`; an installed capability is narrowed by
  `narrow_installed`) and is source-reviewed, not modelled: the kernel model's `ChildEntry` does not carry the
  request's peer names or flag (docs/limitations.md).
-/
import MISCIS.Grants

namespace MISCIS
open Rights

/-- Task `t` holds a capability on resource `r` at generation `g`, with GRANT if `b`. -/
def HeldAt (s : State) (t : TaskId) (r : ResId) (g : Nat) (b : Bool) : Prop :=
  ∃ k c, (s.tasks t).caps k = some c ∧ c.rid = r ∧ c.gen = g ∧ (b = true → Rights.has c.rights GRANT)

/-- A peer name a spawn from row `r` may name: one the row pins, or (a row whose peers are chosen per spawn, or a
spawn made on command) any but `supervisor`. -/
def PeerOK (r : Row) (cmd : Bool) (n : Name) : Prop :=
  n ∈ peerNames r ∨ ((peerAny r = true ∨ cmd = true) ∧ n ≠ SUPERVISOR_NAME)

instance (r : Row) (cmd : Bool) (n : Name) : Decidable (PeerOK r cmd n) := by unfold PeerOK; infer_instance

/-- The kernel's capability state and the four ghosts. -/
structure PState where
  cap   : State
  row   : TaskId → Row
  cmd   : TaskId → Bool
  nm    : ResId → Name
  obtained : TaskId → ResId → Nat → Bool → Prop

/-- The same state as Grants sees it. -/
def PState.g (s : PState) : GState := ⟨s.cap, s.row⟩

/-- Why task `u` may hold a capability on endpoint `r` (with GRANT if `b`) from what it was spawned as: it is
`r`'s owner, or the supervisor, or its row pins ACQUIRE_ANY (it may ask the directory for any name, with GRANT), or
`r` is a peer its spawn could name (with GRANT only for a PEERS_GRANT row). -/
def Justified (s : PState) (u : TaskId) (r : ResId) (b : Bool) : Prop :=
  (s.cap.tasks u).ep = some r ∨ (s.cap.tasks u).isSup = true ∨ ACQUIRE_ANY ∈ pinned (s.row u) ∨
  (PeerOK (s.row u) (s.cmd u) (s.nm r) ∧ (b = true → peersGrant (s.row u) = true))

instance (s : PState) (u : TaskId) (r : ResId) (b : Bool) : Decidable (Justified s u r b) := by
  unfold Justified; infer_instance

/-- A kernel step, with the ghosts kept. -/
inductive PStep : PState → PState → Prop where
  /-- Every step that brings no task to life. What a task newly holds on an endpoint that `Justified` does not
  explain is recorded in `obtained`. -/
  | other (s : PState) (c' : State) (h : Step s.cap c')
      (hn : ∀ v, (c'.tasks v).live = true → (s.cap.tasks v).live = true) :
      PStep s { s with cap := c',
                       obtained := fun u r g b => s.obtained u r g b ∨
                         (isEndpoint r ∧ HeldAt c' u r g b ∧ ¬ HeldAt s.cap u r g b ∧
                          ¬ Justified { s with cap := c' } u r b) }
  /-- `Step.spawn`, from row `r` (on command if `cm`), naming only privileges `r` pins and peers it may name. -/
  | spawn (s : PState) (r : Row) (cm : Bool) (t u : TaskId) (i j : Slot) (sc : Cap) (e : ResId) (nm : Name)
      (peers : List Name) (P : List ResId) (ct : Slot → Option Cap) :
      Valid s.cap t i WRITE sc → sc.rid = SPAWN → Holds s.cap t IMAGE_SPAWN WRITE →
      (s.cap.tasks u).live = false → u ≠ t →
      EpFree s.cap e → s.cap.counter + 1 < GEN_LIMIT → nm ≠ SUPERVISOR_NAME →
      PrivsOK s.cap t P → (∀ k c, ct k = some c → ChildEntry s.cap t e s.cap.counter P c) →
      (s.cap.tasks t).caps j = none →
      (∀ p ∈ P, p ∈ pinned r) →
      (∀ n ∈ peers, PeerOK r cm n) →
      (∀ k c, ct k = some c → isEndpoint c.rid → c.rid ≠ e → Live s.cap c →
         PeerOK r cm (s.nm c.rid) ∧ (Rights.has c.rights GRANT → peersGrant r = true)) →
      PStep s { cap := { tasks   := upd (upd s.cap.tasks u ⟨true, false, ct, peers, some e⟩) t
                                      { s.cap.tasks t with
                                        caps := upd (s.cap.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.cap.counter⟩) }
                         res     := upd s.cap.res e (some ⟨s.cap.counter, .alive⟩)
                         counter := s.cap.counter + 1
                         dir     := upd s.cap.dir nm (some e)
                         owner   := s.cap.owner }
                row := upd s.row u r
                cmd := upd s.cmd u cm
                nm  := upd s.nm e nm
                obtained := fun v r' g b => v ≠ u ∧ s.obtained v r' g b }
  /-- `Step.supervisor`. -/
  | supervisor (s : PState) (u : TaskId) (e : ResId) (ct : Slot → Option Cap) :
      (∀ v, (s.cap.tasks v).live = true → (s.cap.tasks v).isSup = false) →
      (s.cap.tasks u).live = false → EpFree s.cap e → s.cap.counter + 1 < GEN_LIMIT →
      (∀ k c, ct k = some c → SupEntry e s.cap.counter c) →
      PStep s { s with cap := { tasks   := upd s.cap.tasks u ⟨true, true, ct, [], some e⟩
                                res     := upd s.cap.res e (some ⟨s.cap.counter, .alive⟩)
                                counter := s.cap.counter + 1
                                dir     := upd s.cap.dir SUPERVISOR_NAME (some e)
                                owner   := s.cap.owner },
                       nm := upd s.nm e SUPERVISOR_NAME,
                       obtained := fun v r' g b => v ≠ u ∧ s.obtained v r' g b }

/-- A state reached from boot by `PStep`s. The ghosts start as anything: at boot no task is live. -/
inductive PReach : PState → Prop where
  | init (row : TaskId → Row) (cmd : TaskId → Bool) (nm : ResId → Name) (obtained : TaskId → ResId → Nat → Bool → Prop) :
      PReach ⟨init, row, cmd, nm, obtained⟩
  | step {s s' : PState} : PReach s → PStep s s' → PReach s'

end MISCIS
