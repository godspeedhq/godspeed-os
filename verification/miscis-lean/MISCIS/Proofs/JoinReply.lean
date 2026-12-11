/-
  MISCIS/Proofs/JoinReply.lean - the repaired reply path's guarantees hold of the joined kernel.

  1. `j3_sys_reachable`, `j3_rt_reachable` - the joined kernel with its reply side projects onto the joined
     kernel of `MISCIS/Join.lean` and onto the reply model of `MISCIS/ReplyTag.lean`: every state it reaches, each
     of those reaches. So every theorem about either holds of it.
  2. `j3_call_returns_its_reply`, `j3_reply_lands` - the two reply guarantees, of the joined kernel.
  3. `j3_live_agree` - the reply side and IPC agree, in every reachable state, on which endpoints are alive.
  4. `j3_land_needs_send_cap` - a reply reaches a reply place only by a task holding a valid SEND capability for
     that mailbox: the reply path is gated by the capability model.
-/
import MISCIS.JoinReply
import MISCIS.Proofs.Join
import MISCIS.Proofs.ReplyTag

namespace MISCIS
open Rights

/-! ## The reply side's life steps are reply-model steps -/

theorem rtLife_step {a b : Rt} (h : RtLife a b) : TStep a b := by
  cases h with
  | spawn hown hdead => exact TStep.spawn hown hdead
  | kill hown hl => exact TStep.kill hown hl

theorem tstar_trans {a b c : Rt} (h1 : TStar a b) (h2 : TStar b c) : TStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact TStar.tail ih hs

theorem rtLifeStar_star {a b : Rt} (h : RtLifeStar a b) : TStar a b := by
  induction h with
  | refl => exact TStar.refl _
  | tail _ hs ih => exact TStar.tail ih (rtLife_step hs)

theorem sysStar_trans {a b c : Sys} (h1 : SysStar a b) (h2 : SysStar b c) : SysStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact SysStar.tail ih hs

/-- A step that changes neither IPC's waits nor the reply side's meets the frame. -/
theorem awFrame_refl {i : Ipc} {r : Rt} : AwFrame i r i r :=
  ⟨fun _ _ h h' => absurd h h', fun _ h h' => absurd h' h⟩

/-- Nobody awaiting before, on either side: any life step meets the frame. -/
theorem awFrame_quiet {i i' : Ipc} {r r' : Rt} (hi : ∀ t, awaitingSet i t = none) (hr : ∀ t, r.await t = none) :
    AwFrame i r i' r' :=
  ⟨fun t _ h _ => absurd (h.symm.trans (hi t)) (by simp), fun t h _ => absurd (hr t) h⟩

/-! ## Projection -/

/-- One step of the joined kernel with its reply side is at most one step of the joined kernel, and some steps of
the reply model. -/
theorem sys3Step_proj {s s' : Sys3} (h : Sys3Step s s') : SysStar s.k s'.k ∧ TStar s.r s'.r := by
  cases h with
  | life hst hi hc hr hlive _ =>
    exact ⟨SysStar.tail (SysStar.refl _) (SysStep.life hst hi hc), rtLifeStar_star hr⟩
  | ipcOnly hst hlive haw => exact ⟨SysStar.tail (SysStar.refl _) hst, TStar.refl _⟩
  | call hv he hep hg hr hl hroom hra hmb hlm hu hle =>
    exact ⟨SysStar.tail (SysStar.refl _) (SysStep.call hv he hep hg hr hl hroom),
           TStar.tail (TStar.refl _) (TStep.call hra hmb hlm hu hle)⟩
  | land hv he hc hr hn hs hm haw hp =>
    exact ⟨SysStar.refl _, TStar.tail (TStar.refl _) (TStep.reply hc hr hn hs hm haw hp)⟩
  | move hc hr => exact ⟨SysStar.refl _, TStar.tail (TStar.refl _) (TStep.move hc hr)⟩
  | @ret t n c m ha hn hm hq =>
    refine ⟨?_, TStar.tail (TStar.refl _) (TStep.ret ha hn hm hq)⟩
    dsimp only
    by_cases hw : awaitingSet s.k.i t = none
    · simp only [hw, ite_true]; exact SysStar.refl _
    · simp only [hw, ite_false]
      unfold awaitingSet at hw
      split at hw
      · rename_i e he; exact SysStar.tail (SysStar.refl _) (SysStep.reply he)
      · exact absurd rfl hw
  | timeout hi ha hn =>
    exact ⟨SysStar.tail (SysStar.refl _) (SysStep.reply hi), TStar.tail (TStar.refl _) (TStep.timeout ha hn)⟩
  | @dead t n c ha hn hgone hq =>
    refine ⟨?_, TStar.tail (TStar.refl _) (TStep.dead ha hn hgone hq)⟩
    dsimp only
    by_cases hw : awaitingSet s.k.i t = none
    · simp only [hw, ite_true]; exact SysStar.refl _
    · simp only [hw, ite_false]
      unfold awaitingSet at hw
      split at hw
      · rename_i e he; exact SysStar.tail (SysStar.refl _) (SysStep.reply he)
      · exact absurd rfl hw

theorem sys3Star_proj {a b : Sys3} (h : Sys3Star a b) : SysStar a.k b.k ∧ TStar a.r b.r := by
  induction h with
  | refl => exact ⟨SysStar.refl _, TStar.refl _⟩
  | tail _ hs ih =>
    obtain ⟨h1, h2⟩ := sys3Step_proj hs
    exact ⟨sysStar_trans ih.1 h1, tstar_trans ih.2 h2⟩

/-- Every state the joined kernel with its reply side reaches, the joined kernel of `MISCIS/Join.lean` reaches. -/
theorem j3_sys_reachable {s : Sys3} (h : Sys3Reachable s) : SysReachable s.k := (sys3Star_proj h).1

/-- ... and the reply model of `MISCIS/ReplyTag.lean` reaches its reply side. -/
theorem j3_rt_reachable {s : Sys3} (h : Sys3Reachable s) : TReachable s.r := (sys3Star_proj h).2

/-! ## The reply guarantees, of the joined kernel -/

/-- **A `Call` returns its own reply**, in the joined kernel. -/
theorem j3_call_returns_its_reply {s : Sys3} (h : Sys3Reachable s) {t : TaskId} {n : Nat} {m : RMsg}
    (hl : s.r.last t = some (n, m)) : m.ans = some n :=
  tcall_returns_its_reply (j3_rt_reachable h) hl

/-- **A reply always lands**, in the joined kernel: while `t` awaits call `n`, its reply cap's holder can answer,
and the answer is in `t`'s reply place whatever `t`'s queue holds. -/
theorem j3_reply_lands {s : Sys3} (h : Sys3Reachable s) {t u : TaskId} {n : Nat} {c : CallRec} {src : Option Inc}
    (ha : s.r.await t = some n) (hn : s.r.calls n = some c) (hc : s.r.cap n = some u) (hr : s.r.await u = none)
    (hs : TStamp s.r u src) :
    ∃ r', TStep s.r r' ∧ r'.place c.mbox = some ⟨src, some n⟩ :=
  treply_lands (j3_rt_reachable h) ha hn hc hr hs

/-! ## The reply side and IPC agree on what is alive -/

theorem j3_live_step {s s' : Sys3} (hI : s.r.live = s.k.i.live) (h : Sys3Step s s') : s'.r.live = s'.k.i.live := by
  cases h with
  | life hst hi hc hr hlive _ => exact hlive
  | ipcOnly hst hlive haw => rw [hlive]; exact hI
  | call => exact hI
  | land => exact hI
  | move => exact hI
  | @ret t n c m ha hn hm hq =>
    dsimp only
    by_cases hw : awaitingSet s.k.i t = none
    · simp only [hw, ite_true]; exact hI
    · simp only [hw, ite_false]; exact hI
  | timeout => exact hI
  | @dead t n c ha hn hgone hq =>
    dsimp only
    by_cases hw : awaitingSet s.k.i t = none
    · simp only [hw, ite_true]; exact hI
    · simp only [hw, ite_false]; exact hI

theorem j3_live_agree {s : Sys3} (h : Sys3Reachable s) : s.r.live = s.k.i.live := by
  suffices ∀ {a b : Sys3}, Sys3Star a b → a.r.live = a.k.i.live → b.r.live = b.k.i.live from
    this h rfl
  intro a b hs ha
  induction hs with
  | refl => exact ha
  | tail _ hst ih => exact j3_live_step ih hst

/-! ## A reply reaches a place only through the capability check -/

theorem rtLife_place {a b : Rt} (h : RtLife a b) {e : ResId} {m : RMsg} (hb : b.place e = some m) :
    a.place e = some m := by
  cases h with
  | @spawn t e' hown hdead =>
    simp only [Rt.spawnAt] at hb
    by_cases he : e = e'
    · subst he; simp at hb
    · rw [upd_other _ _ he] at hb; exact hb
  | @kill t e' hown hl =>
    simp only [Rt.killAt] at hb
    by_cases he : e = e'
    · subst he; simp at hb
    · rw [upd_other _ _ he] at hb; exact hb

theorem rtLifeStar_place {a b : Rt} (h : RtLifeStar a b) {e : ResId} {m : RMsg} (hb : b.place e = some m) :
    a.place e = some m := by
  induction h with
  | refl => exact hb
  | tail _ hs ih => exact ih (rtLife_place hs hb)

/-- If a step leaves a message in a reply place that was not there, the step was a reply landing, made by a task
holding a valid SEND capability for that mailbox. -/
theorem j3_land_needs_send_cap {s s' : Sys3} (h : Sys3Step s s') {e : ResId} {m : RMsg}
    (hnew : s'.r.place e = some m) (hold : s.r.place e ≠ some m) :
    ∃ u k cp, Valid s.k.c u k SEND cp ∧ cp.rid = e := by
  cases h with
  | life hst hi hc hr hlive _ => exact absurd (rtLifeStar_place hr hnew) hold
  | ipcOnly => exact absurd hnew hold
  | @call t u mb e' m' k cp hv he hep hg hr hl hroom hra hmb hlm hu hle =>
    simp only [Rt.callAt] at hnew
    by_cases hx : e = mb
    · subst hx; simp at hnew
    · rw [upd_other _ _ hx] at hnew; exact absurd hnew hold
  | @land n u c src k cp hv he hc hr hn hs hm haw hp =>
    simp only [Rt.landAt] at hnew
    by_cases hx : e = c.mbox
    · subst hx; exact ⟨u, k, cp, hv, he⟩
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
