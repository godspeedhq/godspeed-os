/-
  MISCIS/Proofs/JoinReplyCap.lean - the reply cap is a capability, and a reply lands only through it.

  1. `j3c_base_reachable` - every state `MISCIS/JoinReplyCap.lean` reaches, forgetting where the reply caps are,
     `MISCIS/JoinReply.lean` reaches. Each step is one or two of its steps: a `Call` is the capability model's
     transfer of the reply cap and then the call; a landing is the landing and then the spend; a move is the
     transfer and then the reply side's move. So every theorem about the joined kernel with its reply side - and,
     through it, about the joined kernel and the reply model - holds here.
  2. `j3c_loc_holder` - the record agrees with the reply side: the task whose slot holds call `n`'s reply cap is the
     task the reply side says holds it.
  3. `j3c_land_through_reply_cap` - a reply reaches a reply place only through the slot holding that call's reply
     cap, a valid SEND capability for the mailbox carrying ONCE, which the landing spends: only ONCE is left in the
     slot, and the call has no slot any more.
-/
import MISCIS.JoinReplyCap
import MISCIS.Proofs.JoinReply

namespace MISCIS
open Rights

/-! ## Helpers -/

theorem ipcVia_sys {s s' : Sys} {o : Option (TaskId × Slot)} (h : IpcVia s s' o) : SysStep s s' := by
  cases h with
  | life h hi hc => exact SysStep.life h hi hc
  | sendRoom hv he hep hg hr hl hroom => exact SysStep.sendRoom hv he hep hg hr hl hroom
  | kernelSend hl hroom => exact SysStep.kernelSend hl hroom
  | sendFull hv he hep hg hr hl hfull => exact SysStep.sendFull hv he hep hg hr hl hfull
  | call hv he hep hg hr hl hroom => exact SysStep.call hv he hep hg hr hl hroom
  | reply ha => exact SysStep.reply ha
  | recvEmpty hv he hg hr hl hq => exact SysStep.recvEmpty hv he hg hr hl hq
  | recvNone hv he hg hr hq hnone => exact SysStep.recvNone hv he hg hr hq hnone
  | recvPromote hv he hg hr hq hb hold => exact SysStep.recvPromote hv he hg hr hq hb hold

/-- Changing another slot keeps a capability check passing. -/
theorem valid_setCap_ne {s : State} {t : TaskId} {k : Slot} {need : Rights} {cp : Cap} (hv : Valid s t k need cp)
    {x : TaskId} {y : Slot} {o : Option Cap} (hne : t ≠ x ∨ k ≠ y) : Valid (s.setCap x y o) t k need cp := by
  obtain ⟨hl, hc, rest⟩ := hv
  refine ⟨by rw [setCap_live]; exact hl, ?_, rest⟩
  unfold State.setCap
  by_cases h : t = x
  · subst h
    have hk : k ≠ y := hne.resolve_left (fun h => h rfl)
    simp [upd, hk, hc]
  · simp [upd, h, hc]

theorem sys3Star_trans {a b c : Sys3} (h1 : Sys3Star a b) (h2 : Sys3Star b c) : Sys3Star a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact Sys3Star.tail ih hs

/-! ## 1. Projection -/

/-- One step here is at most two steps of the joined kernel with its reply side. -/
theorem j3c_step_proj {s s' : Sys3c} (hR : Sys3Reachable s.base) (h : Sys3cStep s s') :
    Sys3Star s.base s'.base := by
  have hcoup : Coupled s.k := join_coupled (j3_sys_reachable hR)
  have hla : s.r.live = s.k.i.live := j3_live_agree hR
  cases h with
  | life hst hi hc hr hlive hf => exact Sys3Star.tail (Sys3Star.refl _) (Sys3Step.life hst hi hc hr hlive hf)
  | ipcOnly hv hnum hlive haw => exact Sys3Star.tail (Sys3Star.refl _) (Sys3Step.ipcOnly (ipcVia_sys hv) hlive haw)
  | @call t u mb e m k i j cp g hv he hep hg hr hl hroom hra hmb hlm hu hle hnk hgv hgr hik hul hue hj =>
    have hst : Step s.k.c ((s.k.c.setCap t i none).setCap u j (some (narrowRecv (onceIf true g)))) :=
      Step.transfer s.k.c t u k i j cp g true hv hgv hik hul (by rw [he]; exact hue) hj
    have hc1 : Coupled ⟨(s.k.c.setCap t i none).setCap u j (some (narrowRecv (onceIf true g))), s.k.i⟩ :=
      coupled_capOnly hcoup (fun x => by rw [setCap_live, setCap_live]) (fun _ _ => rfl)
    have s1 : Sys3Step s.base
        ⟨⟨(s.k.c.setCap t i none).setCap u j (some (narrowRecv (onceIf true g))), s.k.i⟩, s.r⟩ :=
      Sys3Step.life hst (LifeStar.refl _) hc1 (RtLifeStar.refl _) hla awFrame_refl
    have hv1 : Valid (s.k.c.setCap t i none) t k SEND cp := valid_setCap_ne hv (Or.inr hik.symm)
    have hne : t ≠ u ∨ k ≠ j := by
      by_cases htu : t = u
      · right; intro hkj; subst htu; subst hkj
        rw [hv1.2.1] at hj; cases hj
      · left; exact htu
    have hv2 := valid_setCap_ne hv1 (x := u) (y := j) (o := some (narrowRecv (onceIf true g))) hne
    exact Sys3Star.tail (Sys3Star.tail (Sys3Star.refl _) s1)
      (Sys3Step.call (s := ⟨⟨_, s.k.i⟩, s.r⟩) (u := u) (m := m) hv2 he hep hg hr hl hroom hra hmb hlm hu hle)
  | @land n u j c src cp hloc hv he ho hc hr hn hs hm haw hp =>
    have s1 : Sys3Step s.base ⟨s.k, s.r.landAt n c src⟩ := Sys3Step.land hv he hc hr hn hs hm haw hp
    have hst : Step s.k.c (s.k.c.setCap u j (some { cp with rights := ONCE })) := Step.spendOnce s.k.c u j cp hv ho
    have hc1 : Coupled ⟨s.k.c.setCap u j (some { cp with rights := ONCE }), s.k.i⟩ :=
      coupled_capOnly hcoup (fun x => by rw [setCap_live]) (fun _ _ => rfl)
    exact Sys3Star.tail (Sys3Star.tail (Sys3Star.refl _) s1)
      (Sys3Step.life (s := ⟨s.k, s.r.landAt n c src⟩) hst (LifeStar.refl _) hc1 (RtLifeStar.refl _) hla awFrame_refl)
  | @move n u u' j k j' e g hloc hc hr hv hnk hgv hjk hl' he' hj' =>
    have hst : Step s.k.c ((s.k.c.setCap u j none).setCap u' j' (some (narrowRecv (onceIf false g)))) :=
      Step.transfer s.k.c u u' k j j' e g false hv hgv hjk hl' he' hj'
    have hc1 : Coupled ⟨(s.k.c.setCap u j none).setCap u' j' (some (narrowRecv (onceIf false g))), s.k.i⟩ :=
      coupled_capOnly hcoup (fun x => by rw [setCap_live, setCap_live]) (fun _ _ => rfl)
    have s1 : Sys3Step s.base
        ⟨⟨(s.k.c.setCap u j none).setCap u' j' (some (narrowRecv (onceIf false g))), s.k.i⟩, s.r⟩ :=
      Sys3Step.life hst (LifeStar.refl _) hc1 (RtLifeStar.refl _) hla awFrame_refl
    exact Sys3Star.tail (Sys3Star.tail (Sys3Star.refl _) s1)
      (Sys3Step.move (s := ⟨⟨_, s.k.i⟩, s.r⟩) (u' := u') hc hr)
  | ret ha hn hm hq => exact Sys3Star.tail (Sys3Star.refl _) (Sys3Step.ret ha hn hm hq)
  | timeout hi ha hn => exact Sys3Star.tail (Sys3Star.refl _) (Sys3Step.timeout hi ha hn)
  | dead ha hn hgone hq => exact Sys3Star.tail (Sys3Star.refl _) (Sys3Step.dead ha hn hgone hq)

/-- Every state reached here, forgetting where the reply caps are, the joined kernel with its reply side reaches. -/
theorem j3c_base_reachable {s : Sys3c} (h : Sys3cReachable s) : Sys3Reachable s.base := by
  suffices ∀ {a b : Sys3c}, Sys3cStar a b → Sys3Reachable a.base → Sys3Reachable b.base from
    this h (Sys3Star.refl _)
  intro a b hs ha
  induction hs with
  | refl => exact ha
  | tail _ hst ih => exact sys3Star_trans ih (j3c_step_proj ih hst)

/-! ## 2. The record agrees with the reply side -/

theorem rtLife_cap {a b : Rt} (h : RtLife a b) (n : Nat) : b.cap n = a.cap n ∨ b.cap n = none := by
  cases h with
  | spawn => exact Or.inl rfl
  | @kill t e hown hl =>
    simp only [Rt.killAt]
    by_cases hx : a.cap n = some t
    · right; simp [hx]
    · left; simp [hx]

theorem rtLifeStar_cap {a b : Rt} (h : RtLifeStar a b) (n : Nat) : b.cap n = a.cap n ∨ b.cap n = none := by
  induction h with
  | refl => exact Or.inl rfl
  | tail _ hs ih =>
    rcases rtLife_cap hs n with h1 | h1
    · rw [h1]; exact ih
    · exact Or.inr h1

/-- Where the record puts call `n`'s reply cap, the reply side says the same task holds it. -/
def LocOK (s : Sys3c) : Prop := ∀ n u j, s.loc n = some (u, j) → s.r.cap n = some u

theorem locOK_step {s s' : Sys3c} (hI : LocOK s) (h : Sys3cStep s s') : LocOK s' := by
  intro n u j hl
  cases h with
  | @life c' i' r' hst hi hc hr hlive _ =>
    simp only [keepLoc] at hl
    split at hl
    · cases hl
    · rename_i hne
      rcases rtLifeStar_cap hr n with h1 | h1
      · rw [h1]; exact hI n u j hl
      · exact absurd h1 hne
  | ipcOnly => exact hI n u j hl
  | @call t u0 mb e m k i j0 cp g hv he hep hg hr hl0 hroom hra hmb hlm hu hle hnk hgv hgr hik hul hue hj =>
    show (s.r.callAt t u0 mb e).cap n = some u
    change upd s.loc s.r.nextCall (some (u0, j0)) n = some (u, j) at hl
    simp only [Rt.callAt]
    by_cases hx : n = s.r.nextCall
    · subst hx; simp at hl ⊢; exact hl.1
    · rw [upd_other _ _ hx] at hl ⊢; exact hI n u j hl
  | @land n0 u0 j0 c src cp hloc hv he ho hc hr hn hs hm haw hp =>
    show (s.r.landAt n0 c src).cap n = some u
    change upd s.loc n0 none n = some (u, j) at hl
    simp only [Rt.landAt]
    by_cases hx : n = n0
    · subst hx; simp at hl
    · rw [upd_other _ _ hx] at hl ⊢; exact hI n u j hl
  | @move n0 u0 u' j0 k j' e g hloc hc hr hv hnk hgv hjk hl' he' hj' =>
    show upd s.r.cap n0 (some u') n = some u
    change upd s.loc n0 (some (u', j')) n = some (u, j) at hl
    by_cases hx : n = n0
    · subst hx; simp at hl ⊢; exact hl.1
    · rw [upd_other _ _ hx] at hl ⊢; exact hI n u j hl
  | ret => exact hI n u j hl
  | timeout => exact hI n u j hl
  | dead => exact hI n u j hl

theorem j3c_loc_holder {s : Sys3c} (h : Sys3cReachable s) : LocOK s := by
  suffices ∀ {a b : Sys3c}, Sys3cStar a b → LocOK a → LocOK b from this h (fun _ _ _ hl => by cases hl)
  intro a b hs ha
  induction hs with
  | refl => exact ha
  | tail _ hst ih => exact locOK_step ih hst

/-! ## 3. A reply lands only through its call's reply cap, and spends it -/

/-- If a step leaves a message in a reply place that was not there, it is the reply to the call that place awaits,
made through the slot holding THAT call's reply cap: a valid SEND capability for the mailbox, carrying ONCE.
Afterwards the slot holds only ONCE (it can send nothing), and the call has no reply cap any more. -/
theorem j3c_land_through_reply_cap {s s' : Sys3c} (h : Sys3cStep s s') {e : ResId} {m : RMsg}
    (hnew : s'.r.place e = some m) (hold : s.r.place e ≠ some m) :
    ∃ n u j cp, s.r.awaited e = some n ∧ s.loc n = some (u, j) ∧
      Valid s.k.c u j SEND cp ∧ cp.rid = e ∧ Rights.has cp.rights ONCE ∧
      (s'.k.c.tasks u).caps j = some { cp with rights := ONCE } ∧ s'.loc n = none := by
  cases h with
  | life hst hi hc hr hlive _ => exact absurd (rtLifeStar_place hr hnew) hold
  | ipcOnly => exact absurd hnew hold
  | @call t u mb e' m' k i j cp g hv he hep hg hr hl hroom hra hmb hlm hu hle hnk hgv hgr hik hul hue hj =>
    simp only [Rt.callAt] at hnew
    by_cases hx : e = mb
    · subst hx; simp at hnew
    · rw [upd_other _ _ hx] at hnew; exact absurd hnew hold
  | @land n u j c src cp hloc hv he ho hc hr hn hs hm haw hp =>
    simp only [Rt.landAt] at hnew
    by_cases hx : e = c.mbox
    · subst hx
      refine ⟨n, u, j, cp, haw, hloc, hv, he, ho, ?_, by simp⟩
      simp [State.setCap]
    · rw [upd_other _ _ hx] at hnew; exact absurd hnew hold
  | move => exact absurd hnew hold
  | @ret t n c m' ha hn hm hq =>
    simp only [Rt.retAt] at hnew
    by_cases hx : e = c.mbox
    · subst hx; simp at hnew
    · rw [upd_other _ _ hx] at hnew; exact absurd hnew hold
  | @timeout t n c e' hi ha hn =>
    simp only [Rt.timeoutAt] at hnew
    by_cases hx : e = c.mbox
    · subst hx; simp at hnew
    · rw [upd_other _ _ hx] at hnew; exact absurd hnew hold
  | dead => exact absurd hnew hold

end MISCIS
