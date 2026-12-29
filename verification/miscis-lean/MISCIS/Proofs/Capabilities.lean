/-
  MISCIS/Proofs/Capabilities.lean - the first milestone: capability authority.

  THE METHOD (discovery report, section 0). We write down a property `Inv` of a kernel state, then prove:
    1. `inv_init`  - it holds at boot;
    2. `inv_step`  - if it holds before ANY step (every constructor of `Step`, refusals included), it holds after;
    3. `inv_reachable` - so it holds in every state the kernel can reach, by induction on the number of steps.
  Then the security theorems are consequences of `Inv`.

  `theorem name : statement := proof`. The statement is the claim; the proof after `:=` (or `by`) is checked by
  Lean's kernel, which accepts nothing it cannot verify. Each theorem below says in English what it claims.
-/
import MISCIS.Capabilities

namespace MISCIS
open Rights

/-! ## Facts about the fixed numbers

Small checkable facts about the constants: Lean evaluates them (`decide`, `omega` for arithmetic). -/

/-- Every stable id is below 100. Checked by evaluation over the whole list. -/
theorem stable_lt_all : ∀ p ∈ stableIds, p < ENDPOINT_BASE := by decide

theorem stable_lt {p : ResId} (h : p ∈ stableIds) : p < ENDPOINT_BASE := stable_lt_all p h

theorem stable_not_endpoint {p : ResId} (h : p ∈ stableIds) : ¬ isEndpoint p := by
  intro ⟨h2, _⟩
  exact Nat.lt_irrefl p (Nat.lt_of_lt_of_le (stable_lt h) h2)

theorem endpoint_below_delegated : ENDPOINT_BASE ≤ DELEGATED_BASE := by decide

theorem stable_not_delegated {p : ResId} (h : p ∈ stableIds) : ¬ isDelegated p := by
  intro ⟨h2, _⟩
  exact Nat.lt_irrefl p (Nat.lt_of_lt_of_le (stable_lt h) (Nat.le_trans endpoint_below_delegated h2))

theorem endpoint_not_stable {r : ResId} (h : isEndpoint r) : r ∉ stableIds :=
  fun hm => stable_not_endpoint hm h

theorem delegated_not_stable {r : ResId} (h : isDelegated r) : r ∉ stableIds :=
  fun hm => stable_not_delegated hm h

theorem endpoint_not_delegated {r : ResId} (h : isEndpoint r) : ¬ isDelegated r := by
  intro ⟨h2, _⟩
  exact Nat.lt_irrefl r (Nat.lt_of_lt_of_le h.2 h2)

theorem image_spawn_stable : IMAGE_SPAWN ∈ stableIds := by decide
theorem image_spawn_not_endpoint : ¬ isEndpoint IMAGE_SPAWN := stable_not_endpoint image_spawn_stable
theorem image_spawn_not_delegated : ¬ isDelegated IMAGE_SPAWN := stable_not_delegated image_spawn_stable
/-- IMAGE_SPAWN is not one of the privileges the supervisor may delegate (`task/mod.rs:1109-1122`). -/
theorem image_spawn_not_delegatable : IMAGE_SPAWN ∉ delegatable := by decide
theorem delegatable_stable_all : ∀ p ∈ delegatable, p ∈ stableIds := by decide
theorem delegatable_stable {p : ResId} (h : p ∈ delegatable) : p ∈ stableIds := delegatable_stable_all p h

/-! ## Facts about rights bytes

`bv_decide` checks a statement about bit vectors for every possible value (here every byte), the way a truth
table does. -/

/-- WRITE does not include GRANT. -/
theorem write_no_grant : ¬ Rights.has WRITE GRANT := by decide
/-- After a ONCE capability is spent, it has no GRANT. -/
theorem once_no_grant : ¬ Rights.has ONCE GRANT := by decide

/-! ## How the table updates behave -/

@[simp] theorem setCap_res (s : State) (t i o) : (s.setCap t i o).res = s.res := rfl
@[simp] theorem setCap_counter (s : State) (t i o) : (s.setCap t i o).counter = s.counter := rfl
@[simp] theorem setCap_dir (s : State) (t i o) : (s.setCap t i o).dir = s.dir := rfl
@[simp] theorem setCap_owner (s : State) (t i o) : (s.setCap t i o).owner = s.owner := rfl

@[simp] theorem setCap_live (s : State) (t i o u) : ((s.setCap t i o).tasks u).live = (s.tasks u).live := by
  by_cases h : u = t <;> simp [State.setCap, upd, h]
@[simp] theorem setCap_isSup (s : State) (t i o u) : ((s.setCap t i o).tasks u).isSup = (s.tasks u).isSup := by
  by_cases h : u = t <;> simp [State.setCap, upd, h]
@[simp] theorem setCap_ep (s : State) (t i o u) : ((s.setCap t i o).tasks u).ep = (s.tasks u).ep := by
  by_cases h : u = t <;> simp [State.setCap, upd, h]
@[simp] theorem setCap_peers (s : State) (t i o u) :
    ((s.setCap t i o).tasks u).peers = (s.tasks u).peers := by
  by_cases h : u = t <;> simp [State.setCap, upd, h]

/-- After `setCap t i o`, a capability found in any slot either is the one just written, or was already there. -/
theorem setCap_caps {s : State} {t i o u k c} (h : ((s.setCap t i o).tasks u).caps k = some c) :
    (u = t ∧ k = i ∧ o = some c) ∨ (s.tasks u).caps k = some c := by
  by_cases hu : u = t
  · subst hu
    by_cases hk : k = i
    · subst hk; left; simp [State.setCap, upd] at h; exact ⟨rfl, rfl, h⟩
    · right; simpa [State.setCap, upd, hk] using h
  · right; simpa [State.setCap, upd, hu] using h

/-! ## The invariant

Eight facts, each a property the kernel relies on. Together they are `Inv`. -/

/-- **CapGen.** Every capability a live task holds names a registered resource, at a generation no higher than
the resource's own. (A capability cannot be "from the future".) -/
def CapGen (s : State) : Prop :=
  ∀ t, (s.tasks t).live = true → ∀ i c, (s.tasks t).caps i = some c →
    ∃ rec, s.res c.rid = some rec ∧ c.gen ≤ rec.gen

/-- **EpBelow.** Every endpoint record's generation is below the counter: the counter has not issued it yet
again. This is what makes a reused endpoint id start above every capability from its earlier lives. -/
def EpBelow (s : State) : Prop :=
  ∀ r rec, isEndpoint r → s.res r = some rec → rec.gen < s.counter

/-- **StableFixed (CAP-L5).** The stable gate resources are registered, at generation 0, Alive, forever. -/
def StableFixed (s : State) : Prop :=
  ∀ p ∈ stableIds, s.res p = some ⟨0, .alive⟩

/-- **DirAlive.** The name directory names only endpoints that are alive. -/
def DirAlive (s : State) : Prop :=
  ∀ n r, s.dir n = some r → isEndpoint r ∧ ∃ rec, s.res r = some rec ∧ rec.live = .alive

/-- **OwnerDeleg.** Only delegated ids have an owner. -/
def OwnerDeleg (s : State) : Prop :=
  ∀ r e, s.owner r = some e → isDelegated r

/-- **EpIsEndpoint.** A live task's own endpoint is an id in the endpoint band. -/
def EpIsEndpoint (s : State) : Prop :=
  ∀ t, (s.tasks t).live = true → ∀ e, (s.tasks t).ep = some e → isEndpoint e

/-- **ImageSpawnSup (CAP-L1, for the authority to start arbitrary code).** Only the supervisor holds a
capability on IMAGE_SPAWN, and that capability has no GRANT. -/
def ImageSpawnSup (s : State) : Prop :=
  ∀ t, (s.tasks t).live = true → ∀ i c, (s.tasks t).caps i = some c → c.rid = IMAGE_SPAWN →
    (s.tasks t).isSup = true ∧ ¬ Rights.has c.rights GRANT

/-- **OneSup (SUP-L1).** At most one live task is the supervisor. -/
def OneSup (s : State) : Prop :=
  ∀ t u, (s.tasks t).live = true → (s.tasks t).isSup = true →
    (s.tasks u).live = true → (s.tasks u).isSup = true → t = u

structure Inv (s : State) : Prop where
  capGen   : CapGen s
  epBelow  : EpBelow s
  stable   : StableFixed s
  dirAlive : DirAlive s
  ownerDel : OwnerDeleg s
  epIsEp   : EpIsEndpoint s
  imgSpawn : ImageSpawnSup s
  oneSup   : OneSup s

/-! ## 1. It holds at boot -/

theorem inv_init : Inv init := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro t ht; simp [init, Task.empty] at ht
  · intro r rec hr hres
    have : r ∉ stableIds := endpoint_not_stable hr
    simp [init, bootRes, this] at hres
  · intro p hp; simp [init, bootRes, hp]
  · intro n r h; simp [init] at h
  · intro r e h; simp [init] at h
  · intro t ht; simp [init, Task.empty] at ht
  · intro t ht; simp [init, Task.empty] at ht
  · intro t u ht; simp [init, Task.empty] at ht

/-! ## 2. Every step keeps it

One lemma per kind of step. Each states: if `Inv` holds before this step, it holds after. -/

theorem narrowRecv_rid (c : Cap) : (narrowRecv c).rid = c.rid := by
  unfold narrowRecv; split <;> rfl
theorem narrowRecv_gen (c : Cap) : (narrowRecv c).gen = c.gen := by
  unfold narrowRecv; split <;> rfl
theorem installCopy_rid {c0 c : Cap} (h : InstallCopy c0 c) : c.rid = c0.rid := by
  rcases h with h | h <;> subst h
  · exact narrowRecv_rid c0
  · rfl
theorem installCopy_gen {c0 c : Cap} (h : InstallCopy c0 c) : c.gen = c0.gen := by
  rcases h with h | h <;> subst h
  · exact narrowRecv_gen c0
  · rfl

/-- A step that only writes one capability slot keeps `Inv`, provided the capability it writes (if any) names a
registered resource at no higher a generation, and is on IMAGE_SPAWN only if the task is the supervisor and the
capability has no GRANT. Every slot-writing step below discharges exactly those two conditions. -/
theorem inv_setCap {s : State} {t : TaskId} {i : Slot} {o : Option Cap} (hI : Inv s)
    (hgen : ∀ c, o = some c → ∃ rec, s.res c.rid = some rec ∧ c.gen ≤ rec.gen)
    (himg : ∀ c, o = some c → c.rid = IMAGE_SPAWN →
      (s.tasks t).isSup = true ∧ ¬ Rights.has c.rights GRANT) :
    Inv (s.setCap t i o) := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro u hu k c hc
    rw [setCap_live] at hu
    rcases setCap_caps hc with ⟨rfl, rfl, ho⟩ | hc'
    · simpa using hgen c ho
    · simpa using hI.capGen u hu k c hc'
  · simpa [EpBelow] using hI.epBelow
  · simpa [StableFixed] using hI.stable
  · simpa [DirAlive] using hI.dirAlive
  · simpa [OwnerDeleg] using hI.ownerDel
  · intro u hu e he; rw [setCap_live] at hu; rw [setCap_ep] at he; exact hI.epIsEp u hu e he
  · intro u hu k c hc hr
    rw [setCap_live] at hu; rw [setCap_isSup]
    rcases setCap_caps hc with ⟨rfl, rfl, ho⟩ | hc'
    · exact himg c ho hr
    · exact hI.imgSpawn u hu k c hc' hr
  · intro a b ha hsa hb hsb
    rw [setCap_live] at ha hb; rw [setCap_isSup] at hsa hsb
    exact hI.oneSup a b ha hsa hb hsb

/-- A capability that passes `Valid` names a registered resource at exactly its generation. -/
theorem valid_gen {s : State} {t i need c} (h : Valid s t i need c) :
    ∃ rec, s.res c.rid = some rec ∧ c.gen ≤ rec.gen := by
  obtain ⟨_, _, rec, hr, _, hg, _⟩ := h
  exact ⟨rec, hr, Nat.le_of_eq hg.symm⟩

/-- A capability held with GRANT is never on IMAGE_SPAWN: the only one there has no GRANT. -/
theorem valid_grant_not_image {s : State} (hI : Inv s) {t i c} (h : Valid s t i GRANT c) :
    c.rid ≠ IMAGE_SPAWN := by
  intro hr
  obtain ⟨hl, hc, _, _, _, _, hg⟩ := h
  exact (hI.imgSpawn t hl i c hc hr).2 hg

theorem inv_remove {s : State} (hI : Inv s) (t : TaskId) (i : Slot) : Inv (s.setCap t i none) :=
  inv_setCap hI (by intro c h; cases h) (by intro c h; cases h)

theorem inv_derive {s : State} (hI : Inv s) {t i j c} {once : Bool} (hv : Valid s t i GRANT c) :
    Inv (s.setCap t j (some { c with rights := if once then c.rights ||| ONCE else c.rights })) := by
  apply inv_setCap hI
  · intro c' h; cases h
    obtain ⟨rec, hr, hle⟩ := valid_gen hv; exact ⟨rec, hr, hle⟩
  · intro c' h hr; cases h; exact absurd (show c.rid = IMAGE_SPAWN from hr) (valid_grant_not_image hI hv)

theorem inv_spendOnce {s : State} (hI : Inv s) {t k e} (hv : Valid s t k SEND e) :
    Inv (s.setCap t k (some { e with rights := ONCE })) := by
  apply inv_setCap hI
  · intro c' h; cases h
    obtain ⟨rec, hr, hle⟩ := valid_gen hv; exact ⟨rec, hr, hle⟩
  · intro c' h hr; cases h
    obtain ⟨hl, hc, _⟩ := hv
    exact ⟨(hI.imgSpawn t hl k e hc hr).1, once_no_grant⟩

theorem inv_acquire {s : State} (hI : Inv s) {t j n r rec m} (hd : s.dir n = some r)
    (hres : s.res r = some rec) : Inv (s.setCap t j (some ⟨r, m, rec.gen⟩)) := by
  apply inv_setCap hI
  · intro c' h; cases h; exact ⟨rec, hres, Nat.le_refl _⟩
  · intro c' h hr; cases h
    exact absurd (hr ▸ (hI.dirAlive n r hd).1) image_spawn_not_endpoint

@[simp] theorem onceIf_rid (b : Bool) (c : Cap) : (onceIf b c).rid = c.rid := rfl
@[simp] theorem onceIf_gen (b : Bool) (c : Cap) : (onceIf b c).gen = c.gen := rfl

theorem inv_transfer {s : State} (hI : Inv s) {t u : TaskId} {i j : Slot} {g : Cap} (b : Bool)
    (hv : Valid s t i GRANT g) :
    Inv ((s.setCap t i none).setCap u j (some (narrowRecv (onceIf b g)))) := by
  have h1 := inv_remove hI t i
  apply inv_setCap h1
  · intro c' h; cases h
    rw [narrowRecv_rid, narrowRecv_gen, onceIf_rid, onceIf_gen]; simpa using valid_gen hv
  · intro c' h hr; cases h
    rw [narrowRecv_rid, onceIf_rid] at hr
    exact absurd hr (valid_grant_not_image hI hv)

/-! ### Steps that change resource records -/

@[simp] theorem setRes_tasks (s : State) (r rec) : (s.setRes r rec).tasks = s.tasks := rfl
@[simp] theorem setRes_counter (s : State) (r rec) : (s.setRes r rec).counter = s.counter := rfl
@[simp] theorem setRes_dir (s : State) (r rec) : (s.setRes r rec).dir = s.dir := rfl
@[simp] theorem setRes_owner (s : State) (r rec) : (s.setRes r rec).owner = s.owner := rfl
theorem setRes_res (s : State) (r : ResId) (rec : Rec) (x : ResId) :
    (s.setRes r rec).res x = if x = r then some rec else s.res x := by
  simp [State.setRes, upd]

theorem stable_ne_endpoint {p e : ResId} (hp : p ∈ stableIds) (he : isEndpoint e) : p ≠ e := by
  intro h; subst h; exact stable_not_endpoint hp he

theorem stable_ne_delegated {p r : ResId} (hp : p ∈ stableIds) (hr : isDelegated r) : p ≠ r := by
  intro h; subst h; exact stable_not_delegated hp hr

theorem inv_resourceMint {s : State} (hI : Inv s) {t : TaskId} {j : Slot} {e r : ResId} {m : Rights} {g : Nat}
    (hdel : isDelegated r)
    (hg : (s.res r = none ∧ g = 0) ∨ (∃ rec, s.res r = some rec ∧ g = rec.gen + 1)) :
    Inv { (s.setRes r ⟨g, .alive⟩).setCap t j (some ⟨r, m &&& (READ ||| WRITE ||| GRANT), g⟩) with
          owner := upd s.owner r (some e) } := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro u hu k c hc
    simp only [setCap_live, setRes_tasks] at hu
    rcases setCap_caps hc with ⟨rfl, rfl, ho⟩ | hc'
    · cases ho; exact ⟨⟨g, .alive⟩, by simp [setRes_res], Nat.le_refl _⟩
    · simp only [setRes_tasks] at hc'
      obtain ⟨rec, hr, hle⟩ := hI.capGen u hu k c hc'
      show ∃ rec', (s.setRes r ⟨g, .alive⟩).res c.rid = some rec' ∧ c.gen ≤ rec'.gen
      rw [setRes_res]
      by_cases hx : c.rid = r
      · simp only [hx, ↓reduceIte]
        refine ⟨_, rfl, ?_⟩
        rw [hx] at hr
        rcases hg with ⟨hn, _⟩ | ⟨rec0, h0, hg0⟩
        · rw [hn] at hr; cases hr
        · rw [h0] at hr; cases hr; show c.gen ≤ g; omega
      · simp only [hx, ↓reduceIte]; exact ⟨rec, hr, hle⟩
  · intro x rec hx hres
    have hxr : x ≠ r := fun h => endpoint_not_delegated hx (h ▸ hdel)
    have : s.res x = some rec := by
      have := hres; simp only [setCap_res] at this; rw [setRes_res] at this; simp only [hxr, ↓reduceIte] at this; exact this
    exact hI.epBelow x rec hx this
  · intro p hp
    show (s.setRes r ⟨g, .alive⟩).res p = _
    rw [setRes_res]; simp only [stable_ne_delegated hp hdel, ↓reduceIte]; exact hI.stable p hp
  · intro n x hd
    obtain ⟨hep, rec, hr, hal⟩ := hI.dirAlive n x hd
    have hxr : x ≠ r := fun h => endpoint_not_delegated hep (h ▸ hdel)
    refine ⟨hep, rec, ?_, hal⟩
    show (s.setRes r ⟨g, .alive⟩).res x = some rec
    rw [setRes_res]; simp only [hxr, ↓reduceIte]; exact hr
  · intro x o hx
    show isDelegated x
    by_cases h : x = r
    · subst h; exact hdel
    · have : s.owner x = some o := by simpa [upd, h] using hx
      exact hI.ownerDel x o this
  · intro u hu o ho
    simp only [setCap_live, setCap_ep, setRes_tasks] at hu ho; exact hI.epIsEp u hu o ho
  · intro u hu k c hc hr
    simp only [setCap_live, setCap_isSup, setRes_tasks] at hu ⊢
    rcases setCap_caps hc with ⟨rfl, rfl, ho⟩ | hc'
    · cases ho; exact absurd (hr ▸ hdel) image_spawn_not_delegated
    · exact hI.imgSpawn u hu k c hc' hr
  · intro a b ha hsa hb hsb
    simp only [setCap_live, setCap_isSup, setRes_tasks] at ha hsa hb hsb
    exact hI.oneSup a b ha hsa hb hsb

theorem inv_resourceRevoke {s : State} (hI : Inv s) {e r : ResId} {rec : Rec}
    (hown : s.owner r = some e) (hres : s.res r = some rec) :
    Inv { s.setRes r ⟨max (rec.gen + 1) s.counter, .revoked⟩ with
          counter := s.counter + 1, owner := upd s.owner r none } := by
  have hdel := hI.ownerDel r e hown
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro u hu k c hc
    obtain ⟨rec', hr, hle⟩ := hI.capGen u hu k c hc
    show ∃ x, (s.setRes r _).res c.rid = some x ∧ c.gen ≤ x.gen
    rw [setRes_res]
    by_cases hx : c.rid = r
    · simp only [hx, ↓reduceIte]; refine ⟨_, rfl, ?_⟩
      rw [hx, hres] at hr; cases hr; simp only; omega
    · simp only [hx, ↓reduceIte]; exact ⟨rec', hr, hle⟩
  · intro x rec' hx hr
    have hxr : x ≠ r := fun h => endpoint_not_delegated hx (h ▸ hdel)
    have : s.res x = some rec' := by
      have := hr; simp only at this; rw [setRes_res] at this; simp only [hxr, ↓reduceIte] at this; exact this
    have := hI.epBelow x rec' hx this; show rec'.gen < s.counter + 1; omega
  · intro p hp
    show (s.setRes r _).res p = _
    rw [setRes_res]; simp only [stable_ne_delegated hp hdel, ↓reduceIte]; exact hI.stable p hp
  · intro n x hd
    obtain ⟨hep, rec', hr, hal⟩ := hI.dirAlive n x hd
    have hxr : x ≠ r := fun h => endpoint_not_delegated hep (h ▸ hdel)
    refine ⟨hep, rec', ?_, hal⟩
    show (s.setRes r _).res x = some rec'
    rw [setRes_res]; simp only [hxr, ↓reduceIte]; exact hr
  · intro x o hx
    by_cases h : x = r
    · subst h; simp [upd] at hx
    · have : s.owner x = some o := by simpa [upd, h] using hx
      exact hI.ownerDel x o this
  · exact hI.epIsEp
  · exact hI.imgSpawn
  · exact hI.oneSup

/-! ### Death -/

/-- After a death, a live task is not the one that died, and is exactly as it was. -/
theorem kill_live {s : State} {t : TaskId} {ge c' : Nat} {dg : ResId → Nat} {u : TaskId}
    (hu : ((killState s t ge c' dg).tasks u).live = true) :
    u ≠ t ∧ (killState s t ge c' dg).tasks u = s.tasks u := by
  by_cases h : u = t
  · subst h; simp [killState, upd, Task.empty] at hu
  · exact ⟨h, by simp [killState, upd, h]⟩

/-- What a death does to one resource record: nothing; or, for the dead task's endpoint, end it; or, for a
delegated resource it owned, end it. -/
theorem killRes_cases (s : State) (t : TaskId) (ge : Nat) (dg : ResId → Nat) (x : ResId) :
    killRes s t ge dg x = s.res x ∨
    (∃ e, (s.tasks t).ep = some e ∧ x = e ∧
      killRes s t ge dg x = (s.res x).map (fun _ => ⟨ge, .dead⟩)) ∨
    (∃ e, (s.tasks t).ep = some e ∧ x ≠ e ∧ s.owner x = some e ∧
      killRes s t ge dg x = (s.res x).map (fun _ => ⟨dg x, .dead⟩)) := by
  cases hep : (s.tasks t).ep with
  | none => left; simp [killRes, hep]
  | some e =>
    by_cases h1 : x = e
    · right; left; exact ⟨e, rfl, h1, by simp [killRes, hep, h1]⟩
    · by_cases h2 : s.owner x = some e
      · right; right; exact ⟨e, rfl, h1, h2, by simp [killRes, hep, h1, h2]⟩
      · left; simp [killRes, hep, h1, h2]

theorem inv_kill {s : State} (hI : Inv s) {t : TaskId} {ge c' : Nat} {dg : ResId → Nat}
    (hlive : (s.tasks t).live = true) (hK : KillGens s t ge c' dg) :
    Inv (killState s t ge c' dg) := by
  obtain ⟨hc1, _, hge, hdg⟩ := hK
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro u hu k c hc
    obtain ⟨_, htu⟩ := kill_live hu
    rw [htu] at hc hu
    obtain ⟨rec, hr, hle⟩ := hI.capGen u hu k c hc
    show ∃ rec', killRes s t ge dg c.rid = some rec' ∧ c.gen ≤ rec'.gen
    rcases killRes_cases s t ge dg c.rid with h | ⟨e, he, hx, h⟩ | ⟨e, he, _, ho, h⟩
    · rw [h]; exact ⟨rec, hr, hle⟩
    · rw [h, hr]; refine ⟨_, rfl, ?_⟩
      have := (hge e he rec (hx ▸ hr)).1; simp only; omega
    · rw [h, hr]; refine ⟨_, rfl, ?_⟩
      have := (hdg e c.rid he ho rec hr).1; simp only; omega
  · intro x rec hx hr
    change killRes s t ge dg x = some rec at hr
    show rec.gen < c'
    rcases killRes_cases s t ge dg x with h | ⟨e, he, hxe, h⟩ | ⟨e, _, _, ho, _⟩
    · rw [h] at hr; have := hI.epBelow x rec hx hr; omega
    · rw [h] at hr
      cases h0 : s.res x with
      | none => rw [h0] at hr; cases hr
      | some r0 =>
        rw [h0] at hr; cases hr
        exact (hge e he r0 (hxe ▸ h0)).2
    · exact absurd (hI.ownerDel x e ho) (endpoint_not_delegated hx)
  · intro p hp
    show killRes s t ge dg p = some ⟨0, .alive⟩
    rcases killRes_cases s t ge dg p with h | ⟨e, he, hpe, _⟩ | ⟨e, _, _, ho, _⟩
    · rw [h]; exact hI.stable p hp
    · exact absurd hpe (stable_ne_endpoint hp (hI.epIsEp t hlive e he))
    · exact absurd (hI.ownerDel p e ho) (stable_not_delegated hp)
  · intro n x hd
    change (if (s.tasks t).ep.isSome ∧ s.dir n = (s.tasks t).ep then none else s.dir n) = some x at hd
    split at hd
    · cases hd
    · rename_i hnot
      obtain ⟨hep, rec, hr, hal⟩ := hI.dirAlive n x hd
      refine ⟨hep, ?_⟩
      show ∃ rec', killRes s t ge dg x = some rec' ∧ rec'.live = .alive
      rcases killRes_cases s t ge dg x with h | ⟨e, he, hxe, _⟩ | ⟨e, _, _, ho, _⟩
      · rw [h]; exact ⟨rec, hr, hal⟩
      · exact absurd ⟨by simp [he], by rw [hd, he, hxe]⟩ hnot
      · exact absurd (hI.ownerDel x e ho) (endpoint_not_delegated hep)
  · intro x o hx
    change (if (s.tasks t).ep.isSome ∧ s.owner x = (s.tasks t).ep then none else s.owner x) = some o at hx
    split at hx
    · cases hx
    · exact hI.ownerDel x o hx
  · intro u hu e he
    obtain ⟨_, htu⟩ := kill_live hu
    rw [htu] at hu he; exact hI.epIsEp u hu e he
  · intro u hu k c hc hr
    obtain ⟨_, htu⟩ := kill_live hu
    rw [htu] at hu hc ⊢; exact hI.imgSpawn u hu k c hc hr
  · intro a b ha hsa hb hsb
    obtain ⟨_, hta⟩ := kill_live ha
    obtain ⟨_, htb⟩ := kill_live hb
    rw [hta] at ha hsa; rw [htb] at hb hsb
    exact hI.oneSup a b ha hsa hb hsb

/-! ### Spawn and the supervisor's creation

Both give a fresh endpoint id `e` a new life at the counter's next value. The key fact: every capability any
task still holds for `e` is from an earlier life, so its generation is below the new one (`EpBelow`). -/

/-- The resource table after `e` starts a new life. -/
abbrev resetRes (s : State) (e : ResId) : ResId → Option Rec := upd s.res e (some ⟨s.counter, .alive⟩)

theorem reset_ne {s : State} {e x : ResId} (h : x ≠ e) : resetRes s e x = s.res x := upd_other _ _ h

/-- A capability held before the new life is still within its resource's generation after it. -/
theorem reset_old {s : State} (hI : Inv s) {e : ResId} (hfree : EpFree s e) {c : Cap}
    (h : ∃ rec, s.res c.rid = some rec ∧ c.gen ≤ rec.gen) :
    ∃ rec', resetRes s e c.rid = some rec' ∧ c.gen ≤ rec'.gen := by
  obtain ⟨rec, hr, hle⟩ := h
  by_cases hx : c.rid = e
  · have := hI.epBelow c.rid rec (hx ▸ hfree.1) hr
    refine ⟨⟨s.counter, .alive⟩, by simp [resetRes, hx], ?_⟩; simp only; omega
  · rw [reset_ne hx]; exact ⟨rec, hr, hle⟩

/-- A capability that is `Valid` names an Alive resource, so not the free endpoint. -/
theorem valid_ne_free {s : State} {e : ResId} (hfree : EpFree s e) {t i need c}
    (h : Valid s t i need c) : c.rid ≠ e := by
  intro hx
  obtain ⟨_, _, rec, hr, hal, _⟩ := h
  rcases hfree.2.1 with hn | ⟨rec', hr', hd⟩
  · rw [hx, hn] at hr; cases hr
  · rw [hx, hr'] at hr; cases hr; rw [hd] at hal; cases hal

/-- The directory names only Alive endpoints, so not the free endpoint. -/
theorem dir_ne_free {s : State} (hI : Inv s) {e : ResId} (hfree : EpFree s e) {n r}
    (h : s.dir n = some r) : r ≠ e := by
  intro hx
  obtain ⟨_, rec, hr, hal⟩ := hI.dirAlive n r h
  rcases hfree.2.1 with hn | ⟨rec', hr', hd⟩
  · rw [hx, hn] at hr; cases hr
  · rw [hx, hr'] at hr; cases hr; rw [hd] at hal; cases hal

theorem reset_stable {s : State} (hI : Inv s) {e : ResId} (hfree : EpFree s e) {p : ResId}
    (hp : p ∈ stableIds) : resetRes s e p = some ⟨0, .alive⟩ := by
  rw [reset_ne (stable_ne_endpoint hp hfree.1)]; exact hI.stable p hp

theorem privOK_stable {s : State} {t P p} (hP : PrivsOK s t P) (hp : p ∈ P) : p ∈ stableIds := by
  rcases (hP p hp).1 with h | h
  · exact delegatable_stable h
  · rw [h]; decide

theorem privOK_not_image {s : State} {t P p} (hP : PrivsOK s t P) (hp : p ∈ P) : p ≠ IMAGE_SPAWN := by
  rcases (hP p hp).1 with h | h
  · intro he; rw [he] at h; exact image_spawn_not_delegatable h
  · rw [h]; decide

/-- Every capability a spawn gives the child is within its resource's (new) generation. -/
theorem child_gen {s : State} (hI : Inv s) {t : TaskId} {e : ResId} {P : List ResId} {c : Cap}
    (hfree : EpFree s e) (hP : PrivsOK s t P) (h : ChildEntry s t e s.counter P c) :
    ∃ rec, resetRes s e c.rid = some rec ∧ c.gen ≤ rec.gen := by
  rcases h with h | h | h | h | h | ⟨p, hp, h⟩ | ⟨i, c0, hv, _, hc⟩ | ⟨n, r, rec, hd, hr, h | h⟩
  · subst h; exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · subst h; exact ⟨⟨s.counter, .alive⟩, by simp [resetRes], Nat.le_refl _⟩
  · subst h; exact ⟨⟨s.counter, .alive⟩, by simp [resetRes], Nat.le_refl _⟩
  · subst h; exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · subst h; exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · subst h; exact ⟨_, reset_stable hI hfree (privOK_stable hP hp), Nat.le_refl _⟩
  · rw [installCopy_rid hc, installCopy_gen hc, reset_ne (valid_ne_free hfree hv)]; exact valid_gen hv
  · subst h; exact ⟨rec, by rw [reset_ne (dir_ne_free hI hfree hd)]; exact hr, Nat.le_refl _⟩
  · subst h; exact ⟨rec, by rw [reset_ne (dir_ne_free hI hfree hd)]; exact hr, Nat.le_refl _⟩

/-- No capability a spawn gives the child is on IMAGE_SPAWN. -/
theorem child_not_image {s : State} (hI : Inv s) {t : TaskId} {e : ResId} {P : List ResId} {c : Cap}
    (hfree : EpFree s e) (hP : PrivsOK s t P) (h : ChildEntry s t e s.counter P c) :
    c.rid ≠ IMAGE_SPAWN := by
  rcases h with h | h | h | h | h | ⟨p, hp, h⟩ | ⟨i, c0, hv, _, hc⟩ | ⟨n, r, rec, hd, hr, h | h⟩
  · subst h; decide
  · subst h; intro he; exact image_spawn_not_endpoint (he ▸ hfree.1)
  · subst h; intro he; exact image_spawn_not_endpoint (he ▸ hfree.1)
  · subst h; decide
  · subst h; decide
  · subst h; exact privOK_not_image hP hp
  · rw [installCopy_rid hc]; exact valid_grant_not_image hI hv
  · subst h; intro he; exact image_spawn_not_endpoint (he ▸ (hI.dirAlive n r hd).1)
  · subst h; intro he; exact image_spawn_not_endpoint (he ▸ (hI.dirAlive n r hd).1)

theorem inv_spawn {s : State} (hI : Inv s) {t u : TaskId} {j : Slot} {e : ResId} {nm : Name}
    {peers : List Name} {P : List ResId} {ct : Slot → Option Cap}
    (ht : (s.tasks t).live = true) (hut : u ≠ t) (hfree : EpFree s e) (hP : PrivsOK s t P)
    (hct : ∀ k c, ct k = some c → ChildEntry s t e s.counter P c) :
    Inv { tasks   := upd (upd s.tasks u ⟨true, false, ct, peers, some e⟩) t
                       { s.tasks t with caps := upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) }
          res     := upd s.res e (some ⟨s.counter, .alive⟩)
          counter := s.counter + 1
          dir     := upd s.dir nm (some e)
          owner   := s.owner } := by
  have htu : t ≠ u := fun h => hut h.symm
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro v hv k c hc
    show ∃ rec, resetRes s e c.rid = some rec ∧ c.gen ≤ rec.gen
    by_cases hvt : v = t
    · subst hvt
      simp only [upd_same] at hc
      by_cases hk : k = j
      · subst hk; simp only [upd_same] at hc; cases hc
        exact ⟨⟨s.counter, .alive⟩, by simp [resetRes], Nat.le_refl _⟩
      · rw [upd_other _ _ hk] at hc
        exact reset_old hI hfree (hI.capGen v ht k c hc)
    · by_cases hvu : v = u
      · subst hvu
        simp only [upd_other _ _ hvt, upd_same] at hc
        exact child_gen hI hfree hP (hct k c hc)
      · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hv hc
        exact reset_old hI hfree (hI.capGen v hv k c hc)
  · intro x rec hx hr
    change resetRes s e x = some rec at hr
    show rec.gen < s.counter + 1
    by_cases hxe : x = e
    · subst hxe; simp [resetRes] at hr; subst hr; simp
    · rw [reset_ne hxe] at hr; have := hI.epBelow x rec hx hr; omega
  · intro p hp; exact reset_stable hI hfree hp
  · intro n x hd
    change upd s.dir nm (some e) n = some x at hd
    by_cases hn : n = nm
    · subst hn; simp only [upd_same] at hd; cases hd
      exact ⟨hfree.1, ⟨s.counter, .alive⟩, by simp, rfl⟩
    · rw [upd_other _ _ hn] at hd
      obtain ⟨hep, rec, hr, hal⟩ := hI.dirAlive n x hd
      exact ⟨hep, rec, by show resetRes s e x = _; rw [reset_ne (dir_ne_free hI hfree hd)]; exact hr, hal⟩
  · exact hI.ownerDel
  · intro v hv o ho
    by_cases hvt : v = t
    · subst hvt; simp only [upd_same] at hv ho; exact hI.epIsEp v hv o ho
    · by_cases hvu : v = u
      · subst hvu; simp only [upd_other _ _ hvt, upd_same] at ho; cases ho; exact hfree.1
      · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hv ho; exact hI.epIsEp v hv o ho
  · intro v hv k c hc hr
    by_cases hvt : v = t
    · subst hvt
      simp only [upd_same] at hv hc ⊢
      by_cases hk : k = j
      · subst hk; simp only [upd_same] at hc; cases hc
        exact absurd (hr ▸ hfree.1) image_spawn_not_endpoint
      · rw [upd_other _ _ hk] at hc; exact hI.imgSpawn v ht k c hc hr
    · by_cases hvu : v = u
      · subst hvu
        simp only [upd_other _ _ hvt, upd_same] at hc
        exact absurd hr (child_not_image hI hfree hP (hct k c hc))
      · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hv hc ⊢
        exact hI.imgSpawn v hv k c hc hr
  · -- the child is not the supervisor, and every other task is as it was
    have key : ∀ v, (({ s.tasks t with caps := upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) }
        : Task) |> fun T => (upd (upd s.tasks u ⟨true, false, ct, peers, some e⟩) t T v)).isSup = true →
        (upd (upd s.tasks u ⟨true, false, ct, peers, some e⟩) t
          { s.tasks t with caps := upd (s.tasks t).caps j (some ⟨e, SEND ||| GRANT, s.counter⟩) } v).live = true →
        (s.tasks v).live = true ∧ (s.tasks v).isSup = true := by
      intro v hs hl
      by_cases hvt : v = t
      · subst hvt; simp only [upd_same] at hs hl; exact ⟨hl, hs⟩
      · by_cases hvu : v = u
        · subst hvu; simp [upd_other _ _ hvt] at hs
        · simp only [upd_other _ _ hvt, upd_other _ _ hvu] at hs hl; exact ⟨hl, hs⟩
    intro a b ha hsa hb hsb
    obtain ⟨ha', hsa'⟩ := key a hsa ha
    obtain ⟨hb', hsb'⟩ := key b hsb hb
    exact hI.oneSup a b ha' hsa' hb' hsb'

theorem sup_gen {s : State} (hI : Inv s) {e : ResId} {c : Cap} (hfree : EpFree s e)
    (h : SupEntry e s.counter c) : ∃ rec, resetRes s e c.rid = some rec ∧ c.gen ≤ rec.gen := by
  rcases h with h | h | h | h | h | h | h | h | ⟨p, hp, h⟩
  all_goals subst h
  · exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · exact ⟨_, reset_stable hI hfree (by decide), Nat.le_refl _⟩
  · exact ⟨⟨s.counter, .alive⟩, by simp [resetRes], Nat.le_refl _⟩
  · exact ⟨⟨s.counter, .alive⟩, by simp [resetRes], Nat.le_refl _⟩
  · have hs : p ∈ stableIds := by
      rcases hp with hp | hp
      · exact delegatable_stable hp
      · rw [hp]; decide
    exact ⟨_, reset_stable hI hfree hs, Nat.le_refl _⟩

/-- The supervisor's IMAGE_SPAWN capability has no GRANT; nothing else in its table is on IMAGE_SPAWN. -/
theorem sup_image {e : ResId} {c : Cap} (he : isEndpoint e) (h : SupEntry e 0 c ∨ ∃ g, SupEntry e g c)
    (hr : c.rid = IMAGE_SPAWN) : ¬ Rights.has c.rights GRANT := by
  obtain ⟨g, h⟩ : ∃ g, SupEntry e g c := by
    rcases h with h | h
    · exact ⟨0, h⟩
    · exact h
  rcases h with h | h | h | h | h | h | h | h | ⟨p, hp, h⟩
  all_goals subst h
  · exact absurd hr (by decide)
  · exact absurd hr (by decide)
  · exact write_no_grant
  · exact absurd hr (by decide)
  · exact absurd hr (by decide)
  · exact absurd hr (by decide)
  · exact absurd (hr ▸ he) image_spawn_not_endpoint
  · exact absurd (hr ▸ he) image_spawn_not_endpoint
  · rcases hp with hp | hp
    · exact absurd (hr ▸ hp) image_spawn_not_delegatable
    · exact absurd (hr.symm.trans hp) (by decide)

theorem inv_supervisor {s : State} (hI : Inv s) {u : TaskId} {e : ResId} {ct : Slot → Option Cap}
    (hnone : ∀ v, (s.tasks v).live = true → (s.tasks v).isSup = false)
    (hfree : EpFree s e) (hct : ∀ k c, ct k = some c → SupEntry e s.counter c) :
    Inv { tasks   := upd s.tasks u ⟨true, true, ct, [], some e⟩
          res     := upd s.res e (some ⟨s.counter, .alive⟩)
          counter := s.counter + 1
          dir     := upd s.dir SUPERVISOR_NAME (some e)
          owner   := s.owner } := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro v hv k c hc
    show ∃ rec, resetRes s e c.rid = some rec ∧ c.gen ≤ rec.gen
    by_cases hvu : v = u
    · subst hvu; simp only [upd_same] at hc; exact sup_gen hI hfree (hct k c hc)
    · simp only [upd_other _ _ hvu] at hv hc; exact reset_old hI hfree (hI.capGen v hv k c hc)
  · intro x rec hx hr
    change resetRes s e x = some rec at hr
    show rec.gen < s.counter + 1
    by_cases hxe : x = e
    · subst hxe; simp [resetRes] at hr; subst hr; simp
    · rw [reset_ne hxe] at hr; have := hI.epBelow x rec hx hr; omega
  · intro p hp; exact reset_stable hI hfree hp
  · intro n x hd
    change upd s.dir SUPERVISOR_NAME (some e) n = some x at hd
    by_cases hn : n = SUPERVISOR_NAME
    · subst hn; simp only [upd_same] at hd; cases hd
      exact ⟨hfree.1, ⟨s.counter, .alive⟩, by simp, rfl⟩
    · rw [upd_other _ _ hn] at hd
      obtain ⟨hep, rec, hr, hal⟩ := hI.dirAlive n x hd
      exact ⟨hep, rec, by show resetRes s e x = _; rw [reset_ne (dir_ne_free hI hfree hd)]; exact hr, hal⟩
  · exact hI.ownerDel
  · intro v hv o ho
    by_cases hvu : v = u
    · subst hvu; simp only [upd_same] at ho; cases ho; exact hfree.1
    · simp only [upd_other _ _ hvu] at hv ho; exact hI.epIsEp v hv o ho
  · intro v hv k c hc hr
    by_cases hvu : v = u
    · subst hvu; simp only [upd_same] at hc ⊢
      exact ⟨trivial, sup_image hfree.1 (Or.inr ⟨_, hct k c hc⟩) hr⟩
    · simp only [upd_other _ _ hvu] at hv hc ⊢; exact hI.imgSpawn v hv k c hc hr
  · intro a b ha hsa hb hsb
    by_cases hau : a = u
    · by_cases hbu : b = u
      · rw [hau, hbu]
      · simp only [upd_other _ _ hbu] at hb hsb
        rw [hnone b hb] at hsb; cases hsb
    · simp only [upd_other _ _ hau] at ha hsa
      rw [hnone a ha] at hsa; cases hsa

/-! ### Every step, together -/

/-- **2. Every step keeps `Inv`.** One case per kind of step; each was proved above. -/
theorem inv_step {s s' : State} (hI : Inv s) (h : Step s s') : Inv s' := by
  cases h with
  | refuse => exact hI
  | derive t i j c once hv _ _ => exact inv_derive hI hv
  | remove t i _ => exact inv_remove hI t i
  | spendOnce t k e hv _ => exact inv_spendOnce hI hv
  | transfer t u k i j e g b _ hg _ _ _ _ => exact inv_transfer hI b hg
  | transferDrop t k i e g _ _ _ => exact inv_remove hI t i
  | acquire t j n r rec m _ _ hd hr _ _ => exact inv_acquire hI hd hr
  | resourceMint t j e r m g _ _ _ hdel _ hg _ _ => exact inv_resourceMint hI hdel hg
  | resourceRevoke t e r rec _ _ hown hres _ _ _ => exact inv_resourceRevoke hI hown hres
  | kill t ge c' dg hl hK => exact inv_kill hI hl hK
  | spawn t u i j sc e nm peers P ct hv _ _ _ hut hfree _ _ hP hct _ =>
      exact inv_spawn hI hv.1 hut hfree hP hct
  | supervisor u e ct hnone _ hfree _ hct => exact inv_supervisor hI hnone hfree hct

theorem inv_star {s s' : State} (hI : Inv s) (h : Star s s') : Inv s' := by
  induction h with
  | refl => exact hI
  | tail _ hstep ih => exact inv_step ih hstep

/-- **3. `Inv` holds in every state the kernel can reach from boot.** By induction on the number of steps:
it holds at boot (`inv_init`), and each step keeps it (`inv_step`). -/
theorem inv_reachable {s : State} (h : Reachable s) : Inv s := inv_star inv_init h

/-! ## Generations never go backwards -/

/-- In one step, a registered resource stays registered, and its generation does not decrease. -/
theorem gen_mono_step {s s' : State} (hI : Inv s) (h : Step s s') {r : ResId} {rec : Rec}
    (hr : s.res r = some rec) : ∃ rec', s'.res r = some rec' ∧ rec.gen ≤ rec'.gen := by
  cases h with
  | refuse => exact ⟨rec, hr, Nat.le_refl _⟩
  | derive => exact ⟨rec, hr, Nat.le_refl _⟩
  | remove => exact ⟨rec, hr, Nat.le_refl _⟩
  | spendOnce => exact ⟨rec, hr, Nat.le_refl _⟩
  | transfer => exact ⟨rec, hr, Nat.le_refl _⟩
  | transferDrop => exact ⟨rec, hr, Nat.le_refl _⟩
  | acquire => exact ⟨rec, hr, Nat.le_refl _⟩
  | resourceMint t j e x m g _ _ _ _ _ hg _ _ =>
    show ∃ rec', (s.setRes x ⟨g, .alive⟩).res r = some rec' ∧ rec.gen ≤ rec'.gen
    rw [setRes_res]
    by_cases hx : r = x
    · subst hx; simp only [↓reduceIte]
      refine ⟨_, rfl, ?_⟩
      rcases hg with ⟨hn, _⟩ | ⟨rec0, h0, hg0⟩
      · rw [hn] at hr; cases hr
      · rw [h0] at hr; cases hr; simp only; omega
    · simp only [hx, ↓reduceIte]; exact ⟨rec, hr, Nat.le_refl _⟩
  | resourceRevoke t e x rec0 _ _ _ hres _ _ _ =>
    show ∃ rec', (s.setRes x _).res r = some rec' ∧ rec.gen ≤ rec'.gen
    rw [setRes_res]
    by_cases hx : r = x
    · subst hx; simp only [↓reduceIte]; refine ⟨_, rfl, ?_⟩
      rw [hres] at hr; cases hr; simp only; omega
    · simp only [hx, ↓reduceIte]; exact ⟨rec, hr, Nat.le_refl _⟩
  | kill t ge c' dg _ hK =>
    obtain ⟨_, _, hge, hdg⟩ := hK
    show ∃ rec', killRes s t ge dg r = some rec' ∧ rec.gen ≤ rec'.gen
    rcases killRes_cases s t ge dg r with h | ⟨e, he, hre, h⟩ | ⟨e, he, _, ho, h⟩
    · rw [h]; exact ⟨rec, hr, Nat.le_refl _⟩
    · rw [h, hr]; refine ⟨_, rfl, ?_⟩; have := (hge e he rec (hre ▸ hr)).1; simp only; omega
    · rw [h, hr]; refine ⟨_, rfl, ?_⟩; have := (hdg e r he ho rec hr).1; simp only; omega
  | spawn t u i j sc e nm peers P ct _ _ _ _ _ hfree _ _ _ _ _ =>
    show ∃ rec', resetRes s e r = some rec' ∧ rec.gen ≤ rec'.gen
    by_cases hx : r = e
    · have := hI.epBelow r rec (hx ▸ hfree.1) hr
      refine ⟨⟨s.counter, .alive⟩, by simp [resetRes, hx], ?_⟩; simp only; omega
    · rw [reset_ne hx]; exact ⟨rec, hr, Nat.le_refl _⟩
  | supervisor u e ct _ _ hfree _ _ =>
    show ∃ rec', resetRes s e r = some rec' ∧ rec.gen ≤ rec'.gen
    by_cases hx : r = e
    · have := hI.epBelow r rec (hx ▸ hfree.1) hr
      refine ⟨⟨s.counter, .alive⟩, by simp [resetRes, hx], ?_⟩; simp only; omega
    · rw [reset_ne hx]; exact ⟨rec, hr, Nat.le_refl _⟩

/-- Over any number of steps from a reachable state, the same. -/
theorem gen_mono_star {s s' : State} (hreach : Reachable s) (h : Star s s') {r : ResId} {rec : Rec}
    (hr : s.res r = some rec) : ∃ rec', s'.res r = some rec' ∧ rec.gen ≤ rec'.gen := by
  induction h with
  | refl => exact ⟨rec, hr, Nat.le_refl _⟩
  | @tail s1 s2 hstar hstep ih =>
    obtain ⟨rec1, hr1, hle1⟩ := ih
    have hI1 : Inv s1 := inv_reachable (Star.tail_trans hreach hstar)
    obtain ⟨rec2, hr2, hle2⟩ := gen_mono_step hI1 hstep hr1
    exact ⟨rec2, hr2, Nat.le_trans hle1 hle2⟩

/-- When a step ends a resource that was Alive at generation `g`, its new generation is above `g`. -/
theorem end_raises_gen {s s' : State} (_hI : Inv s) (h : Step s s') {r : ResId} {g : Nat}
    (hr : s.res r = some ⟨g, .alive⟩) {rec' : Rec} (hr' : s'.res r = some rec')
    (hend : rec'.live ≠ .alive) : g < rec'.gen := by
  cases h with
  | refuse => rw [hr] at hr'; cases hr'; exact absurd rfl hend
  | derive => rw [setCap_res, hr] at hr'; cases hr'; exact absurd rfl hend
  | remove => rw [setCap_res, hr] at hr'; cases hr'; exact absurd rfl hend
  | spendOnce => rw [setCap_res, hr] at hr'; cases hr'; exact absurd rfl hend
  | transfer => rw [setCap_res, setCap_res, hr] at hr'; cases hr'; exact absurd rfl hend
  | transferDrop => rw [setCap_res, hr] at hr'; cases hr'; exact absurd rfl hend
  | acquire => rw [setCap_res, hr] at hr'; cases hr'; exact absurd rfl hend
  | resourceMint t j e x m g' _ _ _ _ _ _ _ _ =>
    change (s.setRes x ⟨g', .alive⟩).res r = some rec' at hr'
    rw [setRes_res] at hr'
    by_cases hx : r = x
    · simp only [hx, ↓reduceIte] at hr'; cases hr'; exact absurd rfl hend
    · simp only [hx, ↓reduceIte] at hr'; rw [hr] at hr'; cases hr'; exact absurd rfl hend
  | resourceRevoke t e x rec0 _ _ _ hres _ _ _ =>
    change (s.setRes x _).res r = some rec' at hr'
    rw [setRes_res] at hr'
    by_cases hx : r = x
    · simp only [hx, ↓reduceIte] at hr'; cases hr'
      rw [hx, hres] at hr; cases hr; simp only; omega
    · simp only [hx, ↓reduceIte] at hr'; rw [hr] at hr'; cases hr'; exact absurd rfl hend
  | kill t ge c' dg _ hK =>
    obtain ⟨_, _, hge, hdg⟩ := hK
    change killRes s t ge dg r = some rec' at hr'
    rcases killRes_cases s t ge dg r with h | ⟨e, he, hre, h⟩ | ⟨e, he, _, ho, h⟩
    · rw [h, hr] at hr'; cases hr'; exact absurd rfl hend
    · rw [h, hr] at hr'; cases hr'; exact (hge e he _ (hre ▸ hr)).1
    · rw [h, hr] at hr'; cases hr'; exact (hdg e r he ho _ hr).1
  | spawn t u i j sc e nm peers P ct _ _ _ _ _ _ _ _ _ _ _ =>
    change resetRes s e r = some rec' at hr'
    by_cases hx : r = e
    · simp [resetRes, hx] at hr'; subst hr'; exact absurd rfl hend
    · rw [reset_ne hx, hr] at hr'; cases hr'; exact absurd rfl hend
  | supervisor u e ct _ _ _ _ _ =>
    change resetRes s e r = some rec' at hr'
    by_cases hx : r = e
    · simp [resetRes, hx] at hr'; subst hr'; exact absurd rfl hend
    · rw [reset_ne hx, hr] at hr'; cases hr'; exact absurd rfl hend

/-! ## The milestone theorems -/

/-- **CAP-L3 and CAP-L4: a stale capability never authorises anything again.**

If, in any reachable state, a capability's generation is below its resource's, then in EVERY state reachable
from there - after any sequence of steps an adversary can make, including ids being freed and reused - that
capability does not pass the kernel's check. Revocation and death are permanent, and reuse of an id restores
nothing. -/
theorem stale_never_valid {s s' : State} (hreach : Reachable s) (h : Star s s') {c : Cap} {rec : Rec}
    (hr : s.res c.rid = some rec) (hlt : c.gen < rec.gen) : ¬ Live s' c := by
  rintro ⟨rec', hr', _, hg⟩
  obtain ⟨rec'', hr'', hle⟩ := gen_mono_star hreach h hr
  rw [hr'] at hr''; cases hr''
  omega

/-- **Ending is permanent.** If a step ends a resource (revoke or death), every capability for it from that
life or an earlier one is refused in every state that follows, forever. -/
theorem ended_never_valid {s s1 s' : State} (hreach : Reachable s) (hstep : Step s s1) (h : Star s1 s')
    {r : ResId} {g : Nat} (hr : s.res r = some ⟨g, .alive⟩) {rec1 : Rec} (hr1 : s1.res r = some rec1)
    (hend : rec1.live ≠ .alive) {c : Cap} (hc : c.rid = r) (hcg : c.gen ≤ g) : ¬ Live s' c := by
  have hlt := end_raises_gen (inv_reachable hreach) hstep hr hr1 hend
  have hreach1 : Reachable s1 := Star.tail hreach hstep
  exact stale_never_valid hreach1 h (hc ▸ hr1) (by omega)

/-- **CAP-L1, for the authority to start arbitrary code (CLAUDE.md 14.1, step C).** In every reachable state,
only the supervisor holds IMAGE_SPAWN - so only the supervisor can spawn, and no step an adversary can take ever
moves that authority anywhere else. -/
theorem only_supervisor_holds_image_spawn {s : State} (hreach : Reachable s) {t : TaskId} {need : Rights}
    (h : Holds s t IMAGE_SPAWN need) : (s.tasks t).isSup = true := by
  obtain ⟨hl, i, c, hc, hr, _⟩ := h
  exact ((inv_reachable hreach).imgSpawn t hl i c hc hr).1

/-- **SUP-L1.** In every reachable state at most one live task is the supervisor. -/
theorem at_most_one_supervisor {s : State} (hreach : Reachable s) {a b : TaskId}
    (ha : (s.tasks a).live = true) (hsa : (s.tasks a).isSup = true)
    (hb : (s.tasks b).live = true) (hsb : (s.tasks b).isSup = true) : a = b :=
  (inv_reachable hreach).oneSup a b ha hsa hb hsb

/-- **CAP-L5.** The stable gate resources never change - which is what makes the kernel's by-holdings gate
(`holds_resource`, no generation check) sound. -/
theorem stable_fixed {s : State} (hreach : Reachable s) {p : ResId} (hp : p ∈ stableIds) :
    s.res p = some ⟨0, .alive⟩ :=
  (inv_reachable hreach).stable p hp

/-! ## CAP-L2: rights never widen

Each way the kernel derives one capability's rights from another's. Proved bit by bit: two bytes are equal when
every one of their eight bits is (`BitVec.eq_of_getLsbD_eq`), and each bit is a plain true/false case. -/

/-- Removing rights gives a subset. `Rights::without`, used by SEC-7. -/
theorem without_sub (r m : Rights) : Rights.sub (Rights.without r m) r := by
  unfold Rights.sub Rights.without
  apply BitVec.eq_of_getLsbD_eq; intro i _
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_not]
  cases r.getLsbD i <;> simp

/-- What a receiver gets is a subset of what the sender held (SEC-7 can only remove GRANT). -/
theorem narrowRecv_sub (c : Cap) : Rights.sub (narrowRecv c).rights c.rights := by
  unfold narrowRecv; split
  · exact without_sub _ _
  · unfold Rights.sub; apply BitVec.eq_of_getLsbD_eq; intro i _
    simp only [BitVec.getLsbD_and]; cases c.rights.getLsbD i <;> simp

/-- A right a subset has, the whole has. -/
theorem has_of_sub {a b m : Rights} (h : Rights.sub a b) (ha : Rights.has a m) : Rights.has b m := by
  unfold Rights.sub at h; unfold Rights.has at ha ⊢
  apply BitVec.eq_of_getLsbD_eq; intro i _
  have h1 := congrArg (fun x => x.getLsbD i) h
  have h2 := congrArg (fun x => x.getLsbD i) ha
  simp only [BitVec.getLsbD_and] at h1 h2 ⊢
  cases ha' : a.getLsbD i <;> cases hb : b.getLsbD i <;> cases hm : m.getLsbD i <;> simp_all

/-- An installed copy has no right the original lacked (backlog/fixed/122). -/
theorem installCopy_sub {c0 c : Cap} (h : InstallCopy c0 c) : Rights.sub c.rights c0.rights := by
  rcases h with h | h <;> subst h
  · exact narrowRecv_sub c0
  · exact without_sub _ _

theorem installCopy_no_once {c0 c : Cap} (h : InstallCopy c0 c) (hn : ¬ Rights.has c0.rights ONCE) :
    ¬ Rights.has c.rights ONCE := fun ho => hn (has_of_sub (installCopy_sub h) ho)

/-- `DeriveCap`: the copy has the source's rights, plus ONCE at most - and ONCE only LIMITS. -/
theorem derive_sub (r : Rights) (once : Bool) :
    Rights.sub (if once then r ||| ONCE else r) (r ||| ONCE) := by
  unfold Rights.sub; apply BitVec.eq_of_getLsbD_eq; intro i _
  cases once <;> simp only [BitVec.getLsbD_and, BitVec.getLsbD_or, Bool.false_eq_true, ↓reduceIte] <;>
    cases r.getLsbD i <;> cases ONCE.getLsbD i <;> simp

theorem sub_trans {a b c : Rights} (h1 : Rights.sub a b) (h2 : Rights.sub b c) : Rights.sub a c := by
  unfold Rights.sub at h1 h2 ⊢
  rw [← h1, BitVec.and_assoc, h2]

/-- A transfer, one-shot or not: the receiver gets the sender's rights, minus what SEC-7 takes, plus ONCE at most. -/
theorem transfer_sub (g : Cap) (b : Bool) : Rights.sub (narrowRecv (onceIf b g)).rights (g.rights ||| ONCE) :=
  sub_trans (narrowRecv_sub _) (derive_sub g.rights b)

/-- `ResourceMint`: whatever is asked for, the capability has at most READ, WRITE and GRANT. -/
theorem resourceMint_sub (m : Rights) :
    Rights.sub (m &&& (READ ||| WRITE ||| GRANT)) (READ ||| WRITE ||| GRANT) := by
  unfold Rights.sub; apply BitVec.eq_of_getLsbD_eq; intro i _
  simp only [BitVec.getLsbD_and]
  cases m.getLsbD i <;> cases (READ ||| WRITE ||| GRANT).getLsbD i <;> simp

end MISCIS
