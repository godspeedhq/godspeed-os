/-
  Tests/Flight.lean: a capability's whole journey, in one model.

  From `st2` (the supervisor holds SEND|GRANT for the child's endpoint 101 in slot 2):
  1. the supervisor copies it into slot 3, then sends the copy in a message on slot 2 (`post`): it leaves the table,
     is in flight, and lands in the child's slot 1 (`install`); at each step it is in as many places as before;
  2. in another run the child dies while the copy is in flight; the copy is installed back into the supervisor's
     table afterwards, and authorises nothing - a stale capability on arrival (`flight_stale_never_valid`).
-/
import Tests.Capabilities
import MISCIS.Proofs.Held

namespace MISCIS.Tests.Flight
open MISCIS MISCIS.Tests Rights

def S1 : Slot := ⟨1, by decide⟩
def S3 : Slot := ⟨3, by decide⟩

theorem star_lift {a b : State} (h : Star a b) (l : List Cap) : FStar ⟨a, l⟩ ⟨b, l⟩ := by
  induction h with
  | refl => exact FStar.refl _
  | tail _ hs ih => exact FStar.tail ih (FStep.cap (f := ⟨_, l⟩) hs)

def toChild : Cap := ⟨101, SEND ||| GRANT, st1.counter⟩
/-- `DeriveCap`'s copy, without ONCE. -/
def copy : Cap := { toChild with rights := if false then toChild.rights ||| ONCE else toChild.rights }

def d3 : State := st2.setCap T0 S3 (some copy)
def f3 : FState := ⟨d3, []⟩
def f4 : FState := ⟨d3.setCap T0 S3 none, [copy]⟩
def f5 : FState := ⟨(d3.setCap T0 S3 none).setCap T1 S1 (some (narrowRecv copy)), []⟩

theorem toChild_valid : Valid st2 T0 S2 GRANT toChild :=
  ⟨by decide, by decide, ⟨st1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem step3 : Step st2 d3 := Step.derive st2 T0 S2 S3 toChild false toChild_valid (by decide) (by decide)

theorem reach_f3 : FReachable f3 :=
  FStar.tail (star_lift reach2 []) (FStep.cap (f := ⟨st2, []⟩) step3)

theorem step4 : FStep f3 f4 :=
  FStep.post (f := f3) (t := T0) (k := S2) (i := S3) (e := toChild) (g := copy) (once := false)
    ⟨by decide, by decide, ⟨st1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩
    ⟨by decide, by decide, ⟨st1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩ (by decide)

theorem step5 : FStep f4 f5 :=
  FStep.install (f := f4) (u := T1) (j := S1) (g := copy) (l1 := []) (l2 := []) rfl (by decide) (by decide)

theorem reach_f5 : FReachable f5 := FStar.tail (FStar.tail reach_f3 step4) step5

/-- The child holds the capability for its endpoint, nothing is in flight, and the supervisor's slot 3 is empty. -/
theorem delivered : (f5.c.tasks T1).caps S1 = some copy ∧ f5.flight = [] ∧ (f5.c.tasks T0).caps S3 = none := by
  decide

/-- And it was in as many places after each step as before: one copy, moved twice. -/
theorem moved_not_copied : places f4 copy = places f3 copy ∧ places f5 copy = places f4 copy := by
  refine ⟨post_moves (f := f3) (t := T0) (i := S3) (g := copy)
            ⟨by decide, by decide, ⟨st1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩, ?_⟩
  exact install_moves (f := f4) (u := T1) (j := S1) (g := copy) (l1 := []) (l2 := []) rfl (by decide) (by decide)
    (by decide)

/-! ## The child dies while the copy is in flight -/

def k5 : FState := ⟨killState (d3.setCap T0 S3 none) T1 3 4 (fun _ => 0), [copy]⟩

theorem kill_gens : KillGens (d3.setCap T0 S3 none) T1 3 4 (fun _ => 0) := by
  refine ⟨by decide, by decide, ?_, ?_⟩
  · intro e he rec hr
    have h1 : ((d3.setCap T0 S3 none).tasks T1).ep = some 101 := by decide
    rw [h1] at he; cases he
    have h2 : (d3.setCap T0 S3 none).res 101 = some ⟨st1.counter, .alive⟩ := by decide
    rw [h2] at hr; cases hr
    decide
  · intro e r _ ho
    have : (d3.setCap T0 S3 none).owner r = none := rfl
    rw [this] at ho; cases ho

theorem reach_k5 : FReachable k5 :=
  FStar.tail (FStar.tail reach_f3 step4) (FStep.cap (f := f4) (Step.kill _ T1 3 4 (fun _ => 0) (by decide) kill_gens))

/-- The copy is installed back into the supervisor's slot 3 after the child died ... -/
def k6 : FState := ⟨k5.c.setCap T0 S3 (some (narrowRecv copy)), []⟩

theorem step6 : FStep k5 k6 :=
  FStep.install (f := k5) (u := T0) (j := S3) (g := copy) (l1 := []) (l2 := []) rfl (by decide) (by decide)

/-- ... and authorises nothing: its endpoint's record moved past its generation while it was in flight. -/
theorem stale_on_arrival : (k6.c.tasks T0).caps S3 = some copy ∧ ¬ Live k6.c copy := by
  refine ⟨by decide, ?_⟩
  have hr : k5.c.res copy.rid = some ⟨3, .dead⟩ := by decide
  exact flight_stale_never_valid reach_k5 (FStar.tail (FStar.refl _) step6) hr (by decide)

/-! ## What `Gone` sees (`ResourceHeld`, Proofs/Held.lean): a capability in a table, and one in no table at all -/

theorem held_in_a_table : ¬ Gone f3 101 st1.counter := by
  intro h; exact h.1 T0 S3 copy (by decide) (by decide) rfl rfl (by unfold Usable; decide)

/-- The case a look at the tables alone would miss: `copy` has left the sender's slot and is in no table yet. -/
theorem held_in_flight : ¬ Gone f4 101 st1.counter := by
  intro h; exact h.2 copy (by simp [f4]) rfl rfl (by unfold Usable; decide)

end MISCIS.Tests.Flight
