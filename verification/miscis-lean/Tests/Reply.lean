/-
  Tests/Reply.lean: runs of the reply model, each a chain of real `RStep`s from boot.

  Three tasks: A (endpoint 10, generation 0) calls B (endpoint 20, generation 1); W (endpoint 30, generation 2)
  is a worker. Each run below is a sequence the kernel can perform; the comment on each says which.

  1. The reply wins over death (D6): B replies and then dies, and A's call still returns the reply.
  2. `ReplyDead` applies, and is final: B dies before replying, and nothing from it ever reaches A's mailbox.
  3. A late reply is taken as the answer to the NEXT call: A's `CallDeadline` times out, B replies late, A calls
     B again, and the second call returns the first call's reply.
  4. An ordinary message is taken as the answer: B sends A a message, A calls B, and the call returns that
     message before B has read the request.
  5. A worker's reply is never taken: B moves the reply cap to W (CLAUDE.md 8.2 allows it) and W replies; the
     answer sits in A's mailbox and no step can return it, because it is stamped with W's endpoint, not B's.

  1 and 2 show the theorems of MISCIS/Proofs/Reply.lean are about states the kernel reaches. 3, 4 and 5 show what
  those theorems do not claim, and why: the kernel matches a reply by who sent it, not by the cap it came on.
-/
import MISCIS

namespace MISCIS.Tests.Reply
open MISCIS

def A : TaskId := ⟨0, by decide⟩
def B : TaskId := ⟨1, by decide⟩
def W : TaskId := ⟨2, by decide⟩

/-! ## Each step's result, as a function, so a run can name its states -/

def spawnS (s : Rp) (t : TaskId) (e : ResId) : Rp :=
  { s with live := upd s.live e true, gen := upd s.gen e s.nextGen, nextGen := s.nextGen + 1,
           own := upd s.own t (some e), q := upd s.q e [] }

def killS (s : Rp) (t : TaskId) (e : ResId) : Rp :=
  { s with live := upd s.live e false, gen := upd s.gen e (s.gen e + 1), own := upd s.own t none,
           q := upd s.q e [], await := upd s.await t none,
           cap := fun n => if s.cap n = some t then none else s.cap n }

def sendS (s : Rp) (d : ResId) (src : Option Inc) : Rp :=
  { s with q := upd s.q d (s.q d ++ [⟨src, none⟩]) }

def callS (s : Rp) (t u : TaskId) (mb e : ResId) : Rp :=
  { s with q := upd s.q e (s.q e ++ [⟨some (mb, s.gen mb), none⟩]),
           calls := upd s.calls s.nextCall (some ⟨t, mb, (e, s.gen e)⟩),
           nextCall := s.nextCall + 1,
           cap := upd s.cap s.nextCall (some u),
           await := upd s.await t (some s.nextCall) }

def moveS (s : Rp) (n : Nat) (u' : TaskId) : Rp := { s with cap := upd s.cap n (some u') }

def replyS (s : Rp) (n : Nat) (c : CallRec) (src : Option Inc) : Rp :=
  { s with q := upd s.q c.mbox (s.q c.mbox ++ [⟨src, some n⟩]), cap := upd s.cap n none }

def timeoutS (s : Rp) (t : TaskId) : Rp := { s with await := upd s.await t none }

def retS (s : Rp) (t : TaskId) (n : Nat) (c : CallRec) (m : RMsg) (rest : List RMsg) : Rp :=
  { s with q := upd s.q c.mbox rest, await := upd s.await t none, last := upd s.last t (some (n, m)) }

/-- A's call to B, as the kernel records it: A, awaiting on its endpoint 10, called incarnation (20, 1). -/
def cAB : CallRec := ⟨A, 10, (20, 1)⟩

/-- B's stamp, and W's. -/
def stB : Option Inc := some (20, 1)
def stW : Option Inc := some (30, 2)

/-! ## Boot: A and B spawned -/

def r1 : Rp := spawnS Rp.init A 10
def r2 : Rp := spawnS r1 B 20

theorem reach_r2 : RReachable r2 :=
  RStar.tail (RStar.tail (RStar.refl _)
    (RStep.spawn (s := Rp.init) (t := A) (e := 10) (by decide) (by decide)))
    (RStep.spawn (s := r1) (t := B) (e := 20) (by decide) (by decide))

/-- A calls B: call 0, A awaiting incarnation (20, 1), B holding the reply cap. -/
def c3 : Rp := callS r2 A B 10 20

theorem reach_c3 : RReachable c3 :=
  RStar.tail reach_r2 (RStep.call (s := r2) (t := A) (u := B) (mb := 10) (e := 20)
    (by decide) (by decide) (by decide) (by decide) (by decide))

theorem stamp_B (s : Rp) (ho : s.own B = some 20) (hl : s.live 20 = true) (hg : s.gen 20 = 1) :
    Stamp s B stB := Or.inl ⟨20, ho, hl, by rw [hg]; rfl⟩

/-! ## 1. The reply wins over death (D6) -/

def d4 : Rp := replyS c3 0 cAB stB
def d5 : Rp := killS d4 B 20
def d6 : Rp := retS d5 A 0 cAB ⟨stB, some 0⟩ []

theorem reach_d6 : RReachable d6 :=
  RStar.tail (RStar.tail (RStar.tail reach_c3
    (RStep.reply (s := c3) (n := 0) (u := B) (c := cAB) (src := stB)
      (by decide) (by decide) (by decide) (stamp_B c3 (by decide) (by decide) (by decide)) (by decide)))
    (RStep.kill (s := d4) (t := B) (e := 20) (by decide) (by decide)))
    (RStep.ret (s := d5) (t := A) (n := 0) (c := cAB) (m := ⟨stB, some 0⟩) (rest := [])
      (by decide) (by decide) (by decide) (by decide))

/-- B is dead, and A's call returned B's reply to it. -/
theorem reply_wins_over_death : d6.live 20 = false ∧ d6.last A = some (0, ⟨stB, some 0⟩) := by decide

/-- `call_returns_called_incarnation` applies to a reachable return: it is not about an empty set of states. -/
example : ∃ c, d6.calls 0 = some c ∧ c.caller = A ∧ (⟨stB, some 0⟩ : RMsg).src = some c.tgt :=
  call_returns_called_incarnation reach_d6 (by decide)

/-! ## 2. `ReplyDead`, and it is final -/

def k4 : Rp := killS c3 B 20

theorem reach_k4 : RReachable k4 :=
  RStar.tail reach_c3 (RStep.kill (s := c3) (t := B) (e := 20) (by decide) (by decide))

theorem k4_gone : ¬ k4.alive (20, 1) := by unfold Rp.alive; decide

/-- The conditions for `ReplyDead` hold for A's call in a reachable state ... -/
theorem k4_replyDead : k4.await A = some 0 ∧ takeFrom (20, 1) (k4.q 10) = none := by decide

/-- ... and from then on, whatever the kernel does, nothing from B's dead incarnation reaches A's mailbox. -/
theorem k4_final (s : Rp) (h : RStar k4 s) : countFrom (20, 1) (s.q 10) = 0 :=
  replyDead_final (n := 0) (c := cAB) reach_k4 (by decide) k4_gone (by decide) h

/-! ## 3. A late reply is returned by the NEXT call -/

/-- A's `CallDeadline` passes; B still holds the reply cap ... -/
def l4 : Rp := timeoutS c3 A
/-- ... and replies, late. -/
def l5 : Rp := replyS l4 0 cAB stB
/-- A calls B again: call 1, to the same incarnation. -/
def l6 : Rp := callS l5 A B 10 20
/-- The call returns the oldest message stamped (20, 1): the reply to call 0. -/
def l7 : Rp := retS l6 A 1 cAB ⟨stB, some 0⟩ []

theorem reach_l7 : RReachable l7 :=
  RStar.tail (RStar.tail (RStar.tail (RStar.tail reach_c3
    (RStep.timeout (s := c3) (t := A) (n := 0) (by decide)))
    (RStep.reply (s := l4) (n := 0) (u := B) (c := cAB) (src := stB)
      (by decide) (by decide) (by decide) (stamp_B l4 (by decide) (by decide) (by decide)) (by decide)))
    (RStep.call (s := l5) (t := A) (u := B) (mb := 10) (e := 20)
      (by decide) (by decide) (by decide) (by decide) (by decide)))
    (RStep.ret (s := l6) (t := A) (n := 1) (c := cAB) (m := ⟨stB, some 0⟩) (rest := [])
      (by decide) (by decide) (by decide) (by decide))

/-- Call 1 returned, and what it was given answers call 0. -/
theorem late_reply_returned : l7.last A = some (1, ⟨stB, some 0⟩) := by decide

/-! ## 4. An ordinary message is returned as the answer -/

/-- B sends A an ordinary message ... -/
def n3 : Rp := sendS r2 10 stB
/-- ... A calls B ... -/
def n4 : Rp := callS n3 A B 10 20
/-- ... and the call returns B's ordinary message, while B's copy of the request is still unread. -/
def n5 : Rp := retS n4 A 0 cAB ⟨stB, none⟩ []

theorem reach_n5 : RReachable n5 :=
  RStar.tail (RStar.tail (RStar.tail reach_r2
    (RStep.send (s := r2) (u := B) (d := 10) (src := stB)
      (by decide) (stamp_B r2 (by decide) (by decide) (by decide)) (by decide)))
    (RStep.call (s := n3) (t := A) (u := B) (mb := 10) (e := 20)
      (by decide) (by decide) (by decide) (by decide) (by decide)))
    (RStep.ret (s := n4) (t := A) (n := 0) (c := cAB) (m := ⟨stB, none⟩) (rest := [])
      (by decide) (by decide) (by decide) (by decide))

/-- Call 0 returned a message that answers no call, and A's request still waits in B's queue. -/
theorem notice_returned : n5.last A = some (0, ⟨stB, none⟩) ∧ n5.q 20 = [⟨some (10, 0), none⟩] := by
  decide

/-! ## 5. A worker's reply is never returned -/

def w3 : Rp := spawnS r2 W 30
def w4 : Rp := callS w3 A B 10 20
/-- B hands the request's reply cap to its worker W ... -/
def w5 : Rp := moveS w4 0 W
/-- ... and W replies on it. -/
def w6 : Rp := replyS w5 0 cAB stW

theorem reach_w6 : RReachable w6 :=
  RStar.tail (RStar.tail (RStar.tail (RStar.tail reach_r2
    (RStep.spawn (s := r2) (t := W) (e := 30) (by decide) (by decide)))
    (RStep.call (s := w3) (t := A) (u := B) (mb := 10) (e := 20)
      (by decide) (by decide) (by decide) (by decide) (by decide)))
    (RStep.move (s := w4) (n := 0) (u := B) (u' := W) (by decide) (by decide)))
    (RStep.reply (s := w5) (n := 0) (u := W) (c := cAB) (src := stW)
      (by decide) (by decide) (by decide) (Or.inl ⟨30, by decide, by decide, by decide⟩) (by decide))

/-- The answer to A's call is in A's mailbox, A is still awaiting it, and B is alive, so `ReplyDead` cannot
answer either. -/
theorem worker_answer_waiting :
    w6.q 10 = [⟨stW, some 0⟩] ∧ w6.await A = some 0 ∧ w6.alive (20, 1) := by
  unfold Rp.alive; decide

/-- No step from here returns anything to A: every step leaves what A's last call returned as it was. A waits
until its deadline, or until B dies - and then it is told `ReplyDead` with its answer in its mailbox. -/
theorem worker_reply_never_returned (s' : Rp) (h : RStep w6 s') : s'.last A = w6.last A := by
  cases h with
  | @ret t n c m rest ha hn hm hq =>
    show upd w6.last t (some (n, m)) A = w6.last A
    by_cases ht : A = t
    · subst ht
      have h0 : w6.await A = some 0 := by decide
      rw [h0] at ha; cases ha
      have h1 : w6.calls 0 = some cAB := by decide
      rw [h1] at hn; cases hn
      have h2 : takeFrom cAB.tgt (w6.q cAB.mbox) = none := by decide
      rw [h2] at hq; cases hq
    · exact upd_other _ _ ht
  | _ => rfl

end MISCIS.Tests.Reply
