/-
  Tests/JoinIrqLife.lean: a driver's death and its dying unmask, through every layer.

  1. The supervisor boots, core 0 picks it, and vector 40 is routed to its mailbox.
  2. It DIES (a fault on its own core): the capability model empties its slot, IPC ends its endpoint and the task,
     the reply side, the interrupt model (dying, its route still in place), the scheduler (dead, still on core 0)
     and memory (dead, still running) all take their death steps in the same step.
  3. Still on core 0, it UNMASKS vector 40, which the interrupt model allows a dying owner. The capability model no
     longer records its endpoint, and `TASK_ENDPOINT` still holds mailbox 100, the routed endpoint: the kernel's
     own-endpoint check passes, as `jI_unmask_own` says it must.
  4. The interrupt model marking the supervisor dying while the capability model keeps it live is a step of the
     whole kernel with actors (`Sys6a`), and is not a step here.
-/
import Tests.JoinBlock
import MISCIS.Proofs.JoinIrqLife

namespace MISCIS.Tests.JoinIrqLife
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq MISCIS.Tests.JoinSched
open MISCIS.Tests.JoinReplyCap MISCIS.Tests.JoinSchedAct MISCIS.Tests.JoinAll MISCIS.Tests.JoinBlock

/-! ## 1. Boot, pick, a route -/

def I0 : SysI := SysI.init kind0 arena0 conf0
def I1 : SysI := ⟨W1, I0.epAfter W1⟩
def I2 : SysI := ⟨W2, I1.epAfter W2⟩
def I3 : SysI := ⟨V3, I2.epAfter V3⟩

theorem init_dead (t : TaskId) : (I0.w.task t).live = false := rfl

theorem st1 : SysIStep I0 I1 :=
  SysIStep.step bootStep
    (fun t _ h2 => by
      by_cases ht : t = T0
      · subst ht; decide
      · simp [Sys6.task, W1, w1r, jr1, sr1, upd, ht, init, Task.empty] at h2)
    (fun t h1 _ => by rw [init_dead] at h1; cases h1)
    (fun t h1 _ => by simp [I0, SysI.init, Sys6.init, Sys5.init, Sys4.init, Irq.boot] at h1)
    (fun t _ h2 => by
      by_cases ht : t = T0
      · subst ht; exact ⟨rfl, by decide⟩
      · simp [W1, w1r, a1, Irq.boot, upd, ht] at h2)
    (fun e t _ h2 => by
      by_cases he : e = 100
      · subst he
        have : t = T0 := by simp [W1, w1r, a1, upd] at h2; exact h2.symm
        subst this; exact ⟨rfl, by decide⟩
      · simp [W1, w1r, a1, Irq.boot, upd, he] at h2)

theorem pickStep : Sys6aStep W1 W2 :=
  Sys6aStep.pick (s := W1) (c := 0) (t := T0) (by decide) (by decide) (by decide) (by decide) (by decide)

theorem st2 : SysIStep I1 I2 := sysIStep_quiet pickStep (fun _ => rfl) rfl rfl

theorem registerStep : Sys6aStep W2 V3 :=
  Sys6aStep.quiet (s := W2)
    (Sys5aStep.quiet (s := W2.k5)
      (Sys4Act.register (s := w1r) (v := 40) (e := 100) (t := T0) (by decide) (by decide) (by decide) (by decide)
        (by decide))
      rfl (fun _ h => by cases h))
    rfl (fun _ _ h => h)

theorem st3 : SysIStep I2 I3 := sysIStep_quiet registerStep (fun _ => rfl) rfl rfl

/-! ## 2. The supervisor dies on its own core -/

def gE : Nat := sr1.counter
def cN : Nat := sr1.counter + 1
def dG : ResId → Nat := fun _ => 0

def cK : State := killState sr1 T0 gE cN dG
def iK : Ipc := (i1.killEpAt 100).killTaskAt T0
def rK : Rt := r1.killAt T0 100
def aK : Irq := { aR with stage := upd aR.stage T0 .dying }
def hK : Sch := { h3 with st := upd h3.st T0 .dead, tidied := upd h3.tidied T0 false }
def mK : Mem := { mA2 with stage := upd mA2.stage T0 .dead }

def VK : Sys6 := ⟨⟨⟨⟨⟨cK, iK⟩, rK⟩, aK⟩, hK⟩, mK⟩

theorem killGens : KillGens sr1 T0 gE cN dG := by
  refine ⟨by decide, by decide, ?_, ?_⟩
  · intro e he rec hr
    have : e = 100 := by simp [sr1, upd] at he; exact he.symm
    subst this
    simp [sr1, upd] at hr; subst hr; decide
  · intro e r _ ho; simp [sr1, init] at ho

theorem liveK : rK.live = iK.live := by
  show upd r1.live 100 false = upd i1.live 100 false
  rw [live_q1]

theorem deadK : DeadAgree iK hK := by
  intro t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [iK, hK, Ipc.killTaskAt, Ipc.killEpAt, wakeOn, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, h3, h2, h1, h0,
      Sch.boot, upd, ht, Run.ep]

theorem memAgreeK : MemAgree iK mK := by
  intro t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [iK, mK, Ipc.killTaskAt, Ipc.killEpAt, wakeOn, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, mA2, mA1,
      MISCIS.Tests.JoinMem.m1, MISCIS.Tests.JoinMem.m0, Mem.boot, upd, ht, Run.ep]

theorem coverK : Cover hK mK := by
  intro c t h
  by_cases hc : c = 0
  · subst hc
    have : t = T0 := by simp [hK, h3, upd] at h; exact h.symm
    subst this; decide
  · simp [hK, h3, h2, h1, h0, Sch.boot, upd, hc] at h

theorem routesK : RoutesLive iK aK := by
  intro v e h
  by_cases hv : v = 40
  · subst hv
    have : e = 100 := by simp [aK, aR, upd] at h; exact h.symm
    subst this
    exact Or.inr ⟨T0, by decide, by decide⟩
  · simp [aK, aR, a1, Irq.boot, upd, hv] at h

theorem killStep : Sys6aStep V3 VK :=
  Sys6aStep.life (s := V3)
    (Sys5aStep.life (s := V3.k5)
      (Sys4Act.life (s := V3.k5.k4)
        (Sys3Act.life (s := ⟨jr1, r1⟩) (StepAct.killSelf sr1 T0 gE cN dG (by decide) killGens)
          (LifeStar.tail (LifeStar.tail (LifeStar.refl _) LifeStep.killEp) LifeStep.killTask)
          (death_coupled reach_jr1 gE cN dG (by decide))
          (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.kill (s := r1) (t := T0) (e := 100) (by decide) (by decide)))
          liveK (awFrame_quiet noaw1 nort1))
        (IrqLifeStar.tail (IrqLifeStar.refl _) (IrqLife.kill (s := aR) (t := T0) (by decide)))
        routesK)
      (SchLifeStar.tail (SchLifeStar.refl _) (SchLife.kill (s := h3) (t := T0) (by decide) (by decide) (by decide)))
      deadK (fun t ht => by cases ht; exact ⟨0, by decide⟩))
    (MemLifeStar.tail (MemLifeStar.refl _) (MemLife.kill (s := mA2) (u := T0) (by decide)))
    memAgreeK coverK

theorem cK_task (t : TaskId) (ht : t ≠ T0) : cK.tasks t = sr1.tasks t := by
  simp [cK, killState, upd, ht]

def IK : SysI := ⟨VK, I3.epAfter VK⟩

theorem iK_step : SysIStep I3 IK :=
  SysIStep.step killStep
    (fun t h1 h2 => by
      by_cases ht : t = T0
      · subst ht; simp [Sys6.task, VK, cK, killState, upd, Task.empty] at h2
      · have : (VK.task t).live = (V3.task t).live := by simp [Sys6.task, VK, V3, jr1, cK_task t ht]
        have h1' : (V3.task t).live = false := h1
        rw [this, h1'] at h2; cases h2)
    (fun t _ _ => by
      by_cases ht : t = T0
      · subst ht; decide
      · simp [VK, aK, aR, a1, Irq.boot, upd, ht])
    (fun t h1 _ => by
      by_cases ht : t = T0
      · subst ht; simp [Sys6.task, VK, cK, killState, upd, Task.empty]
      · exfalso
        have h1' : aR.stage t = .live := h1
        simp [aR, a1, Irq.boot, upd, ht] at h1')
    (fun t _ h2 => by
      exfalso
      by_cases ht : t = T0
      · subst ht; exact absurd h2 (by decide)
      · simp [VK, aK, aR, a1, Irq.boot, upd, ht] at h2)
    (fun e t h1 h2 => by
      have : V3.irq.owner e = some t := h2
      have h1' : V3.irq.owner e = none := h1
      rw [h1'] at this; cases this)

/-! ## 3. Still on core 0, the dying supervisor unmasks vector 40 -/

def VU : Sys6 := ⟨⟨⟨⟨⟨cK, iK⟩, rK⟩, { aK with masked := upd aK.masked 40 false }⟩, hK⟩, mK⟩

theorem unmaskStep : Sys6aStep VK VU :=
  Sys6aStep.quiet (s := VK)
    (Sys5aStep.quiet (s := VK.k5)
      (Sys4Act.unmask (s := VK.k5.k4) (v := 40) (e := 100) (t := T0) (by decide) (by decide) (Or.inr (by decide)))
      rfl (fun t ht => by cases ht; exact ⟨0, by decide⟩))
    rfl (fun _ _ h => h)

def IU : SysI := ⟨VU, IK.epAfter VU⟩

theorem iU_step : SysIStep IK IU := sysIStep_quiet unmaskStep (fun _ => rfl) rfl rfl

theorem reach_IK : SysIReachable IK :=
  ⟨kind0, arena0, conf0,
    SysIStar.tail (SysIStar.tail (SysIStar.tail (SysIStar.tail (SysIStar.refl _) st1) st2) st3) iK_step⟩

theorem reach_IU : SysIReachable IU :=
  ⟨kind0, arena0, conf0,
    SysIStar.tail (SysIStar.tail (SysIStar.tail (SysIStar.tail (SysIStar.tail (SysIStar.refl _) st1) st2) st3) iK_step)
      iU_step⟩

/-- **The dying supervisor's unmask passes the kernel's check.** At the unmask it is dead for the scheduler and still
on core 0, dying for interrupts with its route in place; the capability model has forgotten its endpoint, and
`TASK_ENDPOINT` still holds mailbox 100, the routed endpoint. -/
theorem dying_unmask :
    IK.w.k5.h.st T0 = .dead ∧ IK.w.k5.h.cur 0 = some T0 ∧ IK.w.irq.stage T0 = .dying ∧
    IK.w.irq.route 40 = some 100 ∧ (IK.w.task T0).ep = none ∧ IK.ep T0 = some 100 ∧ Sys6aStep IK.w VU := by
  refine ⟨by decide, by decide, by decide, by decide, by decide, ?_, unmaskStep⟩
  exact jI_unmask_own reach_IK (v := 40) (e := 100) (t := T0) (by decide) (by decide) (Or.inr (by decide))

/-! ## 4. The interrupt model ending a task the capability model keeps live -/

def aX : Irq := { aR with stage := upd aR.stage T0 .dying }
def VX : Sys6 := ⟨⟨⟨⟨jr1, r1⟩, aX⟩, h3⟩, mA2⟩

theorem routesX : RoutesLive i1 aX := by
  intro v e h
  by_cases hv : v = 40
  · subst hv
    have : e = 100 := by simp [aX, aR, upd] at h; exact h.symm
    subst this; exact Or.inl (by decide)
  · simp [aX, aR, a1, Irq.boot, upd, hv] at h

/-- `Sys6a` has it: a life step of the interrupt model beside a capability step that changes nothing. -/
theorem irq_kill_untied : Sys6aStep V3 VX :=
  Sys6aStep.quiet (s := V3)
    (Sys5aStep.quiet (s := V3.k5)
      (Sys4Act.life (s := V3.k5.k4)
        (Sys3Act.life (s := ⟨jr1, r1⟩) (StepAct.refuse sr1) (LifeStar.refl _) (join_coupled reach_jr1)
          (RtLifeStar.refl _) live_q1 awFrame_refl)
        (IrqLifeStar.tail (IrqLifeStar.refl _) (IrqLife.kill (s := aR) (t := T0) (by decide)))
        routesX)
      rfl (fun _ h => by cases h))
    rfl (fun _ _ h => h)

/-- It is not a step here: the supervisor stays live in the capability model. -/
theorem irq_kill_refused (ep : TaskId → Option ResId) : ¬ SysIStep I3 ⟨VX, ep⟩ := by
  intro h
  cases h with
  | step _ _ _ hkill =>
    have := hkill T0 (by decide) (by decide)
    exact absurd this (by decide)

end MISCIS.Tests.JoinIrqLife
