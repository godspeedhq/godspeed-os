/-
  MISCIS/Flight.lean - capabilities in flight: a transfer as the kernel does it, in two steps.

  The capability model's `transfer` moves a capability from the sender's table straight into the receiver's
  (assumption A2). The kernel does not: `SendWithCap` takes the capability out of the sender's table into the
  queued message, and the receiver's `TakePendingCap` / receive installs it later (`install_received_caps`,
  `syscall/dispatch.rs`), or it is dropped with the message (a full table or pending list, or the endpoint's death).
  Between the two, the capability is in no table at all.

  This model adds that place. A flight state is the capability state plus the capabilities riding in queued
  messages. Its steps are every capability step, unchanged, and three more: `post` (out of the sender's table into
  a message), `install` (out of a message into a receiver's table, narrowed by SEC-7), and `discard` (the message,
  and so the capability, dropped). No existing definition changes; Proofs/Flight.lean shows every capability
  invariant still holds with capabilities in flight, and that a transfer moves a capability without copying it
  (CAP-L9, as one model).
-/
import MISCIS.Capabilities

namespace MISCIS
open Rights

/-- The capability state, and the capabilities riding in queued messages (a list: two equal ones are two). -/
structure FState where
  c      : State
  flight : List Cap

def FState.init : FState := ⟨MISCIS.init, []⟩

inductive FStep : FState → FState → Prop
  /-- Any capability step, with nothing in flight changing. -/
  | cap {f : FState} {c' : State} (h : Step f.c c') : FStep f ⟨c', f.flight⟩
  /-- `SendWithCap` (11), its first half: a capability held with GRANT leaves the sender's table for the message,
  sent on a SEND capability in another slot. `once` is `Call`'s: the copy in the message is one-shot (`onceIf`). -/
  | post {f : FState} {t : TaskId} {k i : Slot} {e g : Cap} {once : Bool}
      (he : Valid f.c t k SEND e) (hg : Valid f.c t i GRANT g) (hik : i ≠ k) :
      FStep f ⟨f.c.setCap t i none, onceIf once g :: f.flight⟩
  /-- Its second half: the capability leaves the message for a free slot of a live receiver, narrowed by SEC-7. -/
  | install {f : FState} {u : TaskId} {j : Slot} {g : Cap} {l1 l2 : List Cap}
      (hf : f.flight = l1 ++ g :: l2) (hl : (f.c.tasks u).live = true) (hj : (f.c.tasks u).caps j = none) :
      FStep f ⟨f.c.setCap u j (some (narrowRecv g)), l1 ++ l2⟩
  /-- The message is dropped, and the capability with it: the receiver's table or pending list was full, or the
  endpoint died with the message queued. -/
  | discard {f : FState} {g : Cap} {l1 l2 : List Cap} (hf : f.flight = l1 ++ g :: l2) :
      FStep f ⟨f.c, l1 ++ l2⟩

inductive FStar : FState → FState → Prop
  | refl (f : FState) : FStar f f
  | tail {a b c : FState} : FStar a b → FStep b c → FStar a c

def FReachable (f : FState) : Prop := FStar FState.init f

end MISCIS
