/-
  MISCIS/JoinSchedAct.lean - a system call is made by the task a core is running.

  `MISCIS/JoinSched.lean` joins the scheduler to the rest by death only, and records what it does not tie
  (docs/limitations.md item 21): an IPC step is not required to be made by the task the scheduler has running on
  its core. This file ties that half. Every step of the joined kernel that a task makes itself - a system call - is
  tagged with that task, the ACTOR, and the joined step is allowed only while some core is on the actor.

  Which steps a task makes itself, read from where the kernel runs them (each in the caller's context, on the core
  executing it):
  - IPC: `send`/`try_send`, `send` into a full queue, `Call`, and the three receives - the caller (`handle_send`,
    `do_call`, `dequeue`);
  - the reply side: a reply landing (the replier's send on its reply cap), a reply cap moved to a worker (the
    holder's send), and a `Call` returning, giving up, or ending with `ReplyDead` (`call_dequeue` and `end_call` run
    in the caller after it is woken);
  - the interrupt table: `IrqUnmask`, by the route's owner.
  - the capability model: `DeriveCap`, `RemoveCap`, a ONCE send, `SendWithCap` and its drop, `AcquireSendCap`,
    `ResourceMint`, `ResourceRevoke` and `SpawnImage` - the caller (`MISCIS/StepAct.lean`, 2026-12-11).
  - a death: the task itself (a fault on its core, `Exit`), or the caller of `Kill`.
  Every other step names no actor: a refused call, the kernel's creation of the supervisor, a message the kernel
  makes, IPC's wake of an awaiting caller, an interrupt registered, delivered or missed.

  The tags are copies of the existing step relations with one more index; `MISCIS/Proofs/JoinSchedAct.lean` proves
  each tagged step is the untagged one, so this kernel reaches only states `MISCIS/JoinSched.lean` reaches.
-/
import MISCIS.JoinSched
import MISCIS.StepAct

namespace MISCIS
open Rights

/-- `SysStep`, with the task that makes it. -/
inductive SysAct : Sys → Sys → Option TaskId → Prop
  | life {s : Sys} {c' : State} {i' : Ipc} {o : Option TaskId} (h : StepAct s.c c' o) (hi : LifeStar s.i i')
      (hc : Coupled ⟨c', i'⟩) :
      SysAct s ⟨c', i'⟩ o
  | sendRoom {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      SysAct s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]), run := fun u => wakeRecv e (s.i.run u) }⟩
        (some t)
  | kernelSend {s : Sys} {e : ResId} {m : Msg} (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      SysAct s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]), run := fun u => wakeRecv e (s.i.run u) }⟩ none
  | sendFull {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hfull : (s.i.q e).length = QUEUE_DEPTH) :
      SysAct s ⟨s.c, { s.i with blk := upd s.i.blk t (some (e, m)), run := upd s.i.run t (.sending e),
                                 seq := upd s.i.seq t s.i.next, next := s.i.next + 1 }⟩ (some t)
  | call {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hroom : (s.i.q e).length < QUEUE_DEPTH) :
      SysAct s ⟨s.c, { s.i with q := upd s.i.q e (s.i.q e ++ [m]),
                                run := upd (fun u => wakeRecv e (s.i.run u)) t (.awaiting e) }⟩ (some t)
  | reply {s : Sys} {t : TaskId} {e : ResId} (ha : s.i.run t = .awaiting e) :
      SysAct s ⟨s.c, { s.i with run := upd s.i.run t .ready }⟩ none
  | recvEmpty {s : Sys} {t : TaskId} {e : ResId} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hl : s.i.live e = true) (hq : s.i.q e = []) :
      SysAct s ⟨s.c, { s.i with run := upd s.i.run t (.receiving e) }⟩ (some t)
  | recvNone {s : Sys} {t : TaskId} {e : ResId} {m : Msg} {rest : List Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hq : s.i.q e = m :: rest) (hnone : ∀ u, (s.i.blk u).map Prod.fst ≠ some e) :
      SysAct s ⟨s.c, { s.i with q := upd s.i.q e rest }⟩ (some t)
  | recvPromote {s : Sys} {t u : TaskId} {e : ResId} {m m' : Msg} {rest : List Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.c t k RECV cp) (he : cp.rid = e) (hg : s.i.gen e = cp.gen)
      (hr : s.i.run t = .ready) (hq : s.i.q e = m :: rest) (hb : s.i.blk u = some (e, m'))
      (hold : ∀ v m'', s.i.blk v = some (e, m'') → s.i.seq u ≤ s.i.seq v) :
      SysAct s ⟨s.c, { s.i with q := upd s.i.q e (rest ++ [m']), blk := upd s.i.blk u none,
                                run := upd s.i.run u .ready }⟩ (some t)

/-- `Sys3Step`, with the task that makes it. -/
inductive Sys3Act : Sys3 → Sys3 → Option TaskId → Prop
  | life {s : Sys3} {c' : State} {i' : Ipc} {r' : Rt} {o : Option TaskId} (h : StepAct s.k.c c' o)
      (hi : LifeStar s.k.i i')
      (hc : Coupled ⟨c', i'⟩) (hr : RtLifeStar s.r r') (hlive : r'.live = i'.live)
      (hframe : AwFrame s.k.i s.r i' r') :
      Sys3Act s ⟨⟨c', i'⟩, r'⟩ o
  | ipcOnly {s : Sys3} {k' : Sys} {o : Option TaskId} (h : SysAct s.k k' o) (hlive : k'.i.live = s.k.i.live)
      (haw : awaitingSet k'.i = awaitingSet s.k.i) :
      Sys3Act s ⟨k', s.r⟩ o
  | call {s : Sys3} {t u : TaskId} {mb e : ResId} {m : Msg} {k : Slot} {cp : Cap}
      (hv : Valid s.k.c t k SEND cp) (he : cp.rid = e) (hep : isEndpoint e) (hg : s.k.i.gen e = cp.gen)
      (hr : s.k.i.run t = .ready) (hl : s.k.i.live e = true) (hroom : (s.k.i.q e).length < QUEUE_DEPTH)
      (hra : s.r.await t = none) (hmb : s.r.own t = some mb) (hlm : s.r.live mb = true) (hu : s.r.own u = some e)
      (hle : s.r.live e = true) :
      Sys3Act s ⟨⟨s.k.c, { s.k.i with q := upd s.k.i.q e (s.k.i.q e ++ [m]),
                                      run := upd (fun x => wakeRecv e (s.k.i.run x)) t (.awaiting e) }⟩,
                 s.r.callAt t u mb e⟩ (some t)
  | land {s : Sys3} {n : Nat} {u : TaskId} {c : CallRec} {src : Option Inc} {k : Slot} {cp : Cap}
      (hv : Valid s.k.c u k SEND cp) (he : cp.rid = c.mbox)
      (hc : s.r.cap n = some u) (hr : s.r.await u = none) (hn : s.r.calls n = some c)
      (hs : TStamp s.r u src) (hm : s.r.live c.mbox = true)
      (haw : s.r.awaited c.mbox = some n) (hp : s.r.place c.mbox = none) :
      Sys3Act s ⟨s.k, s.r.landAt n c src⟩ (some u)
  | move {s : Sys3} {n : Nat} {u u' : TaskId} (hc : s.r.cap n = some u) (hr : s.r.await u = none) :
      Sys3Act s ⟨s.k, { s.r with cap := upd s.r.cap n (some u') }⟩ (some u)
  | ret {s : Sys3} {t : TaskId} {n : Nat} {c : CallRec} {m : RMsg}
      (ha : s.r.await t = some n) (hn : s.r.calls n = some c) (hm : s.r.live c.mbox = true)
      (hq : s.r.place c.mbox = some m) :
      Sys3Act s ⟨⟨s.k.c, if awaitingSet s.k.i t = none then s.k.i else s.k.i.readyAt t⟩, s.r.retAt t n c m⟩
        (some t)
  | timeout {s : Sys3} {t : TaskId} {n : Nat} {c : CallRec} {e : ResId}
      (hi : s.k.i.run t = .awaiting e) (ha : s.r.await t = some n) (hn : s.r.calls n = some c) :
      Sys3Act s ⟨⟨s.k.c, s.k.i.readyAt t⟩, s.r.timeoutAt t c⟩ (some t)
  | dead {s : Sys3} {t : TaskId} {n : Nat} {c : CallRec}
      (ha : s.r.await t = some n) (hn : s.r.calls n = some c)
      (hgone : ¬ s.r.alive c.tgt) (hq : s.r.place c.mbox = none) :
      Sys3Act s ⟨⟨s.k.c, if awaitingSet s.k.i t = none then s.k.i else s.k.i.readyAt t⟩, s.r.deadAt t c⟩ (some t)

/-- `Sys4Step`, with the task that makes it. -/
inductive Sys4Act : Sys4 → Sys4 → Option TaskId → Prop
  | quiet {s : Sys4} {k3' : Sys3} {o : Option TaskId} (h : Sys3Act s.k3 k3' o) (hl : k3'.k.i.live = s.k3.k.i.live) :
      Sys4Act s ⟨k3', s.q⟩ o
  | life {s : Sys4} {k3' : Sys3} {q' : Irq} {o : Option TaskId} (h : Sys3Act s.k3 k3' o) (hq : IrqLifeStar s.q q')
      (hr : RoutesLive k3'.k.i q') :
      Sys4Act s ⟨k3', q'⟩ o
  | register {s : Sys4} {v : Vec} {e : ResId} {t : TaskId} (ho : s.q.owner e = some t) (hlt : s.q.stage t = .live)
      (hle : s.k3.k.i.live e = true) (hct : (s.k3.k.c.tasks t).live = true)
      (hep : (s.k3.k.c.tasks t).ep = some e) :
      Sys4Act s ⟨s.k3, { s.q with route := upd s.q.route v (some e), masked := upd s.q.masked v false }⟩ none
  | deliver {s : Sys4} {v : Vec} {e : ResId} {m : Msg} (hr : s.q.route v = some e)
      (hl : s.k3.k.i.live e = true) (hroom : (s.k3.k.i.q e).length < IRQ_NOTIFY_RESERVE) :
      Sys4Act s ⟨⟨⟨s.k3.k.c, { s.k3.k.i with q := upd s.k3.k.i.q e (s.k3.k.i.q e ++ [m]),
                                               run := fun u => wakeRecv e (s.k3.k.i.run u) }⟩, s.k3.r⟩,
                 { s.q with masked := upd s.q.masked v true }⟩ none
  | miss {s : Sys4} {v : Vec} {e : ResId} (hr : s.q.route v = some e)
      (hfull : IRQ_NOTIFY_RESERVE ≤ (s.k3.k.i.q e).length) :
      Sys4Act s ⟨s.k3, { s.q with masked := upd s.q.masked v true }⟩ none
  | unmask {s : Sys4} {v : Vec} {e : ResId} {t : TaskId} (hr : s.q.route v = some e) (ho : s.q.owner e = some t)
      (hlt : s.q.stage t = .live ∨ s.q.stage t = .dying) :
      Sys4Act s ⟨s.k3, { s.q with masked := upd s.q.masked v false }⟩ (some t)

/-- Some core is on task `t`. -/
def OnCore (h : Sch) (t : TaskId) : Prop := ∃ c, h.cur c = some t

/-- `Sys5Step`, where a step with an actor needs a core on it. The index is the actor. -/
inductive Sys5aStep : Sys5 → Sys5 → Option TaskId → Prop
  | quiet {s : Sys5} {k4' : Sys4} {o : Option TaskId} (h : Sys4Act s.k4 k4' o)
      (hd : deadSet k4'.k3.k.i = deadSet s.k4.k3.k.i) (hrun : ∀ t, o = some t → OnCore s.h t) :
      Sys5aStep s ⟨k4', s.h⟩ o
  | life {s : Sys5} {k4' : Sys4} {h' : Sch} {o : Option TaskId} (h : Sys4Act s.k4 k4' o) (hs : SchLifeStar s.h h')
      (ha : DeadAgree k4'.k3.k.i h') (hrun : ∀ t, o = some t → OnCore s.h t) :
      Sys5aStep s ⟨k4', h'⟩ o
  | sched {s : Sys5} {h' : Sch} (hs : SchOwn s.h h') : Sys5aStep s ⟨s.k4, h'⟩ none

inductive Sys5aStar : Sys5 → Sys5 → Prop
  | refl (s : Sys5) : Sys5aStar s s
  | tail {a b c : Sys5} {o : Option TaskId} : Sys5aStar a b → Sys5aStep b c o → Sys5aStar a c

def Sys5aReachable (s : Sys5) : Prop := Sys5aStar Sys5.init s

end MISCIS
