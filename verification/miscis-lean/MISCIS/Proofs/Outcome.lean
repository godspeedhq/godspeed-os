/-
  MISCIS/Proofs/Outcome.lean - a send has exactly one outcome (IPC-L2).

  Discovery report, IPC-L2: "A send returns exactly one defined result; Ok means the message is in the queue or
  handed to the receiver." In the joined kernel a send from slot `k` of task `t` falls into exactly one of three
  cases, decided by the state alone:

  - `Refused`: the slot holds no valid SEND capability for an endpoint. No send step exists for it (every joined
    send step requires one); the kernel answers with an error code (`CapNotHeld`, `CapRevoked`, `EndpointDead`,
    ...), which the model does not distinguish.
  - `Delivers`: a valid capability, and the endpoint's queue has room. The send step appends the message to the
    queue, so Ok means the message is in it (`delivers_step`).
  - `Blocks`: a valid capability, and the queue is full. The send step records the message and blocks the sender
    (`blocks_step`); it is later moved into the queue, or the sender is woken with `EndpointDead`.

  `send_outcome_exhaustive` says one case always holds; `send_outcome_exclusive` that two never do.
-/
import MISCIS.Proofs.Join

namespace MISCIS
open Rights

/-- Slot `k` of task `t` holds no valid SEND capability for an endpoint. -/
def Refused (s : Sys) (t : TaskId) (k : Slot) : Prop := ¬ ∃ cp, Valid s.c t k SEND cp ∧ isEndpoint cp.rid

/-- A valid SEND capability for endpoint `e` in slot `k`, and `e`'s queue has room. -/
def Delivers (s : Sys) (t : TaskId) (k : Slot) (e : ResId) : Prop :=
  ∃ cp, Valid s.c t k SEND cp ∧ cp.rid = e ∧ isEndpoint e ∧ (s.i.q e).length < QUEUE_DEPTH

/-- A valid SEND capability for endpoint `e` in slot `k`, and `e`'s queue is full. -/
def Blocks (s : Sys) (t : TaskId) (k : Slot) (e : ResId) : Prop :=
  ∃ cp, Valid s.c t k SEND cp ∧ cp.rid = e ∧ isEndpoint e ∧ (s.i.q e).length = QUEUE_DEPTH

/-- One of the three always holds. -/
theorem send_outcome_exhaustive {s : Sys} (h : SysReachable s) (t : TaskId) (k : Slot) :
    Refused s t k ∨ (∃ e, Delivers s t k e) ∨ (∃ e, Blocks s t k e) := by
  by_cases hv : ∃ cp, Valid s.c t k SEND cp ∧ isEndpoint cp.rid
  · obtain ⟨cp, hcp, hep⟩ := hv
    have hb := queue_bounded (join_ipc_reachable h) cp.rid
    by_cases hlt : (s.i.q cp.rid).length < QUEUE_DEPTH
    · exact Or.inr (Or.inl ⟨cp.rid, cp, hcp, rfl, hep, hlt⟩)
    · exact Or.inr (Or.inr ⟨cp.rid, cp, hcp, rfl, hep, by omega⟩)
  · exact Or.inl hv

/-- No two hold at once: a slot holds one capability, so it names one endpoint, whose queue has room or does not. -/
theorem send_outcome_exclusive {s : Sys} {t : TaskId} {k : Slot} :
    (∀ e, Delivers s t k e → ¬ Refused s t k) ∧
    (∀ e, Blocks s t k e → ¬ Refused s t k) ∧
    (∀ e e', Delivers s t k e → ¬ Blocks s t k e') := by
  refine ⟨?_, ?_, ?_⟩
  · rintro e ⟨cp, hv, rfl, hep, _⟩ hr; exact hr ⟨cp, hv, hep⟩
  · rintro e ⟨cp, hv, rfl, hep, _⟩ hr; exact hr ⟨cp, hv, hep⟩
  · rintro e e' ⟨cp, hv, rfl, _, hlt⟩ ⟨cp', hv', rfl, _, heq⟩
    have : cp = cp' := by
      have h1 := hv.2.1; have h2 := hv'.2.1; rw [h1] at h2; cases h2; rfl
    subst this; omega

/-- `Delivers`, from a ready task: the joined kernel can take the send, and afterwards the message is the last in
the endpoint's queue - Ok means delivered. -/
theorem delivers_step {s : Sys} (h : SysReachable s) {t : TaskId} {k : Slot} {e : ResId}
    (hr : s.i.run t = .ready) (hd : Delivers s t k e) (m : Msg) :
    ∃ s', SysStep s s' ∧ s'.i.q e = s.i.q e ++ [m] ∧ s'.c = s.c := by
  obtain ⟨cp, hv, he, hep, hlt⟩ := hd
  have hl : s.i.live e = true := he ▸ authorised_target_live h hv (he ▸ hep)
  have hg := (routing_check_agrees h hv (he ▸ hep)).2
  exact ⟨_, SysStep.sendRoom (m := m) hv he hep (he ▸ hg) hr hl hlt, by simp, rfl⟩

/-- `Blocks`, from a ready task: the joined kernel can take the send, and afterwards the sender is blocked on `e`
with its message held in its record. -/
theorem blocks_step {s : Sys} (h : SysReachable s) {t : TaskId} {k : Slot} {e : ResId}
    (hr : s.i.run t = .ready) (hb : Blocks s t k e) (m : Msg) :
    ∃ s', SysStep s s' ∧ s'.i.blk t = some (e, m) ∧ s'.i.run t = .sending e := by
  obtain ⟨cp, hv, he, hep, heq⟩ := hb
  have hl : s.i.live e = true := he ▸ authorised_target_live h hv (he ▸ hep)
  have hg := (routing_check_agrees h hv (he ▸ hep)).2
  exact ⟨_, SysStep.sendFull (m := m) hv he hep (he ▸ hg) hr hl heq, by simp, by simp⟩

end MISCIS
