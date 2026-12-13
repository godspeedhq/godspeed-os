/-
  MISCIS/Sender.lean - what a receiver learns of a sender (backlog/fixed/118).

  A message carries facts the kernel stamps and no payload can set: whether its sender held SERVICE_CONTROL with
  WRITE when it sent it (`Message::sender_controls`, `ipc/message.rs`), and whether it held PACKAGE_CONTROL
  (`Message::sender_packages`). Each is computed alone, by the same check of its own resource, carried alone, and
  read alone (bits 40 and 41 of `LastRecvBadge`), so the model is of ONE such fact for a resource `r`, and every
  theorem holds for each: `r := SERVICE_CONTROL` and `r := PACKAGE_CONTROL`. For SERVICE_CONTROL: The one user send funnel computes it with
  the same check `Kill` gates on (`build_message` in `syscall/dispatch.rs`, `holds_resource`); a message the kernel
  makes (a death notice, an interrupt event) carries `false`; `deliver` records it for the receiver beside the badge
  (`set_last_recv_badge`, `task/scheduler.rs`), and `LastRecvBadge` reads and clears it. The supervisor refuses a
  restart or a spawn whose sender's flag is clear, and a package's install, uninstall or handover whose sender has
  neither flag.

  The model joins the flag to every capability step (`Step`, MISCIS/Capabilities.lean): queues of stamped messages,
  each task's last-received flag, and two ghosts no step reads - the task that sent each message, and `ever`, the
  tasks that have held `r` with WRITE at some moment of the run. A receive may take any message of the
  queue, not only the oldest, so it covers a `Call`'s reply taken from among requests as well as a plain receive.
-/
import MISCIS.Capabilities
import MISCIS.IPC

namespace MISCIS
open Rights

variable (r : ResId)

/-- A message in a queue: which message, the kernel's stamp, and (ghost) the task that sent it. -/
structure Stamped where
  msg      : Msg
  controls : Bool
  sender   : TaskId

/-- The capability state, the stamped queues, each task's last-received flag (bit 40 of `TASK_LAST_BADGE`), and
the ghosts: whom the last-received message came from, and which tasks have ever held `r` with WRITE. -/
structure SState where
  cap      : State
  q        : ResId → List Stamped
  last     : TaskId → Bool
  lastFrom : TaskId → TaskId
  ever     : TaskId → Prop

/-- Boot: the capability state at boot, nothing queued, nothing received, and `ever` what is held at boot
(nothing: no task lives). -/
def SState.init : SState :=
  { cap := MISCIS.init, q := fun _ => [], last := fun _ => false, lastFrom := fun t => t,
    ever := fun u => Holds MISCIS.init u r WRITE }

/-- One step of the stamped kernel. -/
inductive SStep : SState → SState → Prop where
  /-- Any capability step (MISCIS/Capabilities.lean), with whatever it does to who holds what; the queues and
  flags are untouched, and `ever` takes in whoever holds `r` with WRITE afterwards. -/
  | cap (s : SState) (c' : State) (h : Step s.cap c') :
      SStep s { s with cap := c', ever := fun u => s.ever u ∨ Holds c' u r WRITE }
  /-- A user send (`build_message`, then the enqueue): live task `t` sends `m` to `e`, stamped `b`, and `b` is
  exactly whether `t` holds `r` with WRITE now. -/
  | send (s : SState) (t : TaskId) (e : ResId) (m : Msg) (b : Bool)
      (hl : (s.cap.tasks t).live = true)
      (hb : b = true ↔ Holds s.cap t r WRITE) :
      SStep s { s with q := upd s.q e (s.q e ++ [⟨m, b, t⟩]) }
  /-- A message the kernel makes - a death notice, an interrupt event - is never stamped. -/
  | kernelSend (s : SState) (e : ResId) (m : Msg) (who : TaskId) :
      SStep s { s with q := upd s.q e (s.q e ++ [⟨m, false, who⟩]) }
  /-- A receive (`deliver`): task `t` takes one message of `e`'s queue, any one, and its flag becomes `t`'s. -/
  | recv (s : SState) (t : TaskId) (e : ResId) (pre post : List Stamped) (x : Stamped)
      (hq : s.q e = pre ++ x :: post) :
      SStep s { s with q := upd s.q e (pre ++ post), last := upd s.last t x.controls,
                       lastFrom := upd s.lastFrom t x.sender }
  /-- `LastRecvBadge`: read and cleared. -/
  | take (s : SState) (t : TaskId) :
      SStep s { s with last := upd s.last t false }
  /-- An endpoint's death drains its queue (`kill_endpoint`). -/
  | drain (s : SState) (e : ResId) :
      SStep s { s with q := upd s.q e [] }

/-- Reachable from boot by stamped steps. -/
inductive SReach : SState → Prop where
  | init : SReach (SState.init r)
  | step {s s' : SState} : SReach s → SStep r s s' → SReach s'

/-- The invariant: `ever` covers whoever holds `r` with WRITE now, and every set flag - on a message in a queue, or
a task's last-received - came from a task in `ever`. -/
def SInv (s : SState) : Prop :=
  (∀ u, Holds s.cap u r WRITE → s.ever u) ∧
  (∀ e x, x ∈ s.q e → x.controls = true → s.ever x.sender) ∧
  (∀ t, s.last t = true → s.ever (s.lastFrom t))

end MISCIS
