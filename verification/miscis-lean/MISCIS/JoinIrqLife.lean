/-
  MISCIS/JoinIrqLife.lean - interrupt life steps one for one with spawn and death, and a dying owner's unmask.

  `MISCIS/JoinIrq.lean` asks the interrupt model's life steps (an id allocated, a task killed, its routes released,
  its ids freed, its slot reaped) only to keep routes on live endpoints, not to match the capability model's spawn
  and death (docs/limitations.md item 20). And `IrqUnmask` by a DYING owner - a task marked dead that is still on
  its core - is allowed by the interrupt model's own record of who owns the route, while the kernel checks the
  caller's own endpoint (`current_task_endpoint`, the slot's `TASK_ENDPOINT`, `dispatch.rs`, `handle_irq_unmask`).
  The capability model forgets a task's endpoint when it dies, so nothing said what that check then sees.

  This file runs the whole kernel with actors (`Sys6a`) with
  - a GHOST `ep` per task slot, standing for `TASK_ENDPOINT`: set to the task's endpoint when the capability model
    brings the task to life, and kept through its death until the slot is used again (the kernel writes it at spawn
    and reads it while the slot is valid);
  - each step's interrupt life steps matched to the capability model's: a task is live for interrupts exactly when
    it is live for capabilities from that step on, an id is given to a task only in the step that spawns it, and a
    task the interrupt model stops holding live is one the capability model ended in that step.

  `MISCIS/Proofs/JoinIrqLife.lean` proves that every state reached is one `Sys6a` reaches, that the two models
  agree on who is live, and that a route's live or dying owner has, in `TASK_ENDPOINT`, the routed endpoint: so an
  `IrqUnmask` the model allows, by a live or a dying owner, is one the kernel's own-endpoint check passes.
-/
import MISCIS.JoinMemAct

namespace MISCIS

/-- The capability model's record of task `t`, in the whole kernel. -/
abbrev Sys6.task (w : Sys6) (t : TaskId) : Task := w.k5.k4.k3.k.c.tasks t

/-- The interrupt model, in the whole kernel. -/
abbrev Sys6.irq (w : Sys6) : Irq := w.k5.k4.q

structure SysI where
  w  : Sys6
  /-- GHOST: each slot's `TASK_ENDPOINT`, the endpoint of the task last spawned into it. -/
  ep : TaskId → Option ResId

def SysI.init (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) : SysI :=
  ⟨Sys6.init kind arenaOf confined, fun _ => none⟩

/-- `TASK_ENDPOINT` after a step to `w'`: a task the step brings to life gets its endpoint; every other slot keeps
what it had. -/
def SysI.epAfter (s : SysI) (w' : Sys6) (t : TaskId) : Option ResId :=
  if (w'.task t).live = true ∧ (s.w.task t).live = false then (w'.task t).ep else s.ep t

inductive SysIStep : SysI → SysI → Prop
  | step {s : SysI} {w' : Sys6} (h : Sys6aStep s.w w')
      -- A task spawned in this step is live for interrupts after it.
      (hborn : ∀ t, (s.w.task t).live = false → (w'.task t).live = true → w'.irq.stage t = .live)
      -- A task ended in this step is not live for interrupts after it.
      (hdie : ∀ t, (s.w.task t).live = true → (w'.task t).live = false → w'.irq.stage t ≠ .live)
      -- The interrupt model stops holding a task live only in the step that ends it ...
      (hkill : ∀ t, s.w.irq.stage t = .live → w'.irq.stage t ≠ .live → (w'.task t).live = false)
      -- ... and starts only in the step that spawns it.
      (halloc : ∀ t, s.w.irq.stage t ≠ .live → w'.irq.stage t = .live →
        (s.w.task t).live = false ∧ (w'.task t).live = true)
      -- An id is given to a task only in the step that spawns it.
      (hown : ∀ e t, s.w.irq.owner e = none → w'.irq.owner e = some t →
        (s.w.task t).live = false ∧ (w'.task t).live = true) :
      SysIStep s ⟨w', s.epAfter w'⟩

inductive SysIStar : SysI → SysI → Prop
  | refl (s : SysI) : SysIStar s s
  | tail {a b c : SysI} : SysIStar a b → SysIStep b c → SysIStar a c

def SysIReachable (s : SysI) : Prop :=
  ∃ kind arenaOf confined, SysIStar (SysI.init kind arenaOf confined) s

end MISCIS
