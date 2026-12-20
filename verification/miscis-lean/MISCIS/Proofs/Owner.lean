/-
  MISCIS/Proofs/Owner.lean - every live endpoint has exactly one owner (CAP-L13), and a name a restart
  re-points resolves to a newer incarnation (CAP-L14).

  These are the claims of two section 22 property tests that no earlier theorem stated (backlog/123):

  - P5, `endpoint_has_one_owner` (CLAUDE.md 8.3): an endpoint whose record is Alive is the own endpoint of exactly
    one live task. `endpoint_one_owner`, from the invariant `EpOwned`, which holds in every reachable state.
  - P8, `restart_resolves_higher_generation` (CLAUDE.md 14.2): when a step makes a name point somewhere new, it
    points at the endpoint of a task that step brought to life, Alive at the counter's value, which is above the
    generation of every endpoint record before the step and of every capability any live task held on one.
    `name_repointed_fresh`. With `stale_never_valid` (CAP-L3), a capability from before the restart authorises
    nothing at the new incarnation, even when the id is reused.

  The model's owner of an endpoint is the task whose `ep` it is (`Task.ep`, the routing entry's owning task in
  `ipc/routing.rs`). A task's second, reply endpoint is not modelled (docs/limitations.md).
-/
import MISCIS.Proofs.Capabilities

namespace MISCIS
open Rights

/-- **EpOwned (CAP-L13).** No two live tasks own one endpoint; a live task's endpoint is Alive; and an Alive
endpoint is owned by a live task. -/
structure EpOwned (s : State) : Prop where
  one   : ∀ t u e, (s.tasks t).live = true → (s.tasks u).live = true →
            (s.tasks t).ep = some e → (s.tasks u).ep = some e → t = u
  alive : ∀ t e, (s.tasks t).live = true → (s.tasks t).ep = some e →
            ∃ rec, s.res e = some rec ∧ rec.live = .alive
  owned : ∀ e rec, isEndpoint e → s.res e = some rec → rec.live = .alive →
            ∃ t, (s.tasks t).live = true ∧ (s.tasks t).ep = some e

theorem epOwned_init : EpOwned init := by
  refine ⟨?_, ?_, ?_⟩
  · intro t u e ht; simp [init, Task.empty] at ht
  · intro t e ht; simp [init, Task.empty] at ht
  · intro e rec he hr
    have : e ∉ stableIds := endpoint_not_stable he
    simp [init, bootRes, this] at hr

/-- A step that keeps every task's life and endpoint, and every endpoint's record, keeps `EpOwned`. -/
theorem epOwned_frame {s s' : State} (hI : Inv s) (hO : EpOwned s)
    (hl : ∀ u, (s'.tasks u).live = (s.tasks u).live) (he : ∀ u, (s'.tasks u).ep = (s.tasks u).ep)
    (hr : ∀ x, isEndpoint x → s'.res x = s.res x) : EpOwned s' := by
  refine ⟨?_, ?_, ?_⟩
  · intro t u e ht hu het heu
    rw [hl] at ht hu; rw [he] at het heu
    exact hO.one t u e ht hu het heu
  · intro t e ht het
    rw [hl] at ht; rw [he] at het
    rw [hr e (hI.epIsEp t ht e het)]
    exact hO.alive t e ht het
  · intro e rec hep hres hal
    rw [hr e hep] at hres
    obtain ⟨t, ht, het⟩ := hO.owned e rec hep hres hal
    exact ⟨t, by rw [hl]; exact ht, by rw [he]; exact het⟩

/-- A death keeps `EpOwned`: the dead task's endpoint ends with it, and nobody else owned it. -/
theorem epOwned_kill {s : State} (hI : Inv s) (hO : EpOwned s) {t : TaskId} {ge c' : Nat} {dg : ResId → Nat}
    (hlive : (s.tasks t).live = true) : EpOwned (killState s t ge c' dg) := by
  refine ⟨?_, ?_, ?_⟩
  · intro a b e ha hb hae hbe
    obtain ⟨_, hta⟩ := kill_live ha
    obtain ⟨_, htb⟩ := kill_live hb
    rw [hta] at ha hae; rw [htb] at hb hbe
    exact hO.one a b e ha hb hae hbe
  · intro u e hu hue
    obtain ⟨hut, htu⟩ := kill_live hu
    rw [htu] at hu hue
    obtain ⟨rec, hr, hal⟩ := hO.alive u e hu hue
    show ∃ rec', killRes s t ge dg e = some rec' ∧ rec'.live = .alive
    rcases killRes_cases s t ge dg e with h | ⟨e', he', hx, _⟩ | ⟨e', _, _, ho, _⟩
    · rw [h]; exact ⟨rec, hr, hal⟩
    · exact absurd (hO.one u t e hu hlive hue (hx ▸ he')) hut
    · exact absurd (hI.ownerDel e e' ho) (endpoint_not_delegated (hI.epIsEp u hu e hue))
  · intro e rec hep hr hal
    change killRes s t ge dg e = some rec at hr
    rcases killRes_cases s t ge dg e with h | ⟨e', he', hx, h⟩ | ⟨e', _, _, ho, _⟩
    · rw [h] at hr
      obtain ⟨u, hu, hue⟩ := hO.owned e rec hep hr hal
      by_cases hut : u = t
      · rw [hut] at hue
        have hk : killRes s t ge dg e = some ⟨ge, .dead⟩ := by simp [killRes, hue, hr]
        rw [h, hr] at hk
        cases hk; cases hal
      · refine ⟨u, ?_, ?_⟩ <;> simp [killState, upd, hut, hu, hue]
    · rw [h] at hr
      cases h0 : s.res e with
      | none => rw [h0] at hr; cases hr
      | some r0 => rw [h0] at hr; simp at hr; subst hr; cases hal
    · exact absurd (hI.ownerDel e e' ho) (endpoint_not_delegated hep)

/-- A step that brings a dead slot `u` to life owning the free endpoint `e`, Alive, and changes no other task's
life or endpoint, keeps `EpOwned`. Spawn and the supervisor's creation are both this. -/
theorem epOwned_new {s s' : State} (hO : EpOwned s) {u : TaskId} {e : ResId} {g : Nat}
    (hud : (s.tasks u).live = false) (hfree : EpFree s e)
    (hres : s'.res = upd s.res e (some ⟨g, .alive⟩))
    (hul : (s'.tasks u).live = true) (hue : (s'.tasks u).ep = some e)
    (hoth : ∀ v, v ≠ u → (s'.tasks v).live = (s.tasks v).live ∧ (s'.tasks v).ep = (s.tasks v).ep) :
    EpOwned s' := by
  have old : ∀ v x, v ≠ u → (s'.tasks v).live = true → (s'.tasks v).ep = some x →
      (s.tasks v).live = true ∧ (s.tasks v).ep = some x ∧ x ≠ e := by
    intro v x hvu hv hx
    obtain ⟨h1, h2⟩ := hoth v hvu
    rw [h1] at hv; rw [h2] at hx
    refine ⟨hv, hx, ?_⟩
    intro hxe; rw [hxe] at hx; exact hfree.2.2 v hv hx
  refine ⟨?_, ?_, ?_⟩
  · intro a b x ha hb hax hbx
    by_cases hau : a = u
    · by_cases hbu : b = u
      · rw [hau, hbu]
      · rw [hau, hue] at hax; cases hax
        exact absurd rfl (old b e hbu hb hbx).2.2
    · by_cases hbu : b = u
      · rw [hbu, hue] at hbx; cases hbx
        exact absurd rfl (old a e hau ha hax).2.2
      · obtain ⟨ha', hax', _⟩ := old a x hau ha hax
        obtain ⟨hb', hbx', _⟩ := old b x hbu hb hbx
        exact hO.one a b x ha' hb' hax' hbx'
  · intro v x hv hvx
    rw [hres]
    by_cases hvu : v = u
    · rw [hvu, hue] at hvx; cases hvx; exact ⟨⟨g, .alive⟩, by simp, rfl⟩
    · obtain ⟨hv', hvx', hxe⟩ := old v x hvu hv hvx
      obtain ⟨rec, hr, hal⟩ := hO.alive v x hv' hvx'
      exact ⟨rec, by rw [upd_other _ _ hxe]; exact hr, hal⟩
  · intro x rec hep hr hal
    rw [hres] at hr
    by_cases hxe : x = e
    · rw [hxe]; exact ⟨u, hul, hue⟩
    · rw [upd_other _ _ hxe] at hr
      obtain ⟨v, hv, hvx⟩ := hO.owned x rec hep hr hal
      have hvu : v ≠ u := by intro h; rw [h, hud] at hv; cases hv
      obtain ⟨h1, h2⟩ := hoth v hvu
      exact ⟨v, by rw [h1]; exact hv, by rw [h2]; exact hvx⟩

/-- Every step keeps `EpOwned`. -/
theorem epOwned_step {s s' : State} (hI : Inv s) (hO : EpOwned s) (h : Step s s') : EpOwned s' := by
  cases h with
  | refuse => exact hO
  | derive t i j c once _ _ _ => exact epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) (fun _ _ => rfl)
  | remove t i _ => exact epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) (fun _ _ => rfl)
  | spendOnce t k e _ _ => exact epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) (fun _ _ => rfl)
  | transfer t u k i j e g b _ _ _ _ _ _ =>
      exact epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) (fun _ _ => rfl)
  | transferDrop t k i e g _ _ _ => exact epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) (fun _ _ => rfl)
  | acquire t j n r rec m _ _ _ _ _ _ =>
      exact epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) (fun _ _ => rfl)
  | resourceMint t j e r m g _ _ _ hdel _ _ _ _ =>
      refine epOwned_frame hI hO (fun _ => by simp) (fun _ => by simp) ?_
      intro x hx
      have hxr : x ≠ r := fun h => endpoint_not_delegated hx (h ▸ hdel)
      show (s.setRes r ⟨g, .alive⟩).res x = s.res x
      rw [setRes_res]; simp [hxr]
  | resourceRevoke t e r rec _ _ hown _ _ _ _ =>
      have hdel := hI.ownerDel r e hown
      refine epOwned_frame hI hO (fun _ => rfl) (fun _ => rfl) ?_
      intro x hx
      have hxr : x ≠ r := fun h => endpoint_not_delegated hx (h ▸ hdel)
      show (s.setRes r _).res x = s.res x
      rw [setRes_res]; simp [hxr]
  | kill t ge c' dg hl _ => exact epOwned_kill hI hO hl
  | spawn t u i j sc e nm peers P ct _ _ _ hud hut hfree _ _ _ _ _ =>
      refine epOwned_new hO hud hfree rfl (by simp [upd, hut]) (by simp [upd, hut]) ?_
      intro v hvu
      by_cases hvt : v = t
      · subst hvt; simp [upd]
      · simp [upd, hvt, hvu]
  | supervisor u e ct _ hud hfree _ _ =>
      refine epOwned_new hO hud hfree rfl (by simp [upd]) (by simp [upd]) ?_
      intro v hvu
      simp [upd, hvu]

theorem epOwned_star {s s' : State} (hr : Reachable s) (hO : EpOwned s) (h : Star s s') : EpOwned s' := by
  induction h with
  | refl => exact hO
  | tail h1 hstep ih => exact epOwned_step (inv_reachable (Star.tail_trans hr h1)) ih hstep

/-- `EpOwned` holds in every reachable state. -/
theorem epOwned_reachable {s : State} (h : Reachable s) : EpOwned s :=
  epOwned_star (s := init) (Star.refl _) epOwned_init h

/-- **P5 (CAP-L13): every live endpoint has exactly one owning task.** An endpoint whose record is Alive is the
own endpoint of a live task, and of no other live task. -/
theorem endpoint_one_owner {s : State} (h : Reachable s) {e : ResId} {rec : Rec} (he : isEndpoint e)
    (hr : s.res e = some rec) (hal : rec.live = .alive) :
    ∃ t, (s.tasks t).live = true ∧ (s.tasks t).ep = some e ∧
      ∀ u, (s.tasks u).live = true → (s.tasks u).ep = some e → u = t := by
  have hO := epOwned_reachable h
  obtain ⟨t, ht, hte⟩ := hO.owned e rec he hr hal
  exact ⟨t, ht, hte, fun u hu hue => hO.one u t e hu ht hue hte⟩

/-- **P8 (CAP-L14): a name a step re-points resolves to a newer incarnation.** If one step makes name `n` point at
`e` where it did not before, that step brought a dead slot to life owning `e`; `e`'s record is Alive at the
counter's value before the step; and that value is above the generation of every endpoint record, and of every
capability on an endpoint any live task held, before the step. A restart is a death and then a spawn under the
same name, so this is the restarted service, and nothing anyone held from before is at its generation. -/
theorem name_repointed_fresh {s s' : State} (hr : Reachable s) (h : Step s s') {n : Name} {e : ResId}
    (hd : s'.dir n = some e) (hne : s.dir n ≠ some e) :
    (∃ u, (s.tasks u).live = false ∧ (s'.tasks u).live = true ∧ (s'.tasks u).ep = some e) ∧
    s'.res e = some ⟨s.counter, .alive⟩ ∧
    (∀ x rec, isEndpoint x → s.res x = some rec → rec.gen < s.counter) ∧
    (∀ t i c, (s.tasks t).live = true → (s.tasks t).caps i = some c → isEndpoint c.rid → c.gen < s.counter) := by
  have hI := inv_reachable hr
  have hcaps : ∀ t i c, (s.tasks t).live = true → (s.tasks t).caps i = some c → isEndpoint c.rid →
      c.gen < s.counter := by
    intro t i c ht hc hep
    obtain ⟨rec, hres, hle⟩ := hI.capGen t ht i c hc
    have := hI.epBelow c.rid rec hep hres
    omega
  cases h with
  | refuse => exact (hne hd).elim
  | derive t i j c once _ _ _ => exact (hne (by simpa using hd)).elim
  | remove t i _ => exact (hne (by simpa using hd)).elim
  | spendOnce t k c _ _ => exact (hne (by simpa using hd)).elim
  | transfer t u k i j c g b _ _ _ _ _ _ => exact (hne (by simpa using hd)).elim
  | transferDrop t k i c g _ _ _ => exact (hne (by simpa using hd)).elim
  | acquire t j m r rec rt _ _ _ _ _ _ => exact (hne (by simpa using hd)).elim
  | resourceMint t j e0 r m g _ _ _ _ _ _ _ _ => exact (hne (by simpa using hd)).elim
  | resourceRevoke t e0 r rec _ _ _ _ _ _ _ => exact (hne hd).elim
  | kill t ge c' dg _ _ =>
      change (if (s.tasks t).ep.isSome ∧ s.dir n = (s.tasks t).ep then none else s.dir n) = some e at hd
      split at hd
      · cases hd
      · exact (hne hd).elim
  | spawn t u i j sc e0 nm peers P ct _ _ _ hud hut _ _ _ _ _ _ =>
      change upd s.dir nm (some e0) n = some e at hd
      by_cases hn : n = nm
      · rw [hn, upd_same] at hd; cases hd
        exact ⟨⟨u, hud, by simp [upd, hut], by simp [upd, hut]⟩, by simp, hI.epBelow, hcaps⟩
      · rw [upd_other _ _ hn] at hd; exact (hne hd).elim
  | supervisor u e0 ct _ hud _ _ _ =>
      change upd s.dir SUPERVISOR_NAME (some e0) n = some e at hd
      by_cases hn : n = SUPERVISOR_NAME
      · rw [hn, upd_same] at hd; cases hd
        exact ⟨⟨u, hud, by simp [upd], by simp [upd]⟩, by simp, hI.epBelow, hcaps⟩
      · rw [upd_other _ _ hn] at hd; exact (hne hd).elim

end MISCIS
