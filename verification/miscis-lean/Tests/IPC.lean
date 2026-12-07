/-
  Tests/IPC.lean: the IPC theorems are about states that happen, and the invariant can tell a defect.

  1. Reachable, by real `IpcStep`s: endpoint 100 registered, two tasks spawned, sixteen messages sent so its queue
     is FULL, a seventeenth send blocking its sender, and a receive moving that sender's message into the queue
     and waking it. So `blocked_sender_not_orphaned` and `queue_bounded` are about states the kernel reaches, at
     the bound.
  2. The kernel before the `ReplyDead` amendment (2026-06-30) ended an endpoint and woke its blocked senders and
     receivers but not a caller awaiting its reply. Modelled as `killEpNoReply`, one step from a reachable state
     gives a state that breaks `IpcInv` - so the invariant is not trivially true; it rules out exactly the defect
     that amendment fixed.
  3. Two senders blocked on one endpoint, B before A: a receive serves B, A still waits, and from that state no
     step lets A leave its wait with success first (`no_overtaking`, applied to a reachable state).
-/
import MISCIS

namespace MISCIS.Tests.IPC
open MISCIS

def E : ResId := 100
def A : TaskId := ⟨0, by decide⟩
def B : TaskId := ⟨1, by decide⟩

theorem ab_ne : B ≠ A := by decide

/-- `s'` is `s` taken by one step, when the step's result is shown equal to the state named. -/
theorem step_to {s a b : Ipc} (h : IpcStep s a) (e : a = b) : IpcStep s b := e ▸ h

/-- Endpoint 100 alive with `n` messages queued; A and B ready; nothing blocked. -/
def base (n : Nat) : Ipc :=
  ⟨upd (fun _ => false) E true, upd (fun _ => []) E (List.replicate n 0), fun _ => none,
   upd (upd (fun _ => .dead) A .ready) B .ready, fun _ => 0, 0, upd (fun _ => 0) E 0⟩

theorem reach_base0 : IpcReachable (base 0) := by
  -- register 100
  have s1 : IpcStep Ipc.init
      ⟨upd (fun _ => false) E true, upd (fun _ => []) E [], fun _ => none, fun _ => .dead, fun _ => 0, 0, upd (fun _ => 0) E 0⟩ := by
    apply step_to (IpcStep.register (e := E) (g := 0) rfl)
    simp only [Ipc.init, Ipc.mk.injEq, true_and]
    refine ⟨?_, ?_, trivial⟩ <;> funext u <;> simp [dropOn]
  -- spawn A, then B
  have s2 := IpcStep.spawnTask (t := A)
    (s := ⟨upd (fun _ => false) E true, upd (fun _ => []) E [], fun _ => none, fun _ => .dead, fun _ => 0, 0, upd (fun _ => 0) E 0⟩) rfl
  have s3 := IpcStep.spawnTask (t := B)
    (s := ⟨upd (fun _ => false) E true, upd (fun _ => []) E [], fun _ => none, upd (fun _ => .dead) A .ready,
           fun _ => 0, 0, upd (fun _ => 0) E 0⟩)
    (by show upd (fun _ => Run.dead) A Run.ready B = Run.dead; rw [upd_other _ _ ab_ne])
  exact IpcStar.tail (IpcStar.tail (IpcStar.tail (IpcStar.refl _) s1) s2) s3

theorem base_q (n : Nat) : (base n).q E = List.replicate n 0 := by simp [base]

theorem base_run_ne_receiving (n : Nat) (u : TaskId) : (base n).run u ≠ .receiving E := by
  simp only [base, upd]; split
  · simp
  · split <;> simp

theorem send_step (n : Nat) (hn : n < QUEUE_DEPTH) : IpcStep (base n) (base (n + 1)) := by
  apply step_to (IpcStep.sendRoom (t := A) (e := E) (m := 0)
    (by simp [base, upd, ab_ne.symm]) (by simp [base]) (by rw [base_q]; simpa using hn))
  simp only [base, Ipc.mk.injEq, true_and]
  refine ⟨?_, ?_, trivial⟩
  · funext x; by_cases hx : x = E
    · subst hx; simp [List.replicate_succ']
    · simp [upd, hx]
  · funext u; exact wakeRecv_ne (base_run_ne_receiving n u)

theorem reach_base (n : Nat) (hn : n ≤ QUEUE_DEPTH) : IpcReachable (base n) := by
  induction n with
  | zero => exact reach_base0
  | succ k ih => exact IpcStar.tail (ih (by omega)) (send_step k (by omega))

/-- The queue at its bound, reached. -/
theorem full_reachable : IpcReachable (base 16) := reach_base 16 (Nat.le_refl _)

/-- B sends a seventeenth message, 7, and blocks. -/
def blocked : Ipc :=
  { base 16 with blk := upd (base 16).blk B (some (E, 7)), run := upd (base 16).run B (.sending E),
                 seq := upd (base 16).seq B (base 16).next, next := (base 16).next + 1 }

theorem blocked_reachable : IpcReachable blocked :=
  IpcStar.tail full_reachable
    (IpcStep.sendFull (t := B) (e := E) (m := 7) (by simp [base]) (by simp [base]) (by rw [base_q]; rfl))

/-- In a reachable state a task IS blocked sending - so `blocked_sender_not_orphaned` is not vacuous. -/
theorem someone_blocked : blocked.run B = .sending E := by simp [blocked]

/-- A receives: the oldest message leaves, B's 7 moves into the queue, B is woken. -/
def promoted : Ipc :=
  { blocked with q := upd blocked.q E (List.replicate 15 0 ++ [7]),
                 blk := upd blocked.blk B none, run := upd blocked.run B .ready }

theorem promoted_reachable : IpcReachable promoted :=
  IpcStar.tail blocked_reachable
    (IpcStep.recvPromote (t := A) (u := B) (m := 0) (m' := 7) (rest := List.replicate 15 0)
      (by simp [blocked, base, upd, ab_ne.symm]) (by simp [blocked, base]) (by simp [blocked, upd])
      (fun v m'' h => by
        by_cases hv : v = B
        · subst hv; exact Nat.le_refl _
        · simp [blocked, base, upd, hv] at h))

/-- B's message is the newest in the queue, and the queue is still at its bound. -/
theorem promoted_delivered : (promoted.q E).getLast? = some 7 ∧ (promoted.q E).length = 16 := by
  simp [promoted]

/-! ## 2. The kernel before `ReplyDead`: an awaiting caller is left asleep -/

/-- `kill_endpoint` as it was before 2026-06-30: blocked senders and receivers woken, a caller awaiting the dead
endpoint's reply NOT woken. -/
def killEpNoReply (s : Ipc) (e : ResId) : Ipc :=
  { s with
    live := upd s.live e false, q := upd s.q e [], blk := fun u => dropOn e (s.blk u),
    run := fun u => match s.run u with
      | .awaiting x => .awaiting x
      | r => wakeOn e r }

/-- A calls endpoint 100, from the reachable state with an empty queue. -/
def calling : Ipc :=
  { base 0 with q := upd (base 0).q E ((base 0).q E ++ [5]),
                run := upd (fun u => wakeRecv E ((base 0).run u)) A (.awaiting E) }

theorem calling_reachable : IpcReachable calling :=
  IpcStar.tail reach_base0
    (IpcStep.call (t := A) (e := E) (m := 5) (by simp [base, upd, ab_ne.symm]) (by simp [base])
      (by rw [base_q]; decide))

/-- The old kill leaves A awaiting a dead endpoint: `IpcInv` fails, so it is not true of every state. -/
theorem old_kill_breaks_inv : ¬ IpcInv (killEpNoReply calling E) := by
  intro h
  have := h.waitLive A E (by simp [killEpNoReply, calling, Run.ep])
  simp [killEpNoReply] at this

/-! ## 3. Two senders blocked: the older is served first -/

def C : TaskId := ⟨2, by decide⟩

/-- A sends 9 into the full queue too, and blocks after B. -/
def twoBlocked : Ipc :=
  { blocked with blk := upd blocked.blk A (some (E, 9)), run := upd blocked.run A (.sending E),
                 seq := upd blocked.seq A blocked.next, next := blocked.next + 1 }

theorem twoBlocked_reachable : IpcReachable twoBlocked :=
  IpcStar.tail blocked_reachable
    (IpcStep.sendFull (s := blocked) (t := A) (e := E) (m := 9) (by decide) (by decide) (by decide))

/-- B blocked first. -/
theorem b_first : twoBlocked.seq B < twoBlocked.seq A := by decide

/-- A third task, C, is spawned to receive. -/
def withC : Ipc := { twoBlocked with run := upd twoBlocked.run C .ready }

theorem withC_reachable : IpcReachable withC :=
  IpcStar.tail twoBlocked_reachable (IpcStep.spawnTask (s := twoBlocked) (t := C) (by decide))

/-- C receives: the oldest message leaves, B's 7 moves in and B is woken; A still waits. -/
def servedB : Ipc :=
  { withC with q := upd withC.q E (List.replicate 15 0 ++ [7]), blk := upd withC.blk B none,
               run := upd withC.run B .ready }

theorem servedB_reachable : IpcReachable servedB :=
  IpcStar.tail withC_reachable
    (IpcStep.recvPromote (s := withC) (t := C) (u := B) (m := 0) (m' := 7) (rest := List.replicate 15 0)
      (by decide) (by decide) (by decide)
      (fun v m'' h => by
        by_cases hvb : v = B
        · subst hvb; exact Nat.le_refl _
        · by_cases hva : v = A
          · subst hva; decide
          · simp [withC, twoBlocked, blocked, base, upd, hva, hvb] at h))

theorem servedB_facts : servedB.run B = .ready ∧ servedB.blk A = some (E, 9) := by decide

/-- And the rule bites in a reachable state: from `withC`, no step lets A leave its wait with success while B,
older, still waits. -/
theorem a_cannot_overtake (s' : Ipc) (h : IpcStep withC s') (hB : s'.blk B = some (E, 7))
    (hA : s'.blk A = none) : s'.run A ≠ .ready :=
  no_overtaking h (u := B) (v := A) (e := E) (mu := 7) (mv := 9) (by decide) (by decide) (by decide) hB hA

/-! ## 4. Promotion moves a message; it does not copy it -/

set_option maxRecDepth 8192 in
/-- B's message 7 is held in one place before the receive (B's record) and one place after (the queue). -/
theorem seven_once : placesOn blocked E 7 = 1 ∧ placesOn promoted E 7 = 1 := by decide

end MISCIS.Tests.IPC
