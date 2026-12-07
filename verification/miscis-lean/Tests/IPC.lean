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
   upd (upd (fun _ => .dead) A .ready) B .ready⟩

theorem reach_base0 : IpcReachable (base 0) := by
  -- register 100
  have s1 : IpcStep Ipc.init ⟨upd (fun _ => false) E true, upd (fun _ => []) E [], fun _ => none, fun _ => .dead⟩ := by
    apply step_to (IpcStep.register (e := E) rfl)
    simp only [Ipc.init, Ipc.mk.injEq, true_and]
    refine ⟨?_, ?_⟩ <;> funext u <;> simp [dropOn]
  -- spawn A, then B
  have s2 := IpcStep.spawnTask (t := A) (s := ⟨upd (fun _ => false) E true, upd (fun _ => []) E [], fun _ => none, fun _ => .dead⟩) rfl
  have s3 := IpcStep.spawnTask (t := B)
    (s := ⟨upd (fun _ => false) E true, upd (fun _ => []) E [], fun _ => none, upd (fun _ => .dead) A .ready⟩)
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
  refine ⟨?_, ?_⟩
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
  { base 16 with blk := upd (base 16).blk B (some (E, 7)), run := upd (base 16).run B (.sending E) }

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
      (by simp [blocked, base, upd, ab_ne.symm]) (by simp [blocked, base]) (by simp [blocked, upd]))

/-- B's message is the newest in the queue, and the queue is still at its bound. -/
theorem promoted_delivered : (promoted.q E).getLast? = some 7 ∧ (promoted.q E).length = 16 := by
  simp [promoted]

/-! ## 2. The kernel before `ReplyDead`: an awaiting caller is left asleep -/

/-- `kill_endpoint` as it was before 2026-06-30: blocked senders and receivers woken, a caller awaiting the dead
endpoint's reply NOT woken. -/
def killEpNoReply (s : Ipc) (e : ResId) : Ipc :=
  { live := upd s.live e false, q := upd s.q e [], blk := fun u => dropOn e (s.blk u),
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

end MISCIS.Tests.IPC
