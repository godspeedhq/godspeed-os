/-
  MISCIS/JoinBlock.lean - IPC's waits tied to the scheduler's `blocked`: no wakeup is lost.

  IPC holds a task waiting (`sending`, `receiving`, `awaiting`); the scheduler holds it `blocked`. The two are
  separate models joined by death and by who runs (docs/limitations.md item 21), and nothing tied a wait to a
  block: in the whole joined kernel (`Sys6a`) IPC may let a blocked receiver go (a message arrives) while the
  scheduler leaves it blocked, which is a lost wakeup.

  The kernel's tie is not "waiting if and only if blocked". A receiver registers its wait and only then blocks, and
  may be preempted between the two (`TASK_WAKE_PENDING`, `block_and_reschedule`); a receiver may be woken with no
  message and loops to look again; and a task blocks for reasons IPC does not know (a sleep, `Park`). What the
  kernel does hold is this: whenever IPC releases a task, it wakes it (`wake_by_slot` on every release path), and a
  receiver whose wake came before its block does not block. So:

  - a GHOST records, when a task blocks, whether IPC then held it waiting (`why`): a block on IPC, or another one;
  - a step is one step of the whole kernel with actors, then any number of the scheduler's wakes (`WakeStar`), and
    of a task IPC releases (waiting before, not after) that the scheduler held blocked on IPC, the scheduler must
    not hold it blocked after.

  `MISCIS/Proofs/JoinBlock.lean` proves that every state reached is one `Sys6a` reaches, and that the scheduler
  never holds a task blocked on IPC that IPC does not hold waiting. Spurious wakes stay allowed (the scheduler's
  `wake` is a step at any time), as in the kernel.
-/
import MISCIS.JoinMemAct

namespace MISCIS

/-- IPC holds the task waiting on an endpoint. -/
def Run.waits (r : Run) : Bool := r.ep.isSome

/-- IPC, in the whole kernel. -/
abbrev Sys6.ipc (w : Sys6) : Ipc := w.k5.k4.k3.k.i

/-- The scheduler's wake of `t`, as a step of the whole kernel: a scheduler step, nothing else moves. -/
def Sys6.wake (w : Sys6) (t : TaskId) : Sys6 :=
  ⟨⟨w.k5.k4, { w.k5.h with st := upd w.k5.h.st t .ready, wakeP := upd w.k5.h.wakeP t true }⟩, w.m⟩

/-- Any number of the scheduler's wakes. -/
inductive WakeStar : Sys6 → Sys6 → Prop
  | refl (w : Sys6) : WakeStar w w
  | tail {a b : Sys6} {t : TaskId} (h : WakeStar a b) (hv : b.k5.h.valid t = true) (hb : b.k5.h.st t = .blocked) :
      WakeStar a (b.wake t)

structure SysB where
  w   : Sys6
  /-- GHOST: when the task last blocked, IPC held it waiting. -/
  why : TaskId → Bool

def SysB.init (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) : SysB :=
  ⟨Sys6.init kind arenaOf confined, fun _ => false⟩

/-- IPC lets `t` go between two states: waiting in the first, not in the second. -/
def Released (i i' : Ipc) (t : TaskId) : Prop := (i.run t).waits = true ∧ (i'.run t).waits = false

/-- The reason recorded for each task after a step from `w` to `w'`: for a task that became blocked, whether IPC
holds it waiting; for any other, the reason it had. -/
def SysB.whyAfter (s : SysB) (w' : Sys6) (t : TaskId) : Bool :=
  if s.w.k5.h.st t ≠ .blocked ∧ w'.k5.h.st t = .blocked then (w'.ipc.run t).waits else s.why t

inductive SysBStep : SysB → SysB → Prop
  | step {s : SysB} {w1 w' : Sys6} (h : Sys6aStep s.w w1) (hw : WakeStar w1 w')
      (hwake : ∀ t, Released s.w.ipc w'.ipc t → s.w.k5.h.st t = .blocked → s.why t = true →
        w'.k5.h.st t ≠ .blocked) :
      SysBStep s ⟨w', s.whyAfter w'⟩

inductive SysBStar : SysB → SysB → Prop
  | refl (s : SysB) : SysBStar s s
  | tail {a b c : SysB} : SysBStar a b → SysBStep b c → SysBStar a c

def SysBReachable (s : SysB) : Prop :=
  ∃ kind arenaOf confined, SysBStar (SysB.init kind arenaOf confined) s

end MISCIS
