/-
  MISCIS/Proofs/Irq.lean - interrupt routing (INT-L1 to INT-L3).

  `IrqInv` has three parts:
  1. `routed`   - a routed vector reaches an endpoint some task owns, and that task is live or dying.
  2. `masked`   - an unrouted line is masked at the controller.
  3. `owned`    - an owned id's task is not an empty slot.
-/
import MISCIS.Irq

namespace MISCIS

structure IrqInv (s : Irq) : Prop where
  routed : ∀ v e, s.route v = some e → ∃ t, s.owner e = some t ∧ (s.stage t = .live ∨ s.stage t = .dying)
  masked : ∀ v, s.route v = none → s.masked v = true
  owned  : ∀ e t, s.owner e = some t → s.stage t ≠ .none

theorem irqInv_boot : IrqInv Irq.boot where
  routed := by intro v e h; simp [Irq.boot] at h
  masked := by intro v _; rfl
  owned  := by intro e t h; simp [Irq.boot] at h

theorem irqInv_step {s s' : Irq} (hI : IrqInv s) (h : IrqStep s s') : IrqInv s' := by
  cases h with
  | @alloc t e hs hf =>
    refine ⟨?_, hI.masked, ?_⟩
    · intro v x hx
      obtain ⟨u, hu, hst⟩ := hI.routed v x hx
      have hxe : x ≠ e := fun h' => by subst h'; rw [hf] at hu; cases hu
      refine ⟨u, by dsimp only; rw [upd_other _ _ hxe]; exact hu, ?_⟩
      dsimp only
      by_cases hut : u = t
      · subst hut; simp
      · rw [upd_other _ _ hut]; exact hst
    · intro x u hx; dsimp only at hx ⊢
      by_cases hut : u = t
      · subst hut; simp
      · rw [upd_other _ _ hut]
        by_cases hxe : x = e
        · subst hxe; simp at hx; exact absurd hx (Ne.symm hut)
        · rw [upd_other _ _ hxe] at hx; exact hI.owned x u hx
  | @register v e t ho hl =>
    refine ⟨?_, ?_, hI.owned⟩
    · intro w x hx; dsimp only at hx
      by_cases hw : w = v
      · subst hw; simp at hx; subst hx; exact ⟨t, ho, Or.inl hl⟩
      · rw [upd_other _ _ hw] at hx; exact hI.routed w x hx
    · intro w hw; dsimp only at hw ⊢
      by_cases hwv : w = v
      · subst hwv; simp at hw
      · rw [upd_other _ _ hwv] at hw; rw [upd_other _ _ hwv]; exact hI.masked w hw
  | @deliver v e hr =>
    refine ⟨hI.routed, ?_, hI.owned⟩
    intro w hw; dsimp only
    by_cases hwv : w = v
    · subst hwv; simp
    · rw [upd_other _ _ hwv]; exact hI.masked w hw
  | @unmask v e t hr _ _ =>
    refine ⟨hI.routed, ?_, hI.owned⟩
    intro w hw; dsimp only
    by_cases hwv : w = v
    · subst hwv; rw [hr] at hw; cases hw
    · rw [upd_other _ _ hwv]; exact hI.masked w hw
  | @kill t hl =>
    refine ⟨?_, hI.masked, ?_⟩
    · intro v x hx
      obtain ⟨u, hu, hst⟩ := hI.routed v x hx
      refine ⟨u, hu, ?_⟩; dsimp only
      by_cases hut : u = t
      · subst hut; simp
      · rw [upd_other _ _ hut]; exact hst
    · intro x u hx; dsimp only
      by_cases hut : u = t
      · subst hut; simp
      · rw [upd_other _ _ hut]; exact hI.owned x u hx
  | @release t hd =>
    refine ⟨?_, ?_, ?_⟩
    · intro v x hx; dsimp only at hx ⊢
      cases hrv : s.route v with
      | none => rw [hrv] at hx; cases hx
      | some y =>
        rw [hrv] at hx; simp only at hx
        split at hx
        · cases hx
        · rename_i hne
          have hxy := Option.some.inj hx; subst hxy
          obtain ⟨u, hu, hst⟩ := hI.routed v y hrv
          refine ⟨u, hu, ?_⟩
          have hut : u ≠ t := fun h' => by subst h'; exact hne hu
          rw [upd_other _ _ hut]; exact hst
    · intro v hv; dsimp only at hv ⊢
      cases hrv : s.route v with
      | none => simp only; exact hI.masked v hrv
      | some y =>
        rw [hrv] at hv; simp only at hv ⊢
        split at hv
        · rename_i hy; simp [hy]
        · cases hv
    · intro x u hx; dsimp only
      by_cases hut : u = t
      · subst hut; simp
      · rw [upd_other _ _ hut]; exact hI.owned x u hx
  | @freeId e t ho hg =>
    refine ⟨?_, hI.masked, ?_⟩
    · intro v x hx
      obtain ⟨u, hu, hst⟩ := hI.routed v x hx
      have hxe : x ≠ e := fun h' => by
        subst h'; rw [ho] at hu; cases hu; rcases hst with h | h <;> rw [hg] at h <;> cases h
      exact ⟨u, by dsimp only; rw [upd_other _ _ hxe]; exact hu, hst⟩
    · intro x u hx; dsimp only at hx
      by_cases hxe : x = e
      · subst hxe; simp at hx
      · rw [upd_other _ _ hxe] at hx; exact hI.owned x u hx
  | @reap t hg hno =>
    refine ⟨?_, hI.masked, ?_⟩
    · intro v x hx
      obtain ⟨u, hu, hst⟩ := hI.routed v x hx
      refine ⟨u, hu, ?_⟩; dsimp only
      have hut : u ≠ t := fun h' => by subst h'; exact hno x hu
      rw [upd_other _ _ hut]; exact hst
    · intro x u hx; dsimp only
      have hut : u ≠ t := fun h' => by subst h'; exact hno x hx
      rw [upd_other _ _ hut]; exact hI.owned x u hx

theorem irqInv_star {a b : Irq} (h : IrqStar a b) (ha : IrqInv a) : IrqInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact irqInv_step ih hs

theorem irqInv_reachable {s : Irq} (h : IrqReachable s) : IrqInv s := irqInv_star h irqInv_boot

/-! ## The milestone theorems, stated for a reader -/

/-- INT-L1. A vector routes to one endpoint (the table is a function), owned by a task that is live or dying. -/
theorem route_owned {s : Irq} (h : IrqReachable s) {v : Vec} {e : ResId} (hr : s.route v = some e) :
    ∃ t, s.owner e = some t ∧ (s.stage t = .live ∨ s.stage t = .dying) :=
  (irqInv_reachable h).routed v e hr

/-- INT-L2. Once a dead task's routes are released, no vector reaches any endpoint it owns, and every line with no
route is masked. -/
theorem death_clears_routes {s : Irq} (h : IrqReachable s) {t : TaskId} (hg : s.stage t = .gone) :
    (∀ v e, s.route v = some e → s.owner e ≠ some t) ∧ (∀ v, s.route v = none → s.masked v = true) := by
  have hI := irqInv_reachable h
  refine ⟨fun v e hr ho => ?_, hI.masked⟩
  obtain ⟨u, hu, hst⟩ := hI.routed v e hr
  rw [ho] at hu; cases hu
  rcases hst with h' | h' <;> rw [hg] at h' <;> cases h'

/-- INT-L3. An endpoint id goes back to the free list only when no vector routes to it - so its next owner starts
with no route, and receives interrupts only for vectors registered to it. -/
theorem freed_id_unrouted {s s' : Irq} (h : IrqReachable s) (hst : IrqStep s s') {e : ResId} {t : TaskId}
    (h0 : s.owner e = some t) (h1 : s'.owner e = none) : ∀ v, s.route v ≠ some e := by
  have hI := irqInv_reachable h
  intro v hr
  obtain ⟨u, hu, hstage⟩ := hI.routed v e hr
  rw [h0] at hu; cases hu
  cases hst with
  | @freeId x w hx hg =>
    by_cases hxe : e = x
    · subst hxe; rw [hx] at h0; cases h0; rcases hstage with h' | h' <;> rw [hg] at h' <;> cases h'
    · dsimp only at h1; rw [upd_other _ _ hxe, h0] at h1; cases h1
  | @alloc w x _ _ =>
    dsimp only at h1
    by_cases hxe : e = x
    · subst hxe; simp at h1
    · rw [upd_other _ _ hxe, h0] at h1; cases h1
  | register => rw [h0] at h1; cases h1
  | deliver => rw [h0] at h1; cases h1
  | unmask => rw [h0] at h1; cases h1
  | kill => rw [h0] at h1; cases h1
  | release => rw [h0] at h1; cases h1
  | reap => rw [h0] at h1; cases h1

/-- `IrqUnmask` reopens a line only for the task that owns the line's route: live, or dying with its route still
registered (a dying task's routes end at `release`, and then nothing it does reopens the line). -/
theorem unmask_by_owner {s s' : Irq} (hst : IrqStep s s') {v : Vec} (h0 : s.masked v = true)
    (h1 : s'.masked v = false) :
    ∃ e t, s.owner e = some t ∧ (s.stage t = .live ∨ s.stage t = .dying) ∧ s'.route v = some e := by
  cases hst with
  | @register w e t ho hl =>
    dsimp only at h1 ⊢
    by_cases hw : v = w
    · subst hw; exact ⟨e, t, ho, Or.inl hl, by simp⟩
    · rw [upd_other _ _ hw, h0] at h1; cases h1
  | @unmask w e t hr ho hl =>
    dsimp only at h1 ⊢
    by_cases hw : v = w
    · subst hw; exact ⟨e, t, ho, hl, hr⟩
    · rw [upd_other _ _ hw, h0] at h1; cases h1
  | @deliver w e _ =>
    dsimp only at h1
    by_cases hw : v = w
    · subst hw; simp at h1
    · rw [upd_other _ _ hw, h0] at h1; cases h1
  | @release t _ =>
    dsimp only at h1
    cases hrv : s.route v with
    | none => rw [hrv] at h1; simp only at h1; rw [h0] at h1; cases h1
    | some y =>
      rw [hrv] at h1; simp only at h1
      split at h1
      · cases h1
      · rw [h0] at h1; cases h1
  | alloc => rw [h0] at h1; cases h1
  | kill => rw [h0] at h1; cases h1
  | freeId => rw [h0] at h1; cases h1
  | reap => rw [h0] at h1; cases h1

end MISCIS
