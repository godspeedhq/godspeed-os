/-
  Tests/Sched.lean: the slot-reuse property fails for the kernel as it is, and the proposed change is what saves it.

  The kernel as it is (`fixed = false`): task A runs on core 0 and is killed while it is still there. The kill path
  clears A's call-await and blocked send (`tidy`), but A, still executing its system call on core 0 until the stop
  IPI lands, registers a call-await and a blocked send again (`own`). Core 0 then leaves A, the slot is released,
  and the next task reserved into it starts its life holding both. `reserve_inherits_nothing` is therefore not a
  theorem about the kernel as it is - only about it with the change (`fixed = true`), where the kill path may not
  tidy while a core is still on the task.
-/
import MISCIS

namespace MISCIS.Tests.Sched
open MISCIS

def A : TaskId := ⟨0, by decide⟩

def reserveS (s : Sch) (t : TaskId) (c : Core) : Sch :=
  { s with valid := upd s.valid t true, fresh := upd s.fresh t true, core := upd s.core t c,
           st := upd s.st t .dead, wakeP := upd s.wakeP t false, deadline := upd s.deadline t 0,
           badge := upd s.badge t 0, pend := upd s.pend t 0 }
def commitS (s : Sch) (t : TaskId) : Sch :=
  { s with fresh := upd s.fresh t false, st := upd s.st t .ready, tidied := upd s.tidied t false }
def pickS (s : Sch) (c : Core) (t : TaskId) : Sch :=
  { s with st := upd s.st t .running, cur := upd s.cur c (some t) }
def killS (s : Sch) (t : TaskId) : Sch := { s with st := upd s.st t .dead, tidied := upd s.tidied t false }
def tidyS (s : Sch) (t : TaskId) : Sch :=
  { s with callAw := upd s.callAw t 0, blkRec := upd s.blkRec t false, tidied := upd s.tidied t true }
def ownS (s : Sch) (t : TaskId) (d b a : Nat) (r : Bool) : Sch :=
  { s with deadline := upd s.deadline t d, badge := upd s.badge t b, callAw := upd s.callAw t a,
           blkRec := upd s.blkRec t r }
def leaveS (s : Sch) (c : Core) : Sch := { s with cur := upd s.cur c none }
def releaseS (s : Sch) (t : TaskId) : Sch := { s with valid := upd s.valid t false }

def z1 : Sch := reserveS (Sch.boot false) A 0
def z2 : Sch := commitS z1 A
def z3 : Sch := pickS z2 0 A
def z4 : Sch := killS z3 A
def z5 : Sch := tidyS z4 A
/-- A, Dead but still on core 0, awaits endpoint 5 and blocks a send again. -/
def z6 : Sch := ownS z5 A 0 0 5 true
def z7 : Sch := leaveS z6 0
def z8 : Sch := releaseS z7 A
/-- The slot is reserved for a new task. -/
def z9 : Sch := reserveS z8 A 0

theorem reach_z9 : SchStar (Sch.boot false) z9 :=
  SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail
    (SchStar.tail (SchStar.tail (SchStar.refl _)
      (SchStep.reserve (s := Sch.boot false) (t := A) 0 (by decide)))
      (SchStep.commit (s := z1) (t := A) (by decide) (by decide)))
      (SchStep.pick (s := z2) (c := 0) (t := A) (by decide) (by decide) (by decide) (by decide)))
      (SchStep.kill (s := z3) (t := A) (by decide) (by decide) (by decide)))
      (SchStep.tidy (s := z4) (t := A) (by decide) (by decide) (by decide) (fun h => by cases h)))
      (SchStep.own (s := z5) (c := 0) (t := A) (by decide) 0 0 5 true))
      (SchStep.leave (s := z6) (c := 0) (t := A) (by decide) (by decide)))
      (SchStep.release (s := z7) (t := A) (by decide) (by decide) (by decide) (by decide)
        (fun c => by
          by_cases hc : c = 0
          · subst hc; decide
          · simp [z7, z6, z5, z4, z3, z2, z1, leaveS, ownS, tidyS, killS, pickS, commitS, reserveS, Sch.boot,
              upd, hc])))
    (SchStep.reserve (s := z8) (t := A) 0 (by decide))

/-- The new life in slot A begins awaiting a reply from endpoint 5 and holding a blocked send - both the previous
life's. -/
theorem zombie_records_survive : z9.fresh A = true ∧ z9.callAw A = 5 ∧ z9.blkRec A = true := by decide

/-- With the change, the kill path could not have tidied at `z4`: core 0 was still on A. -/
theorem fixed_waits : z4.cur 0 = some A := by decide

/-- And the scheduler theorems are about real states: in `z3`, core 0 runs A, its pinned core. -/
example : z3.core A = 0 := runs_on_pinned ⟨false, SchStar.tail (SchStar.tail (SchStar.tail (SchStar.refl _)
    (SchStep.reserve (s := Sch.boot false) (t := A) 0 (by decide)))
    (SchStep.commit (s := z1) (t := A) (by decide) (by decide)))
    (SchStep.pick (s := z2) (c := 0) (t := A) (by decide) (by decide) (by decide) (by decide))⟩ (by decide)

end MISCIS.Tests.Sched
