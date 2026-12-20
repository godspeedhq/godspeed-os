/-
  Tests/ReplyTag.lean: runs of the repaired reply model (`MISCIS/ReplyTag.lean`), each a chain of real `TStep`s from
  boot. The same three tasks as `Tests/Reply.lean`: A (endpoint 10, generation 0) calls B (endpoint 20, generation
  1); W (endpoint 30, generation 2) is a worker.

  Each run is one that went wrong on the old kernel (`Tests/Reply.lean` 3, 4 and 5), now going right:

  1. A worker's reply is taken: B moves the reply cap to W, W answers, and A's call returns W's answer.
  2. A late reply answers nothing: A's `CallDeadline` gives up, A calls B again, and B's late answer to the first
     call has no place to go; the second call returns the second answer.
  3. A notice from the server is not the answer: B sends A an ordinary message, and A's call cannot return it.

  Each shows `tcall_returns_its_reply` is about states the kernel reaches.
-/
import MISCIS

namespace MISCIS.Tests.ReplyTag
open MISCIS

def A : TaskId := ⟨0, by decide⟩
def B : TaskId := ⟨1, by decide⟩
def W : TaskId := ⟨2, by decide⟩

def spawnS (s : Rt) (t : TaskId) (e : ResId) : Rt :=
  { s with live := upd s.live e true, gen := upd s.gen e s.nextGen, nextGen := s.nextGen + 1,
           own := upd s.own t (some e), q := upd s.q e [],
           awaited := upd s.awaited e none, place := upd s.place e none }

def sendS (s : Rt) (d : ResId) (src : Option Inc) : Rt :=
  { s with q := upd s.q d (s.q d ++ [⟨src, none⟩]) }

def callS (s : Rt) (t u : TaskId) (mb e : ResId) : Rt :=
  { s with q := upd s.q e (s.q e ++ [⟨some (mb, s.gen mb), none⟩]),
           calls := upd s.calls s.nextCall (some ⟨t, mb, (e, s.gen e)⟩),
           nextCall := s.nextCall + 1,
           cap := upd s.cap s.nextCall (some u),
           await := upd s.await t (some s.nextCall),
           awaited := upd s.awaited mb (some s.nextCall),
           place := upd s.place mb none }

def moveS (s : Rt) (n : Nat) (u' : TaskId) : Rt := { s with cap := upd s.cap n (some u') }

def replyS (s : Rt) (n : Nat) (c : CallRec) (src : Option Inc) : Rt :=
  { s with place := upd s.place c.mbox (some ⟨src, some n⟩), cap := upd s.cap n none }

def timeoutS (s : Rt) (t : TaskId) (c : CallRec) : Rt :=
  { s with await := upd s.await t none, awaited := upd s.awaited c.mbox none,
           place := upd s.place c.mbox none }

def retS (s : Rt) (t : TaskId) (n : Nat) (c : CallRec) (m : RMsg) : Rt :=
  { s with place := upd s.place c.mbox none, await := upd s.await t none,
           awaited := upd s.awaited c.mbox none, last := upd s.last t (some (n, m)) }

def cAB : CallRec := ⟨A, 10, (20, 1)⟩
def stB : Option Inc := some (20, 1)
def stW : Option Inc := some (30, 2)

theorem stamp_B (s : Rt) (ho : s.own B = some 20) (hl : s.live 20 = true) (hg : s.gen 20 = 1) :
    TStamp s B stB := Or.inl ⟨20, ho, hl, by rw [hg]; rfl⟩

theorem stamp_W (s : Rt) (ho : s.own W = some 30) (hl : s.live 30 = true) (hg : s.gen 30 = 2) :
    TStamp s W stW := Or.inl ⟨30, ho, hl, by rw [hg]; rfl⟩

/-! ## Boot: A, B and W spawned; A calls B (call 0) -/

def r1 : Rt := spawnS Rt.init A 10
def r2 : Rt := spawnS r1 B 20
def r3 : Rt := spawnS r2 W 30
def c4 : Rt := callS r3 A B 10 20

theorem reach_c4 : TReachable c4 :=
  TStar.tail (TStar.tail (TStar.tail (TStar.tail (TStar.refl _)
    (TStep.spawn (s := Rt.init) (t := A) (e := 10) (by decide) (by decide)))
    (TStep.spawn (s := r1) (t := B) (e := 20) (by decide) (by decide)))
    (TStep.spawn (s := r2) (t := W) (e := 30) (by decide) (by decide)))
    (TStep.call (s := r3) (t := A) (u := B) (mb := 10) (e := 20)
      (by decide) (by decide) (by decide) (by decide) (by decide))

/-! ## 1. A worker's reply is taken -/

def w5 : Rt := moveS c4 0 W
def w6 : Rt := replyS w5 0 cAB stW
def w7 : Rt := retS w6 A 0 cAB ⟨stW, some 0⟩

theorem reach_w7 : TReachable w7 :=
  TStar.tail (TStar.tail (TStar.tail reach_c4
    (TStep.move (s := c4) (n := 0) (u := B) (u' := W) (by decide) (by decide)))
    (TStep.reply (s := w5) (n := 0) (u := W) (c := cAB) (src := stW)
      (by decide) (by decide) (by decide) (stamp_W w5 (by decide) (by decide) (by decide)) (by decide)
      (by decide) (by decide)))
    (TStep.ret (s := w6) (t := A) (n := 0) (c := cAB) (m := ⟨stW, some 0⟩)
      (by decide) (by decide) (by decide) (by decide))

/-- A's call returned W's answer: stamped by W, not by B, and the reply to call 0. -/
theorem worker_reply_taken : w7.last A = some (0, ⟨stW, some 0⟩) := by decide

example : (⟨stW, some 0⟩ : RMsg).ans = some 0 := tcall_returns_its_reply reach_w7 worker_reply_taken

/-! ## 2. A late reply answers nothing -/

/-- A's `CallDeadline` gives up on call 0; B still holds call 0's reply cap. -/
def l5 : Rt := timeoutS c4 A cAB
/-- A calls B again: call 1. -/
def l6 : Rt := callS l5 A B 10 20

theorem reach_l6 : TReachable l6 :=
  TStar.tail (TStar.tail reach_c4
    (TStep.timeout (s := c4) (t := A) (n := 0) (c := cAB) (by decide) (by decide)))
    (TStep.call (s := l5) (t := A) (u := B) (mb := 10) (e := 20)
      (by decide) (by decide) (by decide) (by decide) (by decide))

/-- B still holds call 0's cap, but A's mailbox awaits call 1, so call 0's reply has no place: the kernel refuses
it, and it is no step. -/
theorem late_reply_has_no_place : l6.cap 0 = some B ∧ l6.awaited 10 = some 1 := by decide

def l7 : Rt := replyS l6 1 ⟨A, 10, (20, 1)⟩ stB
def l8 : Rt := retS l7 A 1 ⟨A, 10, (20, 1)⟩ ⟨stB, some 1⟩

theorem reach_l8 : TReachable l8 :=
  TStar.tail (TStar.tail reach_l6
    (TStep.reply (s := l6) (n := 1) (u := B) (c := ⟨A, 10, (20, 1)⟩) (src := stB)
      (by decide) (by decide) (by decide) (stamp_B l6 (by decide) (by decide) (by decide)) (by decide)
      (by decide) (by decide)))
    (TStep.ret (s := l7) (t := A) (n := 1) (c := ⟨A, 10, (20, 1)⟩) (m := ⟨stB, some 1⟩)
      (by decide) (by decide) (by decide) (by decide))

/-- The second call returned the answer to the second call. -/
theorem second_call_gets_second_answer : l8.last A = some (1, ⟨stB, some 1⟩) := by decide

/-! ## 3. A notice from the server is not the answer -/

/-- B sends A an ordinary message while A's call 0 waits. -/
def n5 : Rt := sendS c4 10 stB

theorem reach_n5 : TReachable n5 :=
  TStar.tail reach_c4
    (TStep.send (s := c4) (u := B) (d := 10) (src := stB) (by decide) (stamp_B c4 (by decide) (by decide) (by decide))
      (by decide))

/-- The notice is queued, the place is empty, so `ret` - which reads only the place - cannot return it. -/
theorem notice_not_taken : n5.q 10 = [⟨stB, none⟩] ∧ n5.place 10 = none := by decide

end MISCIS.Tests.ReplyTag
