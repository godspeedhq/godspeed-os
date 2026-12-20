/-
  MISCIS/Proofs/IPC.lean - what holds of every reachable IPC state, and why.

  The invariant `IpcInv` has six parts. Each is a sentence a reader can check against CLAUDE.md 8:

  1. `bound`     - no queue holds more than sixteen messages (8.5).
  2. `blkRun`    - a task is blocked sending to `e` exactly when it holds a send record for `e`: no task waits with
                   nothing recorded that could wake it, and no record names a task that is not waiting (D1, D3).
  3. `blkFull`   - a send record waits only on a LIVE endpoint whose queue is FULL: a sender is never left waiting
                   on a dead endpoint, nor on one with room (8.4, 8.6).
  4. `waitLive`  - every wait - send, receive, reply - is on a live endpoint: when an endpoint dies, everybody
                   waiting on it has been woken (8.6, the `ReplyDead` amendment).
  5. `recvEmpty` - a task blocked receiving on `e` sees an empty queue: no receiver sleeps beside a message
                   (the lost-wakeup property).
  6. `deadEmpty` - a dead endpoint's queue is empty (8.6, "queue drained").

  The method is the capability model's: the invariant holds at boot (`ipcInv_init`), every step keeps it
  (`ipcInv_step`), so by induction every reachable state has it (`ipcInv_reachable`).
-/
import MISCIS.IPC

namespace MISCIS

structure IpcInv (s : Ipc) : Prop where
  bound     : ∀ e, (s.q e).length ≤ QUEUE_DEPTH
  blkRun    : ∀ t e, s.run t = .sending e ↔ ∃ m, s.blk t = some (e, m)
  blkFull   : ∀ t e m, s.blk t = some (e, m) → s.live e = true ∧ (s.q e).length = QUEUE_DEPTH
  waitLive  : ∀ t e, (s.run t).ep = some e → s.live e = true
  recvEmpty : ∀ t e, s.run t = .receiving e → s.q e = []
  deadEmpty : ∀ e, s.live e = false → s.q e = []

theorem ipcInv_init : IpcInv Ipc.init where
  bound     := by intro e; simp [Ipc.init, QUEUE_DEPTH]
  blkRun    := by intro t e; simp [Ipc.init]
  blkFull   := by intro t e m h; simp [Ipc.init] at h
  waitLive  := by intro t e h; simp [Ipc.init, Run.ep] at h
  recvEmpty := by intro t e h; simp [Ipc.init] at h
  deadEmpty := by intro e _; rfl

/-! ## Small facts about the helpers -/

theorem wakeOn_ep (e : ResId) (r : Run) : (wakeOn e r).ep = if r.ep = some e then none else r.ep := by
  unfold wakeOn; split <;> simp_all [Run.ep]

theorem wakeOn_sending {e e' : ResId} {r : Run} : wakeOn e r = .sending e' ↔ r = .sending e' ∧ e' ≠ e := by
  unfold wakeOn
  split
  · rename_i h
    constructor
    · intro h'; cases h'
    · rintro ⟨rfl, hne⟩; simp [Run.ep] at h; exact absurd h hne
  · rename_i h
    constructor
    · intro h'; subst h'; refine ⟨rfl, ?_⟩; intro he; subst he; simp [Run.ep] at h
    · rintro ⟨rfl, _⟩; rfl

theorem wakeOn_receiving {e e' : ResId} {r : Run} : wakeOn e r = .receiving e' → r = .receiving e' ∧ e' ≠ e := by
  unfold wakeOn
  split
  · intro h'; cases h'
  · rename_i h; intro h'; subst h'; refine ⟨rfl, ?_⟩; intro he; subst he; simp [Run.ep] at h

theorem dropOn_some {e e' : ResId} {o : Option (ResId × Msg)} {m : Msg} :
    dropOn e o = some (e', m) ↔ o = some (e', m) ∧ e' ≠ e := by
  unfold dropOn
  split
  · rename_i e'' m''
    split
    · rename_i h; subst h
      constructor
      · intro h'; cases h'
      · rintro ⟨h1, h2⟩; cases h1; exact absurd rfl h2
    · rename_i h
      constructor
      · intro h'; cases h'; exact ⟨rfl, h⟩
      · rintro ⟨h1, _⟩; exact h1
  · simp

theorem wakeRecv_ep (e : ResId) (r : Run) : (wakeRecv e r).ep = if r = .receiving e then none else r.ep := by
  unfold wakeRecv; split <;> simp_all [Run.ep]

theorem wakeRecv_ne {e : ResId} {r : Run} (h : r ≠ .receiving e) : wakeRecv e r = r := by
  unfold wakeRecv; simp [h]

theorem wakeRecv_eq_receiving {e e' : ResId} {r : Run} : wakeRecv e r = .receiving e' → r = .receiving e' ∧ e' ≠ e := by
  unfold wakeRecv
  split
  · intro h; cases h
  · rename_i h; intro h'; subst h'; exact ⟨rfl, fun he => h (by rw [he])⟩

theorem wakeRecv_eq_sending {e e' : ResId} {r : Run} : wakeRecv e r = .sending e' ↔ r = .sending e' := by
  unfold wakeRecv
  split
  · rename_i h; subst h; simp
  · simp

/-! ## Each step keeps the invariant -/

theorem ipcInv_register {s : Ipc} (hI : IpcInv s) {e : ResId} {g : Nat} (hdead : s.live e = false) :
    IpcInv { s with
             live := upd s.live e true, q := upd s.q e [],
             blk := fun u => dropOn e (s.blk u),
             run := fun u => if (s.blk u).map Prod.fst = some e then .ready else s.run u,
             gen := upd s.gen e g } where
  bound := by
    intro x
    try dsimp only at *; by_cases hx : x = e
    · subst hx; simp [QUEUE_DEPTH]
    · rw [upd_other _ _ hx]; exact hI.bound x
  blkRun := by
    intro t x
    try dsimp only at *
    show (if (s.blk t).map Prod.fst = some e then Run.ready else s.run t) = .sending x ↔ ∃ m, dropOn e (s.blk t) = some (x, m)
    simp only [dropOn_some]
    split
    · rename_i h
      constructor
      · intro h'; cases h'
      · rintro ⟨m, hb, hne⟩; rw [hb] at h; simp at h; exact absurd h hne
    · rename_i h
      rw [hI.blkRun t x]
      constructor
      · rintro ⟨m, hb⟩; refine ⟨m, hb, ?_⟩; intro hx; subst hx; rw [hb] at h; simp at h
      · rintro ⟨m, hb, _⟩; exact ⟨m, hb⟩
  blkFull := by
    intro t x m h
    try dsimp only at *
    rw [dropOn_some] at h
    obtain ⟨hb, hne⟩ := h
    obtain ⟨hl, hlen⟩ := hI.blkFull t x m hb
    exact ⟨by rw [upd_other _ _ hne]; exact hl, by rw [upd_other _ _ hne]; exact hlen⟩
  waitLive := by
    intro t x h
    try dsimp only at *
    by_cases hx : x = e
    · subst hx; simp
    · rw [upd_other _ _ hx]
      split at h
      · simp [Run.ep] at h
      · exact hI.waitLive t x h
  recvEmpty := by
    intro t x h
    try dsimp only at *
    split at h
    · cases h
    · by_cases hx : x = e
      · subst hx; simp
      · rw [upd_other _ _ hx]; exact hI.recvEmpty t x h
  deadEmpty := by
    intro x h
    try dsimp only at *
    by_cases hx : x = e
    · subst hx; simp
    · rw [upd_other _ _ hx] at h ⊢; exact hI.deadEmpty x h

/-- The register step never finds a stale blocked sender: every send record is on a LIVE endpoint (`blkFull`), and
`register` runs only on a dead one. So the clearing in `register` - which before 2026-12-06 dropped the record and
woke nobody (D36) - acts on nothing in any reachable state. The fix is defence in depth: it matters only if the
kill path's drain is ever missed, which is what D28's message was there to report. -/
theorem register_finds_none {s : Ipc} (hI : IpcInv s) {e : ResId} (hdead : s.live e = false) :
    ∀ u m, s.blk u ≠ some (e, m) := by
  intro u m hb
  have := (hI.blkFull u e m hb).1
  rw [hdead] at this; cases this

/-- The second clearing D37 added, at a slot's REUSE (`reserve_task_slot` calls `forget_blocked_sender`), finds
nothing in any reachable state either: a blocked-send record belongs to a task that is sending (`blkRun`), and a
slot is spawned into only when its task is dead. The kernel needs it because its kill is not one step - a task
killed in the middle of a system call on another core can block after the clearing at its death (D37) - while the
model's `killTask` is atomic, so here the clearing at death is already the whole of it. -/
theorem spawn_finds_none {s : Ipc} (hI : IpcInv s) {t : TaskId} (hd : s.run t = .dead) : s.blk t = none := by
  cases hb : s.blk t with
  | none => rfl
  | some p =>
    have := (hI.blkRun t p.1).2 ⟨p.2, by rw [hb]⟩
    rw [hd] at this; cases this

theorem ipcInv_sendRoom {s : Ipc} (hI : IpcInv s) {e : ResId} {m : Msg}
    (hl : s.live e = true) (hroom : (s.q e).length < QUEUE_DEPTH) :
    IpcInv { s with q := upd s.q e (s.q e ++ [m]), run := fun u => wakeRecv e (s.run u) } where
  bound := by
    intro x
    try dsimp only at *; by_cases hx : x = e
    · subst hx; simp; unfold QUEUE_DEPTH at *; omega
    · rw [upd_other _ _ hx]; exact hI.bound x
  blkRun := by
    intro u x
    try dsimp only at *; show wakeRecv e (s.run u) = .sending x ↔ _
    rw [wakeRecv_eq_sending]; exact hI.blkRun u x
  blkFull := by
    intro u x m' hb
    try dsimp only at *
    obtain ⟨hlx, hlen⟩ := hI.blkFull u x m' hb
    by_cases hx : x = e
    · subst hx; unfold QUEUE_DEPTH at *; omega
    · exact ⟨hlx, by show (upd s.q e _ x).length = _; rw [upd_other _ _ hx]; exact hlen⟩
  waitLive := by
    intro u x h
    try dsimp only at *
    show s.live x = true
    change (wakeRecv e (s.run u)).ep = some x at h
    rw [wakeRecv_ep] at h
    split at h
    · cases h
    · exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change wakeRecv e (s.run u) = .receiving x at h
    obtain ⟨h1, hne⟩ := wakeRecv_eq_receiving h
    show upd s.q e _ x = []
    rw [upd_other _ _ hne]; exact hI.recvEmpty u x h1
  deadEmpty := by
    intro x h
    try dsimp only at *
    by_cases hx : x = e
    · subst hx; simp_all
    · show upd s.q e _ x = []; rw [upd_other _ _ hx]; exact hI.deadEmpty x h

theorem ipcInv_sendFull {s : Ipc} (hI : IpcInv s) {t : TaskId} {e : ResId} {m : Msg}
    (hr : s.run t = .ready) (hl : s.live e = true) (hfull : (s.q e).length = QUEUE_DEPTH) :
    IpcInv { s with blk := upd s.blk t (some (e, m)), run := upd s.run t (.sending e),
                    seq := upd s.seq t s.next, next := s.next + 1 } where
  bound := hI.bound
  blkRun := by
    intro u x
    try dsimp only at *
    show upd s.run t (.sending e) u = .sending x ↔ ∃ m', upd s.blk t (some (e, m)) u = some (x, m')
    by_cases hu : u = t
    · subst hu; simp only [upd_same]
      constructor
      · intro h; cases h; exact ⟨m, rfl⟩
      · rintro ⟨m', h⟩; cases h; rfl
    · rw [upd_other _ _ hu, upd_other _ _ hu]; exact hI.blkRun u x
  blkFull := by
    intro u x m' hb
    try dsimp only at *
    change upd s.blk t (some (e, m)) u = some (x, m') at hb
    by_cases hu : u = t
    · subst hu; simp only [upd_same] at hb; cases hb; exact ⟨hl, hfull⟩
    · rw [upd_other _ _ hu] at hb; exact hI.blkFull u x m' hb
  waitLive := by
    intro u x h
    try dsimp only at *
    change (upd s.run t (.sending e) u).ep = some x at h
    by_cases hu : u = t
    · subst hu; simp only [upd_same, Run.ep] at h; cases h; exact hl
    · rw [upd_other _ _ hu] at h; exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change upd s.run t (.sending e) u = .receiving x at h
    by_cases hu : u = t
    · subst hu; simp only [upd_same] at h; cases h
    · rw [upd_other _ _ hu] at h; exact hI.recvEmpty u x h
  deadEmpty := hI.deadEmpty

theorem ipcInv_call {s : Ipc} (hI : IpcInv s) {t : TaskId} {e : ResId} {m : Msg}
    (hr : s.run t = .ready) (hl : s.live e = true) (hroom : (s.q e).length < QUEUE_DEPTH) :
    IpcInv { s with q := upd s.q e (s.q e ++ [m]),
                    run := upd (fun u => wakeRecv e (s.run u)) t (.awaiting e) } := by
  have h0 := ipcInv_sendRoom (m := m) hI hl hroom
  exact {
    bound := h0.bound
    blkRun := by
      intro u x
      show upd (fun u => wakeRecv e (s.run u)) t (.awaiting e) u = .sending x ↔ _
      by_cases hu : u = t
      · subst hu; simp only [upd_same]
        constructor
        · intro h; cases h
        · rintro ⟨m', hb⟩; have := (hI.blkRun u x).2 ⟨m', hb⟩; rw [hr] at this; cases this
      · rw [upd_other _ _ hu]; exact h0.blkRun u x
    blkFull := h0.blkFull
    waitLive := by
      intro u x h
      change (upd (fun u => wakeRecv e (s.run u)) t (.awaiting e) u).ep = some x at h
      by_cases hu : u = t
      · subst hu; simp only [upd_same, Run.ep] at h; cases h; exact hl
      · rw [upd_other _ _ hu] at h; exact h0.waitLive u x h
    recvEmpty := by
      intro u x h
      change upd (fun u => wakeRecv e (s.run u)) t (.awaiting e) u = .receiving x at h
      by_cases hu : u = t
      · subst hu; simp only [upd_same] at h; cases h
      · rw [upd_other _ _ hu] at h; exact h0.recvEmpty u x h
    deadEmpty := h0.deadEmpty }

theorem ipcInv_reply {s : Ipc} (hI : IpcInv s) {t : TaskId} {e : ResId} (ha : s.run t = .awaiting e) :
    IpcInv { s with run := upd s.run t .ready } where
  bound := hI.bound
  blkRun := by
    intro u x
    try dsimp only at *
    show upd s.run t .ready u = .sending x ↔ _
    by_cases hu : u = t
    · subst hu; simp only [upd_same]
      constructor
      · intro h; cases h
      · rintro ⟨m', hb⟩; have := (hI.blkRun u x).2 ⟨m', hb⟩; rw [ha] at this; cases this
    · rw [upd_other _ _ hu]; exact hI.blkRun u x
  blkFull := hI.blkFull
  waitLive := by
    intro u x h
    try dsimp only at *
    change (upd s.run t .ready u).ep = some x at h
    by_cases hu : u = t
    · subst hu; simp [Run.ep] at h
    · rw [upd_other _ _ hu] at h; exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change upd s.run t .ready u = .receiving x at h
    by_cases hu : u = t
    · subst hu; simp at h
    · rw [upd_other _ _ hu] at h; exact hI.recvEmpty u x h
  deadEmpty := hI.deadEmpty

theorem ipcInv_recvEmpty {s : Ipc} (hI : IpcInv s) {t : TaskId} {e : ResId}
    (hr : s.run t = .ready) (hl : s.live e = true) (he : s.q e = []) :
    IpcInv { s with run := upd s.run t (.receiving e) } where
  bound := hI.bound
  blkRun := by
    intro u x
    try dsimp only at *
    show upd s.run t (.receiving e) u = .sending x ↔ _
    by_cases hu : u = t
    · subst hu; simp only [upd_same]
      constructor
      · intro h; cases h
      · rintro ⟨m', hb⟩; have := (hI.blkRun u x).2 ⟨m', hb⟩; rw [hr] at this; cases this
    · rw [upd_other _ _ hu]; exact hI.blkRun u x
  blkFull := hI.blkFull
  waitLive := by
    intro u x h
    try dsimp only at *
    change (upd s.run t (.receiving e) u).ep = some x at h
    by_cases hu : u = t
    · subst hu; simp only [upd_same, Run.ep] at h; cases h; exact hl
    · rw [upd_other _ _ hu] at h; exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change upd s.run t (.receiving e) u = .receiving x at h
    by_cases hu : u = t
    · subst hu; simp only [upd_same] at h; cases h; exact he
    · rw [upd_other _ _ hu] at h; exact hI.recvEmpty u x h
  deadEmpty := hI.deadEmpty

theorem ipcInv_recvNone {s : Ipc} (hI : IpcInv s) {e : ResId} {m : Msg} {rest : List Msg}
    (hq : s.q e = m :: rest) (hnone : ∀ u, (s.blk u).map Prod.fst ≠ some e) :
    IpcInv { s with q := upd s.q e rest } where
  bound := by
    intro x
    try dsimp only at *; by_cases hx : x = e
    · subst hx; simp; have := hI.bound x; rw [hq] at this; simp at this; omega
    · rw [upd_other _ _ hx]; exact hI.bound x
  blkRun := hI.blkRun
  blkFull := by
    intro u x m' hb
    try dsimp only at *
    obtain ⟨hlx, hlen⟩ := hI.blkFull u x m' hb
    by_cases hx : x = e
    · subst hx; exact absurd (by rw [hb]; rfl) (hnone u)
    · exact ⟨hlx, by show (upd s.q e rest x).length = _; rw [upd_other _ _ hx]; exact hlen⟩
  waitLive := hI.waitLive
  recvEmpty := by
    intro u x h
    try dsimp only at *
    have := hI.recvEmpty u x h
    by_cases hx : x = e
    · subst hx; rw [hq] at this; cases this
    · show upd s.q e rest x = []; rw [upd_other _ _ hx]; exact this
  deadEmpty := by
    intro x h
    try dsimp only at *
    have := hI.deadEmpty x h
    by_cases hx : x = e
    · subst hx; rw [hq] at this; cases this
    · show upd s.q e rest x = []; rw [upd_other _ _ hx]; exact this

theorem ipcInv_recvPromote {s : Ipc} (hI : IpcInv s) {u : TaskId} {e : ResId} {m m' : Msg} {rest : List Msg}
    (hq : s.q e = m :: rest) (hb : s.blk u = some (e, m')) :
    IpcInv { s with q := upd s.q e (rest ++ [m']), blk := upd s.blk u none, run := upd s.run u .ready } := by
  obtain ⟨hle, hlen⟩ := hI.blkFull u e m' hb
  have hlen' : (rest ++ [m']).length = QUEUE_DEPTH := by rw [hq] at hlen; simp at hlen ⊢; omega
  exact {
    bound := by
      intro x; by_cases hx : x = e
      · subst hx; simp only [upd_same]; rw [hlen']; exact Nat.le_refl _
      · show (upd s.q e _ x).length ≤ _; rw [upd_other _ _ hx]; exact hI.bound x
    blkRun := by
      intro w x
      show upd s.run u .ready w = .sending x ↔ ∃ k, upd s.blk u none w = some (x, k)
      by_cases hw : w = u
      · subst hw; simp
      · rw [upd_other _ _ hw, upd_other _ _ hw]; exact hI.blkRun w x
    blkFull := by
      intro w x k hb'
      change upd s.blk u none w = some (x, k) at hb'
      by_cases hw : w = u
      · subst hw; simp at hb'
      · rw [upd_other _ _ hw] at hb'
        obtain ⟨hlx, hl2⟩ := hI.blkFull w x k hb'
        refine ⟨hlx, ?_⟩
        show (upd s.q e _ x).length = _
        by_cases hx : x = e
        · subst hx; rw [upd_same]; exact hlen'
        · rw [upd_other _ _ hx]; exact hl2
    waitLive := by
      intro w x h
      change (upd s.run u .ready w).ep = some x at h
      by_cases hw : w = u
      · subst hw; simp [Run.ep] at h
      · rw [upd_other _ _ hw] at h; exact hI.waitLive w x h
    recvEmpty := by
      intro w x h
      change upd s.run u .ready w = .receiving x at h
      by_cases hw : w = u
      · subst hw; simp at h
      · rw [upd_other _ _ hw] at h
        have := hI.recvEmpty w x h
        by_cases hx : x = e
        · subst hx; rw [hq] at this; cases this
        · show upd s.q e _ x = []; rw [upd_other _ _ hx]; exact this
    deadEmpty := by
      intro x h
      have := hI.deadEmpty x h
      by_cases hx : x = e
      · subst hx; rw [hq] at this; cases this
      · show upd s.q e _ x = []; rw [upd_other _ _ hx]; exact this }

theorem ipcInv_killEp {s : Ipc} (hI : IpcInv s) (e : ResId) :
    IpcInv { s with
             live := upd s.live e false, q := upd s.q e [],
             blk := fun u => dropOn e (s.blk u), run := fun u => wakeOn e (s.run u),
             gen := upd s.gen e (s.gen e + 1) } where
  bound := by
    intro x
    try dsimp only at *; by_cases hx : x = e
    · subst hx; simp [QUEUE_DEPTH]
    · show (upd s.q e [] x).length ≤ _; rw [upd_other _ _ hx]; exact hI.bound x
  blkRun := by
    intro u x
    try dsimp only at *
    show wakeOn e (s.run u) = .sending x ↔ ∃ m, dropOn e (s.blk u) = some (x, m)
    rw [wakeOn_sending]; simp only [dropOn_some]
    rw [hI.blkRun u x]
    constructor
    · rintro ⟨⟨m, hb⟩, hne⟩; exact ⟨m, hb, hne⟩
    · rintro ⟨m, hb, hne⟩; exact ⟨⟨m, hb⟩, hne⟩
  blkFull := by
    intro u x m h
    try dsimp only at *
    change dropOn e (s.blk u) = some (x, m) at h
    rw [dropOn_some] at h
    obtain ⟨hb, hne⟩ := h
    obtain ⟨hl, hlen⟩ := hI.blkFull u x m hb
    exact ⟨by show upd s.live e false x = true; rw [upd_other _ _ hne]; exact hl,
           by show (upd s.q e [] x).length = _; rw [upd_other _ _ hne]; exact hlen⟩
  waitLive := by
    intro u x h
    try dsimp only at *
    change (wakeOn e (s.run u)).ep = some x at h
    rw [wakeOn_ep] at h
    split at h
    · cases h
    · rename_i hne
      show upd s.live e false x = true
      have hx : x ≠ e := by intro hx; subst hx; exact hne h
      rw [upd_other _ _ hx]; exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change wakeOn e (s.run u) = .receiving x at h
    obtain ⟨h1, hne⟩ := wakeOn_receiving h
    show upd s.q e [] x = []; rw [upd_other _ _ hne]; exact hI.recvEmpty u x h1
  deadEmpty := by
    intro x _
    try dsimp only at *
    by_cases hx : x = e
    · subst hx; simp
    · show upd s.q e [] x = []; rw [upd_other _ _ hx]
      apply hI.deadEmpty; rename_i h; change upd s.live e false x = false at h; rwa [upd_other _ _ hx] at h

theorem ipcInv_killTask {s : Ipc} (hI : IpcInv s) (t : TaskId) :
    IpcInv { s with blk := upd s.blk t none, run := upd s.run t .dead } where
  bound := hI.bound
  blkRun := by
    intro u x
    try dsimp only at *
    show upd s.run t .dead u = .sending x ↔ ∃ m, upd s.blk t none u = some (x, m)
    by_cases hu : u = t
    · subst hu; simp
    · rw [upd_other _ _ hu, upd_other _ _ hu]; exact hI.blkRun u x
  blkFull := by
    intro u x m h
    try dsimp only at *
    change upd s.blk t none u = some (x, m) at h
    by_cases hu : u = t
    · subst hu; simp at h
    · rw [upd_other _ _ hu] at h; exact hI.blkFull u x m h
  waitLive := by
    intro u x h
    try dsimp only at *
    change (upd s.run t .dead u).ep = some x at h
    by_cases hu : u = t
    · subst hu; simp [Run.ep] at h
    · rw [upd_other _ _ hu] at h; exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change upd s.run t .dead u = .receiving x at h
    by_cases hu : u = t
    · subst hu; simp at h
    · rw [upd_other _ _ hu] at h; exact hI.recvEmpty u x h
  deadEmpty := hI.deadEmpty

theorem ipcInv_spawnTask {s : Ipc} (hI : IpcInv s) {t : TaskId} (hd : s.run t = .dead) :
    IpcInv { s with run := upd s.run t .ready } where
  bound := hI.bound
  blkRun := by
    intro u x
    try dsimp only at *
    show upd s.run t .ready u = .sending x ↔ _
    by_cases hu : u = t
    · subst hu; simp only [upd_same]
      constructor
      · intro h; cases h
      · rintro ⟨m', hb⟩; have := (hI.blkRun u x).2 ⟨m', hb⟩; rw [hd] at this; cases this
    · rw [upd_other _ _ hu]; exact hI.blkRun u x
  blkFull := hI.blkFull
  waitLive := by
    intro u x h
    try dsimp only at *
    change (upd s.run t .ready u).ep = some x at h
    by_cases hu : u = t
    · subst hu; simp [Run.ep] at h
    · rw [upd_other _ _ hu] at h; exact hI.waitLive u x h
  recvEmpty := by
    intro u x h
    try dsimp only at *
    change upd s.run t .ready u = .receiving x at h
    by_cases hu : u = t
    · subst hu; simp at h
    · rw [upd_other _ _ hu] at h; exact hI.recvEmpty u x h
  deadEmpty := hI.deadEmpty

theorem ipcInv_step {s s' : Ipc} (hI : IpcInv s) (h : IpcStep s s') : IpcInv s' := by
  cases h with
  | register hdead => exact ipcInv_register hI hdead
  | sendRoom hr hl hroom => exact ipcInv_sendRoom hI hl hroom
  | kernelSend hl hroom => exact ipcInv_sendRoom hI hl hroom
  | sendFull hr hl hfull => exact ipcInv_sendFull hI hr hl hfull
  | call hr hl hroom => exact ipcInv_call hI hr hl hroom
  | reply ha => exact ipcInv_reply hI ha
  | recvEmpty hr hl he => exact ipcInv_recvEmpty hI hr hl he
  | recvNone hr hq hnone => exact ipcInv_recvNone hI hq hnone
  | recvPromote hr hq hb _ => exact ipcInv_recvPromote hI hq hb
  | killEp => exact ipcInv_killEp hI _
  | killTask => exact ipcInv_killTask hI _
  | spawnTask hd => exact ipcInv_spawnTask hI hd

theorem ipcInv_star {a b : Ipc} (h : IpcStar a b) (ha : IpcInv a) : IpcInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact ipcInv_step ih hs

theorem ipcInv_reachable {s : Ipc} (h : IpcReachable s) : IpcInv s := ipcInv_star h ipcInv_init

/-! ## The milestone theorems, stated for a reader -/

/-- No queue ever holds more than sixteen messages (CLAUDE.md 8.5). -/
theorem queue_bounded {s : Ipc} (h : IpcReachable s) (e : ResId) : (s.q e).length ≤ QUEUE_DEPTH :=
  (ipcInv_reachable h).bound e

/-- A task blocked sending is never orphaned: its message is held in its record, on a live endpoint whose queue
is full - so the next receive on that endpoint, or the endpoint's death, reaches it (D1, D36). -/
theorem blocked_sender_not_orphaned {s : Ipc} (h : IpcReachable s) {t : TaskId} {e : ResId}
    (hs : s.run t = .sending e) : ∃ m, s.blk t = some (e, m) ∧ s.live e = true ∧ (s.q e).length = QUEUE_DEPTH := by
  have hI := ipcInv_reachable h
  obtain ⟨m, hb⟩ := (hI.blkRun t e).1 hs
  exact ⟨m, hb, hI.blkFull t e m hb⟩

/-- No task waits on a dead endpoint, whether sending to it, receiving on it, or awaiting its reply (8.6). -/
theorem no_wait_on_dead {s : Ipc} (h : IpcReachable s) {t : TaskId} {e : ResId}
    (hw : (s.run t).ep = some e) : s.live e = true :=
  (ipcInv_reachable h).waitLive t e hw

/-- No receiver sleeps beside a message: a task blocked receiving on `e` sees an empty queue. -/
theorem no_lost_wakeup {s : Ipc} (h : IpcReachable s) {t : TaskId} {e : ResId}
    (hr : s.run t = .receiving e) : s.q e = [] :=
  (ipcInv_reachable h).recvEmpty t e hr

/-- Re-registering an endpoint id finds no blocked sender on it, in any reachable state: the case D36 fixed never
arises unless the kill path's drain is missed. -/
theorem reregister_finds_no_sender {s : Ipc} (h : IpcReachable s) {e : ResId} (hdead : s.live e = false)
    (u : TaskId) (m : Msg) : s.blk u ≠ some (e, m) :=
  register_finds_none (ipcInv_reachable h) hdead u m

/-- Reusing a dead task's slot finds no blocked-send record for it, in any reachable state: the clearing D37 added
at reuse acts only if the kill path's is missed, which in the kernel a kill in the middle of a system call can do. -/
theorem respawn_finds_no_sender {s : Ipc} (h : IpcReachable s) {t : TaskId} (hd : s.run t = .dead) :
    s.blk t = none :=
  spawn_finds_none (ipcInv_reachable h) hd

end MISCIS
