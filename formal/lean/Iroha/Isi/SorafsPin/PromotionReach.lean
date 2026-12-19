import Iroha.Isi.SorafsPin.PromotionInvariant

/-!
# Final-promotion authority over every reachable state
-/

namespace Iroha.Isi.SorafsPin.Promotion
open _root_.Iroha.Isi.SorafsPin.Control

theorem reserve_planned {env : OpEnv} {s : State} {a : AccountId} {d rq : Nat} {r : Row}
    {q : ReserveReq} {o : Op} (h : reserve env s a d rq r q = some (some o)) :
    Planned s d o ∧ o.intent = q.intent ∧ o.reserved.by_ = a ∧ s.ctx.nowMs < o.reservation.expires ∧
    o.reservation.expires ≤ s.ctx.nowMs + reservationMs := by
  unfold reserve at h
  split at h
  · rename_i x og e hx hs hc
    split at h
    · cases h
    · split at h
      · split at h
        · cases h
        · cases h
      · rename_i hslot
        simp only [Option.map_eq_some_iff, Option.some.injEq] at h
        obtain ⟨y, hy, rfl⟩ := h
        unfold reserveNew at hy
        dsimp only at hy
        split at hy
        · rename_i hg
          cases hy
          have hby : x.by_ = a := by
            unfold opExec at hx
            split at hx
            · exact (execution_facts hx).2.2.1
            · simp only [Option.bind_eq_some_iff] at hx
              obtain ⟨_, _, hx⟩ := hx
              exact (execution_facts hx).2.2.1
          refine ⟨.fresh rfl hslot hg.1 rfl rfl hg.2.2.1, rfl, hby, hg.2.2.2.2.2.2.1, ?_⟩
          simp only [reserveOp, expiry]
          omega
        · cases hy
  · cases h

theorem complete_planned {env : OpEnv} {s : State} {a : AccountId} {d rq : Nat} {r : Row}
    {q : CompleteReq} {o : Op} (h : complete env s a d rq r q = some (some o)) :
    Planned s d o ∧ o.intent = q.intent ∧ o.outcome = .completed q.completed ∧
    (s.heads d).active = some q.intent.id ∧ o.reserved.by_ = a ∧ o.reserved.height < o.exec.height ∧
    o.exec.at_ < o.reservation.expires := by
  unfold complete at h
  split at h
  · rename_i x og hd old hx hs hsl
    split at h
    · cases h
    · split at h
      · cases h
      · split at h
        · rename_i hn
          simp only [Option.some.injEq] at h
          subst h
          simp only [completeNow, Bool.and_eq_true, decide_eq_true_eq] at hn
          obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, h6⟩, h7⟩, h8⟩, h9⟩, h10⟩, h11⟩, h12⟩, h13⟩, h14⟩, h15⟩, h16⟩ := hn
          refine ⟨.close old ?_ h3 ?_ rfl (by simp [completeOp]) ?_, h4, rfl, h2, h7, h9, ?_⟩
          · show s.slots d old.intent.id = _
            rw [h4, hsl, h1]
          · show _ = some old.intent.id
            rw [h4]; exact h2
          · intro c hc
            simp only [completeOp, Outcome.completed.injEq] at hc
            subst hc
            exact ⟨h11.symm, h12⟩
          · show x.at_ < old.reservation.expires
            rw [h6]; exact h10
        · cases h
  · cases h

theorem expire_planned {s : State} {a : AccountId} {d rq id : Nat} {res : Reservation} {o : Op}
    (ok : OpsOk s d) (h : expire s a d rq id res = some (some o)) :
    Planned s d o ∧ o.intent.id = id ∧ o.outcome = .expired ∧ o.reservation.expires ≤ o.exec.at_ := by
  unfold expire at h
  split at h
  · rename_i x hd old hx hsl
    split at h
    · cases h
    · split at h
      · rename_i hg
        simp only [Option.some.injEq] at h
        subst h
        have hid := (ok.slot id hd old hsl).1
        refine ⟨.close old ?_ hg.2.2.1 ?_ rfl (by simp [closeOp]) (by intro c hc; simp [closeOp] at hc), hid, rfl, ?_⟩
        · show s.slots d old.intent.id = _
          rw [hid, hsl, hg.1]
        · show _ = some old.intent.id
          rw [hid]; exact hg.2.1
        · show old.reservation.expires ≤ x.at_
          rw [hg.2.2.2.1]; exact hg.2.2.2.2.1
      · cases h
  · cases h

theorem invalidate_planned {s : State} {a : AccountId} {d rq : Nat} {o : Op} (ok : OpsOk s d)
    (h : invalidate s a d rq = some (some o)) :
    Planned s d o ∧ o.outcome = .invalidated ∧ (s.heads d).active = some o.intent.id := by
  unfold invalidate at h
  split at h
  · cases h
  · rename_i id hact
    split at h
    · cases h
    · rename_i hd old hsl
      split at h
      · rename_i hg
        simp only [Option.map_eq_some_iff, Option.some.injEq] at h
        obtain ⟨x, _, rfl⟩ := h
        have hid := (ok.slot id hd old hsl).1
        refine ⟨.close old ?_ hg.2.1 ?_ rfl (by simp [closeOp]) (by intro c hc; simp [closeOp] at hc), rfl, ?_⟩
        · show s.slots d old.intent.id = _
          rw [hid, hsl, hg.1]
        · show _ = some old.intent.id
          rw [hid]; exact hact
        · show _ = some old.intent.id
          rw [hid]; exact hact
      · cases h

theorem Operate.preserves {env act a q} {w w' : World State}
    (h : (Operate.exec env act a q).run w = .ok ((), w')) (ok : ∀ d, OpsOk w.fam d) :
    ∀ d, OpsOk w'.fam d := by
  obtain ⟨r, o, g, rfl⟩ := (Operate.exec_ok_iff ..).1 h
  have hplan : ∀ x, o = some x → Planned w.fam q.deployment x := by
    intro x hx
    have hp := g.planned
    rw [hx] at hp
    cases act with
    | reserve y => exact (reserve_planned hp).1
    | complete y => exact (complete_planned hp).1
    | expire id res => exact (expire_planned (ok _) hp).1
  let t : State := { w.fam with origin := if act.takesOrigin then none else w.fam.origin }
  exact staged_ok env (s := t) (fun d => OpsOk.congr (s := w.fam) (t := t) rfl rfl rfl (ok d))
    (fun x hx => Planned.congr (s := w.fam) (t := t) rfl rfl (hplan x hx))

theorem Control.preserves {env act a q} {w w' : World State}
    (h : (Control.exec env act a q).run w = .ok ((), w')) (ok : ∀ d, OpsOk w.fam d) :
    ∀ d, OpsOk w'.fam d := by
  obtain ⟨_, _, _, x, hx, rfl⟩ := (Control.exec_ok_iff ..).1 h
  have hplan : ∀ y, x.2 = some y → Planned w.fam q.deployment y := by
    intro y hy
    unfold control at hx
    split at hx
    · cases hx
    · simp only [Option.map_eq_some_iff] at hx
      obtain ⟨o, ho, rfl⟩ := hx
      dsimp only at hy
      rw [hy] at ho
      exact (invalidate_planned (ok _) ho).1
  let t : State := { w.fam with receipt := w.fam.receipt.put q.deployment x.1 act }
  exact staged_ok env (s := t) (fun d => OpsOk.congr (s := w.fam) (t := t) rfl rfl rfl (ok d))
    (fun y hy => Planned.congr (s := w.fam) (t := t) rfl rfl (hplan y hy))

/-- After any control change no reservation is live. -/
theorem Control.quiesces {env act a q} {w w' : World State}
    (h : (Control.exec env act a q).run w = .ok ((), w')) (ok : ∀ d, OpsOk w.fam d) :
    (w'.fam.heads q.deployment).active = none := by
  obtain ⟨_, _, _, x, hx, rfl⟩ := (Control.exec_ok_iff ..).1 h
  unfold control at hx
  split at hx
  · cases hx
  · simp only [Option.map_eq_some_iff] at hx
    obtain ⟨o, ho, rfl⟩ := hx
    cases o with
    | none =>
      simp only [Control.after, staged]
      unfold invalidate at ho
      split at ho
      · assumption
      · split at ho
        · cases ho
        · split at ho
          · simp at ho
          · cases ho
    | some o =>
      have := (invalidate_planned (ok _) ho).2.1
      simp [Control.after, staged, this, closedHead]

inductive Step (env : OpEnv) : World State → World State → Prop
  | control {act a q w w'} (h : (Control.exec env act a q).run w = .ok ((), w')) : Step env w w'
  | operate {act a q w w'} (h : (Operate.exec env act a q).run w = .ok ((), w')) : Step env w w'
  | check {c a q w w'} (h : (Check.exec env c a q).run w = .ok ((), w')) : Step env w w'
  /-- The next block or entry, and the account-custody family. -/
  | other {w w' : World State} (h1 : w'.fam.heads = w.fam.heads) (h2 : w'.fam.ops = w.fam.ops)
      (h3 : w'.fam.slots = w.fam.slots) : Step env w w'

theorem Step.preserves {env} {w w' : World State} (h : Step env w w') (ok : ∀ d, OpsOk w.fam d) :
    ∀ d, OpsOk w'.fam d := by
  cases h with
  | control h => exact Control.preserves h ok
  | operate h => exact Operate.preserves h ok
  | check h => rw [Check.readonly h]; exact ok
  | other h1 h2 h3 => exact fun d => (ok d).congr h1 h2 h3

inductive Reachable (env : OpEnv) (init : World State) : World State → Prop
  | refl : Reachable env init init
  | step {w w'} : Reachable env init w → Step env w w' → Reachable env init w'

/-- Exclusivity, fences, permanent identities, audit and capacity hold in every reachable state. -/
theorem Reachable.ok {env} {init w : World State} (hi : ∀ d, OpsOk init.fam d)
    (h : Reachable env init w) : ∀ d, OpsOk w.fam d := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- An empty journal satisfies the invariant. -/
theorem OpsOk.empty {s : State} {d : Nat} (h1 : s.heads d = {}) (h2 : ∀ n, s.ops d n = none)
    (h3 : ∀ n, s.slots d n = none) : OpsOk s d := by
  refine ⟨by simp [h1], by simp [h1, maxOperations], by simp [h1, live], by simp [h1, live],
    by simp [h1], by simp [h1], fun id h o ho => by simp [h3] at ho, fun n _ => h2 n⟩

end Iroha.Isi.SorafsPin.Promotion
