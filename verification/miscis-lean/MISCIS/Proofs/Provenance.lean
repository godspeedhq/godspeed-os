/-
  MISCIS/Proofs/Provenance.lean - every capability has an origin (CAP-L1).

  Discovery report, CAP-L1: "Every capability any task holds was created by one of an enumerated list of mint sites,
  each with its stated condition, or copied, moved or narrowed from one it already held." This is "no ambient
  authority" stated as mathematics: authority appears only where the kernel's rules say it may.

  Stated one step at a time (`provenance_step`): after ANY step, every capability a live task holds is either
  - `Copied`: a capability some live task held before, on the same resource at the same generation, with rights
    no wider (ONCE may be added, which only takes away), and held WITH GRANT if it came from another task; this
    covers keeping, `DeriveCap`, a transfer, a ONCE cap spent, and a spawn's installs; or
  - `Minted`: made by one of seven sites, each with the condition it checks in the state BEFORE the step.

  At boot no task holds anything (`provenance_init`), so by induction every capability in every reachable state
  descends, step by step, from these seven sites. The list is the obligation's: if the code had an eighth way to
  create authority, the step that models it could not be proved here.
-/
import MISCIS.Proofs.Capabilities

namespace MISCIS
open Rights

/-- A capability task `t` holds that a live task already held: the same resource and generation, rights no wider
(ONCE may be added, which only limits), and - if it came from ANOTHER task - held there with GRANT. -/
def Copied (s : State) (t : TaskId) (c : Cap) : Prop :=
  ∃ u j c0, (s.tasks u).live = true ∧ (s.tasks u).caps j = some c0 ∧ c0.rid = c.rid ∧ c0.gen = c.gen ∧
    Rights.sub c.rights (c0.rights ||| ONCE) ∧ (u = t ∨ Rights.has c0.rights GRANT)

/-- The eight sites where the kernel makes authority that no task held, each with its condition, read in the
state before the step. -/
inductive Minted (s : State) : Cap → Prop
  /-- Every spawned task's log capability (`task/mod.rs:1592`). -/
  | logWrite : Minted s ⟨LOG_WRITE, WRITE, 0⟩
  /-- DEVICE_POWER, by the device class a spawn grants (`task/mod.rs:1924-1936`). -/
  | devicePower : Minted s ⟨DEVICE_POWER, WRITE, 0⟩
  /-- DEVICE_PORT, by the device class a spawn grants, where the device is reached through I/O ports. -/
  | devicePort : Minted s ⟨DEVICE_PORT, WRITE, 0⟩
  /-- A capability for a FRESH endpoint, at the counter's next generation: the new task's own (RECV, and
  SEND|GRANT to itself), and the one `SpawnImage` returns to the spawner. The endpoint was free before. -/
  | freshEndpoint {e : ResId} {r : Rights} (hfree : EpFree s e) (hr : r = RECV ∨ r = SEND ||| GRANT) :
      Minted s ⟨e, r, s.counter⟩
  /-- A privilege a spawn request names: only one the supervisor may delegate (or the console read), and only
  when the spawner holds it with GRANT (`privileges_caller_lacks`). -/
  | delegated {p : ResId} {t : TaskId} (hp : p ∈ delegatable ∨ p = CONSOLE_READ) (hh : Holds s t p GRANT) :
      Minted s ⟨p, privRight p, 0⟩
  /-- SEND (with or without GRANT) to an endpoint the name directory points at, at that endpoint's generation:
  `AcquireSendCap`, and a spawn's send peers. A spawn's peers are NOT checked against anything the spawner holds
  (discovery report, section 12); the authority comes from holding IMAGE_SPAWN. -/
  | directory {n : Name} {r : ResId} {rec : Rec} {m : Rights} (hd : s.dir n = some r) (hr : s.res r = some rec)
      (hm : m = SEND ∨ m = SEND ||| GRANT) : Minted s ⟨r, m, rec.gen⟩
  /-- `ResourceMint`: a delegated id with no owner, rights within READ|WRITE|GRANT, at a generation above any the id
  had before. -/
  | resource {r : ResId} {m : Rights} {g : Nat} (hdel : isDelegated r) (hfree : s.owner r = none)
      (hm : Rights.sub m (READ ||| WRITE ||| GRANT)) (hg : ∀ rec, s.res r = some rec → rec.gen < g) : Minted s ⟨r, m, g⟩
  /-- The supervisor's catalogue, and only when no supervisor is alive (`spawn_supervisor`,
  `poll_supervisor_respawn`). -/
  | catalogue {e : ResId} {c : Cap} (hnone : ∀ v, (s.tasks v).live = true → (s.tasks v).isSup = false)
      (hfree : EpFree s e) (hc : SupEntry e s.counter c) : Minted s c

/-! ## Rights facts -/

theorem sub_or_once (r : Rights) : Rights.sub r (r ||| ONCE) := by
  unfold Rights.sub; apply BitVec.eq_of_getLsbD_eq; intro i _
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_or]
  cases r.getLsbD i <;> simp

theorem once_sub (r : Rights) : Rights.sub ONCE (r ||| ONCE) := by
  unfold Rights.sub; apply BitVec.eq_of_getLsbD_eq; intro i _
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_or]
  cases ONCE.getLsbD i <;> cases r.getLsbD i <;> simp

theorem sub_or_once_of_sub {a b : Rights} (h : Rights.sub a b) : Rights.sub a (b ||| ONCE) := by
  unfold Rights.sub at h ⊢; apply BitVec.eq_of_getLsbD_eq; intro i hi
  have hb := congrArg (fun x => x.getLsbD i) h
  simp only [BitVec.getLsbD_and] at hb
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_or]
  cases ha : a.getLsbD i <;> cases hbb : b.getLsbD i <;> simp_all

/-! ## Helpers -/

theorem copied_of_held {s : State} {t : TaskId} {i : Slot} {c : Cap} (hl : (s.tasks t).live = true)
    (hc : (s.tasks t).caps i = some c) : Copied s t c :=
  ⟨t, i, c, hl, hc, rfl, rfl, sub_or_once _, Or.inl rfl⟩

/-- A capability held with GRANT, given to any task. -/
theorem copied_granted {s : State} {u t : TaskId} {i : Slot} {g c : Cap} (hv : Valid s u i GRANT g)
    (hr : g.rid = c.rid) (hgen : g.gen = c.gen) (hs : Rights.sub c.rights (g.rights ||| ONCE)) : Copied s t c := by
  obtain ⟨hl, hc, _, _, _, _, hgr⟩ := hv
  exact ⟨u, i, g, hl, hc, hr, hgen, hs, Or.inr hgr⟩

/-- After `setCap`, a capability is the one written, in the slot written, or one already held there. -/
theorem held_after_setCap {s : State} {t : TaskId} {i : Slot} {o : Option Cap} {u : TaskId} {k : Slot} {c : Cap}
    (hl : ((s.setCap t i o).tasks u).live = true) (hc : ((s.setCap t i o).tasks u).caps k = some c) :
    (u = t ∧ o = some c) ∨ Copied s u c := by
  rcases setCap_caps hc with ⟨hu, _, ho⟩ | hold
  · exact Or.inl ⟨hu, ho⟩
  · exact Or.inr (copied_of_held (by simpa using hl) hold)

/-- At boot no task holds anything. -/
theorem provenance_init {t : TaskId} {i : Slot} {c : Cap} : (init.tasks t).caps i ≠ some c := by
  simp [init, Task.empty]

/-- CAP-L1, one step at a time: after any step, every capability a live task holds was already held (copied,
moved or narrowed from one with the same resource and generation, no wider), or was made at one of the seven
mint sites, under that site's condition in the state before the step. -/
theorem provenance_step {s s' : State} (h : Step s s') {t : TaskId} {i : Slot} {c : Cap}
    (hl : (s'.tasks t).live = true) (hc : (s'.tasks t).caps i = some c) : Copied s t c ∨ Minted s c := by
  cases h with
  | refuse => exact Or.inl (copied_of_held hl hc)
  | derive u k j c0 once hv _ _ =>
    rcases held_after_setCap hl hc with ho | hcp
    · obtain ⟨rfl, ho⟩ := ho; cases ho
      exact Or.inl ⟨t, k, c0, hv.1, hv.2.1, rfl, rfl, derive_sub _ _, Or.inl rfl⟩
    · exact Or.inl hcp
  | remove u k _ =>
    rcases held_after_setCap hl hc with ⟨_, ho⟩ | hcp
    · cases ho
    · exact Or.inl hcp
  | spendOnce u k e hv _ =>
    rcases held_after_setCap hl hc with ho | hcp
    · obtain ⟨rfl, ho⟩ := ho; cases ho
      exact Or.inl ⟨t, k, e, hv.1, hv.2.1, rfl, rfl, once_sub _, Or.inl rfl⟩
    · exact Or.inl hcp
  | transfer u v k i' j e g b _ hg _ _ _ _ =>
    rcases held_after_setCap hl hc with ho | hcp
    · obtain ⟨_, ho⟩ := ho; cases ho
      exact Or.inl (copied_granted hg (narrowRecv_rid (onceIf b g)).symm (narrowRecv_gen (onceIf b g)).symm
        (transfer_sub g b))
    · obtain ⟨w, j', c0, hw, hcw, hr, hg', hs, hwho⟩ := hcp
      rcases setCap_caps hcw with ⟨_, _, ho⟩ | hold
      · cases ho
      · exact Or.inl ⟨w, j', c0, by simpa using hw, hold, hr, hg', hs, hwho⟩
  | transferDrop u k i' e g _ _ _ =>
    rcases held_after_setCap hl hc with ⟨_, ho⟩ | hcp
    · cases ho
    · exact Or.inl hcp
  | acquire u j n r rec m _ _ hd hr hm _ =>
    rcases held_after_setCap hl hc with ⟨_, ho⟩ | hcp
    · cases ho
      refine Or.inr (Minted.directory hd hr ?_)
      rcases hm with hm | ⟨hm, _⟩
      · exact Or.inl hm
      · exact Or.inr hm
    · exact Or.inl hcp
  | resourceMint u j e r m g _ _ _ hdel hown hgen _ _ =>
    have hl' : (((s.setRes r ⟨g, .alive⟩).setCap u j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩)).tasks t).live
        = true := hl
    have hc' : (((s.setRes r ⟨g, .alive⟩).setCap u j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩)).tasks t).caps i
        = some c := hc
    rcases setCap_caps hc' with ⟨_, _, ho⟩ | hold
    · cases ho
      exact Or.inr (Minted.resource hdel hown (resourceMint_sub m) (by
        intro rec hr
        rcases hgen with ⟨h0, _⟩ | ⟨rec', hr', hg'⟩
        · rw [h0] at hr; cases hr
        · rw [hr'] at hr; cases hr; omega))
    · exact Or.inl (copied_of_held (by simpa [State.setRes] using hl') hold)
  | resourceRevoke u e r rec _ _ _ _ _ _ _ => exact Or.inl (copied_of_held hl hc)
  | kill u ge cn dg _ _ =>
    obtain ⟨_, heq⟩ := kill_live hl
    rw [heq] at hl hc
    exact Or.inl (copied_of_held hl hc)
  | spawn u v k j sc e nm peers P ct hv _ _ _ hvu hfree _ _ hP hct _ =>
    by_cases htu : t = u
    · subst htu
      have hc' : upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) i = some c := by
        simpa [upd] using hc
      by_cases hij : i = j
      · subst hij; rw [upd_same] at hc'; cases hc'
        exact Or.inr (Minted.freshEndpoint hfree (Or.inr rfl))
      · rw [upd_other _ _ hij] at hc'
        exact Or.inl (copied_of_held hv.1 hc')
    · by_cases htv : t = v
      · subst htv
        have hc' : ct i = some c := by simpa [upd, htu] using hc
        rcases hct i c hc' with h1 | h2 | h3 | h4 | h4p | ⟨p, hp, h5⟩ | ⟨i', c0, hv', _, hic⟩ | ⟨n, r, rec, hd, hr, h7 | h7⟩
        · subst h1; exact Or.inr Minted.logWrite
        · subst h2; exact Or.inr (Minted.freshEndpoint hfree (Or.inl rfl))
        · subst h3; exact Or.inr (Minted.freshEndpoint hfree (Or.inr rfl))
        · subst h4; exact Or.inr Minted.devicePower
        · subst h4p; exact Or.inr Minted.devicePort
        · subst h5; exact Or.inr (Minted.delegated (hP p hp).1 (hP p hp).2)
        · exact Or.inl (copied_granted hv' (installCopy_rid hic).symm (installCopy_gen hic).symm
            (sub_or_once_of_sub (installCopy_sub hic)))
        · subst h7; exact Or.inr (Minted.directory hd hr (Or.inl rfl))
        · subst h7; exact Or.inr (Minted.directory hd hr (Or.inr rfl))
      · have hl' : (s.tasks t).live = true := by simpa [upd, htu, htv] using hl
        have hc' : (s.tasks t).caps i = some c := by simpa [upd, htu, htv] using hc
        exact Or.inl (copied_of_held hl' hc')
  | supervisor v e ct hnone _ hfree _ hct =>
    by_cases htv : t = v
    · subst htv
      have hc' : ct i = some c := by simpa using hc
      exact Or.inr (Minted.catalogue hnone hfree (hct i c hc'))
    · have hl' : (s.tasks t).live = true := by simpa [upd, htv] using hl
      have hc' : (s.tasks t).caps i = some c := by simpa [upd, htv] using hc
      exact Or.inl (copied_of_held hl' hc')

/-- CAP-L7: a new task's privileges come from somewhere. A task that was not alive before a step, and is after it,
holds a capability on a stable privilege only if it is the log capability, DEVICE_POWER or DEVICE_PORT (minted by
rule), or some live task held that privilege WITH GRANT before the step, or no supervisor was alive (the kernel creating one from
its catalogue). A spawn passes on what the spawner may give, and never mints a privilege. -/
theorem no_privilege_escalation {s s' : State} (hr : Reachable s) (h : Step s s') {u : TaskId} {i : Slot} {c : Cap}
    (hd : (s.tasks u).live = false) (hl : (s'.tasks u).live = true) (hc : (s'.tasks u).caps i = some c)
    (hst : c.rid ∈ stableIds) :
    c.rid = LOG_WRITE ∨ c.rid = DEVICE_POWER ∨ c.rid = DEVICE_PORT ∨ (∃ t, Holds s t c.rid GRANT) ∨
    (∀ v, (s.tasks v).live = true → (s.tasks v).isSup = false) := by
  rcases provenance_step h hl hc with ⟨v, j, c0, hvl, hvc, hrid, _, _, hwho⟩ | hm
  · rcases hwho with rfl | hg
    · rw [hd] at hvl; cases hvl
    · exact Or.inr (Or.inr (Or.inr (Or.inl ⟨v, hvl, j, c0, hvc, hrid, hg⟩)))
  · cases hm with
    | logWrite => exact Or.inl rfl
    | devicePower => exact Or.inr (Or.inl rfl)
    | devicePort => exact Or.inr (Or.inr (Or.inl rfl))
    | freshEndpoint hfree _ => exact absurd hst (endpoint_not_stable hfree.1)
    | delegated _ hh => exact Or.inr (Or.inr (Or.inr (Or.inl ⟨_, hh⟩)))
    | directory hdir _ _ => exact absurd hst (endpoint_not_stable ((inv_reachable hr).dirAlive _ _ hdir).1)
    | resource hdel _ _ _ => exact absurd hst (delegated_not_stable hdel)
    | catalogue hnone _ _ => exact Or.inr (Or.inr (Or.inr (Or.inr hnone)))

end MISCIS
