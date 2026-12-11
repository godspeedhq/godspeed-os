/-
  MISCIS/Proofs/JoinSchedAct.lean - a system call is made by a running task, on its own pinned core.

  1. `j5a_sys5_reachable` - every tagged step is the untagged one, so every state reached here
     `MISCIS/JoinSched.lean` reaches, and every theorem about it (and through it, about every join below) holds.
  2. `j5a_actor_pinned` - whoever makes a step is on a core, the core it is pinned to (CLAUDE.md 9.2), and the
     scheduler holds it running or dying, never ready or blocked.
  3. `j5a_syscall_running` - an IPC system call (its caller ready to IPC) is made by a task the scheduler holds
     RUNNING: a dying task is dead to IPC, so its calls are not IPC's ready ones.
-/
import MISCIS.JoinSchedAct
import MISCIS.Proofs.JoinSched
import MISCIS.Proofs.Sched

namespace MISCIS
open Rights

/-! ## 1. Tagged steps are the steps -/

theorem stepAct_step {s s' : State} {o : Option TaskId} (h : StepAct s s' o) : Step s s' := by
  cases h
  all_goals first
    | exact Step.refuse _
    | (apply Step.derive <;> assumption)
    | (apply Step.remove <;> assumption)
    | (apply Step.spendOnce <;> assumption)
    | (apply Step.transfer <;> assumption)
    | (apply Step.transferDrop <;> assumption)
    | (apply Step.acquire <;> assumption)
    | (apply Step.resourceMint <;> assumption)
    | (apply Step.resourceRevoke <;> assumption)
    | (apply Step.kill <;> assumption)
    | (apply Step.spawn <;> assumption)
    | (apply Step.supervisor <;> assumption)

theorem sysAct_step {s s' : Sys} {o : Option TaskId} (h : SysAct s s' o) : SysStep s s' := by
  cases h with
  | life h hi hc => exact SysStep.life (stepAct_step h) hi hc
  | sendRoom hv he hep hg hr hl hroom => exact SysStep.sendRoom hv he hep hg hr hl hroom
  | kernelSend hl hroom => exact SysStep.kernelSend hl hroom
  | sendFull hv he hep hg hr hl hfull => exact SysStep.sendFull hv he hep hg hr hl hfull
  | call hv he hep hg hr hl hroom => exact SysStep.call hv he hep hg hr hl hroom
  | reply ha => exact SysStep.reply ha
  | recvEmpty hv he hg hr hl hq => exact SysStep.recvEmpty hv he hg hr hl hq
  | recvNone hv he hg hr hq hnone => exact SysStep.recvNone hv he hg hr hq hnone
  | recvPromote hv he hg hr hq hb hold => exact SysStep.recvPromote hv he hg hr hq hb hold

theorem sys3Act_step {s s' : Sys3} {o : Option TaskId} (h : Sys3Act s s' o) : Sys3Step s s' := by
  cases h with
  | life h hi hc hr hlive hf => exact Sys3Step.life (stepAct_step h) hi hc hr hlive hf
  | ipcOnly h hlive haw => exact Sys3Step.ipcOnly (sysAct_step h) hlive haw
  | call hv he hep hg hr hl hroom hra hmb hlm hu hle => exact Sys3Step.call hv he hep hg hr hl hroom hra hmb hlm hu hle
  | land hv he hc hr hn hs hm haw hp => exact Sys3Step.land hv he hc hr hn hs hm haw hp
  | move hc hr => exact Sys3Step.move hc hr
  | ret ha hn hm hq => exact Sys3Step.ret ha hn hm hq
  | timeout hi ha hn => exact Sys3Step.timeout hi ha hn
  | dead ha hn hgone hq => exact Sys3Step.dead ha hn hgone hq

theorem sys4Act_step {s s' : Sys4} {o : Option TaskId} (h : Sys4Act s s' o) : Sys4Step s s' := by
  cases h with
  | quiet h hl => exact Sys4Step.quiet (sys3Act_step h) hl
  | life h hq hr => exact Sys4Step.life (sys3Act_step h) hq hr
  | register ho hlt hle hct hep => exact Sys4Step.register ho hlt hle hct hep
  | deliver hr hl hroom => exact Sys4Step.deliver hr hl hroom
  | miss hr hfull => exact Sys4Step.miss hr hfull
  | unmask hr ho hlt => exact Sys4Step.unmask hr ho hlt

theorem sys5aStep_step {s s' : Sys5} {o : Option TaskId} (h : Sys5aStep s s' o) : Sys5Step s s' := by
  cases h with
  | quiet h hd _ => exact Sys5Step.quiet (sys4Act_step h) hd
  | life h hs ha _ => exact Sys5Step.life (sys4Act_step h) hs ha
  | sched hs => exact Sys5Step.sched hs

theorem sys5aStar_star {a b : Sys5} (h : Sys5aStar a b) : Sys5Star a b := by
  induction h with
  | refl => exact Sys5Star.refl _
  | tail _ hs ih => exact Sys5Star.tail ih (sys5aStep_step hs)

/-- Every state this kernel reaches, the joined kernel with scheduling reaches. -/
theorem j5a_sys5_reachable {s : Sys5} (h : Sys5aReachable s) : Sys5Reachable s := sys5aStar_star h

/-! ## 2. The actor is on its own core -/

/-- Whoever makes a step is on a core: the one it is pinned to, and the scheduler holds it running or dying. -/
theorem j5a_actor_pinned {s s' : Sys5} {t : TaskId} (hR : Sys5aReachable s) (h : Sys5aStep s s' (some t)) :
    ∃ c, s.h.cur c = some t ∧ s.h.core t = c ∧ (s.h.st t = .running ∨ s.h.st t = .dead) := by
  have hon : OnCore s.h t := by
    cases h with
    | quiet _ _ hrun => exact hrun t rfl
    | life _ _ _ hrun => exact hrun t rfl
  obtain ⟨c, hc⟩ := hon
  have hS : SchReachable s.h := j5_sch_reachable (j5a_sys5_reachable hR)
  have hI := schInv_reachable hS
  exact ⟨c, hc, (hI.pinned c t hc).1, hI.curState c t hc⟩

/-- **An IPC system call is made by a task the scheduler holds running, on the core it is pinned to.** -/
theorem j5a_syscall_running {s s' : Sys5} {t : TaskId} (hR : Sys5aReachable s) (h : Sys5aStep s s' (some t))
    (hr : s.k4.k3.k.i.run t = .ready) : ∃ c, s.h.cur c = some t ∧ s.h.core t = c ∧ s.h.st t = .running := by
  obtain ⟨c, hc, hp, hst⟩ := j5a_actor_pinned hR h
  rcases hst with hst | hst
  · exact ⟨c, hc, hp, hst⟩
  · exact absurd hst (j5_syscall_not_dead (j5a_sys5_reachable hR) hr)

end MISCIS
