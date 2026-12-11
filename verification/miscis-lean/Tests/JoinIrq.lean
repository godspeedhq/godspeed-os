/-
  Tests/JoinIrq.lean: the joined kernel with interrupts is not empty, and its agreement rules something out.

  1. The boot run of `Tests/JoinReply.lean` (supervisor, then a child) is a run of this kernel too, each endpoint
     id given its owner on the interrupt side.
  2. The child's driver vector 5 is routed to its endpoint, and an interrupt is delivered: the line is masked and
     the event is queued at the endpoint, in one step.
  3. A route naming an endpoint IPC holds dead, owned by a task that is gone, breaks `RoutesLive`: the agreement is
     a real constraint, and it is what a death's release step keeps.
-/
import Tests.JoinReply

namespace MISCIS.Tests.JoinIrq
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply

def a1 : Irq := { Irq.boot with owner := upd Irq.boot.owner 100 (some T0), stage := upd Irq.boot.stage T0 .live }
def a2 : Irq := { a1 with owner := upd a1.owner 101 (some T1), stage := upd a1.stage T1 .live }

def w1 : Sys4 := ⟨q1, a1⟩
def w2 : Sys4 := ⟨q2, a2⟩

theorem step3_1 : Sys3Step Sys3.init q1 :=
  Sys3Step.life (s := Sys3.init) step1 lifeStar_i1 (join_coupled reach_j1)
    (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (t := T0) (e := 100) (by decide) (by decide))) live_q1
      (awFrame_quiet noaw0 nort0)

theorem step3_2 : Sys3Step q1 q2 :=
  Sys3Step.life (s := q1) step2 lifeStar_i2 (join_coupled reach_j2)
    (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (s := r1) (t := T1) (e := 101) (by decide) (by decide)))
    live_q2 (awFrame_quiet noaw1 nort1)

theorem reach_w1 : Sys4Reachable w1 :=
  Sys4Star.tail (Sys4Star.refl _)
    (Sys4Step.life (s := Sys4.init) step3_1
      (IrqLifeStar.tail (IrqLifeStar.refl _) (IrqLife.alloc (s := Irq.boot) (t := T0) (e := 100) (Or.inl rfl) rfl))
      (by intro v e h; simp [a1, Irq.boot] at h))

theorem reach_w2 : Sys4Reachable w2 :=
  Sys4Star.tail reach_w1
    (Sys4Step.life (s := w1) step3_2
      (IrqLifeStar.tail (IrqLifeStar.refl _)
        (IrqLife.alloc (s := a1) (t := T1) (e := 101) (Or.inl (by decide)) (by decide)))
      (by intro v e h; simp [a2, a1, Irq.boot] at h))

/-! ## 2. A route, and an interrupt delivered on it -/

def w3 : Sys4 := ⟨q2, { a2 with route := upd a2.route 5 (some 101), masked := upd a2.masked 5 false }⟩

theorem reach_w3 : Sys4Reachable w3 :=
  Sys4Star.tail reach_w2 (Sys4Step.register (s := w2) (v := 5) (e := 101) (t := T1) (by decide) (by decide) (by decide)
    (by decide) (by decide))

def w4 : Sys4 :=
  ⟨⟨⟨w3.k3.k.c, { w3.k3.k.i with q := upd w3.k3.k.i.q 101 (w3.k3.k.i.q 101 ++ [9]),
                                  run := fun u => wakeRecv 101 (w3.k3.k.i.run u) }⟩, w3.k3.r⟩,
   { w3.q with masked := upd w3.q.masked 5 true }⟩

theorem reach_w4 : Sys4Reachable w4 :=
  Sys4Star.tail reach_w3 (Sys4Step.deliver (s := w3) (v := 5) (e := 101) (m := 9) (by decide) (by decide) (by decide))

/-- The event is queued at the child's endpoint and the line is masked until the driver unmasks it. -/
theorem delivered : w4.k3.k.i.q 101 = [9] ∧ w4.q.masked 5 = true := by decide

example : RoutesLive w4.k3.k.i w4.q := j4_routes_live reach_w4

/-! ## 3. A route on a gone task's dead endpoint breaks the agreement -/

def gone : Irq :=
  { Irq.boot with route := upd Irq.boot.route 5 (some 101), owner := upd Irq.boot.owner 101 (some T1),
                  stage := upd Irq.boot.stage T1 .gone }

theorem gone_breaks : ¬ RoutesLive Ipc.init gone := by
  intro h
  rcases h 5 101 (by simp [gone]) with hl | ⟨t, ho, hs⟩
  · simp [Ipc.init] at hl
  · simp [gone] at ho; subst ho; simp [gone] at hs

end MISCIS.Tests.JoinIrq
