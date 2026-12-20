/-
  MISCIS/Proofs/JoinMem.lean - memory isolation's guarantees, of the whole joined kernel.

  1. `j6_sys5_reachable`, `j6_mem_reachable` - every state the whole joined kernel reaches projects onto the joined
     kernel with scheduling, interrupts and replies, and onto the memory model: so MEM-L1 to MEM-L7 and every
     joined theorem hold of it.
  2. `j6_mem_agree` - memory and IPC agree, in every reachable state, on which tasks are live.
  3. `j6_cover` - a core the scheduler has on a task is one memory knows is running.
  4. `j6_reclaim_quiescent` - a dead task's memory is reclaimed only when the scheduler has no core on it
     (CLAUDE.md 10.5): memory's reclaim needs a task no core is running or leaving, and by `j6_cover` that means
     the scheduler's cores are all elsewhere.
-/
import MISCIS.JoinMem
import MISCIS.Proofs.JoinSched
import MISCIS.Proofs.Memory

namespace MISCIS

theorem memLife_step {a b : Mem} (h : MemLife a b) : MemStep a b := by
  cases h with
  | spawn k L he => exact MemStep.spawn k L he
  | kill hl => exact MemStep.kill hl
  | reclaim hd hr => exact MemStep.reclaim hd hr

theorem memOwn_step {a b : Mem} (h : MemOwn a b) : MemStep a b := by
  cases h with
  | allocPage hl hf hwx => exact MemStep.allocPage hl hf hwx
  | allocMem hl hf hb => exact MemStep.allocMem hl hf hb
  | grantArena hl hk hc hcs hno => exact MemStep.grantArena hl hk hc hcs hno
  | grantArenaHandover hl hk hc hcs hv hvl hvc => exact MemStep.grantArenaHandover hl hk hc hcs hv hvl hvc
  | grantDev hl hk => exact MemStep.grantDev hl hk
  | write hl hm hw => exact MemStep.write hl hm hw
  | dmaWrite hh hconf => exact MemStep.dmaWrite hh hconf

theorem memStar_trans {a b c : Mem} (h1 : MemStar a b) (h2 : MemStar b c) : MemStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact MemStar.tail ih hs

theorem memLifeStar_star {a b : Mem} (h : MemLifeStar a b) : MemStar a b := by
  induction h with
  | refl => exact MemStar.refl _
  | tail _ hs ih => exact MemStar.tail ih (memLife_step hs)

theorem sys5Star_trans {a b c : Sys5} (h1 : Sys5Star a b) (h2 : Sys5Star b c) : Sys5Star a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact Sys5Star.tail ih hs

theorem sys6Step_proj {s s' : Sys6} (h : Sys6Step s s') : Sys5Star s.k5 s'.k5 ∧ MemStar s.m s'.m := by
  cases h with
  | quiet h hd hc => exact ⟨Sys5Star.tail (Sys5Star.refl _) h, MemStar.refl _⟩
  | life h hm ha hcv => exact ⟨Sys5Star.tail (Sys5Star.refl _) h, memLifeStar_star hm⟩
  | pick hv hr hc hfree hl =>
    exact ⟨Sys5Star.tail (Sys5Star.refl _) (Sys5Step.sched (SchOwn.pick hv hr hc hfree)),
           MemStar.tail (MemStar.refl _) (MemStep.runOn hl)⟩
  | mem hm => exact ⟨Sys5Star.refl _, MemStar.tail (MemStar.refl _) (memOwn_step hm)⟩
  | leave hgone => exact ⟨Sys5Star.refl _, MemStar.tail (MemStar.refl _) MemStep.leave⟩

theorem sys6Star_proj {a b : Sys6} (h : Sys6Star a b) : Sys5Star a.k5 b.k5 ∧ MemStar a.m b.m := by
  induction h with
  | refl => exact ⟨Sys5Star.refl _, MemStar.refl _⟩
  | tail _ hs ih =>
    obtain ⟨h1, h2⟩ := sys6Step_proj hs
    exact ⟨sys5Star_trans ih.1 h1, memStar_trans ih.2 h2⟩

theorem j6_sys5_reachable {s : Sys6} (h : Sys6Reachable s) : Sys5Reachable s.k5 := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact (sys6Star_proj hs).1

theorem j6_mem_reachable {s : Sys6} (h : Sys6Reachable s) : MemReachable s.m := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact ⟨kind, arenaOf, confined, (sys6Star_proj hs).2⟩

/-! ## Memory, IPC and the scheduler agree -/

structure Inv6 (s : Sys6) : Prop where
  agree : MemAgree s.k5.k4.k3.k.i s.m
  cover : Cover s.k5.h s.m

theorem memOwn_stage {a b : Mem} (h : MemOwn a b) : b.stage = a.stage ∧ b.running = a.running := by
  cases h <;> exact ⟨rfl, rfl⟩

theorem inv6_init (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) :
    Inv6 (Sys6.init kind arenaOf confined) where
  agree := by
    intro t
    simp [Sys6.init, Mem.boot, Sys5.init, Sys4.init, Sys3.init, Sys.init, Ipc.init]
  cover := by
    intro c t h
    simp [Sys6.init, Sys5.init, Sch.boot] at h

theorem inv6_step {s s' : Sys6} (hI : Inv6 s) (h : Sys6Step s s') : Inv6 s' := by
  cases h with
  | @quiet k5' h hd hc =>
    refine ⟨?_, ?_⟩
    · intro t
      have hx := congrFun hd t
      simp only [deadSet, decide_eq_decide] at hx
      exact (hI.agree t).trans (not_congr hx.symm)
    · intro c t ht; exact hI.cover c t (hc c t ht)
  | life h hm ha hcv => exact ⟨ha, hcv⟩
  | @pick c t hv hr hc hfree hl =>
    refine ⟨fun x => hI.agree x, ?_⟩
    intro c' x hx
    dsimp only at hx ⊢
    by_cases hxt : x = t
    · subst hxt; simp
    · rw [upd_other _ _ hxt]
      by_cases hcc : c' = c
      · subst hcc; simp at hx; exact absurd hx.symm hxt
      · rw [upd_other _ _ hcc] at hx; exact hI.cover c' x hx
  | @mem m' hm =>
    obtain ⟨hst, hrun⟩ := memOwn_stage hm
    refine ⟨?_, ?_⟩
    · intro t; dsimp only; rw [hst]; exact hI.agree t
    · intro c t ht; dsimp only; rw [hrun]; exact hI.cover c t ht
  | @leave u hgone =>
    refine ⟨fun x => hI.agree x, ?_⟩
    intro c t ht
    dsimp only at ht ⊢
    have htu : t ≠ u := by intro e; subst e; exact hgone c ht
    rw [upd_other _ _ htu]; exact hI.cover c t ht

theorem j6_inv {s : Sys6} (h : Sys6Reachable s) : Inv6 s := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  suffices ∀ {a b : Sys6}, Sys6Star a b → Inv6 a → Inv6 b from this hs (inv6_init kind arenaOf confined)
  intro a b hs ha
  induction hs with
  | refl => exact ha
  | tail _ hst ih => exact inv6_step ih hst

theorem j6_mem_agree {s : Sys6} (h : Sys6Reachable s) : MemAgree s.k5.k4.k3.k.i s.m := (j6_inv h).agree

theorem j6_cover {s : Sys6} (h : Sys6Reachable s) : Cover s.k5.h s.m := (j6_inv h).cover

/-- **Reclamation waits for quiescence, across the join** (CLAUDE.md 10.5): wherever memory may reclaim a dead
task - it sees no core running or leaving it - the scheduler has no core on that task. -/
theorem j6_reclaim_quiescent {s : Sys6} (h : Sys6Reachable s) {u : TaskId} (hr : s.m.running u = false) (c : Core) :
    s.k5.h.cur c ≠ some u := by
  intro hc
  have := j6_cover h c u hc
  rw [hr] at this; cases this

end MISCIS
