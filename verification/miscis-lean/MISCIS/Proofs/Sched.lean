/-
  MISCIS/Proofs/Sched.lean - what holds of every reachable scheduler state (SCH-L1 to SCH-L3).

  `SchInv` has seven parts. Four hold of the kernel as it is:
  1. `pinned`    - a core is on a task only if the task is pinned to that core, in use, and committed.
  2. `curState`  - a task a core is on is Running, or Dead and not yet left.
  3. `freshDead` - a reserved, uncommitted slot is in use and Dead.
  4. `fixedC`    - (bookkeeping) the `fixed` flag never changes.
  Three hold only with the proposed kill-path change (`fixed = true`):
  5. `clean`      - a free slot holds no call-await and no blocked send.
  6. `freshClean` - nor does a freshly reserved one.
  7. `tidyClean`  - once the kill path has tidied a dead task, no core is on it, and its records are clear.
-/
import MISCIS.Sched

namespace MISCIS

structure SchInv (s : Sch) : Prop where
  pinned     : ∀ c t, s.cur c = some t → s.core t = c ∧ s.valid t = true ∧ s.fresh t = false
  curState   : ∀ c t, s.cur c = some t → s.st t = .running ∨ s.st t = .dead
  freshDead  : ∀ t, s.fresh t = true → s.valid t = true ∧ s.st t = .dead
  clean      : s.fixed = true → ∀ t, s.valid t = false → s.callAw t = 0 ∧ s.blkRec t = false
  freshClean : s.fixed = true → ∀ t, s.fresh t = true → s.callAw t = 0 ∧ s.blkRec t = false
  tidyClean  : s.fixed = true → ∀ t, s.tidied t = true → s.st t = .dead → s.fresh t = false →
                 s.valid t = true → (∀ c, s.cur c ≠ some t) ∧ s.callAw t = 0 ∧ s.blkRec t = false

theorem schInv_boot (fixed : Bool) : SchInv (Sch.boot fixed) where
  pinned     := by intro c t h; simp [Sch.boot] at h
  curState   := by intro c t h; simp [Sch.boot] at h
  freshDead  := by intro t h; simp [Sch.boot] at h
  clean      := by intro _ t _; simp [Sch.boot]
  freshClean := by intro _ t h; simp [Sch.boot] at h
  tidyClean  := by intro _ t h; simp [Sch.boot] at h

/-- A task a core is on is not free and not fresh. -/
theorem cur_valid {s : Sch} (hI : SchInv s) {c : Core} {t : TaskId} (h : s.cur c = some t) :
    s.valid t = true ∧ s.fresh t = false := (hI.pinned c t h).2

theorem upd_ne {α β : Type} [DecidableEq α] {f : α → β} {a x : α} {b : β} (h : x ≠ a) : upd f a b x = f x :=
  upd_other _ _ h

theorem schInv_step {s s' : Sch} (hI : SchInv s) (h : SchStep s s') : SchInv s' := by
  cases h with
  | @reserve t c hv =>
    have hnc : ∀ c', s.cur c' ≠ some t := fun c' hc => by rw [(cur_valid hI hc).1] at hv; cases hv
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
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
    · intro hfx u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; exact hI.clean hfx u hu
    · intro hfx u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; exact hI.clean hfx u hv
      · rw [upd_ne he] at hu; exact hI.freshClean hfx u hu
    · intro hfx u ht hd hf hvu; dsimp only at hd hf hvu ⊢
      by_cases he : u = t
      · subst he; simp at hf
      · rw [upd_ne he] at hd hf hvu; exact hI.tidyClean hfx u ht hd hf hvu
  | @commit t hv hf =>
    have hnc : ∀ c', s.cur c' ≠ some t := fun c' hc => by rw [(cur_valid hI hc).2] at hf; cases hf
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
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
    · exact hI.clean
    · intro hfx u hu; dsimp only at hu
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; exact hI.freshClean hfx u hu
    · intro hfx u ht hd hf' hvu; dsimp only at ht hd hf' hvu ⊢
      by_cases he : u = t
      · subst he; simp at ht
      · rw [upd_ne he] at ht hd hf'; exact hI.tidyClean hfx u ht hd hf' hvu
  | @abort t hv hf =>
    have hnc : ∀ c', s.cur c' ≠ some t := fun c' hc => by rw [(cur_valid hI hc).2] at hf; cases hf
    refine ⟨?_, hI.curState, ?_, ?_, ?_, ?_⟩
    · intro c' u hc; dsimp only at hc ⊢
      have hu : u ≠ t := fun e => hnc c' (e ▸ hc)
      rw [upd_ne hu, upd_ne hu]; exact hI.pinned c' u hc
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u hu; dsimp only at hu
      by_cases he : u = t
      · subst he; exact hI.freshClean hfx u hf
      · rw [upd_ne he] at hu; exact hI.clean hfx u hu
    · intro hfx u hu; dsimp only at hu
      by_cases he : u = t
      · subst he; simp at hu
      · rw [upd_ne he] at hu; exact hI.freshClean hfx u hu
    · intro hfx u ht hd hf' hvu; dsimp only at hf' hvu
      by_cases he : u = t
      · subst he; simp at hvu
      · rw [upd_ne he] at hf' hvu; exact hI.tidyClean hfx u ht hd hf' hvu
  | @pick c t hv hr hc hfree =>
    have hnf : s.fresh t = false := by
      cases hft : s.fresh t with
      | false => rfl
      | true => have := (hI.freshDead t hft).2; rw [hr] at this; cases this
    refine ⟨?_, ?_, ?_, hI.clean, hI.freshClean, ?_⟩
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
    · intro hfx u ht hd hf' hvu; dsimp only at hd ⊢
      by_cases he : u = t
      · subst he; simp at hd
      · rw [upd_ne he] at hd
        obtain ⟨hgone, h1, h2⟩ := hI.tidyClean hfx u ht hd hf' hvu
        refine ⟨fun c' hc' => ?_, h1, h2⟩
        by_cases hcc : c' = c
        · subst hcc; simp at hc'; exact he hc'.symm
        · rw [upd_ne hcc] at hc'; exact hgone c' hc'
  | @preempt c t hcur hr =>
    refine ⟨?_, ?_, ?_, hI.clean, hI.freshClean, ?_⟩
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.pinned c' u hc'
    · intro c' u hc'; dsimp only at hc' ⊢
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'
        by_cases hu : u = t
        · subst hu; have := hI.pinned c' u hc'
          have h2 := hI.pinned c u hcur
          exact absurd (this.1.symm.trans h2.1) hcc
        · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; have := (hI.freshDead u hu).2; rw [hr] at this; cases this
      · rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u ht hd hf' hvu; dsimp only at hd ⊢
      by_cases he : u = t
      · subst he; simp at hd
      · rw [upd_ne he] at hd
        obtain ⟨hgone, h1, h2⟩ := hI.tidyClean hfx u ht hd hf' hvu
        refine ⟨fun c' hc' => ?_, h1, h2⟩
        by_cases hcc : c' = c
        · subst hcc; simp at hc'
        · rw [upd_ne hcc] at hc'; exact hgone c' hc'
  | @block c t hcur hr =>
    refine ⟨?_, ?_, ?_, hI.clean, hI.freshClean, ?_⟩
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
          have h1 := hI.pinned c' u hc'
          have h2 := hI.pinned c u hcur
          exact absurd (h1.1.symm.trans h2.1) hcc
        · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only at hu ⊢
      by_cases he : u = t
      · subst he; have := (hI.freshDead u hu).2; rw [hr] at this; cases this
      · rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u ht hd hf' hvu; dsimp only at hd ⊢
      by_cases he : u = t
      · subst he; simp at hd
      · rw [upd_ne he] at hd
        obtain ⟨hgone, h1, h2⟩ := hI.tidyClean hfx u ht hd hf' hvu
        refine ⟨fun c' hc' => ?_, h1, h2⟩
        by_cases hcc : c' = c
        · subst hcc; simp at hc'
        · rw [upd_ne hcc] at hc'; exact hgone c' hc'
  | @wake t hv hb =>
    refine ⟨hI.pinned, ?_, ?_, hI.clean, hI.freshClean, ?_⟩
    · intro c' u hc'; dsimp only
      by_cases hu : u = t
      · subst hu
        rcases hI.curState c' u hc' with h | h <;> rw [hb] at h <;> cases h
      · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only
      by_cases he : u = t
      · subst he; have := (hI.freshDead u hu).2; rw [hb] at this; cases this
      · rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u ht hd hf' hvu; dsimp only at hd
      by_cases he : u = t
      · subst he; simp at hd
      · rw [upd_ne he] at hd; exact hI.tidyClean hfx u ht hd hf' hvu
  | @own c t hcur d b a r =>
    have hvt := cur_valid hI hcur
    refine ⟨hI.pinned, hI.curState, hI.freshDead, ?_, ?_, ?_⟩
    · intro hfx u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hvt.1] at hu; cases hu
      · rw [upd_ne he, upd_ne he]; exact hI.clean hfx u hu
    · intro hfx u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hvt.2] at hu; cases hu
      · rw [upd_ne he, upd_ne he]; exact hI.freshClean hfx u hu
    · intro hfx u ht hd hf' hvu; dsimp only
      by_cases he : u = t
      · subst he
        exact absurd hcur ((hI.tidyClean hfx u ht hd hf' hvu).1 c)
      · rw [upd_ne he, upd_ne he]; exact hI.tidyClean hfx u ht hd hf' hvu
  | deliver _ => exact ⟨hI.pinned, hI.curState, hI.freshDead, hI.clean, hI.freshClean, hI.tidyClean⟩
  | @kill t hv hnd hf =>
    refine ⟨hI.pinned, ?_, ?_, hI.clean, hI.freshClean, ?_⟩
    · intro c' u hc'; dsimp only
      by_cases hu : u = t
      · subst hu; simp
      · rw [upd_ne hu]; exact hI.curState c' u hc'
    · intro u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hf] at hu; cases hu
      · rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u ht hd hf' hvu; dsimp only at ht hd
      by_cases he : u = t
      · subst he; simp at ht
      · rw [upd_ne he] at ht hd; exact hI.tidyClean hfx u ht hd hf' hvu
  | @tidy t hv hd hf hgone =>
    refine ⟨hI.pinned, hI.curState, hI.freshDead, ?_, ?_, ?_⟩
    · intro hfx u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hv] at hu; cases hu
      · rw [upd_ne he, upd_ne he]; exact hI.clean hfx u hu
    · intro hfx u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hf] at hu; cases hu
      · rw [upd_ne he, upd_ne he]; exact hI.freshClean hfx u hu
    · intro hfx u ht hd' hf' hvu; dsimp only at ht ⊢
      by_cases he : u = t
      · subst he; exact ⟨hgone hfx, by simp, by simp⟩
      · rw [upd_ne he] at ht; rw [upd_ne he, upd_ne he]; exact hI.tidyClean hfx u ht hd' hf' hvu
  | @leave c t hcur hd =>
    refine ⟨?_, ?_, hI.freshDead, hI.clean, hI.freshClean, ?_⟩
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.pinned c' u hc'
    · intro c' u hc'; dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hI.curState c' u hc'
    · intro hfx u ht hd' hf' hvu
      obtain ⟨hg, h1, h2⟩ := hI.tidyClean hfx u ht hd' hf' hvu
      refine ⟨fun c' hc' => ?_, h1, h2⟩
      dsimp only at hc'
      by_cases hcc : c' = c
      · subst hcc; simp at hc'
      · rw [upd_ne hcc] at hc'; exact hg c' hc'
  | @release t hv hd hf ht hgone =>
    refine ⟨?_, hI.curState, ?_, ?_, hI.freshClean, ?_⟩
    · intro c' u hc'; dsimp only
      have hu : u ≠ t := fun e => hgone c' (e ▸ hc')
      rw [upd_ne hu]; exact hI.pinned c' u hc'
    · intro u hu; dsimp only
      by_cases he : u = t
      · subst he; rw [hf] at hu; cases hu
      · rw [upd_ne he]; exact hI.freshDead u hu
    · intro hfx u hu; dsimp only at hu
      by_cases he : u = t
      · subst he; exact (hI.tidyClean hfx u ht hd hf hv).2
      · rw [upd_ne he] at hu; exact hI.clean hfx u hu
    · intro hfx u ht' hd' hf' hvu; dsimp only at hvu
      by_cases he : u = t
      · subst he; simp at hvu
      · rw [upd_ne he] at hvu; exact hI.tidyClean hfx u ht' hd' hf' hvu

theorem schInv_star {a b : Sch} (h : SchStar a b) (ha : SchInv a) : SchInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact schInv_step ih hs

theorem schInv_reachable {s : Sch} (h : SchReachable s) : SchInv s := by
  obtain ⟨fixed, hs⟩ := h
  exact schInv_star hs (schInv_boot fixed)

/-- `fixed` never changes. -/
theorem fixed_const {s s' : Sch} (h : SchStep s s') : s'.fixed = s.fixed := by cases h <;> rfl

theorem fixed_star {a b : Sch} (h : SchStar a b) : b.fixed = a.fixed := by
  induction h with
  | refl => rfl
  | tail _ hs ih => rw [fixed_const hs, ih]

/-! ## The milestone theorems, stated for a reader -/

/-- SCH-L1. Dead is final within a life: the only step that takes a slot in use from Dead to anything else is the
commit of a slot just reserved. `wake_by_slot` and the scheduler leave a Dead task alone. -/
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

/-- SCH-L3, the four records `reserve_task_slot` resets: a slot that becomes in use starts with no wake flag, no
deadline, no badge and no pending capability from its previous life. True of the kernel as it is. -/
theorem reserve_resets {s s' : Sch} (h : SchStep s s') {t : TaskId} (h0 : s.valid t = false)
    (h1 : s'.valid t = true) :
    s'.wakeP t = false ∧ s'.deadline t = 0 ∧ s'.badge t = 0 ∧ s'.pend t = 0 := by
  cases h with
  | @reserve u c _ =>
    by_cases he : t = u
    · subst he; simp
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

/-- SCH-L3, the two IPC records, WITH the proposed kill-path change: a slot that becomes in use carries no
call-await and no blocked send from its previous life. Tests/Sched.lean shows this fails for the kernel as it is. -/
theorem reserve_inherits_nothing {s s' : Sch} (hr : SchReachable s) (hfx : s.fixed = true) (h : SchStep s s')
    {t : TaskId} (h0 : s.valid t = false) (h1 : s'.valid t = true) :
    s'.callAw t = 0 ∧ s'.blkRec t = false := by
  have hI := schInv_reachable (s := s') (by obtain ⟨f, hs⟩ := hr; exact ⟨f, SchStar.tail hs h⟩)
  have hfx' : s'.fixed = true := by rw [fixed_const h]; exact hfx
  have hfr : s'.fresh t = true := by
    cases h with
    | @reserve u c _ =>
      by_cases he : t = u
      · subst he; simp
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
  exact hI.freshClean hfx' t hfr

end MISCIS
