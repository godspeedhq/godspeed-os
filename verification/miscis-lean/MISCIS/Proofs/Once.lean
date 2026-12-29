/-
  MISCIS/Proofs/Once.lean - a ONCE capability is never copied, and a spent one sends nothing (CAP-L8).

  Discovery report, CAP-L8: "After an accepted send, a ONCE capability's rights are only ONCE; nothing copies a
  ONCE capability." CLAUDE.md 8.2 (amendment 2026-11-01): a ONCE cap "cannot be copied ... It may still be MOVED".

  `once_step`, one step at a time: any capability carrying ONCE that a live task holds after a step is one of four
  things, and nothing else:
  1. kept: the same capability, in the same slot, before the step;
  2. spent in place: the slot's own capability after an accepted send, with ONLY ONCE left - no SEND, so it can
     never send again (`spent_sends_nothing`);
  3. made one-shot: `DeriveCap` with the ONCE flag, from a capability that did NOT carry ONCE (so a reply cap is
     always a fresh one-shot, never a copy of another);
  4. moved: taken from a slot that is empty after the step (or is this very slot), possibly made one-shot on the
     way, as `Call` sends its reply cap.
  None of the four puts the same one-shot in two places, which is "never copied".

  What it does not settle: discovery item 20, whether a send that blocks on a full queue and then fails because
  the endpoint died "was accepted". The capability model spends the cap in its own step (`spendOnce`); when the
  kernel takes that step is the open definition.
-/
import MISCIS.Proofs.Capabilities

namespace MISCIS
open Rights

/-- A capability whose rights are only ONCE cannot pass a SEND check. -/
theorem spent_sends_nothing : ¬ Rights.has ONCE SEND := by decide

theorem masked_no_once (m : Rights) : ¬ Rights.has (m &&& (READ ||| WRITE ||| GRANT)) ONCE := by
  unfold Rights.has; intro h
  have h6 := congrArg (fun x => x.getLsbD 6) h
  simp only [BitVec.getLsbD_and] at h6
  rw [show (READ ||| WRITE ||| GRANT).getLsbD 6 = false by decide, show ONCE.getLsbD 6 = true by decide] at h6
  simp at h6

theorem privRight_no_once (p : ResId) : ¬ Rights.has (privRight p) ONCE := by
  unfold privRight; split <;> decide

/-- CAP-L8, one step at a time. -/
theorem once_step {s s' : State} (h : Step s s') {t : TaskId} {i : Slot} {c : Cap}
    (hl : (s'.tasks t).live = true) (hc : (s'.tasks t).caps i = some c) (ho : Rights.has c.rights ONCE) :
    -- 1. kept
    ((s.tasks t).live = true ∧ (s.tasks t).caps i = some c) ∨
    -- 2. spent in place: only ONCE is left
    (c.rights = ONCE ∧ ∃ e, (s.tasks t).caps i = some e ∧ e.rid = c.rid ∧ e.gen = c.gen) ∨
    -- 3. made one-shot from a capability without ONCE, held with GRANT
    (∃ j c0, Valid s t j GRANT c0 ∧ ¬ Rights.has c0.rights ONCE ∧ c = { c0 with rights := c0.rights ||| ONCE }) ∨
    -- 4. moved from a slot that is empty afterwards, or is this one (one-shot on the way, for `Call`)
    (∃ u j c0 b, Valid s u j GRANT c0 ∧ c = narrowRecv (onceIf b c0) ∧
      ((u = t ∧ j = i) ∨ (s'.tasks u).caps j = none)) := by
  -- a capability that was in its slot before the step, untouched
  have kept : ∀ {s0 : State} {o : Option Cap} {u : TaskId} {k : Slot},
      ((s0.setCap u k o).tasks t).caps i = some c → ((s0.setCap u k o).tasks t).live = true →
      (t = u ∧ i = k ∧ o = some c) ∨ ((s0.tasks t).live = true ∧ (s0.tasks t).caps i = some c) := by
    intro s0 o u k hc' hl'
    rcases setCap_caps hc' with ⟨h1, h2, h3⟩ | hold
    · exact Or.inl ⟨h1, h2, h3⟩
    · exact Or.inr ⟨by simpa using hl', hold⟩
  cases h with
  | refuse => exact Or.inl ⟨hl, hc⟩
  | derive u k j c0 once hv hno _ =>
    rcases kept hc hl with ⟨rfl, rfl, ho'⟩ | hk
    · cases ho'
      cases once with
      | false => exact absurd ho (by simpa using hno)
      | true => exact Or.inr (Or.inr (Or.inl ⟨k, c0, hv, hno, by simp⟩))
    · exact Or.inl hk
  | remove u k _ =>
    rcases kept hc hl with ⟨_, _, ho'⟩ | hk
    · cases ho'
    · exact Or.inl hk
  | spendOnce u k e hv _ =>
    rcases kept hc hl with ⟨rfl, rfl, ho'⟩ | hk
    · cases ho'
      exact Or.inr (Or.inl ⟨rfl, e, hv.2.1, rfl, rfl⟩)
    · exact Or.inl hk
  | transfer u v k i' j e g b _ hg _ _ _ _ =>
    rcases kept hc hl with ⟨rfl, rfl, ho'⟩ | hk
    · cases ho'
      refine Or.inr (Or.inr (Or.inr ⟨u, i', g, b, hg, rfl, ?_⟩))
      by_cases hsame : u = t ∧ i' = i
      · exact Or.inl hsame
      · right
        show (((s.setCap u i' none).setCap t i (some (narrowRecv (onceIf b g)))).tasks u).caps i' = none
        by_cases hut : u = t
        · subst hut
          have hii : i' ≠ i := fun h' => hsame ⟨rfl, h'⟩
          simp [State.setCap, upd, hii]
        · simp [State.setCap, upd, hut]
    · obtain ⟨hl', hc'⟩ := hk
      rcases kept hc' hl' with ⟨_, _, ho'⟩ | hk'
      · cases ho'
      · exact Or.inl hk'
  | transferDrop u k i' e g _ _ _ =>
    rcases kept hc hl with ⟨_, _, ho'⟩ | hk
    · cases ho'
    · exact Or.inl hk
  | acquire u j n r rec m _ _ _ _ hm _ =>
    rcases kept hc hl with ⟨_, _, ho'⟩ | hk
    · cases ho'
      rcases hm with rfl | ⟨rfl, _⟩ <;> exact absurd ho (by (try dsimp only); decide)
    · exact Or.inl hk
  | resourceMint u j e r m g _ _ _ _ _ _ _ _ =>
    have hc' : (((s.setRes r ⟨g, .alive⟩).setCap u j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩)).tasks t).caps i
        = some c := hc
    have hl' : (((s.setRes r ⟨g, .alive⟩).setCap u j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩)).tasks t).live
        = true := hl
    rcases kept hc' hl' with ⟨_, _, ho'⟩ | ⟨hl'', hc''⟩
    · cases ho'; exact absurd ho (masked_no_once m)
    · exact Or.inl ⟨hl'', hc''⟩
  | resourceRevoke u e r rec _ _ _ _ _ _ _ => exact Or.inl ⟨hl, hc⟩
  | kill u ge cn dg _ _ =>
    obtain ⟨_, heq⟩ := kill_live hl
    rw [heq] at hl hc
    exact Or.inl ⟨hl, hc⟩
  | spawn u v k j sc e nm peers P ct hv _ _ _ hvu hfree _ _ hP hct _ =>
    by_cases htu : t = u
    · subst htu
      have hc' : upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) i = some c := by
        simpa [upd] using hc
      by_cases hij : i = j
      · subst hij; rw [upd_same] at hc'; cases hc'; exact absurd ho (by (try dsimp only); decide)
      · rw [upd_other _ _ hij] at hc'
        exact Or.inl ⟨hv.1, hc'⟩
    · by_cases htv : t = v
      · subst htv
        have hc' : ct i = some c := by simpa [upd, htu] using hc
        exfalso
        rcases hct i c hc' with h1 | h2 | h3 | h4 | h4p | ⟨p, _, h5⟩ | ⟨_, _, _, hno, hic⟩ | ⟨n, r, rec, _, _, h7 | h7⟩
        · subst h1; exact absurd ho (by (try dsimp only); decide)
        · subst h2; exact absurd ho (by (try dsimp only); decide)
        · subst h3; exact absurd ho (by (try dsimp only); decide)
        · subst h4; exact absurd ho (by (try dsimp only); decide)
        · subst h4p; exact absurd ho (by (try dsimp only); decide)
        · subst h5; exact privRight_no_once p ho
        · exact installCopy_no_once hic hno ho
        · subst h7; exact absurd ho (by (try dsimp only); decide)
        · subst h7; exact absurd ho (by (try dsimp only); decide)
      · have hl' : (s.tasks t).live = true := by simpa [upd, htu, htv] using hl
        have hc' : (s.tasks t).caps i = some c := by simpa [upd, htu, htv] using hc
        exact Or.inl ⟨hl', hc'⟩
  | supervisor v e ct _ _ _ _ hct =>
    by_cases htv : t = v
    · subst htv
      have hc' : ct i = some c := by simpa using hc
      exfalso
      rcases hct i c hc' with h | h | h | h | h | h | h | h | ⟨p, _, h⟩ <;> subst h <;> exact absurd ho (by (try dsimp only); decide)
    · have hl' : (s.tasks t).live = true := by simpa [upd, htv] using hl
      have hc' : (s.tasks t).caps i = some c := by simpa [upd, htv] using hc
      exact Or.inl ⟨hl', hc'⟩

end MISCIS
