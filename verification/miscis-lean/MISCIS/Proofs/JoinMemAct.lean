/-
  MISCIS/Proofs/JoinMemAct.lean - the whole joined kernel, with actors.

  1. `j6a_sys6_reachable` - every state reached with actors, the whole joined kernel reaches: every theorem of
     `MISCIS/Proofs/JoinMem.lean` and below holds.
  2. `j6a_sys5a_reachable` - its scheduling part is reached by the tagged scheduling join, so
     `j6a_syscall_running` holds: in the whole joined kernel, an IPC system call is made by a task the scheduler
     holds running, on its pinned core.
-/
import MISCIS.JoinMemAct
import MISCIS.Proofs.JoinMem
import MISCIS.Proofs.JoinSchedAct

namespace MISCIS

theorem memAct_own {a b : Mem} {o : Option TaskId} (h : MemAct a b o) : MemOwn a b := by
  cases h with
  | allocPage hl hf hwx => exact MemOwn.allocPage hl hf hwx
  | allocMem hl hf hb => exact MemOwn.allocMem hl hf hb
  | grantArena hl hk hc hcs hno => exact MemOwn.grantArena hl hk hc hcs hno
  | grantArenaHandover hl hk hc hcs hv hvl hvc => exact MemOwn.grantArenaHandover hl hk hc hcs hv hvl hvc
  | grantDev hl hk => exact MemOwn.grantDev hl hk
  | write hl hm hw => exact MemOwn.write hl hm hw
  | dmaWrite hh hconf => exact MemOwn.dmaWrite hh hconf

theorem sys6aStep_step {s s' : Sys6} (h : Sys6aStep s s') : Sys6Step s s' := by
  cases h with
  | quiet h hd hc => exact Sys6Step.quiet (sys5aStep_step h) hd hc
  | life h hm ha hcv => exact Sys6Step.life (sys5aStep_step h) hm ha hcv
  | pick hv hr hc hfree hl => exact Sys6Step.pick hv hr hc hfree hl
  | mem hm _ => exact Sys6Step.mem (memAct_own hm)
  | leave hgone => exact Sys6Step.leave hgone

/-- The scheduling part of a step: none, or one tagged step. -/
theorem sys6aStep_k5 {s s' : Sys6} (h : Sys6aStep s s') : s'.k5 = s.k5 ∨ ∃ o, Sys5aStep s.k5 s'.k5 o := by
  cases h with
  | quiet h => exact Or.inr ⟨_, h⟩
  | life h => exact Or.inr ⟨_, h⟩
  | pick hv hr hc hfree hl => exact Or.inr ⟨none, Sys5aStep.sched (SchOwn.pick hv hr hc hfree)⟩
  | mem => exact Or.inl rfl
  | leave => exact Or.inl rfl

theorem sys6aStar_proj {a b : Sys6} (h : Sys6aStar a b) : Sys6Star a b ∧ Sys5aStar a.k5 b.k5 := by
  induction h with
  | refl => exact ⟨Sys6Star.refl _, Sys5aStar.refl _⟩
  | tail _ hs ih =>
    refine ⟨Sys6Star.tail ih.1 (sys6aStep_step hs), ?_⟩
    rcases sys6aStep_k5 hs with he | ⟨o, h5⟩
    · rw [he]; exact ih.2
    · exact Sys5aStar.tail ih.2 h5

theorem sys6aStar_trans {a b c : Sys6} (h1 : Sys6aStar a b) (h2 : Sys6aStar b c) : Sys6aStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact Sys6aStar.tail ih hs

theorem j6a_sys6_reachable {s : Sys6} (h : Sys6aReachable s) : Sys6Reachable s := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact ⟨kind, arenaOf, confined, (sys6aStar_proj hs).1⟩

theorem j6a_sys5a_reachable {s : Sys6} (h : Sys6aReachable s) : Sys5aReachable s.k5 := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact (sys6aStar_proj hs).2

/-- **In the whole joined kernel, an IPC system call is made by a task the scheduler holds running, on the core it
is pinned to**: whatever tagged step with actor `t` the whole kernel takes from `s` (`quiet` or `life`). -/
theorem j6a_syscall_running {s : Sys6} {k5' : Sys5} {t : TaskId} (hR : Sys6aReachable s)
    (hact : Sys5aStep s.k5 k5' (some t)) (hr : s.k5.k4.k3.k.i.run t = .ready) :
    ∃ c, s.k5.h.cur c = some t ∧ s.k5.h.core t = c ∧ s.k5.h.st t = .running :=
  j5a_syscall_running (j6a_sys5a_reachable hR) hact hr

/-- **A task that writes its memory or allocates is on the core it is pinned to, and memory holds it running**:
whatever memory step with actor `t` the whole kernel takes from `s`. The scheduler may hold it running or dead (a
task marked dead still runs until its core leaves it, limitations item 3). -/
theorem j6a_mem_by {s : Sys6} {m' : Mem} {t : TaskId} (hR : Sys6aReachable s) (hm : MemAct s.m m' (some t))
    (hon : OnCore s.k5.h t) :
    ∃ c, s.k5.h.cur c = some t ∧ s.k5.h.core t = c ∧ s.m.running t = true ∧ s.m.acts t ∧
      Sys6aStep s ⟨s.k5, m'⟩ := by
  obtain ⟨c, hc⟩ := hon
  have hS : SchReachable s.k5.h := j5_sch_reachable (j5a_sys5_reachable (j6a_sys5a_reachable hR))
  have hI := schInv_reachable hS
  have hrun : s.m.running t = true := j6_cover (j6a_sys6_reachable hR) c t hc
  have hacts : s.m.acts t := by
    cases hm with
    | allocMem hl => exact hl
    | write hl => exact hl
  exact ⟨c, hc, (hI.pinned c t hc).1, hrun, hacts, Sys6aStep.mem hm (fun u hu => by cases hu; exact ⟨c, hc⟩)⟩

end MISCIS
