/-
  Tests/Sched.lean: the slot-reuse race (discovery item 28, backlog/90 D37), before and after the change.

  One run, on the kernel before the change (`fixed = false`) and after it (`fixed = true`): task A runs on core 0
  and is killed while it is still there. The kill path clears A's call-await and blocked send (`tidy`), but A,
  still executing its system call on core 0 until the stop IPI lands, registers both again (`own`). Core 0 then
  leaves A, the slot is released, and a new task is reserved into it.

  - Before the change, the new life starts awaiting the dead task's reply and holding its blocked send.
  - After it, `reserve_task_slot` clears both, and the new life starts clean - as `reserve_inherits_nothing`
    proves of every run.
-/
import MISCIS

namespace MISCIS.Tests.Sched
open MISCIS

def A : TaskId := ⟨0, by decide⟩

def reserveS (s : Sch) (t : TaskId) (c : Core) : Sch :=
  { s with valid := upd s.valid t true, fresh := upd s.fresh t true, core := upd s.core t c,
           st := upd s.st t .dead, wakeP := upd s.wakeP t false, deadline := upd s.deadline t 0,
           badge := upd s.badge t 0, pend := upd s.pend t 0,
           callAw := if s.fixed then upd s.callAw t 0 else s.callAw,
           blkRec := if s.fixed then upd s.blkRec t false else s.blkRec }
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

variable (fx : Bool)

def z1 : Sch := reserveS (Sch.boot fx) A 0
def z2 : Sch := commitS (z1 fx) A
def z3 : Sch := pickS (z2 fx) 0 A
def z4 : Sch := killS (z3 fx) A
def z5 : Sch := tidyS (z4 fx) A
/-- A, Dead but still on core 0, awaits endpoint 5 and blocks a send again. -/
def z6 : Sch := ownS (z5 fx) A 0 0 5 true
def z7 : Sch := leaveS (z6 fx) 0
def z8 : Sch := releaseS (z7 fx) A
/-- The slot is reserved for a new task. -/
def z9 : Sch := reserveS (z8 fx) A 0

theorem reach_z9 : SchStar (Sch.boot fx) (z9 fx) := by
  refine SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail
    (SchStar.tail (SchStar.tail (SchStar.refl _)
      (SchStep.reserve (s := Sch.boot fx) (t := A) 0 ?_))
      (SchStep.commit (s := z1 fx) (t := A) ?_ ?_))
      (SchStep.pick (s := z2 fx) (c := 0) (t := A) ?_ ?_ ?_ ?_))
      (SchStep.kill (s := z3 fx) (t := A) ?_ ?_ ?_))
      (SchStep.tidy (s := z4 fx) (t := A) ?_ ?_ ?_))
      (SchStep.own (s := z5 fx) (c := 0) (t := A) ?_ 0 0 5 true))
      (SchStep.leave (s := z6 fx) (c := 0) (t := A) ?_ ?_))
      (SchStep.release (s := z7 fx) (t := A) ?_ ?_ ?_ ?_ ?_))
    (SchStep.reserve (s := z8 fx) (t := A) 0 ?_)
  all_goals (try cases fx) <;> (try decide)
  all_goals
    intro c
    by_cases hc : c = 0
    · subst hc; decide
    · simp [z7, z6, z5, z4, z3, z2, z1, leaveS, ownS, tidyS, killS, pickS, commitS, reserveS, Sch.boot, upd, hc]

/-- Before the change: the slot's new life begins awaiting a reply from endpoint 5 and holding a blocked send -
both the dead life's. -/
theorem zombie_records_survive :
    (z9 false).fresh A = true ∧ (z9 false).callAw A = 5 ∧ (z9 false).blkRec A = true := by
  decide

/-- After the change: the same run; the records linger in the dead slot until it is reserved, which clears them. -/
theorem fixed_clears : (z8 true).callAw A = 5 ∧ (z9 true).callAw A = 0 ∧ (z9 true).blkRec A = false := by decide

/-- And the scheduler theorems are about real states: in `z3`, core 0 runs A, its pinned core. -/
example : (z3 false).core A = 0 := runs_on_pinned ⟨false, SchStar.tail (SchStar.tail (SchStar.tail (SchStar.refl _)
    (SchStep.reserve (s := Sch.boot false) (t := A) 0 (by decide)))
    (SchStep.commit (s := z1 false) (t := A) (by decide) (by decide)))
    (SchStep.pick (s := z2 false) (c := 0) (t := A) (by decide) (by decide) (by decide) (by decide))⟩ (by decide)

end MISCIS.Tests.Sched
