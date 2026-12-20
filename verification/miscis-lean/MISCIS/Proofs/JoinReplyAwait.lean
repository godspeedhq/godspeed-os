/-
  MISCIS/Proofs/JoinReplyAwait.lean - IPC and the reply side agree on who awaits a reply (limitation 19 (c)).

  IPC holds a caller `awaiting e`; the reply side holds the call it awaits. The two used to be matched at `Call` and
  at the call's end only. This file keeps them matched in every reachable state of the joined kernel (`AwInv`):

  - whoever IPC has awaiting `e`, the reply side has awaiting a call to `e`;
  - whoever the reply side has awaiting a call, IPC has awaiting that call's target - or that target's incarnation
    is over (IPC woke the caller at its death, `wakeOn`, and the reply side ends the call at its next step).

  `j3_woken_call_ends` is what that buys: a call the reply side still holds but IPC no longer waits on can always
  end - with its landed reply (`ret`) or with `ReplyDead` (`dead`) - so a woken caller is never stranded. The `ret`
  half needed the model fixed: a reply that landed before its target died is returned (`call_dequeue` takes the
  place first), where the step used to require IPC still awaiting, which the target's death had ended.
-/
import MISCIS.Proofs.JoinReply

namespace MISCIS

/-- Generations stay fresh: a live endpoint's, and every call's target's, are below the next to be handed out. -/
def GenOK (r : Rt) : Prop :=
  (∀ e, r.live e = true → r.gen e < r.nextGen) ∧ (∀ n c, r.calls n = some c → c.tgt.2 < r.nextGen)

structure AwInv (s : Sys3) : Prop where
  ipc : ∀ t e, awaitingSet s.k.i t = some e → ∃ n c, s.r.await t = some n ∧ s.r.calls n = some c ∧ c.tgt.1 = e
  rt  : ∀ t n c, s.r.await t = some n → s.r.calls n = some c →
          awaitingSet s.k.i t = some c.tgt.1 ∨ ¬ s.r.alive c.tgt
  gen : GenOK s.r

/-! ## IPC's waits -/

theorem aw_iff {i : Ipc} {t : TaskId} {e : ResId} : awaitingSet i t = some e ↔ i.run t = .awaiting e := by
  unfold awaitingSet; split <;> simp_all

theorem aw_none {i : Ipc} {t : TaskId} : awaitingSet i t = none ↔ ∀ e, i.run t ≠ .awaiting e := by
  unfold awaitingSet; split <;> simp_all

/-- IPC's life steps never put a task to awaiting. -/
theorem lifeStep_aw {a b : Ipc} (h : LifeStep a b) {t : TaskId} {e : ResId} (hb : awaitingSet b t = some e) :
    awaitingSet a t = some e := by
  rw [aw_iff] at hb ⊢
  cases h with
  | register =>
    simp only [Ipc.regAt] at hb; split at hb
    · cases hb
    · exact hb
  | killEp =>
    simp only [Ipc.killEpAt, wakeOn] at hb; split at hb
    · cases hb
    · exact hb
  | @killTask u =>
    simp only [Ipc.killTaskAt] at hb
    by_cases hx : t = u
    · subst hx; simp [upd] at hb
    · rw [upd_other _ _ hx] at hb; exact hb
  | @spawnTask u _ =>
    simp only [Ipc.spawnAt] at hb
    by_cases hx : t = u
    · subst hx; simp [upd] at hb
    · rw [upd_other _ _ hx] at hb; exact hb

theorem lifeStar_aw {a b : Ipc} (h : LifeStar a b) {t : TaskId} {e : ResId} (hb : awaitingSet b t = some e) :
    awaitingSet a t = some e := by
  induction h with
  | refl => exact hb
  | tail _ hs ih => exact ih (lifeStep_aw hs hb)

/-- A call's end on the IPC side: the caller is not awaiting, every other task as before. -/
theorem aw_end (i : Ipc) (t x : TaskId) :
    awaitingSet (if awaitingSet i t = none then i else i.readyAt t) x = if x = t then none else awaitingSet i x := by
  by_cases hx : x = t
  · subst hx; by_cases hw : awaitingSet i x = none
    · simp [hw]
    · simp only [hw, ite_false, ite_true]; simp [awaitingSet, Ipc.readyAt, upd]
  · simp only [hx, ite_false]
    by_cases hw : awaitingSet i t = none
    · simp [hw]
    · simp only [hw, ite_false]; simp [awaitingSet, Ipc.readyAt, upd, hx]

theorem aw_ready (i : Ipc) (t x : TaskId) :
    awaitingSet (i.readyAt t) x = if x = t then none else awaitingSet i x := by
  by_cases hx : x = t
  · subst hx; simp [awaitingSet, Ipc.readyAt, upd]
  · simp [awaitingSet, Ipc.readyAt, upd, hx]

theorem aw_call (i : Ipc) (t x : TaskId) (e : ResId) (q : ResId → List Msg) :
    awaitingSet { i with q := q, run := upd (fun y => wakeRecv e (i.run y)) t (.awaiting e) } x =
      if x = t then some e else awaitingSet i x := by
  by_cases hx : x = t
  · subst hx; simp [awaitingSet, upd]
  · simp only [hx, ite_false]
    simp only [awaitingSet, upd, hx, ite_false, wakeRecv]
    by_cases hr : i.run x = .receiving e <;> simp [hr]

/-! ## The reply side's life steps -/

theorem rtLife_facts {a b : Rt} (h : RtLife a b) (hg : GenOK a) :
    GenOK b ∧ a.nextGen ≤ b.nextGen ∧ b.calls = a.calls ∧ (∀ t, b.await t = a.await t ∨ b.await t = none) ∧
      (∀ x : Inc, x.2 < a.nextGen → ¬ a.alive x → ¬ b.alive x) := by
  cases h with
  | @spawn t e hown hdead =>
    refine ⟨⟨fun x hx => ?_, fun n c hc => Nat.lt_succ_of_lt (hg.2 n c hc)⟩, Nat.le_succ _, rfl,
      fun _ => Or.inl rfl, fun x hx hna => ?_⟩
    · simp only [Rt.spawnAt] at hx ⊢
      by_cases he : x = e
      · subst he; simp [upd]
      · rw [upd_other _ _ he] at hx ⊢; exact Nat.lt_succ_of_lt (hg.1 x hx)
    · intro ha; apply hna
      simp only [Rt.alive, Rt.spawnAt] at ha ⊢
      by_cases he : x.1 = e
      · rw [he] at ha; simp [upd] at ha; omega
      · rw [upd_other _ _ he, upd_other _ _ he] at ha; exact ha
  | @kill t e hown hl =>
    refine ⟨⟨fun x hx => ?_, hg.2⟩, Nat.le_refl _, rfl, fun u => ?_, fun x _ hna => ?_⟩
    · simp only [Rt.killAt] at hx ⊢
      by_cases he : x = e
      · subst he; simp [upd] at hx
      · rw [upd_other _ _ he] at hx; rw [upd_other _ _ he]; exact hg.1 x hx
    · simp only [Rt.killAt]
      by_cases hu : u = t
      · subst hu; right; simp [upd]
      · left; rw [upd_other _ _ hu]
    · intro ha; apply hna
      simp only [Rt.alive, Rt.killAt] at ha ⊢
      by_cases he : x.1 = e
      · rw [he] at ha; simp [upd] at ha
      · rw [upd_other _ _ he, upd_other _ _ he] at ha; exact ha

theorem rtLifeStar_facts {a b : Rt} (h : RtLifeStar a b) (hg : GenOK a) :
    GenOK b ∧ a.nextGen ≤ b.nextGen ∧ b.calls = a.calls ∧ (∀ t, b.await t = a.await t ∨ b.await t = none) ∧
      (∀ x : Inc, x.2 < a.nextGen → ¬ a.alive x → ¬ b.alive x) := by
  induction h with
  | refl => exact ⟨hg, Nat.le_refl _, rfl, fun _ => Or.inl rfl, fun _ _ h => h⟩
  | tail _ hs ih =>
    obtain ⟨g1, n1, c1, w1, a1⟩ := ih
    obtain ⟨g2, n2, c2, w2, a2⟩ := rtLife_facts hs g1
    refine ⟨g2, Nat.le_trans n1 n2, c2.trans c1, fun t => ?_, fun x hx hna => a2 x (Nat.lt_of_lt_of_le hx n1) (a1 x hx hna)⟩
    rcases w2 t with h2 | h2
    · rw [h2]; exact w1 t
    · exact Or.inr h2

/-! ## The agreement holds -/

theorem awInv_init : AwInv Sys3.init where
  ipc := fun t e h => by simp [Sys3.init, Sys.init, Ipc.init, awaitingSet] at h
  rt  := fun t n c h => by simp [Sys3.init, Rt.init] at h
  gen := ⟨fun e h => by simp [Sys3.init, Rt.init] at h, fun n c h => by simp [Sys3.init, Rt.init] at h⟩

theorem awInv_step {s s' : Sys3} (hI : AwInv s) (hT : TInv s.r) (h : Sys3Step s s') : AwInv s' := by
  cases h with
  | @life c' i' r' hst hi hc hr hlive hframe =>
    obtain ⟨g', _, hcalls, hwait, halive⟩ := rtLifeStar_facts hr hI.gen
    refine ⟨fun t e he => ?_, fun t n c ha hn => ?_, g'⟩
    · obtain ⟨n, c, ha, hn, hte⟩ := hI.ipc t e (lifeStar_aw hi he)
      refine ⟨n, c, ?_, by rw [hcalls]; exact hn, hte⟩
      rcases hwait t with h1 | h1
      · rw [h1]; exact ha
      · have := hframe.2 t (by rw [ha]; simp) h1
        rw [this] at he; cases he
    · have ha0 : s.r.await t = some n := by
        rcases hwait t with h1 | h1
        · rw [← h1]; exact ha
        · rw [h1] at ha; cases ha
      have hn0 : s.r.calls n = some c := by rw [← hcalls]; exact hn
      rcases hI.rt t n c ha0 hn0 with hw | hd
      · by_cases hw' : awaitingSet i' t = some c.tgt.1
        · exact Or.inl hw'
        · rcases hframe.1 t c.tgt.1 hw hw' with hl | hn'
          · right; intro hal; have := hal.1; rw [hlive, hl] at this; cases this
          · rw [hn'] at ha; cases ha
      · exact Or.inr (halive c.tgt (hI.gen.2 n c hn0) hd)
  | ipcOnly hst hlive haw =>
    refine ⟨fun t e he => hI.ipc t e (by rw [← haw]; exact he), fun t n c ha hn => ?_, hI.gen⟩
    rw [haw]; exact hI.rt t n c ha hn
  | @call t u mb e m k cp hv he hep hg hr hl hroom hra hmb hlm hu hle =>
    have hfresh : s.r.calls s.r.nextCall = none := hT.fresh _ (Nat.le_refl _)
    refine ⟨fun x e' hx => ?_, fun x n c ha hn => ?_, ⟨hI.gen.1, fun n c hn => ?_⟩⟩
    · dsimp only at hx; rw [aw_call] at hx
      by_cases hxt : x = t
      · subst hxt; simp only [ite_true] at hx; cases hx
        exact ⟨s.r.nextCall, ⟨x, mb, (e, s.r.gen e)⟩, by simp [Rt.callAt, upd], by simp [Rt.callAt, upd], rfl⟩
      · simp only [hxt, ite_false] at hx
        obtain ⟨n, c, ha, hn, hte⟩ := hI.ipc x e' hx
        have hne : n ≠ s.r.nextCall := Nat.ne_of_lt (hT.lt hn)
        exact ⟨n, c, by simp only [Rt.callAt]; rw [upd_other _ _ hxt]; exact ha,
          by simp only [Rt.callAt]; rw [upd_other _ _ hne]; exact hn, hte⟩
    · dsimp only; rw [aw_call]
      by_cases hxt : x = t
      · subst hxt; simp only [Rt.callAt, upd, ite_true] at ha; cases ha
        simp only [Rt.callAt, upd, ite_true] at hn; cases hn
        left; simp
      · simp only [hxt, ite_false]
        simp only [Rt.callAt] at ha hn; rw [upd_other _ _ hxt] at ha
        obtain ⟨c0, hc0, _⟩ := hT.awaitOk x n ha
        have hne : n ≠ s.r.nextCall := Nat.ne_of_lt (hT.lt hc0)
        rw [upd_other _ _ hne] at hn
        exact hI.rt x n c ha hn
    · simp only [Rt.callAt] at hn ⊢
      by_cases hne : n = s.r.nextCall
      · subst hne; simp [upd] at hn; subst hn; exact hI.gen.1 e hle
      · rw [upd_other _ _ hne] at hn; exact hI.gen.2 n c hn
  | land => exact ⟨hI.ipc, hI.rt, hI.gen⟩
  | move => exact ⟨hI.ipc, hI.rt, hI.gen⟩
  | @ret t n0 c0 m ha0 hn0 hm hq =>
    refine ⟨fun x e he => ?_, fun x n c ha hn => ?_, hI.gen⟩
    · dsimp only at he; rw [aw_end] at he
      by_cases hxt : x = t
      · simp [hxt] at he
      · simp only [hxt, ite_false] at he
        obtain ⟨n, c, ha, hn, hte⟩ := hI.ipc x e he
        exact ⟨n, c, by simp only [Rt.retAt]; rw [upd_other _ _ hxt]; exact ha, hn, hte⟩
    · dsimp only; rw [aw_end]
      by_cases hxt : x = t
      · subst hxt; simp [Rt.retAt, upd] at ha
      · simp only [hxt, ite_false]; simp only [Rt.retAt] at ha; rw [upd_other _ _ hxt] at ha
        exact hI.rt x n c ha hn
  | @timeout t n0 c0 e0 hi ha0 hn0 =>
    refine ⟨fun x e he => ?_, fun x n c ha hn => ?_, hI.gen⟩
    · dsimp only at he; rw [aw_ready] at he
      by_cases hxt : x = t
      · simp [hxt] at he
      · simp only [hxt, ite_false] at he
        obtain ⟨n, c, ha, hn, hte⟩ := hI.ipc x e he
        exact ⟨n, c, by simp only [Rt.timeoutAt]; rw [upd_other _ _ hxt]; exact ha, hn, hte⟩
    · dsimp only; rw [aw_ready]
      by_cases hxt : x = t
      · subst hxt; simp [Rt.timeoutAt, upd] at ha
      · simp only [hxt, ite_false]; simp only [Rt.timeoutAt] at ha; rw [upd_other _ _ hxt] at ha
        exact hI.rt x n c ha hn
  | @dead t n0 c0 ha0 hn0 hgone hq =>
    refine ⟨fun x e he => ?_, fun x n c ha hn => ?_, hI.gen⟩
    · dsimp only at he; rw [aw_end] at he
      by_cases hxt : x = t
      · simp [hxt] at he
      · simp only [hxt, ite_false] at he
        obtain ⟨n, c, ha, hn, hte⟩ := hI.ipc x e he
        exact ⟨n, c, by simp only [Rt.deadAt]; rw [upd_other _ _ hxt]; exact ha, hn, hte⟩
    · dsimp only; rw [aw_end]
      by_cases hxt : x = t
      · subst hxt; simp [Rt.deadAt, upd] at ha
      · simp only [hxt, ite_false]; simp only [Rt.deadAt] at ha; rw [upd_other _ _ hxt] at ha
        exact hI.rt x n c ha hn

/-- **IPC and the reply side agree on who awaits a reply, in every reachable state of the joined kernel.** -/
theorem j3_await_agree {s : Sys3} (h : Sys3Reachable s) : AwInv s := by
  induction h with
  | refl => exact awInv_init
  | tail hst hs ih => exact awInv_step ih (tInv_reachable (j3_rt_reachable hst)) hs

/-- **A call the reply side holds and IPC no longer waits on can always end**, with its landed reply or with
`ReplyDead`: a caller woken at its target's death is never stranded. -/
theorem j3_woken_call_ends {s : Sys3} (h : Sys3Reachable s) {t : TaskId} {n : Nat}
    (ha : s.r.await t = some n) (hw : awaitingSet s.k.i t = none) :
    ∃ s', Sys3Step s s' ∧ s'.r.await t = none := by
  have hT := tInv_reachable (j3_rt_reachable h)
  obtain ⟨c, hn, hcl, hown, _⟩ := hT.awaitOk t n ha
  have hm : s.r.live c.mbox = true := hT.ownLive t c.mbox hown
  cases hq : s.r.place c.mbox with
  | some m => exact ⟨_, Sys3Step.ret ha hn hm hq, by simp [Rt.retAt, upd]⟩
  | none =>
    have hgone : ¬ s.r.alive c.tgt := by
      rcases (j3_await_agree h).rt t n c ha hn with h1 | h1
      · rw [hw] at h1; cases h1
      · exact h1
    exact ⟨_, Sys3Step.dead ha hn hgone hq, by simp [Rt.deadAt, upd]⟩

end MISCIS
