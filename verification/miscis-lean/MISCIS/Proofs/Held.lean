/-
  MISCIS/Proofs/Held.lean - "nobody holds it" is final (CLAUDE.md 7.10, `ResourceHeld`, syscall 58; backlog/fixed/142).

  A delegated resource's owner asks whether any capability to it still exists, and acts on "no" by letting the
  resource go: `net-stack` a connection, `fs` an open file. Acting is right only if "no" stays true. This is that:
  once no live task's table and no message holds a usable capability to a delegated resource in its present life,
  nothing the kernel can do makes one (`gone_final`), and so no task can use the resource in that life again
  (`gone_no_use`).

  WHY it is true. A new capability is a copy, a move or a narrowing of one that exists (`provenance_step`), or is
  minted; and the one site that mints a delegated resource's capability takes an id no one owns, at a generation above
  every one it had. "Usable" leaves out a spent one-shot, which keeps its slot with ONCE and no right (`Capability::
  names`, `capability/cap.rs`): a copy of it would have no right either.

  WHAT IS NOT HERE. The kernel reads the messages first and the tables after, not both at once as `Gone` does, and a
  capability between a queue and a table is marked by its endpoint (`landing`, `ipc/routing.rs`). That order and that
  mark are held by `scripts/source_order_check.py` (heldOrder, heldLands, landSet, landEnds, landRead) and tested over
  the kernel's own code by `tests/host-ipc/tests/t18_resource_held.rs`.
-/
import MISCIS.Proofs.Flight
import MISCIS.Proofs.Provenance

namespace MISCIS
open Rights

/-- A capability with some right left besides the ONCE mark: what `Capability::names` counts. -/
def Usable (c : Cap) : Prop := Rights.without c.rights ONCE ≠ 0

/-- No live task's table and no message holds a usable capability to resource `r` in its life `g`: what a 0 from
`ResourceHeld` says. -/
def Gone (f : FState) (r : ResId) (g : Nat) : Prop :=
  (∀ t i c, (f.c.tasks t).live = true → (f.c.tasks t).caps i = some c → c.rid = r → c.gen = g → ¬ Usable c) ∧
  (∀ c ∈ f.flight, c.rid = r → c.gen = g → ¬ Usable c)

/-- What is no wider than a capability with nothing left has nothing left. -/
theorem usable_of_narrower {c c0 : Cap} (h : Rights.sub c.rights (c0.rights ||| ONCE)) (hu : Usable c) : Usable c0 := by
  intro h0
  apply hu
  apply BitVec.eq_of_getLsbD_eq; intro i hi
  have ha := congrArg (fun x => x.getLsbD i) h
  have hb := congrArg (fun x => x.getLsbD i) h0
  simp only [Rights.without, BitVec.getLsbD_and, BitVec.getLsbD_or, BitVec.getLsbD_not] at ha hb ⊢
  cases h1 : c.rights.getLsbD i <;> cases h2 : c0.rights.getLsbD i <;> cases h3 : ONCE.getLsbD i <;> simp_all

/-- One step makes no capability to a resource whose capabilities are gone. `rec` is the resource's record: `g` is its
life or an earlier one. -/
theorem gone_step {f f' : FState} (hI : Inv f.c) {r : ResId} {g : Nat} {rec : Rec} (hdel : isDelegated r)
    (hr : f.c.res r = some rec) (hle : g ≤ rec.gen) (hG : Gone f r g) (h : FStep f f') : Gone f' r g := by
  cases h with
  | cap hst =>
    refine ⟨?_, hG.2⟩
    intro t i c hl hc hrid hgen hu
    rcases provenance_step hst hl hc with ⟨u, j, c0, hl0, hc0, hr0, hg0, hs, _⟩ | hm
    · exact hG.1 u j c0 hl0 hc0 (hr0.trans hrid) (hg0.trans hgen) (usable_of_narrower hs hu)
    · have hnst : c.rid ∉ stableIds := by rw [hrid]; exact delegated_not_stable hdel
      have hnep : ¬ isEndpoint c.rid := by
        rw [hrid]; intro he; exact endpoint_not_delegated he hdel
      cases hm with
      | logWrite => exact hnst (by decide)
      | devicePower => exact hnst (by decide)
      | devicePort => exact hnst (by decide)
      | freshEndpoint hfree _ => exact hnep hfree.1
      | delegated hp _ =>
        rcases hp with hp | hp
        · exact hnst (delegatable_stable hp)
        · exact hnst (by rw [hp]; decide)
      | directory hdir _ _ => exact hnep ((hI.dirAlive _ _ hdir).1)
      | resource _ _ _ hg =>
        have := hg rec (by rw [← hr]; exact congrArg f.c.res hrid)
        simp only at hgen; omega
      | catalogue _ hfree hsup =>
        rcases hsup with h | h | h | h | h | h | h | h | ⟨p, hp, h⟩
        · subst h; exact hnst (by decide)
        · subst h; exact hnst (by decide)
        · subst h; exact hnst (by decide)
        · subst h; exact hnst (by decide)
        · subst h; exact hnst (by decide)
        · subst h; exact hnst (by decide)
        · subst h; exact hnep hfree.1
        · subst h; exact hnep hfree.1
        · subst h
          rcases hp with hp | hp
          · exact hnst (delegatable_stable hp)
          · exact hnst (by rw [hp]; decide)
  | @post t k i e c0 once he hg0 hik =>
    refine ⟨?_, ?_⟩
    · intro u j c hl hc hrid hgen hu
      rcases setCap_caps hc with ⟨_, _, ho⟩ | hold
      · cases ho
      · exact hG.1 u j c (by simpa using hl) hold hrid hgen hu
    · intro c hc hrid hgen hu
      rcases List.mem_cons.1 hc with rfl | hc
      · exact hG.1 t i c0 hg0.1 hg0.2.1 hrid hgen (usable_of_narrower (derive_sub c0.rights once) hu)
      · exact hG.2 c hc hrid hgen hu
  | @install u j c0 l1 l2 hf hl0 hj =>
    have hm : c0 ∈ f.flight := by rw [hf]; exact List.mem_append.2 (Or.inr (List.mem_cons_self ..))
    refine ⟨?_, ?_⟩
    · intro t i c hl hc hrid hgen hu
      rcases setCap_caps hc with ⟨_, _, ho⟩ | hold
      · cases ho
        exact hG.2 c0 hm ((narrowRecv_rid c0).symm.trans hrid) ((narrowRecv_gen c0).symm.trans hgen)
          (usable_of_narrower (sub_or_once_of_sub (narrowRecv_sub c0)) hu)
      · exact hG.1 t i c (by simpa using hl) hold hrid hgen hu
    · intro c hc
      exact hG.2 c (by rw [hf]; exact mem_of_mem_removed hc)
  | @discard c0 l1 l2 hf =>
    refine ⟨hG.1, ?_⟩
    intro c hc
    exact hG.2 c (by rw [hf]; exact mem_of_mem_removed hc)

/-- **"No" is final.** From any state the kernel can be in: if no usable capability to a delegated resource exists in
its present life, none exists in that life after any run, whatever any task does. -/
theorem gone_final {f f' : FState} (hreach : FReachable f) (h : FStar f f') {r : ResId} {g : Nat} {rec : Rec}
    (hdel : isDelegated r) (hr : f.c.res r = some rec) (hle : g ≤ rec.gen) (hG : Gone f r g) : Gone f' r g := by
  induction h with
  | refl => exact hG
  | @tail b c hab hbc ih =>
    obtain ⟨rec1, hr1, hle1⟩ := fgen_mono_star hreach hab hr
    exact gone_step (finv_star hab (finv_reachable hreach).1 (finv_reachable hreach).2).1 hdel hr1
      (Nat.le_trans hle hle1) ih hbc

/-- So nobody uses the resource again in that life: no task passes the kernel's check for any right but the ONCE mark
with a capability to it at that generation. -/
theorem gone_no_use {f f' : FState} (hreach : FReachable f) (h : FStar f f') {r : ResId} {rec : Rec}
    (hdel : isDelegated r) (hr : f.c.res r = some rec) (hG : Gone f r rec.gen)
    {t : TaskId} {i : Slot} {need : Rights} {c : Cap} (hneed : Rights.without need ONCE ≠ 0)
    (hv : Valid f'.c t i need c) (hrid : c.rid = r) : c.gen ≠ rec.gen := by
  intro hgen
  have hF := gone_final hreach h hdel hr (Nat.le_refl _) hG
  refine hF.1 t i c hv.1 hv.2.1 hrid hgen ?_
  intro h0
  apply hneed
  obtain ⟨_, _, _, _, _, _, hhas⟩ := hv
  apply BitVec.eq_of_getLsbD_eq; intro k hk
  have ha := congrArg (fun x => x.getLsbD k) hhas
  have hb := congrArg (fun x => x.getLsbD k) h0
  simp only [Rights.without, BitVec.getLsbD_and, BitVec.getLsbD_not] at ha hb ⊢
  cases h1 : c.rights.getLsbD k <;> cases h2 : need.getLsbD k <;> cases h3 : ONCE.getLsbD k <;> simp_all

end MISCIS
