/-
  MISCIS/JoinSched.lean - scheduling, run inside the joined kernel.

  `MISCIS/Sched.lean` models the scheduler's per-slot arrays on their own: which slots are in use, each task's
  state, which core runs what, and the per-life records a slot must not carry into its next life. This file puts it
  beside the joined kernel with its reply side and interrupt table (`MISCIS/JoinIrq.lean`), for the kernel after
  the D37 change (`fixed`):

  - A step that brings a task to life or ends one - IPC's run state changing to or from dead - brings the
    scheduler's life steps with it (`SchLife`: a slot reserved and committed, or aborted; a task killed, tidied,
    left by its core, released), and must leave IPC and the scheduler agreeing on which tasks are dead (`DeadAgree`).
  - Any other joined step leaves the scheduler alone.
  - The scheduler's own steps - a core picking a task, the quantum ending, a task blocking or woken, a running
    task writing its own per-slot records, a capability left pending - run beside the rest, changing nothing else.

  Not tied, recorded in docs/limitations.md: IPC's blocked states and the scheduler's `blocked` are not matched one
  for one (an IPC step is not required to be made by a task the scheduler has running), so the agreement is on
  death, which is what slot reuse turns on. `MISCIS/JoinSchedAct.lean` adds the second half beside this one: a
  step a task makes needs a core on that task.
-/
import MISCIS.JoinIrq
import MISCIS.Sched

namespace MISCIS

inductive SchLife : Sch → Sch → Prop
  | reserve {s : Sch} {t : TaskId} (c : Core) (hv : s.valid t = false) :
      SchLife s { s with valid := upd s.valid t true, fresh := upd s.fresh t true, core := upd s.core t c,
                         st := upd s.st t .dead, wakeP := upd s.wakeP t false, deadline := upd s.deadline t 0,
                         badge := upd s.badge t 0, pend := upd s.pend t 0,
                         callAw := if s.fixed then upd s.callAw t 0 else s.callAw,
                         blkRec := if s.fixed then upd s.blkRec t false else s.blkRec }
  | commit {s : Sch} {t : TaskId} (hv : s.valid t = true) (hf : s.fresh t = true) :
      SchLife s { s with fresh := upd s.fresh t false, st := upd s.st t .ready, tidied := upd s.tidied t false }
  | abort {s : Sch} {t : TaskId} (hv : s.valid t = true) (hf : s.fresh t = true) :
      SchLife s { s with valid := upd s.valid t false, fresh := upd s.fresh t false }
  | kill {s : Sch} {t : TaskId} (hv : s.valid t = true) (hnd : s.st t ≠ .dead) (hf : s.fresh t = false) :
      SchLife s { s with st := upd s.st t .dead, tidied := upd s.tidied t false }
  | tidy {s : Sch} {t : TaskId} (hv : s.valid t = true) (hd : s.st t = .dead) (hf : s.fresh t = false) :
      SchLife s { s with callAw := upd s.callAw t 0, blkRec := upd s.blkRec t false, tidied := upd s.tidied t true }
  | leave {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (hd : s.st t = .dead) :
      SchLife s { s with cur := upd s.cur c none }
  | release {s : Sch} {t : TaskId} (hv : s.valid t = true) (hd : s.st t = .dead) (hf : s.fresh t = false)
      (ht : s.tidied t = true) (hgone : ∀ c, s.cur c ≠ some t) :
      SchLife s { s with valid := upd s.valid t false }

inductive SchLifeStar : Sch → Sch → Prop
  | refl (s : Sch) : SchLifeStar s s
  | tail {a b c : Sch} : SchLifeStar a b → SchLife b c → SchLifeStar a c

/-- The scheduler's own steps, which change no task's life: they never make a task dead or not dead. -/
inductive SchOwn : Sch → Sch → Prop
  | pick {s : Sch} {c : Core} {t : TaskId} (hv : s.valid t = true) (hr : s.st t = .ready) (hc : s.core t = c)
      (hfree : s.cur c = none) :
      SchOwn s { s with st := upd s.st t .running, cur := upd s.cur c (some t) }
  | preempt {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (hr : s.st t = .running) :
      SchOwn s { s with st := upd s.st t .ready, cur := upd s.cur c none }
  | block {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (hr : s.st t = .running) :
      SchOwn s { s with st := upd s.st t .blocked, cur := upd s.cur c none }
  | wake {s : Sch} {t : TaskId} (hv : s.valid t = true) (hb : s.st t = .blocked) :
      SchOwn s { s with st := upd s.st t .ready, wakeP := upd s.wakeP t true }
  | own {s : Sch} {c : Core} {t : TaskId} (hcur : s.cur c = some t) (d b a : Nat) (r : Bool) :
      SchOwn s { s with deadline := upd s.deadline t d, badge := upd s.badge t b, callAw := upd s.callAw t a,
                         blkRec := upd s.blkRec t r }
  | deliver {s : Sch} {t : TaskId} (hv : s.valid t = true) :
      SchOwn s { s with pend := upd s.pend t (s.pend t + 1), wakeP := upd s.wakeP t true }

/-- IPC and the scheduler agree on which tasks are dead. -/
def DeadAgree (i : Ipc) (h : Sch) : Prop := ∀ t, i.run t = .dead ↔ h.st t = .dead

structure Sys5 where
  k4 : Sys4
  h  : Sch

def Sys5.init : Sys5 := ⟨Sys4.init, Sch.boot true⟩

/-- Which tasks IPC holds dead. -/
def deadSet (i : Ipc) (t : TaskId) : Bool := decide (i.run t = .dead)

inductive Sys5Step : Sys5 → Sys5 → Prop
  /-- A joined step that ends no task and brings none to life: the scheduler is left alone. -/
  | quiet {s : Sys5} {k4' : Sys4} (h : Sys4Step s.k4 k4') (hd : deadSet k4'.k3.k.i = deadSet s.k4.k3.k.i) :
      Sys5Step s ⟨k4', s.h⟩
  /-- A step that ends or begins a task's life, with the scheduler's life steps, agreeing on who is dead. -/
  | life {s : Sys5} {k4' : Sys4} {h' : Sch} (h : Sys4Step s.k4 k4') (hs : SchLifeStar s.h h')
      (ha : DeadAgree k4'.k3.k.i h') :
      Sys5Step s ⟨k4', h'⟩
  /-- One of the scheduler's own steps. -/
  | sched {s : Sys5} {h' : Sch} (hs : SchOwn s.h h') : Sys5Step s ⟨s.k4, h'⟩

inductive Sys5Star : Sys5 → Sys5 → Prop
  | refl (s : Sys5) : Sys5Star s s
  | tail {a b c : Sys5} : Sys5Star a b → Sys5Step b c → Sys5Star a c

def Sys5Reachable (s : Sys5) : Prop := Sys5Star Sys5.init s

end MISCIS
