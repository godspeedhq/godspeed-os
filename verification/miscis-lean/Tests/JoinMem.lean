/-
  Tests/JoinMem.lean: the whole joined kernel - capabilities, IPC, replies, interrupts, scheduling and memory - is
  not empty, and its agreement rules something out.

  1. The supervisor's spawn is a run of the whole kernel: memory gives it a live slot as every other part brings it
     to life, and memory and IPC agree on who is live.
  2. Core 0 picks it: the scheduler's step and memory's `runOn` together.
  3. While core 0 is on it, memory cannot let go of it (`leave` needs no core on the task), so its memory cannot be
     reclaimed; and a core on a task memory thinks idle breaks `Cover`.
-/
import Tests.JoinSched

namespace MISCIS.Tests.JoinMem
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq MISCIS.Tests.JoinSched

def kind0 : Fr → Kind := fun _ => .ram
def arena0 : Fr → Option Nat := fun _ => none
def conf0 : Nat → Bool := fun _ => false

def m0 : Mem := Mem.boot kind0 arena0 conf0
def m1 : Mem := { m0 with stage := upd m0.stage T0 .live, cls := upd m0.cls T0 none, used := upd m0.used T0 0,
                          limit := upd m0.limit T0 8 }

theorem step5_1 : Sys5Step Sys5.init v1 := Sys5Step.life (s := Sys5.init) step4_1 lifeStar_h2 agree_1

theorem agree_m1 : MemAgree v1.k4.k3.k.i m1 := by
  intro t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [v1, w1, q1, j1, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, m1, m0, Mem.boot, upd, ht]

theorem cover_m1 : Cover v1.h m1 := by
  intro c t h; simp [v1, h2, h1, h0, Sch.boot] at h

def u1 : Sys6 := ⟨v1, m1⟩

theorem reach_u1 : Sys6Reachable u1 :=
  ⟨kind0, arena0, conf0, Sys6Star.tail (Sys6Star.refl _)
    (Sys6Step.life (s := Sys6.init kind0 arena0 conf0) step5_1
      (MemLifeStar.tail (MemLifeStar.refl _) (MemLife.spawn (s := m0) (u := T0) none 8 (by decide)))
      agree_m1 cover_m1)⟩

/-! ## 2. Core 0 picks the supervisor -/

def u2 : Sys6 := ⟨v2, { m1 with running := upd m1.running T0 true }⟩

theorem reach_u2 : Sys6Reachable u2 := by
  obtain ⟨k, a, c, hs⟩ := reach_u1
  exact ⟨k, a, c, Sys6Star.tail hs
    (Sys6Step.pick (s := u1) (c := 0) (t := T0) (by decide) (by decide) (by decide) (by decide) (by decide))⟩

theorem on_core : u2.k5.h.cur 0 = some T0 ∧ u2.m.running T0 = true := by decide

/-! ## 3. No reclaim while a core is on it -/

/-- Memory's `leave` for the supervisor is not a step here: core 0 is on it. -/
theorem no_leave_while_running : ¬ ∀ c, u2.k5.h.cur c ≠ some T0 := by
  intro h; exact h 0 on_core.1

example : u2.m.running T0 = true := (j6_cover reach_u2) 0 T0 on_core.1

/-- A core on a task that memory believes idle breaks `Cover`. -/
theorem idle_breaks : ¬ Cover u2.k5.h m1 := by
  intro h
  have := h 0 T0 on_core.1
  revert this; decide

end MISCIS.Tests.JoinMem
