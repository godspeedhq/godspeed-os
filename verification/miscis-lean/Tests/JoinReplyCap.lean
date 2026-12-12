/-
  Tests/JoinReplyCap.lean: a joined run in which a reply actually lands, and the guard on a numbered slot rules
  something out.

  1. Boot with a supervisor whose table holds, beside SPAWN and IMAGE_SPAWN, a SEND|GRANT capability for its own
     mailbox (slot 3) and a RECV one (slot 4), which its catalogue allows (`SupEntry`); it spawns a child, as in the join tests.
  2. The supervisor CALLS the child: the request is queued at the child's endpoint, and the supervisor's capability
     for its mailbox moves, one-shot, into the child's slot 1, where the record puts call 0's reply cap.
  3. The child REPLIES through that slot: the reply lands in the supervisor's reply place and the capability is
     spent, ONCE alone left in the slot. The supervisor's call RETURNS the child's reply. Through
     `j3c_base_reachable` this is also a run of `MISCIS/JoinReply.lean` where a reply lands (limitation 19 (b)).
  4. In the state after the call, an ordinary send by the child through slot 1 to the supervisor's mailbox is a
     step the joined IPC model has (`IpcVia.sendRoom`), and it is not a step here: a numbered send never reaches
     the queue (limitation 19 (d)).
-/
import Tests.JoinReply
import MISCIS.Proofs.JoinReplyCap

namespace MISCIS.Tests.JoinReplyCap
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply Rights

def S3 : Slot := ⟨3, by decide⟩

/-! ## 1. Boot, with the supervisor holding its own mailbox -/

/-- The supervisor's own mailbox capability: the reply cap it will lend to a call. -/
def mine : Cap := ⟨100, SEND ||| GRANT, MISCIS.init.counter⟩

/-- And the right to receive on it (`Tests/JoinBlock.lean` blocks the supervisor in `recv`). -/
def mineRecv : Cap := ⟨100, RECV, MISCIS.init.counter⟩

def supTableR : Slot → Option Cap := fun k =>
  if k.val = 0 then some ⟨SPAWN, WRITE, 0⟩ else if k.val = 1 then some ⟨IMAGE_SPAWN, WRITE, 0⟩
  else if k.val = 3 then some mine else if k.val = 4 then some mineRecv else none

def sr1 : State :=
  { tasks   := upd init.tasks T0 ⟨true, true, supTableR, [], some 100⟩
    res     := upd init.res 100 (some ⟨init.counter, .alive⟩)
    counter := init.counter + 1
    dir     := upd init.dir SUPERVISOR_NAME (some 100)
    owner   := init.owner }

theorem stepR1 : Step init sr1 := by
  apply Step.supervisor
  · intro v h; simp [init, Task.empty] at h
  · rfl
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h; simp [init, Task.empty] at h
  · decide
  · intro k c h
    unfold supTableR at h
    split at h
    · cases h; exact Or.inr (Or.inl rfl)
    · split at h
      · cases h; exact Or.inr (Or.inr (Or.inl rfl))
      · split at h
        · cases h; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inl rfl)))))))
        · split at h
          · cases h; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inl rfl))))))
          · cases h

theorem sr_spawn_valid : Valid sr1 T0 S0 WRITE ⟨SPAWN, WRITE, 0⟩ :=
  ⟨by decide, by decide, ⟨0, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem sr_holds_image : Holds sr1 T0 IMAGE_SPAWN WRITE :=
  ⟨by decide, S1, ⟨IMAGE_SPAWN, WRITE, 0⟩, by decide, rfl, by decide⟩

def sr2 : State :=
  { tasks   := upd (upd sr1.tasks T1 ⟨true, false, childTable, [], some 101⟩) T0
                 { sr1.tasks T0 with caps := upd (sr1.tasks T0).caps S2 (some ⟨101, SEND ||| GRANT, sr1.counter⟩) }
    res     := upd sr1.res 101 (some ⟨sr1.counter, .alive⟩)
    counter := sr1.counter + 1
    dir     := upd sr1.dir 1 (some 101)
    owner   := sr1.owner }

theorem stepR2 : Step sr1 sr2 := by
  apply Step.spawn sr1 T0 T1 S0 S2 ⟨SPAWN, WRITE, 0⟩ 101 1 [] [] childTable
  · exact sr_spawn_valid
  · rfl
  · exact sr_holds_image
  · decide
  · decide
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h
    by_cases hv : v = T0
    · subst hv; decide
    · simp [sr1, upd, hv, init, Task.empty] at h
  · decide
  · decide
  · intro p hp; cases hp
  · intro k c h
    unfold childTable at h
    split at h
    · cases h; exact Or.inl rfl
    · cases h
  · decide

def jr1 : Sys := ⟨sr1, i1⟩
def jr2 : Sys := ⟨sr2, i2⟩

theorem jrstep1 : SysStep Sys.init jr1 :=
  birth_joins (SysStar.refl _) stepR1 (u := T0) (e := 100) (by decide) free100 (fun _ => rfl) (by
    intro x
    by_cases hx : x = T0
    · subst hx; simp [sr1]
    · simp [sr1, upd, hx, Sys.init])

theorem reach_jr1 : SysReachable jr1 := SysStar.tail (SysStar.refl _) jrstep1

theorem freeR101 : EpFree sr1 101 := by
  refine ⟨⟨by decide, by decide⟩, Or.inl (by decide), ?_⟩
  intro v h
  by_cases hv : v = T0
  · subst hv; decide
  · simp [sr1, upd, hv, init, Task.empty] at h

theorem jrstep2 : SysStep jr1 jr2 :=
  birth_joins reach_jr1 stepR2 (u := T1) (e := 101) (by decide) freeR101 (fun _ => rfl) (by
    intro x
    by_cases h0 : x = T0
    · subst h0; simp [sr2, upd, t0_ne_t1, jr1]
    · by_cases h1 : x = T1
      · subst h1; simp [sr2, upd, h0]
      · simp [sr2, upd, h0, h1, jr1])

theorem reach_jr2 : SysReachable jr2 := SysStar.tail reach_jr1 jrstep2

def none0 : Nat → Option (TaskId × Slot) := fun _ => none

def c1 : Sys3c := ⟨jr1, r1, keepLoc r1 none0⟩
def c2 : Sys3c := ⟨jr2, r2, keepLoc r2 (keepLoc r1 none0)⟩

theorem reach_c1 : Sys3cReachable c1 :=
  Sys3cStar.tail (Sys3cStar.refl _)
    (Sys3cStep.life (s := Sys3c.init) stepR1 lifeStar_i1 (join_coupled reach_jr1)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (t := T0) (e := 100) (by decide) (by decide))) live_q1
      (awFrame_quiet noaw0 nort0))

theorem reach_c2 : Sys3cReachable c2 :=
  Sys3cStar.tail reach_c1
    (Sys3cStep.life (s := c1) stepR2 lifeStar_i2 (join_coupled reach_jr2)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (s := r1) (t := T1) (e := 101) (by decide) (by decide)))
      live_q2 (awFrame_quiet noaw1 nort1))

theorem c2_loc_none (n : Nat) : c2.loc n = none := by simp [c2, keepLoc, none0]

/-! ## 2. The supervisor calls the child, lending its mailbox capability -/

/-- The reply cap as it lands in the child's table: the supervisor's capability, made one-shot. -/
def rcap : Cap := narrowRecv (onceIf true mine)

theorem rcap_eq : rcap = ⟨100, SEND ||| GRANT ||| ONCE, MISCIS.init.counter⟩ := by decide

def sr3 : State := (sr2.setCap T0 S3 none).setCap T1 S1 (some rcap)

def i3 : Ipc := { i2 with q := upd i2.q 101 (i2.q 101 ++ [7]),
                          run := upd (fun x => wakeRecv 101 (i2.run x)) T0 (.awaiting 101) }

def c3 : Sys3c := ⟨⟨sr3, i3⟩, r2.callAt T0 T1 100 101, upd c2.loc r2.nextCall (some (T1, S1))⟩

theorem toChild_valid : Valid sr2 T0 S2 SEND toChild :=
  ⟨by decide, by decide, ⟨sr1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem mine_valid : Valid sr2 T0 S3 GRANT mine :=
  ⟨by decide, by decide, ⟨MISCIS.init.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem reach_c3 : Sys3cReachable c3 :=
  Sys3cStar.tail reach_c2
    (Sys3cStep.call (s := c2) (t := T0) (u := T1) (mb := 100) (e := 101) (m := 7) (k := S2) (i := S3) (j := S1)
      (cp := toChild) (g := mine)
      toChild_valid rfl ⟨by decide, by decide⟩ (by decide) (by decide) (by decide) (by decide)
      (by decide) (by decide) (by decide) (by decide) (by decide) (fun n => by rw [c2_loc_none]; simp)
      mine_valid rfl (by decide) (by decide) (by decide) (by decide))

/-- Call 0's reply cap is in the child's slot 1, and the reply side agrees the child holds it. -/
theorem call0_in_child : c3.loc 0 = some (T1, S1) ∧ c3.r.cap 0 = some T1 := by
  refine ⟨?_, by decide⟩
  show upd c2.loc r2.nextCall (some (T1, S1)) 0 = some (T1, S1)
  have : r2.nextCall = 0 := by decide
  rw [this]; simp

/-! ## 3. The child replies through it, and the call returns -/

def call0 : CallRec := ⟨T0, 100, (101, r2.gen 101)⟩

def src1 : Option Inc := some (101, r2.gen 101)

theorem rcap_valid : Valid sr3 T1 S1 SEND rcap :=
  ⟨by decide, by decide, ⟨MISCIS.init.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

def sr4 : State := sr3.setCap T1 S1 (some { rcap with rights := ONCE })

def c4 : Sys3c := ⟨⟨sr4, i3⟩, (r2.callAt T0 T1 100 101).landAt 0 call0 src1, upd c3.loc 0 none⟩

theorem reach_c4 : Sys3cReachable c4 :=
  Sys3cStar.tail reach_c3
    (Sys3cStep.land (s := c3) (n := 0) (u := T1) (j := S1) (c := call0) (src := src1) (cp := rcap)
      call0_in_child.1 rcap_valid rfl (by decide) (by decide) (by decide) (by decide)
      (Or.inl ⟨101, by decide, by decide, rfl⟩) (by decide) (by decide) (by decide))

/-- The reply is in the supervisor's place, carrying call 0's number, and the child's slot holds ONCE alone. -/
theorem landed : c4.r.place 100 = some ⟨src1, some 0⟩ ∧ (c4.k.c.tasks T1).caps S1 = some ⟨100, ONCE, MISCIS.init.counter⟩ := by
  decide

def reply0 : RMsg := ⟨src1, some 0⟩

def c5 : Sys3c := ⟨⟨sr4, i3.readyAt T0⟩, c4.r.retAt T0 0 call0 reply0, c4.loc⟩

theorem reach_c5 : Sys3cReachable c5 :=
  Sys3cStar.tail reach_c4
    (Sys3cStep.ret (s := c4) (t := T0) (n := 0) (c := call0) (m := reply0)
      (by decide) (by decide) (by decide) (by decide))

/-- **The supervisor's call returned the child's reply** - its own, call 0's - and is ready again. -/
theorem returned : c5.r.last T0 = some (0, reply0) ∧ c5.k.i.run T0 = .ready := by decide

/-- The same run, forgetting where the reply cap was, is a run of `MISCIS/JoinReply.lean` where a reply lands. -/
theorem base_run : Sys3Reachable c5.base := j3c_base_reachable reach_c5

/-- And the theorem that a reply lands only through its call's reply cap is about a step that happens. -/
example : ∃ n u j cp, c3.r.awaited 100 = some n ∧ c3.loc n = some (u, j) ∧ Valid c3.k.c u j SEND cp ∧
    cp.rid = 100 ∧ Rights.has cp.rights ONCE ∧ (c4.k.c.tasks u).caps j = some { cp with rights := ONCE } ∧
    c4.loc n = none := by
  have h : Sys3cStep c3 c4 :=
    Sys3cStep.land (s := c3) (n := 0) (u := T1) (j := S1) (c := call0) (src := src1) (cp := rcap)
      call0_in_child.1 rcap_valid rfl (by decide) (by decide) (by decide) (by decide)
      (Or.inl ⟨101, by decide, by decide, rfl⟩) (by decide) (by decide) (by decide)
  exact j3c_land_through_reply_cap h landed.1 (by decide)

/-! ## 4. A numbered send never reaches the queue -/

/-- The joined IPC model, on its own, has the child sending an ordinary message to the supervisor's mailbox
through slot 1 - the reply cap - into the queue. -/
theorem numbered_send_is_ipc :
    IpcVia c3.k ⟨sr3, { i3 with q := upd i3.q 100 (i3.q 100 ++ [9]), run := fun u => wakeRecv 100 (i3.run u) }⟩
      (some (T1, S1)) :=
  IpcVia.sendRoom (t := T1) (k := S1) (cp := rcap) rcap_valid rfl ⟨by decide, by decide⟩ (by decide) (by decide)
    (by decide) (by decide)

/-- It is not a step here: slot 1 holds call 0's reply cap. -/
theorem numbered_send_refused (o : Option (TaskId × Slot)) (ho : o = some (T1, S1))
    (hnum : ∀ t k, o = some (t, k) → NotNumbered c3.loc t k) : False :=
  hnum T1 S1 ho 0 call0_in_child.1

end MISCIS.Tests.JoinReplyCap
