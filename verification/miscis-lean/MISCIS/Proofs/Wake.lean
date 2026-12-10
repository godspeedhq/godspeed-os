/-
  MISCIS/Proofs/Wake.lean - with the repair, a short sleep never returns before its deadline.
  Tests/Wake.lean shows that without it, the second of two sleeps returns at once.
-/
import MISCIS.Wake

namespace MISCIS.Wake

/-- `fixed` never changes. -/
theorem fixed_step {w w' : W} (h : WStep w w') : w'.fixed = w.fixed := by
  cases h with
  | recvBlock => split <;> rfl
  | sleep => split <;> rfl
  | _ => rfl

/-- Every recorded sleep returned at or after the time it asked for. -/
def OnTime (w : W) : Prop := ∀ p ∈ w.slept, p.1 ≤ p.2

theorem onTime_step {w w' : W} (hfx : w.fixed = true) (hI : OnTime w) (h : WStep w w') : OnTime w' := by
  cases h with
  | tick => exact hI
  | recvBlock => split <;> exact hI
  | recvWake => exact hI
  | @sleep hr d hd =>
    simp only [hfx, Bool.not_true, Bool.and_false, Bool.false_eq_true, ↓reduceIte]
    exact hI
  | @fire u ha hu =>
    intro p hp
    rcases List.mem_cons.1 hp with rfl | hp
    · exact hu
    · exact hI p hp

/-- With the repair, from boot, no short sleep ever returns early. -/
theorem sleep_on_time {w : W} (h : WStar (W.boot true) w) : OnTime w := by
  suffices ∀ {a b : W}, WStar a b → a.fixed = true → OnTime a → b.fixed = true ∧ OnTime b from
    (this h rfl (by intro p hp; cases hp)).2
  intro a b hab
  induction hab with
  | refl => exact fun h1 h2 => ⟨h1, h2⟩
  | tail _ hs ih =>
    intro h1 h2
    obtain ⟨hf, ho⟩ := ih h1 h2
    exact ⟨(fixed_step hs).trans hf, onTime_step hf ho hs⟩

end MISCIS.Wake
