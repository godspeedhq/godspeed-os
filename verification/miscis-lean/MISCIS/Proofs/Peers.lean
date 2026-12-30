/-
  MISCIS/Proofs/Peers.lean - who can send to whom (CAP-L12, backlog/fixed/122).

  `PeerInv` holds in every reachable state (`peerInv_reach`): every live capability a task holds on an endpoint is
  explained by what the task was spawned as (`Justified`), or the task came to hold it at runtime (`obtained`). And
  `given_by_granter`: a task comes to hold one at runtime, unexplained, only because ANOTHER task that held it
  WITH GRANT handed it over. Together: the only tasks that can hold a capability to `x` without someone choosing
  to give them one are `x` itself, the supervisor, the ACQUIRE_ANY rows, and the rows whose peers may name `x`; and
  the only ones that can pass one on without having been obtained it are `x`, the supervisor, the ACQUIRE_ANY rows and
  the PEERS_GRANT rows.
-/
import MISCIS.Peers
import MISCIS.Proofs.Grants

namespace MISCIS
open Rights

/-! ## The ghost layer is the kernel's -/

theorem pstep_gstep {s s' : PState} (h : PStep s s') : GStep s.g s'.g := by
  cases h with
  | other c' hst hn => exact GStep.other s.g c' hst hn
  | spawn r cm t u i j sc e nm peers P ct h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 h11 h12 _ _ =>
      exact GStep.spawn s.g r t u i j sc e nm peers P ct h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 h11 h12
  | supervisor u e ct h1 h2 h3 h4 h5 => exact GStep.supervisor s.g u e ct h1 h2 h3 h4 h5

theorem preach_greach {s : PState} (h : PReach s) : GReach s.g := by
  induction h with
  | init row _ _ _ => exact GReach.init row
  | step _ hs ih => exact GReach.step ih (pstep_gstep hs)

theorem preach_reachable {s : PState} (h : PReach s) : Reachable s.cap := greach_reachable (preach_greach h)

/-! ## The invariant -/

/-- What every reachable state keeps. -/
structure PeerInv (s : PState) : Prop where
  /-- The directory names each endpoint by the name it was spawned under. -/
  dirName : ∀ n r, s.cap.dir n = some r → s.nm r = n
  /-- A task's declared names (what `AcquireSendCap` accepts) are peers its spawn could name. -/
  taskPeers : ∀ u, (s.cap.tasks u).live = true → ∀ n ∈ (s.cap.tasks u).peers, PeerOK (s.row u) (s.cmd u) n
  /-- Every live capability on an endpoint is explained, or was obtained at runtime. -/
  held : ∀ u k c (b : Bool), (s.cap.tasks u).live = true → (s.cap.tasks u).caps k = some c → isEndpoint c.rid →
    Live s.cap c → (b = true → Rights.has c.rights GRANT) → Justified s u c.rid b ∨ s.obtained u c.rid c.gen b

/-! ## What a step that starts no task leaves alone -/

theorem setCap_frame (s : State) (t : TaskId) (i : Slot) (o : Option Cap) (v : TaskId) :
    ((s.setCap t i o).tasks v).ep = (s.tasks v).ep ∧ ((s.setCap t i o).tasks v).isSup = (s.tasks v).isSup ∧
    ((s.setCap t i o).tasks v).peers = (s.tasks v).peers := by
  unfold State.setCap; by_cases h : v = t <;> simp [upd, h]

/-- The frame of a step that brings no task to life: a live task keeps its endpoint, kind and declared names; a
live endpoint capability was live before; the directory only loses entries. -/
theorem frame_other {s s' : State} (hI : Inv s) (hs : Step s s')
    (hn : ∀ v, (s'.tasks v).live = true → (s.tasks v).live = true) :
    (∀ v, (s'.tasks v).live = true → (s'.tasks v).ep = (s.tasks v).ep ∧ (s'.tasks v).isSup = (s.tasks v).isSup ∧
        (s'.tasks v).peers = (s.tasks v).peers) ∧
    (∀ c, isEndpoint c.rid → Live s' c → Live s c) ∧
    (∀ n r, s'.dir n = some r → s.dir n = some r) := by
  cases hs with
  | refuse => exact ⟨fun v _ => ⟨rfl, rfl, rfl⟩, fun _ _ h => h, fun _ _ h => h⟩
  | derive t i j c once _ _ _ => exact ⟨fun v _ => setCap_frame s t j _ v, fun _ _ h => h, fun _ _ h => h⟩
  | remove t i _ => exact ⟨fun v _ => setCap_frame s t i _ v, fun _ _ h => h, fun _ _ h => h⟩
  | spendOnce t k e _ _ => exact ⟨fun v _ => setCap_frame s t k _ v, fun _ _ h => h, fun _ _ h => h⟩
  | transfer t u k i j e g once _ _ _ _ _ _ =>
      refine ⟨fun v _ => ?_, fun _ _ h => h, fun _ _ h => h⟩
      obtain ⟨a1, a2, a3⟩ := setCap_frame (s.setCap t i none) u j (some (narrowRecv (onceIf once g))) v
      obtain ⟨b1, b2, b3⟩ := setCap_frame s t i none v
      exact ⟨a1.trans b1, a2.trans b2, a3.trans b3⟩
  | transferDrop t k i e g _ _ _ => exact ⟨fun v _ => setCap_frame s t i _ v, fun _ _ h => h, fun _ _ h => h⟩
  | acquire t j n r rec m _ _ _ _ _ _ => exact ⟨fun v _ => setCap_frame s t j _ v, fun _ _ h => h, fun _ _ h => h⟩
  | resourceMint t j e r m g _ _ _ hdel _ _ _ _ =>
      refine ⟨fun v _ => setCap_frame (s.setRes r ⟨g, .alive⟩) t j _ v, fun c hc hl => ?_, fun _ _ h => h⟩
      have hne : c.rid ≠ r := fun h => endpoint_not_delegated hc (h ▸ hdel)
      obtain ⟨rec, hr, hlv, hg⟩ := hl
      exact ⟨rec, by simpa [State.setCap, State.setRes, upd, hne] using hr, hlv, hg⟩
  | resourceRevoke t e r rec _ _ ho _ _ _ _ =>
      refine ⟨fun v _ => ⟨rfl, rfl, rfl⟩, fun c hc hl => ?_, fun _ _ h => h⟩
      have hne : c.rid ≠ r := fun h => endpoint_not_delegated hc (h ▸ hI.ownerDel r e ho)
      obtain ⟨rec', hr, hlv, hg⟩ := hl
      exact ⟨rec', by simpa [State.setRes, upd, hne] using hr, hlv, hg⟩
  | kill t ge c' dg _ _ =>
      refine ⟨fun v hv => ?_, fun c _ hl => ?_, fun n r h => ?_⟩
      · by_cases hvt : v = t
        · subst hvt; simp [killState, Task.empty] at hv
        · simp [killState, upd_other _ _ hvt]
      · obtain ⟨rec, hr, hlv, hg⟩ := hl
        simp only [killState] at hr
        rcases killRes_cases s t ge dg c.rid with h1 | ⟨e, _, _, h1⟩ | ⟨e, _, _, _, h1⟩
        · exact ⟨rec, h1 ▸ hr, hlv, hg⟩
        · rw [h1] at hr; cases hx : s.res c.rid <;> rw [hx] at hr <;> simp at hr; subst hr; cases hlv
        · rw [h1] at hr; cases hx : s.res c.rid <;> rw [hx] at hr <;> simp at hr; subst hr; cases hlv
      · simp only [killState] at h; split at h
        · cases h
        · exact h
  | spawn t u i j sc e nm peers P ct _ _ _ hdead hut _ _ _ _ _ _ =>
      have := hn u (by simp [upd_other _ _ hut])
      rw [hdead] at this; cases this
  | supervisor u e ct _ hdead _ _ _ =>
      have := hn u (by simp)
      rw [hdead] at this; cases this

/-- `Live` asks only the resource and the generation. -/
theorem live_of_same {s : State} {c c0 : Cap} (hr : c0.rid = c.rid) (hg : c0.gen = c.gen) (h : Live s c) :
    Live s c0 := by
  obtain ⟨rec, h1, h2, h3⟩ := h; exact ⟨rec, hr ▸ h1, h2, hg ▸ h3⟩

/-! ## Every step keeps it -/

theorem peerInv_other {s : PState} (hI : Inv s.cap) (h : PeerInv s) {c' : State} (hs : Step s.cap c')
    (hn : ∀ v, (c'.tasks v).live = true → (s.cap.tasks v).live = true) :
    PeerInv { s with cap := c',
                     obtained := fun u r g b => s.obtained u r g b ∨
                       (isEndpoint r ∧ HeldAt c' u r g b ∧ ¬ HeldAt s.cap u r g b ∧
                        ¬ Justified { s with cap := c' } u r b) } := by
  obtain ⟨hf, hlive, hdir⟩ := frame_other hI hs hn
  refine ⟨fun n r hd => h.dirName n r (hdir n r hd), fun u hu n hnm => ?_, fun u k c b hu hc he hl hb => ?_⟩
  · rw [(hf u hu).2.2] at hnm; exact h.taskPeers u (hn u hu) n hnm
  · by_cases hold : HeldAt s.cap u c.rid c.gen b
    · obtain ⟨k0, c0, hc0, hr, hg, hb0⟩ := hold
      rcases h.held u k0 c0 b (hn u hu) hc0 (hr ▸ he) (live_of_same hr hg (hlive c he hl)) hb0 with hj | hob
      · left
        obtain ⟨e1, e2, _⟩ := hf u hu
        rw [hr] at hj
        rcases hj with hj | hj | hj | hj
        · exact Or.inl (by simpa [e1] using hj)
        · exact Or.inr (Or.inl (by simpa [e2] using hj))
        · exact Or.inr (Or.inr (Or.inl hj))
        · exact Or.inr (Or.inr (Or.inr hj))
      · right; left; rw [← hr, ← hg]; exact hob
    · by_cases hj : Justified { s with cap := c' } u c.rid b
      · exact Or.inl hj
      · exact Or.inr (Or.inr ⟨he, ⟨k, c, hc, rfl, rfl, hb⟩, hold, hj⟩)

/-- The supervisor alone holds IMAGE_SPAWN, so a spawner is the supervisor. -/
theorem spawner_sup {s : State} (hI : Inv s) {t : TaskId} (h : Holds s t IMAGE_SPAWN WRITE) :
    (s.tasks t).isSup = true := by
  obtain ⟨hl, i, c, hc, hr, _⟩ := h
  exact (hI.imgSpawn t hl i c hc hr).1

/-- A capability a live task held on the free endpoint `e` is not live once `e` is reused. -/
theorem old_not_live {s : State} (hI : Inv s) {e : ResId} (hfree : EpFree s e) {v : TaskId} {k : Slot} {c : Cap}
    (hv : (s.tasks v).live = true) (hc : (s.tasks v).caps k = some c) (he : c.rid = e)
    (hl : c.gen = s.counter) : False := by
  obtain ⟨rec, hr, hle⟩ := hI.capGen v hv k c hc
  have := hI.epBelow c.rid rec (he ▸ hfree.1) hr
  omega

theorem peerInv_spawn {s : PState} (hI : Inv s.cap) (h : PeerInv s) {r : Row} {cm : Bool} {t u : TaskId}
    {j : Slot} {e : ResId} {nm : Name} {peers : List Name} {ct : Slot → Option Cap}
    (himg : Holds s.cap t IMAGE_SPAWN WRITE) (hut : u ≠ t) (hfree : EpFree s.cap e)
    (hpeers : ∀ n ∈ peers, PeerOK r cm n)
    (hct : ∀ k c, ct k = some c → isEndpoint c.rid → c.rid ≠ e → Live s.cap c →
       PeerOK r cm (s.nm c.rid) ∧ (Rights.has c.rights GRANT → peersGrant r = true)) :
    PeerInv { cap := { tasks   := upd (upd s.cap.tasks u ⟨true, false, ct, peers, some e⟩) t
                                    { s.cap.tasks t with
                                      caps := upd (s.cap.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.cap.counter⟩) }
                       res     := upd s.cap.res e (some ⟨s.cap.counter, .alive⟩)
                       counter := s.cap.counter + 1
                       dir     := upd s.cap.dir nm (some e)
                       owner   := s.cap.owner }
              row := upd s.row u r
              cmd := upd s.cmd u cm
              nm  := upd s.nm e nm
              obtained := fun v r' g b => v ≠ u ∧ s.obtained v r' g b } := by
  have hsup := spawner_sup hI himg
  refine ⟨fun n r' hd => ?_, fun v hv n hnm => ?_, fun v k c b hv hc he hl hb => ?_⟩
  · simp only at hd ⊢
    by_cases hn : n = nm
    · subst hn; simp at hd; subst hd; simp
    · rw [upd_other _ _ hn] at hd
      have hne : r' ≠ e := fun h' => (dir_ne_free hI hfree hd) h'
      rw [upd_other _ _ hne]; exact h.dirName n r' hd
  · simp only at hv hnm ⊢
    by_cases hvt : v = t
    · subst hvt; simp only [upd_same] at hv hnm
      rw [upd_other _ _ (Ne.symm hut), upd_other _ _ (Ne.symm hut)]; exact h.taskPeers v hv n hnm
    · by_cases hvu : v = u
      · subst hvu; simp only [upd_other _ _ hvt, upd_same] at hnm; simp only [upd_same]; exact hpeers n hnm
      · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hv hnm ⊢; exact h.taskPeers v hv n hnm
  · simp only at hv hc hl ⊢
    by_cases hvt : v = t
    · subst hvt
      left; right; left; simpa [upd] using hsup
    · by_cases hvu : v = u
      · subst hvu
        simp only [upd_other _ _ hvt, upd_same] at hc ⊢
        unfold Justified
        simp only [upd_other _ _ hvt, upd_same]
        by_cases hce : c.rid = e
        · exact Or.inl (Or.inl (by rw [hce]))
        · have hl' : Live s.cap c := by
            obtain ⟨rec, hr, h2, h3⟩ := hl
            exact ⟨rec, by simpa [upd, hce] using hr, h2, h3⟩
          obtain ⟨hp, hg⟩ := hct k c hc he hce hl'
          left; right; right; right
          rw [upd_other _ _ hce]
          exact ⟨hp, fun hbt => hg (hb hbt)⟩
      · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hv hc
        by_cases hce : c.rid = e
        · exfalso
          obtain ⟨rec, hr, _, h3⟩ := hl
          simp [hce] at hr; subst hr
          exact old_not_live hI hfree hv hc hce h3.symm
        · have hl' : Live s.cap c := by
            obtain ⟨rec, hr, h2, h3⟩ := hl
            exact ⟨rec, by simpa [upd, hce] using hr, h2, h3⟩
          rcases h.held v k c b hv hc he hl' hb with hj | hob
          · left
            unfold Justified at hj ⊢
            simp only [upd_other _ _ hvt, upd_other _ _ hvu, upd_other _ _ hce]
            exact hj
          · exact Or.inr ⟨hvu, hob⟩

theorem peerInv_supervisor {s : PState} (hI : Inv s.cap) (h : PeerInv s) {u : TaskId} {e : ResId}
    {ct : Slot → Option Cap} (hfree : EpFree s.cap e) :
    PeerInv { s with cap := { tasks   := upd s.cap.tasks u ⟨true, true, ct, [], some e⟩
                              res     := upd s.cap.res e (some ⟨s.cap.counter, .alive⟩)
                              counter := s.cap.counter + 1
                              dir     := upd s.cap.dir SUPERVISOR_NAME (some e)
                              owner   := s.cap.owner },
                     nm := upd s.nm e SUPERVISOR_NAME,
                     obtained := fun v r' g b => v ≠ u ∧ s.obtained v r' g b } := by
  refine ⟨fun n r' hd => ?_, fun v hv n hnm => ?_, fun v k c b hv hc he hl hb => ?_⟩
  · simp only at hd ⊢
    by_cases hn : n = SUPERVISOR_NAME
    · subst hn; simp at hd; subst hd; simp
    · rw [upd_other _ _ hn] at hd
      have hne : r' ≠ e := fun h' => (dir_ne_free hI hfree hd) h'
      rw [upd_other _ _ hne]; exact h.dirName n r' hd
  · simp only at hv hnm ⊢
    by_cases hvu : v = u
    · subst hvu; simp at hnm
    · simp only [upd_other _ _ hvu] at hv hnm; exact h.taskPeers v hv n hnm
  · simp only at hv hc hl ⊢
    by_cases hvu : v = u
    · subst hvu; left; unfold Justified; simp
    · simp only [upd_other _ _ hvu] at hv hc
      by_cases hce : c.rid = e
      · exfalso
        obtain ⟨rec, hr, _, h3⟩ := hl
        simp [hce] at hr; subst hr
        exact old_not_live hI hfree hv hc hce h3.symm
      · have hl' : Live s.cap c := by
          obtain ⟨rec, hr, h2, h3⟩ := hl
          exact ⟨rec, by simpa [upd, hce] using hr, h2, h3⟩
        rcases h.held v k c b hv hc he hl' hb with hj | hob
        · left
          unfold Justified at hj ⊢
          simp only [upd_other _ _ hvu, upd_other _ _ hce]
          exact hj
        · exact Or.inr ⟨hvu, hob⟩

theorem peerInv_step {s s' : PState} (hI : Inv s.cap) (h : PeerInv s) (hs : PStep s s') : PeerInv s' := by
  cases hs with
  | other c' hst hn => exact peerInv_other hI h hst hn
  | spawn r cm t u i j sc e nm peers P ct _ _ himg _ hut hfree _ _ _ _ _ _ hpeers hct =>
      exact peerInv_spawn hI h himg hut hfree hpeers hct
  | supervisor u e ct _ _ hfree _ _ => exact peerInv_supervisor hI h hfree

/-- **`PeerInv` holds in every state reached from boot.** -/
theorem peerInv_reach {s : PState} (h : PReach s) : PeerInv s := by
  induction h with
  | init _ _ _ _ =>
      refine ⟨fun n r hd => ?_, fun u hu => ?_, fun u _ _ _ hu => ?_⟩
      · simp [init] at hd
      · simp [init, Task.empty] at hu
      · simp [init, Task.empty] at hu
  | step hr hs ih => exact peerInv_step (inv_reachable (preach_reachable hr)) ih hs

/-! ## What a task obtains at runtime, it was handed -/

theorem heldAt_setCap {s : State} {t : TaskId} {i : Slot} {o : Option Cap} {u : TaskId} {r : ResId} {g : Nat}
    {b : Bool} (h : HeldAt (s.setCap t i o) u r g b) :
    HeldAt s u r g b ∨ (u = t ∧ ∃ c, o = some c ∧ c.rid = r ∧ c.gen = g ∧ (b = true → Rights.has c.rights GRANT)) := by
  obtain ⟨k, c, hc, hr, hg, hb⟩ := h
  unfold State.setCap at hc
  by_cases hut : u = t
  · subst hut
    simp only [upd_same] at hc
    by_cases hki : k = i
    · subst hki; simp only [upd_same] at hc; exact Or.inr ⟨rfl, c, hc, hr, hg, hb⟩
    · rw [upd_other _ _ hki] at hc; exact Or.inl ⟨k, c, hc, hr, hg, hb⟩
  · simp only [upd_other _ _ hut] at hc; exact Or.inl ⟨k, c, hc, hr, hg, hb⟩

/-- **What a task obtains at runtime, another task handed it, holding it with GRANT.** If a step leaves task `u`
with a capability on an endpoint (with GRANT, if `b`) that it did not hold before and that what it was spawned as
does not explain, then some OTHER live task held that endpoint at that generation with GRANT: the step was that
task's `SendWithCap`. Nothing else in the kernel puts an endpoint capability in a task's table unasked. -/
theorem obtained_by_granter {s s' : PState} (hr : PReach s) (hs : PStep s s') {u : TaskId} {r : ResId} {g : Nat}
    {b : Bool} (ho : s'.obtained u r g b) (hno : ¬ s.obtained u r g b) :
    ∃ v k c0, v ≠ u ∧ (s.cap.tasks v).live = true ∧ (s.cap.tasks v).caps k = some c0 ∧ c0.rid = r ∧
      c0.gen = g ∧ Rights.has c0.rights GRANT := by
  have hP := peerInv_reach hr
  cases hs with
  | spawn _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ => exact absurd ho.2 hno
  | supervisor _ _ _ _ _ _ _ _ => exact absurd ho.2 hno
  | other c' hst hn =>
    rcases ho with ho | ⟨he, hnew, hold, hj⟩
    · exact absurd ho hno
    cases hst with
    | refuse => exact absurd hnew hold
    | derive t i j c once hv _ _ =>
        rcases heldAt_setCap hnew with h' | ⟨rfl, c1, hc1, hr1, hg1, _⟩
        · exact absurd h' hold
        · cases hc1
          exact absurd ⟨i, c, hv.2.1, hr1, hg1, fun _ => (hv.2.2.choose_spec).2.2.2⟩ hold
    | remove t i _ =>
        rcases heldAt_setCap hnew with h' | ⟨_, c1, hc1, _⟩
        · exact absurd h' hold
        · cases hc1
    | spendOnce t k e hv _ =>
        rcases heldAt_setCap hnew with h' | ⟨rfl, c1, hc1, hr1, hg1, hb1⟩
        · exact absurd h' hold
        · cases hc1
          cases b
          · exact absurd ⟨k, e, hv.2.1, hr1, hg1, fun h => by cases h⟩ hold
          · exact absurd (hb1 rfl) once_no_grant
    | transfer t u' k i j e g0 once _ hg _ _ _ _ =>
        rcases heldAt_setCap hnew with h' | ⟨rfl, c1, hc1, hr1, hg1, _⟩
        · rcases heldAt_setCap h' with h'' | ⟨_, c2, hc2, _⟩
          · exact absurd h'' hold
          · cases hc2
        · cases hc1
          rw [narrowRecv_rid] at hr1; rw [narrowRecv_gen] at hg1
          have hgr : Rights.has g0.rights GRANT := (hg.2.2.choose_spec).2.2.2
          refine ⟨t, i, g0, fun htu => ?_, hg.1, hg.2.1, hr1, hg1, hgr⟩
          subst htu
          exact hold ⟨i, g0, hg.2.1, hr1, hg1, fun _ => hgr⟩
    | transferDrop t k i e g0 _ _ _ =>
        rcases heldAt_setCap hnew with h' | ⟨_, c1, hc1, _⟩
        · exact absurd h' hold
        · cases hc1
    | acquire t j n r0 rec m hl hpe hd _ hm _ =>
        rcases heldAt_setCap hnew with h' | ⟨rfl, c1, hc1, hr1, _, hb1⟩
        · exact absurd h' hold
        · cases hc1
          simp only at hr1; subst hr1
          exfalso; apply hj
          unfold Justified
          obtain ⟨e1, e2, _⟩ := setCap_frame s.cap u j (some ⟨r0, m, rec.gen⟩) u
          simp only [e1, e2]
          have hacq : Holds s.cap u ACQUIRE_ANY WRITE →
              (s.cap.tasks u).isSup = true ∨ ACQUIRE_ANY ∈ pinned (s.row u) := by
            intro hh
            rcases holder_row (preach_greach hr) (by decide) (Or.inr rfl) hh with ⟨hs, _⟩ | ⟨_, hm'⟩
            · exact Or.inl hs
            · exact Or.inr hm'
          by_cases hh : Holds s.cap u ACQUIRE_ANY WRITE
          · rcases hacq hh with h1 | h1
            · exact Or.inr (Or.inl h1)
            · exact Or.inr (Or.inr (Or.inl h1))
          · rcases hpe with hpe | hpe
            · right; right; right
              refine ⟨?_, fun hbt => ?_⟩
              · rw [hP.dirName n r0 hd]; exact hP.taskPeers u hl n hpe
              · rcases hm with hm | ⟨_, hm⟩
                · subst hm; exact absurd (hb1 hbt) (show ¬ Rights.has SEND GRANT by decide)
                · exact absurd hm hh
            · exact absurd hpe hh
    | resourceMint t j e r0 m g' _ _ _ hdel _ _ _ _ =>
        rcases heldAt_setCap hnew with h' | ⟨_, c1, hc1, hr1, _⟩
        · exact absurd h' hold
        · cases hc1; simp only at hr1; subst hr1
          exact absurd hdel (endpoint_not_delegated he)
    | resourceRevoke t e r0 rec _ _ _ _ _ _ _ => exact absurd hnew hold
    | kill t ge c'' dg _ _ =>
        obtain ⟨k, c, hc, hr1, hg1, hb1⟩ := hnew
        by_cases hut : u = t
        · subst hut; simp [killState, Task.empty] at hc
        · simp only [killState, upd_other _ _ hut] at hc
          exact absurd ⟨k, c, hc, hr1, hg1, hb1⟩ hold
    | spawn t u' i j sc e nm peers P ct _ _ _ hdead hut _ _ _ _ _ _ =>
        have := hn u' (by simp [upd_other _ _ hut])
        rw [hdead] at this; cases this
    | supervisor u' e ct _ hdead _ _ _ =>
        have := hn u' (by simp)
        rw [hdead] at this; cases this

/-! ## Who can send to whom -/

/-- **CAP-L12.** A live task holding a live capability to an endpoint is that endpoint's owner, the supervisor, a
task whose row pins ACQUIRE_ANY, or one whose spawn could name the endpoint as a peer; or it obtained the capability
at runtime, which another task holding it with GRANT handed it (`obtained_by_granter`). -/
theorem endpoint_holder {s : PState} (h : PReach s) {t : TaskId} {k : Slot} {c : Cap}
    (hl : (s.cap.tasks t).live = true) (hc : (s.cap.tasks t).caps k = some c) (he : isEndpoint c.rid)
    (hlv : Live s.cap c) : Justified s t c.rid false ∨ s.obtained t c.rid c.gen false :=
  (peerInv_reach h).held t k c false hl hc he hlv (fun h => by cases h)

/-- **Who can pass one on.** The same, held WITH GRANT: the owner, the supervisor, an ACQUIRE_ANY row, a PEERS_GRANT
row whose spawn could name it; or obtained at runtime from another task holding it with GRANT. -/
theorem endpoint_grant_holder {s : PState} (h : PReach s) {t : TaskId} {k : Slot} {c : Cap}
    (hl : (s.cap.tasks t).live = true) (hc : (s.cap.tasks t).caps k = some c) (he : isEndpoint c.rid)
    (hlv : Live s.cap c) (hg : Rights.has c.rights GRANT) :
    Justified s t c.rid true ∨ s.obtained t c.rid c.gen true :=
  (peerInv_reach h).held t k c true hl hc he hlv (fun _ => hg)

/-- **A pinned peer cannot be passed on.** A task that is not the supervisor, whose row pins neither ACQUIRE_ANY
nor PEERS_GRANT, holds a live capability WITH GRANT on an endpoint not its own only if it obtained it at runtime:
its spawn gave it none. This is what backlog/fixed/122 changed: a peer the supervisor installs from its map used to arrive
with GRANT. -/
theorem pinned_peer_no_grant {s : PState} (h : PReach s) {t : TaskId} {k : Slot} {c : Cap}
    (hl : (s.cap.tasks t).live = true) (hc : (s.cap.tasks t).caps k = some c) (he : isEndpoint c.rid)
    (hlv : Live s.cap c) (hg : Rights.has c.rights GRANT) (hsup : (s.cap.tasks t).isSup = false)
    (hacq : ACQUIRE_ANY ∉ pinned (s.row t)) (hpg : peersGrant (s.row t) = false)
    (hown : (s.cap.tasks t).ep ≠ some c.rid) : s.obtained t c.rid c.gen true := by
  rcases endpoint_grant_holder h hl hc he hlv hg with hj | ho
  · rcases hj with hj | hj | hj | ⟨_, hj⟩
    · exact absurd hj hown
    · rw [hsup] at hj; cases hj
    · exact absurd hj hacq
    · rw [hpg] at hj; cases hj rfl
  · exact ho

/-- **Who can reach the supervisor**, without being handed a capability at runtime: the supervisor, and tasks of
the rows that pin ACQUIRE_ANY (`cap-grant`, `chaos`, the probes, the shell under either name) or `peer:supervisor` (`ask`, `ask-net`,
`chaos`, `control`, `dwc2`, `ehci`, `ehci2`, `godspeed-pm`, the shell, `xhci`). A spawn on command and an installed package
may never name it. -/
theorem supervisor_senders {s : PState} (h : PReach s) {t : TaskId} {k : Slot} {c : Cap}
    (hl : (s.cap.tasks t).live = true) (hc : (s.cap.tasks t).caps k = some c) (he : isEndpoint c.rid)
    (hlv : Live s.cap c) (hn : s.nm c.rid = SUPERVISOR_NAME) :
    (s.cap.tasks t).isSup = true ∨ (s.cap.tasks t).ep = some c.rid ∨ s.obtained t c.rid c.gen false ∨
    s.row t ∈ [.cap_grant, .chaos, .probe_table, .shell, .remote_shell, .ask, .ask_net, .control, .dwc2, .ehci, .ehci2,
               .godspeed_pm, .xhci] := by
  rcases endpoint_holder h hl hc he hlv with hj | ho
  · rcases hj with hj | hj | hj | ⟨hp, _⟩
    · exact Or.inr (Or.inl hj)
    · exact Or.inl hj
    · right; right; right
      cases hr : s.row t <;> rw [hr] at hj <;> first | decide | exact absurd hj (by decide)
    · right; right; right
      rw [hn] at hp
      rcases hp with hp | ⟨_, hp⟩
      · cases hr : s.row t <;> rw [hr] at hp <;> first | decide | exact absurd hp (by decide)
      · exact absurd rfl hp
  · exact Or.inr (Or.inr (Or.inl ho))

/-- **Who can reach `block-driver`** without a runtime hand-over or a commanded spawn: its own task, the supervisor,
the ACQUIRE_ANY rows, the rows that pin it (`ask`, `fs`, the shell), and the rows whose peers are chosen per spawn
(the probes, an installed package). -/
theorem block_driver_senders {s : PState} (h : PReach s) {t : TaskId} {k : Slot} {c : Cap}
    (hl : (s.cap.tasks t).live = true) (hc : (s.cap.tasks t).caps k = some c) (he : isEndpoint c.rid)
    (hlv : Live s.cap c) (hn : s.nm c.rid = Nm.block_driver) :
    (s.cap.tasks t).isSup = true ∨ (s.cap.tasks t).ep = some c.rid ∨ s.obtained t c.rid c.gen false ∨
    s.cmd t = true ∨
    s.row t ∈ [.cap_grant, .chaos, .probe_table, .shell, .remote_shell, .ask, .fs, .installed] := by
  rcases endpoint_holder h hl hc he hlv with hj | ho
  · rcases hj with hj | hj | hj | ⟨hp, _⟩
    · exact Or.inr (Or.inl hj)
    · exact Or.inl hj
    · right; right; right; right
      cases hr : s.row t <;> rw [hr] at hj <;> first | decide | exact absurd hj (by decide)
    · rw [hn] at hp
      rcases hp with hp | ⟨hp | hp, _⟩
      · right; right; right; right
        cases hr : s.row t <;> rw [hr] at hp <;> first | decide | exact absurd hp (by decide)
      · right; right; right; right
        cases hr : s.row t <;> rw [hr] at hp <;> first | decide | exact absurd hp (by decide)
      · exact Or.inr (Or.inr (Or.inr (Or.inl hp)))
  · exact Or.inr (Or.inr (Or.inl ho))

end MISCIS
