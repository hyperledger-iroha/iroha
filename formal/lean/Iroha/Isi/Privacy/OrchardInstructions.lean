import Iroha.Isi.Privacy.OrchardProof

/-! The baseline carrier selects Orchard through its Exact12 role. The dedicated Ironwood
wire supplies its protocol and proof tags by construction. Both use the same authenticated
snapshot, replay protections and reserve bridge with distinct cryptographic profiles. -/
namespace Iroha.Isi.Privacy.Orchard

namespace OrchardWire
def envelope (e : Envelope) : Envelope := e

def run (c : Native) (a : AccountId) (e : Envelope) := exec .orchard c a (envelope e)
theorem ok_iff (c a e) (w out : World State) :
    (run c a e).run w = .ok ((),out) ↔ Result .orchard c a (envelope e) w out := success ..
theorem effectsBound (c a e) : (run c a e).Within Effects.transfers := within .orchard c a (envelope e)
theorem auth (h : (run c a e).run w = .ok ((),out)) :
    ∃ b src, w.fam.runtime.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.runtime.directIndex = some src.instructionIndex :=
  authority (k := .orchard) (e := envelope e) h
theorem supply (h : (run c a e).run w = .ok ((),out)) : out.ledger.supply = w.ledger.supply :=
  conservation (k := .orchard) (e := envelope e) h
theorem anchor (h : (run c a e).run w = .ok ((),out)) :
    retained w.fam.tables (group .orchard e.statement.pool) e.statement.anchorEpoch e.statement.anchor = true ∧
    w.fam.runtime.ctx.height ≤ e.statement.expiry := retained_and_live (k := .orchard) (e := envelope e) h
theorem single_spend (hs : (run c a e).run w = .ok ((),out)) (member : n ∈ e.statement.actions.map Action.nullifier)
    (r : Reachable out before) (same : e'.statement.pool = e.statement.pool)
    (again : n ∈ e'.statement.actions.map Action.nullifier) :
    (run c' a' e').run before ≠ .ok ((),after) :=
  no_reuse (k := .orchard) (e := envelope e) (k' := .orchard) (e' := envelope e') hs member r
    (congrArg (group .orchard) same) again

isi "iroha.privacy.submit_proof.v1" / "OrchardActions" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::VerifiedPrivacyLedgerEffectsV1::OrchardActions(effect) =>", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_orchard_pool_snapshot_v1(", "crates/iroha_core_privacy/src/privacy_engines/orchard.rs::pub(crate) fn append_orchard_commitments_v1(", "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_orchard_actions_v1(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_privacy_pool_public_balance_transfer("]
  model := run
  characterization := [ok_iff]
  effects := [effectsBound]
  authority := [auth]
  conservation := [supply]
  invariant := [single_spend,anchor]

end OrchardWire

namespace IronwoodWire
def envelope (e : Envelope) : Envelope := {e with protocol := .ironwood,proofProtocol := .ironwood}

def run (c : Native) (a : AccountId) (e : Envelope) := exec .ironwood c a (envelope e)
theorem ok_iff (c a e) (w out : World State) :
    (run c a e).run w = .ok ((),out) ↔ Result .ironwood c a (envelope e) w out := success ..
theorem effectsBound (c a e) : (run c a e).Within Effects.transfers := within .ironwood c a (envelope e)
theorem auth (h : (run c a e).run w = .ok ((),out)) :
    ∃ b src, w.fam.runtime.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.runtime.directIndex = some src.instructionIndex :=
  authority (k := .ironwood) (e := envelope e) h
theorem supply (h : (run c a e).run w = .ok ((),out)) : out.ledger.supply = w.ledger.supply :=
  conservation (k := .ironwood) (e := envelope e) h
theorem anchor (h : (run c a e).run w = .ok ((),out)) :
    retained w.fam.tables (group .ironwood e.statement.pool) e.statement.anchorEpoch e.statement.anchor = true ∧
    w.fam.runtime.ctx.height ≤ e.statement.expiry := retained_and_live (k := .ironwood) (e := envelope e) h
theorem single_spend (hs : (run c a e).run w = .ok ((),out)) (member : n ∈ e.statement.actions.map Action.nullifier)
    (r : Reachable out before) (same : e'.statement.pool = e.statement.pool)
    (again : n ∈ e'.statement.actions.map Action.nullifier) :
    (run c' a' e').run before ≠ .ok ((),after) :=
  no_reuse (k := .ironwood) (e := envelope e) (k' := .ironwood) (e' := envelope e') hs member r
    (congrArg (group .ironwood) same) again

isi "iroha.privacy.submit_ironwood_proof.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyIronwoodProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::VerifiedPrivacyLedgerEffectsV1::OrchardActions(effect) =>", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_orchard_pool_snapshot_v1(", "crates/iroha_core_privacy/src/privacy_engines/orchard.rs::pub(crate) fn append_orchard_commitments_v1(", "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_orchard_actions_v1(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_privacy_pool_public_balance_transfer("]
  model := run
  characterization := [ok_iff]
  effects := [effectsBound]
  authority := [auth]
  conservation := [supply]
  invariant := [single_spend,anchor]

end IronwoodWire

end Iroha.Isi.Privacy.Orchard
