//! Synthetic policy inputs and the public signed origin only. No operational checkpoint or key.

use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{AccountController, AccountId},
    alias_setup::AliasDataspaceBootstrapGrantV1,
    block::consensus::{RootFeeExemptions, RootFeePolicy, SumeragiGenesisContextParameters},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    nexus::{DataSpaceRetirementsV1, RetiredDataSpaceV1},
    parameter::{
        CustomParameter, Parameter, Parameters,
        system::{
            ConsensusFingerprint, ConsensusHandshakeMetadata, SumeragiConsensusMode,
            SumeragiNposParameters,
        },
    },
    sumeragi_lanes::{SumeragiLanePolicy, SumeragiLaneRoute},
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::json::Json;

fn wrap(current: &str, previous: Option<&str>) -> String {
    let undo = previous.map_or_else(
        || "null".to_owned(),
        |value| format!(r#"{{"value":{value}}}"#),
    );
    format!(r#"{{"revert":{undo},"blocks":{current}}}"#)
}

#[test]
fn nexus_updates_only_direct_lane_labels_in_both_versions() {
    let current = nexus::test_image();
    let prior = current.replace("merkle_sha256", "prior");
    let retire = |s: &str| s.replace("sorafs_por_blake3", "merkle_sha256");
    let raw = wrap(&retire(&current), Some(&retire(&prior)));
    assert_eq!(
        convert("nexus_runtime", &raw, &Addresses::new()).unwrap(),
        wrap(&current, Some(&prior))
    );
    assert_eq!(
        convert(
            "nexus_runtime",
            &wrap(&retire(&current), None),
            &Addresses::new()
        )
        .unwrap(),
        wrap(&current, None)
    );
    for damaged in [
        prior.clone(),
        retire(&prior).replace("merkle_sha256", "other"),
        retire(&prior).replace(r#""version":6"#, r#""version":5"#),
        retire(&prior).replace(r#""lane_count":1"#, r#""lane_count":0"#),
        retire(&prior).replace(
            r#""proof_scheme":"#,
            r#""proof_scheme":null,"proof_scheme":"#,
        ),
        retire(&prior).replace(r#""lane_count":"#, r#""another":1,"lane_count":"#),
    ] {
        assert!(
            convert(
                "nexus_runtime",
                &wrap(&retire(&current), Some(&damaged)),
                &Addresses::new()
            )
            .is_err()
        );
    }
}

fn fixture(seed: u8) -> (String, String, Addresses) {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
        .public_key()
        .clone();
    let owner = AccountId::new(key.clone());
    let current = owner.to_string();
    let controller = AccountController::single(key);
    let retired = retired_literal(
        &predecessor_id_bytes(&controller).unwrap(),
        TAIRA_DISCRIMINANT,
    )
    .unwrap();
    let mut params = Parameters::default();
    let npos = SumeragiNposParameters::default();
    let signed = ConsensusHandshakeMetadata {
        mode: SumeragiConsensusMode::Npos,
        block_cadence_ms: params.sumeragi().block_cadence_ms(),
        wire_protocol_version: u32::from(iroha_data_model::sumeragi::PROTOCOL_VERSION),
        consensus_fingerprint: ConsensusFingerprint::new([5; 32]),
        sumeragi_context: SumeragiGenesisContextParameters::recommended(),
    };
    let fees = RootFeePolicy {
        fee_asset_id: npos.xor_asset_definition_id().clone(),
        fee_sink_account_id: owner.clone(),
        sponsor_vault_custody_account_id: owner.clone(),
        successful_claim_fee_exempt_authorities: RootFeeExemptions::new(),
        base_fee: "0.0123".parse().unwrap(),
        per_byte_fee: "0.01".parse().unwrap(),
        per_instruction_fee: "0.02".parse().unwrap(),
        per_gas_unit_fee: "0.000001".parse().unwrap(),
    };
    let mut lanes =
        SumeragiLanePolicy::for_chain(params.sumeragi().clone(), signed.sumeragi_context.da_layout);
    for authority in [current.as_str(), "driver@public", "*@public"] {
        lanes.routes.push(SumeragiLaneRoute {
            lane: LaneId::SINGLE,
            account: Some(authority.to_owned()),
            instruction: None,
        });
    }
    let grant = AliasDataspaceBootstrapGrantV1::try_new("driver", owner.clone()).unwrap();
    let spaces = DataSpaceRetirementsV1 {
        version: 1,
        retired: vec![RetiredDataSpaceV1 {
            dataspace_id: DataSpaceId::new(12),
            alias: "retired".to_owned(),
            owner: owner.clone(),
            ownership_generation: 2,
            lanes: vec![LaneId::new(1)],
            retirement_height: 42,
        }],
    };
    for custom in [
        npos.into_custom_parameter(),
        CustomParameter::new(
            "consensus_handshake_meta".parse().unwrap(),
            Json::new(signed),
        ),
        CustomParameter::new("ivm_gas_tech_account_id".parse().unwrap(), Json::new(owner)),
        fees.into_custom_parameter().unwrap(),
        lanes.into_custom_parameter(),
        grant.into_custom_parameter().unwrap(),
        spaces.into_custom_parameter().unwrap(),
    ] {
        params.set_parameter(Parameter::Custom(custom));
    }
    params.set_parameter(
        CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519])
            .unwrap()
            .into_parameter()
            .unwrap(),
    );
    let native = write(&params).unwrap();
    let source = native.replace(&current, &retired);
    assert_ne!(native, source);
    (source, native, Addresses::from([(retired, current)]))
}

fn staking_fixture(seed: u8, use_origin: bool) -> String {
    let (_, native, _) = fixture(seed);
    let mut params: Parameters = json::from_str(&native).unwrap();
    let original = staking::synthetic();
    let mut signed: ConsensusHandshakeMetadata = json::from_str(
        params
            .custom()
            .get_by_name("consensus_handshake_meta")
            .unwrap()
            .payload()
            .get(),
    )
    .unwrap();
    signed.sumeragi_context.nexus_amx_context_hash = original.context;
    params.set_parameter(Parameter::Custom(CustomParameter::new(
        "consensus_handshake_meta".parse().unwrap(),
        Json::new(signed),
    )));
    if use_origin {
        let mut fees = RootFeePolicy::from_parameters(&params).unwrap().unwrap();
        fees.fee_asset_id = original.policy.stake_asset_id;
        fees.fee_sink_account_id = original.policy.slash_sink_account_id;
        fees.sponsor_vault_custody_account_id = original.policy.stake_escrow_account_id;
        params.set_parameter(Parameter::Custom(fees.into_custom_parameter().unwrap()));
    }
    write(&params).unwrap()
}

#[test]
fn staking_recovery_is_separate_from_conversion_and_never_overwrites_a_committed_rule() {
    use iroha_data_model::{asset::AssetId, block::consensus::PublicLaneStakingPolicy};
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let original = staking::synthetic();
    let native = staking_fixture(7, true);
    let current: Parameters = json::from_str(&native).unwrap();
    let fee = RootFeePolicy::from_parameters(&current).unwrap().unwrap();
    let escrow = AssetId::new(fee.fee_asset_id.clone(), fee.fee_sink_account_id.clone());
    let mapped = wrap(&native, Some(&native));
    assert!(PublicLaneStakingPolicy::from_parameters(&current).is_err());
    let draft = review_staking(&mapped, &escrow, &original).unwrap();
    let text = parameters::review_staking(&native, &escrow, &original).unwrap();
    assert_eq!(draft, wrap(&text, Some(&text)));
    let decoded: Parameters = json::from_str(&text).unwrap();
    let policy = PublicLaneStakingPolicy::from_parameters(&decoded).unwrap();
    assert_eq!(
        policy.min_validator_stake,
        iroha_primitives::numeric::Quantity::from(1u64)
    );
    assert_eq!(policy.max_stake_shares_per_validator.get(), 256);
    assert_eq!(policy.max_pending_unbonds_per_share.get(), 8);
    assert_eq!(policy.max_slash_bps, 10_000);
    assert_eq!(policy.unbonding_delay_ms, 1_814_400_000);
    assert_eq!(policy.stake_asset_id, fee.fee_asset_id);
    assert_eq!(
        policy.stake_escrow_account_id,
        fee.sponsor_vault_custody_account_id
    );
    assert_eq!(policy.slash_sink_account_id, fee.fee_sink_account_id);
    let mut expected = current;
    expected.set_parameter(Parameter::Custom(policy.into_custom_parameter().unwrap()));
    assert_eq!(expected, decoded);
    assert_eq!(review_staking(&draft, &escrow, &original), Err(1304));
    assert_eq!(
        review_staking(&wrap(&native, Some(&text)), &escrow, &original),
        Err(1304)
    );
    assert_eq!(mapped, wrap(&native, Some(&native)));
    assert_eq!(
        review_staking(&wrap(&native, None), &escrow, &original).unwrap(),
        wrap(&text, None)
    );
}

#[test]
fn commission_checks_both_signed_staking_images_even_for_a_valid_replacement() {
    use iroha_data_model::asset::AssetId;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let old = staking_fixture(5, true);
    let original = staking::synthetic();
    let policy = &original.policy;
    let escrow = AssetId::new(
        policy.stake_asset_id.clone(),
        policy.stake_escrow_account_id.clone(),
    );
    let new = parameters::review_staking(&old, &escrow, &original).unwrap();
    let source = wrap(&old, Some(&old));
    let target = wrap(&new, Some(&new));
    verify_staking_transition(&source, &target, &original).unwrap();
    verify_staking_transition(&wrap(&old, None), &wrap(&new, None), &original).unwrap();
    let mut altered = policy.clone();
    altered.unbonding_delay_ms -= 1;
    let mut fields: Parameters = json::from_str(&new).unwrap();
    fields.set_parameter(Parameter::Custom(altered.into_custom_parameter().unwrap()));
    let replacement = write(&fields).unwrap();
    for wrong in [&old, &replacement] {
        assert_eq!(
            verify_staking_transition(&source, &wrap(wrong, Some(&new)), &original),
            Err(1319)
        );
        assert_eq!(
            verify_staking_transition(&source, &wrap(&new, Some(wrong)), &original),
            Err(1319)
        );
    }
    assert_eq!(
        verify_staking_transition(&wrap(&old, Some(&new)), &target, &original),
        Err(1304)
    );
    let (_, foreign, _) = fixture(6);
    assert_eq!(
        verify_staking_transition(&wrap(&foreign, None), &target, &original),
        Err(1301)
    );
}

#[test]
fn staking_recovery_rejects_different_context_custody_or_asset_in_either_image() {
    use iroha_data_model::asset::{AssetDefinitionId, AssetId};
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let original = staking::synthetic();
    let native = staking_fixture(2, true);
    let other = staking_fixture(3, false);
    let current: Parameters = json::from_str(&native).unwrap();
    let fee = RootFeePolicy::from_parameters(&current).unwrap().unwrap();
    let escrow = AssetId::new(fee.fee_asset_id.clone(), fee.fee_sink_account_id.clone());
    let wrong = AssetId::new(
        AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::parse_fully_qualified("app.acme").unwrap(),
            "different".parse().unwrap(),
        ),
        fee.fee_sink_account_id,
    );
    assert_eq!(
        review_staking(&wrap(&native, None), &wrong, &original),
        Err(1306)
    );
    let (_, wrong_context, _) = fixture(2);
    assert_eq!(
        review_staking(&wrap(&native, Some(&wrong_context)), &escrow, &original),
        Err(1301)
    );
    for bad in [wrap(&native, Some(&other)), wrap(&other, Some(&native))] {
        assert_eq!(review_staking(&bad, &escrow, &original), Err(1306));
    }
    assert!(review_staking(&wrap(&native, Some("{}")), &escrow, &original).is_err());
}

#[test]
fn parameters_keep_fees_owners_grants_routes_and_npos_through_rollback() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (before, current, mut addresses) = fixture(4);
    let (undo, previous, owners) = fixture(7);
    let source = wrap(&before, Some(&undo));
    assert!(convert("parameters", &source, &addresses).is_err());
    addresses.extend(owners);
    assert_eq!(
        convert("parameters", &source, &addresses).unwrap(),
        wrap(&current, Some(&previous))
    );
    assert_eq!(
        convert("parameters", &wrap(&before, None), &addresses).unwrap(),
        wrap(&current, None)
    );
    for damaged in [
        undo.replace(r#""ownership_generation":2"#, r#""ownership_generation":0"#),
        undo.replace(r#""fee_asset_id":"#, r#""other_fee":0,"fee_asset_id":"#),
        undo.replace("driver@public", "driver@@public"),
        undo.replace("consensus_handshake_meta", "unrecognized_handshake"),
        undo.replace("sumeragi_npos_parameters", "unrecognized_consensus"),
    ] {
        assert_ne!(damaged, undo);
        assert!(convert("parameters", &wrap(&before, Some(&damaged)), &addresses).is_err());
    }
}

#[test]
fn policy_refuses_unknown_cells_duplicate_members_and_unframed_undo() {
    let ids = Addresses::new();
    for name in ["parameters", "nexus_runtime"] {
        for value in [
            r#"{"revert":{},"blocks":{}}"#,
            r#"{"revert":{"value":null},"blocks":{}}"#,
            r#"{"revert":null,"blocks":{},"blocks":{}}"#,
        ] {
            assert!(convert(name, value, &ids).is_err());
        }
    }
    assert_eq!(convert("not-a-policy", "{}", &ids), Err(1018));
}
