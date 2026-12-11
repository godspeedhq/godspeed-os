/-
  MISCIS/Proofs/JoinIrq.lean - interrupt routing's guarantees, of the joined kernel.

  1. `j4_sys3_reachable`, `j4_irq_reachable` - every state the joined kernel with interrupts reaches projects onto
     the joined kernel with its reply side and onto the interrupt model, so every theorem about each holds of it:
     the capability and IPC theorems (through `j3_sys_reachable`), the reply guarantees, and INT-L1 to INT-L3.
  2. `j4_routes_live` - in every reachable state, a route names an endpoint IPC holds alive, or one whose task is
     dying and has not yet released it. So an interrupt is never routed to an endpoint whose task is gone.
  3. `j4_freed_id_unrouted` - INT-L3, in the joined kernel: an id about to go back to the free list is routed nowhere.
-/
import MISCIS.JoinIrq
import MISCIS.Proofs.JoinReply
import MISCIS.Proofs.Irq

namespace MISCIS

theorem irqLife_step {a b : Irq} (h : IrqLife a b) : IrqStep a b := by
  cases h with
  | alloc hs hf => exact IrqStep.alloc hs hf
  | kill hl => exact IrqStep.kill hl
  | release hd => exact IrqStep.release hd
  | freeId ho hg => exact IrqStep.freeId ho hg
  | reap hg hno => exact IrqStep.reap hg hno

theorem irqStar_trans {a b c : Irq} (h1 : IrqStar a b) (h2 : IrqStar b c) : IrqStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact IrqStar.tail ih hs

theorem irqLifeStar_star {a b : Irq} (h : IrqLifeStar a b) : IrqStar a b := by
  induction h with
  | refl => exact IrqStar.refl _
  | tail _ hs ih => exact IrqStar.tail ih (irqLife_step hs)

theorem sys3Star_trans {a b c : Sys3} (h1 : Sys3Star a b) (h2 : Sys3Star b c) : Sys3Star a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact Sys3Star.tail ih hs

/-- Waking a receiver never changes who awaits a reply. -/
theorem awaitingSet_wakeRecv (i : Ipc) (e : ResId) :
    awaitingSet { i with run := fun u => wakeRecv e (i.run u) } = awaitingSet i := by
  funext t
  simp only [awaitingSet, wakeRecv]
  by_cases h : i.run t = .receiving e
  · simp [h]
  · simp [h]

theorem sys4Step_proj {s s' : Sys4} (h : Sys4Step s s') : Sys3Star s.k3 s'.k3 ∧ IrqStar s.q s'.q := by
  cases h with
  | quiet h hl => exact ⟨Sys3Star.tail (Sys3Star.refl _) h, IrqStar.refl _⟩
  | life h hq hr => exact ⟨Sys3Star.tail (Sys3Star.refl _) h, irqLifeStar_star hq⟩
  | register ho hlt hle _ _ => exact ⟨Sys3Star.refl _, IrqStar.tail (IrqStar.refl _) (IrqStep.register ho hlt)⟩
  | deliver hr hl hroom =>
    exact ⟨Sys3Star.tail (Sys3Star.refl _)
             (Sys3Step.ipcOnly (SysStep.kernelSend hl (Nat.lt_of_lt_of_le hroom (Nat.div_le_self _ _))) rfl
               (awaitingSet_wakeRecv _ _)),
           IrqStar.tail (IrqStar.refl _) (IrqStep.deliver hr)⟩
  | miss hr _ => exact ⟨Sys3Star.refl _, IrqStar.tail (IrqStar.refl _) (IrqStep.deliver hr)⟩
  | unmask hr ho hlt => exact ⟨Sys3Star.refl _, IrqStar.tail (IrqStar.refl _) (IrqStep.unmask hr ho hlt)⟩

theorem sys4Star_proj {a b : Sys4} (h : Sys4Star a b) : Sys3Star a.k3 b.k3 ∧ IrqStar a.q b.q := by
  induction h with
  | refl => exact ⟨Sys3Star.refl _, IrqStar.refl _⟩
  | tail _ hs ih =>
    obtain ⟨h1, h2⟩ := sys4Step_proj hs
    exact ⟨sys3Star_trans ih.1 h1, irqStar_trans ih.2 h2⟩

theorem j4_sys3_reachable {s : Sys4} (h : Sys4Reachable s) : Sys3Reachable s.k3 := (sys4Star_proj h).1

theorem j4_irq_reachable {s : Sys4} (h : Sys4Reachable s) : IrqReachable s.q := (sys4Star_proj h).2

/-- Every theorem of the joined kernel holds here too: for one, the capability and IPC models' reachability. -/
theorem j4_sys_reachable {s : Sys4} (h : Sys4Reachable s) : SysReachable s.k3.k :=
  j3_sys_reachable (j4_sys3_reachable h)

/-! ## Routes stay on live endpoints -/

theorem routesLive_init : RoutesLive Sys4.init.k3.k.i Sys4.init.q := by
  intro v e h; simp [Sys4.init, Irq.boot] at h

theorem routesLive_step {s s' : Sys4} (hI : RoutesLive s.k3.k.i s.q) (h : Sys4Step s s') :
    RoutesLive s'.k3.k.i s'.q := by
  cases h with
  | quiet h hl => intro v e hv; dsimp only at hv ⊢; rw [hl]; exact hI v e hv
  | life h hq hr => exact hr
  | @register v e' t ho hlt hle _ _ =>
    intro x e hx; dsimp only at hx ⊢
    by_cases hxv : x = v
    · subst hxv; simp at hx; subst hx; exact Or.inl hle
    · rw [upd_other _ _ hxv] at hx; exact hI x e hx
  | deliver hr hl hroom => intro x e hx; exact hI x e hx
  | miss hr _ => intro x e hx; exact hI x e hx
  | unmask hr ho hlt => intro x e hx; exact hI x e hx

/-- An interrupt never takes the queue's second half: what `deliver` leaves is at most half full (and `miss`
queues nothing). Clients may fill the rest; the reserve is theirs. -/
theorem deliver_within_reserve {i : Ipc} {e : ResId} {m : Msg} (hroom : (i.q e).length < IRQ_NOTIFY_RESERVE) :
    ((upd i.q e (i.q e ++ [m])) e).length ≤ IRQ_NOTIFY_RESERVE := by
  simp [upd]; omega

theorem j4_routes_live {s : Sys4} (h : Sys4Reachable s) : RoutesLive s.k3.k.i s.q := by
  suffices ∀ {a b : Sys4}, Sys4Star a b → RoutesLive a.k3.k.i a.q → RoutesLive b.k3.k.i b.q from
    this h routesLive_init
  intro a b hs ha
  induction hs with
  | refl => exact ha
  | tail _ hst ih => exact routesLive_step ih hst

/-- INT-L3 in the joined kernel: an id the interrupt model is about to free is routed nowhere, so its next owner
cannot inherit an interrupt. -/
theorem j4_freed_id_unrouted {s : Sys4} (h : Sys4Reachable s) {q' : Irq} (hst : IrqStep s.q q') {e : ResId}
    {t : TaskId} (ho : s.q.owner e = some t) (hfree : q'.owner e = none) (v : Vec) : s.q.route v ≠ some e :=
  freed_id_unrouted (j4_irq_reachable h) hst ho hfree v

end MISCIS
