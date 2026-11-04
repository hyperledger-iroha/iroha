//! Capture actual current native codecs; synthetic values confer no finality or fee authority.
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    runtime::{
        definition::{DefinitionId, SelectionId},
        lifecycle::RootScopeV1,
    },
};
use iroha_torii_shared::{
    institutional_projection::{
        ValidationFeeVerifiedInstitutionalProtocolV1,
        ValidationFeeVerifiedInstitutionalSelectionV1, ValidationFeeVerifiedRuntimeV1,
    },
    validation_fee_api::*,
};
use norito::{
    NoritoDeserialize, NoritoSerialize,
    json::{self, Value},
};

fn value<T: json::JsonSerialize>(value: &T) -> Value {
    json::to_value(value).unwrap()
}

fn identity<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>() -> Value {
    Value::Object(json::Map::from_iter([
        ("nominal".into(), value(&T::nominal_name())),
        ("root_hint".into(), value(&T::frame_name())),
        (
            "schema_hash".into(),
            value(&hex::encode(norito::schema::identity::frame_hash::<T>())),
        ),
    ]))
}

fn main() {
    let runtime = ValidationFeeVerifiedRuntimeV1 {
        root_scope: RootScopeV1::Universal,
        selection_id: SelectionId([0xab; 32]),
        services_profile_id: DefinitionId([0xcd; 32]),
    };
    let hash = hex::encode(Hash::new(b"serialization-only cut").as_ref());
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"serialization-only network"),
    ));
    use iroha_data_model::{
        account::{AccountId, MultisigMember, MultisigPolicy},
        institutional_fee::*,
    };
    let members = [1_u8, 2]
        .map(|seed| {
            let key = iroha_crypto::KeyPair::try_from_seed(
                vec![seed; 32],
                iroha_crypto::Algorithm::Ed25519,
            )
            .unwrap();
            MultisigMember::new(key.public_key().clone(), 1).unwrap()
        })
        .to_vec();
    let selector = InstitutionalFeeWindowPolicyV1 {
        schema_version: 1,
        network_id: network,
        max_approval_window_ms: INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS,
        institutional_multisig_accounts: vec![AccountId::new_multisig(
            MultisigPolicy::new(2, members).unwrap(),
        )],
    };
    let selected = ValidationFeeVerifiedInstitutionalProtocolV1::Selected(
        ValidationFeeVerifiedInstitutionalSelectionV1 {
            protocol_definition_id: protocol_descriptor_v1().unwrap().id().unwrap(),
            implementation_definition_id: DefinitionId([0xef; 32]),
            selector_definition_id: selector_descriptor_v1(&selector).unwrap().id().unwrap(),
            selector_hash: hex::encode(selector.selector_hash().unwrap().as_ref()),
            max_approval_window_ms: INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS.to_string(),
            institutional_multisig_accounts: selector.institutional_multisig_accounts,
        },
    );
    let projection = ValidationFeeVerifiedPolicyProjectionV2 {
        schema: VALIDATION_FEE_VERIFIED_POLICY_PROJECTION_SCHEMA_NAME.into(),
        version: 2,
        network_id: network.to_string(),
        policy_chain_genesis_hash: hash.clone(),
        registry_hash: hash.clone(),
        head_policy_version: 1,
        head_policy_hash: hash.clone(),
        current_policy: None,
        conversion_policy: None,
        runtime,
        institutional_protocol: ValidationFeeVerifiedInstitutionalProtocolV1::Inactive,
        trusted_checkpoint_height: 41,
        trusted_checkpoint_context_id: hash.clone(),
        evaluated_block_height: 42,
        evaluated_context_id: hash.clone(),
        evaluated_block_hash: hash.clone(),
        observed_ledger_tip_height: 42,
        more_available: false,
    };
    let terminal = ValidationFeeVerifiedPageV2 {
        schema: "iroha.validation_fee.verified_policy_page.v2".into(),
        version: 2,
        network_id: network.to_string(),
        trusted_checkpoint_height: "41".into(),
        trusted_checkpoint_context_id: hash.clone(),
        evaluated_block_height: "42".into(),
        evaluated_timestamp_ms: "1800000000000".into(),
        evaluated_context_id: hash.clone(),
        evaluated_block_hash: hash,
        observed_ledger_tip_height: "42".into(),
        more_available: false,
        projection: Some(projection),
    };
    let mut progress = terminal.clone();
    progress.more_available = true;
    progress.observed_ledger_tip_height = "43".into();
    progress.projection = None;
    let capture = Value::Object(json::Map::from_iter([
        (
            "schema".into(),
            value(&"iroha.validation_fee.codec_capture.v2"),
        ),
        (
            "evidence_kind".into(),
            value(&"serialization_only_synthetic_values"),
        ),
        (
            "frame_identities".into(),
            Value::Array(vec![
                identity::<ValidationFeeCurrentPolicyProofRequestV2>(),
                identity::<ValidationFeeCurrentPolicyProofV2>(),
                identity::<ValidationFeeVerifiedPolicyProjectionV2>(),
                identity::<ValidationFeeVerifiedPageV2>(),
                identity::<ValidationFeeVerifiedCurrentPolicyV1>(),
                identity::<ValidationFeeVerifiedRuntimeV1>(),
                identity::<ValidationFeeVerifiedInstitutionalProtocolV1>(),
                identity::<ValidationFeeVerifiedInstitutionalSelectionV1>(),
            ]),
        ),
        ("page_terminal".into(), value(&terminal)),
        ("page_progress".into(), value(&progress)),
        ("runtime".into(), value(&runtime)),
        ("institutional_protocol_selected".into(), value(&selected)),
    ]));
    println!("{}", json::to_json(&capture).unwrap());
}
