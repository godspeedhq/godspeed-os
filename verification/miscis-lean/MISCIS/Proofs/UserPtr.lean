/-
  MISCIS/Proofs/UserPtr.lean - the kernel's range check on a user pointer, port by port (MEM-L4, the pointer half),
  and the loader's W^X rule (MEM-L5).

  Each port has its own `validate_user_ptr`, and they differ: AArch64 also caps the length, ARMv7 lets a null
  pointer with length 0 through and refuses a length past `isize::MAX`. Each is written here exactly as the code
  is, with Rust's `checked_add` on `u64` (a sum of 2^64 or more is `None`), and each is proved to accept a range
  only if all of it lies below that port's user limit. The proof covers every pointer and every length the
  register can hold - including the wraparound a caller would use to make a huge length look small.

  A range check is not a mapping check: a range that passes may still be unmapped, which the copy's fault guard
  turns into the caller's death (each port's `uaccess`). That half is not modelled.
-/
import MISCIS.Basic

namespace MISCIS.UserPtr

/-- `u64::checked_add`. -/
def checkedAdd (a b : Nat) : Option Nat := if a + b < 2 ^ 64 then some (a + b) else none

/-- x86-64, `arch/x86_64/syscall_entry.rs`. -/
def X86_USER_END : Nat := 0x0000_8000_0000_0000
def x86Valid (ptr len : Nat) : Bool :=
  if ptr == 0 || len == 0 then false
  else if ptr ≥ X86_USER_END then false
  else match checkedAdd ptr len with
    | some e => decide (e ≤ X86_USER_END)
    | none => false

/-- AArch64, `arch/aarch64/uaccess.rs`: also refuses a length over `MAX_USER_COPY`. -/
def A64_USER_END : Nat := 0x0000_8000_0000_0000
def MAX_USER_COPY : Nat := 4096
def a64Valid (ptr len : Nat) : Bool :=
  if ptr == 0 || len == 0 then false
  else if len > MAX_USER_COPY then false
  else if ptr ≥ A64_USER_END then false
  else match checkedAdd ptr len with
    | some e => decide (e ≤ A64_USER_END)
    | none => false

/-- RISC-V 64, `arch/riscv64/uaccess.rs`: Sv39's user half is smaller. -/
def RV64_USER_END : Nat := 0x0000_0040_0000_0000
def rv64Valid (ptr len : Nat) : Bool :=
  if ptr == 0 || len == 0 then false
  else if ptr ≥ RV64_USER_END then false
  else match checkedAdd ptr len with
    | some e => decide (e ≤ RV64_USER_END)
    | none => false

/-- ARMv7, `arch/arm/mod.rs`: `usize` is 32 bits, so `isize::MAX` is 2^31 - 1. -/
def ARM_USER_END : Nat := 0x8000_0000
def ARM_ISIZE_MAX : Nat := 2 ^ 31 - 1
def armValid (ptr len : Nat) : Bool :=
  if len > ARM_ISIZE_MAX then false
  else if ptr == 0 && len != 0 then false
  else match checkedAdd ptr len with
    | some e => decide (e ≤ ARM_USER_END)
    | none => false

theorem checkedAdd_some {a b e : Nat} (h : checkedAdd a b = some e) : e = a + b := by
  unfold checkedAdd at h; split at h
  · cases h; rfl
  · cases h

/-- Every port: a range the check accepts lies wholly below the port's user limit. -/
theorem x86_sound {ptr len : Nat} (h : x86Valid ptr len = true) : ptr + len ≤ X86_USER_END ∧ 0 < len := by
  unfold x86Valid at h
  split at h; · cases h
  split at h; · cases h
  rename_i h0 _
  split at h
  · rename_i e he; have := checkedAdd_some he; subst this
    simp only [decide_eq_true_eq] at h
    simp only [Bool.or_eq_true, beq_iff_eq, not_or] at h0
    exact ⟨h, Nat.pos_of_ne_zero h0.2⟩
  · cases h

theorem a64_sound {ptr len : Nat} (h : a64Valid ptr len = true) :
    ptr + len ≤ A64_USER_END ∧ 0 < len ∧ len ≤ MAX_USER_COPY := by
  unfold a64Valid at h
  split at h; · cases h
  rename_i h0
  split at h; · cases h
  rename_i hcap
  split at h; · cases h
  split at h
  · rename_i e he; have := checkedAdd_some he; subst this
    simp only [decide_eq_true_eq] at h
    simp only [Bool.or_eq_true, beq_iff_eq, not_or] at h0
    exact ⟨h, Nat.pos_of_ne_zero h0.2, Nat.le_of_not_lt hcap⟩
  · cases h

theorem rv64_sound {ptr len : Nat} (h : rv64Valid ptr len = true) : ptr + len ≤ RV64_USER_END ∧ 0 < len := by
  unfold rv64Valid at h
  split at h; · cases h
  split at h; · cases h
  rename_i h0 _
  split at h
  · rename_i e he; have := checkedAdd_some he; subst this
    simp only [decide_eq_true_eq] at h
    simp only [Bool.or_eq_true, beq_iff_eq, not_or] at h0
    exact ⟨h, Nat.pos_of_ne_zero h0.2⟩
  · cases h

/-- ARMv7 accepts an EMPTY range at any address up to the limit, null included; a non-empty range lies below it. -/
theorem arm_sound {ptr len : Nat} (h : armValid ptr len = true) : ptr + len ≤ ARM_USER_END := by
  unfold armValid at h
  split at h; · cases h
  split at h; · cases h
  split at h
  · rename_i e he; have := checkedAdd_some he; subst this
    simpa using h
  · cases h

/-- The wraparound attack is refused on every port: a pointer just under the limit and a length that would carry
the sum past 2^64 back to a small number. -/
theorem wrap_refused :
    x86Valid (X86_USER_END - 1) (2 ^ 64 - 1) = false ∧ a64Valid (A64_USER_END - 1) (2 ^ 64 - 1) = false ∧
    rv64Valid (RV64_USER_END - 1) (2 ^ 64 - 1) = false ∧ armValid (ARM_USER_END - 1) (2 ^ 32 - 1) = false := by
  decide

/-! ## W^X: the loader's rule (`elf_flags.rs`) -/

def PF_X : Nat := 1
def PF_W : Nat := 2

/-- `segment_writable`. -/
def segmentWritable (pFlags : Nat) : Bool := pFlags &&& PF_W != 0
/-- `segment_no_exec`: writable OR not executable. -/
def segmentNoExec (pFlags : Nat) : Bool := (pFlags &&& PF_W != 0) || !(pFlags &&& PF_X != 0)

/-- MEM-L5 at the loader: for EVERY flags word an ELF file can carry, a segment mapped writable is mapped
non-executable. A W+X segment is downgraded, not refused, so a malformed image still cannot get a writable,
executable page. -/
theorem elf_wx (pFlags : Nat) : segmentWritable pFlags = true → segmentNoExec pFlags = true := by
  unfold segmentWritable segmentNoExec
  intro h; simp [h]

/-- The permissions the loader gives a segment never have W and X together. -/
theorem elf_perm_wx (pFlags : Nat) :
    ¬ (segmentWritable pFlags = true ∧ (!segmentNoExec pFlags) = true) := by
  rintro ⟨hw, hx⟩
  rw [elf_wx pFlags hw] at hx
  cases hx

end MISCIS.UserPtr
