/-
  Tests/Wake.lean - two 500 us sleeps in a row, as a driver timing a device's settle delays would make them.

  Without the repair: the first blocks and the timer wakes it, setting the flag; the second consumes the flag and
  returns at the moment it was called, 500 us early. With it, the second blocks like the first.
-/
import MISCIS.Wake
import MISCIS.Proofs.Wake

namespace MISCIS.Tests.Wake
open MISCIS.Wake

def sleepS (w : W) (d : Nat) : W :=
  if w.wp && !w.fixed then { w with wp := false, slept := (w.now + d, w.now) :: w.slept }
  else { w with wp := false, phase := .asleep (w.now + d) }
def fireS (w : W) (u : Nat) : W := { w with phase := .running, wp := true, slept := (u, w.now) :: w.slept }
def waitS (w : W) (n : Nat) : W := { w with now := w.now + n }

theorem ticks {w : W} (n : Nat) : WStar w (waitS w n) := by
  induction n with
  | zero => exact WStar.refl _
  | succ k ih =>
    have : waitS w (k + 1) = { waitS w k with now := (waitS w k).now + 1 } := by
      simp [waitS]; omega
    rw [this]; exact WStar.tail ih WStep.tick

theorem star_trans {a b c : W} (h1 : WStar a b) (h2 : WStar b c) : WStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact WStar.tail ih hs

def v1 : W := sleepS (W.boot false) 500
def v2 : W := waitS v1 500
def v3 : W := fireS v2 500
def v4 : W := sleepS v3 500

theorem reach_v4 : WStar (W.boot false) v4 := by
  have h1 : WStar (W.boot false) v1 := WStar.tail (WStar.refl _) (WStep.sleep rfl 500 (by decide))
  have h2 : WStar (W.boot false) v2 := star_trans h1 (ticks 500)
  have h3 : WStar (W.boot false) v3 := WStar.tail h2 (WStep.fire (u := 500) rfl (by decide))
  exact WStar.tail h3 (WStep.sleep rfl 500 (by decide))

/-- The second sleep asked to wait until 1000 and returned at 500, the moment it was called. -/
theorem second_sleep_early : v4.slept.head? = some (1000, 500) := by decide

/-- With the repair, the same second sleep blocks until 1000. -/
theorem fixed_second_blocks :
    let w := sleepS (fireS (waitS (sleepS (W.boot true) 500) 500) 500) 500
    w.phase = .asleep 1000 ∧ w.slept = [(500, 500)] := by decide

end MISCIS.Tests.Wake
