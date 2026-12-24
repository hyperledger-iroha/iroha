import Iroha.Isi.Governance.SccpVoid

/-! The void instruction, and the message register over every value-moving SCCP instruction. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

namespace Void

/-- Exact effect: the proven range, then the destination freeze; something must have changed. -/
def Done (e : Env P) (c : Limits) (n r proof : Nat) (w w' : World (State P)) : Prop :=
  ∃ d frozen first count msg b m, w.fam.event n proof = some (.void d frozen first count msg) ∧
    Voided e c n r msg (nonces first count) c.budget { w with fam := learn n proof w.fam } m b ∧
    let f := frozen && freezes m.fam n r
    (b || f) = true ∧ w' = if f then { m with fam := freeze n r m.fam } else m

theorem body_ok (e : Env P) (c : Limits) (n r proof : Nat) (w w' : World (State P)) :
    (body e c n r proof).run w = .ok ((), w') ↔
      (∀ g ∈ checks c n r proof w, g.1 = true) ∧ Done e c n r proof w w' := by
  unfold body Done
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, modifyFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, rfl, h⟩
    refine ⟨hc, ?_⟩
    split at h
    · rename_i d frozen first count msg he
      simp only [bind_ok_iff, view_ok_iff, require_ok_iff, ite_ok_iff, modifyFam_ok_iff, pure_ok_iff,
        loop_ok] at h
      obtain ⟨b, m, hl, _, _, ⟨rfl, rfl⟩, _, _, ⟨hb, rfl⟩, ⟨hf, rfl⟩ | ⟨hf, _, rfl⟩⟩ := h
      · exact ⟨d, frozen, first, count, msg, b, _, he, hl, hb, by rw [if_pos hf]⟩
      · exact ⟨d, frozen, first, count, msg, b, _, he, hl, hb, by rw [if_neg hf]⟩
    · simp only [fail_ok_iff] at h
  · rintro ⟨hc, d, frozen, first, count, msg, b, m, he, hl, hb, rfl⟩
    refine ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, rfl, ?_⟩
    rw [he]
    simp only [bind_ok_iff, view_ok_iff, require_ok_iff, ite_ok_iff, modifyFam_ok_iff, pure_ok_iff,
      loop_ok]
    refine ⟨b, m, hl, _, _, ⟨rfl, rfl⟩, (), _, ⟨hb, rfl⟩, ?_⟩
    by_cases hf : (frozen && freezes m.fam n r) = true
    · exact .inl ⟨hf, by rw [if_pos hf]⟩
    · exact .inr ⟨hf, trivial, by rw [if_neg hf]⟩

theorem ok_iff (e : Env P) (c : Limits) (n r proof : Nat) (w w' : World (State P)) :
    (exec e c n r proof).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧
      ((∀ g ∈ checks c n r proof w, g.1 = true) ∧ Done e c n r proof w w') ∧
      balanced e w.ledger w.fam w'.ledger w'.fam = true := by
  unfold exec; rw [guarded_ok, body_ok]

theorem within (e : Env P) (c : Limits) (n r proof : Nat) : (exec e c n r proof).Within effectsOf := by
  refine guarded_within ?_
  unfold body
  effects [checkAll_within, loop_within e c n r _ _ _]

/-- Only a verified void event of the revision's own deployment voids anything. -/
theorem proof_required {e : Env P} {c n r proof w w'} (h : (exec e c n r proof).run w = .ok ((), w')) :
    ∃ x d frozen first count msg, rev w.fam n r = some x ∧ x.activation ≠ .staged ∧ d = x.deployment ∧
      w.fam.event n proof = some (.void d frozen first count msg) := by
  obtain ⟨_, ⟨hc, d, frozen, first, count, msg, b, m, he, _⟩, _⟩ := (ok_iff ..).1 h
  have h₁ := hc ((rev w.fam n r).any (fun x => x.activation != .staged), .policy) (by simp [checks])
  have h₂ := hc (eventOk c n (((rev w.fam n r).map Rev.deployment).getD 0) (w.fam.event n proof),
    .verification) (by simp [checks])
  obtain ⟨x, hx, ha⟩ := (Option.any_eq_true ..).1 h₁
  simp only [eventOk, he, hx, Option.map_some, Option.getD_some, Bool.and_eq_true, beq_iff_eq] at h₂
  exact ⟨x, d, frozen, first, count, msg, hx, by simpa using ha, h₂.1.1, he⟩

/-- A void never touches a proven inbound message, and moves every outbound message only forward:
recorded, voided, then refunded or stranded. -/
theorem forward {e : Env P} {c n r proof w w'} (h : (exec e c n r proof).run w = .ok ((), w')) :
    w'.fam.inbound = w.fam.inbound ∧ ∀ j o, w.fam.outbound j = some o →
      ∃ o', w'.fam.outbound j = some o' ∧ outRank o.status ≤ outRank o'.status ∧
        o'.amount = o.amount ∧ o'.nonce = o.nonce := by
  obtain ⟨_, ⟨_, d, frozen, first, count, msg, b, m, _, hv, _, rfl⟩, _⟩ := (ok_iff ..).1 h
  obtain ⟨hi, ho⟩ := voided_forward hv
  have hi : m.fam.inbound = w.fam.inbound := hi
  split
  · refine ⟨?_, fun j o hj => ?_⟩
    · simp only [freeze, setRev_inbound, hi]
    · simp only [freeze, setRev_outbound]; exact ho j o hj
  · exact ⟨hi, ho⟩

/-- Even when refunds and a route freeze succeed, a changed observation must
belong to the installed, unfrozen verifier active at the executing height. -/
theorem progress_stamp {e : Env P} {c n r proof w w'} (h : (exec e c n r proof).run w = .ok ((), w')) :
    w'.fam.frozenAt (n, r) = w.fam.frozenAt (n, r) ∨
      (w.fam.client n).progressRevision w.fam.height = some (w'.fam.frozenAt (n, r)) := by
  obtain ⟨_, ⟨_, _, _, _, _, _, _, m, _, hv, _, rfl⟩, _⟩ := (ok_iff ..).1 h
  have cut := voided_progress hv
  change progress n r m.fam = progress n r w.fam at cut
  simp only [progress, Prod.mk.injEq] at cut
  obtain ⟨hc, ht, hs⟩ := cut
  split
  · simp only [freeze_stamp, hc, ht, hs]
    cases he : (w.fam.client n).progressRevision w.fam.height with
    | none => simp
    | some v =>
      simp only [Option.getD_some, Option.some.injEq]
      omega
  · exact Or.inl hs

theorem solvent {e : Env P} {c n r proof w w'} (h : (exec e c n r proof).run w = .ok ((), w'))
    (hs : Solvent e w) : Solvent e w' := guarded_solvent h hs

theorem conserved {e : Env P} {c n r proof w w'} (h : (exec e c n r proof).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within e c n r proof).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::sccp::SubmitSccpOutboundVoidV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    SubmitSccpOutboundVoidV1 => |instruction, authority, state| voids::execute_submit_void(&instruction, authority, state),", "crates/iroha_core/src/smartcontracts/isi/sccp/voids.rs::pub fn execute_submit_void(", "crates/iroha_core/src/smartcontracts/isi/sccp/voids.rs::pub fn apply_void(", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub(super) fn progress_revision(", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::fn profile_pending(", "crates/iroha_core/src/smartcontracts/isi/sccp/voids.rs::pub fn check_void_range(", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::pub(super) fn refund(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/recipients.rs::pub fn classify_refund_sender(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/recipients.rs::pub fn ensure_refund_sender_registered(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/registry.rs::pub fn apply_frozen_void("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [proof_required]
  conservation := [conserved, solvent]
  invariant := [forward, progress_stamp, solvent]

end Void

/-! ## Reachability -/

inductive Step (e : Env P) : World (State P) → World (State P) → Prop
  | record {a n r q x} : (Record.exec e a n r q x).run w = .ok ((), w') → Step e w w'
  | inbound {v a n r b p} : (SubmitInbound.exec e v a n r b p).run w = .ok ((), w') → Step e w w'
  | settle {v a t} : (Settle.exec e v a t).run w = .ok ((), w') → Step e w w'
  | void {c n r p} : (Void.exec e c n r p).run w = .ok ((), w') → Step e w w'
  /-- Anything else that leaves escrow balances and route positions alone. -/
  | other : (∀ n t, w'.fam.routes.get n = some t → ∃ t', w.fam.routes.get n = some t' ∧ t'.escrow = t.escrow ∧
      backing t' = backing t ∧ w'.ledger.amount (escrowKey e n t) = w.ledger.amount (escrowKey e n t)) → Step e w w'

inductive Reachable (e : Env P) (start : World (State P)) : World (State P) → Prop
  | start : Reachable e start start
  | step : Reachable e start w → Step e w w' → Reachable e start w'

theorem step_solvent {e : Env P} {w w' : World (State P)} (hs : Solvent e w) (h : Step e w w') : Solvent e w' := by
  cases h with
  | record h => exact guarded_solvent h hs
  | inbound h => exact guarded_solvent h hs
  | settle h => exact guarded_solvent h hs
  | void h => exact guarded_solvent h hs
  | other h =>
    intro n t ht
    obtain ⟨t', ht', he, hb, ha⟩ := h n t ht
    have := hs n t' ht'
    have hk : escrowKey e n t' = escrowKey e n t := by unfold escrowKey; rw [he]
    unfold covered at this ⊢
    rw [ha, ← hk, this, hb]

/-- In every reachable state each route's escrow equals its liabilities plus stranded amounts, so
released plus refunded never exceeds what was locked on the route. -/
theorem reachable_solvent {e : Env P} {start w : World (State P)} (hs : Solvent e start)
    (h : Reachable e start w) : Solvent e w := by
  induction h with
  | start => exact hs
  | step _ hst ih => exact step_solvent ih hst

end Iroha.Isi.Governance.Sccp
