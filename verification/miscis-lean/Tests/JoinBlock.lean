/-
  Tests/JoinBlock.lean: a blocked receiver woken by an interrupt, and the lost wakeup the tie rules out.

  Through every layer (capabilities, IPC with its reply side, interrupts, scheduling, memory, each step's actor):
  1. The supervisor boots and core 0 picks it; a route for vector 40 to its mailbox is registered.
  2. It RECEIVES on its empty mailbox through slot 4 (IPC: receiving), then BLOCKS on core 0: the reason recorded is
     IPC, since IPC holds it waiting.
  3. Vector 40 fires: the kernel's message is queued and IPC lets the receiver go, and in the same step the
     scheduler wakes it.
  4. The same delivery WITHOUT the wake is a step of the whole kernel with actors (`Sys6a`), and is not a step here:
     the supervisor would stay blocked with a message waiting for it, which is a lost wakeup.
-/
import Tests.JoinAll
import MISCIS.Proofs.JoinBlock

namespace MISCIS.Tests.JoinBlock
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq MISCIS.Tests.JoinSched
open MISCIS.Tests.JoinReplyCap MISCIS.Tests.JoinSchedAct MISCIS.Tests.JoinAll Rights

def S4 : Slot := ⟨4, by decide⟩

/-! ## The states -/

def aR : Irq := { a1 with route := upd a1.route 40 (some 100), masked := upd a1.masked 40 false }
def iR : Ipc := { i1 with run := upd i1.run T0 (.receiving 100) }
def hB : Sch := { h3 with st := upd h3.st T0 .blocked, cur := upd h3.cur 0 none }
def iD : Ipc := { iR with q := upd iR.q 100 (iR.q 100 ++ [9]), run := fun u => wakeRecv 100 (iR.run u) }
def aD : Irq := { aR with masked := upd aR.masked 40 true }

def V3 : Sys6 := ⟨⟨⟨⟨jr1, r1⟩, aR⟩, h3⟩, mA2⟩
def V4 : Sys6 := ⟨⟨⟨⟨⟨sr1, iR⟩, r1⟩, aR⟩, h3⟩, mA2⟩
def V5 : Sys6 := ⟨⟨⟨⟨⟨sr1, iR⟩, r1⟩, aR⟩, hB⟩, mA2⟩
/-- The delivery, before the scheduler's wake. -/
def V6a : Sys6 := ⟨⟨⟨⟨⟨sr1, iD⟩, r1⟩, aD⟩, hB⟩, mA2⟩
def V6 : Sys6 := V6a.wake T0

def B0 : SysB := SysB.init kind0 arena0 conf0
def B1 : SysB := ⟨W1, B0.whyAfter W1⟩
def B2 : SysB := ⟨W2, B1.whyAfter W2⟩
def B3 : SysB := ⟨V3, B2.whyAfter V3⟩
def B4 : SysB := ⟨V4, B3.whyAfter V4⟩
def B5 : SysB := ⟨V5, B4.whyAfter V5⟩
def B6 : SysB := ⟨V6, B5.whyAfter V6⟩

/-- Where no task is blocked, a step owes no wake. -/
theorem none_blocked {s : SysB} {w' : Sys6} (h : ∀ t, s.w.k5.h.st t ≠ .blocked) :
    ∀ t, Released s.w.ipc w'.ipc t → s.w.k5.h.st t = .blocked → s.why t = true → w'.k5.h.st t ≠ .blocked :=
  fun t _ hb _ => absurd hb (h t)

theorem h3_none (t : TaskId) : h3.st t ≠ .blocked := by
  by_cases ht : t = T0
  · subst ht; decide
  · simp [h3, h2, h1, h0, Sch.boot, upd, ht]

/-! ## 1. Boot, pick, and a route -/

theorem bootStep : Sys6aStep (Sys6.init kind0 arena0 conf0) W1 :=
  Sys6aStep.life (s := Sys6.init kind0 arena0 conf0)
    (Sys5aStep.life (s := Sys5.init) act4_1 lifeStar_h2 agree_r1 (fun _ h => by cases h))
    (MemLifeStar.tail (MemLifeStar.refl _) (MemLife.spawn (s := MISCIS.Tests.JoinMem.m0) (u := T0) none 8 (by decide)))
    MISCIS.Tests.JoinMem.agree_m1 MISCIS.Tests.JoinMem.cover_m1

theorem b1 : SysBStep B0 B1 :=
  SysBStep.step bootStep (WakeStar.refl _)
    (fun t _ hb _ => by simp [B0, SysB.init, Sys6.init, Sys5.init, Sch.boot] at hb)

theorem b2 : SysBStep B1 B2 :=
  SysBStep.step (Sys6aStep.pick (s := W1) (c := 0) (t := T0) (by decide) (by decide) (by decide) (by decide)
    (by decide)) (WakeStar.refl _)
    (none_blocked (fun t => by
      by_cases ht : t = T0
      · subst ht; decide
      · simp [B1, W1, h2, h1, h0, Sch.boot, upd, ht]))

theorem b3 : SysBStep B2 B3 :=
  SysBStep.step
    (Sys6aStep.quiet (s := W2)
      (Sys5aStep.quiet (s := W2.k5)
        (Sys4Act.register (s := w1r) (v := 40) (e := 100) (t := T0) (by decide) (by decide) (by decide) (by decide)
          (by decide))
        rfl (fun _ h => by cases h))
      rfl (fun _ _ h => h))
    (WakeStar.refl _) (none_blocked h3_none)

/-! ## 2. The supervisor receives on its empty mailbox, and blocks -/

theorem mineRecv_valid : Valid sr1 T0 S4 RECV mineRecv :=
  ⟨by decide, by decide, ⟨MISCIS.init.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem aw4 : awaitingSet iR = awaitingSet i1 := by
  funext t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [awaitingSet, iR, upd, ht]

theorem dead4 : deadSet iR = deadSet i1 := by
  funext t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [deadSet, iR, upd, ht]

theorem b4 : SysBStep B3 B4 :=
  SysBStep.step
    (Sys6aStep.quiet (s := V3)
      (Sys5aStep.quiet (s := V3.k5)
        (Sys4Act.quiet (s := V3.k5.k4)
          (Sys3Act.ipcOnly (s := ⟨jr1, r1⟩)
            (SysAct.recvEmpty (s := jr1) (t := T0) (e := 100) (k := S4) (cp := mineRecv) mineRecv_valid rfl
              (by decide) (by decide) (by decide) (by decide))
            rfl aw4)
          rfl)
        dead4 (fun t ht => by cases ht; exact ⟨0, by decide⟩))
      dead4 (fun _ _ h => h))
    (WakeStar.refl _) (none_blocked h3_none)

theorem b5 : SysBStep B4 B5 :=
  SysBStep.step
    (Sys6aStep.quiet (s := V4)
      (Sys5aStep.sched (s := V4.k5) (SchOwn.block (s := h3) (c := 0) (t := T0) (by decide) (by decide)))
      rfl (fun c t h => by
        simp only [upd] at h
        split at h
        · cases h
        · exact h))
    (WakeStar.refl _) (none_blocked h3_none)

/-- **The supervisor is blocked on core 0, and the reason recorded is IPC.** -/
theorem blocked_on_ipc : B5.w.k5.h.st T0 = .blocked ∧ B5.why T0 = true ∧ B5.w.ipc.run T0 = .receiving 100 := by
  decide

/-! ## 3. Vector 40 fires: IPC lets the receiver go, and the scheduler wakes it -/

theorem dead6 : deadSet iD = deadSet iR := by
  funext t
  simp [deadSet, iD, wakeRecv_dead]

theorem deliver6 : Sys6aStep V5 V6a :=
  Sys6aStep.quiet (s := V5)
    (Sys5aStep.quiet (s := V5.k5)
      (Sys4Act.deliver (s := V5.k5.k4) (v := 40) (e := 100) (m := 9) (by decide) (by decide) (by decide))
      dead6 (fun _ h => by cases h))
    dead6 (fun _ _ h => h)

theorem b6 : SysBStep B5 B6 :=
  SysBStep.step deliver6 (WakeStar.tail (WakeStar.refl _) (t := T0) (by decide) (by decide))
    (fun t _ hb _ => by
      by_cases ht : t = T0
      · subst ht; decide
      · exfalso; simp [B5, V5, hB, h3, h2, h1, h0, Sch.boot, upd, ht] at hb)

theorem reach_B6 : SysBReachable B6 :=
  ⟨kind0, arena0, conf0,
    SysBStar.tail (SysBStar.tail (SysBStar.tail (SysBStar.tail (SysBStar.tail (SysBStar.tail
      (SysBStar.refl _) b1) b2) b3) b4) b5) b6⟩

/-- **The message is queued, IPC holds the supervisor ready, and so does the scheduler.** -/
theorem woken : B6.w.ipc.q 100 = [9] ∧ B6.w.ipc.run T0 = .ready ∧ B6.w.k5.h.st T0 = .ready := by decide

example : BlockedWaits B5 := jb_blocked_waits ⟨kind0, arena0, conf0,
  SysBStar.tail (SysBStar.tail (SysBStar.tail (SysBStar.tail (SysBStar.tail (SysBStar.refl _) b1) b2) b3) b4) b5⟩

/-! ## 4. The same delivery, without the wake -/

/-- The whole kernel with actors has the delivery on its own: IPC lets the supervisor go and the scheduler still
holds it blocked. -/
theorem lost_wakeup_6a : Sys6aStep V5 V6a ∧ V6a.ipc.run T0 = .ready ∧ V6a.k5.h.st T0 = .blocked :=
  ⟨deliver6, by decide, by decide⟩

/-- It is not a step here, whatever reasons follow it. -/
theorem lost_wakeup_refused (why : TaskId → Bool) : ¬ SysBStep B5 ⟨V6a, why⟩ := by
  intro h
  cases h with
  | step _ _ hwake =>
    exact hwake T0 ⟨by decide, by decide⟩ blocked_on_ipc.1 blocked_on_ipc.2.1 (by decide)

end MISCIS.Tests.JoinBlock
