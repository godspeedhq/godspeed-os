/-
  MISCIS/Proofs/Order.lean - blocked senders are served oldest first (IPC-L3, its order half).

  The kernel stamps each blocked send with a number from one counter that only goes up (`PendingSend.seq`), and a
  receive promotes the blocked sender with the smallest (`take_oldest`). Three theorems make that a guarantee:

  1. `seq_distinct`: no two blocked senders ever share a number, so "the oldest" always names exactly one task -
     the rule never has to break a tie.
  2. `promote_enabled`: whenever a receive takes a message and someone is blocked on that endpoint, there IS an
     oldest to promote, so the rule never stops a receive.
  3. `no_overtaking`: a sender never leaves its wait with success while an OLDER sender on the same endpoint is
     still waiting.
-/
import MISCIS.Proofs.IPC

namespace MISCIS

/-- Every blocked send's number was handed out already (below the counter), and no two blocked sends share one. -/
structure SeqInv (s : Ipc) : Prop where
  lt  : ∀ t x, s.blk t = some x → s.seq t < s.next
  inj : ∀ t u x y, s.blk t = some x → s.blk u = some y → s.seq t = s.seq u → t = u

theorem seqInv_init : SeqInv Ipc.init where
  lt  := by intro t x h; simp [Ipc.init] at h
  inj := by intro t u x y h; simp [Ipc.init] at h

/-- `dropOn` only removes a record; it never makes one. -/
theorem dropOn_keep {e : ResId} {o : Option (ResId × Msg)} {x : ResId × Msg} (h : dropOn e o = some x) :
    o = some x := by
  cases o with
  | none => simp [dropOn] at h
  | some p =>
    obtain ⟨e', m⟩ := p
    simp only [dropOn] at h
    split at h
    · cases h
    · exact h

/-- A step that only removes records, and leaves the numbers and the counter alone, keeps `SeqInv`. -/
theorem seqInv_sub {s s' : Ipc} (hI : SeqInv s) (hsub : ∀ t x, s'.blk t = some x → s.blk t = some x)
    (hseq : s'.seq = s.seq) (hnext : s'.next = s.next) : SeqInv s' where
  lt  := by intro t x h; rw [hseq, hnext]; exact hI.lt t x (hsub t x h)
  inj := by intro t u x y ht hu he; rw [hseq] at he; exact hI.inj t u x y (hsub t x ht) (hsub u y hu) he

theorem upd_none_sub {f : TaskId → Option (ResId × Msg)} {u t : TaskId} {x : ResId × Msg}
    (h : upd f u none t = some x) : f t = some x := by
  by_cases ht : t = u
  · subst ht; simp at h
  · rwa [upd_other _ _ ht] at h

theorem seqInv_step {s s' : Ipc} (hI : SeqInv s) (h : IpcStep s s') : SeqInv s' := by
  cases h with
  | register _ => exact seqInv_sub hI (fun _ _ h => dropOn_keep h) rfl rfl
  | sendRoom _ _ _ => exact ⟨hI.lt, hI.inj⟩
  | kernelSend _ _ => exact ⟨hI.lt, hI.inj⟩
  | @sendFull t e m _ _ _ =>
    refine ⟨?_, ?_⟩
    · intro u x hu; dsimp only at hu ⊢
      by_cases hut : u = t
      · subst hut; simp
      · rw [upd_other _ _ hut] at hu ⊢; have := hI.lt u x hu; omega
    · intro a b x y ha hb hab; dsimp only at ha hb hab
      by_cases hat : a = t
      · by_cases hbt : b = t
        · rw [hat, hbt]
        · subst hat; rw [upd_other _ _ hbt] at hb; rw [upd_same, upd_other _ _ hbt] at hab
          have := hI.lt b y hb; omega
      · by_cases hbt : b = t
        · subst hbt; rw [upd_other _ _ hat] at ha; rw [upd_same, upd_other _ _ hat] at hab
          have := hI.lt a x ha; omega
        · rw [upd_other _ _ hat] at ha hab; rw [upd_other _ _ hbt] at hb hab
          exact hI.inj a b x y ha hb hab
  | call _ _ _ => exact ⟨hI.lt, hI.inj⟩
  | reply _ => exact ⟨hI.lt, hI.inj⟩
  | recvEmpty _ _ _ => exact ⟨hI.lt, hI.inj⟩
  | recvNone _ _ _ => exact ⟨hI.lt, hI.inj⟩
  | recvPromote _ _ _ _ => exact seqInv_sub hI (fun _ _ h => upd_none_sub h) rfl rfl
  | killEp => exact seqInv_sub hI (fun _ _ h => dropOn_keep h) rfl rfl
  | killTask => exact seqInv_sub hI (fun _ _ h => upd_none_sub h) rfl rfl
  | spawnTask _ => exact ⟨hI.lt, hI.inj⟩

theorem seqInv_star {a b : Ipc} (h : IpcStar a b) (ha : SeqInv a) : SeqInv b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact seqInv_step ih hs

theorem seqInv_reachable {s : Ipc} (h : IpcReachable s) : SeqInv s := seqInv_star h seqInv_init

/-! ## The milestone theorems, stated for a reader -/

/-- No two blocked senders share a number, in any reachable state: "the oldest" is always one task. -/
theorem seq_distinct {s : Ipc} (h : IpcReachable s) {t u : TaskId} {x y : ResId × Msg}
    (ht : s.blk t = some x) (hu : s.blk u = some y) (hne : t ≠ u) : s.seq t ≠ s.seq u :=
  fun he => hne ((seqInv_reachable h).inj t u x y ht hu he)

/-- Whenever a task is blocked sending to `e`, there is an oldest one. -/
theorem oldest_exists (s : Ipc) {e : ResId} {v : TaskId} {m : Msg} (hv : s.blk v = some (e, m)) :
    ∃ u m', s.blk u = some (e, m') ∧ ∀ w m'', s.blk w = some (e, m'') → s.seq u ≤ s.seq w := by
  suffices H : ∀ n, ∀ v m, s.blk v = some (e, m) → s.seq v = n →
      ∃ u m', s.blk u = some (e, m') ∧ ∀ w m'', s.blk w = some (e, m'') → s.seq u ≤ s.seq w from
    H _ v m hv rfl
  intro n
  induction n using Nat.strongRecOn with
  | _ n ih =>
    intro v m hv hn
    by_cases hmin : ∀ w m'', s.blk w = some (e, m'') → s.seq v ≤ s.seq w
    · exact ⟨v, m, hv, hmin⟩
    · have : ∃ w m'', s.blk w = some (e, m'') ∧ s.seq w < s.seq v :=
        Classical.byContradiction fun hne =>
          hmin (fun w m'' hw => Nat.le_of_not_lt (fun hlt => hne ⟨w, m'', hw, hlt⟩))
      obtain ⟨w, m'', hw, hlt⟩ := this
      exact ih (s.seq w) (hn ▸ hlt) w m'' hw rfl

/-- The oldest-first rule never stops a receive: a ready task receiving from a queue that holds a message, with a
sender blocked on it, can always take the step that promotes the oldest. -/
theorem promote_enabled {s : Ipc} {t v : TaskId} {e : ResId} {m mv : Msg} {rest : List Msg}
    (hr : s.run t = .ready) (hq : s.q e = m :: rest) (hv : s.blk v = some (e, mv)) : ∃ s', IpcStep s s' := by
  obtain ⟨u, m', hu, hold⟩ := oldest_exists s hv
  exact ⟨_, IpcStep.recvPromote hr hq hu hold⟩

/-- No overtaking. If `u` and `v` are both blocked on `e` and `u` blocked first, no step lets `v` leave its wait
with success - its record gone and itself ready - while `u` is still waiting. -/
theorem no_overtaking {s s' : Ipc} (h : IpcStep s s') {u v : TaskId} {e : ResId} {mu mv : Msg}
    (hu : s.blk u = some (e, mu)) (hv : s.blk v = some (e, mv)) (hlt : s.seq u < s.seq v)
    (hu' : s'.blk u = some (e, mu)) (hv' : s'.blk v = none) : s'.run v ≠ .ready := by
  cases h with
  | @register e0 _ _ =>
    exfalso
    have h1 : dropOn e0 (some (e, mu)) = some (e, mu) := hu ▸ hu'
    have h2 : dropOn e0 (some (e, mv)) = none := hv ▸ hv'
    simp only [dropOn] at h1 h2
    split at h1 <;> split at h2 <;> simp_all
  | @killEp e0 =>
    exfalso
    have h1 : dropOn e0 (some (e, mu)) = some (e, mu) := hu ▸ hu'
    have h2 : dropOn e0 (some (e, mv)) = none := hv ▸ hv'
    simp only [dropOn] at h1 h2
    split at h1 <;> split at h2 <;> simp_all
  | @sendFull t e1 m1 _ _ _ =>
    exfalso
    have h2 : upd s.blk t (some (e1, m1)) v = none := hv'
    by_cases hvt : v = t
    · subst hvt; simp at h2
    · rw [upd_other _ _ hvt, hv] at h2; cases h2
  | @recvPromote t u0 e0 m0 m' rest _ _ hb hold =>
    have h2 : upd s.blk u0 none v = none := hv'
    by_cases hvu : v = u0
    · subst hvu
      rw [hv] at hb; cases hb
      have := hold u mu hu; omega
    · exfalso; rw [upd_other _ _ hvu, hv] at h2; cases h2
  | @killTask t =>
    show upd s.run t .dead v ≠ .ready
    by_cases hvt : v = t
    · subst hvt; simp
    · exfalso
      have h2 : upd s.blk t none v = none := hv'
      rw [upd_other _ _ hvt, hv] at h2; cases h2
  | sendRoom _ _ _ => exfalso; rw [hv] at hv'; cases hv'
  | kernelSend _ _ => exfalso; rw [hv] at hv'; cases hv'
  | call _ _ _ => exfalso; rw [hv] at hv'; cases hv'
  | reply _ => exfalso; rw [hv] at hv'; cases hv'
  | recvEmpty _ _ _ => exfalso; rw [hv] at hv'; cases hv'
  | recvNone _ _ _ => exfalso; rw [hv] at hv'; cases hv'
  | spawnTask _ => exfalso; rw [hv] at hv'; cases hv'

end MISCIS
