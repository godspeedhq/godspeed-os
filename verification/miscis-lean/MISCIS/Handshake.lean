/-
  MISCIS/Handshake.lean - the kill path racing a core's switch-in, one memory access at a time.

  Every other model here makes a step of a whole system call, and the scheduler model claims a task for a core in
  one step (assumption A20). The kernel does not. Claiming `next` while standing on `prev` (`yield_current`, and the
  same sequence in `timer_tick_from_irq`, `run` and `block_and_reschedule`) is several accesses, and a kill on
  another core (`kill_task_by_slot`) is several more, and the two interleave:

  - the switching core: CAS `next` Ready to Running; `core_release_current` stores CORE_LEAVING := prev and then
    CORE_CURRENT := next; it re-reads `next`'s state; if `next` is still Running it switches in, and at its next
    scheduler entry `core_finished_leaving` stores CORE_LEAVING := IDLE. If the CAS failed or the re-read finds
    `next` no longer Running, `core_abort_claim` stores CORE_LEAVING := prev and then CORE_CURRENT := IDLE, and the
    core switches `prev` to the scheduler context, clearing CORE_LEAVING when it gets there;
  - the killer: under the slot lock, if the task is not already Dead it stores Dead; then it spins on
    `core_still_using`, which loads CORE_CURRENT and then CORE_LEAVING, and frees the task's stack and page tables
    only when neither names it.

  Here each of those accesses is one step, so the model allows every interleaving of the two cores under
  sequential consistency: all the accesses involved are SeqCst in the code, and a SeqCst execution is one of these
  interleavings. One switching core, one killer, two tasks: `p` (the task the core is on) and `n` (the one it is
  claiming); the killer's target is either. Another kill of `n`, which this model does not follow past its store,
  can come at any moment (`other`), as can a claim given back by `claimed_is_ours`; both make the re-read fail.

  `Code` names four choices the code makes. `Code.kernel` is the code as it is; each other setting is one choice
  reversed, and `Tests/Handshake.lean` shows each of those freeing a task a core is still on.
-/
import MISCIS.Sched

namespace MISCIS.Handshake
open MISCIS (TS)

/-- The two tasks: `p`, the one the switching core is on, and `n`, the one it is claiming. -/
inductive Tk where
  | p
  | n
  deriving DecidableEq

/-- Where the switching core is. The abort states remember what CORE_CURRENT held when the abort began. -/
inductive CPc where
  | onP        -- on `p`, about to CAS `n`
  | claimed    -- the CAS won
  | half       -- the first of `core_release_current`'s two stores done
  | published  -- both done: CORE_CURRENT = n, CORE_LEAVING = p
  | switching  -- inside `switch_context`, from `p` into `n`
  | onN        -- running `n`; CORE_LEAVING still says `p`
  | settled    -- `core_finished_leaving`: CORE_LEAVING = IDLE
  | abortP     -- the CAS failed; aborting, CORE_CURRENT still `p`
  | abortN     -- the re-read failed; aborting, CORE_CURRENT is `n`
  | abort1P    -- `core_abort_claim`'s first store done (from `abortP`)
  | abort1N    -- the same, from `abortN`
  | abort2     -- its second store done: CORE_CURRENT = IDLE
  | toSched    -- inside `switch_context`, from `p` to the scheduler context
  | inSched    -- on the scheduler's stack; CORE_LEAVING still says `p`
  | cleared    -- `core_finished_leaving`: CORE_LEAVING = IDLE
  deriving DecidableEq

/-- Where the killer is. -/
inductive KPc where
  | ready   -- not yet stored Dead
  | marked  -- stored Dead; spinning on `core_still_using`
  | read1   -- its first load did not name the target
  | freed   -- its second load did not either: the stack and page tables are freed
  deriving DecidableEq

/-- Four choices the code makes; `Code.kernel` is the code. -/
structure Code where
  /-- `core_release_current` stores CORE_LEAVING before CORE_CURRENT. -/
  leavingFirst : Bool
  /-- `core_still_using` loads CORE_CURRENT before CORE_LEAVING (Rust's `||` is left to right). -/
  curFirst     : Bool
  /-- An abort claims leaving `prev` (`core_abort_claim`, backlog/90 D7); before D7 it claimed whatever
  CORE_CURRENT held, which after the publish is `next`. -/
  abortPrev    : Bool
  /-- The switching core re-reads `next`'s state after publishing CORE_CURRENT. -/
  recheck      : Bool

def Code.kernel : Code := ⟨true, true, true, true⟩

structure H where
  stP    : TS
  stN    : TS
  cur    : Option Tk   -- CORE_CURRENT of the switching core (`none` is IDLE)
  lv     : Option Tk   -- its CORE_LEAVING
  cpc    : CPc
  kpc    : KPc
  victim : Tk

def H.st (h : H) : Tk → TS
  | .p => h.stP
  | .n => h.stN

/-- The killer's store of Dead. -/
def H.mark (h : H) : Tk → H
  | .p => { h with stP := .dead, kpc := .marked }
  | .n => { h with stN := .dead, kpc := .marked }

/-- The killer's first and second loads, in the order `Code.curFirst` says. -/
def H.load1 (k : Code) (h : H) : Option Tk := if k.curFirst then h.cur else h.lv
def H.load2 (k : Code) (h : H) : Option Tk := if k.curFirst then h.lv else h.cur

/-- The core is on `p`, running, about to claim the Ready `n`; the killer is about to kill `v`. -/
def H.init (v : Tk) : H := ⟨.running, .ready, some .p, none, .onP, .ready, v⟩

/-- The states in which the switching core is executing on `p`'s stack or through `p`'s page tables. -/
def usesP : CPc → Bool
  | .onP | .claimed | .half | .published | .switching | .abortP | .abortN | .abort1P | .abort1N | .abort2
  | .toSched => true
  | _ => false

/-- The same for `n`. -/
def usesN : CPc → Bool
  | .switching | .onN | .settled => true
  | _ => false

def uses (c : CPc) : Tk → Bool
  | .p => usesP c
  | .n => usesN c

inductive Step (k : Code) : H → H → Prop
  | cas {h : H} (hc : h.cpc = .onP) (hr : h.stN = .ready) : Step k h { h with stN := .running, cpc := .claimed }
  | casFail {h : H} (hc : h.cpc = .onP) (hr : h.stN ≠ .ready) : Step k h { h with cpc := .abortP }
  | rel1 {h : H} (hk : k.leavingFirst = true) (hc : h.cpc = .claimed) :
      Step k h { h with lv := some .p, cpc := .half }
  | rel1' {h : H} (hk : k.leavingFirst = false) (hc : h.cpc = .claimed) :
      Step k h { h with cur := some .n, cpc := .half }
  | rel2 {h : H} (hk : k.leavingFirst = true) (hc : h.cpc = .half) :
      Step k h { h with cur := some .n, cpc := .published }
  | rel2' {h : H} (hk : k.leavingFirst = false) (hc : h.cpc = .half) :
      Step k h { h with lv := some .p, cpc := .published }
  | pass {h : H} (hc : h.cpc = .published) (hr : h.stN = .running) : Step k h { h with cpc := .switching }
  | pass' {h : H} (hk : k.recheck = false) (hc : h.cpc = .published) : Step k h { h with cpc := .switching }
  | fail {h : H} (hk : k.recheck = true) (hc : h.cpc = .published) (hr : h.stN ≠ .running) :
      Step k h { h with cpc := .abortN }
  | enter {h : H} (hc : h.cpc = .switching) : Step k h { h with cpc := .onN }
  | settle {h : H} (hc : h.cpc = .onN) : Step k h { h with lv := none, cpc := .settled }
  | abortP {h : H} (hk : k.abortPrev = true) (hc : h.cpc = .abortP) :
      Step k h { h with lv := some .p, cpc := .abort1P }
  | abortN {h : H} (hk : k.abortPrev = true) (hc : h.cpc = .abortN) :
      Step k h { h with lv := some .p, cpc := .abort1N }
  | abortP' {h : H} (hk : k.abortPrev = false) (hc : h.cpc = .abortP) :
      Step k h { h with lv := h.cur, cpc := .abort1P }
  | abortN' {h : H} (hk : k.abortPrev = false) (hc : h.cpc = .abortN) :
      Step k h { h with lv := h.cur, cpc := .abort1N }
  | abort2 {h : H} (hc : h.cpc = .abort1P ∨ h.cpc = .abort1N) : Step k h { h with cur := none, cpc := .abort2 }
  | leave {h : H} (hc : h.cpc = .abort2) : Step k h { h with cpc := .toSched }
  | land {h : H} (hc : h.cpc = .toSched) : Step k h { h with cpc := .inSched }
  | clear {h : H} (hc : h.cpc = .inSched) : Step k h { h with lv := none, cpc := .cleared }
  /-- Another kill of `n`, or a claim given back: `n` is no longer Running or Ready. -/
  | other {h : H} : Step k h { h with stN := .dead }
  | mark {h : H} (hk : h.kpc = .ready) (hd : h.st h.victim ≠ .dead) : Step k h (h.mark h.victim)
  | load1 {h : H} (hk : h.kpc = .marked) (hl : h.load1 k ≠ some h.victim) : Step k h { h with kpc := .read1 }
  | load2 {h : H} (hk : h.kpc = .read1) (hl : h.load2 k ≠ some h.victim) : Step k h { h with kpc := .freed }
  | retry {h : H} (hk : h.kpc = .read1) (hl : h.load2 k = some h.victim) : Step k h { h with kpc := .marked }

inductive HStar (k : Code) : H → H → Prop
  | refl (h : H) : HStar k h h
  | tail {a b c : H} : HStar k a b → Step k b c → HStar k a c

/-- The property: once the killer has freed the task, the switching core is not on it - and since every state
after `freed` is reachable too, it never gets onto it again. -/
def Safe (h : H) : Prop := h.kpc = .freed → uses h.cpc h.victim = false

instance (h : H) : Decidable (Safe h) := inferInstanceAs (Decidable (_ → _))

end MISCIS.Handshake
