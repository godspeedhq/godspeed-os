/-
  MISCIS/Proofs/JoinIrqOwn.lean - a route's owner is the capability model's task (limitation 20).

  The interrupt model keeps its own record of which task owns an endpoint id, and `IrqUnmask` checks it. The kernel
  checks something else: that the routed endpoint is the CALLER'S OWN (`current_task_endpoint`, `dispatch.rs:630`).
  This file proves the two agree while the owner lives: in every reachable state of the joined kernel, a routed
  endpoint whose interrupt-model owner is live is that task's own endpoint in the capability model, and the task is
  live there (`j4_route_owner_task`). With the interrupt invariant, every route names the own endpoint of a live
  task, or a dying task's (`j4_route_is_own_or_dying`).

  Nothing is assumed of the life steps beyond what `MISCIS/JoinIrq.lean` already asks (routes stay on live endpoints):
  a life step only ever removes routes, so a route whose owner is still live had that owner live before; and a
  capability step that killed the owner would have ended its endpoint, which the route keeps alive.
-/
import MISCIS.Proofs.JoinIrq
import MISCIS.Proofs.Irq
import MISCIS.Proofs.Lifecycle

namespace MISCIS

/-- A live route owner is, in the capability model, a live task whose own endpoint is the routed one. -/
def RoutesOwned (s : Sys4) : Prop :=
  ∀ v e t, s.q.route v = some e → s.q.owner e = some t → s.q.stage t = .live →
    (s.k3.k.c.tasks t).live = true ∧ (s.k3.k.c.tasks t).ep = some e

/-! ## The capability side: a live task keeps its endpoint until it dies -/

theorem step_task_kept {s c' : State} (h : Step s c') {t : TaskId} (hl : (s.tasks t).live = true) :
    ((c'.tasks t).live = true ∧ (c'.tasks t).ep = (s.tasks t).ep) ∨ ∃ ge cn dg, c' = killState s t ge cn dg := by
  by_cases hd : (c'.tasks t).live = true
  · left; refine ⟨hd, ?_⟩
    cases h with
    | refuse => rfl
    | derive => simp
    | remove => simp
    | spendOnce => simp
    | transfer => simp
    | transferDrop => simp
    | acquire => simp
    | resourceMint => simp [State.setRes]
    | resourceRevoke => simp [State.setRes]
    | @kill t' ge c'' dg hl' _ =>
      by_cases ht : t = t'
      · subst ht; simp [killState, upd, Task.empty] at hd
      · simp [killState, upd, ht]
    | @spawn t' u i j sc e nm peers P ct _ _ _ hu _ _ _ _ _ _ _ =>
      by_cases htu : t = u
      · subst htu; rw [hl] at hu; cases hu
      · by_cases htt : t = t'
        · subst htt; simp [upd]
        · simp [upd, htu, htt]
    | @supervisor u e ct _ hu _ _ _ =>
      by_cases htu : t = u
      · subst htu; rw [hl] at hu; cases hu
      · simp [upd, htu]
  · right; exact only_kill_ends h hl (by simpa using hd)

/-- A joined step with its reply side changes the capability state by at most one step. -/
theorem sys3Step_cap {s s' : Sys3} (h : Sys3Step s s') : s'.k.c = s.k.c ∨ Step s.k.c s'.k.c := by
  cases h with
  | life h => exact Or.inr h
  | ipcOnly hst =>
    cases hst with
    | life h => exact Or.inr h
    | _ => exact Or.inl rfl
  | _ => exact Or.inl rfl

/-- A live task with endpoint `e` that IPC still holds alive afterwards is the same live task, with `e`. -/
theorem cap_keeps_owner {c c' : State} {i' : Ipc} (hs : c' = c ∨ Step c c') (hc : Coupled ⟨c', i'⟩) {t : TaskId}
    {e : ResId} (hl : (c.tasks t).live = true) (hep : (c.tasks t).ep = some e) (hle : i'.live e = true) :
    (c'.tasks t).live = true ∧ (c'.tasks t).ep = some e := by
  rcases hs with h | h
  · subst h; exact ⟨hl, hep⟩
  · rcases step_task_kept h hl with ⟨h1, h2⟩ | ⟨ge, cn, dg, hk⟩
    · exact ⟨h1, by rw [h2, hep]⟩
    · obtain ⟨_, rec, hrec, halive⟩ := (hc.ep e).1 hle
      subst hk
      exact absurd halive (killed_res_not_alive hep (Or.inl rfl) rec hrec)

/-! ## The interrupt side: life steps only remove routes -/

theorem irqLife_back {a b : Irq} (h : IrqLife a b) (hI : IrqInv a) {v : Vec} {e : ResId} {t : TaskId}
    (hr : b.route v = some e) (ho : b.owner e = some t) (hs : b.stage t = .live) :
    a.route v = some e ∧ a.owner e = some t ∧ a.stage t = .live := by
  cases h with
  | @alloc t' e' hs' hf =>
    have hr0 : a.route v = some e := hr
    obtain ⟨t0, ho0, hst0⟩ := hI.routed v e hr0
    have he : e ≠ e' := by intro he; subst he; rw [hf] at ho0; cases ho0
    simp only [upd_other _ _ he] at ho
    refine ⟨hr0, ho, ?_⟩
    by_cases ht : t = t'
    · subst ht
      rw [ho] at ho0; cases ho0
      rcases hst0 with h1 | h1
      · exact h1
      · rcases hs' with h2 | h2 <;> rw [h2] at h1 <;> cases h1
    · simpa [upd, ht] using hs
  | @kill t' hl =>
    by_cases ht : t = t'
    · subst ht; simp [upd] at hs
    · exact ⟨hr, ho, by simpa [upd, ht] using hs⟩
  | @release t' hd =>
    by_cases ht : t = t'
    · subst ht; simp [upd] at hs
    · have hs0 : a.stage t = .live := by simpa [upd, ht] using hs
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

theorem irqLifeStar_inv {a b : Irq} (h : IrqLifeStar a b) (hI : IrqInv a) : IrqInv b :=
  irqInv_star (irqLifeStar_star h) hI

theorem irqLifeStar_back {a b : Irq} (h : IrqLifeStar a b) (hI : IrqInv a) {v : Vec} {e : ResId} {t : TaskId}
    (hr : b.route v = some e) (ho : b.owner e = some t) (hs : b.stage t = .live) :
    a.route v = some e ∧ a.owner e = some t ∧ a.stage t = .live := by
  induction h with
  | refl => exact ⟨hr, ho, hs⟩
  | tail hab hbc ih =>
    obtain ⟨h1, h2, h3⟩ := irqLife_back hbc (irqLifeStar_inv hab hI) hr ho hs
    exact ih h1 h2 h3

/-! ## The agreement holds -/

theorem routesOwned_init : RoutesOwned Sys4.init := by
  intro v e t h; simp [Sys4.init, Irq.boot] at h

/-- A route whose owner is live names an endpoint IPC holds alive. -/
theorem live_route_live {i : Ipc} {q : Irq} (hR : RoutesLive i q) {v : Vec} {e : ResId} {t : TaskId}
    (hr : q.route v = some e) (ho : q.owner e = some t) (hs : q.stage t = .live) : i.live e = true := by
  rcases hR v e hr with h | ⟨t', ho', hd⟩
  · exact h
  · rw [ho] at ho'; cases ho'; rw [hs] at hd; cases hd

theorem routesOwned_step {s s' : Sys4} (hR : Sys4Reachable s) (hI : RoutesOwned s) (h : Sys4Step s s') :
    RoutesOwned s' := by
  have hR' : Sys4Reachable s' := Sys4Star.tail hR h
  have hc' : Coupled s'.k3.k := join_coupled (j4_sys_reachable hR')
  have hL' : RoutesLive s'.k3.k.i s'.q := j4_routes_live hR'
  intro v e t hr ho hs
  have hle : s'.k3.k.i.live e = true := live_route_live hL' hr ho hs
  cases h with
  | @quiet k3' hst _ =>
    obtain ⟨h1, h2⟩ := hI v e t hr ho hs
    exact cap_keeps_owner (sys3Step_cap hst) hc' h1 h2 hle
  | @life k3' q' hst hq _ =>
    obtain ⟨b1, b2, b3⟩ := irqLifeStar_back hq (irqInv_reachable (j4_irq_reachable hR)) hr ho hs
    obtain ⟨h1, h2⟩ := hI v e t b1 b2 b3
    exact cap_keeps_owner (sys3Step_cap hst) hc' h1 h2 hle
  | @register v0 e0 t0 ho0 hlt hle0 hct hep =>
    by_cases hv : v = v0
    · subst hv
      simp only [upd, ite_true] at hr; cases hr
      rw [ho0] at ho; cases ho
      exact ⟨hct, hep⟩
    · simp only [upd_other _ _ hv] at hr
      exact hI v e t hr ho hs
  | deliver => exact hI v e t hr ho hs
  | miss => exact hI v e t hr ho hs
  | unmask => exact hI v e t hr ho hs

/-- **A route's owner, while live, is the capability model's live task, and the route names its own endpoint**, in
every reachable state of the joined kernel: the model's owner check on `IrqUnmask` is the kernel's own-endpoint check. -/
theorem j4_route_owner_task {s : Sys4} (h : Sys4Reachable s) : RoutesOwned s := by
  suffices ∀ {b : Sys4}, Sys4Star Sys4.init b → RoutesOwned b from this h
  intro b hs
  induction hs with
  | refl => exact routesOwned_init
  | tail hab hst ih => exact routesOwned_step hab ih hst

/-- **Every route names the own endpoint of a live task, or a dying task's.** -/
theorem j4_route_is_own_or_dying {s : Sys4} (h : Sys4Reachable s) {v : Vec} {e : ResId}
    (hr : s.q.route v = some e) :
    ∃ t, s.q.owner e = some t ∧
      (((s.k3.k.c.tasks t).live = true ∧ (s.k3.k.c.tasks t).ep = some e) ∨ s.q.stage t = .dying) := by
  obtain ⟨t, ho, hst⟩ := (irqInv_reachable (j4_irq_reachable h)).routed v e hr
  rcases hst with hl | hd
  · exact ⟨t, ho, Or.inl (j4_route_owner_task h v e t hr ho hl)⟩
  · exact ⟨t, ho, Or.inr hd⟩

end MISCIS
