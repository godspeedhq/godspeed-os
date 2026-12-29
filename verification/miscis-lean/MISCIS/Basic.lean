/-
  MISCIS/Basic.lean - the vocabulary every other file uses.

  Each definition names the Rust it models, at GodspeedOS d30c6dc71c0e17f1bb402e8183de9e25c834bdfe.
  Paths are relative to `kernel/src/`.

  READING LEAN, the first time. `def X : T := v` defines X of type T as v. `structure` is a Rust struct.
  `inductive` is a Rust enum. `abbrev` is a type alias. A `/-- ... -/` comment documents what follows it.
-/

namespace MISCIS

/-! ## Bounds, from the source

Kept as the concrete numbers, never as "unbounded": a full table is a behaviour the kernel has, and a
model without it would prove things about a different kernel (discovery report, section 14). -/

/-- Task slots in the whole system. `task/scheduler.rs:32` (`MAX_TASKS`). -/
def MAX_TASKS : Nat := 224
/-- Capability slots per task. `capability/table.rs:26-30` (`CapTable`). -/
def CAP_SLOTS : Nat := 64
/-- A generation is a `u32` (`capability/generation.rs`); `bump` panics rather than wrap. -/
def GEN_LIMIT : Nat := 2 ^ 32
/-- The first endpoint id, and the first id above the stable gate resources. `ipc/mod.rs:21`. -/
def ENDPOINT_BASE : Nat := 100
/-- The delegated band (files, sockets): `[4096, 6144)`. `capability/delegated.rs:38-42`. -/
def DELEGATED_BASE : Nat := 4096
def DELEGATED_END : Nat := 6144

/-- A task slot: a number below 224. `Fin n` is "a natural number below n" - the type itself carries the bound,
so an out-of-range slot cannot even be written down. -/
abbrev TaskId := Fin MAX_TASKS
/-- A capability slot in one task's table: below 64. -/
abbrev Slot := Fin CAP_SLOTS
/-- A resource id. The kernel's is a `u64`; every id it issues is below 6144 plus a 32-entry overflow region,
so `Nat` loses nothing here (an id is never computed by arithmetic that could wrap). -/
abbrev ResId := Nat
/-- A name in the kernel's name directory (`ipc/names.rs`). The bytes do not matter to authority; only
equality does, so a name is modelled as a number. -/
abbrev Name := Nat

/-- Which band an id is in. -/
def isEndpoint (r : ResId) : Prop := ENDPOINT_BASE ≤ r ∧ r < DELEGATED_BASE
def isDelegated (r : ResId) : Prop := DELEGATED_BASE ≤ r ∧ r < DELEGATED_END

instance (r : ResId) : Decidable (isEndpoint r) := by unfold isEndpoint; infer_instance
instance (r : ResId) : Decidable (isDelegated r) := by unfold isDelegated; infer_instance

/-! ## Rights

A capability's rights are one byte, exactly as in `capability/rights.rs:226-235`. `BitVec 8` is a byte with
bitwise operators: `&&&` is AND, `|||` is OR, `~~~` is NOT. -/

abbrev Rights := BitVec 8

namespace Rights
def READ   : Rights := 0x01#8
def WRITE  : Rights := 0x02#8
def SEND   : Rights := 0x04#8
def RECV   : Rights := 0x08#8
def GRANT  : Rights := 0x10#8
def REVOKE : Rights := 0x20#8
/-- Not a right but a limit: the capability carries one message (CLAUDE.md 8.2, 2026-11-01). -/
def ONCE   : Rights := 0x40#8
def NONE   : Rights := 0x00#8

/-- `r` contains every bit of `need`. `Rights::contains` (`capability/rights.rs`): `self & other == other`. -/
def has (r need : Rights) : Prop := r &&& need = need
instance (r need : Rights) : Decidable (has r need) := by unfold has; infer_instance

/-- `a` grants nothing `b` does not: every bit of `a` is in `b`. -/
def sub (a b : Rights) : Prop := a &&& b = a
instance (a b : Rights) : Decidable (sub a b) := by unfold sub; infer_instance

/-- `Rights::without`: `self & !m`. -/
def without (r m : Rights) : Rights := r &&& ~~~m
end Rights

/-! ## Capabilities and resource records -/

/-- `Capability { resource_id, rights, generation }`, `capability/cap.rs:11-24`. The generation is the value
the resource had when this capability was made; the resource's own record may since have moved on. -/
structure Cap where
  rid    : ResId
  rights : Rights
  gen    : Nat
  deriving DecidableEq

/-- `Liveness`, `capability/table.rs`. A record that is not Alive refuses every capability (`CapTable::get`,
`capability/table.rs:105-109`). -/
inductive Liveness where
  | alive
  | revoked
  | dead
  deriving DecidableEq

/-- `ResourceRecord { generation, liveness }`: the AUTHORITATIVE state of a resource. The generation inside a
capability is only a snapshot of this. -/
structure Rec where
  gen  : Nat
  live : Liveness
  deriving DecidableEq

/-! ## The stable gate resources: ids 1 to 20, `capability/mod.rs:25-177`

Ids 10, 12 and 13 are retired. These are registered once at boot at generation 0 (`capability/mod.rs:182-193`)
and are never ended: `bump_generation` refuses an id below 100 with a release-mode `assert!`
(`capability/table.rs:238`). -/

def LOG_WRITE       : ResId := 1
def SPAWN           : ResId := 2
def CONSOLE_READ    : ResId := 3
def CONSOLE_PUSH    : ResId := 4
def INTROSPECT      : ResId := 5
def SERVICE_CONTROL : ResId := 6
def RESOURCE_MINT   : ResId := 7
def REBOOT          : ResId := 8
def ACQUIRE_ANY     : ResId := 9
def GPIO            : ResId := 11
def FIRE_IRQ        : ResId := 14
def IMAGE_SPAWN     : ResId := 15
def PCI_CFG         : ResId := 16
def DEVICE_POWER    : ResId := 17
def CPU_CLOCK       : ResId := 18
def POWER_OFF       : ResId := 19
def PACKAGE_CONTROL : ResId := 20
def DEVICE_PORT     : ResId := 21

/-- Every stable resource. -/
def stableIds : List ResId :=
  [LOG_WRITE, SPAWN, CONSOLE_READ, CONSOLE_PUSH, INTROSPECT, SERVICE_CONTROL, RESOURCE_MINT, REBOOT,
   ACQUIRE_ANY, GPIO, FIRE_IRQ, IMAGE_SPAWN, PCI_CFG, DEVICE_POWER, CPU_CLOCK, POWER_OFF, PACKAGE_CONTROL,
   DEVICE_PORT]

/-- `SUPERVISOR_DELEGATABLE`, `task/mod.rs:1109-1122`: the privileges the supervisor may pass to a child.
IMAGE_SPAWN is deliberately absent (CLAUDE.md 14.1, step C). -/
def delegatable : List ResId :=
  [RESOURCE_MINT, INTROSPECT, SERVICE_CONTROL, SPAWN, ACQUIRE_ANY, CONSOLE_PUSH, FIRE_IRQ, REBOOT, GPIO,
   PCI_CFG, CPU_CLOCK, POWER_OFF, PACKAGE_CONTROL]

/-- The right a child is given on a privilege it is granted at spawn (`task/mod.rs:1796-1942`): READ for the
two read-only privileges and the console read, WRITE for the rest. Never GRANT. -/
def privRight (p : ResId) : Rights :=
  if p = INTROSPECT ∨ p = PCI_CFG ∨ p = CONSOLE_READ then Rights.READ else Rights.WRITE

/-- The name the kernel creates the supervisor under. A spawn request may not use it
(`task/mod.rs:1326`). -/
def SUPERVISOR_NAME : Name := 0

end MISCIS
