/-
  MISCIS/JoinMem.lean - memory isolation, run inside the joined kernel: all six responsibilities in one model.

  `MISCIS/Memory.lean` models frames, page tables as a relation, and reclamation on its own. This file puts it
  beside the joined kernel with its reply side, interrupt table and scheduler (`MISCIS/JoinSched.lean`):

  - A step that ends or begins a task's life brings memory's life steps with it (`MemLife`: a spawn, a kill, a
    reclaim), and must leave memory agreeing with IPC on which tasks are live (`MemAgree`).
  - A core picking a task is the scheduler's step and memory's `runOn` together.
  - Memory's own steps - a frame handed out, an arena or device window granted, a write, a DMA write - run beside
    the rest; and memory's `leave`, which is what lets a reclaim happen, is allowed only when the scheduler has no
    core on the task.
  - Any other joined step that brings no core onto a task, and changes no task's life, leaves memory alone.

  So a core the scheduler has on a task is one memory knows is running (`Cover`), and memory's reclaim, which needs
  a task no core is running or leaving, happens only when the scheduler has no core on it: CLAUDE.md 10.5's
  "reclamation waits for quiescence", across the join.

  SMP routing (4.3's sixth) is the routing table's core per endpoint and the IPI that wakes a core; discovery report
  7 reduces its obligations to the IPC and scheduling models, so it has no model of its own to join.
-/
import MISCIS.JoinSched
import MISCIS.Memory

namespace MISCIS

inductive MemLife : Mem → Mem → Prop
  | spawn {s : Mem} {u : TaskId} (k : Option Nat) (L : Nat) (he : s.stage u = .empty) :
      MemLife s { s with stage := upd s.stage u .live, cls := upd s.cls u k, used := upd s.used u 0,
                         limit := upd s.limit u L }
  | kill {s : Mem} {u : TaskId} (hl : s.stage u = .live) :
      MemLife s { s with stage := upd s.stage u .dead }
  | reclaim {s : Mem} {u : TaskId} (hd : s.stage u = .dead) (hr : s.running u = false) :
      MemLife s { s with free := fun f => if s.map u f ≠ none ∧ s.kind f = .ram then true else s.free f,
                         map := upd s.map u (fun _ => none), stage := upd s.stage u .empty,
                         cls := upd s.cls u none }

inductive MemLifeStar : Mem → Mem → Prop
  | refl (s : Mem) : MemLifeStar s s
  | tail {a b c : Mem} : MemLifeStar a b → MemLife b c → MemLifeStar a c

/-- Memory's steps that change no task's life and bring no core onto one. -/
inductive MemOwn : Mem → Mem → Prop
  | allocPage {s : Mem} {u : TaskId} {f : Fr} {p : Perm} (hl : s.stage u = .live) (hf : s.free f = true)
      (hwx : ¬ (p.w = true ∧ p.x = true)) :
      MemOwn s { s with free := upd s.free f false, zero := upd s.zero f true, map := s.setMap u f (some p) }
  | allocMem {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hf : s.free f = true)
      (hb : s.used u < s.limit u) :
      MemOwn s { s with free := upd s.free f false, zero := upd s.zero f true,
                         map := s.setMap u f (some ⟨true, false⟩), used := upd s.used u (s.used u + 1) }
  | grantArena {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dma)
      (hc : s.arenaOf f = s.cls u) (hcs : (s.cls u).isSome)
      (hno : ∀ v, v ≠ u → s.stage v = .live → s.cls v ≠ s.cls u) :
      MemOwn s { s with zero := upd s.zero f true, map := s.setMap u f (some ⟨true, false⟩) }
  | grantArenaHandover {s : Mem} {u v : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dma)
      (hc : s.arenaOf f = s.cls u) (hcs : (s.cls u).isSome)
      (hv : v ≠ u) (hvl : s.stage v = .live) (hvc : s.cls v = s.cls u) :
      MemOwn s { s with map := s.setMap u f (some ⟨true, false⟩) }
  | grantDev {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dev) :
      MemOwn s { s with map := s.setMap u f (some ⟨true, false⟩) }
  | write {s : Mem} {u : TaskId} {f : Fr} {p : Perm} (hl : s.stage u = .live) (hm : s.map u f = some p)
      (hw : p.w = true) :
      MemOwn s { s with zero := upd s.zero f false }
  | dmaWrite {s : Mem} {k : Nat} {f : Fr} (hh : ∃ u, s.stage u = .live ∧ s.cls u = some k)
      (hconf : s.confined k = true → s.arenaOf f = some k) :
      MemOwn s { s with zero := upd s.zero f false }

/-- Memory and IPC agree on which tasks are live: memory's `live` is IPC's not dead. -/
def MemAgree (i : Ipc) (m : Mem) : Prop := ∀ t, m.stage t = .live ↔ i.run t ≠ .dead

/-- A core the scheduler has on a task is one memory knows is running. -/
def Cover (h : Sch) (m : Mem) : Prop := ∀ c t, h.cur c = some t → m.running t = true

structure Sys6 where
  k5 : Sys5
  m  : Mem

def Sys6.init (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) : Sys6 :=
  ⟨Sys5.init, Mem.boot kind arenaOf confined⟩

inductive Sys6Step : Sys6 → Sys6 → Prop
  /-- A joined step that changes no task's life and brings no core onto a task: memory is left alone. -/
  | quiet {s : Sys6} {k5' : Sys5} (h : Sys5Step s.k5 k5')
      (hd : deadSet k5'.k4.k3.k.i = deadSet s.k5.k4.k3.k.i)
      (hc : ∀ c t, k5'.h.cur c = some t → s.k5.h.cur c = some t) :
      Sys6Step s ⟨k5', s.m⟩
  /-- A step that ends or begins a task's life, with memory's life steps, agreeing on who is live, and keeping
  every core the scheduler has on a task known to memory. -/
  | life {s : Sys6} {k5' : Sys5} {m' : Mem} (h : Sys5Step s.k5 k5') (hm : MemLifeStar s.m m')
      (ha : MemAgree k5'.k4.k3.k.i m') (hcv : Cover k5'.h m') :
      Sys6Step s ⟨k5', m'⟩
  /-- A core picks a task: the scheduler's step and memory's `runOn`, together. -/
  | pick {s : Sys6} {c : Core} {t : TaskId} (hv : s.k5.h.valid t = true) (hr : s.k5.h.st t = .ready)
      (hc : s.k5.h.core t = c) (hfree : s.k5.h.cur c = none) (hl : s.m.stage t = .live) :
      Sys6Step s ⟨⟨s.k5.k4, { s.k5.h with st := upd s.k5.h.st t .running, cur := upd s.k5.h.cur c (some t) }⟩,
                  { s.m with running := upd s.m.running t true }⟩
  /-- One of memory's own steps. -/
  | mem {s : Sys6} {m' : Mem} (hm : MemOwn s.m m') : Sys6Step s ⟨s.k5, m'⟩
  /-- Memory's `leave`: no core is running or leaving the task - only once the scheduler has no core on it. -/
  | leave {s : Sys6} {u : TaskId} (hgone : ∀ c, s.k5.h.cur c ≠ some u) :
      Sys6Step s ⟨s.k5, { s.m with running := upd s.m.running u false }⟩

inductive Sys6Star : Sys6 → Sys6 → Prop
  | refl (s : Sys6) : Sys6Star s s
  | tail {a b c : Sys6} : Sys6Star a b → Sys6Step b c → Sys6Star a c

/-- A state the whole joined kernel reaches from boot, on some machine. -/
def Sys6Reachable (s : Sys6) : Prop :=
  ∃ kind arenaOf confined, Sys6Star (Sys6.init kind arenaOf confined) s

end MISCIS
