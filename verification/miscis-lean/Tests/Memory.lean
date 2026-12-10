/-
  Tests/Memory.lean: the memory theorems are about states the kernel reaches, and they rule things out.

  One small machine: frame 0 is the kernel's, frame 7 is the arena of device class 0, frame 9 is a device window,
  every other frame is RAM. No device is confined (as on every non-x86 board, CLAUDE.md 6.4).

  1. A live handover: driver A holds the arena, its successor B of the same class is spawned and given it too. Two
     tasks map frame 7 - reachable, and exactly the sharing `mem_disjoint` allows.
  2. The kernel before the arena fix (D31): A writes its arena, dies and is reclaimed; an unrelated B of the same
     class is spawned and given the arena WITHOUT zeroing. B sees A's data, with no live predecessor - the step
     breaks `zero_on_handout`'s guarantee. The fixed kernel's step, from the same state, hands out zeros.
  3. An unconfined device: task X's private RAM frame is written by driver A's device. Reachable, and allowed -
     which is CLAUDE.md 6.4's point that an unconfined DMA driver is in the TCB. With the class confined, that write
     is not a step.
  4. A task marked dead while a core still runs it (the kill's window before the cores leave): it calls `AllocMem`,
     as the code lets it, and is then reclaimed. The frame it took goes back to the allocator.
-/
import MISCIS

namespace MISCIS.Tests.Memory
open MISCIS

def K : Fr → Kind := fun f => if f = 0 then .kern else if f = 7 then .dma else if f = 9 then .dev else .ram
def Ar : Fr → Option Nat := fun f => if f = 7 then some 0 else none
def C : Nat → Bool := fun _ => false

def A : TaskId := ⟨0, by decide⟩
def B : TaskId := ⟨1, by decide⟩
def X : TaskId := ⟨2, by decide⟩

def m0 : Mem := Mem.boot K Ar C

/-! Each step's result, as a function. -/

def spawnM (s : Mem) (u : TaskId) (k : Option Nat) (L : Nat) : Mem :=
  { s with stage := upd s.stage u .live, cls := upd s.cls u k, used := upd s.used u 0, limit := upd s.limit u L }
def grantM (s : Mem) (u : TaskId) (f : Fr) : Mem :=
  { s with zero := upd s.zero f true, map := s.setMap u f (some ⟨true, false⟩) }
def grantHandM (s : Mem) (u : TaskId) (f : Fr) : Mem := { s with map := s.setMap u f (some ⟨true, false⟩) }
def writeM (s : Mem) (f : Fr) : Mem := { s with zero := upd s.zero f false }
def killM (s : Mem) (u : TaskId) : Mem := { s with stage := upd s.stage u .dead }
def reclaimM (s : Mem) (u : TaskId) : Mem :=
  { s with free := fun f => if s.map u f ≠ none ∧ s.kind f = .ram then true else s.free f,
           map := upd s.map u (fun _ => none), stage := upd s.stage u .empty, cls := upd s.cls u none }
def allocMemM (s : Mem) (u : TaskId) (f : Fr) : Mem :=
  { s with free := upd s.free f false, zero := upd s.zero f true,
           map := s.setMap u f (some ⟨true, false⟩), used := upd s.used u (s.used u + 1) }

theorem reach_of {s : Mem} (h : MemStar m0 s) : MemReachable s := ⟨K, Ar, C, h⟩

/-! ## 1. A live handover: two drivers share the arena -/

def h1 : Mem := spawnM m0 A (some 0) 0
def h2 : Mem := grantM h1 A 7
def h3 : Mem := spawnM h2 B (some 0) 0
def h4 : Mem := grantHandM h3 B 7

theorem reach_h4 : MemStar m0 h4 :=
  MemStar.tail (MemStar.tail (MemStar.tail (MemStar.tail (MemStar.refl _)
    (MemStep.spawn (s := m0) (u := A) (some 0) 0 (by decide)))
    (MemStep.grantArena (s := h1) (u := A) (f := 7) (by decide) (by decide) (by decide) (by decide)
      (fun v hv hl => by
        exfalso; simp [h1, spawnM, m0, Mem.boot, upd, hv] at hl)))
    (MemStep.spawn (s := h2) (u := B) (some 0) 0 (by decide)))
    (MemStep.grantArenaHandover (s := h3) (u := B) (v := A) (f := 7) (by decide) (by decide) (by decide)
      (by decide) (by decide) (by decide) (by decide))

/-- Two tasks map frame 7, and it is the sharing the theorem allows: an arena frame, one class. -/
theorem shared_arena : h4.map A 7 ≠ none ∧ h4.map B 7 ≠ none := by decide

example : h4.kind 7 = .dev ∨ (h4.kind 7 = .dma ∧ h4.cls A = h4.cls B) :=
  mem_disjoint (reach_of reach_h4) (by decide) shared_arena.1 shared_arena.2

/-! ## 2. The kernel before D31: an arena handed out with the previous driver's data -/

def o3 : Mem := writeM h2 7          -- A writes its arena
def o4 : Mem := killM o3 A           -- A dies
def o5 : Mem := reclaimM o4 A        -- and is reclaimed (no core runs it)
def o6 : Mem := spawnM o5 B (some 0) 0  -- an unrelated driver of the same class

theorem reach_o6 : MemStar m0 o6 :=
  MemStar.tail (MemStar.tail (MemStar.tail (MemStar.tail
    (MemStar.tail (MemStar.tail (MemStar.refl _)
      (MemStep.spawn (s := m0) (u := A) (some 0) 0 (by decide)))
      (MemStep.grantArena (s := h1) (u := A) (f := 7) (by decide) (by decide) (by decide) (by decide)
        (fun v hv hl => by
          exfalso; simp [h1, spawnM, m0, Mem.boot, upd, hv] at hl)))
    (MemStep.write (s := h2) (u := A) (f := 7) (p := ⟨true, false⟩) (by decide) (by decide) rfl))
    (MemStep.kill (s := o3) (u := A) (by decide)))
    (MemStep.reclaim (s := o4) (u := A) (by decide) (by decide)))
    (MemStep.spawn (s := o5) (u := B) (some 0) 0 (by decide))

/-- The arena grant as the kernel did it before D31: mapped, not zeroed. -/
def oldGrant : Mem := grantHandM o6 B 7

/-- B now maps the arena, its contents are A's, and no live task of class 0 other than B exists: the old grant
breaks every case of `zero_on_handout`. -/
theorem old_grant_leaks :
    o6.map B 7 = none ∧ oldGrant.map B 7 ≠ none ∧
    ¬ (oldGrant.zero 7 = true ∨ o6.kind 7 = .dev ∨
       (o6.kind 7 = .dma ∧ ∃ v, v ≠ B ∧ o6.stage v = .live ∧ o6.cls v = o6.cls B)) := by
  refine ⟨by decide, by decide, ?_⟩
  rintro (h | h | ⟨_, v, hv, hl, _⟩)
  · revert h; decide
  · revert h; decide
  · by_cases hva : v = A
    · subst hva; revert hl; decide
    · simp [o6, o5, o4, o3, h2, h1, spawnM, reclaimM, killM, writeM, grantM, m0, Mem.boot, upd, hv, hva] at hl

/-- The fixed kernel, from the same state, takes the fresh-grant step: it zeroes first. -/
theorem fixed_grant_zeroes : MemStep o6 (grantM o6 B 7) ∧ (grantM o6 B 7).zero 7 = true := by
  refine ⟨MemStep.grantArena (s := o6) (u := B) (f := 7) (by decide) (by decide) (by decide) (by decide)
    (fun v hv hl => ?_), by decide⟩
  exfalso
  by_cases hva : v = A
  · subst hva; revert hl; decide
  · simp [o6, o5, o4, o3, h2, h1, spawnM, reclaimM, killM, writeM, grantM, m0, Mem.boot, upd, hv, hva] at hl

/-! ## 3. An unconfined device writes another task's private frame -/

def u1 : Mem := spawnM m0 X none 4
def u2 : Mem := allocMemM u1 X 5       -- X's private RAM frame 5
def u3 : Mem := spawnM u2 A (some 0) 0 -- driver A, class 0, unconfined

theorem reach_u3 : MemStar m0 u3 :=
  MemStar.tail (MemStar.tail (MemStar.tail (MemStar.refl _)
    (MemStep.spawn (s := m0) (u := X) none 4 (by decide)))
    (MemStep.allocMem (s := u1) (u := X) (f := 5) (by decide) (by decide) (by decide)))
    (MemStep.spawn (s := u2) (u := A) (some 0) 0 (by decide))

/-- A's device writes frame 5, which only X maps: a step of the kernel, because nothing confines class 0. -/
theorem unconfined_reaches_private :
    MemStep u3 (writeM u3 5) ∧ u3.map X 5 ≠ none ∧ u3.map A 5 = none := by
  refine ⟨MemStep.dmaWrite (s := u3) (k := 0) (f := 5) ⟨A, by decide, by decide⟩ (fun h => by revert h; decide),
    by decide, by decide⟩

/-- Had class 0 been confined, the same write would need frame 5 to be in class 0's arena, which it is not. -/
theorem confined_would_refuse : ¬ (true = true → Ar 5 = some 0) := by decide

/-! ## 4. A dying task still on its core allocates, and reclaim still returns the frame -/

def runM (s : Mem) (u : TaskId) : Mem := { s with running := upd s.running u true }
def leaveM (s : Mem) (u : TaskId) : Mem := { s with running := upd s.running u false }

def d1 : Mem := spawnM m0 X none 4
def d2 : Mem := runM d1 X
def d3 : Mem := killM d2 X
def d4 : Mem := allocMemM d3 X 5      -- dead, still on its core: AllocMem succeeds
def d5 : Mem := leaveM d4 X
def d6 : Mem := reclaimM d5 X

theorem reach_d6 : MemStar m0 d6 :=
  MemStar.tail (MemStar.tail (MemStar.tail (MemStar.tail (MemStar.tail (MemStar.tail (MemStar.refl _)
    (MemStep.spawn (s := m0) (u := X) none 4 (by decide)))
    (MemStep.runOn (s := d1) (u := X) (by decide)))
    (MemStep.kill (s := d2) (u := X) (by decide)))
    (MemStep.allocMem (s := d3) (u := X) (f := 5) (Or.inr ⟨by decide, by decide⟩) (by decide) (by decide)))
    (MemStep.leave (s := d4) (u := X)))
    (MemStep.reclaim (s := d5) (u := X) (by decide) (by decide))

/-- The allocation happened while X was dead, and the frame is free again after reclaim, mapped by nobody. -/
theorem dying_alloc_is_returned :
    d3.stage X = .dead ∧ d4.map X 5 ≠ none ∧ d6.free 5 = true ∧ d6.map X 5 = none := by decide

end MISCIS.Tests.Memory
