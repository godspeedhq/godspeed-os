/-
  MISCIS/Proofs/Grants.lean - who can ever hold a privilege (CAP-L11).

  `PrivHeld`: a live task's capability on a privilege that can be used (READ or WRITE) carries no GRANT, and is
  one the task's own grant allows - the catalogue's for the supervisor, its row's for every other task. It holds at
  boot and every `GStep` keeps it (`privHeld_reach`), because

  - a spawn gives the child only its row's privileges (the `GStep.spawn` restriction), with READ or WRITE and never
    GRANT (`privRight`); everything else a child is given is a capability for an endpoint, the log, a device's
    power, or a copy of one its spawner holds WITH GRANT - which by `PrivHeld` cannot be a usable privilege;
  - every other step that writes a capability writes an endpoint, a delegated resource, a spent ONCE, or a copy
    of one held with GRANT, so again never a usable privilege.

  So a usable privilege never moves: `holder_row` says its holder's row pins it, and the theorems at the end read
  the pinned table: only the shell can power off or reboot, godspeed-pm can never `Kill`.
-/
import MISCIS.Grants
import MISCIS.Proofs.Capabilities
import MISCIS.Proofs.Provenance

namespace MISCIS
open Rights

/-- The invariant, over the capability state and the ghost rows. -/
def PrivHeld (s : State) (row : TaskId → Row) : Prop :=
  ∀ t i c, (s.tasks t).live = true → (s.tasks t).caps i = some c → c.rid ∈ privIds → usable c.rights →
    ¬ Rights.has c.rights GRANT ∧ ((s.tasks t).isSup = true → c.rid ∈ supOwn) ∧
      ((s.tasks t).isSup = false → c.rid ∈ pinned (row t))

/-! ## Facts about ids and rights -/

theorem priv_stable_all : ∀ p ∈ privIds, p ∈ stableIds := by decide

theorem priv_not_endpoint {p : ResId} (hp : p ∈ privIds) (he : isEndpoint p) : False :=
  stable_not_endpoint (priv_stable_all p hp) he

theorem priv_not_delegated {p : ResId} (hp : p ∈ privIds) (hd : isDelegated p) : False :=
  stable_not_delegated (priv_stable_all p hp) hd

/-- A privilege a spawn names is never given with GRANT. -/
theorem privRight_no_grant (p : ResId) : ¬ Rights.has (privRight p) GRANT := by
  unfold privRight; split <;> decide

theorem grant_unusable : ¬ usable GRANT := by decide
theorem once_unusable : ¬ usable ONCE := by decide

/-- A right `a` within `b ||| ONCE` is usable only if `b` is: ONCE is neither READ nor WRITE. -/
theorem usable_of_sub {a b : Rights} (hs : Rights.sub a (b ||| ONCE)) (hu : usable a) : usable b := by
  have key : ∀ need : Rights, need &&& ONCE = 0#8 → Rights.has a need → Rights.has b need := by
    intro need hn h
    unfold Rights.sub at hs; unfold Rights.has at h ⊢
    apply BitVec.eq_of_getLsbD_eq; intro i _
    have h1 := congrArg (fun x => x.getLsbD i) h
    have h2 := congrArg (fun x => x.getLsbD i) hs
    have h3 := congrArg (fun x => x.getLsbD i) hn
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_or, BitVec.getLsbD_zero] at h1 h2 h3 ⊢
    cases ha : a.getLsbD i <;> cases hb : b.getLsbD i <;> cases hnd : need.getLsbD i <;>
      cases ho : ONCE.getLsbD i <;> simp_all
  rcases hu with h | h
  · exact Or.inl (key READ (by decide) h)
  · exact Or.inr (key WRITE (by decide) h)

/-- A capability held with GRANT is not a usable privilege. -/
theorem unusable_granted {s : State} {row : TaskId → Row} (hG : PrivHeld s row) {t i g}
    (hv : Valid s t i GRANT g) (hp : g.rid ∈ privIds) : ¬ usable g.rights := by
  obtain ⟨hl, hc, _, _, _, _, hg⟩ := hv
  intro hu; exact (hG t i g hl hc hp hu).1 hg

/-! ## Steps that write one slot -/

/-- `PrivHeld` reads only the task table. -/
theorem privHeld_tasks {s s' : State} {row : TaskId → Row} (h : PrivHeld s row) (he : s'.tasks = s.tasks) :
    PrivHeld s' row := by
  intro t i c hl hc; rw [he] at hl hc ⊢; exact h t i c hl hc

/-- Writing one slot keeps `PrivHeld`, if what is written is not a usable privilege. -/
theorem privHeld_setCap {s : State} {row : TaskId → Row} (h : PrivHeld s row) {t : TaskId} {i : Slot}
    {o : Option Cap} (ho : ∀ c, o = some c → c.rid ∈ privIds → ¬ usable c.rights) :
    PrivHeld (s.setCap t i o) row := by
  intro u k c hl hc hp hu
  rcases setCap_caps hc with ⟨_, _, hoc⟩ | hold
  · exact absurd hu (ho c hoc hp)
  · rw [setCap_live] at hl; rw [setCap_isSup]; exact h u k c hl hold hp hu

/-! ## What a spawn and the supervisor's creation give -/

/-- Every capability a spawn gives the child is not a usable privilege, or it is one its row pins, without GRANT. -/
theorem child_priv {s : State} {row : TaskId → Row} (hI : Inv s) (hG : PrivHeld s row) {t : TaskId} {e : ResId}
    {P : List ResId} {r : Row} {c : Cap} (hfree : EpFree s e) (hpin : ∀ p ∈ P, p ∈ pinned r)
    (h : ChildEntry s t e s.counter P c) (hp : c.rid ∈ privIds) (hu : usable c.rights) :
    ¬ Rights.has c.rights GRANT ∧ c.rid ∈ pinned r := by
  rcases h with h | h | h | h | h | ⟨p, hpP, h⟩ | ⟨i, c0, hv, _, hic⟩ | ⟨n, r', rec, hd, _, h | h⟩
  · subst h; exact absurd hp (by decide)
  · subst h; exact (priv_not_endpoint hp hfree.1).elim
  · subst h; exact (priv_not_endpoint hp hfree.1).elim
  · subst h; exact absurd hp (by decide)
  · subst h; exact absurd hp (by decide)
  · subst h; exact ⟨privRight_no_grant p, hpin p hpP⟩
  · rw [installCopy_rid hic] at hp
    exact absurd (usable_of_sub (sub_or_once_of_sub (installCopy_sub hic)) hu) (unusable_granted hG hv hp)
  · subst h; exact (priv_not_endpoint hp (hI.dirAlive n r' hd).1).elim
  · subst h; exact (priv_not_endpoint hp (hI.dirAlive n r' hd).1).elim

/-- Every capability of the supervisor's catalogue is not a usable privilege, or it is one of its own, without
GRANT. -/
theorem sup_priv {e : ResId} {g : Nat} {c : Cap} (he : isEndpoint e) (h : SupEntry e g c) (hp : c.rid ∈ privIds)
    (hu : usable c.rights) : ¬ Rights.has c.rights GRANT ∧ c.rid ∈ supOwn := by
  rcases h with h | h | h | h | h | h | h | h | ⟨p, _, h⟩
  all_goals subst h
  · exact absurd hp (by decide)
  · exact ⟨by decide, by decide⟩
  · exact absurd hp (by decide)
  · exact ⟨by decide, by decide⟩
  · exact ⟨by decide, by decide⟩
  · exact ⟨by decide, by decide⟩
  · exact (priv_not_endpoint hp he).elim
  · exact (priv_not_endpoint hp he).elim
  · exact absurd hu grant_unusable

/-! ## Every step keeps it -/

theorem privHeld_kill {s : State} {row : TaskId → Row} (h : PrivHeld s row) {t : TaskId} {ge c' : Nat}
    {dg : ResId → Nat} : PrivHeld (killState s t ge c' dg) row := by
  intro v k c hl hc
  by_cases hv : v = t
  · subst hv; simp [killState, Task.empty] at hl
  · simp only [killState, upd_other _ _ hv] at hl hc ⊢; exact h v k c hl hc

/-- A step that brings no task to life keeps `PrivHeld`, rows unchanged. -/
theorem privHeld_other {s s' : State} {row : TaskId → Row} (hI : Inv s) (h : PrivHeld s row) (hs : Step s s')
    (hn : ∀ v, (s'.tasks v).live = true → (s.tasks v).live = true) : PrivHeld s' row := by
  cases hs with
  | refuse => exact h
  | derive t i j c once hv _ _ =>
      exact privHeld_setCap h (by
        intro c' hc' hp; cases hc'
        exact fun hu => unusable_granted h hv hp (usable_of_sub (derive_sub c.rights once) hu))
  | remove t i _ => exact privHeld_setCap h (by intro c hc; cases hc)
  | spendOnce t k e _ _ => exact privHeld_setCap h (by intro c hc _; cases hc; exact once_unusable)
  | transfer t u k i j e g once _ hg _ _ _ _ =>
      refine privHeld_setCap (privHeld_setCap h (by intro c hc; cases hc)) ?_
      intro c hc hp; cases hc
      rw [narrowRecv_rid] at hp
      have hp' : g.rid ∈ privIds := by simpa [onceIf] using hp
      exact fun hu => unusable_granted h hg hp' (usable_of_sub (transfer_sub g once) hu)
  | transferDrop t k i e g _ _ _ => exact privHeld_setCap h (by intro c hc; cases hc)
  | acquire t j n r rec m _ _ hd _ _ _ =>
      exact privHeld_setCap h (by
        intro c hc hp; cases hc; exact (priv_not_endpoint hp (hI.dirAlive n r hd).1).elim)
  | resourceMint t j e r m g _ _ _ hdel _ _ _ _ =>
      refine privHeld_tasks (s := (s.setRes r ⟨g, .alive⟩).setCap t j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩))
        (privHeld_setCap (privHeld_tasks h rfl) ?_) rfl
      intro c hc hp; cases hc; exact (priv_not_delegated hp hdel).elim
  | resourceRevoke t e r rec _ _ _ _ _ _ _ => exact privHeld_tasks h rfl
  | kill t ge c' dg _ _ => exact privHeld_kill h
  | spawn t u i j sc e nm peers P ct _ _ _ hdead hut _ _ _ _ _ _ =>
      have := hn u (by simp [upd_other _ _ hut])
      rw [hdead] at this; cases this
  | supervisor u e ct _ hdead _ _ _ =>
      have := hn u (by simp)
      rw [hdead] at this; cases this

theorem privHeld_step {s s' : GState} (hI : Inv s.cap) (h : PrivHeld s.cap s.row) (hs : GStep s s') :
    PrivHeld s'.cap s'.row := by
  cases hs with
  | other c' hst hn => exact privHeld_other hI h hst hn
  | spawn r t u i j sc e nm peers P ct hv _ _ hdead hut hfree _ _ _ hct _ hpin =>
      intro v k c hl hc hp hu
      by_cases hvt : v = t
      · subst hvt
        simp only [upd_same, upd_other _ _ (Ne.symm hut)] at hl hc ⊢
        by_cases hk : k = j
        · subst hk; simp only [upd_same] at hc; cases hc
          exact (priv_not_endpoint hp hfree.1).elim
        · rw [upd_other _ _ hk] at hc; exact h v k c hl hc hp hu
      · by_cases hvu : v = u
        · subst hvu
          simp only [upd_other _ _ hvt, upd_same] at hc ⊢
          obtain ⟨hg, hr⟩ := child_priv hI h hfree hpin (hct k c hc) hp hu
          refine ⟨hg, ?_, ?_⟩ <;> intro hs <;> first | exact hr | exact absurd hs (by decide)
        · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hl hc ⊢
          exact h v k c hl hc hp hu
  | supervisor u e ct _ _ hfree _ hct =>
      intro v k c hl hc hp hu
      by_cases hvu : v = u
      · subst hvu; simp only [upd_same] at hc ⊢
        obtain ⟨hg, hr⟩ := sup_priv hfree.1 (hct k c hc) hp hu
        refine ⟨hg, ?_, ?_⟩ <;> intro hs <;> first | exact hr | exact absurd hs (by decide)
      · simp only [upd_other _ _ hvu] at hl hc ⊢; exact h v k c hl hc hp hu

/-! ## Every reachable state -/

/-- Each `GStep` is a real kernel step: the ghost and the spawn restriction only narrow what runs. -/
theorem gstep_step {s s' : GState} (h : GStep s s') : Step s.cap s'.cap := by
  cases h with
  | other c' hst _ => exact hst
  | spawn r t u i j sc e nm peers P ct h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 h11 _ =>
      exact Step.spawn s.cap t u i j sc e nm peers P ct h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 h11
  | supervisor u e ct h1 h2 h3 h4 h5 => exact Step.supervisor s.cap u e ct h1 h2 h3 h4 h5

/-- A state `GStep` reaches is one the kernel can be in. -/
theorem greach_reachable {s : GState} (h : GReach s) : Reachable s.cap := by
  induction h with
  | init _ => exact Star.refl _
  | step _ hs ih => exact Star.tail ih (gstep_step hs)

/-- **`PrivHeld` holds in every state reached from boot.** -/
theorem privHeld_reach {s : GState} (h : GReach s) : PrivHeld s.cap s.row := by
  induction h with
  | init _ => intro t _ _ hl; simp [init, Task.empty] at hl
  | step hr hs ih => exact privHeld_step (inv_reachable (greach_reachable hr)) ih hs

/-! ## Who can hold what -/

/-- **CAP-L11.** A live task that can use a privilege (holds it with READ or WRITE) is the supervisor, and it is one
of the catalogue's; or the task's row pins it. -/
theorem holder_row {s : GState} (h : GReach s) {t : TaskId} {p : ResId} {need : Rights}
    (hp : p ∈ privIds) (hn : need = READ ∨ need = WRITE) (hh : Holds s.cap t p need) :
    ((s.cap.tasks t).isSup = true ∧ p ∈ supOwn) ∨ ((s.cap.tasks t).isSup = false ∧ p ∈ pinned (s.row t)) := by
  obtain ⟨hl, i, c, hc, hr, hhas⟩ := hh
  subst hr
  have hu : usable c.rights := by rcases hn with hn | hn <;> subst hn <;> simp [usable, hhas]
  obtain ⟨_, hsup, hrow⟩ := privHeld_reach h t i c hl hc hp hu
  cases hs : (s.cap.tasks t).isSup
  · exact Or.inr ⟨rfl, hrow hs⟩
  · exact Or.inl ⟨rfl, hsup hs⟩

/-- No task can use a privilege's capability and also pass it on: whatever holds READ or WRITE on one holds no
GRANT on that capability. -/
theorem usable_never_granted {s : GState} (h : GReach s) {t : TaskId} {i : Slot} {c : Cap}
    (hl : (s.cap.tasks t).live = true) (hc : (s.cap.tasks t).caps i = some c) (hp : c.rid ∈ privIds)
    (hu : usable c.rights) : ¬ Rights.has c.rights GRANT :=
  (privHeld_reach h t i c hl hc hp hu).1

/-- **Only the shell can power the machine off** (`PowerOff`, 56, gated on POWER_OFF with WRITE): started as `shell`,
or as `remote-shell`, the same program serving somebody logged in from another machine. -/
theorem only_shell_powers_off {s : GState} (h : GReach s) {t : TaskId} (hh : Holds s.cap t POWER_OFF WRITE) :
    s.row t ∈ [.shell, .remote_shell] := by
  rcases holder_row h (by decide) (Or.inr rfl) hh with ⟨_, hm⟩ | ⟨_, hm⟩
  · exact absurd hm (by decide)
  · cases hr : s.row t <;> rw [hr] at hm <;> first | decide | exact absurd hm (by decide)

/-- **Only the shell can reboot it** (`Reboot`, 18, and the `PowerOff` reboot ops, gated on REBOOT). -/
theorem only_shell_reboots {s : GState} (h : GReach s) {t : TaskId} (hh : Holds s.cap t REBOOT WRITE) :
    s.row t ∈ [.shell, .remote_shell] := by
  rcases holder_row h (by decide) (Or.inr rfl) hh with ⟨_, hm⟩ | ⟨_, hm⟩
  · exact absurd hm (by decide)
  · cases hr : s.row t <;> rw [hr] at hm <;> first | decide | exact absurd hm (by decide)

/-- **Who can kill and restart** (`Kill`, 8, and the supervisor's RESTART and SPAWN, gated on SERVICE_CONTROL with
WRITE): the supervisor, the shell under either name, `chaos`, `control`, and the test probes. -/
theorem service_control_holders {s : GState} (h : GReach s) {t : TaskId}
    (hh : Holds s.cap t SERVICE_CONTROL WRITE) :
    (s.cap.tasks t).isSup = true ∨ s.row t ∈ [.shell, .remote_shell, .chaos, .control, .probe_table] := by
  rcases holder_row h (by decide) (Or.inr rfl) hh with ⟨hs, _⟩ | ⟨_, hm⟩
  · exact Or.inl hs
  · right; cases hr : s.row t <;> rw [hr] at hm <;> first | decide | exact absurd hm (by decide)

/-- **Who can install, uninstall and hand over a package** without SERVICE_CONTROL (PACKAGE_CONTROL, stamped on
what its holder sends): `godspeed-pm` and the test probes. Not the supervisor: it holds it only to pass on. -/
theorem package_control_holders {s : GState} (h : GReach s) {t : TaskId}
    (hh : Holds s.cap t PACKAGE_CONTROL WRITE) : s.row t ∈ [.godspeed_pm, .probe_table] := by
  rcases holder_row h (by decide) (Or.inr rfl) hh with ⟨_, hm⟩ | ⟨_, hm⟩
  · exact absurd hm (by decide)
  · cases hr : s.row t <;> rw [hr] at hm <;> first | decide | exact absurd hm (by decide)

/-- **godspeed-pm can never `Kill`**: a task spawned from its row never holds SERVICE_CONTROL with WRITE. -/
theorem godspeed_pm_cannot_kill {s : GState} (h : GReach s) {t : TaskId}
    (hsup : (s.cap.tasks t).isSup = false) (hrow : s.row t = .godspeed_pm) :
    ¬ Holds s.cap t SERVICE_CONTROL WRITE := by
  intro hh
  rcases holder_row h (by decide) (Or.inr rfl) hh with ⟨hs, _⟩ | ⟨_, hm⟩
  · rw [hsup] at hs; cases hs
  · rw [hrow] at hm; exact absurd hm (by decide)

/-- **Who can type into the console** (`ConsolePush`, gated on CONSOLE_PUSH): the USB hosts, which decode a keyboard, and
an installed package - which the supervisor gives it only as the driver of the keyboard controller, when the operator
answered that question (CLAUDE.md 14.1; `check::package` and `installed.rs`, outside this model). -/
theorem console_typists {s : GState} (h : GReach s) {t : TaskId} (hh : Holds s.cap t CONSOLE_PUSH WRITE) :
    s.row t ∈ [.dwc2, .ehci, .ehci2, .xhci, .installed] := by
  rcases holder_row h (by decide) (Or.inr rfl) hh with ⟨_, hm⟩ | ⟨_, hm⟩
  · exact absurd hm (by decide)
  · cases hr : s.row t <;> rw [hr] at hm <;> first | decide | exact absurd hm (by decide)

/-- **Who can read the keyboard** (`ConsoleRead`, gated on CONSOLE_READ): the shell (not `remote-shell`), `chaos`, `observe-live`, and an
installed app whose grant names the console. -/
theorem keyboard_readers {s : GState} (h : GReach s) {t : TaskId} (hh : Holds s.cap t CONSOLE_READ READ) :
    s.row t ∈ [.shell, .chaos, .observe_live, .installed] := by
  rcases holder_row h (by decide) (Or.inl rfl) hh with ⟨_, hm⟩ | ⟨_, hm⟩
  · exact absurd hm (by decide)
  · cases hr : s.row t <;> rw [hr] at hm <;> first | decide | exact absurd hm (by decide)

end MISCIS
