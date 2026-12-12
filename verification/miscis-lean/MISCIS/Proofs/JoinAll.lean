/-
  MISCIS/Proofs/JoinAll.lean - what holds of the whole joined kernel with the reply cap as a capability.

  1. `jall_6a_reachable` - every state reached is one the whole joined kernel with actors reaches (`Sys6a`), so every
     theorem of it, and through it of every join below, holds: the six responsibilities' agreements, the actor tie,
     a reclaim waiting for every core.
  2. `jall_3c_reachable` - the kernel with its reply side, and the record, is a state `Sys3c` reaches, so every
     theorem of it holds too.
  3. `jall_loc_holder` - the task whose slot holds call `n`'s reply cap is the task the reply side says holds it.
  4. `jall_land_through_reply_cap` - a reply reaches a reply place only through the slot holding that call's reply
     cap, a valid SEND capability for the mailbox carrying ONCE, which the landing spends. With (2), a numbered send
     never reaches a queue: `Sys3c` has no step that does it. This is docs/limitations.md item 19 (a) and (d),
     closed for the whole kernel and not only beside it.
-/
import MISCIS.JoinAll
import MISCIS.Proofs.JoinReplyCap
import MISCIS.Proofs.JoinMemAct

namespace MISCIS
open Rights

theorem sys6aStar_trans {a b c : Sys6} (h1 : Sys6aStar a b) (h2 : Sys6aStar b c) : Sys6aStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact Sys6aStar.tail ih hs

theorem sysAll_init_rc (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) :
    (SysAll.init kind arenaOf confined).rc = Sys3c.init := rfl

/-- After a step, the inner `Sys3c` either stayed or took one of its steps. -/
theorem sysAll_step_rc {s s' : SysAll} (h : SysAllStep s s') : s'.rc = s.rc ∨ Sys3cStep s.rc s'.rc := by
  cases h with
  | @other w' _ hk =>
    left
    simp only [SysAll.rc, hk]
  | @kern w' t hc _ hk =>
    right
    have : (⟨w', t.loc⟩ : SysAll).rc = t := by
      simp only [SysAll.rc, hk, Sys3c.base]
    rw [this]; exact hc

theorem sysAll_step_w {s s' : SysAll} (h : SysAllStep s s') : Sys6aStar s.w s'.w := by
  cases h with
  | other h _ => exact Sys6aStar.tail (Sys6aStar.refl _) h
  | kern _ hw _ => exact hw

theorem sysAllStar_proj {a b : SysAll} (h : SysAllStar a b) : Sys6aStar a.w b.w ∧ Sys3cStar a.rc b.rc := by
  induction h with
  | refl => exact ⟨Sys6aStar.refl _, Sys3cStar.refl _⟩
  | tail _ hs ih =>
    refine ⟨sys6aStar_trans ih.1 (sysAll_step_w hs), ?_⟩
    rcases sysAll_step_rc hs with he | h3
    · rw [he]; exact ih.2
    · exact Sys3cStar.tail ih.2 h3

/-- **1.** Every state the whole kernel reaches with the reply cap as a capability, it reaches with actors. -/
theorem jall_6a_reachable {s : SysAll} (h : SysAllReachable s) : Sys6aReachable s.w := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact ⟨kind, arenaOf, confined, (sysAllStar_proj hs).1⟩

/-- **2.** ... and its kernel with the reply side, with the record, is a state `Sys3c` reaches. -/
theorem jall_3c_reachable {s : SysAll} (h : SysAllReachable s) : Sys3cReachable s.rc := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  have := (sysAllStar_proj hs).2
  rw [sysAll_init_rc] at this
  exact this

/-- **3.** Where the record puts call `n`'s reply cap, the reply side says the same task holds it. -/
theorem jall_loc_holder {s : SysAll} (h : SysAllReachable s) : LocOK s.rc :=
  j3c_loc_holder (jall_3c_reachable h)

/-- **4.** If a step of the whole kernel leaves a message in a reply place that was not there, it is the reply to
the call that place awaits, made through the slot holding THAT call's reply cap: a valid SEND capability for the
mailbox, carrying ONCE. Afterwards the slot holds only ONCE, and the call has no reply cap any more. -/
theorem jall_land_through_reply_cap {s s' : SysAll} (h : SysAllStep s s') {e : ResId} {m : RMsg}
    (hnew : s'.rc.r.place e = some m) (hold : s.rc.r.place e ≠ some m) :
    ∃ n u j cp, s.rc.r.awaited e = some n ∧ s.rc.loc n = some (u, j) ∧
      Valid s.rc.k.c u j SEND cp ∧ cp.rid = e ∧ Rights.has cp.rights ONCE ∧
      (s'.rc.k.c.tasks u).caps j = some { cp with rights := ONCE } ∧ s'.rc.loc n = none := by
  rcases sysAll_step_rc h with he | h3
  · rw [he] at hnew; exact absurd hnew hold
  · exact j3c_land_through_reply_cap h3 hnew hold

end MISCIS
