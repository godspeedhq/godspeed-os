/-
  Tests/JoinSchedAct.lean: a system call made by a running task is a step, and the same call by a task no core is
  on is not.

  1. Boot the supervisor (with its own mailbox capability, as `Tests/JoinReplyCap.lean`) through the tagged joins,
     and let core 0 pick it.
  2. The supervisor sends to its own mailbox while core 0 runs it: a step whose actor is the supervisor, and
     `j5a_syscall_running` names core 0 as the one it runs on.
  3. Before the pick, the very same send is a step of `MISCIS/JoinSched.lean` (which does not ask who is running)
     and there is NO step of this kernel whose actor is the supervisor: the tie rules something out.
-/
import Tests.JoinSched
import Tests.JoinReplyCap
import MISCIS.Proofs.JoinSchedAct

namespace MISCIS.Tests.JoinSchedAct
open MISCIS MISCIS.Tests MISCIS.Tests.Join MISCIS.Tests.JoinReply MISCIS.Tests.JoinIrq MISCIS.Tests.JoinSched
open MISCIS.Tests.JoinReplyCap Rights

/-! ## 1. Boot and pick -/

/-- The kernel's creation of the supervisor, which no task makes. -/
theorem stepR1a : StepAct init sr1 none := by
  apply StepAct.supervisor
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

def w1r : Sys4 := ⟨⟨jr1, r1⟩, a1⟩

theorem act3_1 : Sys3Act Sys3.init ⟨jr1, r1⟩ none :=
  Sys3Act.life (s := Sys3.init) stepR1a lifeStar_i1 (join_coupled reach_jr1)
    (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (t := T0) (e := 100) (by decide) (by decide))) live_q1
      (awFrame_quiet noaw0 nort0)

theorem act4_1 : Sys4Act Sys4.init w1r none :=
  Sys4Act.life (s := Sys4.init) act3_1
    (IrqLifeStar.tail (IrqLifeStar.refl _) (IrqLife.alloc (s := Irq.boot) (t := T0) (e := 100) (Or.inl rfl) rfl))
    (by intro v e h; simp [a1, Irq.boot] at h)

theorem agree_r1 : DeadAgree w1r.k3.k.i h2 := by
  intro t
  by_cases ht : t = T0
  · subst ht; decide
  · simp [w1r, jr1, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, h2, h1, h0, Sch.boot, upd, ht]

def u1 : Sys5 := ⟨w1r, h2⟩
def u2 : Sys5 := ⟨w1r, h3⟩

theorem reach_u1 : Sys5aReachable u1 :=
  Sys5aStar.tail (Sys5aStar.refl _) (Sys5aStep.life (s := Sys5.init) act4_1 lifeStar_h2 agree_r1 (fun _ h => by cases h))

theorem reach_u2 : Sys5aReachable u2 :=
  Sys5aStar.tail reach_u1 (Sys5aStep.sched (s := u1) (SchOwn.pick (s := h2) (c := 0) (t := T0)
    (by decide) (by decide) (by decide) (by decide)))

/-! ## 2. A send by the running supervisor -/

theorem deadSet_wakeRecv (i : Ipc) (e : ResId) :
    deadSet { i with run := fun u => wakeRecv e (i.run u) } = deadSet i := by
  funext u
  simp only [deadSet, wakeRecv]
  split <;> simp_all

def i1s : Ipc := { i1 with q := upd i1.q 100 (i1.q 100 ++ [9]), run := fun u => wakeRecv 100 (i1.run u) }

def w2r : Sys4 := ⟨⟨⟨sr1, i1s⟩, r1⟩, a1⟩

theorem mine_send : Valid sr1 T0 S3 SEND mine :=
  ⟨by decide, by decide, ⟨MISCIS.init.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

theorem send_act : Sys4Act w1r w2r (some T0) :=
  Sys4Act.quiet (s := w1r)
    (Sys3Act.ipcOnly (s := w1r.k3)
      (SysAct.sendRoom (s := jr1) (t := T0) (e := 100) (m := 9) (k := S3) (cp := mine) mine_send rfl
        ⟨by decide, by decide⟩ (by decide) (by decide) (by decide) (by decide))
      rfl (awaitingSet_wakeRecv _ _))
    rfl

theorem send_step : Sys5aStep u2 ⟨w2r, h3⟩ (some T0) :=
  Sys5aStep.quiet (s := u2) send_act (deadSet_wakeRecv _ _) (fun t ht => by cases ht; exact ⟨0, by decide⟩)

theorem reach_u3 : Sys5aReachable ⟨w2r, h3⟩ := Sys5aStar.tail reach_u2 send_step

/-- The send's maker runs on core 0, its pinned core. -/
theorem sender_on_core0 : ∃ c, u2.h.cur c = some T0 ∧ u2.h.core T0 = c ∧ u2.h.st T0 = .running :=
  j5a_syscall_running reach_u2 send_step (by decide)

/-! ## 3. The same send, before any core is on the supervisor -/

/-- Without the tie, it is a step. -/
theorem untied_step : Sys5Step u1 ⟨w2r, h2⟩ :=
  Sys5Step.quiet (sys4Act_step send_act) (deadSet_wakeRecv _ _)

/-- With it, nothing the supervisor does is a step while no core is on it. -/
theorem no_step_unpicked (s' : Sys5) : ¬ Sys5aStep u1 s' (some T0) := by
  intro h
  have hon : OnCore h2 T0 := by
    cases h with
    | quiet _ _ hrun => exact hrun T0 rfl
    | life _ _ _ hrun => exact hrun T0 rfl
  obtain ⟨c, hc⟩ := hon
  simp [h2, h1, h0, Sch.boot] at hc

/-! ## 4. A capability step is the caller's too -/

/-- The supervisor's `RemoveCap` of its slot 3, before any core is on it: a step of the joined kernel with
scheduling, whose tagged form names the supervisor, and so, by `no_step_unpicked`, no step here. -/
theorem remove_act : Sys3Act w1r.k3 ⟨⟨sr1.setCap T0 S3 none, i1⟩, r1⟩ (some T0) :=
  Sys3Act.life (StepAct.remove sr1 T0 S3 (by decide)) (LifeStar.refl _)
    (coupled_capOnly (join_coupled reach_jr1) (fun x => by rw [setCap_live]; rfl) (fun _ _ => rfl))
    (RtLifeStar.refl _) live_q1 awFrame_refl

theorem remove_untied : Sys5Step u1 ⟨⟨⟨⟨sr1.setCap T0 S3 none, i1⟩, r1⟩, a1⟩, h2⟩ :=
  Sys5Step.quiet (sys4Act_step (Sys4Act.quiet (s := w1r) remove_act rfl)) rfl

end MISCIS.Tests.JoinSchedAct
