/-
  MISCIS/Proofs/KillAct.lean - every death has a cause the kernel names.

  The capability model lets any live task die at any step (`Step.kill`, its assumption about faults). With actors
  (`MISCIS/StepAct.lean`) a death is the victim's own step - a fault on its core, or `Exit` - or a `Kill` by a holder
  of SERVICE_CONTROL, which are the kernel's three paths to `kill_task_by_slot`. Here, in the joined kernel with
  actors, whoever causes a death is running on a core, and is the victim or holds SERVICE_CONTROL with WRITE
  (`j5a_death_by`, and of all six together `j6a_death_by`). So no task dies while nothing that may end it is running.
-/
import MISCIS.Proofs.JoinMemAct

namespace MISCIS
open Rights

/-- A tagged capability step that ends a live task names it, or a SERVICE_CONTROL holder. -/
theorem stepAct_death {s c' : State} {o : Option TaskId} (h : StepAct s c' o) {t : TaskId}
    (hl : (s.tasks t).live = true) (hd : (c'.tasks t).live = false) :
    o = some t ∨ ∃ k, o = some k ∧ Holds s k SERVICE_CONTROL WRITE := by
  cases h with
  | @killSelf t' ge cn dg _ _ =>
    by_cases ht : t = t'
    · subst ht; exact Or.inl rfl
    · simp [killState, upd, ht, hl] at hd
  | @killBy k t' ge cn dg hk _ _ =>
    by_cases ht : t = t'
    · subst ht; exact Or.inr ⟨k, rfl, hk⟩
    · simp [killState, upd, ht, hl] at hd
  | refuse => rw [hl] at hd; cases hd
  | derive => simp [hl] at hd
  | remove => simp [hl] at hd
  | spendOnce => simp [hl] at hd
  | transfer => simp [hl] at hd
  | transferDrop => simp [hl] at hd
  | acquire => simp [hl] at hd
  | resourceMint => simp [State.setRes, hl] at hd
  | resourceRevoke => simp [State.setRes, hl] at hd
  | @spawn t' u i j sc e nm peers P ct _ _ _ hu _ _ _ _ _ _ _ =>
    by_cases htu : t = u
    · subst htu; rw [hl] at hu; cases hu
    · by_cases htt : t = t'
      · subst htt; simp [upd, hl] at hd
      · simp [upd, htu, htt, hl] at hd
  | @supervisor u e ct _ hu _ _ _ =>
    by_cases htu : t = u
    · subst htu; rw [hl] at hu; cases hu
    · simp [upd, htu, hl] at hd

/-! ## Where a joined step's capability change comes from -/

theorem sysAct_cap {s s' : Sys} {o : Option TaskId} (h : SysAct s s' o) : s'.c = s.c ∨ StepAct s.c s'.c o := by
  cases h with
  | life h => exact Or.inr h
  | _ => exact Or.inl rfl

theorem sys3Act_cap {s s' : Sys3} {o : Option TaskId} (h : Sys3Act s s' o) :
    s'.k.c = s.k.c ∨ StepAct s.k.c s'.k.c o := by
  cases h with
  | life h => exact Or.inr h
  | ipcOnly h => exact sysAct_cap h
  | _ => exact Or.inl rfl

theorem sys4Act_cap {s s' : Sys4} {o : Option TaskId} (h : Sys4Act s s' o) :
    s'.k3.k.c = s.k3.k.c ∨ StepAct s.k3.k.c s'.k3.k.c o := by
  cases h with
  | quiet h => exact sys3Act_cap h
  | life h => exact sys3Act_cap h
  | _ => exact Or.inl rfl

/-! ## Every death has a running cause -/

/-- **In the joined kernel with actors, a step that ends a live task is made by a task running on a core - the
victim itself, or a holder of SERVICE_CONTROL with WRITE.** -/
theorem j5a_death_by {s s' : Sys5} {o : Option TaskId} (h : Sys5aStep s s' o) {t : TaskId}
    (hl : (s.k4.k3.k.c.tasks t).live = true) (hd : (s'.k4.k3.k.c.tasks t).live = false) :
    ∃ a, o = some a ∧ OnCore s.h a ∧ (a = t ∨ Holds s.k4.k3.k.c a SERVICE_CONTROL WRITE) := by
  have key : ∀ {k4' : Sys4}, Sys4Act s.k4 k4' o → (k4'.k3.k.c.tasks t).live = false →
      (∀ a, o = some a → OnCore s.h a) →
      ∃ a, o = some a ∧ OnCore s.h a ∧ (a = t ∨ Holds s.k4.k3.k.c a SERVICE_CONTROL WRITE) := by
    intro k4' h4 hd' hrun
    rcases sys4Act_cap h4 with he | hst
    · rw [he, hl] at hd'; cases hd'
    · rcases stepAct_death hst hl hd' with ho | ⟨k, ho, hk⟩
      · exact ⟨t, ho, hrun t ho, Or.inl rfl⟩
      · exact ⟨k, ho, hrun k ho, Or.inr hk⟩
  cases h with
  | quiet h4 _ hrun => exact key h4 hd hrun
  | life h4 _ _ hrun => exact key h4 hd hrun
  | sched => rw [hl] at hd; cases hd

/-- ... and so of all six responsibilities together. -/
theorem j6a_death_by {s s' : Sys6} (h : Sys6aStep s s') {t : TaskId}
    (hl : (s.k5.k4.k3.k.c.tasks t).live = true) (hd : (s'.k5.k4.k3.k.c.tasks t).live = false) :
    ∃ a, OnCore s.k5.h a ∧ (a = t ∨ Holds s.k5.k4.k3.k.c a SERVICE_CONTROL WRITE) := by
  rcases sys6aStep_k5 h with he | ⟨o, h5⟩
  · rw [he, hl] at hd; cases hd
  · obtain ⟨a, _, hon, hw⟩ := j5a_death_by h5 hl hd
    exact ⟨a, hon, hw⟩

end MISCIS
