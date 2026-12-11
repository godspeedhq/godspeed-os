/-
  Tests/JoinReply.lean: the joined kernel with its reply side is not empty, and its capability gate on a reply
  rules something out.

  1. The join tests' boot run (supervisor, then a child) is a run of this kernel too, with the reply side's
     endpoints registered beside IPC's and agreeing with it.
  2. The supervisor CALLS the child through the SEND capability the spawn gave it: a real step, after which the
     supervisor's mailbox awaits call 0 and the child holds its reply cap on the reply side.
  3. Nobody in that state holds SEND for the supervisor's mailbox, so no step can put a reply in its place: the
     reply side's cap alone does not let a task answer. The kernel's reply cap IS such a capability, moved to the
     child with the request; the capability model's transfer of it is not built into these runs, which is why
     the child cannot answer here (docs/limitations.md item 19).
-/
import Tests.Join
import MISCIS.Proofs.JoinReplyAwait

namespace MISCIS.Tests.JoinReply
open MISCIS MISCIS.Tests MISCIS.Tests.Join Rights

def r1 : Rt := Rt.init.spawnAt T0 100
def r2 : Rt := r1.spawnAt T1 101

def q1 : Sys3 := ⟨j1, r1⟩
def q2 : Sys3 := ⟨j2, r2⟩

theorem lifeStar_i1 : LifeStar Ipc.init i1 :=
  LifeStar.tail (LifeStar.tail (LifeStar.refl _) (LifeStep.spawnTask (t := T0) (by decide)))
    (LifeStep.register (e := 100) (g := MISCIS.init.counter) (by decide))

theorem lifeStar_i2 : LifeStar i1 i2 :=
  LifeStar.tail (LifeStar.tail (LifeStar.refl _) (LifeStep.spawnTask (t := T1) (by decide)))
    (LifeStep.register (e := 101) (g := st1.counter) (by decide))

theorem live_q1 : r1.live = i1.live := by
  funext x; simp only [r1, Rt.spawnAt, i1, Ipc.regAt, Ipc.spawnAt, Rt.init, Ipc.init]

theorem live_q2 : r2.live = i2.live := by
  funext x; simp only [r2, r1, Rt.spawnAt, i2, i1, Ipc.regAt, Ipc.spawnAt, Rt.init, Ipc.init]

theorem noaw0 : ∀ t, awaitingSet Ipc.init t = none := fun _ => rfl
theorem noaw1 : ∀ t, awaitingSet i1 t = none := by
  intro t; by_cases ht : t = T0 <;> simp [awaitingSet, i1, Ipc.regAt, Ipc.spawnAt, Ipc.init, upd, ht]
theorem nort0 : ∀ t, Rt.init.await t = none := fun _ => rfl
theorem nort1 : ∀ t, r1.await t = none := fun _ => rfl

theorem reach_q1 : Sys3Reachable q1 :=
  Sys3Star.tail (Sys3Star.refl _)
    (Sys3Step.life (s := Sys3.init) step1 lifeStar_i1 (join_coupled reach_j1)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (t := T0) (e := 100) (by decide) (by decide))) live_q1
      (awFrame_quiet noaw0 nort0))

theorem reach_q2 : Sys3Reachable q2 :=
  Sys3Star.tail reach_q1
    (Sys3Step.life (s := q1) step2 lifeStar_i2 (join_coupled reach_j2)
      (RtLifeStar.tail (RtLifeStar.refl _) (RtLife.spawn (s := r1) (t := T1) (e := 101) (by decide) (by decide)))
      live_q2 (awFrame_quiet noaw1 nort1))

/-! ## 2. The supervisor calls the child -/

def q3 : Sys3 :=
  ⟨⟨st2, { i2 with q := upd i2.q 101 (i2.q 101 ++ [7]),
                   run := upd (fun x => wakeRecv 101 (i2.run x)) T0 (.awaiting 101) }⟩,
   r2.callAt T0 T1 100 101⟩

theorem reach_q3 : Sys3Reachable q3 :=
  Sys3Star.tail reach_q2
    (Sys3Step.call (s := q2) (t := T0) (u := T1) (mb := 100) (e := 101) (m := 7) (k := S2) (cp := toChild)
      sup_send_valid rfl ⟨by decide, by decide⟩ (by decide) (by decide) (by decide) (by decide)
      (by decide) (by decide) (by decide) (by decide) (by decide))

/-- The call is awaited on the supervisor's mailbox, and the child holds its reply cap. -/
theorem call_awaited : q3.r.await T0 = some 0 ∧ q3.r.awaited 100 = some 0 ∧ q3.r.cap 0 = some T1 := by decide

/-! ## 3. No reply lands without the capability -/

/-- From that reachable state no step puts a reply in the supervisor's place: every way to do it needs a SEND
capability for endpoint 100, and nobody holds one. -/
theorem no_land_without_cap (s' : Sys3) (h : Sys3Step q3 s') {m : RMsg} (hnew : s'.r.place 100 = some m) : False := by
  have hold : q3.r.place 100 ≠ some m := by
    show (r2.callAt T0 T1 100 101).place 100 ≠ some m
    simp [Rt.callAt]
  obtain ⟨u, k, cp, hv, he⟩ := j3_land_needs_send_cap h hnew hold
  exact no_send_cap_100 hv he

/-- And the joined kernel's two reply guarantees are about states it reaches. -/
example : q3.r.live = q3.k.i.live := j3_live_agree reach_q3

end MISCIS.Tests.JoinReply
