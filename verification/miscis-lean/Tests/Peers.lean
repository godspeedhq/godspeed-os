/-
  Tests/Peers.lean: who can send to whom, in a reachable state, and what the invariant rules out.

  From boot the kernel creates the supervisor (endpoint 100, named `supervisor`); it spawns `ask` from `ask`'s row,
  whose pins name `supervisor`, and `ask` holds SEND to the supervisor's endpoint. So `supervisor_senders` is not
  about an empty set of holders. A forged state, where that capability carries GRANT though nobody handed it over,
  breaks `PeerInv`, so no run reaches it; and neither a spawn from `observe`'s row nor one on command may name
  `supervisor` at all.
-/
import Tests.Capabilities
import MISCIS.Proofs.Peers

namespace MISCIS.Tests.Peers
open MISCIS MISCIS.Tests Rights

/-- The supervisor: SPAWN and IMAGE_SPAWN to use. -/
def supTable : Slot → Option Cap := fun k =>
  if k.val = 0 then some ⟨SPAWN, WRITE, 0⟩ else if k.val = 1 then some ⟨IMAGE_SPAWN, WRITE, 0⟩ else none

def p0 : PState := ⟨init, fun _ => .installed, fun _ => false, fun _ => 0, fun _ _ _ _ => False⟩

def p1 : PState :=
  { p0 with cap := { tasks   := upd init.tasks T0 ⟨true, true, supTable, [], some 100⟩
                     res     := upd init.res 100 (some ⟨init.counter, .alive⟩)
                     counter := init.counter + 1
                     dir     := upd init.dir SUPERVISOR_NAME (some 100)
                     owner   := init.owner },
            nm := upd p0.nm 100 SUPERVISOR_NAME,
            obtained := fun v r' g b => v ≠ T0 ∧ p0.obtained v r' g b }

theorem pstep1 : PStep p0 p1 := by
  apply PStep.supervisor p0 T0 100 supTable
  · intro v h; simp [p0, init, Task.empty] at h
  · rfl
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h; simp [p0, init, Task.empty] at h
  · decide
  · intro k c h
    unfold supTable at h
    split at h
    · cases h; exact Or.inr (Or.inl rfl)
    · split at h
      · cases h; exact Or.inr (Or.inr (Or.inl rfl))
      · cases h

/-- `ask`'s table: the log, and SEND to the supervisor's endpoint, at its generation. -/
def askTable : Slot → Option Cap := fun k =>
  if k.val = 0 then some ⟨LOG_WRITE, WRITE, 0⟩ else if k.val = 1 then some ⟨100, SEND, 1⟩ else none

/-- A slot the supervisor's spawn cap lands in, free in `p1`. -/
def S3 : Slot := ⟨3, by decide⟩

/-- The supervisor has spawned `ask`, from `ask`'s row, wired to itself. -/
def p2 : PState :=
    { cap := { tasks   := upd (upd p1.cap.tasks T1 ⟨true, false, askTable, [SUPERVISOR_NAME], some 101⟩) T0
                            { p1.cap.tasks T0 with
                              caps := upd (p1.cap.tasks T0).caps S3 (some ⟨101, SEND ||| GRANT, p1.cap.counter⟩) }
               res     := upd p1.cap.res 101 (some ⟨p1.cap.counter, .alive⟩)
               counter := p1.cap.counter + 1
               dir     := upd p1.cap.dir Nm.ask (some 101)
               owner   := p1.cap.owner }
      row := upd p1.row T1 .ask
      cmd := upd p1.cmd T1 false
      nm  := upd p1.nm 101 Nm.ask
      obtained := fun v r' g b => v ≠ T1 ∧ p1.obtained v r' g b }

theorem pstep2 : PStep p1 p2 := by
  apply PStep.spawn p1 .ask false T0 T1 S0 S3 ⟨SPAWN, WRITE, 0⟩ 101 Nm.ask [SUPERVISOR_NAME] [] askTable
  · exact ⟨by decide, by decide, ⟨0, .alive⟩, by decide, rfl, rfl, by decide⟩
  · rfl
  · exact ⟨by decide, S1, ⟨IMAGE_SPAWN, WRITE, 0⟩, by decide, rfl, by decide⟩
  · decide
  · decide
  · refine ⟨by decide, Or.inl (by decide), ?_⟩
    intro v h
    by_cases hv : v = T0
    · subst hv; decide
    · simp [p1, p0, upd, hv, init, Task.empty] at h
  · decide
  · decide
  · intro p hp; cases hp
  · intro k c h
    unfold askTable at h
    split at h
    · cases h; exact Or.inl rfl
    · split at h
      · cases h
        exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr
          ⟨SUPERVISOR_NAME, 100, ⟨1, .alive⟩, by decide, by decide, Or.inl rfl⟩))))))
      · cases h
  · decide
  · intro p hp; cases hp
  · intro n hn; simp only [List.mem_singleton] at hn; subst hn; exact Or.inl (by decide)
  · intro k c h he hne _
    unfold askTable at h
    split at h
    · cases h; exact absurd he (by decide)
    · split at h
      · cases h; exact ⟨Or.inl (by decide), fun hg => absurd hg (by decide)⟩
      · cases h

theorem reach_ask : PReach p2 := PReach.step (PReach.step (PReach.init _ _ _ _) pstep1) pstep2

/-- `ask` holds a live capability to the supervisor in a reachable state, and the theorem lists its row. -/
example : (p2.cap.tasks T1).isSup = true ∨ (p2.cap.tasks T1).ep = some 100 ∨ p2.obtained T1 100 1 false ∨
    p2.row T1 ∈ [.cap_grant, .chaos, .probe_table, .shell, .remote_shell, .ask, .ask_net, .control, .dwc2, .ehci, .ehci2, .godspeed_pm,
                 .xhci] :=
  supervisor_senders (t := T1) (k := S1) (c := ⟨100, SEND, 1⟩) reach_ask (by decide) (by decide) (by decide)
    ⟨⟨1, .alive⟩, by decide, rfl, rfl⟩ (by decide)

/-- The restriction bites: `observe` pins no peer, and a spawn on command may never name `supervisor`. -/
theorem observe_cannot_name_supervisor : ¬ PeerOK .observe false SUPERVISOR_NAME := by decide
theorem command_cannot_name_supervisor : ¬ PeerOK .observe true SUPERVISOR_NAME := by decide

/-- A forged state: `ask` (not the supervisor, no ACQUIRE_ANY, no PEERS_GRANT) holds a GRANT capability to the
supervisor's endpoint that nobody handed it. -/
def forged : PState :=
  { cap := { init with
               tasks := upd init.tasks T1 ⟨true, false, fun _ => some ⟨100, SEND ||| GRANT, 1⟩, [], some 101⟩
               res   := upd init.res 100 (some ⟨1, .alive⟩) }
    row := fun _ => .ask
    cmd := fun _ => false
    nm  := fun _ => SUPERVISOR_NAME
    obtained := fun _ _ _ _ => False }

theorem forged_breaks : ¬ PeerInv forged := by
  intro h
  rcases h.held T1 S0 ⟨100, SEND ||| GRANT, 1⟩ true (by decide) (by decide) (by decide)
      ⟨⟨1, .alive⟩, by decide, rfl, rfl⟩ (fun _ => by decide) with hj | ho
  · revert hj; decide
  · exact ho

theorem forged_unreachable : ¬ PReach forged := fun h => forged_breaks (peerInv_reach h)

end MISCIS.Tests.Peers
