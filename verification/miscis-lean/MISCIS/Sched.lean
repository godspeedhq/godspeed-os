/-
  MISCIS/Sched.lean - S, scheduling: task slots, their lives, which core runs what.

  Phase 6's model. The state is the scheduler's per-slot arrays (`task/scheduler.rs`): whether a slot is in use
  (`TASK_VALID`), its state (`TASK_STATE`), its pinned core (`TASK_CORE`), which task each core is on
  (`CORE_CURRENT`), and the per-slot records that belong to ONE life and must not reach the next: the wake flag
  (`TASK_WAKE_PENDING`), the wake deadline, the last receive badge, the pending received capabilities - all four
  reset when a slot is reserved (`reserve_task_slot`) - and two IPC records the kill path clears instead: the call
  a task awaits (`CALL_AWAIT_EP`, `clear_call_await`) and its blocked send (`PENDING`, `forget_blocked_sender`).

  The kill path does things in this order (`kill_task_by_slot`): mark Dead (3028), send the stop IPI (3045),
  clear the two IPC records (3060, 3064), end the task's endpoints (3119, 3154), and only then wait for every core
  to let go of the slot (3411-3460) before releasing it. A task marked Dead may still be executing a system call on
  its own core until the IPI lands: syscalls run with interrupts masked, and `block_and_reschedule` on a Dead task
  fails its state change and RETURNS, re-enabling interrupts. So between the clear and the core leaving, the dying
  task can register a call-await or a blocked send again.

  The model keeps that order. A flag fixed at boot, `fixed`, selects the kernel before or after the change that
  closed this (backlog/90 D37, on `fix/discovery-defects`): with it, `reserve_task_slot` clears the two records too,
  as it clears the other four. Proofs/Sched.lean proves the slot-reuse property for the kernel with the change;
  Tests/Sched.lean shows it failing without it.
-/
import MISCIS.State

namespace MISCIS

/-- `TaskState`, `task/state.rs` (the two blocked states are one here). -/
inductive TS where
  | ready
  | running
  | blocked
  | dead
  deriving DecidableEq

/-- A core, by number. -/
abbrev Core := Nat

structure Sch where
  fixed    : Bool
  valid    : TaskId → Bool
  st       : TaskId → TS
  fresh    : TaskId → Bool
  core     : TaskId → Core
  cur      : Core → Option TaskId
  wakeP    : TaskId → Bool
  deadline : TaskId → Nat
  badge    : TaskId → Nat
  pend     : TaskId → Nat
  callAw   : TaskId → Nat
  blkRec   : TaskId → Bool
  tidied   : TaskId → Bool

/-- Boot: no slot in use, no core on anything. -/
def Sch.boot (fixed : Bool) : Sch :=
  ⟨fixed, fun _ => false, fun _ => .dead, fun _ => false, fun _ => 0, fun _ => none, fun _ => false,
   fun _ => 0, fun _ => 0, fun _ => 0, fun _ => 0, fun _ => false, fun _ => false⟩

inductive SchStep : Sch → Sch → Prop
  /-- `reserve_task_slot`: a free slot is claimed for core `c`; four per-life records are reset, and, with the
  D37 change, the call-await and blocked send too. -/
  | reserve {s : Sch} {t : TaskId} (c : Core) (hv : s.valid t = false) :
      SchStep s { s with valid := upd s.valid t true, fresh := upd s.fresh t true, core := upd s.core t c,
                         st := upd s.st t .dead, wakeP := upd s.wakeP t false, deadline := upd s.deadline t 0,
                         badge := upd s.badge t 0, pend := upd s.pend t 0,
                         callAw := if s.fixed then upd s.callAw t 0 else s.callAw,
                         blkRec := if s.fixed then upd s.blkRec t false else s.blkRec }
  /-- `commit_task`: the reserved slot becomes Ready. -/
  | commit {s : Sch} {t : TaskId} (hv : s.valid t = true) (hf : s.fresh t = true) :
      SchStep s { s with fresh := upd s.fresh t false, st := upd s.st t .ready, tidied := upd s.tidied t false }
  /-- A spawn that fails after reserving gives the slot back (`cleanup_partial_spawn`). -/
  | abort {s : Sch} {t : TaskId} (hv : s.valid t = true) (hf : s.fresh t = true) :
      SchStep s { s with valid := upd s.valid t false, fresh := upd s.fresh t false }
  /-- A core takes a Ready task pinned to it (`pick_next`, `claimed_is_ours`). -/
  | pick {s : Sch} {c : Core} {t : TaskId} (hv : s.valid t = true) (hr : s.st t = .ready) (hc : s.core t = c)
      (hfree : s.cur c = none) :
      SchStep s { s with st := upd s.st t .running, cur := upd s.cur c (some t) }
  /-- The quantum ends: back to Ready. -/
  | preempt {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (hr : s.st t = .running) :
      SchStep s { s with st := upd s.st t .ready, cur := upd s.cur c none }
  /-- `block_and_reschedule`: Running to blocked. -/
  | block {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (hr : s.st t = .running) :
      SchStep s { s with st := upd s.st t .blocked, cur := upd s.cur c none }
  /-- `wake_by_slot`: a blocked task is made Ready; a Dead one is left alone. -/
  | wake {s : Sch} {t : TaskId} (hv : s.valid t = true) (hb : s.st t = .blocked) :
      SchStep s { s with st := upd s.st t .ready, wakeP := upd s.wakeP t true }
  /-- The task a core is executing - Dead or not, until the core leaves it - writes its own records: a deadline,
  a badge, a call it awaits, a blocked send. -/
  | own {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (d b a : Nat) (r : Bool) :
      SchStep s { s with deadline := upd s.deadline t d, badge := upd s.badge t b, callAw := upd s.callAw t a,
                         blkRec := upd s.blkRec t r }
  /-- Another task's send leaves a capability pending for slot `t` and records a wake. -/
  | deliver {s : Sch} {t : TaskId} (hv : s.valid t = true) :
      SchStep s { s with pend := upd s.pend t (s.pend t + 1), wakeP := upd s.wakeP t true }
  /-- `kill_task_by_slot`, its claim: the task is Dead. Its core may still be on it. -/
  | kill {s : Sch} {t : TaskId} (hv : s.valid t = true) (hnd : s.st t ≠ .dead) (hf : s.fresh t = false) :
      SchStep s { s with st := upd s.st t .dead, tidied := upd s.tidied t false }
  /-- The kill path clears the dying task's call-await and blocked send - before waiting for its core, as the
  code does, so the dying task may still register either again. -/
  | tidy {s : Sch} {t : TaskId} (hv : s.valid t = true) (hd : s.st t = .dead) (hf : s.fresh t = false) :
      SchStep s { s with callAw := upd s.callAw t 0, blkRec := upd s.blkRec t false, tidied := upd s.tidied t true }
  /-- A core switches away from a Dead task (the stop IPI, or its next tick). -/
  | leave {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (hd : s.st t = .dead) :
      SchStep s { s with cur := upd s.cur c none }
  /-- The slot is released, once the kill path has tidied and no core is on it (`release_dead_slot`). -/
  | release {s : Sch} {t : TaskId} (hv : s.valid t = true) (hd : s.st t = .dead) (hf : s.fresh t = false)
      (ht : s.tidied t = true) (hgone : ∀ c, s.cur c ≠ some t) :
      SchStep s { s with valid := upd s.valid t false }

inductive SchStar : Sch → Sch → Prop
  | refl (s : Sch) : SchStar s s
  | tail {a b c : Sch} : SchStar a b → SchStep b c → SchStar a c

def SchReachable (s : Sch) : Prop := ∃ fixed, SchStar (Sch.boot fixed) s

end MISCIS
