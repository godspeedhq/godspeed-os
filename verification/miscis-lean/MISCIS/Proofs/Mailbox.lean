/-
  MISCIS/Proofs/Mailbox.lean - a refused reply is never received.
-/
import MISCIS.Mailbox

namespace MISCIS.Mailbox

def b2n : Bool → Nat
  | true => 1
  | false => 0

/-- At most one reply exists, ever: in the queue, taken, or refused - and only once the server has replied. -/
def MInv (s : Mb) : Prop := s.q.count .reply + b2n s.got + b2n s.dropped = b2n s.replied

theorem minv_start : MInv Mb.start := rfl

theorem minv_step {s s' : Mb} (c : MInv s) (h : MStep s s') : MInv s' := by
  unfold MInv at c ⊢
  cases h with
  | other => simpa [List.count_append] using c
  | reply hr =>
    rw [hr] at c
    cases hg : s.got <;> cases hd : s.dropped <;> rw [hg, hd] at c <;> simp only [b2n] at c <;>
      split <;> simp [List.count_append, b2n] <;> simp_all
  | @take l1 l2 hq hg =>
    rw [hq, hg] at c
    simp [List.count_append, b2n] at c ⊢; omega

theorem minv_star {a b : Mb} (h : MStar a b) (ha : MInv a) : MInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact minv_step ih hs

/-- `dropped` is never cleared. -/
theorem dropped_stays {s s' : Mb} (h : MStep s s') (hd : s.dropped = true) : s'.dropped = true := by
  cases h with
  | other => exact hd
  | reply => split <;> simp [hd]
  | take => exact hd

theorem star_trans {a b c : Mb} (h1 : MStar a b) (h2 : MStar b c) : MStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact MStar.tail ih hs

theorem dropped_star {a b : Mb} (h : MStar a b) (hd : a.dropped = true) : b.dropped = true := by
  induction h with
  | refl => exact hd
  | tail _ hs ih => exact dropped_stays hs ih

/-- Once the reply is refused, the caller never has it: every state after one where the reply was dropped has
`got = false`. -/
theorem dropped_never_received {s s' : Mb} (hs : MStar Mb.start s) (hd : s.dropped = true) (h : MStar s s') :
    s'.got = false := by
  have c := minv_star (star_trans hs h) minv_start
  have hd' := dropped_star h hd
  unfold MInv at c
  cases hg : s'.got
  · rfl
  · rw [hg, hd'] at c
    cases hr : s'.replied <;> rw [hr] at c <;> simp [b2n] at c

end MISCIS.Mailbox
