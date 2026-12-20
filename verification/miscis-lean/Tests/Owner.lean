/-
  Tests for MISCIS/Proofs/Owner.lean (CAP-L13, CAP-L14): the theorems are about states the kernel reaches, and
  the invariant rules something out.

  1. A restart, as real steps: boot, the supervisor, a child spawned under name 1 owning endpoint 101 (the run of
     Tests/Capabilities.lean), the child's death, and its respawn under name 1 owning endpoint 101 again. The
     supervisor still holds the SEND|GRANT capability the first spawn gave it. `name_repointed_fresh` says the name
     now resolves to generation 4, above that capability's 2, and the old capability is not live
     (`old_cap_not_live`): section 22 P8, and Tests 6B, 10B and 11 in the model.
  2. `endpoint_one_owner` applied to the respawned endpoint: one owner, the new child (P5).
  3. A forged state in which two live tasks own endpoint 100 breaks `EpOwned`, so it is unreachable.
-/
import MISCIS
import Tests.Capabilities

namespace MISCIS.Tests.Owner
open MISCIS MISCIS.Tests Rights

def S3 : Slot := ⟨3, by decide⟩

/-! ## 1. The child dies, and is spawned again under the same name -/

def st3 : State := killState st2 T1 3 4 (fun _ => 0)

theorem step3 : Step st2 st3 := by
  apply Step.kill st2 T1 3 4 (fun _ => 0)
  · decide
  · refine ⟨by decide, by decide, ?_, ?_⟩
    · intro e he rec hr
      have h1 : (st2.tasks T1).ep = some 101 := by decide
      rw [h1] at he; cases he
      have h2 : st2.res 101 = some ⟨2, .alive⟩ := by decide
      rw [h2] at hr; cases hr
      decide
    · intro e r _ ho
      simp [st2, st1, init] at ho

theorem reach3 : Reachable st3 := Star.tail reach2 step3

def st4 : State :=
  { tasks   := upd (upd st3.tasks T1 ⟨true, false, childTable, [], some 101⟩) T0
                 { st3.tasks T0 with caps := upd (st3.tasks T0).caps S3 (some ⟨101, SEND ||| GRANT, st3.counter⟩) }
    res     := upd st3.res 101 (some ⟨st3.counter, .alive⟩)
    counter := st3.counter + 1
    dir     := upd st3.dir 1 (some 101)
    owner   := st3.owner }

theorem step4 : Step st3 st4 := by
  apply Step.spawn st3 T0 T1 S0 S3 ⟨SPAWN, WRITE, 0⟩ 101 1 [] [] childTable
  · exact ⟨by decide, by decide, ⟨0, .alive⟩, by decide, rfl, rfl, by decide⟩
  · rfl
  · exact ⟨by decide, S1, ⟨IMAGE_SPAWN, WRITE, 0⟩, by decide, rfl, by decide⟩
  · decide
  · decide
  · refine ⟨by decide, Or.inr ⟨⟨3, .dead⟩, by decide, rfl⟩, ?_⟩
    intro v h
    by_cases hv0 : v = T0
    · subst hv0; decide
    · by_cases hv1 : v = T1
      · subst hv1; exact absurd h (by decide)
      · simp [st3, killState, st2, st1, upd, hv0, hv1, init, Task.empty] at h
  · decide
  · decide
  · intro p hp; cases hp
  · intro k c h
    unfold childTable at h
    split at h
    · cases h; exact Or.inl rfl
    · cases h
  · decide

theorem reach4 : Reachable st4 := Star.tail reach3 step4

/-- The restart re-pointed name 1: it named nothing after the death, and names endpoint 101 again now. -/
theorem restart_repoints : st3.dir 1 = none ∧ st4.dir 1 = some 101 := by decide

/-- P8 in a reachable run: the restarted endpoint is Alive at generation 4, and every endpoint capability held
before the restart, the supervisor's generation-2 capability to the old child included, is below it. -/
theorem restart_name_newer : st4.res 101 = some ⟨4, .alive⟩ ∧
    ∀ t i c, (st3.tasks t).live = true → (st3.tasks t).caps i = some c → isEndpoint c.rid → c.gen < 4 := by
  obtain ⟨_, hres, _, hcaps⟩ := name_repointed_fresh reach3 step4 (n := 1) (e := 101) (by decide) (by decide)
  exact ⟨hres, hcaps⟩

/-- The supervisor still holds its capability to the old child, and it is not live: the old incarnation's
capability does not reach the new one (section 22 Tests 6B and 10B). -/
theorem old_cap_held : (st4.tasks T0).caps S2 = some ⟨101, SEND ||| GRANT, 2⟩ := by decide

theorem old_cap_not_live : ¬ Live st4 ⟨101, SEND ||| GRANT, 2⟩ := by
  intro ⟨rec, hr, _, hg⟩
  have h : st4.res 101 = some ⟨4, .alive⟩ := by decide
  rw [h] at hr; cases hr
  exact absurd hg (by decide)

/-! ## 2. One owner -/

/-- P5 in a reachable run: endpoint 101, Alive again, is owned by the respawned child and by nobody else. -/
theorem restarted_one_owner : ∃ t, (st4.tasks t).live = true ∧ (st4.tasks t).ep = some 101 ∧
    ∀ u, (st4.tasks u).live = true → (st4.tasks u).ep = some 101 → u = t :=
  endpoint_one_owner reach4 (by decide) (by decide : st4.res 101 = some ⟨4, .alive⟩) rfl

/-! ## 3. `EpOwned` rules something out -/

/-- Two live tasks owning endpoint 100. -/
def twoOwners : State :=
  { init with
    tasks := fun t => if t.val < 2 then ⟨true, false, fun _ => none, [], some 100⟩ else Task.empty
    res   := upd init.res 100 (some ⟨1, .alive⟩) }

theorem twoOwners_breaks : ¬ EpOwned twoOwners := fun h => by
  have := h.one T0 T1 100 (by decide) (by decide) (by decide) (by decide)
  revert this; decide

theorem twoOwners_unreachable : ¬ Reachable twoOwners := fun h => twoOwners_breaks (epOwned_reachable h)

end MISCIS.Tests.Owner
