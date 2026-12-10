/-
  MISCIS/Memory.lean - M, memory isolation: frames, who maps them, and when they go back.

  Phase 5's model (discovery report, section 7.1 and section 14's modelling choices). The kernel keeps no record of
  which task owns a frame - ownership is whatever page table maps it (`memory/frame.rs`). So, as section 14
  recommends, the model keeps page tables as a RELATION, "task maps frame with these permissions", and proves the
  relation stays consistent at every step rather than inventing an owner the kernel does not have. The per-port
  page-table formats are not modelled; that a port's tables encode the relation is source-reviewed.

  Paths are relative to `kernel/src/`, at GodspeedOS d30c6dc7 plus the fixes merged at `1ff51477` (which
  zeroes a DMA arena at a driver's spawn unless a live predecessor is handing over; Tests/Memory.lean models the
  kernel before that fix and shows what it broke).
-/
import MISCIS.State

namespace MISCIS

/-- A physical frame, by number. -/
abbrev Fr := Nat

/-- What a frame IS, fixed at boot.
- `ram`: allocator RAM, handed out by `alloc_frame` and given back by `free_frame`.
- `dma`: a frame of a DMA arena - RAM the allocator reserved at boot and never frees (`dma_reserves`,
  `memory/allocator.rs`), mapped into the driver of its device class each time one is spawned.
- `dev`: a device window - registers or the framebuffer. Not RAM; the reclaim walk skips it (the uncached test,
  `reclaim_user_frames`) and the allocator refuses it (`reserve_no_free`).
- `kern`: the kernel's own frames - its image and tables. Mapped into every address space, privileged only. -/
inductive Kind where
  | ram
  | dma
  | dev
  | kern
  deriving DecidableEq

/-- A user mapping's permissions. Every mapping in `Mem.map` is a USER mapping; the kernel's own privileged half
is not in the relation. -/
structure Perm where
  w : Bool
  x : Bool
  deriving DecidableEq

/-- A task slot's life, as memory sees it: empty, live, or dead and not yet reclaimed. -/
inductive Stage where
  | empty
  | live
  | dead
  deriving DecidableEq

/-- The memory state.

- `kind`, `arenaOf`, `confined`: fixed at boot. `arenaOf f` is the device class whose arena frame `f` is;
  `confined k` says whether the IOMMU confines class `k`'s device to its arena (CLAUDE.md 6.4).
- `free`: the allocator's free bit.
- `map`: the user page tables, as a relation: `map t f = some p` when task `t` maps frame `f` with `p`.
- `stage`, `running`: each slot's life, and whether some core is running it or still leaving it
  (`core_still_using`, `CORE_LEAVING`, `task/scheduler.rs`).
- `cls`: the device class a driver holds.
- `zero`: GHOST - the frame's contents are all zero. The kernel does not record it; it is how MEM-L3 is said.
- `used`, `limit`: `AllocMem`'s count and the task's limit (CLAUDE.md 10.2). -/
structure Mem where
  kind     : Fr → Kind
  arenaOf  : Fr → Option Nat
  confined : Nat → Bool
  free     : Fr → Bool
  map      : TaskId → Fr → Option Perm
  stage    : TaskId → Stage
  running  : TaskId → Bool
  cls      : TaskId → Option Nat
  zero     : Fr → Bool
  used     : TaskId → Nat
  limit    : TaskId → Nat

/-- The state at boot, for a given machine: no task, every RAM frame free, nothing known to be zero. -/
def Mem.boot (kind : Fr → Kind) (arenaOf : Fr → Option Nat) (confined : Nat → Bool) : Mem :=
  ⟨kind, arenaOf, confined, fun f => decide (kind f = .ram), fun _ _ => none, fun _ => .empty, fun _ => false,
   fun _ => none, fun _ => false, fun _ => 0, fun _ => 0⟩

/-- Task `u` can still execute: live, or marked dead while some core is still running or leaving it. The kill
claims `Dead` first and waits for the cores after (`kill_task_by_slot`), and `current_task_claim_alloc` checks only
that the slot is valid, so in that window the task can still write its pages and call `AllocMem` (refinement
finding 3). -/
abbrev Mem.acts (s : Mem) (u : TaskId) : Prop := s.stage u = .live ∨ (s.stage u = .dead ∧ s.running u = true)

/-- Task `u`'s table with frame `f` set to `o`. -/
def Mem.setMap (s : Mem) (u : TaskId) (f : Fr) (o : Option Perm) : TaskId → Fr → Option Perm :=
  upd s.map u (upd (s.map u) f o)

/-- One step of the kernel, as memory sees it. -/
inductive MemStep : Mem → Mem → Prop
  /-- A task is spawned into an empty slot, with its device class (if a driver) and its memory limit. Its table
  starts with no user mapping. -/
  | spawn {s : Mem} {u : TaskId} (k : Option Nat) (L : Nat) (he : s.stage u = .empty) :
      MemStep s { s with stage := upd s.stage u .live, cls := upd s.cls u k, used := upd s.used u 0,
                         limit := upd s.limit u L }
  /-- A frame for the task's image, stack or context page: a free frame, zeroed, then mapped
  (`alloc_zeroed_placed`). Its permissions come from the ELF flags, which never give W and X together
  (`elf_flags.rs`, theorem `elf_wx`). Not counted against the limit (discovery report, section 12). -/
  | allocPage {s : Mem} {u : TaskId} {f : Fr} {p : Perm} (hl : s.stage u = .live) (hf : s.free f = true)
      (hwx : ¬ (p.w = true ∧ p.x = true)) :
      MemStep s { s with free := upd s.free f false, zero := upd s.zero f true, map := s.setMap u f (some p) }
  /-- `AllocMem` (6): a free frame, zeroed, mapped read-write, counted - refused at the limit. -/
  | allocMem {s : Mem} {u : TaskId} {f : Fr} (hl : s.acts u) (hf : s.free f = true)
      (hb : s.used u < s.limit u) :
      MemStep s { s with free := upd s.free f false, zero := upd s.zero f true,
                         map := s.setMap u f (some ⟨true, false⟩), used := upd s.used u (s.used u + 1) }
  /-- A driver's arena frame mapped at its spawn, with NO live predecessor of its class: zeroed first
  (the fix merged at `1ff51477`, D31). -/
  | grantArena {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dma)
      (hc : s.arenaOf f = s.cls u) (hcs : (s.cls u).isSome)
      (hno : ∀ v, v ≠ u → s.stage v = .live → s.cls v ≠ s.cls u) :
      MemStep s { s with zero := upd s.zero f true, map := s.setMap u f (some ⟨true, false⟩) }
  /-- The same, in a live handover (CLAUDE.md 2.5, 2026-10-17): a live predecessor of the class shares the arena,
  and it is NOT zeroed - the successor is meant to take over the device as it is. -/
  | grantArenaHandover {s : Mem} {u v : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dma)
      (hc : s.arenaOf f = s.cls u) (hcs : (s.cls u).isSome)
      (hv : v ≠ u) (hvl : s.stage v = .live) (hvc : s.cls v = s.cls u) :
      MemStep s { s with map := s.setMap u f (some ⟨true, false⟩) }
  /-- A device window granted to a live task (MMIO by class, the framebuffer). -/
  | grantDev {s : Mem} {u : TaskId} {f : Fr} (hl : s.stage u = .live) (hk : s.kind f = .dev) :
      MemStep s { s with map := s.setMap u f (some ⟨true, false⟩) }
  /-- A running task writes a frame it maps writable. -/
  | write {s : Mem} {u : TaskId} {f : Fr} {p : Perm} (hl : s.acts u) (hm : s.map u f = some p)
      (hw : p.w = true) :
      MemStep s { s with zero := upd s.zero f false }
  /-- A device of class `k`, held by a live driver, writes frame `f` by DMA. If the IOMMU confines the class, the
  write is inside its arena (an assumption about the IOMMU: AMD-Vi semantics, CLAUDE.md 6.4); if not, it can be
  anywhere. -/
  | dmaWrite {s : Mem} {k : Nat} {f : Fr} (hh : ∃ u, s.stage u = .live ∧ s.cls u = some k)
      (hconf : s.confined k = true → s.arenaOf f = some k) :
      MemStep s { s with zero := upd s.zero f false }
  /-- A core starts running a live task. -/
  | runOn {s : Mem} {u : TaskId} (hl : s.stage u = .live) :
      MemStep s { s with running := upd s.running u true }
  /-- A core stops running a task, or finishes leaving it. -/
  | leave {s : Mem} {u : TaskId} :
      MemStep s { s with running := upd s.running u false }
  /-- A task dies. Its mappings stay until reclaim: a core may still be running or leaving it. -/
  | kill {s : Mem} {u : TaskId} (hl : s.stage u = .live) :
      MemStep s { s with stage := upd s.stage u .dead }
  /-- A dead task's memory is reclaimed, only once no core is running or leaving it (CLAUDE.md 10.5): every RAM
  frame it maps goes back to the allocator, arena and device frames do not (`reclaim_user_frames`, the allocator's
  `dma_reserves` refusal), and its table is emptied. -/
  | reclaim {s : Mem} {u : TaskId} (hd : s.stage u = .dead) (hr : s.running u = false) :
      MemStep s { s with free := fun f => if s.map u f ≠ none ∧ s.kind f = .ram then true else s.free f,
                         map := upd s.map u (fun _ => none), stage := upd s.stage u .empty,
                         cls := upd s.cls u none }

inductive MemStar : Mem → Mem → Prop
  | refl (s : Mem) : MemStar s s
  | tail {a b c : Mem} : MemStar a b → MemStep b c → MemStar a c

/-- A state reachable from boot, on some machine. -/
def MemReachable (s : Mem) : Prop := ∃ kind arenaOf confined, MemStar (Mem.boot kind arenaOf confined) s

end MISCIS
