/-
  MISCIS/JoinHandshake.lean - the interleaved kill-and-claim handshake, seen by the scheduler model.

  `MISCIS/Handshake.lean` steps the switch-in and the kill path one memory access at a time; the scheduler model
  (`MISCIS/Sched.lean`) claims a task for a core in one step (assumption A20) and releases a slot in one step once
  no core is on it. Nothing tied the two (docs/limitations.md item 23).

  Here each handshake state is read as a scheduler state, `H.sch`: tasks `p` and `n` are slots `tP` and `tN`,
  pinned to core 0; a slot is in use until the killer frees it; CORE_CURRENT of core 0 is the task the core is
  claimed to be running, which is `n` from the re-read that confirms the claim (`pass`) on, and `p` before it; a
  task the scheduler thinks Running but no core is on is Ready. `MISCIS/Proofs/JoinHandshake.lean` proves that
  every interleaving the kernel's code allows reads as a run of the scheduler model: the claim is its `pick`, at
  the re-read; the killer's store of Dead is its `kill` and `tidy`; its free is its `release`, whose guard (no core
  on the slot) holds there. So every handshake state reads as a scheduler state reachable from boot.

  The scheduler model has one CORE_CURRENT per core and no CORE_LEAVING, so it cannot see the core still on `p`'s
  stack after the re-read: a release of `p` there is a scheduler step the handshake never takes. That window is
  what `handshake_safe` covers, and why the handshake model stays beside the scheduler's instead of inside it.
-/
import MISCIS.Handshake

namespace MISCIS.Handshake
open MISCIS (TS Sch SchStep SchStar Core TaskId upd)

def tP : TaskId := ⟨1, by decide⟩
def tN : TaskId := ⟨2, by decide⟩

def tid : Tk → TaskId
  | .p => tP
  | .n => tN

/-- The task the scheduler model has core 0 on: `n` once the re-read has confirmed the claim, `p` before. -/
def curA (c : CPc) : Option Tk := if usesN c = true then some .n else if usesP c = true then some .p else none

/-- The killer has freed `x`. -/
def H.gone (h : H) (x : Tk) : Bool := decide (h.victim = x ∧ h.kpc = .freed)

/-- The killer of `x` is past its store, so the kill path has tidied `x`. -/
def H.tidy (h : H) (x : Tk) : Bool := decide (h.victim = x ∧ h.kpc ≠ .ready)

/-- `x`'s state as the scheduler sees it: Running with no core on it is Ready. -/
def H.stA (h : H) (x : Tk) : TS := if h.st x = .running ∧ curA h.cpc ≠ some x then .ready else h.st x

/-- The handshake state, read as a scheduler state. -/
def H.sch (h : H) : Sch :=
  { Sch.boot true with
    valid  := fun t => if t = tP then !h.gone .p else if t = tN then !h.gone .n else false
    st     := fun t => if t = tP then h.stA .p else if t = tN then h.stA .n else .dead
    cur    := fun c => if c = 0 then (curA h.cpc).map tid else none
    tidied := fun t => if t = tP then h.tidy .p else if t = tN then h.tidy .n else false }

end MISCIS.Handshake
