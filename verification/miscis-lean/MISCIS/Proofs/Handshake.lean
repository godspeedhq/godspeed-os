/-
  MISCIS/Proofs/Handshake.lean - in every interleaving of the switch-in and the kill, the kernel never frees a task
  a core is still on.

  The invariant says, of each state the switching core can be in, what CORE_CURRENT and CORE_LEAVING hold; that a
  killer past its store has stored Dead; and the two facts the handshake exists for: a core inside or past the
  switch into `n` has a killer of `n` still spinning (the re-read saw Running, so the store of Dead came after the
  publish, and the spin sees CORE_CURRENT), and a killer of `p` past its first load saw CORE_CURRENT off `p`, which
  never returns to `p` - so its second load sees CORE_LEAVING, which names `p` until the core is off it.
-/
import MISCIS.Handshake

namespace MISCIS.Handshake
open MISCIS (TS)

/-- CORE_CURRENT in each state of the switching core, in the kernel. -/
def curOf : CPc → Option Tk
  | .onP | .claimed | .half | .abortP | .abort1P => some .p
  | .published | .switching | .onN | .settled | .abortN | .abort1N => some .n
  | .abort2 | .toSched | .inSched | .cleared => none

/-- CORE_LEAVING in each state of the switching core, in the kernel. -/
def lvOf : CPc → Option Tk
  | .onP | .claimed | .abortP | .settled | .cleared => none
  | .half | .published | .switching | .onN | .abortN | .abort1P | .abort1N | .abort2 | .toSched
  | .inSched => some .p

structure Inv (h : H) : Prop where
  cur    : h.cur = curOf h.cpc
  lv     : h.lv = lvOf h.cpc
  dead   : h.kpc ≠ .ready → h.st h.victim = .dead
  onN    : h.victim = .n → usesN h.cpc = true → h.kpc = .ready ∨ h.kpc = .marked
  read1P : h.victim = .p → h.kpc = .read1 → h.cur ≠ some .p
  freedP : h.victim = .p → h.kpc = .freed → h.cpc = .settled ∨ h.cpc = .cleared

theorem inv_init (v : Tk) : Inv (H.init v) := by
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_⟩ <;> intros <;> simp_all [H.init, usesN]

set_option linter.unusedSimpArgs false in
/-- Every step of the kernel keeps the invariant. The proof takes each step in every state the two cores and the
target can be in, and lets `simp` check the six parts. -/
theorem inv_step {h h' : H} (hi : Inv h) (hs : Step Code.kernel h h') : Inv h' := by
  obtain ⟨hcur, hlv, hdead, honN, hr1, hfr⟩ := hi
  rcases h with ⟨stP, stN, cur, lv, cpc, kpc, v⟩
  cases hs
  all_goals
    (simp only at *
     subst_vars
     (try cases v) <;> (try cases kpc) <;> (try cases cpc) <;> refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩ <;>
       simp_all [curOf, lvOf, usesN, H.st, H.mark, H.load1, H.load2, Code.kernel])

theorem inv_reachable {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) : Inv h := by
  induction hr with
  | refl => exact inv_init v
  | tail _ hs ih => exact inv_step ih hs

/-- **The kill-and-claim handshake, interleaved.** In every interleaving of a core switching from `p` into `n`
with a kill of either on another core, the killer frees a task only when the switching core is not on it. -/
theorem handshake_safe {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) : Safe h := by
  have hi := inv_reachable hr
  intro hf
  cases hv : h.victim with
  | p =>
    rcases hi.freedP hv hf with hc | hc <;> simp [uses, hc, usesP]
  | n =>
    simp only [uses]
    cases hu : usesN h.cpc with
    | false => rfl
    | true => rcases hi.onN hv hu with hk | hk <;> simp_all

end MISCIS.Handshake
