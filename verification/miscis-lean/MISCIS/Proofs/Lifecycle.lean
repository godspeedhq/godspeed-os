/-
  MISCIS/Proofs/Lifecycle.lean - a death reclaims everything (LIF-L2).

  Discovery report, LIF-L2: "After a completed death, no table names the task: no capability to its endpoints
  validates, no route, no name, no blocked record, no frames."

  `death_reclaims`, in the joined kernel: if a step takes a live task with endpoint `e` to dead, then in the state
  after it, everything the model holds about the task is gone - its table is empty, no capability for `e` or for a
  resource it owned validates for anyone, IPC sees `e` dead, no name points at `e`, no task has a send record for
  `e` or waits on it, and the task itself is dead to IPC with no record. Frames are memory isolation's, not yet
  modelled.

  The capability half comes from the death step itself (`only_kill_ends`: a capability step that ends a task is a
  death). The IPC half needs no reading of the IPC steps at all: it follows from the agreement between the two
  sides and the IPC invariant, in the state after.
-/
import MISCIS.Proofs.Join

namespace MISCIS
open Rights

/-- The only capability step that takes a live task to dead is its death. -/
theorem only_kill_ends {s c' : State} (h : Step s c') {t : TaskId} (hl : (s.tasks t).live = true)
    (hd : (c'.tasks t).live = false) : ∃ ge cn dg, c' = killState s t ge cn dg := by
  cases h with
  | refuse => rw [hl] at hd; cases hd
  | derive u i j c once _ _ _ => simp [hl] at hd
  | remove u i _ => simp [hl] at hd
  | spendOnce u k e _ _ => simp [hl] at hd
  | transfer u v k i j e g _ _ _ _ _ _ _ => simp [hl] at hd
  | transferDrop u k i e g _ _ _ => simp [hl] at hd
  | acquire u j n r rec m _ _ _ _ _ _ => simp [hl] at hd
  | resourceMint u j e r m g _ _ _ _ _ _ _ _ => simp [State.setRes, hl] at hd
  | resourceRevoke u e r rec _ _ _ _ _ _ _ =>
    have : (s.tasks t).live = false := hd
    rw [hl] at this; cases this
  | kill u ge cn dg _ _ =>
    by_cases htu : t = u
    · subst htu; exact ⟨ge, cn, dg, rfl⟩
    · have : (s.tasks t).live = false := by simpa [killState, upd, htu] using hd
      rw [hl] at this; cases this
  | spawn u v i j sc e nm peers P ct _ _ _ hv _ _ _ _ _ _ _ =>
    by_cases htu : t = u
    · subst htu
      have hvt : v ≠ t := fun h' => by subst h'; rw [hl] at hv; cases hv
      have : (s.tasks t).live = false := by simpa [upd, hvt.symm] using hd
      rw [hl] at this; cases this
    · by_cases htv : t = v
      · subst htv; simp [upd, htu] at hd
      · have : (s.tasks t).live = false := by simpa [upd, htu, htv] using hd
        rw [hl] at this; cases this
  | supervisor v e ct _ hv _ _ _ =>
    by_cases htv : t = v
    · subst htv; rw [hl] at hv; cases hv
    · have : (s.tasks t).live = false := by simpa [upd, htv] using hd
      rw [hl] at this; cases this

/-- After a death, the resource it ended - the task's endpoint, or a delegated resource it owned - is not Alive. -/
theorem killed_res_not_alive {s : State} {t : TaskId} {ge : Nat} {dg : ResId → Nat} {e r : ResId}
    (hep : (s.tasks t).ep = some e) (hr : r = e ∨ s.owner r = some e) :
    ∀ rec, killRes s t ge dg r = some rec → rec.live ≠ .alive := by
  intro rec hk
  unfold killRes at hk
  rw [hep] at hk
  simp only at hk
  by_cases hre : r = e
  · simp only [hre, ↓reduceIte] at hk
    obtain ⟨_, _, h⟩ := Option.map_eq_some_iff.1 hk
    subst h; simp
  · simp only [hre, ↓reduceIte] at hk
    have ho : s.owner r = some e := hr.resolve_left hre
    simp only [ho, ↓reduceIte] at hk
    obtain ⟨_, _, h⟩ := Option.map_eq_some_iff.1 hk
    subst h; simp

/-- LIF-L2. In the joined kernel, a step that takes a live task with endpoint `e` to dead leaves nothing behind. -/
theorem death_reclaims {s s' : Sys} (hr : SysReachable s) (h : SysStep s s') {t : TaskId} {e : ResId}
    (hl : (s.c.tasks t).live = true) (hep : (s.c.tasks t).ep = some e) (hd : (s'.c.tasks t).live = false) :
    -- its table is empty
    (∀ i, (s'.c.tasks t).caps i = none) ∧
    -- no capability for its endpoint, or for a resource it owned, validates for anyone
    (∀ r, (r = e ∨ s.c.owner r = some e) → ∀ u i need c, c.rid = r → ¬ Valid s'.c u i need c) ∧
    -- no name points at its endpoint
    (∀ n, s'.c.dir n ≠ some e) ∧
    -- IPC: its endpoint is dead, nobody has a send record for it or waits on it
    s'.i.live e = false ∧ (∀ u m, s'.i.blk u ≠ some (e, m)) ∧ (∀ u, (s'.i.run u).ep ≠ some e) ∧
    -- IPC: the task is dead and holds no record
    s'.i.run t = .dead ∧ s'.i.blk t = none := by
  have hr' : SysReachable s' := SysStar.tail hr h
  have hc := join_coupled hr'
  have hJ := ipcInv_reachable (join_ipc_reachable hr')
  -- the capability side of the step is the task's death
  have hcap : ∃ ge cn dg, s'.c = killState s.c t ge cn dg := by
    cases h with
    | life hst _ _ => exact only_kill_ends hst hl hd
    | sendRoom => rw [hl] at hd; cases hd
    | kernelSend => rw [hl] at hd; cases hd
    | sendFull => rw [hl] at hd; cases hd
    | call => rw [hl] at hd; cases hd
    | reply => rw [hl] at hd; cases hd
    | recvEmpty => rw [hl] at hd; cases hd
    | recvNone => rw [hl] at hd; cases hd
    | recvPromote => rw [hl] at hd; cases hd
  obtain ⟨ge, cn, dg, hk⟩ := hcap
  have hnot : ∀ r, (r = e ∨ s.c.owner r = some e) → ∀ rec, s'.c.res r = some rec → rec.live ≠ .alive := by
    intro r hro rec hrec
    rw [hk] at hrec
    exact killed_res_not_alive hep hro rec hrec
  have hlive_e : s'.i.live e = false := by
    cases hle : s'.i.live e with
    | false => rfl
    | true =>
      obtain ⟨_, rec, hrec, hal⟩ := (hc.ep e).1 hle
      exact absurd hal (hnot e (Or.inl rfl) rec hrec)
  have hrun : s'.i.run t = .dead := by
    by_cases h' : s'.i.run t = .dead
    · exact h'
    · have := (hc.task t).2 h'; rw [hd] at this; cases this
  refine ⟨?_, ?_, ?_, hlive_e, ?_, ?_, hrun, ?_⟩
  · intro i; rw [hk]; simp [killState, Task.empty]
  · intro r hro u i need c hcr hv
    obtain ⟨_, _, rec, hrec, hal, _, _⟩ := hv
    rw [hcr] at hrec
    exact hnot r hro rec hrec hal
  · intro n hn
    rw [hk] at hn
    simp only [killState, hep, Option.isSome_some, true_and] at hn
    split at hn
    · cases hn
    · rename_i hne; exact hne hn
  · intro u m hb
    have := (hJ.blkFull u e m hb).1
    rw [hlive_e] at this; cases this
  · intro u hw
    have := hJ.waitLive u e hw
    rw [hlive_e] at this; cases this
  · cases hb : s'.i.blk t with
    | none => rfl
    | some p =>
      obtain ⟨x, m⟩ := p
      have := (hJ.blkRun t x).2 ⟨m, hb⟩
      rw [hrun] at this; cases this

end MISCIS
