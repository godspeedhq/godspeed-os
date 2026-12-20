/-
  MISCIS/Proofs/Bounds.lean - the endpoint-id allocator never reaches its panic (BND-L1, one bound).

  `ipc::alloc_endpoint_id` hands out a freed id first (LIFO), and only when the free list is empty advances a
  counter, which panics on reaching the delegated band at 4096 ("endpoint id space exhausted"). `free_endpoint_id`
  pushes a freed id on a list of 128, and DROPS it if the list is full ("never in practice"). Ids start at 100.

  The model: the counter, the free list, and how many ids are out (allocated, not yet freed). If the kernel never
  has more than `L` ids out at once, the counter never passes `100 + L`, and while `L ≤ 128` the free list is never
  full, so nothing is dropped. With the routing table's 96 entries (every out id holds one, or is in the brief kill
  window between its endpoint's death and its free), `L` is about a hundred: the panic at 4096 cannot be reached.
  That bound on `L` is source-reviewed; everything after it is proved here.
-/
import MISCIS.Basic

namespace MISCIS.Bounds

def FREE_ID_CAP : Nat := 128
def FIRST_ID : Nat := 100

structure Ids where
  counter : Nat
  free    : List Nat
  out     : Nat

def Ids.boot : Ids := ⟨FIRST_ID, [], 0⟩

/-- The allocator's steps, with at most `L` ids out at once. -/
inductive IdStep (L : Nat) : Ids → Ids → Prop
  /-- Reuse the last freed id. -/
  | reuse {s : Ids} {x : Nat} {rest : List Nat} (hf : s.free = x :: rest) (hl : s.out < L) :
      IdStep L s ⟨s.counter, rest, s.out + 1⟩
  /-- The list is empty: a new id from the counter. -/
  | fresh {s : Ids} (hf : s.free = []) (hl : s.out < L) :
      IdStep L s ⟨s.counter + 1, [], s.out + 1⟩
  /-- An id is freed and pushed, the list having room. -/
  | push {s : Ids} {x : Nat} (ho : 0 < s.out) (hroom : s.free.length < FREE_ID_CAP) :
      IdStep L s ⟨s.counter, x :: s.free, s.out - 1⟩
  /-- An id is freed into a FULL list and dropped. -/
  | drop {s : Ids} (ho : 0 < s.out) (hfull : FREE_ID_CAP ≤ s.free.length) :
      IdStep L s ⟨s.counter, s.free, s.out - 1⟩

inductive IdStar (L : Nat) : Ids → Ids → Prop
  | refl (s : Ids) : IdStar L s s
  | tail {a b c : Ids} : IdStar L a b → IdStep L b c → IdStar L a c

/-- Every id handed out is either out or on the free list, and there are never more out than `L`. -/
structure IdInv (L : Nat) (s : Ids) : Prop where
  acct : s.counter = FIRST_ID + s.out + s.free.length
  cap  : s.out ≤ L
  room : s.out + s.free.length ≤ L

theorem idInv_step {L : Nat} (hL : L ≤ FREE_ID_CAP) {s s' : Ids} (hI : IdInv L s) (h : IdStep L s s') :
    IdInv L s' := by
  have h1 := hI.acct; have h2 := hI.room; have h3 := hI.cap
  cases h with
  | @reuse x rest hf hl =>
    have hlen : s.free.length = rest.length + 1 := by rw [hf]; rfl
    refine ⟨?_, ?_, ?_⟩ <;> dsimp only <;> omega
  | fresh hf hl =>
    have hlen : s.free.length = 0 := by rw [hf]; rfl
    refine ⟨?_, ?_, ?_⟩ <;> dsimp only <;> (try simp only [List.length_nil]) <;> omega
  | @push x ho hroom =>
    refine ⟨?_, ?_, ?_⟩ <;> dsimp only <;> (try simp only [List.length_cons]) <;> omega
  | drop ho hfull =>
    -- never taken: the list holds at most `L - out` ids, below its capacity
    exfalso; unfold FREE_ID_CAP at hfull hL; omega

theorem idInv_star {L : Nat} (hL : L ≤ FREE_ID_CAP) {a b : Ids} (h : IdStar L a b) (ha : IdInv L a) : IdInv L b := by
  induction h with
  | refl => exact ha
  | tail _ hs ih => exact idInv_step hL ih hs

/-- BND-L1 for endpoint ids. With at most `L ≤ 128` ids out at once, the counter never passes `100 + L`, so never
reaches the 4096 at which `alloc_endpoint_id` panics. -/
theorem endpoint_ids_bounded {L : Nat} (hL : L ≤ FREE_ID_CAP) {s : Ids} (h : IdStar L Ids.boot s) :
    s.counter ≤ FIRST_ID + L ∧ s.counter < 4096 := by
  have hI := idInv_star hL h ⟨rfl, Nat.zero_le _, by simp [Ids.boot]⟩
  have h1 := hI.acct; have h2 := hI.room
  unfold FREE_ID_CAP FIRST_ID at *
  exact ⟨by omega, by omega⟩

/-- And a freed id is never dropped: whenever an id is out to be freed, the list has room for it. -/
theorem never_drops {L : Nat} (hL : L ≤ FREE_ID_CAP) {s : Ids} (h : IdStar L Ids.boot s) (ho : 0 < s.out) :
    s.free.length < FREE_ID_CAP := by
  have hI := idInv_star hL h ⟨rfl, Nat.zero_le _, by simp [Ids.boot]⟩
  have h2 := hI.room
  unfold FREE_ID_CAP at *
  omega

end MISCIS.Bounds
