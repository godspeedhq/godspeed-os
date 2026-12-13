/-
  MISCIS/Proofs/Sender.lean - the sender's stamp cannot be forged (backlog/fixed/118).

  For a stamped resource `r` (SERVICE_CONTROL or PACKAGE_CONTROL, MISCIS/Sender.lean), `SInv` holds in every
  reachable stamped state (`sinv_reachable`), so a receiver whose last-received flag is set got it from a task that
  held `r` with WRITE at some moment of the run (`controls_flag_honest`): no
  queue, no receive taken from the middle of one, no kernel-made message and no capability step can produce a set
  flag from a task that never held it. That is what lets the supervisor refuse a restart or a spawn from a sender
  that could not have given it itself, and a package command from one that held neither. `packages_flag_honest` is
  the same theorem for PACKAGE_CONTROL, named, because that is the stamp `godspeed-pm` rides.
-/
import MISCIS.Sender

namespace MISCIS
open Rights

theorem sinv_init (r : ResId) : SInv r (SState.init r) := by
  refine ⟨fun _ h => h, ?_, ?_⟩
  · intro e x hx _
    have hx : x ∈ ([] : List Stamped) := hx
    simp at hx
  · intro t h
    have h : false = true := h
    simp at h

theorem sinv_step {r : ResId} {s s' : SState} (hi : SInv r s) (h : SStep r s s') : SInv r s' := by
  obtain ⟨h1, h2, h3⟩ := hi
  cases h with
  | cap c' _ =>
    exact ⟨fun _ hu => Or.inr hu, fun e x hx hc => Or.inl (h2 e x hx hc), fun t ht => Or.inl (h3 t ht)⟩
  | send t e m b _ hb =>
    refine ⟨h1, ?_, h3⟩
    intro e' x hx hc
    have hx : x ∈ upd s.q e (s.q e ++ [⟨m, b, t⟩]) e' := hx
    by_cases he : e' = e
    · subst he
      rw [upd_same] at hx
      rcases List.mem_append.mp hx with hx | hx
      · exact h2 _ x hx hc
      · rw [List.mem_singleton] at hx
        subst hx
        exact h1 t (hb.mp hc)
    · rw [upd_other _ _ he] at hx
      exact h2 e' x hx hc
  | kernelSend e m who =>
    refine ⟨h1, ?_, h3⟩
    intro e' x hx hc
    have hx : x ∈ upd s.q e (s.q e ++ [⟨m, false, who⟩]) e' := hx
    by_cases he : e' = e
    · subst he
      rw [upd_same] at hx
      rcases List.mem_append.mp hx with hx | hx
      · exact h2 _ x hx hc
      · rw [List.mem_singleton] at hx
        subst hx
        have hc : false = true := hc
        simp at hc
    · rw [upd_other _ _ he] at hx
      exact h2 e' x hx hc
  | recv t e pre post x hq =>
    refine ⟨h1, ?_, ?_⟩
    · intro e' y hy hc
      have hy : y ∈ upd s.q e (pre ++ post) e' := hy
      by_cases he : e' = e
      · subst he
        rw [upd_same] at hy
        refine h2 e' y ?_ hc
        rw [hq]
        rcases List.mem_append.mp hy with hy | hy
        · exact List.mem_append.mpr (Or.inl hy)
        · exact List.mem_append.mpr (Or.inr (List.mem_cons.mpr (Or.inr hy)))
      · rw [upd_other _ _ he] at hy
        exact h2 e' y hy hc
    · intro t' ht
      have ht : upd s.last t x.controls t' = true := ht
      show s.ever (upd s.lastFrom t x.sender t')
      by_cases htt : t' = t
      · subst htt
        rw [upd_same] at ht ⊢
        refine h2 e x ?_ ht
        rw [hq]
        exact List.mem_append.mpr (Or.inr (List.mem_cons.mpr (Or.inl rfl)))
      · rw [upd_other _ _ htt] at ht ⊢
        exact h3 t' ht
  | take t =>
    refine ⟨h1, h2, ?_⟩
    intro t' ht
    have ht : upd s.last t false t' = true := ht
    by_cases htt : t' = t
    · subst htt
      rw [upd_same] at ht
      simp at ht
    · rw [upd_other _ _ htt] at ht
      exact h3 t' ht
  | drain e =>
    refine ⟨h1, ?_, h3⟩
    intro e' x hx hc
    have hx : x ∈ upd s.q e [] e' := hx
    by_cases he : e' = e
    · subst he
      rw [upd_same] at hx
      simp at hx
    · rw [upd_other _ _ he] at hx
      exact h2 e' x hx hc

/-- The invariant holds in every reachable stamped state. -/
theorem sinv_reachable {r : ResId} {s : SState} (h : SReach r s) : SInv r s := by
  induction h with
  | init => exact sinv_init r
  | step _ hs ih => exact sinv_step ih hs

/-- A set flag is honest: the task that sent the message a receiver last took held `r` with WRITE at some moment of
the run. A task that never held it can never be read as having sent with it. -/
theorem controls_flag_honest {r : ResId} {s : SState} (h : SReach r s) {t : TaskId} (hl : s.last t = true) :
    s.ever (s.lastFrom t) :=
  (sinv_reachable h).2.2 t hl

/-- ...and the same of every message still queued: a stamped message's sender held `r` with WRITE. -/
theorem queued_flag_honest {r : ResId} {s : SState} (h : SReach r s) {e : ResId} {x : Stamped} (hx : x ∈ s.q e)
    (hc : x.controls = true) : s.ever x.sender :=
  (sinv_reachable h).2.1 e x hx hc

/-- The package stamp (bit 41), named: a receiver that reads it set got the message from a task that held
PACKAGE_CONTROL with WRITE at some moment of the run - `godspeed-pm`, or another holder the supervisor named. -/
theorem packages_flag_honest {s : SState} (h : SReach PACKAGE_CONTROL s) {t : TaskId} (hl : s.last t = true) :
    s.ever (s.lastFrom t) :=
  controls_flag_honest h hl

end MISCIS
