/-
  MISCIS/Proofs/JoinIrqLife.lean - interrupt life one for one with spawn and death; a dying owner's unmask.

  1. `jI_6a_reachable` - every state reached is one the whole kernel with actors reaches.
  2. `jI_stage_agree` - a task is live for interrupts exactly when it is live for capabilities.
  3. `jI_ep_agree` - a live task's `TASK_ENDPOINT` is its endpoint in the capability model.
  4. `jI_unmask_own` - a route's live or dying owner has, in `TASK_ENDPOINT`, the routed endpoint: every
     `IrqUnmask` the model allows (a route, its owner, the owner live or dying) passes the kernel's own-endpoint
     check. docs/limitations.md item 20's two open points, closed.
-/
import MISCIS.JoinIrqLife
import MISCIS.Proofs.JoinIrqOwn
import MISCIS.Proofs.JoinMemAct

namespace MISCIS

/-! ## How a step of the whole kernel changes the capability model -/

theorem sys4Step_cap {s s' : Sys4} (h : Sys4Step s s') : s'.k3.k.c = s.k3.k.c ∨ Step s.k3.k.c s'.k3.k.c := by
  cases h with
  | quiet h _ => exact sys3Step_cap h
  | life h _ _ => exact sys3Step_cap h
  | register => exact Or.inl rfl
  | deliver => exact Or.inl rfl
  | miss => exact Or.inl rfl
  | unmask => exact Or.inl rfl

theorem sys5Step_cap {s s' : Sys5} (h : Sys5Step s s') : s'.k4.k3.k.c = s.k4.k3.k.c ∨ Step s.k4.k3.k.c s'.k4.k3.k.c := by
  cases h with
  | quiet h _ => exact sys4Step_cap h
  | life h _ _ => exact sys4Step_cap h
  | sched => exact Or.inl rfl

theorem sys6Step_cap {s s' : Sys6} (h : Sys6Step s s') :
    s'.k5.k4.k3.k.c = s.k5.k4.k3.k.c ∨ Step s.k5.k4.k3.k.c s'.k5.k4.k3.k.c := by
  cases h with
  | quiet h _ => exact sys5Step_cap h
  | life h _ _ _ => exact sys5Step_cap h
  | pick => exact Or.inl rfl
  | mem => exact Or.inl rfl
  | leave => exact Or.inl rfl

/-- A task live before and after a step keeps its endpoint. -/
theorem sys6Step_ep_kept {s s' : Sys6} (h : Sys6Step s s') {t : TaskId} (hl : (s.task t).live = true)
    (hl' : (s'.task t).live = true) : (s'.task t).ep = (s.task t).ep := by
  rcases sys6Step_cap h with he | hst
  · simp only [Sys6.task, he]
  · rcases step_task_kept hst hl with ⟨_, hep⟩ | ⟨ge, cn, dg, hk⟩
    · exact hep
    · have : (s'.task t).live = false := by simp [Sys6.task, hk, killState, upd, Task.empty]
      rw [hl'] at this; cases this

/-! ## How a step changes the interrupt table: a route a dying task owns after it, it owned before -/

/-- One life step, backwards, for a route whose owner is live or dying after it. -/
theorem irqLife_back2 {a b : Irq} (h : IrqLife a b) (hI : IrqInv a) {v : Vec} {e : ResId} {t : TaskId}
    (hr : b.route v = some e) (ho : b.owner e = some t) (hs : b.stage t = .live ∨ b.stage t = .dying) :
    a.route v = some e ∧ a.owner e = some t ∧ (a.stage t = .live ∨ a.stage t = .dying) := by
  cases h with
  | @alloc t' e' hs' hf =>
    have hr0 : a.route v = some e := hr
    obtain ⟨t0, ho0, hst0⟩ := hI.routed v e hr0
    have he : e ≠ e' := by intro he; subst he; rw [hf] at ho0; cases ho0
    simp only [upd_other _ _ he] at ho
    rw [ho] at ho0; cases ho0
    exact ⟨hr0, ho, hst0⟩
  | @kill t' hl =>
    refine ⟨hr, ho, ?_⟩
    by_cases ht : t = t'
    · subst ht; exact Or.inl hl
    · simpa [upd, ht] using hs
  | @release t' hd =>
    by_cases ht : t = t'
    · subst ht; simp [upd] at hs
    · have hs0 : a.stage t = .live ∨ a.stage t = .dying := by simpa [upd, ht] using hs
      cases h0 : a.route v with
      | none => simp only [h0] at hr; cases hr
      | some e0 =>
        simp only [h0] at hr
        by_cases hw : a.owner e0 = some t'
        · simp [hw] at hr
        · simp only [hw, ite_false] at hr; cases hr
          exact ⟨rfl, ho, hs0⟩
  | @freeId e' t' ho' hg =>
    by_cases he : e = e'
    · subst he; simp [upd] at ho
    · exact ⟨hr, by simpa [upd, he] using ho, hs⟩
  | @reap t' hg _ =>
    by_cases ht : t = t'
    · subst ht; simp [upd] at hs
    · exact ⟨hr, ho, by simpa [upd, ht] using hs⟩

theorem irqLifeStar_back2 {a b : Irq} (h : IrqLifeStar a b) (hI : IrqInv a) {v : Vec} {e : ResId} {t : TaskId}
    (hr : b.route v = some e) (ho : b.owner e = some t) (hs : b.stage t = .live ∨ b.stage t = .dying) :
    a.route v = some e ∧ a.owner e = some t ∧ (a.stage t = .live ∨ a.stage t = .dying) := by
  induction h with
  | refl => exact ⟨hr, ho, hs⟩
  | tail hab hbc ih =>
    obtain ⟨h1, h2, h3⟩ := irqLife_back2 hbc (irqLifeStar_inv hab hI) hr ho hs
    exact ih h1 h2 h3

/-- A route whose owner is dying after a step of the interrupt join was there before, its owner live or dying. -/
theorem sys4Step_dying_back {s s' : Sys4} (h : Sys4Step s s') (hI : IrqInv s.q) {v : Vec} {e : ResId}
    {t : TaskId} (hr : s'.q.route v = some e) (ho : s'.q.owner e = some t) (hs : s'.q.stage t = .dying) :
    s.q.route v = some e ∧ s.q.owner e = some t ∧ (s.q.stage t = .live ∨ s.q.stage t = .dying) := by
  cases h with
  | quiet => exact ⟨hr, ho, Or.inr hs⟩
  | life _ hq _ => exact irqLifeStar_back2 hq hI hr ho (Or.inr hs)
  | @register v0 e0 t0 ho0 hlt _ _ _ =>
    by_cases hv : v = v0
    · subst hv
      simp only [upd_same] at hr; cases hr
      have : t0 = t := by rw [ho0] at ho; cases ho; rfl
      subst this
      have hs' : s.q.stage t0 = .dying := hs
      rw [hlt] at hs'; cases hs'
    · exact ⟨by simpa [upd, hv] using hr, ho, Or.inr hs⟩
  | deliver => exact ⟨hr, ho, Or.inr hs⟩
  | miss => exact ⟨hr, ho, Or.inr hs⟩
  | unmask => exact ⟨hr, ho, Or.inr hs⟩

theorem sys6Step_dying_back {s s' : Sys6} (h : Sys6Step s s') (hI : IrqInv s.irq) {v : Vec} {e : ResId}
    {t : TaskId} (hr : s'.irq.route v = some e) (ho : s'.irq.owner e = some t) (hs : s'.irq.stage t = .dying) :
    s.irq.route v = some e ∧ s.irq.owner e = some t ∧ (s.irq.stage t = .live ∨ s.irq.stage t = .dying) := by
  cases h with
  | quiet h5 _ =>
    cases h5 with
    | quiet h4 _ => exact sys4Step_dying_back h4 hI hr ho hs
    | life h4 _ _ => exact sys4Step_dying_back h4 hI hr ho hs
    | sched => exact ⟨hr, ho, Or.inr hs⟩
  | life h5 _ _ _ =>
    cases h5 with
    | quiet h4 _ => exact sys4Step_dying_back h4 hI hr ho hs
    | life h4 _ _ => exact sys4Step_dying_back h4 hI hr ho hs
    | sched => exact ⟨hr, ho, Or.inr hs⟩
  | pick => exact ⟨hr, ho, Or.inr hs⟩
  | mem => exact ⟨hr, ho, Or.inr hs⟩
  | leave => exact ⟨hr, ho, Or.inr hs⟩

/-- A step that changes no task's life and no interrupt stage or id owner meets every condition. -/
theorem sysIStep_quiet {s : SysI} {w' : Sys6} (h : Sys6aStep s.w w')
    (hl : ∀ t, (w'.task t).live = (s.w.task t).live) (hs : w'.irq.stage = s.w.irq.stage)
    (ho : w'.irq.owner = s.w.irq.owner) : SysIStep s ⟨w', s.epAfter w'⟩ :=
  SysIStep.step h
    (fun t h1 h2 => by rw [hl, h1] at h2; cases h2)
    (fun t h1 h2 => by rw [hl, h1] at h2; cases h2)
    (fun t h1 h2 => by rw [hs] at h2; exact absurd h1 h2)
    (fun t h1 h2 => by rw [hs] at h2; exact absurd h2 h1)
    (fun e t h1 h2 => by rw [ho, h1] at h2; cases h2)

/-! ## The agreement -/

structure InvI (s : SysI) : Prop where
  stage : ∀ t, s.w.irq.stage t = .live ↔ (s.w.task t).live = true
  ep    : ∀ t, (s.w.task t).live = true → s.ep t = (s.w.task t).ep
  owner : ∀ v e t, s.w.irq.route v = some e → s.w.irq.owner e = some t →
            (s.w.irq.stage t = .live ∨ s.w.irq.stage t = .dying) → s.ep t = some e

theorem sysIStar_proj {a b : SysI} (h : SysIStar a b) : Sys6aStar a.w b.w := by
  induction h with
  | refl => exact Sys6aStar.refl _
  | tail _ hs ih => cases hs with | step h => exact Sys6aStar.tail ih h

/-- **1.** Every state reached here, the whole kernel with actors reaches. -/
theorem jI_6a_reachable {s : SysI} (h : SysIReachable s) : Sys6aReachable s.w := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact ⟨kind, arenaOf, confined, sysIStar_proj hs⟩

theorem invI_init (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) :
    InvI (SysI.init kind arenaOf confined) where
  stage := by
    intro t
    simp [SysI.init, Sys6.init, Sys5.init, Sys4.init, Sys3.init, Sys.init, Irq.boot, MISCIS.init, Task.empty]
  ep := by intro t h; simp [SysI.init, Sys6.init, Sys5.init, Sys4.init, Sys3.init, Sys.init, MISCIS.init, Task.empty] at h
  owner := by intro v e t h; simp [SysI.init, Sys6.init, Sys5.init, Sys4.init, Irq.boot] at h

theorem invI_step {s s' : SysI} (hR : Sys6aReachable s.w) (hI : InvI s) (h : SysIStep s s') : InvI s' := by
  cases h with
  | @step w' h6 hborn hdie hkill halloc hown =>
    have hR' : Sys6aReachable w' := by
      obtain ⟨k, a, c, hs⟩ := hR
      exact ⟨k, a, c, Sys6aStar.tail hs h6⟩
    have h6' := sys6aStep_step h6
    have hep' : ∀ t, (w'.task t).live = true → s.epAfter w' t = (w'.task t).ep := by
      intro t hl'
      unfold SysI.epAfter
      cases hl : (s.w.task t).live with
      | false => simp [hl']
      | true =>
        simp only [hl', and_false, ↓reduceIte, Bool.true_eq_false]
        rw [hI.ep t hl, sys6Step_ep_kept h6' hl hl']
    refine ⟨?_, hep', ?_⟩
    · intro t
      show w'.irq.stage t = .live ↔ (w'.task t).live = true
      cases h1 : (s.w.task t).live <;> cases h2 : (w'.task t).live
      · -- dead before and after
        simp only [Bool.false_eq_true, iff_false]
        intro hs'
        have hs0 : s.w.irq.stage t ≠ .live := fun hs => by rw [(hI.stage t).1 hs] at h1; cases h1
        have := (halloc t hs0 hs').2; rw [h2] at this; cases this
      · exact ⟨fun _ => rfl, fun _ => hborn t h1 h2⟩
      · simp only [Bool.false_eq_true, iff_false]
        exact hdie t h1 h2
      · simp only [iff_true]
        have hs0 : s.w.irq.stage t = .live := (hI.stage t).2 h1
        by_cases hs' : w'.irq.stage t = .live
        · exact hs'
        · have := hkill t hs0 hs'; rw [h2] at this; cases this
    · intro v e t hr ho hs
      show s.epAfter w' t = some e
      rcases hs with hs | hs
      · -- live: the route's owner is the capability model's live task, whose own endpoint the route names
        have hRO := j4_route_owner_task (j5_sys4_reachable (j5a_sys5_reachable (j6a_sys5a_reachable hR')))
        obtain ⟨hl', hep⟩ := hRO v e t hr ho hs
        rw [hep' t hl', hep]
      · -- dying: the route, its owner and its owner's TASK_ENDPOINT were there before
        have hIq : IrqInv s.w.irq :=
          irqInv_reachable (j4_irq_reachable (j5_sys4_reachable (j5a_sys5_reachable (j6a_sys5a_reachable hR))))
        obtain ⟨hr0, ho0, hs0⟩ := sys6Step_dying_back h6' hIq hr ho hs
        have hold := hI.owner v e t hr0 ho0 hs0
        unfold SysI.epAfter
        have hnb : ¬ ((w'.task t).live = true ∧ (s.w.task t).live = false) := by
          rintro ⟨h2, h1⟩
          have := hborn t h1 h2
          rw [this] at hs; cases hs
        simp only [hnb, ↓reduceIte]
        exact hold

theorem jI_inv {s : SysI} (h : SysIReachable s) : InvI s := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  suffices ∀ {a b : SysI}, SysIStar a b → Sys6aReachable a.w → InvI a → InvI b from
    this hs ⟨kind, arenaOf, confined, Sys6aStar.refl _⟩ (invI_init kind arenaOf confined)
  intro a b hab hRa hIa
  induction hab with
  | refl => exact hIa
  | @tail x y hab' hs ih =>
    have hRb : Sys6aReachable x.w := by
      obtain ⟨k, ar, cf, h0⟩ := hRa
      exact ⟨k, ar, cf, sys6aStar_trans h0 (sysIStar_proj hab')⟩
    exact invI_step hRb ih hs

/-- **2.** A task is live for interrupts exactly when it is live for capabilities. -/
theorem jI_stage_agree {s : SysI} (h : SysIReachable s) (t : TaskId) :
    s.w.irq.stage t = .live ↔ (s.w.task t).live = true := (jI_inv h).stage t

/-- **3.** A live task's `TASK_ENDPOINT` is its own endpoint in the capability model. -/
theorem jI_ep_agree {s : SysI} (h : SysIReachable s) {t : TaskId} (hl : (s.w.task t).live = true) :
    s.ep t = (s.w.task t).ep := (jI_inv h).ep t hl

/-- **4. Every `IrqUnmask` the model allows passes the kernel's own-endpoint check**: the route's owner, live or
dying, has the routed endpoint in `TASK_ENDPOINT` - after its death too, when the capability model no longer
records it. -/
theorem jI_unmask_own {s : SysI} (h : SysIReachable s) {v : Vec} {e : ResId} {t : TaskId}
    (hr : s.w.irq.route v = some e) (ho : s.w.irq.owner e = some t)
    (hs : s.w.irq.stage t = .live ∨ s.w.irq.stage t = .dying) : s.ep t = some e :=
  (jI_inv h).owner v e t hr ho hs

end MISCIS
