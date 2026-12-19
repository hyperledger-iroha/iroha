import Iroha.Isi.Finance.OracleObservation

/-! The two signed observation variants have identical metadata and distinct signed outcomes.
Each specialization has a success characterization, authority, frame and one-shot theorem. -/
namespace Iroha.Isi.Finance.Oracle
open Money (Observation)

structure ObservationFields where
  feed : String
  version : UInt32
  slot : UInt64
  provider : AccountId
  connector : String
  connectorVersion : UInt32
  request : Digest
  timestamp : Option UInt64
  signature : List UInt8

def ObservationFields.signed (x : ObservationFields) (outcome : Sum Value ErrorCode) : Observation :=
  ⟨x.feed, x.version, x.slot, x.provider, x.connector, x.connectorVersion, x.request, outcome, x.timestamp, x.signature⟩

def AcceptedObservation (crypto : ObservationCrypto) (fees : Fee.Codec) (a : AccountId)
    (o : Observation) (w w' : World FullState) : Prop :=
  o.provider = a ∧ ∃ f, w.fam.feeds o.feed = some f ∧ f.providers.contains o.provider ∧
    Money.freshWindow w.fam.toState f o.slot o.request ∧
    ∃ key, crypto.singleKey o.provider = some key ∧ crypto.verify key o.signature {o with signature := []} ∧
      pushable f (currentWindow w.fam o) o ∧ ∃ ref, retainedReference fees w o = .ok ref ∧
        w' = {w with fam := afterObservation w.fam (currentWindow w.fam o) o ref}

def ObserveValue.exec (c : Money.Codec) (crypto : ObservationCrypto) (fees : Fee.Codec)
    (a : AccountId) (x : ObservationFields) (out : Value) : Prog FullState Unit :=
  Observe.exec c crypto fees a (x.signed (.inl out))

theorem ObserveValue.ok_iff (c crypto fees a x out w w') :
    (ObserveValue.exec c crypto fees a x out).run w = .ok ((),w') ↔
      AcceptedObservation crypto fees a (x.signed (.inl out)) w w' := Observe.ok_iff ..
theorem ObserveValue.within (c crypto fees a x out) :
    (ObserveValue.exec c crypto fees a x out).Within Effects.transfers :=
  Observe.within c crypto fees a (x.signed (.inl out))
theorem ObserveValue.authority {c crypto fees a x out w w'}
    (h : (ObserveValue.exec c crypto fees a x out).run w = .ok ((),w')) :
    x.provider = a ∧ ∃ f key, w.fam.feeds x.feed = some f ∧ a ∈ f.providers ∧
      crypto.singleKey a = some key ∧ crypto.verify key x.signature {x.signed (.inl out) with signature := []} :=
  Observe.authority h
theorem ObserveValue.conservation {c crypto fees a x out w w'}
    (h : (ObserveValue.exec c crypto fees a x out).run w = .ok ((),w')) :
    w'.ledger = w.ledger := Observe.conservation h
theorem ObserveValue.once {c crypto fees a x out w w'}
    (h : (ObserveValue.exec c crypto fees a x out).run w = .ok ((),w')) (a' w'') :
    (ObserveValue.exec c crypto fees a' x out).run w' ≠ .ok ((),w'') := Observe.no_replay h a' w''

isi "iroha.instruction.v1::oracle::SubmitOracleObservation" / "Value" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for SubmitOracleObservation",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn observation_provider_key(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_window_fresh_and_unprocessed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn retained_history_event",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn latest_retained_slot(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn verify_typed_signature_for_signer",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn slash_provider(",
           "crates/iroha_core/src/oracle/mod.rs::impl ObservationWindow {",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn validate_observation_meta(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn retain_authenticated_observation(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn active_bindings(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn active_bindings_at_height(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn write<T:",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn state_key(",
           "crates/iroha_core/src/validation_fee_rewards/history.rs::fn journal_write(",
           "crates/iroha_data_model/src/validation_fee_rewards.rs::pub fn validation_fee_reward_state_key(",
           "crates/iroha_data_model/src/validation_fee_rewards.rs::pub fn validate_reference_observation_bytes(",
           "crates/iroha_core/src/validation_fee.rs::fn active_payout_binding_at_height(",
           "crates/iroha_core/src/validation_fee.rs::fn active_payout_binding_in_world_at_height(",
           "crates/iroha_core/src/validation_fee.rs::fn validated_policy_registry_in_world",
           "crates/iroha_core/src/validation_fee.rs::fn validate_registry_entry_governance",
           "crates/iroha_core/src/validation_fee.rs::fn validate_parliament_authorization",
           "crates/iroha_core/src/state/network_xor.rs::pub fn validate_network_xor_asset",
           "crates/iroha_core/src/state/network_xor.rs::pub fn validate_xor_definition_shape",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyRegistryV1",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeParliamentAuthorizationV1",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeTreasuryPayoutBindingV1",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyV1",
           "crates/iroha_data_model/src/validation_fee.rs::fn validate_registry_entry_authorization(",
           "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyRegistryV1",
           "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyEntryV1",
           "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn validate_retail_activation(",
           "crates/iroha_data_model/src/parameter/system.rs::impl SumeragiNposParameters {",
           "crates/iroha_data_model/src/governance/types.rs::impl GovernanceCertificateV1 {",
           "crates/iroha_data_model/src/governance/types.rs::impl ParliamentAggregateTallyV1 {",
           "crates/iroha_data_model/src/governance/types.rs::impl SortitionRequestV1 {",
           "crates/iroha_core/src/governance/parliament/reducer_validation.rs::pub fn validate(&self)",
           "crates/iroha_core/src/governance/parliament.rs::fn randomness_redraws_used_v1(",
           "crates/iroha_core/src/governance/parliament.rs::pub fn validate_proposal_bindings_v1(",
           "crates/iroha_core/src/governance/parliament.rs::fn validate_hosted_proposal_bindings_v1("]
  model := ObserveValue.exec
  characterization := [ObserveValue.ok_iff]
  effects := [ObserveValue.within]
  authority := [ObserveValue.authority]
  conservation := [ObserveValue.conservation]
  invariant := [ObserveValue.once]

def ObserveError.exec (c : Money.Codec) (crypto : ObservationCrypto) (fees : Fee.Codec)
    (a : AccountId) (x : ObservationFields) (out : ErrorCode) : Prog FullState Unit :=
  Observe.exec c crypto fees a (x.signed (.inr out))

theorem ObserveError.ok_iff (c crypto fees a x out w w') :
    (ObserveError.exec c crypto fees a x out).run w = .ok ((),w') ↔
      AcceptedObservation crypto fees a (x.signed (.inr out)) w w' := Observe.ok_iff ..
theorem ObserveError.within (c crypto fees a x out) :
    (ObserveError.exec c crypto fees a x out).Within Effects.transfers :=
  Observe.within c crypto fees a (x.signed (.inr out))
theorem ObserveError.authority {c crypto fees a x out w w'}
    (h : (ObserveError.exec c crypto fees a x out).run w = .ok ((),w')) :
    x.provider = a ∧ ∃ f key, w.fam.feeds x.feed = some f ∧ a ∈ f.providers ∧
      crypto.singleKey a = some key ∧ crypto.verify key x.signature {x.signed (.inr out) with signature := []} :=
  Observe.authority h
theorem ObserveError.conservation {c crypto fees a x out w w'}
    (h : (ObserveError.exec c crypto fees a x out).run w = .ok ((),w')) :
    w'.ledger = w.ledger := Observe.conservation h
theorem ObserveError.once {c crypto fees a x out w w'}
    (h : (ObserveError.exec c crypto fees a x out).run w = .ok ((),w')) (a' w'') :
    (ObserveError.exec c crypto fees a' x out).run w' ≠ .ok ((),w'') := Observe.no_replay h a' w''

isi "iroha.instruction.v1::oracle::SubmitOracleObservation" / "Error" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for SubmitOracleObservation",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn observation_provider_key(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_window_fresh_and_unprocessed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn retained_history_event",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn latest_retained_slot(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn verify_typed_signature_for_signer",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn slash_provider(",
           "crates/iroha_core/src/oracle/mod.rs::impl ObservationWindow {",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn validate_observation_meta(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn retain_authenticated_observation(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn active_bindings(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn active_bindings_at_height(",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn write<T:",
           "crates/iroha_core/src/validation_fee_rewards.rs::fn state_key(",
           "crates/iroha_core/src/validation_fee_rewards/history.rs::fn journal_write(",
           "crates/iroha_data_model/src/validation_fee_rewards.rs::pub fn validation_fee_reward_state_key(",
           "crates/iroha_data_model/src/validation_fee_rewards.rs::pub fn validate_reference_observation_bytes(",
           "crates/iroha_core/src/validation_fee.rs::fn active_payout_binding_at_height(",
           "crates/iroha_core/src/validation_fee.rs::fn active_payout_binding_in_world_at_height(",
           "crates/iroha_core/src/validation_fee.rs::fn validated_policy_registry_in_world",
           "crates/iroha_core/src/validation_fee.rs::fn validate_registry_entry_governance",
           "crates/iroha_core/src/validation_fee.rs::fn validate_parliament_authorization",
           "crates/iroha_core/src/state/network_xor.rs::pub fn validate_network_xor_asset",
           "crates/iroha_core/src/state/network_xor.rs::pub fn validate_xor_definition_shape",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyRegistryV1",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeParliamentAuthorizationV1",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeTreasuryPayoutBindingV1",
           "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyV1",
           "crates/iroha_data_model/src/validation_fee.rs::fn validate_registry_entry_authorization(",
           "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyRegistryV1",
           "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyEntryV1",
           "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn validate_retail_activation(",
           "crates/iroha_data_model/src/parameter/system.rs::impl SumeragiNposParameters {",
           "crates/iroha_data_model/src/governance/types.rs::impl GovernanceCertificateV1 {",
           "crates/iroha_data_model/src/governance/types.rs::impl ParliamentAggregateTallyV1 {",
           "crates/iroha_data_model/src/governance/types.rs::impl SortitionRequestV1 {",
           "crates/iroha_core/src/governance/parliament/reducer_validation.rs::pub fn validate(&self)",
           "crates/iroha_core/src/governance/parliament.rs::fn randomness_redraws_used_v1(",
           "crates/iroha_core/src/governance/parliament.rs::pub fn validate_proposal_bindings_v1(",
           "crates/iroha_core/src/governance/parliament.rs::fn validate_hosted_proposal_bindings_v1("]
  model := ObserveError.exec
  characterization := [ObserveError.ok_iff]
  effects := [ObserveError.within]
  authority := [ObserveError.authority]
  conservation := [ObserveError.conservation]
  invariant := [ObserveError.once]

end Iroha.Isi.Finance.Oracle
