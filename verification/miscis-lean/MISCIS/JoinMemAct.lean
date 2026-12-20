/-
  MISCIS/JoinMemAct.lean - all six responsibilities as one model, with each step's actor.

  `MISCIS/JoinMem.lean` joins memory to `Sys5`, the scheduling join without actors. This file joins it, the same way,
  to `MISCIS/JoinSchedAct.lean`'s tagged steps: a step a task makes needs a core on that task. Every other
  constructor is `Sys6Step`'s. `MISCIS/Proofs/JoinMemAct.lean` proves each step here is a step of `Sys6` (so every
  theorem of the whole joined kernel holds) and that its scheduling part is a run of the tagged join (so the actor
  theorems hold of the whole joined kernel too).

  Memory's own steps carry their actor too (`MemAct`, 2026-12-12): a task's `AllocMem` and its own stores are its
  own, made while a core is on it; a page loaded or a window granted at spawn is the kernel's (inside the spawner's
  `SpawnImage`, on a task that has not run), and a DMA write is a device's. `MISCIS/Proofs/JoinMemAct.lean` proves a
  task that writes or allocates is on its pinned core and memory holds it running.
-/
import MISCIS.JoinMem
import MISCIS.JoinSchedAct

namespace MISCIS

/-- `MemOwn`, with the task that makes each step: the task itself for `AllocMem` and a store, none for what the
kernel does at spawn (a page loaded, a DMA or device window granted) and for a device's DMA write. -/
inductive MemAct : Mem → Mem → Option TaskId → Prop
  | allocPage {s : Mem} {u : TaskId} {f : Fr} {p : Perm} (hl : s.stage u = .live) (hf : s.free f = true)
      (hwx : ¬ (p.w = true ∧ p.x = true)) :
      MemAct s { s with free := upd s.free f false, zero := upd s.zero f true, map := s.setMap u f (some p) } none
  | allocMem {s : Mem} {u : TaskId} {f : Fr} (hl : s.acts u) (hf : s.free f = true)
      (hb : s.used u < s.limit u) :
      MemAct s { s with free := upd s.free f false, zero := upd s.zero f true,
                         map := s.setMap u f (some ⟨true, false⟩), used := upd s.used u (s.used u + 1) } (some u)
  | grantArena {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dma)
      (hc : s.arenaOf f = s.cls u) (hcs : (s.cls u).isSome)
      (hno : ∀ v, v ≠ u → s.stage v = .live → s.cls v ≠ s.cls u) :
      MemAct s { s with zero := upd s.zero f true, map := s.setMap u f (some ⟨true, false⟩) } none
  | grantArenaHandover {s : Mem} {u v : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dma)
      (hc : s.arenaOf f = s.cls u) (hcs : (s.cls u).isSome)
      (hv : v ≠ u) (hvl : s.stage v = .live) (hvc : s.cls v = s.cls u) :
      MemAct s { s with map := s.setMap u f (some ⟨true, false⟩) } none
  | grantDev {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dev) :
      MemAct s { s with map := s.setMap u f (some ⟨true, false⟩) } none
  | write {s : Mem} {u : TaskId} {f : Fr} {p : Perm} (hl : s.acts u) (hm : s.map u f = some p)
      (hw : p.w = true) :
      MemAct s { s with zero := upd s.zero f false } (some u)
  | dmaWrite {s : Mem} {k : Nat} {f : Fr} (hh : ∃ u, s.stage u = .live ∧ s.cls u = some k)
      (hconf : s.confined k = true → s.arenaOf f = some k) :
      MemAct s { s with zero := upd s.zero f false } none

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
  /-- One of memory's own steps; one a task makes needs a core on that task. -/
  | mem {s : Sys6} {m' : Mem} {o : Option TaskId} (hm : MemAct s.m m' o) (hrun : ∀ t, o = some t → OnCore s.k5.h t) :
      Sys6aStep s ⟨s.k5, m'⟩
  | leave {s : Sys6} {u : TaskId} (hgone : ∀ c, s.k5.h.cur c ≠ some u) :
      Sys6aStep s ⟨s.k5, { s.m with running := upd s.m.running u false }⟩

inductive Sys6aStar : Sys6 → Sys6 → Prop
  | refl (s : Sys6) : Sys6aStar s s
  | tail {a b c : Sys6} : Sys6aStar a b → Sys6aStep b c → Sys6aStar a c

def Sys6aReachable (s : Sys6) : Prop :=
  ∃ kind arenaOf confined, Sys6aStar (Sys6.init kind arenaOf confined) s

end MISCIS
