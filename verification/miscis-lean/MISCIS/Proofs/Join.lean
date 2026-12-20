/-
  MISCIS/Proofs/Join.lean - what the joined kernel guarantees.

  1. `join_cap_reachable`, `join_ipc_reachable`: every run of the joined kernel is, seen from either side, a run of
     that side's model. So every capability theorem and every IPC theorem holds of the joined kernel, with no
     assumption about the other side (A9 discharged for IPC; the IPC model's "capability check passed" made true).
  2. `join_coupled`: the two sides always agree on which tasks and which endpoints are alive.
  3. `join_follows_cap_step`: every capability step the capability model allows, the joined kernel can take - the
     IPC side always has a matching move. The join adds no hidden restriction to the capability model.
  4. `authorised_target_live`: a capability that passes the check names an endpoint IPC sees alive. The generation
     check and the liveness check are one check (CLAUDE.md 8.7, the send-during-restart race).
  5. `message_needs_send_cap`, `blocked_needs_send_cap`: a message enters an endpoint's queue, or waits blocked on
     it, only from a task holding a valid SEND capability for that endpoint at that moment (CAP-L6).
-/
import MISCIS.Join
import MISCIS.Proofs.Capabilities
import MISCIS.Proofs.IPC

namespace MISCIS
open Rights

/-! ## Each side of a joined run is a run of that side's model -/

theorem lifeStep_ipc {a b : Ipc} (h : LifeStep a b) : IpcStep a b := by
  cases h with
  | register h => exact IpcStep.register h
  | killEp => exact IpcStep.killEp
  | killTask => exact IpcStep.killTask
  | spawnTask hd => exact IpcStep.spawnTask hd

theorem ipcStar_trans {a b c : Ipc} (h1 : IpcStar a b) (h2 : IpcStar b c) : IpcStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact IpcStar.tail ih hs

theorem lifeStar_ipc {a b : Ipc} (h : LifeStar a b) : IpcStar a b := by
  induction h with
  | refl => exact IpcStar.refl _
  | tail _ hs ih => exact IpcStar.tail ih (lifeStep_ipc hs)

theorem sysStep_proj {s s' : Sys} (h : SysStep s s') : Star s.c s'.c ∧ IpcStar s.i s'.i := by
  cases h with
  | life h hi _ => exact ⟨Star.tail (Star.refl _) h, lifeStar_ipc hi⟩
  | sendRoom _ _ _ _ hr hl hroom =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.sendRoom hr hl hroom)⟩
  | kernelSend hl hroom =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.kernelSend hl hroom)⟩
  | sendFull _ _ _ _ hr hl hfull =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.sendFull hr hl hfull)⟩
  | call _ _ _ _ hr hl hroom =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.call hr hl hroom)⟩
  | reply ha => exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.reply ha)⟩
  | recvEmpty _ _ _ hr hl hq =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.recvEmpty hr hl hq)⟩
  | recvNone _ _ _ hr hq hnone =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.recvNone hr hq hnone)⟩
  | recvPromote _ _ _ hr hq hb hold =>
    exact ⟨Star.refl _, IpcStar.tail (IpcStar.refl _) (IpcStep.recvPromote hr hq hb hold)⟩

theorem sysStar_proj {a b : Sys} (h : SysStar a b) : Star a.c b.c ∧ IpcStar a.i b.i := by
  induction h with
  | refl => exact ⟨Star.refl _, IpcStar.refl _⟩
  | tail _ hs ih =>
    obtain ⟨h1, h2⟩ := sysStep_proj hs
    exact ⟨Star.tail_trans ih.1 h1, ipcStar_trans ih.2 h2⟩

/-- Seen from the capability side, the joined kernel is the capability model: every capability theorem holds. -/
theorem join_cap_reachable {s : Sys} (h : SysReachable s) : Reachable s.c := (sysStar_proj h).1

/-- Seen from the IPC side, the joined kernel is the IPC model: every IPC theorem holds. -/
theorem join_ipc_reachable {s : Sys} (h : SysReachable s) : IpcReachable s.i := (sysStar_proj h).2

/-! ## The two sides agree on what is alive -/

theorem wakeRecv_dead {e : ResId} {r : Run} : wakeRecv e r = .dead ↔ r = .dead := by
  unfold wakeRecv; split <;> simp_all

theorem wakeOn_dead {e : ResId} {r : Run} : wakeOn e r = .dead ↔ r = .dead := by
  unfold wakeOn; split
  · rename_i h; constructor
    · intro h'; cases h'
    · intro h'; subst h'; simp [Run.ep] at h
  · exact Iff.rfl

theorem coupled_init : Coupled Sys.init where
  ep := by
    intro e; constructor
    · intro h; simp [Sys.init, Ipc.init] at h
    · rintro ⟨he, rec, hr, _⟩
      simp [Sys.init, init, bootRes, endpoint_not_stable he] at hr
  task := by intro t; simp [Sys.init, Ipc.init, init, Task.empty]
  gen := by intro e h; simp [Sys.init, Ipc.init] at h

/-- An IPC step that changes no endpoint's liveness and no task's deadness keeps the agreement. -/
theorem coupled_ipc {s : Sys} {i' : Ipc} (hc : Coupled s) (hl : i'.live = s.i.live) (hg : i'.gen = s.i.gen)
    (hr : ∀ u, i'.run u = .dead ↔ s.i.run u = .dead) : Coupled ⟨s.c, i'⟩ where
  ep := by intro e; show i'.live e = true ↔ _; rw [hl]; exact hc.ep e
  task := by intro t; exact (hc.task t).trans (not_congr (hr t).symm)
  gen := by intro e h; show ∃ rec, s.c.res e = some rec ∧ rec.gen = i'.gen e; rw [hg]; rw [hl] at h; exact hc.gen e h

/-- A task that was not dead, given a value that is not dead: nobody's deadness changes. -/
theorem upd_run_dead {f : TaskId → Run} {t : TaskId} {v : Run} (hv : v ≠ .dead) (ht : f t ≠ .dead) (u : TaskId) :
    upd f t v u = .dead ↔ f u = .dead := by
  by_cases h : u = t
  · subst h; simp [hv, ht]
  · rw [upd_other _ _ h]

theorem coupled_step {s s' : Sys} (hc : Coupled s) (hI : IpcInv s.i) (h : SysStep s s') : Coupled s' := by
  cases h with
  | life _ _ hc' => exact hc'
  | sendRoom _ _ _ _ hr hl hroom => exact coupled_ipc hc rfl rfl (fun _ => wakeRecv_dead)
  | kernelSend _ _ => exact coupled_ipc hc rfl rfl (fun _ => wakeRecv_dead)
  | sendFull _ _ _ _ hr hl hfull =>
    exact coupled_ipc hc rfl rfl (upd_run_dead (by simp) (by rw [hr]; simp))
  | @call t e m _ _ _ _ _ _ hr hl hroom =>
    refine coupled_ipc hc rfl rfl (fun u => ?_)
    by_cases h : u = t
    · subst h; simp [hr]
    · show upd (fun u => wakeRecv e (s.i.run u)) t (.awaiting e) u = .dead ↔ _
      rw [upd_other _ _ h]; exact wakeRecv_dead
  | reply ha => exact coupled_ipc hc rfl rfl (upd_run_dead (by simp) (by rw [ha]; simp))
  | recvEmpty _ _ _ hr hl hq => exact coupled_ipc hc rfl rfl (upd_run_dead (by simp) (by rw [hr]; simp))
  | recvNone _ _ _ hr hq hnone => exact coupled_ipc hc rfl rfl (fun _ => Iff.rfl)
  | @recvPromote t u e m m' rest _ _ _ _ _ hr hq hb _ =>
    have hs : s.i.run u = .sending e := (hI.blkRun u e).2 ⟨m', hb⟩
    exact coupled_ipc hc rfl rfl (upd_run_dead (by simp) (by rw [hs]; simp))

theorem coupled_star {a b : Sys} (h : SysStar a b) (hc : Coupled a) (hI : IpcInv a.i) : Coupled b := by
  induction h with
  | refl => exact hc
  | tail hab hs ih => exact coupled_step ih (ipcInv_star (sysStar_proj hab).2 hI) hs

/-- In every state the joined kernel reaches, the capability side and the IPC side agree on which tasks are alive
and which endpoints are alive. -/
theorem join_coupled {s : Sys} (h : SysReachable s) : Coupled s :=
  coupled_star h coupled_init ipcInv_init

/-! ## The join never refuses a capability step -/

/-- A capability step that changes no task's liveness and no endpoint's record keeps the agreement, with no IPC
step at all. -/
theorem coupled_capOnly {s : Sys} {c' : State} (hc : Coupled s)
    (hlive : ∀ t, (c'.tasks t).live = (s.c.tasks t).live)
    (hres : ∀ e, isEndpoint e → c'.res e = s.c.res e) : Coupled ⟨c', s.i⟩ where
  ep := by
    intro e; show s.i.live e = true ↔ _
    rw [hc.ep e]; constructor
    · rintro ⟨he, rec, hr, hl⟩; exact ⟨he, rec, by rw [hres e he]; exact hr, hl⟩
    · rintro ⟨he, rec, hr, hl⟩; exact ⟨he, rec, by rw [← hres e he]; exact hr, hl⟩
  task := by intro t; show (c'.tasks t).live = true ↔ _; rw [hlive t]; exact hc.task t
  gen := by
    intro e h
    obtain ⟨he, _⟩ := (hc.ep e).1 h
    show ∃ rec, c'.res e = some rec ∧ rec.gen = s.i.gen e
    rw [hres e he]; exact hc.gen e h

/-- In a state where IPC sees endpoint `e` dead, no task has a send record naming it, so `register` wakes nobody. -/
theorem no_blk_on {i : Ipc} (hI : IpcInv i) {e : ResId} (hdead : i.live e = false) (u : TaskId) :
    (i.blk u).map Prod.fst ≠ some e := by
  cases hb : i.blk u with
  | none => simp
  | some p =>
    obtain ⟨e', m⟩ := p
    simp only [Option.map_some, ne_eq, Option.some.injEq]
    intro he; subst he
    exact register_finds_none hI hdead u m hb

/-- An endpoint the capability model may hand to a new task (`EpFree`) is dead to IPC. -/
theorem free_dead {s : Sys} (hc : Coupled s) {e : ResId} (hfree : EpFree s.c e) : s.i.live e = false := by
  cases hle : s.i.live e with
  | false => rfl
  | true =>
    exfalso
    obtain ⟨_, rec, hr, hl⟩ := (hc.ep e).1 hle
    rcases hfree.2.1 with hn | ⟨rec', hr', hd⟩
    · rw [hn] at hr; cases hr
    · rw [hr'] at hr; cases hr; rw [hd] at hl; cases hl

/-- A task slot the capability model sees dead, IPC sees dead. -/
theorem notlive_dead {s : Sys} (hc : Coupled s) {u : TaskId} (hu : (s.c.tasks u).live = false) :
    s.i.run u = .dead := by
  by_cases h : s.i.run u = .dead
  · exact h
  · have := (hc.task u).2 h; rw [hu] at this; cases this

/-- The IPC state after a spawn of task `u` with endpoint `e`: `u` is ready, `e` is alive and empty, nobody else
changes. -/
theorem spawn_ipc_run {i : Ipc} (hI : IpcInv i) {e : ResId} {g : Nat} (hdead : i.live e = false) (u x : TaskId) :
    ((i.spawnAt u).regAt e g).run x = upd i.run u .ready x := by
  show (if (i.blk x).map Prod.fst = some e then Run.ready else upd i.run u .ready x) = _
  simp only [no_blk_on hI hdead x, ↓reduceIte]

/-- A capability step that brings task `u` to life with its endpoint `e` - a spawn, or the supervisor's creation -
joins with `u` spawned and `e` registered on the IPC side, and the two still agree. -/
theorem birth_joins {s : Sys} (h : SysReachable s) {c' : State} (hst : Step s.c c') {u : TaskId} {e : ResId}
    (hu : (s.c.tasks u).live = false) (hfree : EpFree s.c e)
    (hres : ∀ x, c'.res x = upd s.c.res e (some ⟨s.c.counter, .alive⟩) x)
    (hlive : ∀ x, (c'.tasks x).live = if x = u then true else (s.c.tasks x).live) :
    SysStep s ⟨c', (s.i.spawnAt u).regAt e s.c.counter⟩ := by
  have hc := join_coupled h
  have hJ := ipcInv_reachable (join_ipc_reachable h)
  have hud := notlive_dead hc hu
  have hed := free_dead hc hfree
  refine SysStep.life hst
    (LifeStar.tail (LifeStar.tail (LifeStar.refl _) (LifeStep.spawnTask hud)) (LifeStep.register hed)) ⟨?_, ?_, ?_⟩
  · intro x
    show upd s.i.live e true x = true ↔ (isEndpoint x ∧ ∃ rec, c'.res x = some rec ∧ rec.live = .alive)
    rw [hres x]
    by_cases hx : x = e
    · subst hx; simp [hfree.1]
    · rw [upd_other _ _ hx, upd_other _ _ hx]; exact hc.ep x
  · intro x
    show (c'.tasks x).live = true ↔ ((s.i.spawnAt u).regAt e s.c.counter).run x ≠ .dead
    rw [spawn_ipc_run hJ hed u x, hlive x]
    by_cases hxu : x = u
    · subst hxu; simp
    · simp only [hxu, ↓reduceIte]; rw [upd_other _ _ hxu]; exact hc.task x
  · intro x hx
    show ∃ rec, c'.res x = some rec ∧ rec.gen = upd s.i.gen e s.c.counter x
    rw [hres x]
    by_cases hxe : x = e
    · subst hxe; simp
    · rw [upd_other _ _ hxe, upd_other _ _ hxe]
      have hx' : s.i.live x = true := by simpa [Ipc.regAt, Ipc.spawnAt, upd, hxe] using hx
      exact hc.gen x hx'

/-- The IPC side of a death, concretely: when the capability model ends task `t`, whose endpoint is `e`, IPC ends `e`
and then `t`, and the two still agree. (`join_follows_cap_step` uses it; a test can name the state it reaches.) -/
theorem death_coupled {s : Sys} (h : SysReachable s) {t : TaskId} {e : ResId} (ge cn : Nat) (dg : ResId → Nat)
    (hep : (s.c.tasks t).ep = some e) :
    Coupled ⟨killState s.c t ge cn dg, (s.i.killEpAt e).killTaskAt t⟩ := by
  have hc := join_coupled h
  have hI := inv_reachable (join_cap_reachable h)
  refine ⟨?_, ?_, ?_⟩
  · intro x
    show upd s.i.live e false x = true ↔
      (isEndpoint x ∧ ∃ rec, killRes s.c t ge dg x = some rec ∧ rec.live = .alive)
    by_cases hx : x = e
    · subst hx
      have : killRes s.c t ge dg x = (s.c.res x).map (fun _ => ⟨ge, .dead⟩) := by simp [killRes, hep]
      rw [this]; simp
    · rw [upd_other _ _ hx]
      by_cases ho : s.c.owner x = some e
      · have hdel : isDelegated x := hI.ownerDel x e ho
        have hne : ¬ isEndpoint x := fun he => endpoint_not_delegated he hdel
        rw [hc.ep x]; simp [hne]
      · have : killRes s.c t ge dg x = s.c.res x := by simp [killRes, hep, hx, ho]
        rw [this]; exact hc.ep x
  · intro x
    show (upd s.c.tasks t Task.empty x).live = true ↔ upd (fun u => wakeOn e (s.i.run u)) t .dead x ≠ .dead
    by_cases hx : x = t
    · subst hx; simp [Task.empty]
    · rw [upd_other _ _ hx, upd_other _ _ hx]
      exact (hc.task x).trans (not_congr wakeOn_dead.symm)
  · intro x hx
    have hx0 : upd s.i.live e false x = true := hx
    by_cases hxe : x = e
    · subst hxe; simp at hx0
    · rw [upd_other _ _ hxe] at hx0
      show ∃ rec, killRes s.c t ge dg x = some rec ∧ rec.gen = upd s.i.gen e (s.i.gen e + 1) x
      rw [upd_other _ _ hxe]
      have hex : isEndpoint x := ((hc.ep x).1 hx0).1
      have ho : s.c.owner x ≠ some e := fun ho => endpoint_not_delegated hex (hI.ownerDel x e ho)
      have : killRes s.c t ge dg x = s.c.res x := by simp [killRes, hep, hxe, ho]
      rw [this]; exact hc.gen x hx0

theorem join_follows_cap_step {s : Sys} (h : SysReachable s) {c' : State} (hst : Step s.c c') :
    ∃ i', SysStep s ⟨c', i'⟩ := by
  have hc := join_coupled h
  have hI := inv_reachable (join_cap_reachable h)
  have hJ := ipcInv_reachable (join_ipc_reachable h)
  have hstep := hst
  cases hst with
  | refuse => exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (fun _ => rfl) (fun _ _ => rfl))⟩
  | derive t i j cp once _ _ _ =>
    exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (by intro v; simp) (by intro x _; simp))⟩
  | remove t i _ =>
    exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (by intro v; simp) (by intro x _; simp))⟩
  | spendOnce t k cp _ _ =>
    exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (by intro v; simp) (by intro x _; simp))⟩
  | transfer t u k i j cp g _ _ _ _ _ _ _ =>
    exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (by intro v; simp) (by intro x _; simp))⟩
  | transferDrop t k i cp g _ _ _ =>
    exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (by intro v; simp) (by intro x _; simp))⟩
  | acquire t j n r rec m _ _ _ _ _ _ =>
    exact ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc (by intro v; simp) (by intro x _; simp))⟩
  | resourceMint t j e r m g _ _ _ hdel _ _ _ _ =>
    refine ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc ?_ ?_)⟩
    · intro v; simp [State.setRes]
    · intro x hx
      have : x ≠ r := fun h' => endpoint_not_delegated hx (h' ▸ hdel)
      simp [State.setRes, upd, this]
  | resourceRevoke t e r rec _ _ hown _ _ _ _ =>
    have hdel : isDelegated r := hI.ownerDel r e hown
    refine ⟨_, SysStep.life hstep (LifeStar.refl _) (coupled_capOnly hc ?_ ?_)⟩
    · intro v; simp [State.setRes]
    · intro x hx
      have : x ≠ r := fun h' => endpoint_not_delegated hx (h' ▸ hdel)
      simp [State.setRes, upd, this]
  | kill t ge cn dg hl hK =>
    cases hep : (s.c.tasks t).ep with
    | none =>
      refine ⟨s.i.killTaskAt t, SysStep.life hstep (LifeStar.tail (LifeStar.refl _) LifeStep.killTask) ?_⟩
      refine ⟨?_, ?_, ?_⟩
      · intro x
        show s.i.live x = true ↔ (isEndpoint x ∧ ∃ rec, killRes s.c t ge dg x = some rec ∧ rec.live = .alive)
        have : killRes s.c t ge dg x = s.c.res x := by simp [killRes, hep]
        rw [this]; exact hc.ep x
      · intro x
        show (upd s.c.tasks t Task.empty x).live = true ↔ upd s.i.run t .dead x ≠ .dead
        by_cases hx : x = t
        · subst hx; simp [Task.empty]
        · rw [upd_other _ _ hx, upd_other _ _ hx]; exact hc.task x
      · intro x hx
        show ∃ rec, killRes s.c t ge dg x = some rec ∧ rec.gen = s.i.gen x
        have : killRes s.c t ge dg x = s.c.res x := by simp [killRes, hep]
        rw [this]; exact hc.gen x hx
    | some e =>
      exact ⟨(s.i.killEpAt e).killTaskAt t,
        SysStep.life hstep (LifeStar.tail (LifeStar.tail (LifeStar.refl _) LifeStep.killEp) LifeStep.killTask)
          (death_coupled h ge cn dg hep)⟩
  | spawn t u i j sc e nm peers P ct _ _ _ hu hut hfree _ _ _ _ _ =>
    refine ⟨_, birth_joins h hstep hu hfree (fun _ => rfl) ?_⟩
    intro x
    by_cases hxt : x = t
    · subst hxt; simp [upd, Ne.symm hut]
    · by_cases hxu : x = u
      · subst hxu; simp [upd, hxt]
      · simp [upd, hxt, hxu]
  | supervisor u e ct _ hu hfree _ _ =>
    refine ⟨_, birth_joins h hstep hu hfree (fun _ => rfl) ?_⟩
    intro x
    by_cases hxu : x = u
    · subst hxu; simp
    · simp [upd, hxu]

/-! ## Authority: the capability check is the gate on every message -/

/-- A capability that passes the kernel's check names an endpoint IPC sees alive. So the kernel's one generation
check (CLAUDE.md 7.5) also answers "is the endpoint alive?" - the send-during-restart race of 8.7 is closed by
the same comparison. -/
theorem authorised_target_live {s : Sys} (h : SysReachable s) {t : TaskId} {k : Slot} {need : Rights} {cp : Cap}
    (hv : Valid s.c t k need cp) (hep : isEndpoint cp.rid) : s.i.live cp.rid = true := by
  obtain ⟨_, _, rec, hr, hl, _, _⟩ := hv
  exact ((join_coupled h).ep cp.rid).2 ⟨hep, rec, hr, hl⟩

/-- Discovery report 7.2: the two generations agree whenever it matters. A capability that passes the kernel's
check names an endpoint whose ROUTING entry is alive at the capability's generation - so the send path's second
check (`check_live`) never refuses what the capability check allowed, and a stale capability, which the first check
refuses, the second refuses too. -/
theorem routing_check_agrees {s : Sys} (h : SysReachable s) {t : TaskId} {k : Slot} {need : Rights} {cp : Cap}
    (hv : Valid s.c t k need cp) (hep : isEndpoint cp.rid) : s.i.live cp.rid = true ∧ s.i.gen cp.rid = cp.gen := by
  have hc := join_coupled h
  have hl := authorised_target_live h hv hep
  obtain ⟨_, _, rec, hr, _, hg, _⟩ := hv
  obtain ⟨rec', hr', hg'⟩ := hc.gen cp.rid hl
  rw [hr] at hr'; cases hr'
  exact ⟨hl, by rw [← hg', hg]⟩

theorem lifeStep_len {a b : Ipc} (h : LifeStep a b) (e : ResId) : (b.q e).length ≤ (a.q e).length := by
  cases h with
  | @register e' _ _ =>
    show (upd _ e' [] e).length ≤ _
    by_cases hx : e = e'
    · subst hx; simp
    · rw [upd_other _ _ hx]; exact Nat.le_refl _
  | @killEp e' =>
    show (upd _ e' [] e).length ≤ _
    by_cases hx : e = e'
    · subst hx; simp
    · rw [upd_other _ _ hx]; exact Nat.le_refl _
  | killTask => exact Nat.le_refl _
  | spawnTask _ => exact Nat.le_refl _

theorem lifeStar_len {a b : Ipc} (h : LifeStar a b) (e : ResId) : (b.q e).length ≤ (a.q e).length := by
  induction h with
  | refl => exact Nat.le_refl _
  | tail _ hs ih => exact Nat.le_trans (lifeStep_len hs e) ih

theorem dropOn_some_of {e : ResId} {o : Option (ResId × Msg)} {x : ResId × Msg} (h : dropOn e o = some x) :
    o = some x := by
  cases o with
  | none => simp [dropOn] at h
  | some p =>
    obtain ⟨e', m⟩ := p
    simp only [dropOn] at h
    split at h
    · cases h
    · exact h

theorem lifeStep_blk {a b : Ipc} (h : LifeStep a b) {u : TaskId} {x : ResId × Msg} (hb : b.blk u = some x) :
    a.blk u = some x := by
  cases h with
  | register _ => exact dropOn_some_of hb
  | killEp => exact dropOn_some_of hb
  | @killTask t =>
    by_cases hu : u = t
    · subst hu; simp [Ipc.killTaskAt] at hb
    · simpa [Ipc.killTaskAt, upd, hu] using hb
  | spawnTask _ => exact hb

theorem lifeStar_blk {a b : Ipc} (h : LifeStar a b) {u : TaskId} {x : ResId × Msg} (hb : b.blk u = some x) :
    a.blk u = some x := by
  induction h with
  | refl => exact hb
  | tail _ hs ih => exact ih (lifeStep_blk hs hb)

/-- CAP-L6, for messages: an endpoint's queue grows only by a send from a task that holds, at that moment, a
valid SEND capability for that endpoint - or by a message the KERNEL makes (an interrupt event, a death notice),
which no task's authority stands behind. A death, a spawn, a receive or a reply never adds a message. -/
theorem message_needs_send_cap {s s' : Sys} (h : SysStep s s') {e : ResId}
    (hgrow : (s.i.q e).length < (s'.i.q e).length) :
    (∃ t k cp, Valid s.c t k SEND cp ∧ cp.rid = e) ∨ (∃ m, s'.i.q e = s.i.q e ++ [m] ∧ s'.c = s.c) := by
  cases h with
  | life _ hi _ => exact absurd hgrow (Nat.not_lt.2 (lifeStar_len hi e))
  | @kernelSend e0 m0 _ _ =>
    by_cases hx : e = e0
    · subst hx; exact Or.inr ⟨m0, by simp, rfl⟩
    · simp [upd, hx] at hgrow
  | @sendRoom t e0 m k cp hv he _ _ _ _ _ =>
    by_cases hx : e = e0
    · subst hx; exact Or.inl ⟨t, k, cp, hv, he⟩
    · simp [upd, hx] at hgrow
  | sendFull _ _ _ _ _ _ _ => exact absurd hgrow (Nat.lt_irrefl _)
  | @call t e0 m k cp hv he _ _ _ _ _ =>
    by_cases hx : e = e0
    · subst hx; exact Or.inl ⟨t, k, cp, hv, he⟩
    · simp [upd, hx] at hgrow
  | reply _ => exact absurd hgrow (Nat.lt_irrefl _)
  | recvEmpty _ _ _ _ _ _ => exact absurd hgrow (Nat.lt_irrefl _)
  | @recvNone t e0 m rest _ _ _ _ _ _ hq _ =>
    by_cases hx : e = e0
    · subst hx; simp [hq] at hgrow; omega
    · simp [upd, hx] at hgrow
  | @recvPromote t u e0 m m' rest _ _ _ _ _ _ hq _ _ =>
    by_cases hx : e = e0
    · subst hx; simp [hq] at hgrow
    · simp [upd, hx] at hgrow

/-- CAP-L6, for blocked sends: a task comes to wait blocked on an endpoint only by a send it was authorised to
make - a valid SEND capability for that endpoint, held at that moment. -/
theorem blocked_needs_send_cap {s s' : Sys} (h : SysStep s s') {u : TaskId} {e : ResId} {m : Msg}
    (hnew : s'.i.blk u = some (e, m)) (hold : s.i.blk u ≠ some (e, m)) :
    ∃ t k cp, Valid s.c t k SEND cp ∧ cp.rid = e := by
  cases h with
  | life _ hi _ => exact absurd (lifeStar_blk hi hnew) hold
  | @sendFull t e0 m0 k cp hv he _ _ _ _ _ =>
    by_cases hx : u = t
    · subst hx
      simp only [upd_same, Option.some.injEq, Prod.mk.injEq] at hnew
      obtain ⟨rfl, rfl⟩ := hnew
      exact ⟨u, k, cp, hv, he⟩
    · exact absurd (by simpa [upd, hx] using hnew) hold
  | sendRoom _ _ _ _ _ _ _ => exact absurd hnew hold
  | kernelSend _ _ => exact absurd hnew hold
  | call _ _ _ _ _ _ _ => exact absurd hnew hold
  | reply _ => exact absurd hnew hold
  | recvEmpty _ _ _ _ _ _ => exact absurd hnew hold
  | recvNone _ _ _ _ _ _ => exact absurd hnew hold
  | @recvPromote t u0 e0 m0 m' rest _ _ _ _ _ _ _ _ _ =>
    by_cases hx : u = u0
    · subst hx; simp at hnew
    · exact absurd (by simpa [upd, hx] using hnew) hold

end MISCIS
