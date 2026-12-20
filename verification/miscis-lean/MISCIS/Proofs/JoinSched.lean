/-
  MISCIS/Proofs/JoinSched.lean - scheduling's guarantees, of the joined kernel.

  1. `j5_sys4_reachable`, `j5_sch_reachable`, `j5_fixed` - every reachable state projects onto the joined kernel
     with its reply side and interrupt table, and onto the scheduler model with the D37 change: so every joined,
     reply and interrupt theorem holds of it, and so do SCH-L1 to SCH-L4 (`runs_on_pinned`, `one_core`,
     `reserve_inherits_nothing`).
  2. `j5_dead_agree` - IPC and the scheduler agree, in every reachable state, on which tasks are dead.
  3. `j5_syscall_not_dead` - a task IPC lets make a system call (it is ready) is not dead to the scheduler.
-/
import MISCIS.JoinSched
import MISCIS.Proofs.JoinIrq
import MISCIS.Proofs.Sched

namespace MISCIS

theorem schLife_step {a b : Sch} (h : SchLife a b) : SchStep a b := by
  cases h with
  | reserve c hv => exact SchStep.reserve c hv
  | commit hv hf => exact SchStep.commit hv hf
  | abort hv hf => exact SchStep.abort hv hf
  | kill hv hnd hf => exact SchStep.kill hv hnd hf
  | tidy hv hd hf => exact SchStep.tidy hv hd hf
  | leave hcur hd => exact SchStep.leave hcur hd
  | release hv hd hf ht hgone => exact SchStep.release hv hd hf ht hgone

theorem schOwn_step {a b : Sch} (h : SchOwn a b) : SchStep a b := by
  cases h with
  | pick hv hr hc hfree => exact SchStep.pick hv hr hc hfree
  | preempt hcur hr => exact SchStep.preempt hcur hr
  | block hcur hr => exact SchStep.block hcur hr
  | wake hv hb => exact SchStep.wake hv hb
  | own hcur d b a r => exact SchStep.own hcur d b a r
  | deliver hv => exact SchStep.deliver hv

theorem schStar_trans {a b c : Sch} (h1 : SchStar a b) (h2 : SchStar b c) : SchStar a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact SchStar.tail ih hs

theorem schLifeStar_star {a b : Sch} (h : SchLifeStar a b) : SchStar a b := by
  induction h with
  | refl => exact SchStar.refl _
  | tail _ hs ih => exact SchStar.tail ih (schLife_step hs)

theorem sys4Star_trans {a b c : Sys4} (h1 : Sys4Star a b) (h2 : Sys4Star b c) : Sys4Star a c := by
  induction h2 with
  | refl => exact h1
  | tail _ hs ih => exact Sys4Star.tail ih hs

theorem sys5Step_proj {s s' : Sys5} (h : Sys5Step s s') : Sys4Star s.k4 s'.k4 ∧ SchStar s.h s'.h := by
  cases h with
  | quiet h hd => exact ⟨Sys4Star.tail (Sys4Star.refl _) h, SchStar.refl _⟩
  | life h hs ha => exact ⟨Sys4Star.tail (Sys4Star.refl _) h, schLifeStar_star hs⟩
  | sched hs => exact ⟨Sys4Star.refl _, SchStar.tail (SchStar.refl _) (schOwn_step hs)⟩

theorem sys5Star_proj {a b : Sys5} (h : Sys5Star a b) : Sys4Star a.k4 b.k4 ∧ SchStar a.h b.h := by
  induction h with
  | refl => exact ⟨Sys4Star.refl _, SchStar.refl _⟩
  | tail _ hs ih =>
    obtain ⟨h1, h2⟩ := sys5Step_proj hs
    exact ⟨sys4Star_trans ih.1 h1, schStar_trans ih.2 h2⟩

theorem j5_sys4_reachable {s : Sys5} (h : Sys5Reachable s) : Sys4Reachable s.k4 := (sys5Star_proj h).1

theorem j5_sch_reachable {s : Sys5} (h : Sys5Reachable s) : SchReachable s.h := ⟨true, (sys5Star_proj h).2⟩

theorem schStar_fixed {a b : Sch} (h : SchStar a b) : b.fixed = a.fixed := by
  induction h with
  | refl => rfl
  | tail _ hs ih => rw [fixed_const hs, ih]

/-- The joined kernel is the kernel with the D37 change. -/
theorem j5_fixed {s : Sys5} (h : Sys5Reachable s) : s.h.fixed = true := schStar_fixed (sys5Star_proj h).2

/-! ## IPC and the scheduler agree on who is dead -/

theorem schOwn_dead {a b : Sch} (h : SchOwn a b) (t : TaskId) : b.st t = .dead ↔ a.st t = .dead := by
  cases h with
  | @pick c x hv hr hc hfree =>
    dsimp only; by_cases hx : t = x
    · subst hx; simp [hr]
    · rw [upd_other _ _ hx]
  | @preempt c x hcur hr =>
    dsimp only; by_cases hx : t = x
    · subst hx; simp [hr]
    · rw [upd_other _ _ hx]
  | @block c x hcur hr =>
    dsimp only; by_cases hx : t = x
    · subst hx; simp [hr]
    · rw [upd_other _ _ hx]
  | @wake x hv hb =>
    dsimp only; by_cases hx : t = x
    · subst hx; simp [hb]
    · rw [upd_other _ _ hx]
  | own => exact Iff.rfl
  | deliver => exact Iff.rfl

theorem deadAgree_init : DeadAgree Sys5.init.k4.k3.k.i Sys5.init.h := by
  intro t; simp [Sys5.init, Sys4.init, Sys3.init, Sys.init, Ipc.init, Sch.boot]

theorem deadAgree_step {s s' : Sys5} (hI : DeadAgree s.k4.k3.k.i s.h) (h : Sys5Step s s') :
    DeadAgree s'.k4.k3.k.i s'.h := by
  cases h with
  | @quiet k4' h hd =>
    intro t
    have := congrFun hd t
    simp only [deadSet, decide_eq_decide] at this
    exact this.trans (hI t)
  | life h hs ha => exact ha
  | sched hs => intro t; exact (hI t).trans (schOwn_dead hs t).symm

theorem j5_dead_agree {s : Sys5} (h : Sys5Reachable s) : DeadAgree s.k4.k3.k.i s.h := by
  suffices ∀ {a b : Sys5}, Sys5Star a b → DeadAgree a.k4.k3.k.i a.h → DeadAgree b.k4.k3.k.i b.h from
    this h deadAgree_init
  intro a b hs ha
  induction hs with
  | refl => exact ha
  | tail _ hst ih => exact deadAgree_step ih hst

/-- A task IPC lets make a system call - it is ready - is not dead to the scheduler. -/
theorem j5_syscall_not_dead {s : Sys5} (h : Sys5Reachable s) {t : TaskId} (hr : s.k4.k3.k.i.run t = .ready) :
    s.h.st t ≠ .dead := by
  intro hd
  have := ((j5_dead_agree h) t).mpr hd
  rw [hr] at this; cases this

end MISCIS
