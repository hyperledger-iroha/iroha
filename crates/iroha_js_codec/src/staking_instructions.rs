//! Strict native JSON projections for public-lane staking and treasury rewards.
//!
//! The model owns quantities, hashes, signatures, and canonical account strings.
//! Core separately verifies consent, custody, election readiness, and authority.
//!
//! Heights, revisions and custom metadata counters can be full
//! `u64` values. They are raw JSON integer tokens here, as in
//! `RegisterDataspaceAssetDefinition`. JavaScript reads and writes those tokens as `BigInt`
//! and refuses an unsafe `number` before it reaches this boundary.

use iroha_data_model::isi::{InstructionBox, staking::*};
use norito::json::{self, Value};

use crate::{CodecError, CodecResult};

// Preserve both bounded and commission-only terms at the signing boundary.
// Core checks the selected registration rule and the nominator's full consent.
fn validate_delegation_contract(instruction: &InstructionBox) -> CodecResult<()> {
    let typed = instruction.as_any();
    let metadata = if let Some(candidate) = typed.downcast_ref::<RegisterPublicLaneCandidate>() {
        &candidate.registration.metadata
    } else if let Some(registration) = typed.downcast_ref::<RegisterPublicLaneValidator>() {
        &registration.metadata
    } else if let Some(bond) = typed.downcast_ref::<BondPublicLaneStake>() {
        &bond.metadata
    } else {
        return Ok(());
    };
    iroha_data_model::nexus::DelegationContract::read(metadata).map_err(crate::codec_error)?;
    Ok(())
}

macro_rules! staking_codec {
    ($($ty:ident),+ $(,)?) => {
        pub fn from_json(value: &Value) -> Option<CodecResult<InstructionBox>> {
            let Value::Object(fields) = value else { return None; };
            $(if let Some(payload) = fields.get(stringify!($ty)) {
                return Some((|| {
                    crate::exact_json_object_fields(value, &[stringify!($ty)], "staking instruction envelope")?;
                    let instruction: $ty = crate::strict_typed_instruction(payload, stringify!($ty))?;
                    let instruction = instruction.into();
                    validate_delegation_contract(&instruction)?;
                    Ok(instruction)
                })());
            })+
            None
        }
        pub fn to_json(instruction: &InstructionBox) -> Option<CodecResult<Value>> {
            $(if let Some(typed) = instruction.as_any().downcast_ref::<$ty>() {
                return Some((|| {
                    let payload = json::to_value(typed).map_err(crate::codec_error)?;
                    let decoded: $ty = crate::strict_typed_instruction(&payload, stringify!($ty))?;
                    if norito::encode_canonical(typed).map_err(crate::codec_error)?
                        != norito::encode_canonical(&decoded).map_err(crate::codec_error)? {
                        return Err(CodecError::failure("staking JSON changes canonical Norito bytes"));
                    }
                    Ok(crate::instruction_envelope(stringify!($ty), payload))
                })());
            })+
            None
        }
        pub fn is_staking_instruction(instruction: &InstructionBox) -> bool {
            false $(|| instruction.as_any().is::<$ty>())+
        }
    };
}
staking_codec!(
    RegisterPublicLaneCandidate,
    RegisterPublicLaneValidator,
    RebindPublicLaneValidatorPeer,
    ActivatePublicLaneValidator,
    ExitPublicLaneValidator,
    BondPublicLaneStake,
    SchedulePublicLaneUnbond,
    FinalizePublicLaneUnbond,
    SlashPublicLaneValidator,
    ClaimPublicLaneRewards,
);

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, SignatureOf};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        asset::{AssetDefinitionId, AssetId},
        nexus::{
            DelegationContract, DelegationTerms, PublicLaneMonetaryPlanV1,
            PublicLaneMonetaryPreconditionV1, PublicLaneMonetaryRegistrationV1,
            PublicLaneMonetaryScopeV1,
        },
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata, peer::PeerId, topology::LaneId};
    use iroha_primitives::numeric::Quantity;

    fn candidate() -> RegisterPublicLaneCandidate {
        let account_key = KeyPair::try_from_seed(vec![0x71; 32], Algorithm::Ed25519).unwrap();
        let peer_key = KeyPair::try_from_seed(vec![0x72; 32], Algorithm::BlsNormal).unwrap();
        let owner = AccountId::new(account_key.public_key().clone());
        let escrow_key = KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Ed25519).unwrap();
        let escrow = AccountId::new(escrow_key.public_key().clone());
        let definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("staking", "universal").unwrap(),
            "coin".parse().unwrap(),
        );
        let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"codec-candidate-network",
        )));
        let monetary_plan = PublicLaneMonetaryPlanV1 {
            network_scope: PublicLaneMonetaryScopeV1::Network(network_id),
            valid_until_height: 100,
            source_asset: AssetId::new(definition.clone(), owner.clone()),
            destination_asset: AssetId::new(definition, escrow),
            amount: Quantity::from(1000_u64),
            precondition: PublicLaneMonetaryPreconditionV1::Registration(
                PublicLaneMonetaryRegistrationV1 {
                    activation_height: 101,
                },
            ),
        };
        let registration = RegisterPublicLaneValidator::new(
            LaneId::new(42),
            owner.clone(),
            PeerId::new(peer_key.public_key().clone()),
            owner.clone(),
            Quantity::from(1000_u64),
            Metadata::default(),
            monetary_plan,
        );
        let payload = PublicLaneCandidateAuthorization::new(network_id, registration.clone(), 101);
        RegisterPublicLaneCandidate {
            registration,
            activation_height: 101,
            proof_of_possession: iroha_crypto::bls_normal_pop_prove(peer_key.private_key())
                .unwrap(),
            peer_signature: SignatureOf::try_new(peer_key.private_key(), &payload).unwrap(),
        }
    }

    #[test]
    fn staking_candidate_json_and_frame_preserve_exact_native_consent() {
        let original: InstructionBox = candidate().into();
        let json = crate::instruction_to_json_value(&original).unwrap();
        let restored = crate::value_to_instruction(json.clone()).unwrap();
        assert_eq!(
            norito::encode_canonical(&original).unwrap(),
            norito::encode_canonical(&restored).unwrap()
        );
        assert!(is_staking_instruction(&restored));
        let text = norito::json::to_json(&json).unwrap();
        let frame = crate::encode_instruction_frame(&text, 753).unwrap();
        let decoded = crate::decode_instruction_frame(&frame, 753).unwrap();
        assert_eq!(norito::json::from_str::<Value>(&decoded).unwrap(), json);
    }

    #[test]
    fn staking_json_rejects_manual_reward_publication() {
        let value = norito::json!({"RecordPublicLaneRewards": {}});
        assert!(from_json(&value).is_none());
        assert!(crate::value_to_instruction(value).is_err());
    }

    #[test]
    fn staking_json_rejects_unknown_fields() {
        let original: InstructionBox = candidate().into();
        let mut value = crate::instruction_to_json_value(&original).unwrap();
        let Value::Object(fields) = &mut value else {
            unreachable!()
        };
        let Value::Object(payload) = fields.get_mut("RegisterPublicLaneCandidate").unwrap() else {
            unreachable!()
        };
        payload.insert("unexpected".into(), Value::Bool(true));
        assert!(crate::value_to_instruction(value).is_err());
    }

    #[test]
    fn staking_json_rejects_invalid_commission_metadata() {
        let mut candidate = candidate();
        candidate
            .registration
            .metadata
            .insert(DelegationTerms::COMMISSION.parse().unwrap(), 10_001_u32);
        let value = crate::instruction_to_json_value(&candidate.into()).unwrap();
        assert!(crate::value_to_instruction(value).is_err());
    }

    #[test]
    fn staking_json_preserves_bounded_delegation_and_rejects_invalid_terms() {
        let registration = |limit: u64, commission: u32| {
            let mut typed = candidate().registration;
            typed
                .metadata
                .insert(DelegationContract::LIMIT.parse().unwrap(), limit);
            typed
                .metadata
                .insert(DelegationContract::COMMISSION.parse().unwrap(), commission);
            crate::instruction_to_json_value(&typed.into()).unwrap()
        };
        let instruction = crate::value_to_instruction(registration(u64::MAX, 9_999)).unwrap();
        let restored = instruction
            .as_any()
            .downcast_ref::<RegisterPublicLaneValidator>()
            .unwrap();
        assert_eq!(
            DelegationContract::read(&restored.metadata).unwrap(),
            Some(DelegationContract {
                limit_xor_minor: Some(u64::MAX),
                commission_bps: 9_999,
            })
        );
        assert!(crate::value_to_instruction(registration(0, 0)).is_err());
        assert!(crate::value_to_instruction(registration(u64::MAX, 10_000)).is_err());
    }

    #[test]
    fn staking_json_preserves_every_u64_as_an_exact_integer_token() {
        let registration = |counter: u64, height: u64| {
            let mut registration = candidate().registration;
            registration
                .metadata
                .insert("counter".parse().unwrap(), counter);
            registration
                .metadata
                .insert(DelegationTerms::COMMISSION.parse().unwrap(), 10_000_u32);
            registration.monetary_plan.valid_until_height = height;
            registration
        };
        for value in [
            1,
            crate::json_u64::MAX_SAFE_INTEGER,
            crate::json_u64::MAX_SAFE_INTEGER + 2,
            u64::MAX,
        ] {
            let typed = registration(value, value);
            let original: InstructionBox = typed.clone().into();
            let frame = norito::encode_canonical(&original).unwrap();
            let text = crate::decode_instruction_frame(&frame, 753).unwrap();
            assert!(text.contains(&format!(r#""counter":{value}"#)));
            assert!(text.contains(&format!(r#""valid_until_height":{value}"#)));
            assert_eq!(crate::encode_instruction_frame(&text, 753).unwrap(), frame);
            let restored = crate::instruction_from_json(&text).unwrap();
            let restored = restored
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
                .unwrap();
            assert_eq!(*restored, typed);
            assert_eq!(
                DelegationTerms::read(&restored.metadata)
                    .unwrap()
                    .unwrap()
                    .commission_bps,
                10_000
            );
        }

        // A height has one spelling: an unsigned 64-bit integer token.
        let original: InstructionBox = registration(1, u64::MAX).into();
        let text =
            norito::json::to_json(&crate::instruction_to_json_value(&original).unwrap()).unwrap();
        let height = format!(r#""valid_until_height":{}"#, u64::MAX);
        assert_eq!(text.matches(&height).count(), 1);
        for invalid in [
            "18446744073709551616",
            "-1",
            "1.0",
            "1e3",
            r#""18446744073709551615""#,
        ] {
            let altered = text.replace(&height, &format!(r#""valid_until_height":{invalid}"#));
            assert!(
                crate::encode_instruction_frame(&altered, 753).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn staking_candidate_json_requires_the_complete_signed_monetary_plan() {
        let candidate = candidate();
        let original: InstructionBox = candidate.clone().into();
        let value = crate::instruction_to_json_value(&original).unwrap();
        for replacement in [
            None,
            Some(Value::Null),
            Some(Value::Object(json::Map::new())),
        ] {
            let mut altered = value.clone();
            let registration = altered
                .as_object_mut()
                .unwrap()
                .get_mut("RegisterPublicLaneCandidate")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .get_mut("registration")
                .unwrap()
                .as_object_mut()
                .unwrap();
            registration.remove("monetary_plan");
            if let Some(replacement) = replacement {
                registration.insert("monetary_plan".into(), replacement);
            }
            assert!(crate::value_to_instruction(altered).is_err());
        }
        let restored = crate::value_to_instruction(value).unwrap();
        let restored = restored
            .as_any()
            .downcast_ref::<RegisterPublicLaneCandidate>()
            .unwrap();
        assert_eq!(
            restored.registration.monetary_plan,
            candidate.registration.monetary_plan
        );
        let PublicLaneMonetaryScopeV1::Network(network_id) =
            restored.registration.monetary_plan.network_scope
        else {
            panic!("candidate must authorize its exact network");
        };
        let mut authorization = PublicLaneCandidateAuthorization::new(
            network_id,
            restored.registration.clone(),
            restored.activation_height,
        );
        restored
            .peer_signature
            .verify(restored.registration.peer_id.public_key(), &authorization)
            .unwrap();
        authorization.registration.monetary_plan.destination_asset = authorization
            .registration
            .monetary_plan
            .source_asset
            .clone();
        assert!(
            restored
                .peer_signature
                .verify(restored.registration.peer_id.public_key(), &authorization)
                .is_err()
        );
    }
}
