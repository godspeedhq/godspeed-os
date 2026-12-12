/-
  Tests/JoinMemAct.lean: a task's own memory step needs a core on it, in the whole joined kernel.

  1. After boot the supervisor is live but no core is on it. Its `AllocMem` (a frame handed out, counted against its
     limit) is a step of the whole joined kernel without actors (`Sys6`), and is NOT a step of the whole kernel
     with actors (`Sys6a`): no step of it, of any kind, takes memory there.
  2. Once core 0 picks it, the same `AllocMem` is a step, and the task that makes it is on core 0, its pinned core,
     with memory holding it running.
-/
import Tests.JoinAll
import MISCIS.Proofs.JoinMemAct

namespace MISCIS.Tests.JoinMemAct
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq MISCIS.Tests.JoinSched
open MISCIS.Tests.JoinReplyCap MISCIS.Tests.JoinSchedAct MISCIS.Tests.JoinAll

/-- `AllocMem` by the supervisor of frame 5, from memory as it stands after boot. -/
def alloc (m : Mem) : Mem :=
  { m with free := upd m.free 5 false, zero := upd m.zero 5 true, map := m.setMap T0 5 (some ⟨true, false⟩),
           used := upd m.used T0 (m.used T0 + 1) }

theorem memLifeStar_used {a b : Mem} (h : MemLifeStar a b) (u : TaskId) : b.used u = a.used u ∨ b.used u = 0 := by
  induction h with
  | refl => exact Or.inl rfl
  | tail _ hs ih =>
    cases hs with
    | @spawn v _ _ _ =>
      by_cases hv : u = v
      · subst hv; exact Or.inr (by simp [upd])
      · simp only [upd, hv, ↓reduceIte]; exact ih
    | kill => exact ih
    | reclaim => exact ih

/-! ## 1. Before any core is on it -/

/-- The whole joined kernel without actors takes it. -/
theorem untied_alloc : Sys6Step W1 ⟨W1.k5, alloc W1.m⟩ :=
  Sys6Step.mem (MemOwn.allocMem (s := W1.m) (u := T0) (f := 5) (Or.inl (by decide)) (by decide) (by decide))

/-- The whole kernel with actors does not: no step from `W1` leaves the supervisor one page counted. -/
theorem no_alloc_unpicked (w' : Sys6) (h : Sys6aStep W1 w') : w'.m.used T0 ≠ 1 := by
  intro hu
  cases h with
  | quiet => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
  | life _ hm =>
    rcases memLifeStar_used hm T0 with e | e <;> rw [e] at hu
    · exact absurd hu (by decide)
    · cases hu
  | pick => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
  | leave => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
  | mem hm hrun =>
    cases hm with
    | @allocMem u _ _ _ _ =>
      by_cases hv : u = T0
      · subst hv
        obtain ⟨c, hc⟩ := hrun T0 rfl
        simp [W1, h2, h1, h0, Sch.boot] at hc
      · have : (upd W1.m.used u (W1.m.used u + 1)) T0 = W1.m.used T0 := by
          simp [upd, Ne.symm hv]
        have hu' : upd W1.m.used u (W1.m.used u + 1) T0 = 1 := hu
        rw [this] at hu'; exact absurd hu' (by decide)
    | allocPage => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
    | grantArena => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
    | grantArenaHandover => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
    | grantDev => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
    | write => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)
    | dmaWrite => exact absurd (show W1.m.used T0 = 1 from hu) (by decide)

theorem no_alloc_unpicked' : ¬ Sys6aStep W1 ⟨W1.k5, alloc W1.m⟩ :=
  fun h => no_alloc_unpicked _ h (by decide)

/-! ## 2. On core 0 -/

theorem reach_W2 : Sys6aReachable W2 := jall_6a_reachable ⟨kind0, arena0, conf0,
  SysAllStar.tail (SysAllStar.tail (SysAllStar.refl _) s1) s2⟩

theorem alloc_act : MemAct W2.m (alloc W2.m) (some T0) :=
  MemAct.allocMem (s := W2.m) (u := T0) (f := 5) (Or.inl (by decide)) (by decide) (by decide)

/-- **The supervisor's `AllocMem` is a step once core 0 is on it, and it is made on core 0, its pinned core, with
memory holding it running.** -/
theorem alloc_on_core :
    ∃ c, W2.k5.h.cur c = some T0 ∧ W2.k5.h.core T0 = c ∧ W2.m.running T0 = true ∧ W2.m.acts T0 ∧
      Sys6aStep W2 ⟨W2.k5, alloc W2.m⟩ :=
  j6a_mem_by reach_W2 alloc_act ⟨0, by decide⟩

end MISCIS.Tests.JoinMemAct
