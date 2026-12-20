/-
  MISCIS/Grants.lean - who can ever hold a privilege (CAP-L11).

  The kernel model (`MISCIS/Capabilities.lean`) lets ANY holder of IMAGE_SPAWN spawn a child with ANY privileges it
  holds with GRANT: which ones a service is given is the supervisor's choice, and the kernel cannot know it. That
  choice is written down: Commandment VII pins every privilege each spawn row of the supervisor's may name
  (`COMMANDMENTS.baseline.toml` [kernel.service_grants]), exactly, and `scripts/grant_table_check.py` generates
  `MISCIS/GrantTable.lean` from that pin, `Row` and `pinned`.

  This file joins the two. A `GState` is the kernel's capability state with one ghost beside it, the row each task
  was spawned from; no step reads it. `GStep` is a kernel step (`gstep_step` proves each is a real `Step`), with one
  restriction, the ONE assumption about the supervisor this layer makes:

    a spawn is made from a row, and names only privileges that row pins.

  That is what VII and `grant_table_check.py` read in the supervisor's source: a spawn's privilege word comes from a
  row's `privs`, the probe table's `privileges_of`, or an installed package's 0, and nowhere else. A step that is not
  a spawn may not bring a task to life (`other`'s `hn`), so every live task but the supervisor came from a row.

  What `MISCIS/Proofs/Grants.lean` proves of it: a privilege capability that can be USED (it carries READ or WRITE)
  never carries GRANT, so it can never be copied or moved; it stays in the task the spawn put it in, and that task's
  row pins it. So the holders of each privilege are exactly bounded by the table: only the shell can power off.
-/
import MISCIS.Capabilities
import MISCIS.GrantTable

namespace MISCIS
open Rights

/-- The privileges: those the supervisor may delegate, and the console read (the keyboard, minted for the
`SPAWN_FLAG_REQ_CONSOLE` flag). -/
def privIds : List ResId := CONSOLE_READ :: delegatable

/-- A capability that can USE its resource: it carries READ or WRITE. Every privilege gate asks one of the two
(`privRight`); a GRANT-only capability, the supervisor's form of what it delegates, authorises nothing but passing
it on. -/
def usable (r : Rights) : Prop := Rights.has r READ ∨ Rights.has r WRITE

instance (r : Rights) : Decidable (usable r) := by unfold usable; infer_instance

/-- The privileges the supervisor itself may use, from the kernel's catalogue (`SupEntry`): the baseline's
`supervisor` row, `kernel-priv:spawn`, `introspect`, `service_control`, `acquire_any` (IMAGE_SPAWN is not one of
`privIds`: no spawn may name it). -/
def supOwn : List ResId := [SPAWN, INTROSPECT, SERVICE_CONTROL, ACQUIRE_ANY]

/-- The kernel's capability state, and the ghost: the row each task was spawned from. -/
structure GState where
  cap : State
  row : TaskId → Row

/-- A kernel step, with the row of a spawn recorded. -/
inductive GStep : GState → GState → Prop where
  /-- Every step that brings no task to life: all of `Step` but `spawn` and `supervisor`. -/
  | other (s : GState) (c' : State) (h : Step s.cap c')
      (hn : ∀ v, (c'.tasks v).live = true → (s.cap.tasks v).live = true) :
      GStep s { s with cap := c' }
  /-- `Step.spawn`, from row `r`, naming only privileges `r` pins. -/
  | spawn (s : GState) (r : Row) (t u : TaskId) (i j : Slot) (sc : Cap) (e : ResId) (nm : Name)
      (peers : List Name) (P : List ResId) (ct : Slot → Option Cap) :
      Valid s.cap t i WRITE sc → sc.rid = SPAWN → Holds s.cap t IMAGE_SPAWN WRITE →
      (s.cap.tasks u).live = false → u ≠ t →
      EpFree s.cap e → s.cap.counter + 1 < GEN_LIMIT → nm ≠ SUPERVISOR_NAME →
      PrivsOK s.cap t P → (∀ k c, ct k = some c → ChildEntry s.cap t e s.cap.counter P c) →
      (s.cap.tasks t).caps j = none →
      (∀ p ∈ P, p ∈ pinned r) →
      GStep s { cap := { tasks   := upd (upd s.cap.tasks u ⟨true, false, ct, peers, some e⟩) t
                                      { s.cap.tasks t with
                                        caps := upd (s.cap.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.cap.counter⟩) }
                         res     := upd s.cap.res e (some ⟨s.cap.counter, .alive⟩)
                         counter := s.cap.counter + 1
                         dir     := upd s.cap.dir nm (some e)
                         owner   := s.cap.owner }
                row := upd s.row u r }
  /-- `Step.supervisor`. Its row is never read: the supervisor's own privileges are the catalogue's. -/
  | supervisor (s : GState) (u : TaskId) (e : ResId) (ct : Slot → Option Cap) :
      (∀ v, (s.cap.tasks v).live = true → (s.cap.tasks v).isSup = false) →
      (s.cap.tasks u).live = false → EpFree s.cap e → s.cap.counter + 1 < GEN_LIMIT →
      (∀ k c, ct k = some c → SupEntry e s.cap.counter c) →
      GStep s { s with cap := { tasks   := upd s.cap.tasks u ⟨true, true, ct, [], some e⟩
                                res     := upd s.cap.res e (some ⟨s.cap.counter, .alive⟩)
                                counter := s.cap.counter + 1
                                dir     := upd s.cap.dir SUPERVISOR_NAME (some e)
                                owner   := s.cap.owner } }

/-- A state reached from boot by `GStep`s. The ghost starts as anything: at boot no task is live. -/
inductive GReach : GState → Prop where
  | init (row : TaskId → Row) : GReach ⟨init, row⟩
  | step {s s' : GState} : GReach s → GStep s s' → GReach s'

end MISCIS
