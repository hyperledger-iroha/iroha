//! Canonical native participant state and dedicated AMX monetary custody.

use super::{AmxError, AmxOutcomeV1, AmxParticipantStateV1};
use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize,
    account::AccountId,
    asset::{AssetBalanceScope, AssetId},
};
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

/// Domain-separated commitment of the complete canonical native monetary leg.
/// # Errors
/// The canonical encoding cannot complete under the executing codec limits.
pub fn native_transfer_effects_hash(leg: &AmxTransferLegV1) -> Result<[u8; 32], AmxError> {
    // DM7 restores only the original encoded-frame scratch, with the same bytes and errors.
    norito::core::classify_decode_attempt(|| {
        #[cfg(all(test, sumeragi_model_mutation = "DM7"))]
        {
            norito::encode_canonical(leg).map(|bytes| {
                iroha_crypto::Hash::new_from_chunks(&[
                    b"iroha:native-amx-transfer:v1",
                    &[0],
                    &bytes,
                ])
                .into()
            })
        }
        #[cfg(not(all(test, sumeragi_model_mutation = "DM7")))]
        streamed_native_transfer_effects_hash(leg)
    })
    .map_err(|error| super::proof_codec_error(error, "native transfer effects"))
}

#[cfg(not(all(test, sumeragi_model_mutation = "DM7")))]
fn streamed_native_transfer_effects_hash(
    leg: &AmxTransferLegV1,
) -> Result<[u8; 32], norito::Error> {
    // This closed schema borrows AssetId's UUID, scope and account controller. Single compact
    // keys and MultisigPolicy member/key sequences stream borrowed fields under COMPACT_LEN;
    // Quantity borrows Numeric/BigInt digits and writes its bounded two's-complement stack array.
    // A reviewed assessment contains only an inline account, scalars and fixed digests.
    // None of these concrete serializers needs an offset table or heap scratch. The canonical
    // writer's two frame passes and Hash writer have fixed stack state. This audit does not
    // extend to ordinary owning leg decode, its alignment copies, or witness publication.
    let mut codec = None;
    let hash = iroha_crypto::Hash::new_from_writer(|writer| {
        writer.write_all(b"iroha:native-amx-transfer:v1")?;
        writer.write_all(&[0])?;
        norito::core::write_canonical_to_writer(leg, writer).map_err(|cause| {
            codec = Some(cause);
            // Preserve the exact codec/refusal cause, without formatting or boxing a bridge.
            std::io::Error::from(std::io::ErrorKind::Other)
        })
    });
    if let Some(cause) = codec {
        return Err(cause);
    }
    Ok(hash.map_err(norito::Error::Io)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};

    #[test]
    fn initial_native_source_validation_matches_canonical_empty_state_and_error_order() {
        use crate::sumeragi_finality::{
            authenticated_genesis, test_fixtures::NativeFinalityFixture,
        };
        use iroha_model_base::topology::DataSpaceId;
        let fixture = NativeFinalityFixture::start("native-source-parity");
        let epoch = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts()
            .0;
        let global = super::super::AmxForeignInstanceV1::new(
            fixture.verifier().instance().0,
            epoch,
            crate::sumeragi_finality::CertifiedResultScope::TairaGlobal,
        )
        .unwrap();
        let genesis = fixture.genesis().encode_wire().unwrap();
        // This is a shape-validator parity control. Authentication is independently
        // exercised through genuine H2 in the Core returned-context tests.
        let successor = genesis.clone();
        let custody = AccountId::new(
            KeyPair::from_seed(vec![31; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let canonical = |global, genesis, successor, label| NativeAmxParticipantStateV1 {
            global_genesis: genesis,
            global_successor: successor,
            global_chain_label: label,
            participant: AmxParticipantStateV1::new(DataSpaceId::new(19), global),
            custody: custody.clone(),
            escrows: Vec::new(),
        };
        for (genesis, successor, label) in [
            (
                genesis.clone(),
                successor.clone(),
                b"native-source-parity".to_vec(),
            ),
            (
                Vec::new(),
                successor.clone(),
                b"native-source-parity".to_vec(),
            ),
            (
                genesis.clone(),
                Vec::new(),
                b"native-source-parity".to_vec(),
            ),
            (genesis.clone(), successor.clone(), vec![0xff]),
            (genesis.clone(), successor.clone(), Vec::new()),
        ] {
            let actual = NativeAmxParticipantStateV1::validate_initial_sources(
                &global, &genesis, &successor, &label,
            );
            let expected = canonical(global.clone(), genesis, successor, label).validate();
            match (actual, expected) {
                (Ok(()), Ok(())) => {}
                (Err(actual), Err(expected)) => {
                    assert_eq!(
                        std::mem::discriminant(&actual),
                        std::mem::discriminant(&expected)
                    );
                    assert_eq!(actual.to_string(), expected.to_string());
                    assert!(!matches!(actual, AmxError::Resource(_)));
                }
                pair => panic!("source validation differs from the canonical state: {pair:?}"),
            }
        }
        let mut malformed = global.clone();
        malformed.current.version = 0;
        let original = malformed.validate().unwrap_err();
        let AmxError::Anchor(original) = original else {
            panic!("the malformed context must fail before source validation");
        };
        assert!(matches!(
            NativeAmxParticipantStateV1::validate_initial_sources(&malformed, &[], &[], &[0xff]),
            Err(AmxError::Anchor(actual)) if actual == original
        ));
        assert!(matches!(
            canonical(malformed, Vec::new(), Vec::new(), vec![0xff]).validate(),
            Err(AmxError::Anchor(actual)) if actual == original
        ));
    }

    #[test]
    fn native_amx_restore_requires_exact_open_and_closed_yes_records() {
        use crate::{
            sumeragi_amx::{AmxForeignInstanceV1, AmxPreparedEntryV1, AmxVoteV1},
            sumeragi_finality::{
                CertifiedResultScope, authenticated_genesis, test_fixtures::NativeFinalityFixture,
            },
        };
        let fixture = NativeFinalityFixture::start("native-escrow");
        let anchor = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts()
            .0;
        let global = AmxForeignInstanceV1::new(
            fixture.verifier().instance().0,
            anchor,
            CertifiedResultScope::TairaGlobal,
        )
        .unwrap();
        let ds = DataSpaceId::new(19);
        let id = |seed| {
            AccountId::new(
                KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            )
        };
        let leg = AmxTransferLegV1 {
            source: AssetId::with_scope(
                crate::asset::AssetDefinitionId::derive_from_components(
                    DomainId::try_new("native", "amx").unwrap(),
                    "currency".parse().unwrap(),
                ),
                id(1),
                AssetBalanceScope::Dataspace(ds),
            ),
            destination: id(2),
            retail_assessment: None,
            amount: 17_u32.into(),
        };
        let effects_hash = native_transfer_effects_hash(&leg).unwrap();
        let mut state = NativeAmxParticipantStateV1 {
            global_genesis: fixture.genesis().encode_wire().unwrap(),
            // The model checks source shape. Native installation authenticates G1/H2.
            global_successor: vec![1],
            global_chain_label: b"native-escrow".to_vec(),
            participant: AmxParticipantStateV1::new(ds, global),
            custody: id(3),
            escrows: Vec::new(),
        };
        state.participant.global_height = 2;
        for (key, vote, settled) in [
            (1, AmxVoteV1::Yes(effects_hash), None),
            (2, AmxVoteV1::No, None),
            (3, AmxVoteV1::Yes(effects_hash), Some(AmxOutcomeV1::Commit)),
        ] {
            let tx = [key; 32];
            state.participant.prepared.push(AmxPreparedEntryV1 {
                tx,
                begun_at: 2,
                begun_time_ms: 1,
                deadline: 3,
                expires_at_ms: 2,
                vote,
                settled,
            });
            if matches!(vote, AmxVoteV1::Yes(_)) {
                state.escrows.push(AmxTransferEscrowV1 {
                    tx,
                    effects_hash,
                    leg: leg.clone(),
                    custody: state.custody.clone(),
                    settled,
                });
            }
        }
        state.validate().unwrap();
        let bytes = norito::encode_canonical(&state).unwrap();
        assert_eq!(
            norito::decode_canonical::<NativeAmxParticipantStateV1>(&bytes).unwrap(),
            state
        );
        for slot in 0..2 {
            let mut missing = state.clone();
            missing.escrows.remove(slot);
            assert!(missing.validate().is_err());
        }
        let mut altered = state.clone();
        altered.escrows[1].settled = Some(AmxOutcomeV1::Abort);
        assert!(altered.validate().is_err());
        state.escrows[1].tx = [2; 32];
        assert!(
            state.validate().is_err(),
            "a No cannot retain a closed escrow"
        );
    }

    #[test]
    fn native_monetary_leg_roundtrips_and_binds_every_effect() {
        let id = |seed| {
            AccountId::new(
                KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            )
        };
        let source = AssetId::with_scope(
            crate::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("native", "amx").unwrap(),
                "currency".parse().unwrap(),
            ),
            id(1),
            AssetBalanceScope::Dataspace(DataSpaceId::new(u64::MAX)),
        );
        let leg = AmxTransferLegV1 {
            source,
            destination: id(2),
            retail_assessment: None,
            amount: 17_u32.into(),
        };
        assert_eq!(
            norito::decode_canonical::<AmxTransferLegV1>(&norito::encode_canonical(&leg).unwrap())
                .unwrap(),
            leg
        );
        assert_eq!(
            norito::json::from_str::<AmxTransferLegV1>(&norito::json::to_json(&leg).unwrap())
                .unwrap(),
            leg
        );
        let effects = native_transfer_effects_hash(&leg).unwrap();
        for changed in [
            AmxTransferLegV1 {
                amount: 18_u32.into(),
                ..leg.clone()
            },
            AmxTransferLegV1 {
                destination: id(3),
                ..leg.clone()
            },
        ] {
            assert_ne!(native_transfer_effects_hash(&changed).unwrap(), effects);
        }
        let record = AmxTransferEscrowV1 {
            tx: [4; 32],
            effects_hash: effects,
            leg,
            custody: id(5),
            settled: Some(AmxOutcomeV1::Abort),
        };
        assert_eq!(
            norito::decode_canonical::<AmxTransferEscrowV1>(
                &norito::encode_canonical(&record).unwrap()
            )
            .unwrap(),
            record
        );
        assert_eq!(
            norito::json::from_str::<AmxTransferEscrowV1>(&norito::json::to_json(&record).unwrap())
                .unwrap(),
            record
        );
    }
}

/// One exact same-dataspace numeric transfer, encoded canonically in an AMX leg payload.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields, decode_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxTransferLegV1")]
pub struct AmxTransferLegV1 {
    /// Exact local account, asset definition and restricted balance partition to debit.
    pub source: AssetId,
    /// Registered receiving account in the same restricted balance partition.
    pub destination: AccountId,
    /// Exact quote reviewed by the debit owner, including a zero fee. The owner grants
    /// `CanPrepareAmx` for the ID of the entire transaction containing this value.
    /// Required for the governed payment asset and absent for other assets.
    #[norito(required)]
    pub retail_assessment: Option<crate::validation_fee::RetailFeeAssessmentV1>,
    /// Positive quantity retained by this transfer.
    pub amount: Quantity,
}

/// Immutable native transfer custody retained even after its authenticated closure.
/// Generic escrow cancellation, local expiry and account removal cannot consume this record.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxTransferEscrowV1")]
pub struct AmxTransferEscrowV1 {
    /// Transaction identity binding the global deadline and all participant legs.
    pub tx: [u8; 32],
    /// Hash of the exact canonical local transfer effects.
    pub effects_hash: [u8; 32],
    /// Complete authorized local transfer retained at preparation.
    pub leg: AmxTransferLegV1,
    /// Deterministic protocol-only custody account for this transaction on this root.
    pub custody: AccountId,
    /// Global decision that consumed the original escrow, absent while locked.
    #[norito(required)]
    pub settled: Option<AmxOutcomeV1>,
}

/// Native participant authority and the original monetary records of its retained Yes votes.
/// Runtime installation separately admits every allocation in the original State pool.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::NativeAmxParticipantStateV1")]
pub struct NativeAmxParticipantStateV1 {
    /// Complete original canonical global signed genesis, including its result-only certificate.
    pub global_genesis: Vec<u8>,
    /// Complete canonical H2 carrier whose exact quorum authenticates the genesis result.
    pub global_successor: Vec<u8>,
    /// Canonical ASCII global chain label authenticated by the private signed genesis.
    pub global_chain_label: Vec<u8>,
    /// Component protocol state tracking the genesis-authenticated global instance.
    pub participant: AmxParticipantStateV1,
    /// Genesis-installed protocol-only account retaining local numeric escrow balances.
    pub custody: AccountId,
    /// One escrow per retained Yes in strict transaction order. The custody account is permanent.
    pub escrows: Vec<AmxTransferEscrowV1>,
}
fn validate_original_sources(
    genesis: &[u8],
    successor: &[u8],
    label: &[u8],
) -> Result<(), AmxError> {
    if genesis.is_empty()
        || successor.is_empty()
        || std::str::from_utf8(label)
            .ok()
            .is_none_or(|label| iroha_primitives::chain_id::validate_chain_id(label).is_err())
    {
        return Err(AmxError::State(
            "native AMX lost its complete original global source",
        ));
    }
    Ok(())
}

impl NativeAmxParticipantStateV1 {
    /// Validate the original sources before constructing an initially empty participant.
    ///
    /// This shares the complete tracker and original-wire/label checks with `validate`.
    /// It does not authenticate genesis/H2, admit storage or grant execution authority.
    /// Empty initial prepared/held/escrow collections have no additional ordering relations.
    ///
    /// # Errors
    /// Rejects an invalid tracked context or missing/noncanonical original source label,
    /// in the same tracker-before-source order as the canonical participant validator.
    pub fn validate_initial_sources(
        global: &super::AmxForeignInstanceV1,
        genesis: &[u8],
        successor: &[u8],
        label: &[u8],
    ) -> Result<(), AmxError> {
        global.validate()?;
        if global.result_scope != crate::sumeragi_finality::CertifiedResultScope::TairaGlobal {
            return Err(AmxError::State(
                "coordinator tracker must name the global root",
            ));
        }
        validate_original_sources(genesis, successor, label)
    }
    /// Check local scope, canonical order and exact correspondence with the retained Yes votes.
    /// # Errors
    /// Rejects any malformed participant or detached/mismatched monetary record.
    pub fn validate(&self) -> Result<(), AmxError> {
        self.participant.validate()?;
        validate_original_sources(
            &self.global_genesis,
            &self.global_successor,
            &self.global_chain_label,
        )?;
        let ds = self.participant.dataspace;
        if self.escrows.len() > self.participant.prepared.len() {
            return Err(AmxError::State(
                "native AMX escrow count exceeds prepared votes",
            ));
        }
        if self.escrows.windows(2).any(|pair| pair[0].tx >= pair[1].tx) {
            return Err(AmxError::State(
                "native AMX escrows are not strictly ascending",
            ));
        }
        // Both tables are strictly ordered. Walk them once so a detached
        // closed record can neither inflate State nor substitute for a live Yes.
        let mut votes = self.participant.prepared.iter().filter_map(|entry| {
            if let super::AmxVoteV1::Yes(effects) = entry.vote {
                Some((entry.tx, effects, entry.settled))
            } else {
                None
            }
        });
        for record in &self.escrows {
            if votes.next() != Some((record.tx, record.effects_hash, record.settled)) {
                return Err(AmxError::State(
                    "native AMX escrow lost its matching Yes vote",
                ));
            }
            if record.leg.amount.is_zero()
                || record.leg.source.scope() != &AssetBalanceScope::Dataspace(ds)
                || record.leg.source.account() == &record.leg.destination
                || record.custody != self.custody
                || record.custody == *record.leg.source.account()
                || record.custody == record.leg.destination
                || record
                    .leg
                    .retail_assessment
                    .as_ref()
                    .is_some_and(|assessment| {
                        assessment.account_id != *record.leg.source.account()
                            || assessment.qualifying_payments != 1
                    })
            {
                return Err(AmxError::State(
                    "native AMX escrow has invalid local monetary scope",
                ));
            }
            if record.effects_hash != native_transfer_effects_hash(&record.leg)? {
                return Err(AmxError::State(
                    "native AMX escrow effects do not bind its complete monetary leg",
                ));
            }
        }
        if votes.next().is_some() {
            return Err(AmxError::State(
                "native AMX Yes vote lost its original escrow",
            ));
        }
        Ok(())
    }
}

mod leg_decode;
pub use leg_decode::{
    AllocatedAmxTransferLegV1, AmxLegDecodeErrorV1, CompletedAmxTransferLegDecodeV1,
    PendingAmxTransferLegDecodeV1,
};
