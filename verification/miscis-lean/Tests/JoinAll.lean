/-
  Tests/JoinAll.lean: a run of the whole joined kernel, with the reply cap a capability, in which a reply lands.

  `Tests/JoinReplyCap.lean`'s run (boot, spawn, call, land, return) carried through every layer: interrupts
  (each task's endpoint allocated), scheduling (each slot reserved and committed, a core picked for each task, and
  every system call made by a task a core is on) and memory (each task given a live slot and a running mark).

  1. The supervisor boots and core 0 picks it.
  2. It spawns the child (its own system call, made on core 0); core 1 picks the child.
  3. It CALLS the child: the whole kernel's capability transfer of the reply cap and then its call, both made on
     core 0. Call 0's reply cap is in the child's slot 1.
  4. The child REPLIES through that slot, on core 1: the landing and then the spend.
  5. The supervisor's call RETURNS the child's reply, on core 0.

  So the whole model is not empty, and `jall_land_through_reply_cap` is about a step it takes.
-/
import Tests.JoinSchedAct
import Tests.JoinMem
import MISCIS.Proofs.JoinAll

namespace MISCIS.Tests.JoinAll
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq MISCIS.Tests.JoinSched
open MISCIS.Tests.JoinReplyCap MISCIS.Tests.JoinSchedAct Rights

def kind0 : Fr → Kind := MISCIS.Tests.JoinMem.kind0
def arena0 : Fr → Option Nat := MISCIS.Tests.JoinMem.arena0
def conf0 : Nat → Bool := MISCIS.Tests.JoinMem.conf0

/-! ## Each layer's state along the run -/

def mA1 : Mem := MISCIS.Tests.JoinMem.m1
def mA2 : Mem := { mA1 with running := upd mA1.running T0 true }
def mA3 : Mem := { mA2 with stage := upd mA2.stage T1 .live, cls := upd mA2.cls T1 none, used := upd mA2.used T1 0,
                            limit := upd mA2.limit T1 8 }
def mA4 : Mem := { mA3 with running := upd mA3.running T1 true }

def aA2 : Irq := { a1 with owner := upd a1.owner 101 (some T1), stage := upd a1.stage T1 .live }

/-- The child's slot reserved on core 1 (`SchLife.reserve`, as it reads with `fixed`). -/
def hA4 : Sch :=
  { h3 with valid := upd h3.valid T1 true, fresh := upd h3.fresh T1 true, core := upd h3.core T1 1,
            st := upd h3.st T1 .dead, wakeP := upd h3.wakeP T1 false, deadline := upd h3.deadline T1 0,
            badge := upd h3.badge T1 0, pend := upd h3.pend T1 0,
            callAw := if h3.fixed then upd h3.callAw T1 0 else h3.callAw,
            blkRec := if h3.fixed then upd h3.blkRec T1 false else h3.blkRec }
def hA5 : Sch := { hA4 with fresh := upd hA4.fresh T1 false, st := upd hA4.st T1 .ready, tidied := upd hA4.tidied T1 false }
def hA6 : Sch := { hA5 with st := upd hA5.st T1 .running, cur := upd hA5.cur 1 (some T1) }

/-- The landing's reply side. -/
def rLand : Rt := (r2.callAt T0 T1 100 101).landAt 0 call0 src1

def W1 : Sys6 := ⟨⟨w1r, h2⟩, mA1⟩
def W2 : Sys6 := ⟨⟨w1r, h3⟩, mA2⟩
def W3 : Sys6 := ⟨⟨⟨⟨jr2, r2⟩, aA2⟩, hA5⟩, mA3⟩
def W4 : Sys6 := ⟨⟨⟨⟨jr2, r2⟩, aA2⟩, hA6⟩, mA4⟩
def W45 : Sys6 := ⟨⟨⟨⟨⟨sr3, i2⟩, r2⟩, aA2⟩, hA6⟩, mA4⟩
def W5 : Sys6 := ⟨⟨⟨⟨⟨sr3, i3⟩, r2.callAt T0 T1 100 101⟩, aA2⟩, hA6⟩, mA4⟩
def W56 : Sys6 := ⟨⟨⟨⟨⟨sr3, i3⟩, rLand⟩, aA2⟩, hA6⟩, mA4⟩
def W6 : Sys6 := ⟨⟨⟨⟨⟨sr4, i3⟩, rLand⟩, aA2⟩, hA6⟩, mA4⟩
def W7 : Sys6 := ⟨⟨⟨⟨⟨sr4, i3.readyAt T0⟩, rLand.retAt T0 0 call0 reply0⟩, aA2⟩, hA6⟩, mA4⟩

def A0 : SysAll := SysAll.init kind0 arena0 conf0
def A1 : SysAll := ⟨W1, c1.loc⟩
def A2 : SysAll := ⟨W2, c1.loc⟩
def A3 : SysAll := ⟨W3, c2.loc⟩
def A4 : SysAll := ⟨W4, c2.loc⟩
def A5 : SysAll := ⟨W5, c3.loc⟩
def A6 : SysAll := ⟨W6, c4.loc⟩
def A7 : SysAll := ⟨W7, c5.loc⟩

/-! ## 1. Boot, and core 0 picks the supervisor -/

theorem s1 : SysAllStep A0 A1 :=
  SysAllStep.kern (t := c1)
    (Sys3cStep.life (s := Sys3c.init) stepR1 lifeStar_i1 (join_coupled reach_jr1)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (t := T0) (e := 100) (by decide) (by decide))) live_q1
      (awFrame_quiet noaw0 nort0))
    (Sys6aStar.tail (Sys6aStar.refl _)
      (Sys6aStep.life (s := Sys6.init kind0 arena0 conf0)
        (Sys5aStep.life (s := Sys5.init) act4_1 lifeStar_h2 agree_r1 (fun _ h => by cases h))
        (MemLifeStar.tail (MemLifeStar.refl _)
          (MemLife.spawn (s := MISCIS.Tests.JoinMem.m0) (u := T0) none 8 (by decide)))
        MISCIS.Tests.JoinMem.agree_m1 MISCIS.Tests.JoinMem.cover_m1))
    rfl

theorem s2 : SysAllStep A1 A2 :=
  SysAllStep.other (Sys6aStep.pick (s := W1) (c := 0) (t := T0) (by decide) (by decide) (by decide) (by decide)
    (by decide)) rfl

/-! ## 2. The supervisor spawns the child; core 1 picks it -/

theorem stepR2a : StepAct sr1 sr2 (some T0) := by
  apply StepAct.spawn sr1 T0 T1 S0 S2 ⟨SPAWN, WRITE, 0⟩ 101 1 [] [] childTable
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

theorem act4_2 : Sys4Act w1r ⟨⟨jr2, r2⟩, aA2⟩ (some T0) :=
  Sys4Act.life (s := w1r)
    (Sys3Act.life (s := w1r.k3) stepR2a lifeStar_i2 (join_coupled reach_jr2)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (s := r1) (t := T1) (e := 101) (by decide) (by decide)))
      live_q2 (awFrame_quiet noaw1 nort1))
    (IrqLifeStar.tail (IrqLifeStar.refl _) (IrqLife.alloc (s := a1) (t := T1) (e := 101) (Or.inl (by decide))
      (by decide)))
    (by intro v e h; simp [aA2, a1, Irq.boot] at h)

theorem sch_child : SchLifeStar h3 hA5 :=
  SchLifeStar.tail (SchLifeStar.tail (SchLifeStar.refl _) (SchLife.reserve (s := h3) (t := T1) 1 (by decide)))
    (SchLife.commit (s := hA4) (t := T1) (by decide) (by decide))

theorem agree_A3 : DeadAgree jr2.i hA5 := by
  intro t
  by_cases h0' : t = T0
  · subst h0'; decide
  · by_cases h1' : t = T1
    · subst h1'; decide
    · simp [jr2, i2, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, hA5, hA4, h3, h2, h1, h0, Sch.boot, upd, h0', h1', dropOn]

theorem memAgree_A3 : MemAgree jr2.i mA3 := by
  intro t
  by_cases h0' : t = T0
  · subst h0'; decide
  · by_cases h1' : t = T1
    · subst h1'; decide
    · simp [jr2, i2, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, mA3, mA2, mA1, MISCIS.Tests.JoinMem.m1,
        MISCIS.Tests.JoinMem.m0, Mem.boot, upd, h0', h1', dropOn]

theorem cover_A3 : Cover hA5 mA3 := by
  intro c t h
  by_cases hc : c = 0
  · subst hc
    simp [hA5, hA4, h3, upd] at h
    subst h; decide
  · simp [hA5, hA4, h3, h2, h1, h0, Sch.boot, upd, hc] at h

theorem s3 : SysAllStep A2 A3 :=
  SysAllStep.kern (t := c2)
    (Sys3cStep.life (s := c1) stepR2 lifeStar_i2 (join_coupled reach_jr2)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (s := r1) (t := T1) (e := 101) (by decide) (by decide)))
      live_q2 (awFrame_quiet noaw1 nort1))
    (Sys6aStar.tail (Sys6aStar.refl _)
      (Sys6aStep.life (s := W2)
        (Sys5aStep.life (s := ⟨w1r, h3⟩) act4_2 sch_child agree_A3 (fun t ht => by cases ht; exact ⟨0, by decide⟩))
        (MemLifeStar.tail (MemLifeStar.refl _) (MemLife.spawn (s := mA2) (u := T1) none 8 (by decide)))
        memAgree_A3 cover_A3))
    rfl

theorem s4 : SysAllStep A3 A4 :=
  SysAllStep.other (Sys6aStep.pick (s := W3) (c := 1) (t := T1) (by decide) (by decide) (by decide) (by decide)
    (by decide)) rfl

/-! ## 3. The supervisor calls the child, on core 0 -/

theorem xfer : StepAct sr2 sr3 (some T0) :=
  StepAct.transfer sr2 T0 T1 S2 S3 S1 toChild mine true toChild_valid mine_valid (by decide) (by decide)
    (by decide) (by decide)

theorem coupled_45 : Coupled ⟨sr3, i2⟩ :=
  coupled_capOnly (s := jr2) (join_coupled reach_jr2)
    (fun x => by simp only [sr3, setCap_live]; rfl) (fun _ _ => rfl)

theorem toChild_valid3 : Valid sr3 T0 S2 SEND toChild :=
  ⟨by decide, by decide, ⟨sr1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem dead5 : deadSet i3 = deadSet i2 := by
  funext t
  by_cases h : t = T0
  · subst h; decide
  · simp [deadSet, i3, upd, h, wakeRecv_dead]

theorem s5 : SysAllStep A4 A5 :=
  SysAllStep.kern (t := c3)
    (Sys3cStep.call (s := c2) (t := T0) (u := T1) (mb := 100) (e := 101) (m := 7) (k := S2) (i := S3) (j := S1)
      (cp := toChild) (g := mine)
      toChild_valid rfl ⟨by decide, by decide⟩ (by decide) (by decide) (by decide) (by decide)
      (by decide) (by decide) (by decide) (by decide) (by decide) (fun n => by rw [c2_loc_none]; simp)
      mine_valid rfl (by decide) (by decide) (by decide) (by decide))
    (Sys6aStar.tail (Sys6aStar.tail (Sys6aStar.refl _)
      (Sys6aStep.quiet (s := W4)
        (Sys5aStep.quiet (s := W4.k5)
          (Sys4Act.quiet (s := W4.k5.k4)
            (Sys3Act.life (s := ⟨jr2, r2⟩) xfer (LifeStar.refl _) coupled_45 (RtLifeStar.refl _) live_q2 awFrame_refl)
            rfl)
          rfl (fun t ht => by cases ht; exact ⟨0, by decide⟩))
        rfl (fun _ _ h => h)))
      (Sys6aStep.quiet (s := W45)
        (Sys5aStep.quiet (s := W45.k5)
          (Sys4Act.quiet (s := W45.k5.k4)
            (Sys3Act.call (s := ⟨⟨sr3, i2⟩, r2⟩) (t := T0) (u := T1) (mb := 100) (e := 101) (m := 7) (k := S2)
              (cp := toChild) toChild_valid3 rfl ⟨by decide, by decide⟩ (by decide) (by decide) (by decide)
              (by decide) (by decide) (by decide) (by decide) (by decide) (by decide))
            rfl)
          dead5 (fun t ht => by cases ht; exact ⟨0, by decide⟩))
        dead5 (fun _ _ h => h)))
    rfl

/-! ## 4. The child replies through slot 1, on core 1 -/

theorem coupled_56 : Coupled ⟨sr4, i3⟩ :=
  join_coupled (j3_sys_reachable (j3c_base_reachable reach_c4))

theorem live_56 : rLand.live = i3.live := j3_live_agree (j3c_base_reachable reach_c4)

theorem s6 : SysAllStep A5 A6 :=
  SysAllStep.kern (t := c4)
    (Sys3cStep.land (s := c3) (n := 0) (u := T1) (j := S1) (c := call0) (src := src1) (cp := rcap)
      call0_in_child.1 rcap_valid rfl (by decide) (by decide) (by decide) (by decide)
      (Or.inl ⟨101, by decide, by decide, rfl⟩) (by decide) (by decide) (by decide))
    (Sys6aStar.tail (Sys6aStar.tail (Sys6aStar.refl _)
      (Sys6aStep.quiet (s := W5)
        (Sys5aStep.quiet (s := W5.k5)
          (Sys4Act.quiet (s := W5.k5.k4)
            (Sys3Act.land (s := ⟨⟨sr3, i3⟩, r2.callAt T0 T1 100 101⟩) (n := 0) (u := T1) (c := call0) (src := src1)
              (k := S1) (cp := rcap) rcap_valid rfl (by decide) (by decide) (by decide)
              (Or.inl ⟨101, by decide, by decide, rfl⟩) (by decide) (by decide) (by decide))
            rfl)
          rfl (fun t ht => by cases ht; exact ⟨1, by decide⟩))
        rfl (fun _ _ h => h)))
      (Sys6aStep.quiet (s := W56)
        (Sys5aStep.quiet (s := W56.k5)
          (Sys4Act.quiet (s := W56.k5.k4)
            (Sys3Act.life (s := ⟨⟨sr3, i3⟩, rLand⟩) (StepAct.spendOnce sr3 T1 S1 rcap rcap_valid (by decide))
              (LifeStar.refl _) coupled_56 (RtLifeStar.refl _) live_56 awFrame_refl)
            rfl)
          rfl (fun t ht => by cases ht; exact ⟨1, by decide⟩))
        rfl (fun _ _ h => h)))
    rfl

/-! ## 5. The supervisor's call returns, on core 0 -/

theorem dead7 : deadSet (i3.readyAt T0) = deadSet i3 := by
  funext t
  by_cases h : t = T0
  · subst h; decide
  · simp only [deadSet, Ipc.readyAt, upd, h, ite_false]

theorem s7 : SysAllStep A6 A7 :=
  SysAllStep.kern (t := c5)
    (Sys3cStep.ret (s := c4) (t := T0) (n := 0) (c := call0) (m := reply0)
      (by decide) (by decide) (by decide) (by decide))
    (Sys6aStar.tail (Sys6aStar.refl _)
      (Sys6aStep.quiet (s := W6)
        (Sys5aStep.quiet (s := W6.k5)
          (Sys4Act.quiet (s := W6.k5.k4)
            (Sys3Act.ret (s := ⟨⟨sr4, i3⟩, rLand⟩) (t := T0) (n := 0) (c := call0) (m := reply0)
              (by decide) (by decide) (by decide) (by decide))
            rfl)
          dead7 (fun t ht => by cases ht; exact ⟨0, by decide⟩))
        dead7 (fun _ _ h => h)))
    rfl

/-! ## The run, and what it shows -/

theorem reach_A7 : SysAllReachable A7 :=
  ⟨kind0, arena0, conf0,
    SysAllStar.tail (SysAllStar.tail (SysAllStar.tail (SysAllStar.tail (SysAllStar.tail (SysAllStar.tail
      (SysAllStar.tail (SysAllStar.refl _) s1) s2) s3) s4) s5) s6) s7⟩

/-- **In the whole kernel, the supervisor's call returned the child's reply**, and it is ready again. -/
theorem returned_all : A7.rc.r.last T0 = some (0, reply0) ∧ A7.rc.k.i.run T0 = .ready := returned

/-- The reply landed through call 0's reply cap, in the child's slot 1, which now holds ONCE alone. -/
theorem landed_all : ∃ n u j cp, A5.rc.r.awaited 100 = some n ∧ A5.rc.loc n = some (u, j) ∧
    Valid A5.rc.k.c u j SEND cp ∧ cp.rid = 100 ∧ Rights.has cp.rights ONCE ∧
    (A6.rc.k.c.tasks u).caps j = some { cp with rights := ONCE } ∧ A6.rc.loc n = none :=
  jall_land_through_reply_cap s6 landed.1 (by decide)

/-- Every theorem of the whole kernel with actors holds of this run's end. -/
example : Sys6aReachable A7.w := jall_6a_reachable reach_A7

end MISCIS.Tests.JoinAll
