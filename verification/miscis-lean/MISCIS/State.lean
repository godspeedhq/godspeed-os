/-
  MISCIS/State.lean - the kernel's capability state, and the questions the kernel asks of it.

  This is the part of the kernel's state the capability proofs need (discovery report, section 7.1). The rest
  (queues, page tables, run state) joins it as the other responsibilities are modelled.
-/
import MISCIS.Basic

namespace MISCIS

/-- `f` with the value at `a` replaced by `b`. Every table update in the model is one of these. -/
def upd {α β : Type} [DecidableEq α] (f : α → β) (a : α) (b : β) : α → β :=
  fun x => if x = a then b else f x

@[simp] theorem upd_same {α β : Type} [DecidableEq α] (f : α → β) (a : α) (b : β) : upd f a b a = b := by
  simp [upd]

theorem upd_other {α β : Type} [DecidableEq α] (f : α → β) {a x : α} (b : β) (h : x ≠ a) :
    upd f a b x = f x := by
  simp [upd, h]

/-- One task slot, as far as authority goes.

- `live`: the slot holds a running (non-Dead) task. A Dead task never runs again (SCH-001), so whatever its
  table still holds can be used by nobody; the kernel zeroes it when the slot is reused
  (`task/scheduler.rs:1299`). The model clears it at death instead - the same set of usable capabilities.
- `isSup`: the kernel created this task as the supervisor (`task/mod.rs:2571`).
- `caps`: the 64-slot capability table (`capability/table.rs:26-30`).
- `peers`: the names its spawn request declared, which `AcquireSendCap` accepts (`task/scheduler.rs:180`).
- `ep`: its own endpoint, the one other tasks reach it by. (A task's reply endpoint is a second endpoint with
  the same lifecycle; the capability proofs treat both alike and model one. Recorded in docs/limitations.md.) -/
structure Task where
  live  : Bool
  isSup : Bool
  caps  : Slot → Option Cap
  peers : List Name
  ep    : Option ResId

/-- An empty, dead slot. -/
def Task.empty : Task := ⟨false, false, fun _ => none, [], none⟩

/-- The kernel's capability state.

- `tasks`: the 224 slots.
- `res`: the global resource table, id to record (`capability/table.rs:284`). `none` = never registered.
- `counter`: `NEXT_GENERATION` (`capability/generation.rs:66-69`), where every endpoint's generation comes
  from.
- `dir`: the name directory (`ipc/names.rs`), name to endpoint id.
- `owner`: for a delegated id, the endpoint that minted it (`capability/delegated.rs`). -/
structure State where
  tasks   : TaskId → Task
  res     : ResId → Option Rec
  counter : Nat
  dir     : Name → Option ResId
  owner   : ResId → Option ResId

/-- Replace one capability slot of one task. -/
def State.setCap (s : State) (t : TaskId) (i : Slot) (o : Option Cap) : State :=
  { s with tasks := upd s.tasks t { s.tasks t with caps := upd (s.tasks t).caps i o } }

/-- Replace one resource record. -/
def State.setRes (s : State) (r : ResId) (rec : Rec) : State :=
  { s with res := upd s.res r (some rec) }

/-! ## The two questions the kernel asks before acting -/

/-- `CapTable::get(slot, need)` (`capability/table.rs:80-115`), reached through
`scheduler::current_task_lookup_cap`: the slot holds a capability, its resource is registered and ALIVE, the
generations match, and the rights include `need`. Every slot-form gate in `syscall/dispatch.rs` is this. -/
def Valid (s : State) (t : TaskId) (i : Slot) (need : Rights) (c : Cap) : Prop :=
  (s.tasks t).live = true ∧ (s.tasks t).caps i = some c ∧
  ∃ rec, s.res c.rid = some rec ∧ rec.live = .alive ∧ rec.gen = c.gen ∧ Rights.has c.rights need

/-- `holds_resource(rid, need)` (`capability/table.rs:154`): SOME slot holds a capability for `rid` whose
rights include `need`. No generation or liveness check - which is sound only because the ids it is used on,
the stable gate resources, never change (theorem `stable_fixed`, obligation CAP-L5). -/
def Holds (s : State) (t : TaskId) (rid : ResId) (need : Rights) : Prop :=
  (s.tasks t).live = true ∧ ∃ i c, (s.tasks t).caps i = some c ∧ c.rid = rid ∧ Rights.has c.rights need

/-- A capability that would pass `CapTable::get` in state `s`, whoever held it: its resource is alive at the
capability's generation. This is the question "does this capability still authorise anything?". -/
def Live (s : State) (c : Cap) : Prop :=
  ∃ rec, s.res c.rid = some rec ∧ rec.live = .alive ∧ rec.gen = c.gen

/-! ## Boot -/

/-- The resource table after `capability::init` (`capability/mod.rs:182-193`): every stable id at generation 0,
Alive; nothing else registered. -/
def bootRes (r : ResId) : Option Rec :=
  if r ∈ stableIds then some ⟨0, .alive⟩ else none

/-- The state when the kernel is about to create the supervisor: no task, the stable resources, the
generation counter at 1 (it starts at 1, `capability/generation.rs:66`), an empty directory. -/
def init : State :=
  { tasks := fun _ => Task.empty, res := bootRes, counter := 1, dir := fun _ => none, owner := fun _ => none }

end MISCIS
