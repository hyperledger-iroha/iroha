import Iroha.Isi.Identity.ClaimInvariant

/-! Reachability, findings and catalog entries of the identifier family. -/

namespace Iroha.Isi.Identity
open Iroha.Isi.Nexus

/-- The rest of the node keeps the identity tables consistent and does not rewrite policies. -/
structure Env (w w' : W) : Prop where
  consistent : Consistent w'.fam
  policies : w'.fam.policies = w.fam.policies
  programs : w'.fam.programs = w.fam.programs

inductive Step (C : Crypto) (w w' : W) : Prop
  | registerProgram (a p) (h : (RegisterProgram.exec a p).run w = .ok ((), w'))
  | activateProgram (a i) (h : (ActivateProgram.exec a i).run w = .ok ((), w'))
  | deactivateProgram (a i) (h : (DeactivateProgram.exec a i).run w = .ok ((), w'))
  | registerPolicy (a p) (h : (RegisterPolicy.exec a p).run w = .ok ((), w'))
  | activatePolicy (a i) (h : (ActivatePolicy.exec a i).run w = .ok ((), w'))
  | claim (a b r) (h : (ClaimId.exec C a b r).run w = .ok ((), w'))
  | revoke (a p o) (h : (Revoke.exec a p o).run w = .ok ((), w'))
  | env (h : Env w w')

inductive Reachable (C : Crypto) (start : W) : W → Prop
  | start : Reachable C start start
  | step {w w'} : Reachable C start w → Step C w w' → Reachable C start w'

/-- Everything but the activity flag of a registered policy or program is fixed. -/
structure Keeps (w w' : W) : Prop where
  policies : ∀ i p, w.fam.policies.get i = some p →
    ∃ q, w'.fam.policies.get i = some q ∧ ∃ on, q = { p with active := on }
  programs : ∀ i p, w.fam.programs.get i = some p →
    ∃ q, w'.fam.programs.get i = some q ∧ ∃ on, q = { p with active := on }

theorem Keeps.same {w w' : W} (hp : w'.fam.policies = w.fam.policies)
    (hg : w'.fam.programs = w.fam.programs) : Keeps w w' :=
  ⟨fun _ p h => ⟨p, hp ▸ h, p.active, rfl⟩, fun _ p h => ⟨p, hg ▸ h, p.active, rfl⟩⟩

theorem Keeps.trans {u v w : W} (h : Keeps u v) (g : Keeps v w) : Keeps u w where
  policies i p hp := by
    obtain ⟨q, hq, on, rfl⟩ := h.policies i p hp
    obtain ⟨q', hq', on', rfl⟩ := g.policies i _ hq
    exact ⟨_, hq', on', rfl⟩
  programs i p hp := by
    obtain ⟨q, hq, on, rfl⟩ := h.programs i p hp
    obtain ⟨q', hq', on', rfl⟩ := g.programs i _ hq
    exact ⟨_, hq', on', rfl⟩

theorem evict_tables {s t : State} {o : Nat} (he : s.evict o = some t) :
    t.policies = s.policies ∧ t.programs = s.programs := by
  unfold State.evict at he
  split at he
  · cases he; exact ⟨rfl, rfl⟩
  · split at he
    · rw [Option.map_eq_some_iff] at he
      obtain ⟨r, _, rfl⟩ := he
      exact ⟨rfl, rfl⟩
    · cases he; exact ⟨rfl, rfl⟩

theorem Step.sound {C : Crypto} {w w' : W} (hc : Consistent w.fam) (h : Step C w w') :
    Consistent w'.fam ∧ Keeps w w' := by
  have flip : ∀ {i p on}, w.fam.programs.get i = some p → Keeps w
      { w with fam := { w.fam with programs := w.fam.programs.put i { p with active := on } } } := by
    intro i p on hp
    refine ⟨fun j q hq => ⟨q, hq, q.active, rfl⟩, fun j q hq => ?_⟩
    by_cases hij : i = j
    · subst hij; rw [hp] at hq; cases hq; exact ⟨_, by simp, on, rfl⟩
    · exact ⟨q, by simp [hij, hq], q.active, rfl⟩
  cases h with
  | registerProgram a p h =>
    obtain ⟨hf, _⟩ := RegisterProgram.sound h
    obtain ⟨_, rfl⟩ := (RegisterProgram.ok_iff ..).1 h
    refine ⟨⟨hc.claim, hc.listed, hc.uaid⟩, fun j q hq => ⟨q, hq, q.active, rfl⟩, fun j q hq => ?_⟩
    have hne : p.id ≠ j := fun e => by rw [e, hq] at hf; cases hf
    exact ⟨q, by simp [hne, hq], q.active, rfl⟩
  | activateProgram a i h =>
    obtain ⟨p, hp, _, rfl⟩ := (ActivateProgram.ok_iff ..).1 h
    exact ⟨⟨hc.claim, hc.listed, hc.uaid⟩, flip hp⟩
  | deactivateProgram a i h =>
    obtain ⟨p, hp, _, rfl⟩ := (DeactivateProgram.ok_iff ..).1 h
    exact ⟨⟨hc.claim, hc.listed, hc.uaid⟩, flip hp⟩
  | registerPolicy a p h =>
    obtain ⟨hf, _⟩ := RegisterPolicy.fresh h
    obtain ⟨_, rfl⟩ := (RegisterPolicy.ok_iff ..).1 h
    refine ⟨⟨hc.claim, hc.listed, hc.uaid⟩, fun j q hq => ?_, fun j q hq => ⟨q, hq, q.active, rfl⟩⟩
    have hne : p.id ≠ j := fun e => by rw [e, hq] at hf; cases hf
    exact ⟨q, by simp [hne, hq], q.active, rfl⟩
  | activatePolicy a i h =>
    obtain ⟨p, hp, _, rfl⟩ := (ActivatePolicy.ok_iff ..).1 h
    refine ⟨⟨hc.claim, hc.listed, hc.uaid⟩, fun j q hq => ?_, fun j q hq => ⟨q, hq, q.active, rfl⟩⟩
    by_cases hij : i = j
    · subst hij; rw [hp] at hq; cases hq; exact ⟨_, by simp, true, rfl⟩
    · exact ⟨q, by simp [hij, hq], q.active, rfl⟩
  | claim a b r h =>
    refine ⟨ClaimId.consistent hc h, ?_⟩
    obtain ⟨_, _, _, _, _, q, _, u, _, _, s, hs, _, q', _, rfl⟩ := (ClaimId.ok_iff ..).1 h
    have := evict_tables hs
    exact .same this.1 this.2
  | revoke a p o h =>
    refine ⟨Revoke.consistent hc h, ?_⟩
    obtain ⟨c, _, _, _, r, _, rfl⟩ := (Revoke.ok_iff ..).1 h
    exact .same rfl rfl
  | env h => exact ⟨h.consistent, .same h.policies h.programs⟩

/-- In every reachable state an identifier belongs to at most one account, and the owner, program,
attestor and keys of a registered policy or program are those it was registered with. -/
theorem Reachable.sound {C : Crypto} {s w : W} (hc : Consistent s.fam) (h : Reachable C s w) :
    Consistent w.fam ∧ Keeps s w := by
  induction h with
  | start => exact ⟨hc, .same rfl rfl⟩
  | step _ hs ih =>
    obtain ⟨hc', hk⟩ := ih
    obtain ⟨hc'', hk'⟩ := hs.sound hc'
    exact ⟨hc'', hk.trans hk'⟩

/-! ## Findings -/

theorem claimGuards_congr {C : Crypto} {a b : AccountId} {r : Receipt} {s t : State} {p : Policy}
    {g : Program} (h1 : t.nowMs = s.nowMs) (h2 : t.network = s.network)
    (h3 : t.phoneProgram = s.phoneProgram) (h4 : t.programs = s.programs) :
    claimGuards C a b r t p g = claimGuards C a b r s p g := by
  unfold claimGuards receiptGuards phoneCheck Policy.phoneOk Policy.isPhone
  rw [h1, h2, h3, h4]

theorem evict_context {s t : State} {o : Nat} (he : s.evict o = some t) :
    t.nowMs = s.nowMs ∧ t.network = s.network ∧ t.phoneProgram = s.phoneProgram := by
  unfold State.evict at he
  split at he
  · cases he; exact ⟨rfl, rfl, rfl⟩
  · split at he
    · rw [Option.map_eq_some_iff] at he
      obtain ⟨_, _, rfl⟩ := he
      exact ⟨rfl, rfl, rfl⟩
    · cases he; exact ⟨rfl, rfl, rfl⟩

/-- Revocation does not consume the receipt: in the same block the same receipt claims the
identifier again, whoever revoked it. -/
theorem Revoke.replay_counterexample {C a b o r} {w w₁ w₂ : W} (hc : Consistent w.fam)
    (h : (ClaimId.exec C a b r).run w = .ok ((), w₁))
    (hr : (Revoke.exec o r.policy r.opaqueId).run w₁ = .ok ((), w₂)) :
    ∃ w₃, (ClaimId.exec C a b r).run w₂ = .ok ((), w₃) := by
  obtain ⟨u', hcl, _⟩ := ClaimId.holder h
  obtain ⟨p, hp, g, hg, hgs, q, hq, u, hu, hb, s, hs, _, q', hq', rfl⟩ := (ClaimId.ok_iff ..).1 h
  obtain ⟨c, hc1, _, _, x, hx, rfl⟩ := (Revoke.ok_iff ..).1 hr
  rw [hcl] at hc1; cases hc1
  have ht := evict_tables hs
  obtain ⟨hn, hnet, hph⟩ := evict_context hs
  have hacc := (evict_consistent hc hs).2 b
  rw [hq, hq'] at hacc
  simp only [Option.map_some, Option.some.injEq] at hacc
  have hxq : x = q'.add r.opaqueId := by
    have e : (if b = b then some (q'.add r.opaqueId) else s.accounts b) = some x := hx
    simpa using e.symm
  have huaid : (x.drop r.opaqueId).uaid = some u := by
    rw [hxq]
    show (q'.add r.opaqueId).uaid = _
    unfold Account.add
    split <;> exact hacc ▸ hu
  refine ⟨_, (ClaimId.ok_iff ..).2 ⟨p, ht.1 ▸ hp, g, ht.2 ▸ hg, ?_, x.drop r.opaqueId, ?_, u, huaid,
    ?_, (s.bindId b q' u r).unbind r.opaqueId b x, ?_, ?_, x.drop r.opaqueId, ?_, rfl⟩⟩
  · have e := claimGuards_congr (C := C) (a := a) (b := b) (r := r) (s := w.fam)
      (t := (s.bindId b q' u r).unbind r.opaqueId b x) (p := p) (g := g) hn hnet hph ht.2
    show (claimGuards C a b r ((s.bindId b q' u r).unbind r.opaqueId b x) p g).hold
    rw [e]; exact hgs
  · show (if b = b then some (x.drop r.opaqueId) else _) = _; simp
  · have : bindGuards ((s.bindId b q' u r).unbind r.opaqueId b x) b u r = bindGuards w.fam b u r := by
      unfold bindGuards
      rw [show ((s.bindId b q' u r).unbind r.opaqueId b x).nowMs = w.fam.nowMs from hn]
    show (bindGuards ((s.bindId b q' u r).unbind r.opaqueId b x) b u r).hold
    rw [this]; exact hb
  · show State.evict ((s.bindId b q' u r).unbind r.opaqueId b x) _ = _
    simp [State.evict, State.unbind]
  · intro gd hgd
    simp only [freeGuards, List.mem_cons, List.not_mem_nil, or_false] at hgd
    rcases hgd with rfl | rfl <;> simp [State.unbind]
  · show (if b = b then some (x.drop r.opaqueId) else _) = _; simp

/-- `Register<Account>` stores a self-asserted UAID and opaque identifiers without a receipt or a
claim row. Such an identifier can then be claimed by no other UAID and revoked by nobody. -/
theorem ClaimId.squatted_counterexample {C a b r v} {w w' : W}
    (hv : w.fam.opaqueUaids.get r.opaqueId = some v) (hn : w.fam.claims.get r.opaqueId = none)
    (hb : ∀ q, w.fam.accounts b = some q → q.uaid ≠ some v) :
    (ClaimId.exec C a b r).run w ≠ .ok ((), w') ∧
      ∀ o p, (Revoke.exec o p r.opaqueId).run w ≠ .ok ((), w') := by
  refine ⟨fun h => ?_, fun o p h => ?_⟩
  · obtain ⟨_, _, _, _, _, q, hq, u, hu, _, s, hs, hf, _⟩ := (ok_iff ..).1 h
    unfold State.evict at hs
    rw [hn] at hs
    cases hs
    have := hf.nth 0 rfl
    rw [hv] at this
    simp only [Option.all_some, beq_iff_eq] at this
    exact hb q hq (this ▸ hu)
  · obtain ⟨c, hc, _⟩ := (Revoke.ok_iff ..).1 h
    rw [hn] at hc; cases hc

/-- Identifier receipts always require a production HKDF program, including on Taira. -/
theorem ClaimId.production {C a b r} {w w' : W}
    (h : (ClaimId.exec C a b r).run w = .ok ((), w')) :
    ∃ p g, w.fam.policies.get r.policy = some p ∧ w.fam.programs.get p.program = some g ∧
      g.backend = .hkdf ∧ g.valid = true := by
  obtain ⟨p, hp, g, hg, hc, _⟩ := (ok_iff ..).1 h
  have hr := hc.nth 6 rfl
  simp only [Bool.and_eq_true] at hr
  refine ⟨p, g, hp, hg, ?_, hr.2⟩
  cases hb : g.backend <;> simp [hb, Backend.production] at hr ⊢

isi "identity::RegisterRamLfeProgramPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::impl Execute for iroha_data_model::isi::ram_lfe::RegisterRamLfeProgramPolicy",
    "crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::pub fn validate_program_policy_for_chain(",
    "crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::fn validate_policy_header(",
    "crates/iroha_data_model/src/lib.rs::pub fn is_taira_testnet(",
    "crates/iroha_data_model/src/ram_lfe.rs::pub fn taira_bfv_parameter_digests(",
    "crates/iroha_data_model/src/ram_lfe.rs::pub fn require_attestation_keys(",
    "crates/iroha_crypto/src/ram_lfe.rs::pub fn require_attestation_key(",
    "crates/iroha_crypto/src/ram_lfe.rs::pub fn require_production_support("]
  model := RegisterProgram.exec
  characterization := [RegisterProgram.ok_iff]
  effects := [RegisterProgram.within]
  authority := [RegisterProgram.authority, RegisterProgram.permissionless]
  invariant := [RegisterProgram.sound, RegisterProgram.production]

isi "identity::ActivateRamLfeProgramPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::impl Execute for iroha_data_model::isi::ram_lfe::ActivateRamLfeProgramPolicy",
    "crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::pub fn validate_program_policy_for_chain(",
    "crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::fn validate_policy_header(",
    "crates/iroha_data_model/src/ram_lfe.rs::pub fn taira_bfv_parameter_digests("]
  model := ActivateProgram.exec
  characterization := [ActivateProgram.ok_iff]
  effects := [ActivateProgram.within]
  authority := [ActivateProgram.authority]
  invariant := [ActivateProgram.sound]

isi "identity::DeactivateRamLfeProgramPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::impl Execute for iroha_data_model::isi::ram_lfe::DeactivateRamLfeProgramPolicy"]
  model := DeactivateProgram.exec
  characterization := [DeactivateProgram.ok_iff]
  effects := [DeactivateProgram.within]
  authority := [DeactivateProgram.authority]

isi "identity::RegisterIdentifierPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/identifier.rs::impl Execute for iroha_data_model::isi::identifier::RegisterIdentifierPolicy", "crates/iroha_core/src/smartcontracts/isi/identifier.rs::pub(crate) fn validate_phone_retail_policy("]
  model := RegisterPolicy.exec
  characterization := [RegisterPolicy.ok_iff]
  effects := [RegisterPolicy.within]
  authority := [RegisterPolicy.authority, RegisterPolicy.permissionless]
  invariant := [RegisterPolicy.fresh]

isi "identity::ActivateIdentifierPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/identifier.rs::impl Execute for iroha_data_model::isi::identifier::ActivateIdentifierPolicy"]
  model := ActivatePolicy.exec
  characterization := [ActivatePolicy.ok_iff]
  effects := [ActivatePolicy.within]
  authority := [ActivatePolicy.authority]
  invariant := [ActivatePolicy.no_repeat]

isi "identity::ClaimIdentifier" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/identifier.rs::impl Execute for iroha_data_model::isi::identifier::ClaimIdentifier", "crates/iroha_core/src/smartcontracts/isi/identifier.rs::fn apply_verified_identifier_claim(", "crates/iroha_core/src/smartcontracts/isi/identifier.rs::fn evict_expired_identifier_binding(", "crates/iroha_core/src/smartcontracts/isi/identifier.rs::fn validate_program_receipt(", "crates/iroha_core/src/smartcontracts/isi/identifier.rs::fn validate_phone_retail_canonicality(", "crates/iroha_core/src/smartcontracts/isi/identifier.rs::fn validate_output_opening(",
    "crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::pub(crate) fn validate_program_policy(",
    "crates/iroha_core/src/smartcontracts/isi/ram_lfe.rs::fn validate_policy_header(",
    "crates/iroha_crypto/src/ram_lfe.rs::pub fn require_production_support("]
  model := ClaimId.exec
  characterization := [ClaimId.ok_iff]
  effects := [ClaimId.within]
  authority := [ClaimId.authority]
  invariant := [ClaimId.consistent, ClaimId.exclusive, ClaimId.holder, ClaimId.lease, ClaimId.production]
  property := [ClaimId.squatted_counterexample]

isi "identity::RevokeIdentifier" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/identifier.rs::impl Execute for iroha_data_model::isi::identifier::RevokeIdentifier"]
  model := Revoke.exec
  characterization := [Revoke.ok_iff]
  effects := [Revoke.within]
  authority := [Revoke.authority]
  invariant := [Revoke.consistent, Revoke.removed]
  property := [Revoke.replay_counterexample]

end Iroha.Isi.Identity
