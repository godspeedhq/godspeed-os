/-
  MISCIS/JoinAll.lean - the whole joined kernel, with each call's reply cap a capability of the capability model.

  `MISCIS/JoinReplyCap.lean` (`Sys3c`) ties the reply side's reply cap to the capability model by a ghost record of
  the slot it is in (`loc`), and so rules out two runs `Sys3` allows: a reply landing through ANY send capability
  for the caller's mailbox, and an ordinary send through a call's numbered cap reaching a queue (docs/limitations.md
  item 19 (a) and (d)). `Sys3c` sits beside `Sys3`, and the joins above it (interrupts, scheduling, memory, with
  their actors: `Sys6a`) are built on `Sys3`, so for them (a) and (d) stood.

  This file joins the two. A state is the whole joined kernel with actors (`Sys6`) and the ghost record. A step is
  either
  - `other`: a step of the whole kernel that leaves the kernel-with-reply-side alone (a pick, a scheduler step, one
    of memory's own steps, an interrupt delivered: anything outside capabilities, IPC and replies), the record kept;
  - `kern`: a step of `Sys3c` on the kernel-with-reply-side and the record, which the whole kernel makes as one or
    more of its own steps ending where `Sys3c`'s does (a `Call` is the capability model's transfer of the reply cap
    and then IPC's call, as `j3c_base_reachable` already splits it).

  So the kernel-with-reply-side moves only as `Sys3c` lets it, and every other part only as `Sys6a` does.
  `MISCIS/Proofs/JoinAll.lean` proves that every state reached is one `Sys6a` reaches and, with the record, one
  `Sys3c` reaches: every theorem of both holds of the whole.

  `kern` names the whole kernel's steps by a run, not one step: the states inside that run are `Sys6a`'s, not
  this model's, and nothing is claimed of them here. The kernel makes a `Call`'s transfer and its queueing under
  one lock (`do_call`), so no task sees between them.
-/
import MISCIS.JoinReplyCap
import MISCIS.JoinMemAct

namespace MISCIS

structure SysAll where
  w   : Sys6
  /-- GHOST, as `Sys3c.loc`: where each call's reply cap is. -/
  loc : Nat → Option (TaskId × Slot)

/-- The kernel with its reply side, and where the reply caps are: the `Sys3c` inside the whole. -/
def SysAll.rc (s : SysAll) : Sys3c := ⟨s.w.k5.k4.k3.k, s.w.k5.k4.k3.r, s.loc⟩

def SysAll.init (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) : SysAll :=
  ⟨Sys6.init kind arenaOf confined, fun _ => none⟩

inductive SysAllStep : SysAll → SysAll → Prop
  /-- A step of the whole kernel that leaves the kernel with its reply side as it was. -/
  | other {s : SysAll} {w' : Sys6} (h : Sys6aStep s.w w') (hk : w'.k5.k4.k3 = s.w.k5.k4.k3) :
      SysAllStep s ⟨w', s.loc⟩
  /-- A step of `Sys3c`, made by the whole kernel as a run of its steps that ends where `Sys3c`'s step does. -/
  | kern {s : SysAll} {w' : Sys6} {t : Sys3c} (hc : Sys3cStep s.rc t) (hw : Sys6aStar s.w w')
      (hk : w'.k5.k4.k3 = t.base) :
      SysAllStep s ⟨w', t.loc⟩

inductive SysAllStar : SysAll → SysAll → Prop
  | refl (s : SysAll) : SysAllStar s s
  | tail {a b c : SysAll} : SysAllStar a b → SysAllStep b c → SysAllStar a c

def SysAllReachable (s : SysAll) : Prop :=
  ∃ kind arenaOf confined, SysAllStar (SysAll.init kind arenaOf confined) s

end MISCIS
