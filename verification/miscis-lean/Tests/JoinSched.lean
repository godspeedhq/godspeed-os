/-
  Tests/JoinSched.lean: the joined kernel with scheduling is not empty, and its agreement rules something out.

  1. The supervisor's spawn is a run of this kernel too: its slot reserved and committed on the scheduler's side
     as IPC brings it to life, the two agreeing on who is dead.
  2. A core picks the supervisor: a scheduler step beside the rest, and the supervisor is running on core 0.
  3. A task IPC holds alive that the scheduler holds dead breaks `DeadAgree`: a spawn must bring its scheduler steps.
-/
import Tests.JoinIrq

namespace MISCIS.Tests.JoinSched
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq

def h0 : Sch := Sch.boot true
def h1 : Sch :=
  { h0 with valid := upd h0.valid T0 true, fresh := upd h0.fresh T0 true, core := upd h0.core T0 0,
            st := upd h0.st T0 .dead, wakeP := upd h0.wakeP T0 false, deadline := upd h0.deadline T0 0,
            badge := upd h0.badge T0 0, pend := upd h0.pend T0 0,
            callAw := upd h0.callAw T0 0, blkRec := upd h0.blkRec T0 false }
def h2 : Sch := { h1 with fresh := upd h1.fresh T0 false, st := upd h1.st T0 .ready, tidied := upd h1.tidied T0 false }

theorem lifeStar_h2 : SchLifeStar h0 h2 := by
  have r : SchLife h0 h1 := by
    have := SchLife.reserve (s := h0) (t := T0) 0 (by decide)
    simpa [h0, h1, Sch.boot] using this
  exact SchLifeStar.tail (SchLifeStar.tail (SchLifeStar.refl _) r) (SchLife.commit (s := h1) (t := T0) (by decide) (by decide))

theorem step4_1 : Sys4Step Sys4.init w1 :=
  Sys4Step.life (s := Sys4.init) step3_1
    (IrqLifeStar.tail (IrqLifeStar.refl _) (IrqLife.alloc (s := Irq.boot) (t := T0) (e := 100) (Or.inl rfl) rfl))
    (by intro v e h; simp [a1, Irq.boot] at h)

theorem agree_1 : DeadAgree w1.k3.k.i h2 := by
  intro t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [w1, q1, j1, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, h2, h1, h0, Sch.boot, upd, ht]

def v1 : Sys5 := ⟨w1, h2⟩

theorem reach_v1 : Sys5Reachable v1 :=
  Sys5Star.tail (Sys5Star.refl _) (Sys5Step.life (s := Sys5.init) step4_1 lifeStar_h2 agree_1)

/-! ## 2. A core picks the supervisor -/

def h3 : Sch := { h2 with st := upd h2.st T0 .running, cur := upd h2.cur 0 (some T0) }
def v2 : Sys5 := ⟨w1, h3⟩

theorem reach_v2 : Sys5Reachable v2 :=
  Sys5Star.tail reach_v1 (Sys5Step.sched (s := v1) (SchOwn.pick (s := h2) (c := 0) (t := T0)
    (by decide) (by decide) (by decide) (by decide)))

theorem running : v2.h.cur 0 = some T0 ∧ v2.h.st T0 = .running := by decide

example : DeadAgree v2.k4.k3.k.i v2.h := j5_dead_agree reach_v2

/-! ## 3. A live task the scheduler holds dead breaks the agreement -/

theorem unscheduled_breaks : ¬ DeadAgree w1.k3.k.i h0 := by
  intro h
  have := (h T0).mpr (by decide)
  revert this; decide

end MISCIS.Tests.JoinSched
