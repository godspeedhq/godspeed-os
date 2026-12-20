/-
  MISCIS/Mailbox.lean - a Call's reply and a full mailbox (the third of the suspected items, `docs/discovery.md`).

  A caller blocked in `Call` waits on its own mailbox, a queue of 16 (`QUEUE_DEPTH`), and `call_dequeue` takes only
  the message that matches its call, leaving the rest queued. Other services may keep sending to the same mailbox.
  The server answers with `gs::ipc::reply` (`stdlib/rust/src/ipc.rs`), which uses `try_send`: into a full mailbox
  the reply is refused and the server is told. The kernel leaves a refused one-shot cap usable, so a retry could
  work (8.2), but `reply` removes the cap whether or not the answer was queued - so the reply is gone for good.

  The model is one call: the caller's mailbox, the other traffic into it, the server's one reply, and the caller
  taking it. `Proofs/Mailbox.lean` shows that once the reply is refused the caller never receives it, and
  `Tests/Mailbox.lean` reaches that state - so the call ends only at its deadline, or, for a plain `Call`, when the
  server dies.
-/
import MISCIS.Basic

namespace MISCIS.Mailbox

def DEPTH : Nat := 16

inductive M where
  | reply
  | other
  deriving DecidableEq

structure Mb where
  q       : List M
  /-- The server has used its one reply. -/
  replied : Bool
  /-- The reply was refused: the mailbox was full. -/
  dropped : Bool
  /-- The caller has its reply. -/
  got     : Bool

def Mb.start : Mb := ⟨[], false, false, false⟩

inductive MStep : Mb → Mb → Prop
  /-- Another service's send is queued. -/
  | other {s : Mb} (h : s.q.length < DEPTH) : MStep s { s with q := s.q ++ [.other] }
  /-- The server's reply, by `try_send`: queued if there is room, refused if not. -/
  | reply {s : Mb} (hr : s.replied = false) :
      MStep s (if s.q.length < DEPTH then { s with q := s.q ++ [.reply], replied := true }
               else { s with replied := true, dropped := true })
  /-- `call_dequeue` takes the reply, leaving the other messages. -/
  | take {s : Mb} {l1 l2 : List M} (hq : s.q = l1 ++ .reply :: l2) (hg : s.got = false) :
      MStep s { s with q := l1 ++ l2, got := true }

inductive MStar : Mb → Mb → Prop
  | refl (s : Mb) : MStar s s
  | tail {a b c : Mb} : MStar a b → MStep b c → MStar a c

end MISCIS.Mailbox
