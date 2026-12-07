/-
  MISCIS/Proofs/Reply.lean - what the reply path guarantees, and why.

  Two theorems, each a sentence about `call_dequeue`:

  1. `call_returns_called_incarnation` - a `Call` that returns hands back a message the CALLED INCARNATION sent:
     never another endpoint's, never a dead predecessor's on the same id, never a later successor's (D5).
  2. `replyDead_final` - `ReplyDead` is never premature: when a call's incarnation is over and nothing from it
     is queued, nothing from it ever will be. A caller told `ReplyDead` was not told it too soon.

  What is NOT a theorem, because it is false, is "a `Call` returns its own reply". Tests/Reply.lean shows three
  reachable runs where it does not: a late reply to an earlier, timed-out call; an ordinary message from the
  target; and a reply sent by a worker the reply cap was moved to, which the caller never takes at all.

  The method is the other models': an invariant true at boot and kept by every step, so true of every reachable
  state; and for (2), a property kept by every step from the moment a call's incarnation ends.
-/
import MISCIS.Reply

namespace MISCIS

/-! ## Counting and taking stamped messages -/

theorem countFrom_cons (i : Inc) (m : RMsg) (l : List RMsg) :
    countFrom i (m :: l) = countFrom i l + (if m.src = some i then 1 else 0) := by
  simp [countFrom, List.countP_cons]

theorem countFrom_append (i : Inc) (l : List RMsg) (m : RMsg) :
    countFrom i (l ++ [m]) = countFrom i l + (if m.src = some i then 1 else 0) := by
  simp [countFrom, List.countP_append]

/-- `takeFrom` takes a message carrying the stamp asked for, and exactly one of them. -/
theorem takeFrom_some {i : Inc} : ∀ {l : List RMsg} {m : RMsg} {rest : List RMsg},
    takeFrom i l = some (m, rest) → m.src = some i ∧ countFrom i rest + 1 = countFrom i l
  | [], _, _, h => by simp [takeFrom] at h
  | x :: xs, m, rest, h => by
    unfold takeFrom at h
    by_cases hx : x.src = some i
    · simp only [hx, ↓reduceIte] at h
      simp only [Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      exact ⟨hx, by rw [countFrom_cons]; simp [hx]⟩
    · simp only [hx, ↓reduceIte] at h
      split at h
      · rename_i r rest' heq
        simp only [Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        obtain ⟨h1, h2⟩ := takeFrom_some heq
        exact ⟨h1, by rw [countFrom_cons, countFrom_cons]; simp only [hx, ↓reduceIte]; omega⟩
      · cases h

/-- `takeFrom` finds nothing only when no message carries the stamp. -/
theorem takeFrom_none {i : Inc} : ∀ {l : List RMsg}, takeFrom i l = none → countFrom i l = 0
  | [], _ => by simp [countFrom]
  | x :: xs, h => by
    unfold takeFrom at h
    by_cases hx : x.src = some i
    · simp only [hx, ↓reduceIte] at h; cases h
    · simp only [hx, ↓reduceIte] at h
      split at h
      · cases h
      · rename_i heq
        rw [countFrom_cons, takeFrom_none heq]; simp [hx]

/-- Taking any message out of a queue never raises the count of another stamp. -/
theorem takeFrom_le {j : Inc} (i : Inc) : ∀ {l : List RMsg} {m : RMsg} {rest : List RMsg},
    takeFrom j l = some (m, rest) → countFrom i rest ≤ countFrom i l
  | [], _, _, h => by simp [takeFrom] at h
  | x :: xs, m, rest, h => by
    unfold takeFrom at h
    by_cases hx : x.src = some j
    · simp only [hx, ↓reduceIte] at h
      simp only [Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      rw [countFrom_cons]; omega
    · simp only [hx, ↓reduceIte] at h
      split at h
      · rename_i r rest' heq
        simp only [Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        have := takeFrom_le i heq
        rw [countFrom_cons, countFrom_cons]; omega
      · cases h

/-- A stamp names a live incarnation: the kernel stamps a send with the sender's own endpoint as it is now. -/
theorem stamp_alive {s : Rp} {u : TaskId} {j : Inc} (h : Stamp s u (some j)) : s.alive j := by
  rcases h with ⟨e, _, hl, hj⟩ | ⟨_, hj⟩
  · cases hj; exact ⟨hl, rfl⟩
  · cases hj

/-! ## The invariant -/

/-- What holds of every reachable reply-side state.

1. `liveLt`  - a live endpoint's generation was handed out already: it is below the next one.
2. `genLe`   - no endpoint's generation is past the next one.
3. `fresh`   - no call is recorded under a number not yet used.
4. `callLt`  - every call names an incarnation that existed: its generation is below the next one.
5. `awaitOk` - a task awaiting call `n` is the task that made it.
6. `lastOk`  - the message a task's last `Call` returned carries the stamp of the incarnation that call named. -/
structure RInv (s : Rp) : Prop where
  liveLt  : ∀ e, s.live e = true → s.gen e < s.nextGen
  genLe   : ∀ e, s.gen e ≤ s.nextGen
  fresh   : ∀ n, s.nextCall ≤ n → s.calls n = none
  callLt  : ∀ n c, s.calls n = some c → c.tgt.2 < s.nextGen
  awaitOk : ∀ t n, s.await t = some n → ∃ c, s.calls n = some c ∧ c.caller = t
  lastOk  : ∀ t n m, s.last t = some (n, m) → ∃ c, s.calls n = some c ∧ c.caller = t ∧ m.src = some c.tgt

theorem rInv_init : RInv Rp.init where
  liveLt  := by intro e h; simp [Rp.init] at h
  genLe   := by intro e; simp [Rp.init]
  fresh   := by intro n _; rfl
  callLt  := by intro n c h; simp [Rp.init] at h
  awaitOk := by intro t n h; simp [Rp.init] at h
  lastOk  := by intro t n m h; simp [Rp.init] at h

theorem rInv_step {s s' : Rp} (hI : RInv s) (hst : RStep s s') : RInv s' := by
  cases hst with
  | @spawn t e hown hdead =>
    refine ⟨?_, ?_, hI.fresh, ?_, hI.awaitOk, hI.lastOk⟩
    · intro x hx; dsimp only at hx ⊢
      by_cases h : x = e
      · subst h; simp
      · rw [upd_other _ _ h] at hx; rw [upd_other _ _ h]; have := hI.liveLt x hx; omega
    · intro x; dsimp only
      by_cases h : x = e
      · subst h; simp
      · rw [upd_other _ _ h]; have := hI.genLe x; omega
    · intro n c hc; have := hI.callLt n c hc; dsimp only; omega
  | @kill t e hown hl =>
    refine ⟨?_, ?_, hI.fresh, hI.callLt, ?_, hI.lastOk⟩
    · intro x hx; dsimp only at hx ⊢
      by_cases h : x = e
      · subst h; simp at hx
      · rw [upd_other _ _ h] at hx; rw [upd_other _ _ h]; exact hI.liveLt x hx
    · intro x; dsimp only
      by_cases h : x = e
      · subst h; simp; exact hI.liveLt x hl
      · rw [upd_other _ _ h]; exact hI.genLe x
    · intro u n hu; dsimp only at hu
      by_cases h : u = t
      · subst h; simp at hu
      · rw [upd_other _ _ h] at hu; exact hI.awaitOk u n hu
  | send hr hs hd => exact ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, hI.awaitOk, hI.lastOk⟩
  | @call t u mb e hr hmb hlm hu hl =>
    have hnone : s.calls s.nextCall = none := hI.fresh _ (Nat.le_refl _)
    have hne : ∀ n c, s.calls n = some c → n ≠ s.nextCall := by
      intro n c hc h; subst h; rw [hnone] at hc; cases hc
    refine ⟨hI.liveLt, hI.genLe, ?_, ?_, ?_, ?_⟩
    · intro n hn; dsimp only at hn ⊢
      have h : n ≠ s.nextCall := by omega
      rw [upd_other _ _ h]; exact hI.fresh n (by omega)
    · intro n c hc; dsimp only at hc ⊢
      by_cases h : n = s.nextCall
      · subst h; simp at hc; subst hc; exact hI.liveLt e hl
      · rw [upd_other _ _ h] at hc; exact hI.callLt n c hc
    · intro x n hx; dsimp only at hx ⊢
      by_cases h : x = t
      · subst h; simp at hx; subst hx; exact ⟨_, upd_same _ _ _, rfl⟩
      · rw [upd_other _ _ h] at hx
        obtain ⟨c, hc, hcc⟩ := hI.awaitOk x n hx
        exact ⟨c, by rw [upd_other _ _ (hne n c hc)]; exact hc, hcc⟩
    · intro x n m hx; dsimp only at hx ⊢
      obtain ⟨c, hc, hcc, hm⟩ := hI.lastOk x n m hx
      exact ⟨c, by rw [upd_other _ _ (hne n c hc)]; exact hc, hcc, hm⟩
  | move hc hr => exact ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, hI.awaitOk, hI.lastOk⟩
  | reply hc hr hn hs hm => exact ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, hI.awaitOk, hI.lastOk⟩
  | @timeout t n ha =>
    refine ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, ?_, hI.lastOk⟩
    intro x k hx; dsimp only at hx
    by_cases h : x = t
    · subst h; simp at hx
    · rw [upd_other _ _ h] at hx; exact hI.awaitOk x k hx
  | @ret t n c m rest ha hn hm hq =>
    refine ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, ?_, ?_⟩
    · intro x k hx; dsimp only at hx
      by_cases h : x = t
      · subst h; simp at hx
      · rw [upd_other _ _ h] at hx; exact hI.awaitOk x k hx
    · intro x k m' hx; dsimp only at hx
      by_cases h : x = t
      · subst h; simp at hx; obtain ⟨rfl, rfl⟩ := hx
        obtain ⟨c', hc', hcc⟩ := hI.awaitOk x _ ha
        rw [hn] at hc'; cases hc'
        exact ⟨c, hn, hcc, (takeFrom_some hq).1⟩
      · rw [upd_other _ _ h] at hx; exact hI.lastOk x k m' hx
  | @dead t n c ha hn hgone hq =>
    refine ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, ?_, hI.lastOk⟩
    intro x k hx; dsimp only at hx
    by_cases h : x = t
    · subst h; simp at hx
    · rw [upd_other _ _ h] at hx; exact hI.awaitOk x k hx
  | recv hr hmb hq => exact ⟨hI.liveLt, hI.genLe, hI.fresh, hI.callLt, hI.awaitOk, hI.lastOk⟩

theorem rInv_star {a b : Rp} (h : RStar a b) (ha : RInv a) : RInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact rInv_step ih hs

theorem rInv_reachable {s : Rp} (h : RReachable s) : RInv s := rInv_star h rInv_init

/-! ## An incarnation that is over stays over, and sends nothing more -/

/-- Incarnation `i` existed once (its generation was handed out) and is not the live one now. -/
def Over (s : Rp) (i : Inc) : Prop := ¬ s.alive i ∧ i.2 < s.nextGen

/-- One step keeps an incarnation over, and adds no message carrying its stamp to any queue: generations are
never handed out twice, and the kernel stamps only with the sender's live incarnation. -/
theorem over_step {s s' : Rp} {i : Inc} (hst : RStep s s') (ho : Over s i) :
    Over s' i ∧ ∀ d, countFrom i (s'.q d) ≤ countFrom i (s.q d) := by
  obtain ⟨hna, hlt⟩ := ho
  have noI : ∀ (j : Inc), s.alive j → j ≠ i := by
    intro j hj h; subst h; exact hna hj
  cases hst with
  | @spawn t e hown hdead =>
    refine ⟨⟨?_, ?_⟩, ?_⟩
    · intro ha; obtain ⟨hl, hg⟩ := ha; dsimp only at hl hg
      by_cases h : i.1 = e
      · rw [h] at hg; simp at hg; omega
      · rw [upd_other _ _ h] at hl hg; exact hna ⟨hl, hg⟩
    · dsimp only; omega
    · intro d; dsimp only
      by_cases h : d = e
      · subst h; simp [countFrom]
      · rw [upd_other _ _ h]; exact Nat.le_refl _
  | @kill t e hown hl =>
    refine ⟨⟨?_, hlt⟩, ?_⟩
    · intro ha; obtain ⟨hl', hg⟩ := ha; dsimp only at hl' hg
      by_cases h : i.1 = e
      · rw [h] at hl'; simp at hl'
      · rw [upd_other _ _ h] at hl' hg; exact hna ⟨hl', hg⟩
    · intro d; dsimp only
      by_cases h : d = e
      · subst h; simp [countFrom]
      · rw [upd_other _ _ h]; exact Nat.le_refl _
  | @send u d src hr hs hd =>
    refine ⟨⟨hna, hlt⟩, ?_⟩
    intro x; dsimp only
    by_cases h : x = d
    · subst h; rw [upd_same, countFrom_append]
      have : src ≠ some i := by
        intro he; subst he; exact hna (stamp_alive hs)
      simp [this]
    · rw [upd_other _ _ h]; exact Nat.le_refl _
  | @call t u mb e hr hmb hlm hu hl =>
    refine ⟨⟨hna, hlt⟩, ?_⟩
    intro x; dsimp only
    by_cases h : x = e
    · subst h; rw [upd_same, countFrom_append]
      have : some (mb, s.gen mb) ≠ some i := by
        intro he; exact noI (mb, s.gen mb) ⟨hlm, rfl⟩ (Option.some.inj he)
      simp [this]
    · rw [upd_other _ _ h]; exact Nat.le_refl _
  | move hc hr => exact ⟨⟨hna, hlt⟩, fun _ => Nat.le_refl _⟩
  | @reply n u c src hc hr hn hs hm =>
    refine ⟨⟨hna, hlt⟩, ?_⟩
    intro x; dsimp only
    by_cases h : x = c.mbox
    · subst h; rw [upd_same, countFrom_append]
      have : src ≠ some i := by
        intro he; subst he; exact hna (stamp_alive hs)
      simp [this]
    · rw [upd_other _ _ h]; exact Nat.le_refl _
  | timeout ha => exact ⟨⟨hna, hlt⟩, fun _ => Nat.le_refl _⟩
  | @ret t n c m rest ha hn hm hq =>
    refine ⟨⟨hna, hlt⟩, ?_⟩
    intro x; dsimp only
    by_cases h : x = c.mbox
    · subst h; rw [upd_same]; exact takeFrom_le i hq
    · rw [upd_other _ _ h]; exact Nat.le_refl _
  | dead ha hn hgone hq => exact ⟨⟨hna, hlt⟩, fun _ => Nat.le_refl _⟩
  | @recv t mb m rest hr hmb hq =>
    refine ⟨⟨hna, hlt⟩, ?_⟩
    intro x; dsimp only
    by_cases h : x = mb
    · subst h; rw [upd_same, hq, countFrom_cons]; omega
    · rw [upd_other _ _ h]; exact Nat.le_refl _

theorem over_star {a b : Rp} (h : RStar a b) {i : Inc} (ho : Over a i) :
    Over b i ∧ ∀ d, countFrom i (b.q d) ≤ countFrom i (a.q d) := by
  induction h with
  | refl => exact ⟨ho, fun _ => Nat.le_refl _⟩
  | tail _ hs ih =>
    obtain ⟨hb, hle⟩ := ih
    obtain ⟨hc, hle'⟩ := over_step hs hb
    exact ⟨hc, fun d => Nat.le_trans (hle' d) (hle d)⟩

/-! ## The milestone theorems, stated for a reader -/

/-- IPC-L5, as the kernel keeps it: the message a `Call` returns was sent by the incarnation that call named -
the target's endpoint at the generation the caller's capability carried. Never another endpoint's, never a
dead predecessor's on a reused id, never a successor's (backlog/90 D5). It does NOT say the message is the
answer to THIS call; Tests/Reply.lean shows it need not be. -/
theorem call_returns_called_incarnation {s : Rp} (h : RReachable s) {t : TaskId} {n : Nat} {m : RMsg}
    (hl : s.last t = some (n, m)) : ∃ c, s.calls n = some c ∧ c.caller = t ∧ m.src = some c.tgt :=
  (rInv_reachable h).lastOk t n m hl

/-- `ReplyDead` is never premature. When call `n`'s incarnation is no longer the live one and nothing it sent
is in the caller's mailbox - the two conditions under which `call_dequeue` answers `ReplyDead` - then in every
state after, nothing from that incarnation is in the mailbox either: no reply was still on its way. -/
theorem replyDead_final {s : Rp} (h : RReachable s) {n : Nat} {c : CallRec} (hn : s.calls n = some c)
    (hgone : ¬ s.alive c.tgt) (hq : takeFrom c.tgt (s.q c.mbox) = none)
    {s' : Rp} (hs : RStar s s') : countFrom c.tgt (s'.q c.mbox) = 0 := by
  have ho : Over s c.tgt := ⟨hgone, (rInv_reachable h).callLt n c hn⟩
  have h1 := (over_star hs ho).2 c.mbox
  rw [takeFrom_none hq] at h1
  omega

end MISCIS
