/-
  Tests/Mailbox.lean - sixteen other messages fill the caller's mailbox while it waits, and the server's reply is
  refused. From there the caller never receives it (`dropped_never_received`).
-/
import MISCIS.Mailbox
import MISCIS.Proofs.Mailbox

namespace MISCIS.Tests.Mailbox
open MISCIS.Mailbox

def fill : Nat → Mb
  | 0 => Mb.start
  | n + 1 => { fill n with q := (fill n).q ++ [.other] }

theorem fill_len (n : Nat) : (fill n).q.length = n := by
  induction n with
  | zero => rfl
  | succ k ih => simp [fill, ih]

theorem fill_flags (n : Nat) : (fill n).replied = false ∧ (fill n).dropped = false ∧ (fill n).got = false := by
  induction n with
  | zero => exact ⟨rfl, rfl, rfl⟩
  | succ k ih => exact ih

theorem reach_fill {n : Nat} (hn : n ≤ DEPTH) : MStar Mb.start (fill n) := by
  induction n with
  | zero => exact MStar.refl _
  | succ k ih =>
    exact MStar.tail (ih (by omega)) (MStep.other (by rw [fill_len]; omega))

/-- The reply, refused. -/
def full : Mb := { fill DEPTH with replied := true, dropped := true }

theorem reach_full : MStar Mb.start full := by
  have h := MStar.tail (reach_fill (n := DEPTH) (Nat.le_refl _)) (MStep.reply (fill_flags DEPTH).1)
  have hfull : ¬ (fill DEPTH).q.length < DEPTH := by rw [fill_len]; omega
  simp only [hfull, ↓reduceIte] at h
  exact h

/-- The caller is still waiting, the server has answered, and the reply is in no queue: it never arrives. -/
theorem reply_lost : full.replied = true ∧ full.got = false ∧ (∀ s', MStar full s' → s'.got = false) :=
  ⟨rfl, (fill_flags DEPTH).2.2, fun _ h => dropped_never_received reach_full rfl h⟩

end MISCIS.Tests.Mailbox
