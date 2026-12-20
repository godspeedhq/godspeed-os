/-
  MISCIS/Proofs/JoinHandshake.lean - every interleaving of the handshake is a run of the scheduler model.

  1. `sch_init` - the handshake's start (core 0 on `p`, `n` Ready) is a scheduler state reached from boot.
  2. `refine_step` - each step the kernel's code allows is zero, one or two scheduler steps: the claim is `pick`
     at the re-read, the killer's store is `kill` then `tidy`, the free is `release`.
  3. `handshake_sch_reachable` - so every handshake state reads as a reachable scheduler state, and the scheduler
     model's theorems hold of it (`handshake_one_core` is one).
  4. `free_is_release` - the free is the scheduler's `release`, its guard met: no core is on the slot.
-/
import MISCIS.JoinHandshake
import MISCIS.Proofs.Handshake
import MISCIS.Proofs.Sched

namespace MISCIS.Handshake
open MISCIS (TS Sch SchStep SchStar SchReachable Core TaskId upd)

theorem sch_ext {a b : Sch} (h0 : a.fixed = b.fixed) (h1 : a.valid = b.valid) (h2 : a.st = b.st)
    (h3 : a.fresh = b.fresh) (h4 : a.core = b.core) (h5 : a.cur = b.cur) (h6 : a.wakeP = b.wakeP)
    (h7 : a.deadline = b.deadline) (h8 : a.badge = b.badge) (h9 : a.pend = b.pend) (h10 : a.callAw = b.callAw)
    (h11 : a.blkRec = b.blkRec) (h12 : a.tidied = b.tidied) : a = b := by
  cases a; cases b; simp_all

theorem star0 {a b : Sch} (e : b = a) : SchStar a b := e ▸ SchStar.refl a

theorem star1 {a b c : Sch} (h : SchStep a b) (e : b = c) : SchStar a c := e ▸ SchStar.tail (SchStar.refl _) h

theorem star2 {a b c d : Sch} (h1 : SchStep a b) (h2 : SchStep b c) (e : c = d) : SchStar a d :=
  e ▸ SchStar.tail (SchStar.tail (SchStar.refl _) h1) h2

theorem star_trans {a b c : Sch} (h1 : SchStar a b) (h2 : SchStar b c) : SchStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact SchStar.tail ih hs

/-- Two scheduler states are equal when each field agrees at every slot and core: split on `tP`, `tN`, core 0. -/
macro "sch_close" : tactic => `(tactic|
  (apply sch_ext
   case h5 =>
     funext x
     by_cases hx0 : x = 0 <;>
       simp_all [H.sch, Sch.boot, upd, H.stA, H.st, H.gone, H.tidy, curA, usesN, usesP, tid, H.mark, H.init]
   all_goals
     first
     | rfl
     | (funext x
        by_cases hxP : x = tP <;> by_cases hxN : x = tN <;>
          simp_all [H.sch, Sch.boot, upd, H.stA, H.st, H.gone, H.tidy, curA, usesN, usesP, tid, tP, tN, H.mark, H.init])))

/-- The same, for a step that leaves the switching core where it is: `curA` stays folded. -/
macro "sch_close'" : tactic => `(tactic|
  (apply sch_ext
   case h5 =>
     funext x
     by_cases hx0 : x = 0 <;> simp_all [H.sch, Sch.boot, upd, H.mark]
   all_goals
     first
     | rfl
     | (funext x
        by_cases hxP : x = tP <;> by_cases hxN : x = tN <;>
          simp_all [H.sch, Sch.boot, upd, H.stA, H.st, H.gone, H.tidy, tP, tN, H.mark] <;> rfl)))

theorem sch_valid_p (h : H) : h.sch.valid tP = !h.gone .p := by simp [H.sch]
theorem sch_valid_n (h : H) : h.sch.valid tN = !h.gone .n := by simp [H.sch, tP, tN]
theorem sch_st_p (h : H) : h.sch.st tP = h.stA .p := by simp [H.sch]
theorem sch_st_n (h : H) : h.sch.st tN = h.stA .n := by simp [H.sch, tP, tN]

theorem stA_ne_dead {h : H} {x : Tk} (hs : h.st x ≠ .dead) : h.stA x ≠ .dead := by
  unfold H.stA; split
  · intro h; cases h
  · exact hs

theorem stA_dead {h : H} {x : Tk} (hs : h.st x = .dead) : h.stA x = .dead := by
  simp [H.stA, hs]

/-! ## 1. The start -/

theorem star_eq {a b c : Sch} (h : SchStar a b) (e : b = c) : SchStar a c := e ▸ h

theorem sch_init (v : Tk) : SchStar (Sch.boot true) (H.init v).sch := by
  refine star_eq (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.tail (SchStar.refl _)
    (SchStep.reserve (t := tP) 0 rfl))
    (SchStep.commit (t := tP) (by simp [upd]) (by simp [upd])))
    (SchStep.reserve (t := tN) 0 (by simp [upd, tP, tN, Sch.boot])))
    (SchStep.commit (t := tN) (by simp [upd]) (by simp [upd])))
    (SchStep.pick (c := 0) (t := tP) (by simp [upd, tP, tN]) (by simp [upd, tP, tN]) (by simp [upd, tP, tN])
      (by simp [Sch.boot]))) ?_
  cases v <;> sch_close

/-! ## 2. Each step -/

/-- `p` is never Ready or blocked here: it is Running until a kill marks it Dead. -/
theorem stP_rd {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) : h.stP = .running ∨ h.stP = .dead := by
  induction hr with
  | refl => exact Or.inl rfl
  | @tail b _ _ hs ih =>
    cases hs with
    | mark => cases hv : b.victim <;> simp [H.mark, hv] <;> exact ih
    | _ => simpa using ih

theorem gone_live {h : H} (hi : Inv h) {x : Tk} (hs : h.st x ≠ .dead) : h.gone x = false := by
  unfold H.gone
  by_cases hv : h.victim = x
  · subst hv
    have : h.kpc ≠ .freed := fun hk => hs (hi.dead (by rw [hk]; decide))
    simp [this]
  · simp [hv]

/-- The invariant gives the safety property, in any state it holds of (`handshake_safe`'s argument). -/
theorem inv_safe {h : H} (hi : Inv h) : Safe h := by
  intro hf
  cases hv : h.victim with
  | p => rcases hi.freedP hv hf with hc | hc <;> simp [uses, hc, usesP]
  | n =>
    simp only [uses]
    cases hu : usesN h.cpc with
    | false => rfl
    | true => rcases hi.onN hv hu with hk | hk <;> simp_all

theorem curA_uses {c : CPc} {x : Tk} (h : curA c = some x) : uses c x = true := by
  cases c <;> cases x <;> simp_all [curA, uses, usesN, usesP]

theorem tid_inj {x y : Tk} (h : tid x = tid y) : x = y := by
  cases x <;> cases y <;> first | rfl | (simp [tid, tP, tN] at h)

/-- No core is on a slot the scheduler sees as `tid x` unless the switching core uses `x`. -/
theorem sch_gone {h : H} {x : Tk} (hu : uses h.cpc x = false) (c : Core) : h.sch.cur c ≠ some (tid x) := by
  intro hc
  by_cases h0 : c = 0
  · subst h0
    simp only [H.sch, ↓reduceIte] at hc
    cases hca : curA h.cpc with
    | none => rw [hca] at hc; cases hc
    | some y =>
      rw [hca] at hc
      have := tid_inj (Option.some.inj hc); subst this
      rw [curA_uses hca] at hu; cases hu
  · simp [H.sch, h0] at hc

theorem refine_step {h h' : H} (hi : Inv h) (hp : h.stP = .running ∨ h.stP = .dead)
    (hs : Step Code.kernel h h') : SchStar h.sch h'.sch := by
  cases hs with
  | cas hc hr => exact star0 (by sch_close)
  | casFail hc hr => exact star0 (by sch_close)
  | rel1 _ hc => exact star0 (by sch_close)
  | rel1' hk => cases hk
  | rel2 _ hc => exact star0 (by sch_close)
  | rel2' hk => cases hk
  | pass hc hr =>
    have hgn : h.gone .n = false := gone_live hi (by simp [H.st, hr])
    rcases hp with hp | hp
    · exact star2
        (SchStep.preempt (c := 0) (t := tP) (by simp [H.sch, hc, curA, usesN, usesP, tid])
          (by simp [H.sch, H.stA, H.st, hp, hc, curA, usesN, usesP, tP, tN]))
        (SchStep.pick (c := 0) (t := tN) (by simp [H.sch, hgn, tP, tN])
          (by simp [H.sch, H.stA, H.st, hr, hc, curA, usesN, usesP, upd, tP, tN])
          (by simp [Sch.boot, H.sch]) (by simp [upd]))
        (by sch_close)
    · exact star2
        (SchStep.leave (c := 0) (t := tP) (by simp [H.sch, hc, curA, usesN, usesP, tid])
          (by simp [H.sch, H.stA, H.st, hp, tP, tN]))
        (SchStep.pick (c := 0) (t := tN) (by simp [H.sch, hgn, tP, tN])
          (by simp [H.sch, H.stA, H.st, hr, hc, curA, usesN, usesP, tP, tN])
          (by simp [Sch.boot, H.sch]) (by simp [upd]))
        (by sch_close)
  | pass' hk => cases hk
  | fail _ hc hr => exact star0 (by sch_close)
  | enter hc => exact star0 (by sch_close)
  | settle hc => exact star0 (by sch_close)
  | abortP _ hc => exact star0 (by sch_close)
  | abortN _ hc => exact star0 (by sch_close)
  | abortP' hk => cases hk
  | abortN' hk => cases hk
  | abort2 hc => rcases hc with hc | hc <;> exact star0 (by sch_close)
  | leave hc => exact star0 (by sch_close)
  | land hc =>
    rcases hp with hp | hp
    · exact star1
        (SchStep.preempt (c := 0) (t := tP) (by simp [H.sch, hc, curA, usesN, usesP, tid])
          (by simp [H.sch, H.stA, H.st, hp, hc, curA, usesN, usesP, tP, tN]))
        (by sch_close)
    · exact star1
        (SchStep.leave (c := 0) (t := tP) (by simp [H.sch, hc, curA, usesN, usesP, tid])
          (by simp [H.sch, H.stA, H.st, hp, tP, tN]))
        (by sch_close)
  | clear hc => exact star0 (by sch_close)
  | other =>
    by_cases hd : h.stN = .dead
    · have : ({ h with stN := .dead } : H) = h := by cases h; simp_all
      rw [this]; exact SchStar.refl _
    · have hgn : h.gone .n = false := gone_live hi (by simpa [H.st] using hd)
      have htn : h.tidy .n = false := by
        unfold H.tidy
        by_cases hv : h.victim = .n
        · have : h.kpc = .ready := by
            cases hk' : h.kpc <;> first
              | rfl
              | (exfalso
                 have := hi.dead (by rw [hk']; decide)
                 rw [hv] at this; exact hd this)
          simp [this]
        · simp [hv]
      exact star1
        (SchStep.kill (t := tN) (by rw [sch_valid_n, hgn]; rfl)
          (by rw [sch_st_n]; exact stA_ne_dead (by simpa [H.st] using hd))
          rfl)
        (by sch_close')
  | mark hk hd =>
    cases hv : h.victim with
    | p =>
      rw [hv] at hd
      have hgp : h.gone .p = false := by simp [H.gone, hk]
      exact star2
        (SchStep.kill (t := tP) (by rw [sch_valid_p, hgp]; rfl) (by rw [sch_st_p]; exact stA_ne_dead hd) rfl)
        (SchStep.tidy (t := tP) (by rw [sch_valid_p, hgp]; rfl) (by simp [upd]) rfl)
        (by sch_close')
    | n =>
      rw [hv] at hd
      have hgn : h.gone .n = false := by simp [H.gone, hk]
      exact star2
        (SchStep.kill (t := tN) (by rw [sch_valid_n, hgn]; rfl) (by rw [sch_st_n]; exact stA_ne_dead hd) rfl)
        (SchStep.tidy (t := tN) (by rw [sch_valid_n, hgn]; rfl) (by simp [upd]) rfl)
        (by sch_close')
  | load1 hk hl => exact star0 (by sch_close')
  | retry hk hl => exact star0 (by sch_close')
  | load2 hk hl =>
    have hsafe := inv_safe (inv_step hi (Step.load2 hk hl)) rfl
    have hd := hi.dead (by rw [hk]; decide)
    cases hv : h.victim with
    | p =>
      rw [hv] at hsafe hd
      exact star1
        (SchStep.release (t := tP) (by simp [sch_valid_p, H.gone, hk])
          (by rw [sch_st_p]; exact stA_dead hd) rfl (by simp [H.sch, H.tidy, hv, hk])
          (sch_gone (x := .p) hsafe))
        (by sch_close')
    | n =>
      rw [hv] at hsafe hd
      exact star1
        (SchStep.release (t := tN) (by simp [sch_valid_n, H.gone, hk])
          (by rw [sch_st_n]; exact stA_dead hd) rfl (by simp [H.sch, H.tidy, hv, hk, tP, tN])
          (sch_gone (x := .n) hsafe))
        (by sch_close')

/-! ## 3. Every handshake state is a scheduler state -/

theorem refine_star {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) : SchStar (H.init v).sch h.sch := by
  induction hr with
  | refl => exact SchStar.refl _
  | @tail b c hab hs ih => exact star_trans ih (refine_step (inv_reachable hab) (stP_rd hab) hs)

/-- **Every interleaving of the switch-in and the kill, read as the scheduler sees it, is a run of the scheduler
model from boot.** -/
theorem handshake_sch_reachable {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) : SchReachable h.sch :=
  ⟨true, star_trans (sch_init v) (refine_star hr)⟩

/-- So the scheduler model's theorems hold of every handshake state; one: core 0 is on a slot in use. -/
theorem handshake_cur_valid {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) {t : TaskId}
    (hc : h.sch.cur 0 = some t) : h.sch.valid t = true :=
  (MISCIS.cur_valid (MISCIS.schInv_reachable (handshake_sch_reachable hr)) hc).1

/-! ## 4. The free is the scheduler's release -/

/-- **The killer's free is the scheduler's `release`, its guard met**: no core is on the slot. -/
theorem free_is_release {v : Tk} {h : H} (hr : HStar Code.kernel (H.init v) h) {h' : H}
    (hs : Step Code.kernel h h') (hf : h.kpc = .read1) (hf' : h'.kpc = .freed) :
    h.sch.valid (tid h.victim) = true ∧ h.sch.st (tid h.victim) = .dead ∧ h.sch.tidied (tid h.victim) = true ∧
    ∀ c, h.sch.cur c ≠ some (tid h.victim) := by
  have hi := inv_reachable hr
  have hd := hi.dead (by rw [hf]; decide)
  have hsafe := inv_safe (inv_step hi hs) hf'
  have hcpc : h'.cpc = h.cpc ∧ h'.victim = h.victim := by
    cases hs <;> simp_all
  rw [hcpc.1, hcpc.2] at hsafe
  cases hv : h.victim with
  | p =>
    rw [hv] at hsafe hd
    exact ⟨by simp [tid, sch_valid_p, H.gone, hf], by rw [tid, sch_st_p]; exact stA_dead hd,
      by simp [tid, H.sch, H.tidy, hv, hf], sch_gone hsafe⟩
  | n =>
    rw [hv] at hsafe hd
    exact ⟨by simp [tid, sch_valid_n, H.gone, hf], by rw [tid, sch_st_n]; exact stA_dead hd,
      by simp [tid, H.sch, H.tidy, hv, hf, tP, tN], sch_gone hsafe⟩

end MISCIS.Handshake
