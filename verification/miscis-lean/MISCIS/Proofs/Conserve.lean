/-
  MISCIS/Proofs/Conserve.lean - the kernel never duplicates a message (CAP-L9, for the leg in flight).

  Discovery report, CAP-L9: "A moved capability is in exactly one place at any time: the sender's table, a queued
  message, the receiver's pending list or table, or dropped with a log line. Never two." A capability in flight
  travels inside a message, so for that leg the property is about messages: the kernel never makes a second copy
  of one.

  `placesOn s e m` counts the places message `m` is held for endpoint `e`: its queue, and the records of senders
  blocked on it. `places_step`: no step adds more than one, and a step that adds one is a send of that message to
  that endpoint - appended to the queue, or recorded for a sender that was ready and is now blocked. Promoting a
  blocked sender MOVES its message (one record gone, one queue entry added); a death or a registration drains; a
  receive takes one out.

  The table legs (sender's table, receiver's table) are the capability model's `transfer`, which is one step there
  and so trivially in one place; joining the two legs into a single step is recorded in docs/limitations.md.
-/
import MISCIS.Proofs.Order

namespace MISCIS

/-! ## Counting over a list of distinct things -/

theorem countP_congr' {α : Type} {l : List α} {q q' : α → Bool} (h : ∀ x ∈ l, q' x = q x) :
    l.countP q' = l.countP q := by
  induction l with
  | nil => rfl
  | cons x xs ih =>
    rw [List.countP_cons, List.countP_cons, h x (List.mem_cons_self ..),
      ih (fun y hy => h y (List.mem_cons_of_mem _ hy))]

theorem countP_mono' {α : Type} {l : List α} {q q' : α → Bool} (h : ∀ x, q' x = true → q x = true) :
    l.countP q' ≤ l.countP q := by
  induction l with
  | nil => exact Nat.le_refl _
  | cons x xs ih =>
    rw [List.countP_cons, List.countP_cons]
    cases hq' : q' x <;> cases hq : q x <;> simp_all <;> omega

/-- Changing a predicate at ONE element of a list without repeats changes the count by that element alone. -/
theorem countP_point {α : Type} [DecidableEq α] {l : List α} (hnd : l.Nodup) {a : α} (ha : a ∈ l)
    {q q' : α → Bool} (h : ∀ x, x ≠ a → q' x = q x) :
    l.countP q' + (if q a then 1 else 0) = l.countP q + (if q' a then 1 else 0) := by
  induction l with
  | nil => cases ha
  | cons x xs ih =>
    rw [List.nodup_cons] at hnd
    rw [List.countP_cons, List.countP_cons]
    by_cases hx : x = a
    · subst hx
      have : xs.countP q' = xs.countP q :=
        countP_congr' (fun y hy => h y (fun he => hnd.1 (he ▸ hy)))
      rw [this]; omega
    · have ha' : a ∈ xs := by
        rcases List.mem_cons.1 ha with h' | h'
        · exact absurd h'.symm hx
        · exact h'
      have := ih hnd.2 ha'
      rw [h x hx]; omega

/-! ## Where a message is held -/

/-- How many blocked-send records hold message `m` for endpoint `e`. -/
def blkOn (s : Ipc) (e : ResId) (m : Msg) : Nat :=
  (List.finRange MAX_TASKS).countP (fun t => decide (s.blk t = some (e, m)))

/-- How many places hold message `m` for endpoint `e`: its queue, and blocked senders' records. -/
def placesOn (s : Ipc) (e : ResId) (m : Msg) : Nat := (s.q e).count m + blkOn s e m

/-- A step that only removes records keeps or lowers the record count. -/
theorem blkOn_mono {s s' : Ipc} {e : ResId} {m : Msg} (h : ∀ t, s'.blk t = some (e, m) → s.blk t = some (e, m)) :
    blkOn s' e m ≤ blkOn s e m :=
  countP_mono' (fun t ht => by simp only [decide_eq_true_eq] at ht ⊢; exact h t ht)

/-- One record replaced: the count moves by that record alone. -/
theorem blkOn_upd (s : Ipc) (t : TaskId) (v : Option (ResId × Msg)) (e : ResId) (m : Msg) :
    blkOn { s with blk := upd s.blk t v } e m + (if s.blk t = some (e, m) then 1 else 0) =
    blkOn s e m + (if v = some (e, m) then 1 else 0) := by
  have := countP_point (List.nodup_finRange MAX_TASKS) (List.mem_finRange t)
    (q := fun x => decide (s.blk x = some (e, m)))
    (q' := fun x => decide (upd s.blk t v x = some (e, m)))
    (fun x hx => by simp [upd, hx])
  simp only [upd_same, decide_eq_true_eq] at this
  exact this

theorem places_le {s s' : Ipc} {e : ResId} {m : Msg} (hq : (s'.q e).count m ≤ (s.q e).count m)
    (hb : blkOn s' e m ≤ blkOn s e m) : placesOn s' e m ≤ placesOn s e m := by
  unfold placesOn; omega

/-- What every step does to the places holding a message: at most one more, and one more only by sending it. -/
def PlacesOK (s s' : Ipc) (e : ResId) (m : Msg) : Prop :=
  placesOn s' e m ≤ placesOn s e m + 1 ∧
  (placesOn s e m < placesOn s' e m →
    s'.q e = s.q e ++ [m] ∨ ∃ t, s.run t = .ready ∧ s'.blk t = some (e, m) ∧ s'.run t = .sending e)

theorem placesOK_of_le {s s' : Ipc} {e : ResId} {m : Msg} (h : placesOn s' e m ≤ placesOn s e m) :
    PlacesOK s s' e m :=
  ⟨by omega, fun hlt => absurd hlt (Nat.not_lt.2 h)⟩

/-- A queue that only had a message appended: at most one more of `m`, and one more only if it was `m`. -/
theorem append_count (l : List Msg) (m0 m : Msg) :
    (l ++ [m0]).count m = l.count m + (if m0 = m then 1 else 0) := by
  rw [List.count_append]; simp [List.count_cons]

/-- A step that appends `m0` to endpoint `e0`'s queue and leaves the records alone. -/
theorem places_append {s s' : Ipc} {e0 : ResId} {m0 : Msg} (hq : s'.q = upd s.q e0 (s.q e0 ++ [m0]))
    (hb : s'.blk = s.blk) (e : ResId) (m : Msg) :
    placesOn s' e m ≤ placesOn s e m + 1 ∧ (placesOn s e m < placesOn s' e m → s'.q e = s.q e ++ [m]) := by
  have hbo : blkOn s' e m = blkOn s e m := by unfold blkOn; rw [hb]
  unfold placesOn; rw [hbo, hq]
  by_cases hx : e = e0
  · subst hx
    rw [upd_same, append_count]
    by_cases hm : m0 = m
    · subst hm; simp only [↓reduceIte]; exact ⟨by omega, fun _ => trivial⟩
    · simp only [hm, ↓reduceIte, Nat.add_zero]; exact ⟨by omega, fun h => absurd h (Nat.lt_irrefl _)⟩
  · rw [upd_other _ _ hx]; exact ⟨by omega, fun h => absurd h (Nat.lt_irrefl _)⟩

theorem places_step {s s' : Ipc} (h : IpcStep s s') (e : ResId) (m : Msg) : PlacesOK s s' e m := by
  cases h with
  | @register e0 _ _ =>
    apply placesOK_of_le; apply places_le
    · show (upd s.q e0 [] e).count m ≤ _
      by_cases hx : e = e0
      · subst hx; simp
      · rw [upd_other _ _ hx]; exact Nat.le_refl _
    · exact blkOn_mono (fun t ht => dropOn_keep ht)
  | @killEp e0 =>
    apply placesOK_of_le; apply places_le
    · show (upd s.q e0 [] e).count m ≤ _
      by_cases hx : e = e0
      · subst hx; simp
      · rw [upd_other _ _ hx]; exact Nat.le_refl _
    · exact blkOn_mono (fun t ht => dropOn_keep ht)
  | @killTask t0 =>
    apply placesOK_of_le
    exact places_le (s := s) (Nat.le_refl _) (blkOn_mono (fun t ht => upd_none_sub ht))
  | spawnTask _ => exact placesOK_of_le (Nat.le_refl _)
  | reply _ => exact placesOK_of_le (Nat.le_refl _)
  | recvEmpty _ _ _ => exact placesOK_of_le (Nat.le_refl _)
  | @recvNone t e0 m0 rest _ hq _ =>
    apply placesOK_of_le
    refine places_le (s := s) ?_ (Nat.le_refl _)
    show (upd s.q e0 rest e).count m ≤ _
    by_cases hx : e = e0
    · subst hx; rw [upd_same, hq, List.count_cons]; omega
    · rw [upd_other _ _ hx]; exact Nat.le_refl _
  | @sendRoom t e0 m0 _ _ _ =>
    obtain ⟨h1, h2⟩ := places_append (s := s)
      (s' := { s with q := upd s.q e0 (s.q e0 ++ [m0]), run := fun u => wakeRecv e0 (s.run u) }) rfl rfl e m
    exact ⟨h1, fun hlt => Or.inl (h2 hlt)⟩
  | @kernelSend e0 m0 _ _ =>
    obtain ⟨h1, h2⟩ := places_append (s := s)
      (s' := { s with q := upd s.q e0 (s.q e0 ++ [m0]), run := fun u => wakeRecv e0 (s.run u) }) rfl rfl e m
    exact ⟨h1, fun hlt => Or.inl (h2 hlt)⟩
  | @call t e0 m0 _ _ _ =>
    obtain ⟨h1, h2⟩ := places_append (s := s)
      (s' := { s with q := upd s.q e0 (s.q e0 ++ [m0]),
                      run := upd (fun u => wakeRecv e0 (s.run u)) t (.awaiting e0) }) rfl rfl e m
    exact ⟨h1, fun hlt => Or.inl (h2 hlt)⟩
  | @sendFull t e0 m0 hr _ _ =>
    have hu := blkOn_upd s t (some (e0, m0)) e m
    have hb' : blkOn { s with blk := upd s.blk t (some (e0, m0)), run := upd s.run t (.sending e0),
                               seq := upd s.seq t s.next, next := s.next + 1 } e m
        = blkOn { s with blk := upd s.blk t (some (e0, m0)) } e m := rfl
    unfold PlacesOK placesOn
    simp only
    rw [hb']
    refine ⟨by split at hu <;> split at hu <;> omega, fun hlt => ?_⟩
    right
    by_cases hv : (some (e0, m0) : Option (ResId × Msg)) = some (e, m)
    · simp only [Option.some.injEq, Prod.mk.injEq] at hv
      obtain ⟨rfl, rfl⟩ := hv
      exact ⟨t, hr, by simp, by simp⟩
    · exfalso; simp only [hv, ↓reduceIte, Nat.add_zero] at hu; split at hu <;> omega
  | @recvPromote t u e0 m0 m' rest _ hq hb _ =>
    apply placesOK_of_le
    have hu := blkOn_upd s u none e m
    have hb' : blkOn { s with q := upd s.q e0 (rest ++ [m']), blk := upd s.blk u none,
                              run := upd s.run u .ready } e m
        = blkOn { s with blk := upd s.blk u none } e m := rfl
    unfold placesOn; simp only; rw [hb']
    simp only [reduceCtorEq, ↓reduceIte, Nat.add_zero] at hu
    by_cases hx : e = e0
    · subst hx
      rw [upd_same, append_count, hq, List.count_cons]
      rw [hb] at hu
      by_cases hm : m' = m
      · subst hm; simp at hu; split <;> omega
      · have : ¬ (some (e, m') : Option (ResId × Msg)) = some (e, m) := by simp [hm]
        simp only [this, ↓reduceIte, Nat.add_zero] at hu
        simp only [hm, ↓reduceIte, Nat.add_zero]; split <;> omega
    · rw [upd_other _ _ hx]
      have : ¬ s.blk u = some (e, m) := by rw [hb]; simp [Ne.symm hx]
      simp only [this, ↓reduceIte, Nat.add_zero] at hu; omega

/-! ## The theorem, stated for a reader -/

/-- CAP-L9, for the leg in flight: no step makes a second copy of a message. Each step adds at most one place
holding message `m` for endpoint `e`, and only by sending it: appended to the queue, or recorded for a sender that
was ready and has just blocked. Moving a blocked sender's message into the queue, a death, a registration and a
receive add nothing. -/
theorem no_duplication {s s' : Ipc} (h : IpcStep s s') (e : ResId) (m : Msg) :
    placesOn s' e m ≤ placesOn s e m + 1 ∧
    (placesOn s e m < placesOn s' e m →
      s'.q e = s.q e ++ [m] ∨ ∃ t, s.run t = .ready ∧ s'.blk t = some (e, m) ∧ s'.run t = .sending e) :=
  places_step h e m

end MISCIS
