/-
  MISCIS/Wake.lean - the wake-pending flag and a short sleep (the second of the suspected items, `docs/discovery.md`).

  `TASK_WAKE_PENDING` (`task/scheduler.rs`) records a wake that arrived while a task was not blocked, so a receive
  that registered and was preempted before blocking does not then block on a wake it already had.
  `wake_by_slot` sets it on EVERY wake; `block_and_reschedule(BlockedOnRecv)` consumes it, declining to block and
  returning 0. Nothing else clears it - not the resumption after an ordinary blocked wake, which leaves it set.

  Every receive-type wait but one loops and re-checks, so a stale flag costs one extra look. The one that does not
  is a sleep under 10 ms on a port with a sub-tick timer (`Sleep`, `syscall/dispatch.rs`, the `Armed::Pending`
  arm; today the Pi 2's `hires_arm`): it blocks ONCE and returns 0. The sub-tick timer wakes it through
  `wake_by_slot`, which sets the flag - so the next such sleep consumes that flag and returns at once.

  The model is one task. `fixed` selects the obvious repair: the sleep re-checks the time, so a consumed flag only
  sends it round again (in the model, it blocks until its deadline whatever the flag says).
-/
import MISCIS.Basic

namespace MISCIS.Wake

inductive Phase where
  | running
  /-- Blocked in an ordinary receive (a service waiting for its next request). -/
  | waiting
  /-- Blocked in a sub-tick sleep until the given time. -/
  | asleep (due : Nat)
  deriving DecidableEq

structure W where
  fixed : Bool
  now   : Nat
  wp    : Bool
  phase : Phase
  /-- Every sleep that returned: (the time it asked to sleep until, the time it returned). -/
  slept : List (Nat × Nat)

def W.boot (fixed : Bool) : W := ⟨fixed, 0, false, .running, []⟩

inductive WStep : W → W → Prop
  /-- Time passes. -/
  | tick {w : W} : WStep w { w with now := w.now + 1 }
  /-- A receive with nothing queued blocks, unless a wake is pending: then it consumes it and looks again. -/
  | recvBlock {w : W} (hr : w.phase = .running) :
      WStep w (if w.wp then { w with wp := false } else { w with phase := .waiting })
  /-- A message arrives for the waiting task: `wake_by_slot` makes it Ready and sets the flag. -/
  | recvWake {w : W} (hw : w.phase = .waiting) : WStep w { w with phase := .running, wp := true }
  /-- `Sleep` for `d > 0` microseconds, sub-tick: block once (`BlockedOnRecv`) and return. A pending wake is
  consumed and the sleep returns at once - unless `fixed`, when it re-checks the time and blocks. -/
  | sleep {w : W} (hr : w.phase = .running) (d : Nat) (hd : 0 < d) :
      WStep w (if w.wp && !w.fixed then { w with wp := false, slept := (w.now + d, w.now) :: w.slept }
               else { w with wp := false, phase := .asleep (w.now + d) })
  /-- The sub-tick timer fires at or after the deadline and wakes the sleeper through `wake_by_slot`. -/
  | fire {w : W} {u : Nat} (ha : w.phase = .asleep u) (hu : u ≤ w.now) :
      WStep w { w with phase := .running, wp := true, slept := (u, w.now) :: w.slept }

inductive WStar : W → W → Prop
  | refl (w : W) : WStar w w
  | tail {a b c : W} : WStar a b → WStep b c → WStar a c

end MISCIS.Wake
