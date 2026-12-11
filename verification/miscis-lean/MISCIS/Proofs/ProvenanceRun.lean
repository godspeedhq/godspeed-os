/-
  MISCIS/Proofs/ProvenanceRun.lean - every capability traces back to a mint, over a whole run (CAP-L1).

  `provenance_step` (MISCIS/Proofs/Provenance.lean) says it one step at a time: after any step, every capability a
  live task holds was held before, or was made at one of the seven mint sites. That leaves the induction to the
  reader. This file does it.

  `provenance_run`: in every reachable state, every capability a live task holds has an ORIGIN - an earlier step of
  the same run, from a reachable state, at which one of the seven sites made a capability on the same resource, at
  the same generation, with rights at least as wide (ONCE aside, which only limits). Copying, moving, narrowing and
  spending, however many times, never widen it. So no task's authority over a resource ever exceeds what a mint
  site, under its own condition, made for that resource: "no ambient authority" over a run, not a step.
-/
import MISCIS.Proofs.Provenance

namespace MISCIS
open Rights

/-- Rights within `b`, ONCE aside, and `b` within `c`, ONCE aside: `a` is within `c`, ONCE aside. -/
theorem sub_once_trans {a b c : Rights} (h1 : Rights.sub a (b ||| ONCE)) (h2 : Rights.sub b (c ||| ONCE)) :
    Rights.sub a (c ||| ONCE) := by
  unfold Rights.sub at h1 h2 ⊢; apply BitVec.eq_of_getLsbD_eq; intro i hi
  have e1 := congrArg (fun x => x.getLsbD i) h1
  have e2 := congrArg (fun x => x.getLsbD i) h2
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at e1 e2 ⊢
  cases ha : a.getLsbD i <;> cases hb : b.getLsbD i <;> cases hc : c.getLsbD i <;>
    cases ho : ONCE.getLsbD i <;> simp_all

/-- Where a capability came from: a step `a -> b` of the run, from a reachable state `a`, at which a mint site made
`c0` - on the same resource and generation as `c`, with rights at least those of `c`, ONCE aside - and from which
the run went on to `s`. -/
def Origin (s : State) (c : Cap) : Prop :=
  ∃ a b c0, Reachable a ∧ Step a b ∧ Star b s ∧ Minted a c0 ∧
    c0.rid = c.rid ∧ c0.gen = c.gen ∧ Rights.sub c.rights (c0.rights ||| ONCE)

/-- An origin stays an origin as the run goes on. -/
theorem origin_tail {s s' : State} {c : Cap} (ho : Origin s c) (h : Step s s') : Origin s' c := by
  obtain ⟨a, b, c0, ha, hab, hbs, hm, hr, hg, hsub⟩ := ho
  exact ⟨a, b, c0, ha, hab, Star.tail hbs h, hm, hr, hg, hsub⟩

/-- An origin of a capability is an origin of anything copied from it. -/
theorem origin_copy {s : State} {c0 c : Cap} (ho : Origin s c0) (hr : c0.rid = c.rid) (hg : c0.gen = c.gen)
    (hsub : Rights.sub c.rights (c0.rights ||| ONCE)) : Origin s c := by
  obtain ⟨a, b, m, ha, hab, hbs, hm, hr', hg', hsub'⟩ := ho
  exact ⟨a, b, m, ha, hab, hbs, hm, hr'.trans hr, hg'.trans hg, sub_once_trans hsub hsub'⟩

/-- **CAP-L1 over a run.** In every reachable state, every capability a live task holds has an origin: a mint at
an earlier step of the run, on the same resource and generation, no narrower. -/
theorem provenance_run {s : State} (h : Reachable s) {t : TaskId} {i : Slot} {c : Cap}
    (hl : (s.tasks t).live = true) (hc : (s.tasks t).caps i = some c) : Origin s c := by
  suffices ∀ {a b : State}, Star a b → Reachable a →
      (∀ {t : TaskId} {i : Slot} {c : Cap}, (a.tasks t).live = true → (a.tasks t).caps i = some c → Origin a c) →
      ∀ {t : TaskId} {i : Slot} {c : Cap}, (b.tasks t).live = true → (b.tasks t).caps i = some c → Origin b c from
    this h (Star.refl _) (fun _ hc => absurd hc provenance_init) hl hc
  intro a b hs ha h0
  induction hs with
  | refl => exact h0
  | @tail x y hstar hstep ih =>
    intro t i c hl hc
    rcases provenance_step hstep hl hc with ⟨u, j, c0, hul, huc, hr, hg, hsub, _⟩ | hm
    · exact origin_tail (origin_copy (ih hul huc) hr hg hsub) hstep
    · exact ⟨x, y, c, Star.tail_trans ha hstar, hstep, Star.refl _, hm, rfl, rfl, sub_or_once _⟩

/-- So a live task's capability for a resource never carries a right that no mint site gave that resource at
that generation: the rights it holds, ONCE aside, are within some minted capability's. -/
theorem no_right_from_nowhere {s : State} (h : Reachable s) {t : TaskId} {i : Slot} {c : Cap}
    (hl : (s.tasks t).live = true) (hc : (s.tasks t).caps i = some c) :
    ∃ a c0, Reachable a ∧ Minted a c0 ∧ c0.rid = c.rid ∧ c0.gen = c.gen ∧ Rights.sub c.rights (c0.rights ||| ONCE) := by
  obtain ⟨a, _, c0, ha, _, _, hm, hr, hg, hsub⟩ := provenance_run h hl hc
  exact ⟨a, c0, ha, hm, hr, hg, hsub⟩

end MISCIS
