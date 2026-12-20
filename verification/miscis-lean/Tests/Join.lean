/-
  Tests/Join.lean: the joined kernel is not empty, and its agreement and its gate both rule something out.

  1. The capability tests' boot run (the kernel creates the supervisor, the supervisor spawns a child) is a run of
     the joined kernel too, with each task and endpoint brought to life on the IPC side by `birth_joins`.
  2. In that state the supervisor sends a message to the child's endpoint, through the SEND capability the spawn
     gave it, and the message is queued: an authorised send is a real step.
  3. Nobody in that state holds SEND for the supervisor's own endpoint, so no task can queue a message there; only
     the kernel's own messages can arrive (`message_needs_send_cap`).
  4. A capability-side death with no IPC side - the child dead to capabilities, still ready to IPC - is not
     `Coupled`: the agreement is a real constraint, which is why a death must bring its IPC steps with it.
-/
import Tests.Capabilities

namespace MISCIS.Tests.Join
open MISCIS MISCIS.Tests Rights

theorem t0_ne_t1 : T0 ≠ T1 := by decide

/-! ## 1. Boot, the supervisor, a child -/

def i1 : Ipc := (Ipc.init.spawnAt T0).regAt 100 MISCIS.init.counter
def i2 : Ipc := (i1.spawnAt T1).regAt 101 st1.counter

def j1 : Sys := ⟨st1, i1⟩
def j2 : Sys := ⟨st2, i2⟩

theorem free100 : EpFree init 100 :=
  ⟨⟨by decide, by decide⟩, Or.inl (by decide), fun v h => by simp [init, Task.empty] at h⟩

theorem jstep1 : SysStep Sys.init j1 :=
  birth_joins (SysStar.refl _) step1 (u := T0) (e := 100) (by decide) free100 (fun _ => rfl) (by
    intro x
    by_cases hx : x = T0
    · subst hx; simp [st1]
    · simp [st1, upd, hx, Sys.init])

theorem reach_j1 : SysReachable j1 := SysStar.tail (SysStar.refl _) jstep1

theorem free101 : EpFree st1 101 := by
  refine ⟨⟨by decide, by decide⟩, Or.inl (by decide), ?_⟩
  intro v h
  by_cases hv : v = T0
  · subst hv; decide
  · simp [st1, upd, hv, init, Task.empty] at h

theorem jstep2 : SysStep j1 j2 :=
  birth_joins reach_j1 step2 (u := T1) (e := 101) (by decide) free101 (fun _ => rfl) (by
    intro x
    by_cases h0 : x = T0
    · subst h0; simp [st2, upd, t0_ne_t1, j1]
    · by_cases h1 : x = T1
      · subst h1; simp [st2, upd, h0]
      · simp [st2, upd, h0, h1, j1])

theorem reach_j2 : SysReachable j2 := SysStar.tail reach_j1 jstep2

/-! ## 2. An authorised send -/

/-- The SEND|GRANT capability the spawn gave the supervisor for the child's endpoint. -/
def toChild : Cap := ⟨101, SEND ||| GRANT, st1.counter⟩

theorem sup_send_valid : Valid st2 T0 S2 SEND toChild :=
  ⟨by decide, by decide, ⟨st1.counter, .alive⟩, by decide, rfl, rfl, by decide⟩

def j3 : Sys := ⟨st2, { i2 with q := upd i2.q 101 (i2.q 101 ++ [7]), run := fun u => wakeRecv 101 (i2.run u) }⟩

theorem jstep3 : SysStep j2 j3 :=
  SysStep.sendRoom (s := j2) (t := T0) (e := 101) (m := 7) (k := S2) (cp := toChild)
    sup_send_valid rfl ⟨by decide, by decide⟩ (by decide) (by decide) (by decide) (by decide)

theorem reach_j3 : SysReachable j3 := SysStar.tail reach_j2 jstep3

/-- The supervisor's message is in the child's queue. -/
theorem sent : j3.i.q 101 = [7] := by decide

/-- And the capability check and IPC's liveness agree about the target, as `authorised_target_live` says. -/
example : j2.i.live 101 = true := authorised_target_live reach_j2 sup_send_valid ⟨by decide, by decide⟩

/-! ## 3. Nobody may send to the supervisor's endpoint -/

/-- No task in `st2` holds a capability for endpoint 100, so none holds SEND for it: the supervisor's table is
the catalogue's plus SEND to the child, the child's is LOG_WRITE, and every other slot is empty. -/
theorem no_send_cap_100 {t : TaskId} {k : Slot} {cp : Cap} (hv : Valid st2 t k SEND cp) (he : cp.rid = 100) :
    False := by
  have hk : (st2.tasks t).caps k = some cp := hv.2.1
  by_cases h0 : t = T0
  · subst h0
    have : (st2.tasks T0).caps k = upd supTable S2 (some toChild) k := rfl
    rw [this] at hk
    by_cases hk2 : k = S2
    · subst hk2; rw [upd_same] at hk; cases hk; exact absurd he (by decide)
    · rw [upd_other _ _ hk2] at hk
      unfold supTable at hk
      split at hk
      · cases hk; exact absurd he (by decide)
      · split at hk
        · cases hk; exact absurd he (by decide)
        · cases hk
  · by_cases h1 : t = T1
    · subst h1
      have : (st2.tasks T1).caps k = childTable k := by simp [st2, upd, Ne.symm t0_ne_t1]
      rw [this] at hk
      unfold childTable at hk
      split at hk
      · cases hk; exact absurd he (by decide)
      · cases hk
    · have : (st2.tasks t).caps k = none := by simp [st2, st1, upd, h0, h1, init, Task.empty]
      rw [this] at hk; cases hk

/-- So no TASK can queue a message on endpoint 100 from here: any message that arrives there in one step is one the
kernel made itself (a death notice to the supervisor, say), never a task's send. -/
theorem nobody_sends_100 (s' : Sys) (h : SysStep j2 s') (hlt : (j2.i.q 100).length < (s'.i.q 100).length) :
    ∃ m, s'.i.q 100 = j2.i.q 100 ++ [m] ∧ s'.c = j2.c := by
  rcases message_needs_send_cap h hlt with ⟨t, k, cp, hv, he⟩ | hk
  · exact absurd (no_send_cap_100 hv he) id
  · exact hk

/-! ## 4. The agreement is a real constraint -/

/-- The child killed on the capability side only: dead to capabilities, ready to IPC. Not `Coupled`. -/
theorem half_death_uncoupled : ¬ Coupled ⟨killState st2 T1 5 5 (fun _ => 0), i2⟩ := by
  intro h
  have := (h.task T1).2 (by decide)
  simp [killState, Task.empty] at this

/-! ## 5. Send outcomes (IPC-L2) in a reachable state -/

/-- The supervisor's slot 2 delivers to the child's endpoint ... -/
theorem sup_delivers : Delivers j2 T0 S2 101 :=
  ⟨toChild, sup_send_valid, rfl, ⟨by decide, by decide⟩, by decide⟩

/-- ... and the child's slot 0, its log capability, is refused as a send. -/
theorem child_refused : Refused j2 T1 S0 := by
  rintro ⟨cp, hv, hep⟩
  have hc : (st2.tasks T1).caps S0 = some cp := hv.2.1
  have : (st2.tasks T1).caps S0 = some ⟨LOG_WRITE, WRITE, 0⟩ := by decide
  rw [this] at hc; cases hc
  exact absurd hep.1 (by decide)

/-! ## 6. The child dies, and nothing of it is left (LIF-L2) -/

theorem kill_gens : KillGens st2 T1 3 4 (fun _ => 0) := by
  refine ⟨by decide, by decide, ?_, ?_⟩
  · intro e he rec hr
    have h1 : (st2.tasks T1).ep = some 101 := by decide
    rw [h1] at he; cases he
    have h2 : st2.res 101 = some ⟨st1.counter, .alive⟩ := by decide
    rw [h2] at hr; cases hr
    decide
  · intro e r _ ho
    have : st2.owner r = none := rfl
    rw [this] at ho; cases ho

/-- The joined kernel can kill the child, and afterwards its endpoint is dead to IPC, no name points at it, and its
table is empty - `death_reclaims` applied to a reachable death. -/
theorem child_death_reclaims :
    ∃ s', SysStep j2 s' ∧ s'.i.live 101 = false ∧ (∀ n, s'.c.dir n ≠ some 101) ∧ (∀ i, (s'.c.tasks T1).caps i = none) := by
  obtain ⟨i', hst⟩ := join_follows_cap_step reach_j2 (Step.kill st2 T1 3 4 (fun _ => 0) (by decide) kill_gens)
  have hd : ((killState st2 T1 3 4 (fun _ => 0)).tasks T1).live = false := by simp [killState, Task.empty]
  obtain ⟨hcaps, _, hdir, hlive, _⟩ := death_reclaims reach_j2 hst (t := T1) (e := 101) (by decide) (by decide) hd
  exact ⟨_, hst, hlive, hdir, hcaps⟩

end MISCIS.Tests.Join
