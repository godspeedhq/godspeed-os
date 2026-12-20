/-
  MISCIS/Proofs/Sched.lean - what holds of every reachable scheduler state (SCH-L1 to SCH-L3).

  `SchInv` has four parts. Three hold of the kernel before and after the D37 change:
  1. `pinned`    - a core is on a task only if the task is pinned to that core, in use, and committed.
  2. `curState`  - a task a core is on is Running, or Dead and not yet left.
  3. `freshDead` - a reserved, uncommitted slot is in use and Dead.
  One holds only with the change (`fixed = true`, `reserve_task_slot` clearing the two IPC records):
  4. `freshClean` - a freshly reserved slot holds no call-await and no blocked send.
-/
import MISCIS.Sched

namespace MISCIS

structure SchInv (s : Sch) : Prop where
  pinned     : ∀ c t, s.cur c = some t → s.core t = c ∧ s.valid t = true ∧ s.fresh t = false
  curState   : ∀ c t, s.cur c = some t → s.st t = .running ∨ s.st t = .dead
  freshDead  : ∀ t, s.fresh t = true → s.valid t = true ∧ s.st t = .dead
  freshClean : s.fixed = true → ∀ t, s.fresh t = true → s.callAw t = 0 ∧ s.blkRec t = false

theorem schInv_boot (fixed : Bool) : SchInv (Sch.boot fixed) where
  pinned     := by intro c t h; simp [Sch.boot] at h
  curState   := by intro c t h; simp [Sch.boot] at h
  freshDead  := by intro t h; simp [Sch.boot] at h
  freshClean := by intro _ t h; simp [Sch.boot] at h

/-- A task a core is on is not free and not fresh. -/
theorem cur_valid {s : Sch} (hI : SchInv s) {c : Core} {t : TaskId} (h : s.cur c = some t) :
    s.valid t = true ∧ s.fresh t = false := (hI.pinned c t h).2

theorem upd_ne {α β : Type} [DecidableEq α] {f : α → β} {a x : α} {b : β} (h : x ≠ a) : upd f a b x = f x :=
  upd_other _ _ h

theorem schInv_step {s s' : Sch} (hI : SchInv s) (h : SchStep s s') : SchInv s' := by
  cases h with
  | @reserve t c hv =>
    have hnc : ∀ c', s.cur c' ≠ some t := fun c' hc => by rw [(cur_valid hI hc).1] at hv; cases hv
    refine ⟨?_, ?_, ?_, ?_⟩
    · intro c' u hc; dsimp only at hc ⊢
      have hu : u ≠ t := fun e => hnc c' (e ▸ hc)
      rw [upd_ne hu, upd_ne hu, upd_ne hu]; exact hI.pinned c' u hc
    · intro c' u hc; dsimp only at hc ⊢
      have hu : u ≠ t := fun e => hnc c' (e ▸ hc)
      rw [upd_ne hu]; exact hI.curState c' u hc
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; simp
      · rw [upd_ne he] at hu; rw [upd_ne he, upd_ne he]; exact hI.freshDead u hu
    · intro hfx u hu; dsimp only at hfx hu ⊢
      rw [hfx]; simp only [↓reduceIte]
      by_cases he : u = t
      · subst he; simp
      · rw [upd_ne he] at hu; rw [upd_ne he, upd_ne he]; exact hI.freshClean hfx u hu
  | @commit t hv hf =>
    have hnc : ∀ c', s.cur c' ≠ some t := fun c' hc => by rw [(cur_valid hI hc).2] at hf; cases hf
    refine ⟨?_, ?_, ?_, ?_⟩
    · intro c' u hc; dsimp only at hc ⊢
      have hu : u ≠ t := fun e => hnc c' (e ▸ hc)
      rw [upd_ne hu]; exact hI.pinned c' u hc
    · intro c' u hc; dsimp only at hc ⊢
      have hu : u ≠ t := fun e => hnc c' (e ▸ hc)
      rw [upd_ne hu]; exact hI.curState c' u hc
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u hu; dsimp only at hu
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; exact hI.freshClean hfx u hu
  | @abort t hv hf =>
    have hnc : ∀ c', s.cur c' ≠ some t := fun c' hc => by rw [(cur_valid hI hc).2] at hf; cases hf
    refine ⟨?_, hI.curState, ?_, ?_⟩
    · intro c' u hc; dsimp only at hc ⊢
      have hu : u ≠ t := fun e => hnc c' (e ▸ hc)
      rw [upd_ne hu, upd_ne hu]; exact hI.pinned c' u hc
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u hu; dsimp only at hu
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; exact hI.freshClean hfx u hu
  | @pick c t hv hr hc hfree =>
    have hnf : s.fresh t = false := by
      cases hft : s.fresh t with
      | false => rfl
      | true => have := (hI.freshDead t hft).2; rw [hr] at this; cases this
    refine ⟨?_, ?_, ?_, hI.freshClean⟩
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'; subst hc'; exact ⟨hc, hv, hnf⟩
      · rw [upd_ne hcc] at hc'; exact hI.pinned c' u hc'
    · intro c' u hc'; dsimp only at hc' ⊢
      by_cases hcc : c' = c
      · subst hcc; simp at hc'; subst hc'; simp
      · rw [upd_ne hcc] at hc'
        by_cases hu : u = t
        · subst hu; simp
        · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; rw [hnf] at hu; cases hu
      · rw [upd_ne he]; exact hI.freshDead u hu
  | @preempt c t hcur hr =>
    refine ⟨?_, ?_, ?_, hI.freshClean⟩
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.pinned c' u hc'
    · intro c' u hc'; dsimp only at hc' ⊢
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'
        by_cases hu : u = t
        · subst hu
          exact absurd ((hI.pinned c' u hc').1.symm.trans (hI.pinned c u hcur).1) hcc
        · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; have := (hI.freshDead u hu).2; rw [hr] at this; cases this
      · rw [upd_ne he]; exact hI.freshDead u hu
  | @block c t hcur hr =>
    refine ⟨?_, ?_, ?_, hI.freshClean⟩
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.pinned c' u hc'
    · intro c' u hc'; dsimp only at hc' ⊢
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'
        by_cases hu : u = t
        · subst hu
          exact absurd ((hI.pinned c' u hc').1.symm.trans (hI.pinned c u hcur).1) hcc
        · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; have := (hI.freshDead u hu).2; rw [hr] at this; cases this
      · rw [upd_ne he]; exact hI.freshDead u hu
  | @wake t hv hb =>
    refine ⟨hI.pinned, ?_, ?_, hI.freshClean⟩
    · intro c' u hc'; dsimp only
      by_cases hu : u = t
      · subst hu
        rcases hI.curState c' u hc' with h | h <;> rw [hb] at h <;> cases h
      · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only
      by_cases he : u = t
      · subst he; have := (hI.freshDead u hu).2; rw [hb] at this; cases this
      · rw [upd_ne he]; exact hI.freshDead u hu
  | @own c t hcur d b a r =>
    have hvt := cur_valid hI hcur
    refine ⟨hI.pinned, hI.curState, hI.freshDead, ?_⟩
    intro hfx u hu; dsimp only
    by_cases he : u = t
    · subst he; rw [hvt.2] at hu; cases hu
    · rw [upd_ne he, upd_ne he]; exact hI.freshClean hfx u hu
  | deliver _ => exact ⟨hI.pinned, hI.curState, hI.freshDead, hI.freshClean⟩
  | @kill t hv hnd hf =>
    refine ⟨hI.pinned, ?_, ?_, hI.freshClean⟩
    · intro c' u hc'; dsimp only
      by_cases hu : u = t
      · subst hu; simp
      · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hf] at hu; cases hu
      · rw [upd_ne he]; exact hI.freshDead u hu
  | @tidy t hv hd hf =>
    refine ⟨hI.pinned, hI.curState, hI.freshDead, ?_⟩
    intro hfx u hu; dsimp only
    by_cases he : u = t
    · subst he; rw [hf] at hu; cases hu
    · rw [upd_ne he, upd_ne he]; exact hI.freshClean hfx u hu
  | @leave c t hcur hd =>
    refine ⟨?_, ?_, hI.freshDead, hI.freshClean⟩
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.pinned c' u hc'
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.curState c' u hc'
  | @release t hv hd hf ht hgone =>
    refine ⟨?_, hI.curState, ?_, hI.freshClean⟩
    · intro c' u hc'; dsimp only
      have hu : u ≠ t := fun e => hgone c' (e ▸ hc')
      rw [upd_ne hu]; exact hI.pinned c' u hc'
    · intro u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hf] at hu; cases hu
      · rw [upd_ne he]; exact hI.freshDead u hu

theorem schInv_star {a b : Sch} (h : SchStar a b) (ha : SchInv a) : SchInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact schInv_step ih hs

theorem schInv_reachable {s : Sch} (h : SchReachable s) : SchInv s := by
  obtain ⟨fixed, hs⟩ := h
  exact schInv_star hs (schInv_boot fixed)

/-- `fixed` never changes. -/
theorem fixed_const {s s' : Sch} (h : SchStep s s') : s'.fixed = s.fixed := by cases h <;> rfl

/-! ## The milestone theorems, stated for a reader -/

/-- SCH-L1. Dead is final within a life: the only step that takes a slot from Dead to anything else is the commit
of a slot just reserved. `wake_by_slot` and the scheduler leave a Dead task alone. -/
theorem dead_stays_dead {s s' : Sch} (h : SchStep s s') {t : TaskId} (hd : s.st t = .dead)
    (h' : s'.st t ≠ .dead) : s.fresh t = true := by
  cases h with
  | @commit u _ hf =>
    by_cases he : t = u
    · subst he; exact hf
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | @reserve u c _ =>
    by_cases he : t = u
    · subst he; exact absurd (by dsimp only; simp) h'
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | @pick c u _ hr _ _ =>
    by_cases he : t = u
    · subst he; rw [hd] at hr; cases hr
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | @preempt c u _ hr =>
    by_cases he : t = u
    · subst he; rw [hd] at hr; cases hr
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | @block c u _ hr =>
    by_cases he : t = u
    · subst he; rw [hd] at hr; cases hr
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | @wake u _ hb =>
    by_cases he : t = u
    · subst he; rw [hd] at hb; cases hb
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | @kill u _ _ _ =>
    by_cases he : t = u
    · subst he; exact absurd (by dsimp only; simp) h'
    · exact absurd (by dsimp only; rw [upd_ne he]; exact hd) h'
  | abort => exact absurd hd h'
  | own => exact absurd hd h'
  | deliver => exact absurd hd h'
  | tidy => exact absurd hd h'
  | leave => exact absurd hd h'
  | release => exact absurd hd h'

/-- SCH-L2. A core runs a task only if the task is pinned to it - so a task runs on one core, its own, and never
migrates. -/
theorem runs_on_pinned {s : Sch} (h : SchReachable s) {c : Core} {t : TaskId} (hc : s.cur c = some t) :
    s.core t = c :=
  ((schInv_reachable h).pinned c t hc).1

theorem one_core {s : Sch} (h : SchReachable s) {c c' : Core} {t : TaskId} (hc : s.cur c = some t)
    (hc' : s.cur c' = some t) : c = c' :=
  (runs_on_pinned h hc).symm.trans (runs_on_pinned h hc')

/-- Only `reserve` takes a slot from free to in use. -/
theorem only_reserve_validates {s s' : Sch} (h : SchStep s s') {t : TaskId} (h0 : s.valid t = false)
    (h1 : s'.valid t = true) : ∃ c, s' =
      { s with
        valid := upd s.valid t true, fresh := upd s.fresh t true,
        core := upd s.core t c, st := upd s.st t .dead, wakeP := upd s.wakeP t false,
        deadline := upd s.deadline t 0, badge := upd s.badge t 0, pend := upd s.pend t 0,
        callAw := if s.fixed then upd s.callAw t 0 else s.callAw,
        blkRec := if s.fixed then upd s.blkRec t false else s.blkRec } := by
  cases h with
  | @reserve u c _ =>
    by_cases he : t = u
    · subst he; exact ⟨c, rfl⟩
    · dsimp only at h1; rw [upd_ne he, h0] at h1; cases h1
  | @abort u _ _ =>
    by_cases he : t = u
    · subst he; dsimp only at h1; simp at h1
    · dsimp only at h1; rw [upd_ne he, h0] at h1; cases h1
  | @release u _ _ _ _ _ =>
    by_cases he : t = u
    · subst he; dsimp only at h1; simp at h1
    · dsimp only at h1; rw [upd_ne he, h0] at h1; cases h1
  | commit => rw [h0] at h1; cases h1
  | pick => rw [h0] at h1; cases h1
  | preempt => rw [h0] at h1; cases h1
  | block => rw [h0] at h1; cases h1
  | wake => rw [h0] at h1; cases h1
  | own => rw [h0] at h1; cases h1
  | deliver => rw [h0] at h1; cases h1
  | kill => rw [h0] at h1; cases h1
  | tidy => rw [h0] at h1; cases h1
  | leave => rw [h0] at h1; cases h1

/-- SCH-L3, the four records `reserve_task_slot` always reset: a slot that becomes in use starts with no wake flag,
no deadline, no badge and no pending capability from its previous life. -/
theorem reserve_resets {s s' : Sch} (h : SchStep s s') {t : TaskId} (h0 : s.valid t = false)
    (h1 : s'.valid t = true) :
    s'.wakeP t = false ∧ s'.deadline t = 0 ∧ s'.badge t = 0 ∧ s'.pend t = 0 := by
  obtain ⟨c, rfl⟩ := only_reserve_validates h h0 h1
  simp

/-- SCH-L3, the two IPC records, for the kernel WITH the D37 change: a slot that becomes in use carries no call-await
and no blocked send from its previous life. Tests/Sched.lean shows this fails for the kernel before the change. -/
theorem reserve_inherits_nothing {s s' : Sch} (hfx : s.fixed = true) (h : SchStep s s') {t : TaskId}
    (h0 : s.valid t = false) (h1 : s'.valid t = true) : s'.callAw t = 0 ∧ s'.blkRec t = false := by
  obtain ⟨c, rfl⟩ := only_reserve_validates h h0 h1
  simp [hfx]

end MISCIS
