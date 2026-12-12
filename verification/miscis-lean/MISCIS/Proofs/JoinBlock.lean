/-
  MISCIS/Proofs/JoinBlock.lean - no wakeup is lost.

  1. `jb_6a_reachable` - every state reached is one the whole joined kernel with actors reaches (`Sys6a`), so every
     theorem of it, and of every join below it, holds.
  2. `jb_blocked_waits` - the scheduler never holds a task blocked on IPC that IPC does not hold waiting: once IPC
     releases a task it blocked for, the scheduler has woken it. docs/limitations.md item 21's "IPC's blocked
     states are not matched to the scheduler's `blocked`", closed in the form the kernel holds.
-/
import MISCIS.JoinBlock
import MISCIS.Proofs.JoinAll

namespace MISCIS

/-- A scheduler wake is a step of the whole kernel with actors. -/
theorem wake_step {w : Sys6} {t : TaskId} (hv : w.k5.h.valid t = true) (hb : w.k5.h.st t = .blocked) :
    Sys6aStep w (w.wake t) :=
  Sys6aStep.quiet (s := w) (Sys5aStep.sched (s := w.k5) (SchOwn.wake hv hb)) rfl (fun _ _ h => h)

theorem wakeStar_6a {a b : Sys6} (h : WakeStar a b) : Sys6aStar a b := by
  induction h with
  | refl => exact Sys6aStar.refl _
  | tail _ hv hb ih => exact Sys6aStar.tail ih (wake_step hv hb)

theorem sysBStar_proj {a b : SysB} (h : SysBStar a b) : Sys6aStar a.w b.w := by
  induction h with
  | refl => exact Sys6aStar.refl _
  | tail _ hs ih =>
    cases hs with
    | step h1 hw _ => exact sys6aStar_trans (Sys6aStar.tail ih h1) (wakeStar_6a hw)

/-- **1.** Every state reached here, the whole joined kernel with actors reaches. -/
theorem jb_6a_reachable {s : SysB} (h : SysBReachable s) : Sys6aReachable s.w := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  exact ⟨kind, arenaOf, confined, sysBStar_proj hs⟩

/-- A task the scheduler holds blocked for IPC is one IPC holds waiting. -/
def BlockedWaits (s : SysB) : Prop :=
  ∀ t, s.w.k5.h.st t = .blocked → s.why t = true → (s.w.ipc.run t).waits = true

theorem blockedWaits_step {s s' : SysB} (hI : BlockedWaits s) (h : SysBStep s s') : BlockedWaits s' := by
  cases h with
  | @step w1 w' _ _ hwake =>
    intro t hb hwhy
    simp only [SysB.whyAfter] at hwhy
    by_cases hs : s.w.k5.h.st t = .blocked
    · have hnot : ¬ (s.w.k5.h.st t ≠ .blocked ∧ w'.k5.h.st t = .blocked) := fun hc => hc.1 hs
      simp only [hnot, ↓reduceIte] at hwhy
      have hold := hI t hs hwhy
      cases h' : (w'.ipc.run t).waits with
      | true => rfl
      | false => exact absurd hb (hwake t ⟨hold, h'⟩ hs hwhy)
    · split at hwhy
      · exact hwhy
      · rename_i hn; exact absurd ⟨hs, hb⟩ hn

/-- **2.** In every state reached, the scheduler holds no task blocked on IPC that IPC has let go. -/
theorem jb_blocked_waits {s : SysB} (h : SysBReachable s) : BlockedWaits s := by
  obtain ⟨kind, arenaOf, confined, hs⟩ := h
  suffices ∀ {a b : SysB}, SysBStar a b → BlockedWaits a → BlockedWaits b from
    this hs (fun t hb _ => by simp [SysB.init, Sys6.init, Sys5.init, Sch.boot] at hb)
  intro a b hab ha
  induction hab with
  | refl => exact ha
  | tail _ hs ih => exact blockedWaits_step ih hs

end MISCIS
