/-
  MISCIS/Proofs/Memory.lean - what holds of every reachable memory state, and why.

  The invariant `MemInv` has eight parts:

  1. `disj`    - no RAM frame is mapped by two different tasks (live or dead and not yet reclaimed).
  2. `freeUn`  - a free frame is mapped by no task.
  3. `freeRam` - only RAM is ever free: arena, device and kernel frames never reach the allocator's pool.
  4. `wx`      - no user mapping is writable and executable.
  5. `noKern`  - no task maps a kernel frame with user permission.
  6. `budget`  - a task's `AllocMem` count never passes its limit.
  7. `emptyNo` - an empty slot maps nothing.
  8. `dmaCls`  - an arena frame is mapped only by a driver of the arena's own device class.

  From it, MEM-L1 to MEM-L7 (discovery report, section 11): disjointness except recorded sharing, no free while
  reachable, zero on handout, no kernel frame for a user, W^X, the budget, and what a DMA can reach.
-/
import MISCIS.Memory

namespace MISCIS

theorem setMap_eq (s : Mem) (u : TaskId) (f : Fr) (o : Option Perm) (t : TaskId) (g : Fr) :
    s.setMap u f o t g = if t = u ∧ g = f then o else s.map t g := by
  unfold Mem.setMap upd
  by_cases ht : t = u <;> by_cases hg : g = f <;> simp [ht, hg]

structure MemInv (s : Mem) : Prop where
  disj    : ∀ t u f, t ≠ u → s.map t f ≠ none → s.map u f ≠ none → s.kind f ≠ .ram
  freeUn  : ∀ t f, s.free f = true → s.map t f = none
  freeRam : ∀ f, s.free f = true → s.kind f = .ram
  wx      : ∀ t f p, s.map t f = some p → ¬ (p.w = true ∧ p.x = true)
  noKern  : ∀ t f, s.map t f ≠ none → s.kind f ≠ .kern
  budget  : ∀ t, s.used t ≤ s.limit t
  emptyNo : ∀ t f, s.stage t = .empty → s.map t f = none
  dmaCls  : ∀ t f, s.map t f ≠ none → s.kind f = .dma → s.arenaOf f = s.cls t ∧ (s.cls t).isSome

theorem memInv_boot (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) :
    MemInv (Mem.boot kind arenaOf confined) where
  disj    := by intro t u f _ h; simp [Mem.boot] at h
  freeUn  := by intro t f _; rfl
  freeRam := by intro f h; simpa [Mem.boot] using h
  wx      := by intro t f p h; simp [Mem.boot] at h
  noKern  := by intro t f h; simp [Mem.boot] at h
  budget  := by intro t; simp [Mem.boot]
  emptyNo := by intro t f _; rfl
  dmaCls  := by intro t f h; simp [Mem.boot] at h

/-- A step that changes no mapping, no free bit, no class or count, and only takes slots OUT of empty-ness
(never into it), keeps the invariant. -/
theorem memInv_frame {s s' : Mem} (hI : MemInv s) (hmap : s'.map = s.map) (hfree : s'.free = s.free)
    (hkind : s'.kind = s.kind) (harena : s'.arenaOf = s.arenaOf) (hcls : s'.cls = s.cls)
    (hused : s'.used = s.used) (hlimit : s'.limit = s.limit)
    (hstage : ∀ t, s'.stage t = .empty → s.stage t = .empty) : MemInv s' where
  disj    := by intro t u f h1 h2 h3; rw [hmap] at h2 h3; rw [hkind]; exact hI.disj t u f h1 h2 h3
  freeUn  := by intro t f h; rw [hfree] at h; rw [hmap]; exact hI.freeUn t f h
  freeRam := by intro f h; rw [hfree] at h; rw [hkind]; exact hI.freeRam f h
  wx      := by intro t f p h; rw [hmap] at h; exact hI.wx t f p h
  noKern  := by intro t f h; rw [hmap] at h; rw [hkind]; exact hI.noKern t f h
  budget  := by intro t; rw [hused, hlimit]; exact hI.budget t
  emptyNo := by intro t f h; rw [hmap]; exact hI.emptyNo t f (hstage t h)
  dmaCls  := by intro t f h1 h2; rw [hmap] at h1; rw [hkind] at h2; rw [harena, hcls]; exact hI.dmaCls t f h1 h2

/-- A step that adds ONE mapping, of frame `f` into live task `u`, keeps the invariant when: the permissions are
not W and X; the frame is not the kernel's; if RAM, it was free (so nobody mapped it); if an arena frame, it is the
arena of `u`'s class; and the free set only shrinks, never by `f` being freed. -/
theorem memInv_addMap {s s' : Mem} (hI : MemInv s) {u : TaskId} {f : Fr} {p : Perm}
    (hmap : s'.map = s.setMap u f (some p)) (hkind : s'.kind = s.kind) (harena : s'.arenaOf = s.arenaOf)
    (hcls : s'.cls = s.cls) (hstage : s'.stage = s.stage) (_hlimit : s'.limit = s.limit)
    (hused : ∀ t, s'.used t ≤ s'.limit t)
    (hfree : ∀ g, s'.free g = true → s.free g = true ∧ g ≠ f)
    (hl : s.stage u ≠ .empty) (hwx : ¬ (p.w = true ∧ p.x = true)) (hnk : s.kind f ≠ .kern)
    (hram : s.kind f = .ram → s.free f = true)
    (hdma : s.kind f = .dma → s.arenaOf f = s.cls u ∧ (s.cls u).isSome) : MemInv s' where
  disj := by
    intro t w g htw h1 h2
    rw [hmap, setMap_eq] at h1 h2; rw [hkind]
    by_cases hg : g = f
    · subst hg
      intro hr
      have hfr := hI.freeUn
      by_cases ht : t = u
      · subst ht
        have hw : w ≠ t := fun h => htw h.symm
        simp [hw] at h2
        exact h2 (hfr w g (hram hr))
      · by_cases hw : w = u
        · subst hw; simp [ht] at h1; exact h1 (hfr t g (hram hr))
        · simp [ht] at h1; exact h1 (hfr t g (hram hr))
    · simp [hg] at h1 h2; exact hI.disj t w g htw h1 h2
  freeUn := by
    intro t g h
    obtain ⟨hg, hne⟩ := hfree g h
    rw [hmap, setMap_eq]; simp [hne]; exact hI.freeUn t g hg
  freeRam := by intro g h; rw [hkind]; exact hI.freeRam g (hfree g h).1
  wx := by
    intro t g q h
    rw [hmap, setMap_eq] at h
    split at h
    · cases h; exact hwx
    · exact hI.wx t g q h
  noKern := by
    intro t g h
    rw [hmap, setMap_eq] at h; rw [hkind]
    split at h
    · rename_i hc; rw [hc.2]; exact hnk
    · exact hI.noKern t g h
  budget := hused
  emptyNo := by
    intro t g h
    rw [hstage] at h
    have htu : t ≠ u := fun e => by subst e; exact hl h
    rw [hmap, setMap_eq]; simp [htu]; exact hI.emptyNo t g h
  dmaCls := by
    intro t g h1 h2
    rw [hmap, setMap_eq] at h1; rw [hkind] at h2; rw [harena, hcls]
    split at h1
    · rename_i hc; obtain ⟨rfl, rfl⟩ := hc; exact hdma h2
    · exact hI.dmaCls t g h1 h2

theorem memInv_step {s s' : Mem} (hI : MemInv s) (h : MemStep s s') : MemInv s' := by
  cases h with
  | @spawn u k L he =>
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · exact hI.disj
    · exact hI.freeUn
    · exact hI.freeRam
    · exact hI.wx
    · exact hI.noKern
    · intro t; dsimp only
      by_cases ht : t = u
      · subst ht; simp
      · rw [upd_other _ _ ht, upd_other _ _ ht]; exact hI.budget t
    · intro t f h; dsimp only at h
      by_cases ht : t = u
      · subst ht; simp at h
      · rw [upd_other _ _ ht] at h; exact hI.emptyNo t f h
    · intro t f h1 h2; dsimp only at h1 h2 ⊢
      by_cases ht : t = u
      · subst ht; exact absurd (hI.emptyNo t f he) h1
      · rw [upd_other _ _ ht]; exact hI.dmaCls t f h1 h2
  | @allocPage u f p hl hf hwx =>
    exact memInv_addMap hI (u := u) (f := f) (p := p) rfl rfl rfl rfl rfl rfl hI.budget
      (by intro g hg; dsimp only at hg
          by_cases hgf : g = f
          · subst hgf; simp at hg
          · rw [upd_other _ _ hgf] at hg; exact ⟨hg, hgf⟩)
      (by rw [hl]; decide) hwx (by rw [hI.freeRam f hf]; decide) (fun _ => hf)
      (by intro hk; rw [hI.freeRam f hf] at hk; cases hk)
  | @allocMem u f hl hf hb =>
    exact memInv_addMap hI (u := u) (f := f) (p := ⟨true, false⟩) rfl rfl rfl rfl rfl rfl
      (by intro t; dsimp only
          by_cases ht : t = u
          · subst ht; simp; omega
          · rw [upd_other _ _ ht]; exact hI.budget t)
      (by intro g hg; dsimp only at hg
          by_cases hgf : g = f
          · subst hgf; simp at hg
          · rw [upd_other _ _ hgf] at hg; exact ⟨hg, hgf⟩)
      (by rcases hl with h | ⟨h, _⟩ <;> rw [h] <;> decide) (by decide) (by rw [hI.freeRam f hf]; decide) (fun _ => hf)
      (by intro hk; rw [hI.freeRam f hf] at hk; cases hk)
  | @grantArena u f hl hk hc hcs _ =>
    exact memInv_addMap hI (u := u) (f := f) (p := ⟨true, false⟩) rfl rfl rfl rfl rfl rfl hI.budget
      (by intro g hg
          refine ⟨hg, fun e => ?_⟩
          subst e; have := hI.freeRam g hg; rw [hk] at this; cases this)
      (by rw [hl]; decide) (by decide) (by rw [hk]; decide) (by intro h'; rw [hk] at h'; cases h') (fun _ => ⟨hc, hcs⟩)
  | @grantArenaHandover u v f hl hk hc hcs _ _ _ =>
    exact memInv_addMap hI (u := u) (f := f) (p := ⟨true, false⟩) rfl rfl rfl rfl rfl rfl hI.budget
      (by intro g hg
          refine ⟨hg, fun e => ?_⟩
          subst e; have := hI.freeRam g hg; rw [hk] at this; cases this)
      (by rw [hl]; decide) (by decide) (by rw [hk]; decide) (by intro h'; rw [hk] at h'; cases h') (fun _ => ⟨hc, hcs⟩)
  | @grantDev u f hl hk =>
    exact memInv_addMap hI (u := u) (f := f) (p := ⟨true, false⟩) rfl rfl rfl rfl rfl rfl hI.budget
      (by intro g hg
          refine ⟨hg, fun e => ?_⟩
          subst e; have := hI.freeRam g hg; rw [hk] at this; cases this)
      (by rw [hl]; decide) (by decide) (by rw [hk]; decide) (by intro h'; rw [hk] at h'; cases h')
      (by intro h'; rw [hk] at h'; cases h')
  | write _ _ _ => exact memInv_frame hI rfl rfl rfl rfl rfl rfl rfl (fun _ h => h)
  | dmaWrite _ _ => exact memInv_frame hI rfl rfl rfl rfl rfl rfl rfl (fun _ h => h)
  | runOn _ => exact memInv_frame hI rfl rfl rfl rfl rfl rfl rfl (fun _ h => h)
  | leave => exact memInv_frame hI rfl rfl rfl rfl rfl rfl rfl (fun _ h => h)
  | @kill u hl =>
    refine memInv_frame hI rfl rfl rfl rfl rfl rfl rfl (fun t h => ?_)
    dsimp only at h
    by_cases ht : t = u
    · subst ht; simp at h
    · rwa [upd_other _ _ ht] at h
  | @reclaim u hd hr =>
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro t w f htw h1 h2; dsimp only at h1 h2 ⊢
      by_cases ht : t = u
      · subst ht; simp at h1
      · by_cases hw : w = u
        · subst hw; simp at h2
        · rw [upd_other _ _ ht] at h1; rw [upd_other _ _ hw] at h2; exact hI.disj t w f htw h1 h2
    · intro t f h; dsimp only at h ⊢
      by_cases ht : t = u
      · subst ht; simp
      · rw [upd_other _ _ ht]
        split at h
        · rename_i hc
          -- the frame was the dead task's own RAM: by disjointness nobody else maps it
          exact Classical.byContradiction fun hne => hI.disj t u f ht hne hc.1 hc.2
        · exact hI.freeUn t f h
    · intro f h; dsimp only at h
      split at h
      · rename_i hc; exact hc.2
      · exact hI.freeRam f h
    · intro t f p h; dsimp only at h
      by_cases ht : t = u
      · subst ht; simp at h
      · rw [upd_other _ _ ht] at h; exact hI.wx t f p h
    · intro t f h; dsimp only at h ⊢
      by_cases ht : t = u
      · subst ht; simp at h
      · rw [upd_other _ _ ht] at h; exact hI.noKern t f h
    · exact hI.budget
    · intro t f h; dsimp only at h ⊢
      by_cases ht : t = u
      · subst ht; simp
      · rw [upd_other _ _ ht] at h ⊢; exact hI.emptyNo t f h
    · intro t f h1 h2; dsimp only at h1 h2 ⊢
      by_cases ht : t = u
      · subst ht; simp at h1
      · rw [upd_other _ _ ht] at h1 ⊢; exact hI.dmaCls t f h1 h2

theorem memInv_star {a b : Mem} (h : MemStar a b) (ha : MemInv a) : MemInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact memInv_step ih hs

theorem memInv_reachable {s : Mem} (h : MemReachable s) : MemInv s := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact memInv_star hs (memInv_boot kind arenaOf confined)

/-! ## The milestone theorems, stated for a reader -/

/-- MEM-L1. Two different tasks map the same frame only if it is recorded sharing: a device window, or a DMA arena
frame both hold for the same device class (a handover's two instances). Never RAM. -/
theorem mem_disjoint {s : Mem} (h : MemReachable s) {t u : TaskId} {f : Fr} (htu : t ≠ u)
    (ht : s.map t f ≠ none) (hu : s.map u f ≠ none) :
    s.kind f = .dev ∨ (s.kind f = .dma ∧ s.cls t = s.cls u) := by
  have hI := memInv_reachable h
  have hr := hI.disj t u f htu ht hu
  have hk := hI.noKern t f ht
  cases hkf : s.kind f with
  | ram => exact absurd hkf hr
  | kern => exact absurd hkf hk
  | dev => exact Or.inl rfl
  | dma =>
    right; refine ⟨rfl, ?_⟩
    rw [← (hI.dmaCls t f ht hkf).1, (hI.dmaCls u f hu hkf).1]

/-- MEM-L2, part 1. A free frame is mapped by no task: not by a live one, and not by a dead one awaiting reclaim. -/
theorem free_unmapped {s : Mem} (h : MemReachable s) {f : Fr} (hf : s.free f = true) (t : TaskId) :
    s.map t f = none :=
  (memInv_reachable h).freeUn t f hf

/-- MEM-L2, part 2. A frame becomes free only by the reclaim of a dead task that no core is running or leaving,
which mapped it, and which no other task mapped. -/
theorem freed_only_by_reclaim {s s' : Mem} (h : MemReachable s) (hst : MemStep s s') {f : Fr}
    (h0 : s.free f = false) (h1 : s'.free f = true) :
    ∃ u, s.stage u = .dead ∧ s.running u = false ∧ s.map u f ≠ none ∧ ∀ t, t ≠ u → s.map t f = none := by
  have hI := memInv_reachable h
  cases hst with
  | @reclaim u hd hr =>
    dsimp only at h1
    split at h1
    · rename_i hc
      exact ⟨u, hd, hr, hc.1, fun t htu =>
        Classical.byContradiction fun hne => hI.disj t u f htu hne hc.1 hc.2⟩
    · rw [h0] at h1; cases h1
  | @allocPage u g p _ _ _ =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; simp at h1
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | @allocMem u g _ _ _ =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; simp at h1
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | spawn => rw [h0] at h1; cases h1
  | grantArena => rw [h0] at h1; cases h1
  | grantArenaHandover => rw [h0] at h1; cases h1
  | grantDev => rw [h0] at h1; cases h1
  | write => rw [h0] at h1; cases h1
  | dmaWrite => rw [h0] at h1; cases h1
  | runOn => rw [h0] at h1; cases h1
  | leave => rw [h0] at h1; cases h1
  | kill => rw [h0] at h1; cases h1

/-- MEM-L3. A frame newly mapped into a task holds zeros, unless it is a device window, or an arena frame a live
predecessor of the same class still holds (a handover, where the successor is meant to inherit the device). -/
theorem zero_on_handout {s s' : Mem} (hst : MemStep s s') {u : TaskId} {f : Fr}
    (h0 : s.map u f = none) (h1 : s'.map u f ≠ none) :
    s'.zero f = true ∨ s.kind f = .dev ∨
    (s.kind f = .dma ∧ ∃ v, v ≠ u ∧ s.stage v = .live ∧ s.cls v = s.cls u) := by
  cases hst with
  | @allocPage w g p _ _ _ =>
    left; dsimp only at h1 ⊢
    rw [setMap_eq] at h1
    split at h1
    · rename_i hc; rw [hc.2]; simp
    · exact absurd h0 h1
  | @allocMem w g _ _ _ =>
    left; dsimp only at h1 ⊢
    rw [setMap_eq] at h1
    split at h1
    · rename_i hc; rw [hc.2]; simp
    · exact absurd h0 h1
  | @grantArena w g _ _ _ _ _ =>
    left; dsimp only at h1 ⊢
    rw [setMap_eq] at h1
    split at h1
    · rename_i hc; rw [hc.2]; simp
    · exact absurd h0 h1
  | @grantArenaHandover w v g _ hk _ _ hv hvl hvc =>
    dsimp only at h1
    rw [setMap_eq] at h1
    split at h1
    · rename_i hc; obtain ⟨rfl, rfl⟩ := hc
      exact Or.inr (Or.inr ⟨hk, v, hv, hvl, hvc⟩)
    · exact absurd h0 h1
  | @grantDev w g _ hk =>
    dsimp only at h1
    rw [setMap_eq] at h1
    split at h1
    · rename_i hc; obtain ⟨rfl, rfl⟩ := hc; exact Or.inr (Or.inl hk)
    · exact absurd h0 h1
  | @reclaim w _ _ =>
    dsimp only at h1
    by_cases hw : u = w
    · subst hw; simp at h1
    · rw [upd_other _ _ hw] at h1; exact absurd h0 h1
  | spawn => exact absurd h0 h1
  | write => exact absurd h0 h1
  | dmaWrite => exact absurd h0 h1
  | runOn => exact absurd h0 h1
  | leave => exact absurd h0 h1
  | kill => exact absurd h0 h1

/-- MEM-L4, the mapping half. No task maps a kernel frame with user permission. -/
theorem no_kernel_frame {s : Mem} (h : MemReachable s) {t : TaskId} {f : Fr} (hm : s.map t f ≠ none) :
    s.kind f ≠ .kern :=
  (memInv_reachable h).noKern t f hm

/-- MEM-L5. No user mapping is both writable and executable. -/
theorem w_xor_x {s : Mem} (h : MemReachable s) {t : TaskId} {f : Fr} {p : Perm} (hm : s.map t f = some p) :
    ¬ (p.w = true ∧ p.x = true) :=
  (memInv_reachable h).wx t f p hm

/-- MEM-L6. A task's `AllocMem` count never passes its limit. -/
theorem within_budget {s : Mem} (h : MemReachable s) (t : TaskId) : s.used t ≤ s.limit t :=
  (memInv_reachable h).budget t

/-- LIF-L2, the frames. The step that takes a dead task's slot to empty is its reclaim, and after it the task maps
nothing, and every RAM frame it mapped is back in the allocator - free, and so (`free_unmapped`) mapped by no one. -/
theorem reclaim_returns_frames {s s' : Mem} (h : MemStep s s') {u : TaskId} (hd : s.stage u = .dead)
    (he : s'.stage u = .empty) :
    (∀ f, s'.map u f = none) ∧ (∀ f, s.map u f ≠ none → s.kind f = .ram → s'.free f = true) := by
  cases h with
  | @reclaim w _ _ =>
    by_cases hw : u = w
    · subst hw
      refine ⟨fun f => by simp, fun f hm hk => ?_⟩
      show (if s.map u f ≠ none ∧ s.kind f = .ram then true else s.free f) = true
      simp [hm, hk]
    · exfalso; have : s.stage u = .empty := by simpa [upd, hw] using he
      rw [hd] at this; cases this
  | @spawn w k L hw =>
    exfalso
    by_cases hu : u = w
    · subst hu; simp at he
    · have : s.stage u = .empty := by simpa [upd, hu] using he
      rw [hd] at this; cases this
  | @kill w _ =>
    exfalso
    by_cases hu : u = w
    · subst hu; simp at he
    · have : s.stage u = .empty := by simpa [upd, hu] using he
      rw [hd] at this; cases this
  | allocPage => exfalso; rw [hd] at he; cases he
  | allocMem => exfalso; rw [hd] at he; cases he
  | grantArena => exfalso; rw [hd] at he; cases he
  | grantArenaHandover => exfalso; rw [hd] at he; cases he
  | grantDev => exfalso; rw [hd] at he; cases he
  | write => exfalso; rw [hd] at he; cases he
  | dmaWrite => exfalso; rw [hd] at he; cases he
  | runOn => exfalso; rw [hd] at he; cases he
  | leave => exfalso; rw [hd] at he; cases he

/-- MEM-L7. Who can change a frame's contents: a live task that maps it writable, or a device of a class some live
driver holds - and if the IOMMU confines that class, only inside its arena. The writing task may be one marked
dead that a core has not yet left (`Mem.acts`): its mappings stand until reclaim, which waits for that core. -/
theorem who_writes {s s' : Mem} (hst : MemStep s s') {f : Fr} (h0 : s.zero f = true) (h1 : s'.zero f = false) :
    (∃ u p, s.acts u ∧ s.map u f = some p ∧ p.w = true) ∨
    (∃ k, (∃ u, s.stage u = .live ∧ s.cls u = some k) ∧ (s.confined k = true → s.arenaOf f = some k)) := by
  cases hst with
  | @write u g p hl hm hw =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; exact Or.inl ⟨u, p, hl, hm, hw⟩
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | @dmaWrite k g hh hconf =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; exact Or.inr ⟨k, hh, hconf⟩
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | @allocPage u g p _ _ _ =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; simp at h1
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | @allocMem u g _ _ _ =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; simp at h1
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | @grantArena u g _ _ _ _ _ =>
    dsimp only at h1
    by_cases hg : f = g
    · subst hg; simp at h1
    · rw [upd_other _ _ hg, h0] at h1; cases h1
  | spawn => rw [h0] at h1; cases h1
  | grantArenaHandover => rw [h0] at h1; cases h1
  | grantDev => rw [h0] at h1; cases h1
  | runOn => rw [h0] at h1; cases h1
  | leave => rw [h0] at h1; cases h1
  | kill => rw [h0] at h1; cases h1
  | reclaim => rw [h0] at h1; cases h1

end MISCIS
