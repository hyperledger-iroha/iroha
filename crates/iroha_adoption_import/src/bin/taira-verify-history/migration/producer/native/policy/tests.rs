//! Synthetic policy inputs only. Never read an operational checkpoint or key.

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
