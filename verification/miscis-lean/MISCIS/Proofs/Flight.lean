/-
  MISCIS/Proofs/Flight.lean - capabilities in flight keep every capability guarantee, and travel without copying.

  1. `finv_reachable`: in every state of the flight model, the capability invariant `Inv` holds, and every
     capability in flight names a registered resource at no higher a generation and is not IMAGE_SPAWN. So every
     theorem that rests on `Inv` - IMAGE_SPAWN's confinement, one supervisor, the stable gates - holds with
     capabilities in flight (`flight_only_supervisor_holds_image_spawn` restates one).
  2. `flight_stale_never_valid`: generations still only rise, so a capability that waited in a message while its
     resource ended authorises nothing when it arrives.
  3. CAP-L9 as one model (`post_moves`, `install_moves`, `discard_drops`): count the places holding a capability -
     table slots of live tasks, and messages. A post moves it from a table into flight, an install from flight into
     a table, and the count is unchanged; a discard lowers it by one. A transfer never makes a second copy.
-/
import MISCIS.Flight
import MISCIS.Proofs.Capabilities
import MISCIS.Proofs.Conserve

namespace MISCIS
open Rights

/-- Every capability in flight names a registered resource at no higher a generation, and is not IMAGE_SPAWN. -/
def FlightOK (f : FState) : Prop :=
  ∀ g ∈ f.flight, (∃ rec, f.c.res g.rid = some rec ∧ g.gen ≤ rec.gen) ∧ g.rid ≠ IMAGE_SPAWN

theorem mem_of_mem_removed {l1 l2 : List Cap} {g x : Cap} (hx : x ∈ l1 ++ l2) : x ∈ l1 ++ g :: l2 := by
  rcases List.mem_append.1 hx with h | h
  · exact List.mem_append.2 (Or.inl h)
  · exact List.mem_append.2 (Or.inr (List.mem_cons_of_mem _ h))

theorem finv_step {f f' : FState} (hI : Inv f.c) (hF : FlightOK f) (h : FStep f f') : Inv f'.c ∧ FlightOK f' := by
  cases h with
  | cap hst =>
    refine ⟨inv_step hI hst, ?_⟩
    intro g hg
    obtain ⟨⟨rec, hr, hle⟩, himg⟩ := hF g hg
    obtain ⟨rec', hr', hle'⟩ := gen_mono_step hI hst hr
    exact ⟨⟨rec', hr', Nat.le_trans hle hle'⟩, himg⟩
  | @post t k i e g once he hg hik =>
    refine ⟨inv_remove hI t i, ?_⟩
    intro x hx
    rcases List.mem_cons.1 hx with rfl | hx
    · obtain ⟨rec, hr, hle⟩ := valid_gen hg
      exact ⟨⟨rec, by simpa using hr, hle⟩, by rw [onceIf_rid]; exact valid_grant_not_image hI hg⟩
    · obtain ⟨⟨rec, hr, hle⟩, himg⟩ := hF x hx
      exact ⟨⟨rec, by simpa using hr, hle⟩, himg⟩
  | @install u j g l1 l2 hf hl hj =>
    have hgm : g ∈ f.flight := by rw [hf]; exact List.mem_append.2 (Or.inr (List.mem_cons_self ..))
    obtain ⟨⟨rec, hr, hle⟩, himg⟩ := hF g hgm
    refine ⟨inv_setCap hI ?_ ?_, ?_⟩
    · intro c hc; cases hc; rw [narrowRecv_rid, narrowRecv_gen]; exact ⟨rec, hr, hle⟩
    · intro c hc hr'; cases hc; rw [narrowRecv_rid] at hr'; exact absurd hr' himg
    · intro x hx
      have hx' : x ∈ f.flight := by rw [hf]; exact mem_of_mem_removed hx
      obtain ⟨⟨rec, hr, hle⟩, himg⟩ := hF x hx'
      exact ⟨⟨rec, by simpa using hr, hle⟩, himg⟩
  | @discard g l1 l2 hf =>
    refine ⟨hI, ?_⟩
    intro x hx
    exact hF x (by rw [hf]; exact mem_of_mem_removed hx)

theorem finv_star {a b : FState} (h : FStar a b) (hI : Inv a.c) (hF : FlightOK a) : Inv b.c ∧ FlightOK b := by
  induction h with
  | refl => exact ⟨hI, hF⟩
  | tail _ hs ih => exact finv_step ih.1 ih.2 hs

theorem finv_reachable {f : FState} (h : FReachable f) : Inv f.c ∧ FlightOK f :=
  finv_star h inv_init (by intro g hg; cases hg)

/-- IMAGE_SPAWN's confinement, with capabilities in flight: only the supervisor holds it. -/
theorem flight_only_supervisor_holds_image_spawn {f : FState} (h : FReachable f) {t : TaskId} {need : Rights}
    (hh : Holds f.c t IMAGE_SPAWN need) : (f.c.tasks t).isSup = true := by
  obtain ⟨hl, i, c, hc, hr, _⟩ := hh
  exact ((finv_reachable h).1.imgSpawn t hl i c hc hr).1

/-! ## Generations still only rise -/

theorem fgen_mono_step {f f' : FState} (hI : Inv f.c) (h : FStep f f') {r : ResId} {rec : Rec}
    (hr : f.c.res r = some rec) : ∃ rec', f'.c.res r = some rec' ∧ rec.gen ≤ rec'.gen := by
  cases h with
  | cap hst => exact gen_mono_step hI hst hr
  | post => exact ⟨rec, by simpa using hr, Nat.le_refl _⟩
  | install => exact ⟨rec, by simpa using hr, Nat.le_refl _⟩
  | discard => exact ⟨rec, hr, Nat.le_refl _⟩

theorem fgen_mono_star {f f' : FState} (hreach : FReachable f) (h : FStar f f') {r : ResId} {rec : Rec}
    (hr : f.c.res r = some rec) : ∃ rec', f'.c.res r = some rec' ∧ rec.gen ≤ rec'.gen := by
  induction h with
  | refl => exact ⟨rec, hr, Nat.le_refl _⟩
  | @tail b c hab hbc ih =>
    obtain ⟨rec1, hr1, hle1⟩ := ih
    have hIb := (finv_star hab (finv_reachable hreach).1 (finv_reachable hreach).2).1
    obtain ⟨rec2, hr2, hle2⟩ := fgen_mono_step hIb hbc hr1
    exact ⟨rec2, hr2, Nat.le_trans hle1 hle2⟩

/-- A stale capability never passes the check again, in the flight model - including one that was in a message
when its resource ended, and is installed afterwards. -/
theorem flight_stale_never_valid {f f' : FState} (hreach : FReachable f) (h : FStar f f') {c : Cap} {rec : Rec}
    (hr : f.c.res c.rid = some rec) (hlt : c.gen < rec.gen) : ¬ Live f'.c c := by
  rintro ⟨rec', hr', _, hg⟩
  obtain ⟨rec'', hr'', hle⟩ := fgen_mono_star hreach h hr
  rw [hr'] at hr''; cases hr''
  omega

/-! ## CAP-L9: a transfer moves a capability; it never makes a second -/

/-- One summand of a sum over a list without repeats changed: the sum changes by that summand alone. -/
theorem sum_point {α : Type} [DecidableEq α] {l : List α} (hnd : l.Nodup) {a : α} (ha : a ∈ l)
    {F F' : α → Nat} (h : ∀ x, x ≠ a → F' x = F x) :
    (l.map F').sum + F a = (l.map F).sum + F' a := by
  induction l with
  | nil => cases ha
  | cons x xs ih =>
    rw [List.nodup_cons] at hnd
    simp only [List.map_cons, List.sum_cons]
    by_cases hx : x = a
    · subst hx
      have : (xs.map F').sum = (xs.map F).sum := by
        congr 1; apply List.map_congr_left; intro y hy; exact h y (fun he => hnd.1 (he ▸ hy))
      rw [this]; omega
    · have ha' : a ∈ xs := by
        rcases List.mem_cons.1 ha with h' | h'
        · exact absurd h'.symm hx
        · exact h'
      have := ih hnd.2 ha'
      rw [h x hx]; omega

/-- How many slots of live tasks hold `c`. -/
def rowCount (s : State) (c : Cap) (t : TaskId) : Nat :=
  if (s.tasks t).live then (List.finRange CAP_SLOTS).countP (fun i => decide ((s.tasks t).caps i = some c)) else 0

def tabCount (s : State) (c : Cap) : Nat := ((List.finRange MAX_TASKS).map (rowCount s c)).sum

/-- How many places hold `c`: table slots of live tasks, and messages in flight. -/
def places (f : FState) (c : Cap) : Nat := tabCount f.c c + f.flight.count c

/-- Writing one slot of a live task changes the table count by that slot alone. -/
theorem tab_setCap (s : State) {t : TaskId} (hl : (s.tasks t).live = true) (i : Slot) (o : Option Cap) (c : Cap) :
    tabCount (s.setCap t i o) c + (if (s.tasks t).caps i = some c then 1 else 0) =
    tabCount s c + (if o = some c then 1 else 0) := by
  have hrow : rowCount (s.setCap t i o) c t + (if (s.tasks t).caps i = some c then 1 else 0) =
      rowCount s c t + (if o = some c then 1 else 0) := by
    unfold rowCount
    rw [setCap_live, hl]; simp only [↓reduceIte]
    have := countP_point (List.nodup_finRange CAP_SLOTS) (List.mem_finRange i)
      (q := fun k => decide ((s.tasks t).caps k = some c))
      (q' := fun k => decide (((s.setCap t i o).tasks t).caps k = some c))
      (fun k hk => by simp [State.setCap, upd, hk])
    simpa [State.setCap, upd] using this
  have hsum := sum_point (List.nodup_finRange MAX_TASKS) (List.mem_finRange t)
    (F := rowCount s c) (F' := rowCount (s.setCap t i o) c)
    (fun u hu => by unfold rowCount; simp [State.setCap, upd, hu])
  unfold tabCount
  omega

/-- A post moves the capability from a table into flight: the number of places holding it is unchanged. That is the
plain post; `Call`'s (`once`) is like a narrowing install: the table loses the original and the flight gains the
one-shot copy. -/
theorem post_moves {f : FState} {t : TaskId} {i : Slot} {g : Cap} (hg : Valid f.c t i GRANT g) :
    places ⟨f.c.setCap t i none, onceIf false g :: f.flight⟩ g = places f g := by
  show places ⟨f.c.setCap t i none, g :: f.flight⟩ g = places f g
  have h := tab_setCap f.c hg.1 i none g
  rw [hg.2.1] at h; simp at h
  unfold places; simp
  omega

/-- An install moves it from flight into a table. Where SEC-7 leaves it unchanged (every capability but a
delegated one with GRANT), the number of places holding it is unchanged; where SEC-7 narrows it, the flight loses
the original and a table gains the narrowed one. -/
theorem install_moves {f : FState} {u : TaskId} {j : Slot} {g : Cap} {l1 l2 : List Cap}
    (hf : f.flight = l1 ++ g :: l2) (hl : (f.c.tasks u).live = true) (hj : (f.c.tasks u).caps j = none)
    (hn : narrowRecv g = g) :
    places ⟨f.c.setCap u j (some (narrowRecv g)), l1 ++ l2⟩ g = places f g := by
  have h := tab_setCap f.c hl j (some (narrowRecv g)) g
  rw [hj] at h; rw [hn] at h ⊢; simp at h
  unfold places; rw [hf]; simp [List.count_append]
  omega

/-- A discard removes it: one place fewer. -/
theorem discard_drops {f : FState} {g : Cap} {l1 l2 : List Cap} (hf : f.flight = l1 ++ g :: l2) :
    places ⟨f.c, l1 ++ l2⟩ g + 1 = places f g := by
  unfold places; rw [hf]; simp [List.count_append]
  omega

end MISCIS
