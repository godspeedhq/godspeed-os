/-
  MISCIS/Proofs/ReplyTag.lean - what the repaired reply path guarantees (`docs/reply-design.md`, 2026-12-08).

  1. `tcall_returns_its_reply` - a `Call` that returns hands back the reply to THAT call: a message sent on that
     call's reply cap, by whoever held it. Not a late reply to an earlier call, not an ordinary message from the
     server - the two runs `Tests/Reply.lean` reaches on the old kernel - and a worker's reply counts.
     `MISCIS/Proofs/Reply.lean` could prove only that the message came from the called incarnation; this is the
     sentence CLAUDE.md 8.2 says.
  2. `treply_lands` - while a call is awaited, its reply cap's holder can always answer it, and the answer lands,
     whatever is queued: the reply place is never taken. The loss `MISCIS/Proofs/Mailbox.lean` proves on the old
     kernel cannot happen here.

  The method is the other models': an invariant true at boot and kept by every step.
-/
import MISCIS.ReplyTag

namespace MISCIS

/-- What holds of every reachable state after the repair.

1. `fresh`, `capFresh` - no call, and no reply cap, under a number not yet used.
2. `ownLive`, `ownInj` - a task's endpoint is live, and no two tasks own one endpoint.
3. `awaitOk`  - a task awaiting call `n` made it, on its own mailbox, and that mailbox awaits `n`.
4. `awaitedOk` - a mailbox awaiting `n` is the mailbox of call `n`, whose caller awaits `n`.
5. `placeOk`  - what is in a reply place carries the number its mailbox awaits, and that call's cap is spent.
6. `lastOk`   - what a task's last `Call` returned carries that call's number. -/
structure TInv (s : Rt) : Prop where
  fresh     : ∀ n, s.nextCall ≤ n → s.calls n = none
  capFresh  : ∀ n, s.nextCall ≤ n → s.cap n = none
  ownLive   : ∀ t e, s.own t = some e → s.live e = true
  ownInj    : ∀ t t' e, s.own t = some e → s.own t' = some e → t = t'
  awaitOk   : ∀ t n, s.await t = some n →
                ∃ c, s.calls n = some c ∧ c.caller = t ∧ s.own t = some c.mbox ∧ s.awaited c.mbox = some n
  awaitedOk : ∀ e n, s.awaited e = some n → ∃ c, s.calls n = some c ∧ c.mbox = e ∧ s.await c.caller = some n
  placeOk   : ∀ e m, s.place e = some m → ∃ n, s.awaited e = some n ∧ m.ans = some n ∧ s.cap n = none
  lastOk    : ∀ t n m, s.last t = some (n, m) → m.ans = some n

theorem tInv_init : TInv Rt.init where
  fresh     := by intro n _; rfl
  capFresh  := by intro n _; rfl
  ownLive   := by intro t e h; simp [Rt.init] at h
  ownInj    := by intro t t' e h; simp [Rt.init] at h
  awaitOk   := by intro t n h; simp [Rt.init] at h
  awaitedOk := by intro e n h; simp [Rt.init] at h
  placeOk   := by intro e m h; simp [Rt.init] at h
  lastOk    := by intro t n m h; simp [Rt.init] at h

/-- A call that is recorded has a number below the next one. -/
theorem TInv.lt {s : Rt} (hI : TInv s) {n : Nat} {c : CallRec} (h : s.calls n = some c) : n < s.nextCall := by
  apply Nat.lt_of_not_le; intro hle; rw [hI.fresh n hle] at h; cases h

/-- Two tasks awaiting on one mailbox are one task. -/
theorem TInv.sameMbox {s : Rt} (hI : TInv s) {t t' : TaskId} {n n' : Nat}
    (ha : s.await t = some n) (ha' : s.await t' = some n') {c c' : CallRec}
    (hc : s.calls n = some c) (hc' : s.calls n' = some c') (he : c.mbox = c'.mbox) : t = t' := by
  obtain ⟨d, hd, _, ho, _⟩ := hI.awaitOk t n ha
  obtain ⟨d', hd', _, ho', _⟩ := hI.awaitOk t' n' ha'
  rw [hc] at hd; cases hd; rw [hc'] at hd'; cases hd'
  exact hI.ownInj t t' _ ho (by rw [he]; exact ho')

theorem tInv_step {s s' : Rt} (hI : TInv s) (hst : TStep s s') : TInv s' := by
  cases hst with
  | @spawn t e hown hdead =>
    -- No task owns `e`: an owned endpoint is live, and `e` is dead.
    have noOwner : ∀ x, s.own x ≠ some e := by
      intro x hx; have := hI.ownLive x e hx; rw [hdead] at this; cases this
    refine ⟨hI.fresh, hI.capFresh, ?_, ?_, ?_, ?_, ?_, hI.lastOk⟩
    · intro x y hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx; subst hx; simp
      · rw [upd_other _ _ hxt] at hx
        by_cases hy : y = e
        · subst hy; exact absurd hx (noOwner x)
        · rw [upd_other _ _ hy]; exact hI.ownLive x y hx
    · intro x x' y hx hx'; dsimp only at hx hx'
      by_cases h1 : x = t <;> by_cases h2 : x' = t
      · rw [h1, h2]
      · subst h1; simp at hx; subst hx; rw [upd_other _ _ h2] at hx'; exact absurd hx' (noOwner x')
      · subst h2; simp at hx'; subst hx'; rw [upd_other _ _ h1] at hx; exact absurd hx (noOwner x)
      · rw [upd_other _ _ h1] at hx; rw [upd_other _ _ h2] at hx'; exact hI.ownInj x x' y hx hx'
    · intro x n hx; dsimp only at hx ⊢
      obtain ⟨c, hc, hcc, ho, haw⟩ := hI.awaitOk x n hx
      have hxt : x ≠ t := by intro h; subst h; rw [hown] at ho; cases ho
      have hme : c.mbox ≠ e := by intro h; rw [h] at ho; exact noOwner x ho
      exact ⟨c, hc, hcc, by rw [upd_other _ _ hxt]; exact ho, by rw [upd_other _ _ hme]; exact haw⟩
    · intro y n hy; dsimp only at hy ⊢
      by_cases h : y = e
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy; exact hI.awaitedOk y n hy
    · intro y m hy; dsimp only at hy ⊢
      by_cases h : y = e
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy; rw [upd_other _ _ h]; exact hI.placeOk y m hy
  | @kill t e hown hl =>
    have capNone : ∀ n, s.cap n = none →
        (fun k => if s.cap k = some t then none else s.cap k) n = none := by
      intro n h; simp [h]
    refine ⟨hI.fresh, ?_, ?_, ?_, ?_, ?_, ?_, hI.lastOk⟩
    · intro n hn; exact capNone n (hI.capFresh n hn)
    · intro x y hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx
      · rw [upd_other _ _ hxt] at hx
        by_cases hy : y = e
        · subst hy; exact absurd (hI.ownInj x t y hx hown) hxt
        · rw [upd_other _ _ hy]; exact hI.ownLive x y hx
    · intro x x' y hx hx'; dsimp only at hx hx'
      by_cases h1 : x = t
      · subst h1; simp at hx
      · by_cases h2 : x' = t
        · subst h2; simp at hx'
        · rw [upd_other _ _ h1] at hx; rw [upd_other _ _ h2] at hx'; exact hI.ownInj x x' y hx hx'
    · intro x n hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx
      · rw [upd_other _ _ hxt] at hx
        obtain ⟨c, hc, hcc, ho, haw⟩ := hI.awaitOk x n hx
        have hme : c.mbox ≠ e := by intro h; rw [h] at ho; exact hxt (hI.ownInj x t e ho hown)
        exact ⟨c, hc, hcc, by rw [upd_other _ _ hxt]; exact ho, by rw [upd_other _ _ hme]; exact haw⟩
    · intro y n hy; dsimp only at hy ⊢
      by_cases h : y = e
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy
        obtain ⟨c, hc, hcm, haw⟩ := hI.awaitedOk y n hy
        have hct : c.caller ≠ t := by
          intro hct
          obtain ⟨c', hc', _, ho, _⟩ := hI.awaitOk c.caller n haw
          rw [hc] at hc'; cases hc'
          rw [hct, hown, hcm] at ho; exact h (Option.some.inj ho).symm
        exact ⟨c, hc, hcm, by rw [upd_other _ _ hct]; exact haw⟩
    · intro y m hy; dsimp only at hy ⊢
      by_cases h : y = e
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy; rw [upd_other _ _ h]
        obtain ⟨n, haw, hans, hcap⟩ := hI.placeOk y m hy
        exact ⟨n, haw, hans, capNone n hcap⟩
  | send hr hs hd =>
    exact ⟨hI.fresh, hI.capFresh, hI.ownLive, hI.ownInj, hI.awaitOk, hI.awaitedOk, hI.placeOk, hI.lastOk⟩
  | @call t u mb e hr hmb hlm hu hl =>
    have hne : ∀ n c, s.calls n = some c → n ≠ s.nextCall := by
      intro n c hc h; exact absurd (hI.lt hc) (by omega)
    -- Nothing awaits on `mb` yet: only its owner `t` could, and `t` awaits nothing.
    have noWait : ∀ n, s.awaited mb ≠ some n := by
      intro n hn
      obtain ⟨c, hc, hcm, haw⟩ := hI.awaitedOk mb n hn
      obtain ⟨c', hc', hcc, ho, _⟩ := hI.awaitOk c.caller n haw
      rw [hc] at hc'; cases hc'
      have : c.caller = t := hI.ownInj _ _ mb (by rw [← hcm]; exact ho) hmb
      rw [this, hr] at haw; cases haw
    refine ⟨?_, ?_, hI.ownLive, hI.ownInj, ?_, ?_, ?_, hI.lastOk⟩
    · intro n hn; dsimp only at hn ⊢
      have h : n ≠ s.nextCall := by omega
      rw [upd_other _ _ h]; exact hI.fresh n (by omega)
    · intro n hn; dsimp only at hn ⊢
      have h : n ≠ s.nextCall := by omega
      rw [upd_other _ _ h]; exact hI.capFresh n (by omega)
    · intro x n hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx; subst hx
        exact ⟨_, upd_same _ _ _, rfl, hmb, upd_same _ _ _⟩
      · rw [upd_other _ _ hxt] at hx
        obtain ⟨c, hc, hcc, ho, haw⟩ := hI.awaitOk x n hx
        have hme : c.mbox ≠ mb := by intro h; rw [h] at ho; exact hxt (hI.ownInj x t mb ho hmb)
        exact ⟨c, by rw [upd_other _ _ (hne n c hc)]; exact hc, hcc, ho, by rw [upd_other _ _ hme]; exact haw⟩
    · intro y n hy; dsimp only at hy ⊢
      by_cases h : y = mb
      · subst h; simp at hy; subst hy
        exact ⟨_, upd_same _ _ _, rfl, upd_same _ _ _⟩
      · rw [upd_other _ _ h] at hy
        obtain ⟨c, hc, hcm, haw⟩ := hI.awaitedOk y n hy
        have hct : c.caller ≠ t := by intro hct; rw [hct, hr] at haw; cases haw
        exact ⟨c, by rw [upd_other _ _ (hne n c hc)]; exact hc, hcm, by rw [upd_other _ _ hct]; exact haw⟩
    · intro y m hy; dsimp only at hy ⊢
      by_cases h : y = mb
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy; rw [upd_other _ _ h]
        obtain ⟨n, haw, hans, hcap⟩ := hI.placeOk y m hy
        obtain ⟨c, hc, _, _⟩ := hI.awaitedOk y n haw
        exact ⟨n, haw, hans, by rw [upd_other _ _ (hne n c hc)]; exact hcap⟩
  | @move n u u' hc hr =>
    refine ⟨hI.fresh, ?_, hI.ownLive, hI.ownInj, hI.awaitOk, hI.awaitedOk, ?_, hI.lastOk⟩
    · intro k hk; dsimp only
      have h : k ≠ n := by intro h; subst h; rw [hI.capFresh k hk] at hc; cases hc
      rw [upd_other _ _ h]; exact hI.capFresh k hk
    · intro y m hy; dsimp only at hy ⊢
      obtain ⟨k, haw, hans, hcap⟩ := hI.placeOk y m hy
      have h : k ≠ n := by intro h; subst h; rw [hcap] at hc; cases hc
      exact ⟨k, haw, hans, by rw [upd_other _ _ h]; exact hcap⟩
  | @reply n u c src hc hr hn hs hm haw hp =>
    refine ⟨hI.fresh, ?_, hI.ownLive, hI.ownInj, hI.awaitOk, hI.awaitedOk, ?_, hI.lastOk⟩
    · intro k hk; dsimp only
      by_cases h : k = n
      · subst h; simp
      · rw [upd_other _ _ h]; exact hI.capFresh k hk
    · intro y m hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; simp at hy; subst hy; exact ⟨n, haw, rfl, by simp⟩
      · rw [upd_other _ _ h] at hy
        obtain ⟨k, hk, hans, hcap⟩ := hI.placeOk y m hy
        have hkn : k ≠ n := by intro h'; subst h'; rw [hcap] at hc; cases hc
        exact ⟨k, hk, hans, by rw [upd_other _ _ hkn]; exact hcap⟩
  | @timeout t n c ha hn =>
    obtain ⟨c0, hc0, _, ho, _⟩ := hI.awaitOk t n ha
    rw [hn] at hc0; cases hc0
    refine ⟨hI.fresh, hI.capFresh, hI.ownLive, hI.ownInj, ?_, ?_, ?_, hI.lastOk⟩
    · intro x k hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx
      · rw [upd_other _ _ hxt] at hx
        obtain ⟨d, hd, hdc, hdo, hdaw⟩ := hI.awaitOk x k hx
        have hme : d.mbox ≠ c.mbox := fun h => hxt (hI.sameMbox hx ha hd hn h)
        exact ⟨d, hd, hdc, hdo, by rw [upd_other _ _ hme]; exact hdaw⟩
    · intro y k hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy
        obtain ⟨d, hd, hdm, hdaw⟩ := hI.awaitedOk y k hy
        have hct : d.caller ≠ t := by
          intro hct; rw [hct] at hdaw; rw [ha] at hdaw; cases hdaw; rw [hn] at hd; cases hd; exact h hdm.symm
        exact ⟨d, hd, hdm, by rw [upd_other _ _ hct]; exact hdaw⟩
    · intro y m hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy; rw [upd_other _ _ h]; exact hI.placeOk y m hy
  | @ret t n c m ha hn hm hq =>
    obtain ⟨c0, hc0, _, ho, hawn⟩ := hI.awaitOk t n ha
    rw [hn] at hc0; cases hc0
    refine ⟨hI.fresh, hI.capFresh, hI.ownLive, hI.ownInj, ?_, ?_, ?_, ?_⟩
    · intro x k hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx
      · rw [upd_other _ _ hxt] at hx
        obtain ⟨d, hd, hdc, hdo, hdaw⟩ := hI.awaitOk x k hx
        have hme : d.mbox ≠ c.mbox := fun h => hxt (hI.sameMbox hx ha hd hn h)
        exact ⟨d, hd, hdc, hdo, by rw [upd_other _ _ hme]; exact hdaw⟩
    · intro y k hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy
        obtain ⟨d, hd, hdm, hdaw⟩ := hI.awaitedOk y k hy
        have hct : d.caller ≠ t := by
          intro hct; rw [hct] at hdaw; rw [ha] at hdaw; cases hdaw; rw [hn] at hd; cases hd; exact h hdm.symm
        exact ⟨d, hd, hdm, by rw [upd_other _ _ hct]; exact hdaw⟩
    · intro y m' hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy; rw [upd_other _ _ h]; exact hI.placeOk y m' hy
    · intro x k m' hx; dsimp only at hx
      by_cases hxt : x = t
      · subst hxt; simp at hx; obtain ⟨rfl, rfl⟩ := hx
        obtain ⟨k', hk', hans, _⟩ := hI.placeOk c.mbox m hq
        rw [hawn] at hk'; cases hk'; exact hans
      · rw [upd_other _ _ hxt] at hx; exact hI.lastOk x k m' hx
  | @dead t n c ha hn hgone hq =>
    refine ⟨hI.fresh, hI.capFresh, hI.ownLive, hI.ownInj, ?_, ?_, ?_, hI.lastOk⟩
    · intro x k hx; dsimp only at hx ⊢
      by_cases hxt : x = t
      · subst hxt; simp at hx
      · rw [upd_other _ _ hxt] at hx
        obtain ⟨d, hd, hdc, hdo, hdaw⟩ := hI.awaitOk x k hx
        have hme : d.mbox ≠ c.mbox := fun h => hxt (hI.sameMbox hx ha hd hn h)
        exact ⟨d, hd, hdc, hdo, by rw [upd_other _ _ hme]; exact hdaw⟩
    · intro y k hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; simp at hy
      · rw [upd_other _ _ h] at hy
        obtain ⟨d, hd, hdm, hdaw⟩ := hI.awaitedOk y k hy
        have hct : d.caller ≠ t := by
          intro hct; rw [hct] at hdaw; rw [ha] at hdaw; cases hdaw; rw [hn] at hd; cases hd; exact h hdm.symm
        exact ⟨d, hd, hdm, by rw [upd_other _ _ hct]; exact hdaw⟩
    · intro y m hy; dsimp only at hy ⊢
      by_cases h : y = c.mbox
      · subst h; rw [hq] at hy; cases hy
      · rw [upd_other _ _ h]; exact hI.placeOk y m hy
  | recv hr hmb hq =>
    exact ⟨hI.fresh, hI.capFresh, hI.ownLive, hI.ownInj, hI.awaitOk, hI.awaitedOk, hI.placeOk, hI.lastOk⟩

theorem tInv_star {a b : Rt} (h : TStar a b) (ha : TInv a) : TInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact tInv_step ih hs

theorem tInv_reachable {s : Rt} (h : TReachable s) : TInv s := tInv_star h tInv_init

/-! ## The two guarantees -/

/-- **A `Call` returns its own reply** (CLAUDE.md 8.2, amendment 2026-12-08): what a task's last `Call` returned was
sent on that call's reply cap. -/
theorem tcall_returns_its_reply {s : Rt} (h : TReachable s) {t : TaskId} {n : Nat} {m : RMsg}
    (hl : s.last t = some (n, m)) : m.ans = some n :=
  (tInv_reachable h).lastOk t n m hl

/-- **A reply always lands** (8.5, amendment 2026-12-08): while task `t` awaits call `n`, whoever holds `n`'s reply
cap can answer it, and the answer is in `t`'s reply place - whatever `t`'s queue holds, which this does not ask. -/
theorem treply_lands {s : Rt} (h : TReachable s) {t u : TaskId} {n : Nat} {c : CallRec} {src : Option Inc}
    (ha : s.await t = some n) (hn : s.calls n = some c) (hc : s.cap n = some u) (hr : s.await u = none)
    (hs : TStamp s u src) :
    ∃ s', TStep s s' ∧ s'.place c.mbox = some ⟨src, some n⟩ := by
  have hI := tInv_reachable h
  obtain ⟨c0, hc0, _, ho, haw⟩ := hI.awaitOk t n ha
  rw [hn] at hc0; cases hc0
  have hp : s.place c.mbox = none := by
    cases hpm : s.place c.mbox with
    | none => rfl
    | some m =>
      obtain ⟨k, hk, _, hcap⟩ := hI.placeOk c.mbox m hpm
      rw [haw] at hk; cases hk; rw [hcap] at hc; cases hc
  exact ⟨_, TStep.reply hc hr hn hs (hI.ownLive t c.mbox ho) haw hp, by simp⟩

/-- What is in a reply place is the reply to the call its mailbox awaits - never a reply to an earlier call. -/
theorem tplace_is_awaited {s : Rt} (h : TReachable s) {e : ResId} {m : RMsg} (hp : s.place e = some m) :
    ∃ n, s.awaited e = some n ∧ m.ans = some n :=
  let ⟨n, h1, h2, _⟩ := (tInv_reachable h).placeOk e m hp; ⟨n, h1, h2⟩

end MISCIS
