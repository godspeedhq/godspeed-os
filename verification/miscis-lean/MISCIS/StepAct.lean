/-
  MISCIS/StepAct.lean - the capability model's steps, each with the task that makes it.

  A copy of `Step` (`MISCIS/Capabilities.lean`) with one more index, the ACTOR: the task whose system call the step
  is (`DeriveCap`, `RemoveCap`, a ONCE send, `SendWithCap` and its drop, `AcquireSendCap`, `ResourceMint`,
  `ResourceRevoke`, `SpawnImage`), or none (a refused call or another responsibility's step, and the kernel's own
  creation of the supervisor). A death is split by who causes it, as the kernel has exactly three paths to
  `kill_task_by_slot`: the task itself (a fault, `Exit`) or a `Kill` by a SERVICE_CONTROL holder. Each constructor's
  arguments are `Step`'s, generated from it; `MISCIS/Proofs/JoinSchedAct.lean` proves a tagged step is the step.
-/
import MISCIS.Capabilities

namespace MISCIS
open Rights

inductive StepAct : State → State → Option TaskId → Prop where
  | refuse (s : State) : StepAct s s none

  | derive (s : State) (t : TaskId) (i j : Slot) (c : Cap) (once : Bool) :
      Valid s t i GRANT c → ¬ Rights.has c.rights ONCE → (s.tasks t).caps j = none →
      StepAct s (s.setCap t j (some { c with rights := if once then c.rights ||| ONCE else c.rights })) (some t)

  | remove (s : State) (t : TaskId) (i : Slot) :
      (s.tasks t).live = true → StepAct s (s.setCap t i none) (some t)

  | spendOnce (s : State) (t : TaskId) (k : Slot) (e : Cap) :
      Valid s t k SEND e → Rights.has e.rights ONCE →
      StepAct s (s.setCap t k (some { e with rights := ONCE })) (some t)

  | transfer (s : State) (t u : TaskId) (k i j : Slot) (e g : Cap) (once : Bool) :
      Valid s t k SEND e → Valid s t i GRANT g → i ≠ k →
      (s.tasks u).live = true → (s.tasks u).ep = some e.rid →
      ((s.setCap t i none).tasks u).caps j = none →
      StepAct s ((s.setCap t i none).setCap u j (some (narrowRecv (onceIf once g)))) (some t)

  | transferDrop (s : State) (t : TaskId) (k i : Slot) (e g : Cap) :
      Valid s t k SEND e → Valid s t i GRANT g → i ≠ k →
      StepAct s (s.setCap t i none) (some t)

  | acquire (s : State) (t : TaskId) (j : Slot) (n : Name) (r : ResId) (rec : Rec) (m : Rights) :
      (s.tasks t).live = true →
      (n ∈ (s.tasks t).peers ∨ Holds s t ACQUIRE_ANY WRITE) →
      s.dir n = some r → s.res r = some rec →
      (m = SEND ∨ (m = SEND ||| GRANT ∧ Holds s t ACQUIRE_ANY WRITE)) →
      (s.tasks t).caps j = none →
      StepAct s (s.setCap t j (some ⟨r, m, rec.gen⟩)) (some t)

  | resourceMint (s : State) (t : TaskId) (j : Slot) (e r : ResId) (m : Rights) (g : Nat) :
      (s.tasks t).live = true → Holds s t RESOURCE_MINT WRITE → (s.tasks t).ep = some e →
      isDelegated r → s.owner r = none →
      ((s.res r = none ∧ g = 0) ∨ (∃ rec, s.res r = some rec ∧ g = rec.gen + 1)) →
      g < GEN_LIMIT →
      (s.tasks t).caps j = none →
      StepAct s { (s.setRes r ⟨g, .alive⟩).setCap t j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩) with
                  owner := upd s.owner r (some e) } (some t)

  | resourceRevoke (s : State) (t : TaskId) (e r : ResId) (rec : Rec) :
      (s.tasks t).live = true → (s.tasks t).ep = some e → s.owner r = some e →
      s.res r = some rec → rec.live = .alive →
      s.counter < GEN_LIMIT → rec.gen + 1 < GEN_LIMIT →
      StepAct s { s.setRes r ⟨max (rec.gen + 1) s.counter, .revoked⟩ with
                  counter := s.counter + 1, owner := upd s.owner r none } (some t)

  /-- A task ends itself: a user-mode fault, taken on its own core (`kill_current`), or `Exit` (57). -/
  | killSelf (s : State) (t : TaskId) (ge c' : Nat) (dg : ResId → Nat) :
      (s.tasks t).live = true → KillGens s t ge c' dg →
      StepAct s (killState s t ge c' dg) (some t)

  /-- `Kill` (8): a holder of SERVICE_CONTROL with WRITE ends a task by name, itself included
  (`handle_kill`, `syscall/dispatch.rs:1181`, then `kill_by_name`). -/
  | killBy (s : State) (k t : TaskId) (ge c' : Nat) (dg : ResId → Nat) :
      Holds s k SERVICE_CONTROL WRITE → (s.tasks t).live = true → KillGens s t ge c' dg →
      StepAct s (killState s t ge c' dg) (some k)

  | spawn (s : State) (t u : TaskId) (i j : Slot) (sc : Cap) (e : ResId) (nm : Name) (peers : List Name)
      (P : List ResId) (ct : Slot → Option Cap) :
      Valid s t i WRITE sc → sc.rid = SPAWN → Holds s t IMAGE_SPAWN WRITE →
      (s.tasks u).live = false → u ≠ t →
      EpFree s e → s.counter + 1 < GEN_LIMIT → nm ≠ SUPERVISOR_NAME →
      PrivsOK s t P → (∀ k c, ct k = some c → ChildEntry s t e s.counter P c) →
      (s.tasks t).caps j = none →
      StepAct s { tasks   := upd (upd s.tasks u ⟨true, false, ct, peers, some e⟩) t
                               { s.tasks t with caps := upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) }
                  res     := upd s.res e (some ⟨s.counter, .alive⟩)
                  counter := s.counter + 1
                  dir     := upd s.dir nm (some e)
                  owner   := s.owner } (some t)

  | supervisor (s : State) (u : TaskId) (e : ResId) (ct : Slot → Option Cap) :
      (∀ v, (s.tasks v).live = true → (s.tasks v).isSup = false) →
      (s.tasks u).live = false → EpFree s e → s.counter + 1 < GEN_LIMIT →
      (∀ k c, ct k = some c → SupEntry e s.counter c) →
      StepAct s { tasks   := upd s.tasks u ⟨true, true, ct, [], some e⟩
                  res     := upd s.res e (some ⟨s.counter, .alive⟩)
                  counter := s.counter + 1
                  dir     := upd s.dir SUPERVISOR_NAME (some e)
                  owner   := s.owner } none

end MISCIS
