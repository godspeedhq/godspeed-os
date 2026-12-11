/-
  MISCIS/JoinMemAct.lean - all six responsibilities as one model, with each step's actor.

  `MISCIS/JoinMem.lean` joins memory to `Sys5`, the scheduling join without actors. This file joins it, the same way,
  to `MISCIS/JoinSchedAct.lean`'s tagged steps: a step a task makes needs a core on that task. Every other
  constructor is `Sys6Step`'s. `MISCIS/Proofs/JoinMemAct.lean` proves each step here is a step of `Sys6` (so every
  theorem of the whole joined kernel holds) and that its scheduling part is a run of the tagged join (so the actor
  theorems hold of the whole joined kernel too).
-/
import MISCIS.JoinMem
import MISCIS.JoinSchedAct

namespace MISCIS

inductive Sys6aStep : Sys6 → Sys6 → Prop
  | quiet {s : Sys6} {k5' : Sys5} {o : Option TaskId} (h : Sys5aStep s.k5 k5' o)
      (hd : deadSet k5'.k4.k3.k.i = deadSet s.k5.k4.k3.k.i)
      (hc : ∀ c t, k5'.h.cur c = some t → s.k5.h.cur c = some t) :
      Sys6aStep s ⟨k5', s.m⟩
  | life {s : Sys6} {k5' : Sys5} {m' : Mem} {o : Option TaskId} (h : Sys5aStep s.k5 k5' o)
      (hm : MemLifeStar s.m m') (ha : MemAgree k5'.k4.k3.k.i m') (hcv : Cover k5'.h m') :
      Sys6aStep s ⟨k5', m'⟩
  | pick {s : Sys6} {c : Core} {t : TaskId} (hv : s.k5.h.valid t = true) (hr : s.k5.h.st t = .ready)
      (hc : s.k5.h.core t = c) (hfree : s.k5.h.cur c = none) (hl : s.m.stage t = .live) :
      Sys6aStep s ⟨⟨s.k5.k4, { s.k5.h with st := upd s.k5.h.st t .running, cur := upd s.k5.h.cur c (some t) }⟩,
                  { s.m with running := upd s.m.running t true }⟩
  | mem {s : Sys6} {m' : Mem} (hm : MemOwn s.m m') : Sys6aStep s ⟨s.k5, m'⟩
  | leave {s : Sys6} {u : TaskId} (hgone : ∀ c, s.k5.h.cur c ≠ some u) :
      Sys6aStep s ⟨s.k5, { s.m with running := upd s.m.running u false }⟩

inductive Sys6aStar : Sys6 → Sys6 → Prop
  | refl (s : Sys6) : Sys6aStar s s
  | tail {a b c : Sys6} : Sys6aStar a b → Sys6aStep b c → Sys6aStar a c

def Sys6aReachable (s : Sys6) : Prop :=
  ∃ kind arenaOf confined, Sys6aStar (Sys6.init kind arenaOf confined) s

end MISCIS
