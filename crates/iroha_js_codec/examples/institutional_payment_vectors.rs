//! Emit genuine native codec vectors, not policy selection, fee review or execution evidence.
//! Run only in the coordinated institutional build lane; stdout is the complete JSON artifact.
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, MultisigMember, MultisigPolicy, address::ChainDiscriminantGuard},
    asset::{AssetDefinitionId, AssetId},
    institutional_fee::*,
    isi::{InstructionBox, institutional_fee::*},
    runtime::{
        definition::{BindingV1, DefinitionId},
        lifecycle::ExpectationV1,
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigInstructionBox, MultisigProposalId, MultisigProposalNonce,
    MultisigPropose, MultisigSpec,
};
use iroha_model_base::{domain::DomainId, name::Name};
use norito::json::{self, Value};
use std::{
    collections::BTreeMap,
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    str::FromStr,
    time::Duration,
};
fn key(n: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![n; 32], Algorithm::Ed25519).unwrap()
}
fn account(n: u8) -> AccountId {
    AccountId::new(key(n).public_key().clone())
}
fn value<T: json::JsonSerialize>(value: &T) -> Value {
    json::to_value(value).unwrap()
}
fn signed_vector(
    network: NetworkId,
    prefix: u16,
    now: u64,
    name: &str,
    instruction: InstructionBox,
    signer: u8,
) -> Value {
    let json = iroha_js_codec::instruction_to_json_value(&instruction).unwrap();
    let text = json::to_json(&json).unwrap();
    let mut builder = TransactionBuilder::new(
        network,
        account(signer),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([instruction]);
    builder.set_creation_time(Duration::from_millis(now));
    builder.set_nonce(NonZeroU32::new(7).unwrap());
    builder.set_ttl(Duration::from_millis(60_000));
    let payload = builder.encode_payload();
    let payload_hash = builder.payload_hash_bytes();
    let signature = Signature::try_new(key(signer).private_key(), &payload_hash).unwrap();
    let signed = builder.sign(key(signer).private_key());
    Value::Object(json::Map::from_iter([
        ("name".into(), value(&name)),
        ("instruction".into(), json),
        (
            "instruction_frame_hex".into(),
            value(&hex::encode(
                iroha_js_codec::encode_instruction_frame(&text, prefix).unwrap(),
            )),
        ),
        (
            "instruction_archive_hex".into(),
            value(&hex::encode(
                iroha_js_codec::encode_instruction_archive(&text, prefix).unwrap(),
            )),
        ),
        ("authority".into(), value(&account(signer))),
        ("payload_hex".into(), value(&hex::encode(payload))),
        ("payload_hash_hex".into(), value(&hex::encode(payload_hash))),
        (
            "signature_hex".into(),
            value(&hex::encode(signature.payload())),
        ),
        ("signing_public_key".into(), value(key(signer).public_key())),
        (
            "signed_transaction_wire_hex".into(),
            value(&hex::encode(signed.encode_wire_v1().unwrap())),
        ),
        (
            "pipeline_hash_hex".into(),
            value(&hex::encode(signed.hash_as_entrypoint().as_ref())),
        ),
        (
            "signed_transaction_norito_frame_hex".into(),
            value(&hex::encode(norito::encode_canonical(&signed).unwrap())),
        ),
    ]))
}
fn main() {
    let prefix = 0x2f1;
    let _prefix = ChainDiscriminantGuard::enter(prefix);
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"institutional-native-codec-vector-network",
    )));
    let payer = AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            [1, 2]
                .map(|n| MultisigMember::new(key(n).public_key().clone(), 1).unwrap())
                .to_vec(),
        )
        .unwrap(),
    );
    let asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("fixtures", "institutional").unwrap(),
        Name::from_str("fee").unwrap(),
    );
    let source = AssetId::new(asset.clone(), payer.clone());
    let now = 1_793_451_601_000u64;
    let selector = InstitutionalFeeWindowPolicyV1 {
        schema_version: 1,
        network_id: network,
        max_approval_window_ms: INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS,
        institutional_multisig_accounts: vec![payer.clone()],
    };
    selector.validate().unwrap();
    let terms = InstitutionalFeeTermsV1 {
        schema_version: 1,
        network_id: network,
        selector_definition_id: selector_descriptor_v1(&selector).unwrap().id().unwrap(),
        selector_hash: selector.selector_hash().unwrap(),
        execution_expectation: ExpectationV1 {
            bindings: vec![BindingV1 {
                wire_id: "iroha.institutional_fee.propose_payment.v1".into(),
                interface: DefinitionId([5; 32]),
                implementation: DefinitionId([6; 32]),
            }],
            services_profile: DefinitionId([2; 32]),
            kernel: DefinitionId([3; 32]),
            commitment_profile: DefinitionId([4; 32]),
            definitions: vec![DefinitionId([7; 32]), DefinitionId([8; 32])],
            exact_bindings: true,
        },
        account_id: payer.clone(),
        multisig_spec_hash: Hash::new(b"non-authorizing-structural-spec-vector"),
        source_asset_id: source.clone(),
        destination_account_id: account(3),
        principal_minor_units: 100,
        fee_source_asset_id: source,
        fee_destination_asset_id: AssetId::new(asset, account(4)),
        pricing_policy_hash: Hash::new(b"non-authorizing-price-vector"),
        pricing_policy_revision: 1,
        billing_month_start_ms: iroha_data_model::validation_fee::honiara_month_bounds(now)
            .unwrap()
            .0,
        fee_minor_units: 10,
        expires_at_ms: now + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS,
    };
    terms.validate().unwrap();
    let terms_hash = terms.terms_hash().unwrap();
    let nonce = [11; 32];
    let proposal_id = institutional_proposal_id_v1(&network, &payer, &nonce).unwrap();
    let instructions: Vec<(&str, InstructionBox, bool)> = vec![
        (
            "ProposeInstitutionalPaymentV1",
            ProposeInstitutionalPaymentV1 {
                proposal_nonce: nonce,
                terms: terms.clone(),
            }
            .into(),
            true,
        ),
        (
            "ApproveInstitutionalPaymentV1",
            ApproveInstitutionalPaymentV1 {
                account_id: payer.clone(),
                proposal_id,
                terms_hash,
            }
            .into(),
            true,
        ),
        (
            "CancelInstitutionalPaymentV1",
            CancelInstitutionalPaymentV1 {
                account_id: payer.clone(),
                proposal_id,
                terms_hash,
            }
            .into(),
            false,
        ),
    ];
    let mut rows = Vec::new();
    for (name, instruction, standalone_member_signature) in instructions {
        let json = iroha_js_codec::instruction_to_json_value(&instruction).unwrap();
        let text = json::to_json(&json).unwrap();
        let mut row = json::Map::from_iter([
            ("name".into(), value(&name)),
            ("instruction".into(), json),
            (
                "instruction_frame_hex".into(),
                value(&hex::encode(
                    iroha_js_codec::encode_instruction_frame(&text, prefix).unwrap(),
                )),
            ),
            (
                "instruction_archive_hex".into(),
                value(&hex::encode(
                    iroha_js_codec::encode_instruction_archive(&text, prefix).unwrap(),
                )),
            ),
            (
                "standalone_member_signature".into(),
                value(&standalone_member_signature),
            ),
        ]);
        if standalone_member_signature {
            let signer = if name.starts_with("Approve") { 2 } else { 1 };
            let mut builder = TransactionBuilder::new(
                network,
                account(signer),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([instruction]);
            builder.set_creation_time(Duration::from_millis(now));
            builder.set_nonce(NonZeroU32::new(7).unwrap());
            builder.set_ttl(Duration::from_millis(60_000));
            let payload = builder.encode_payload();
            let payload_hash = builder.payload_hash_bytes();
            let signature = Signature::try_new(key(signer).private_key(), &payload_hash).unwrap();
            let signed = builder.sign(key(signer).private_key());
            row.insert(
                "signed_transaction_wire_hex".into(),
                value(&hex::encode(signed.encode_wire_v1().unwrap())),
            );
            row.insert(
                "pipeline_hash_hex".into(),
                value(&hex::encode(signed.hash_as_entrypoint().as_ref())),
            );
            row.insert("authority".into(), value(&account(signer)));
            row.insert("payload_hex".into(), value(&hex::encode(payload)));
            row.insert("payload_hash_hex".into(), value(&hex::encode(payload_hash)));
            row.insert(
                "signature_hex".into(),
                value(&hex::encode(signature.payload())),
            );
            row.insert("signing_public_key".into(), value(key(signer).public_key()));
            row.insert(
                "signed_transaction_norito_frame_hex".into(),
                value(&hex::encode(norito::encode_canonical(&signed).unwrap())),
            );
        }
        rows.push(Value::Object(row));
    }
    // The cancellation original is carried by actual native multisig types, never signed
    // directly as a multisig account by one key. The two ordinary signed transactions below
    // are codec inputs for the quorum corridor; they do not fabricate chain execution proof.
    let cancel_instructions = vec![InstructionBox::from(CancelInstitutionalPaymentV1 {
        account_id: payer.clone(),
        proposal_id,
        terms_hash,
    })];
    let cancel_nonce = MultisigProposalNonce::new([22; 32]).unwrap();
    let cancel_occurrence = MultisigProposalId::derive(&network, &payer, &cancel_nonce);
    let cancel_instructions_hash = HashOf::new(&cancel_instructions);
    let cancel_propose: InstructionBox = MultisigInstructionBox::Propose(MultisigPropose::new(
        payer.clone(),
        cancel_nonce,
        cancel_instructions,
        Some(NonZeroU64::new(INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS).unwrap()),
    ))
    .into();
    let cancel_approve: InstructionBox = MultisigInstructionBox::Approve(MultisigApprove::new(
        payer.clone(),
        cancel_occurrence,
        cancel_instructions_hash,
    ))
    .into();
    let spec = MultisigSpec::new(
        BTreeMap::from([(account(1), 1), (account(2), 1)]),
        NonZeroU16::new(2).unwrap(),
        NonZeroU64::new(INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS).unwrap(),
    );
    let cancel_corridor = Value::Object(json::Map::from_iter([
        ("account_id".into(), value(&payer)),
        ("multisig_spec".into(), value(&spec)),
        (
            "multisig_spec_canonical_frame_hex".into(),
            value(&hex::encode(norito::encode_canonical(&spec).unwrap())),
        ),
        ("proposal_id".into(), value(&cancel_occurrence.to_string())),
        (
            "instructions_hash_hex".into(),
            value(&hex::encode(cancel_instructions_hash.as_ref())),
        ),
        (
            "propose".into(),
            signed_vector(
                network,
                prefix,
                now,
                "MultisigPropose(CancelInstitutionalPaymentV1)",
                cancel_propose,
                1,
            ),
        ),
        (
            "approve".into(),
            signed_vector(
                network,
                prefix,
                now + 1,
                "MultisigApprove(CancelInstitutionalPaymentV1)",
                cancel_approve,
                2,
            ),
        ),
    ]));
    let out = Value::Object(json::Map::from_iter([
        (
            "schema".into(),
            value(&"iroha.institutional_payment.native_codec_vectors.v1"),
        ),
        (
            "qualification".into(),
            value(
                &"native serialization only; no governed selection, verified quote or executed payment",
            ),
        ),
        ("network_prefix".into(), value(&prefix)),
        ("network_id".into(), value(&network)),
        (
            "execution_expectation_hash_domain_hex".into(),
            value(&hex::encode(
                INSTITUTIONAL_EXECUTION_EXPECTATION_HASH_DOMAIN_V1,
            )),
        ),
        (
            "execution_expectation_hash_hex".into(),
            value(&hex::encode(
                institutional_execution_expectation_hash_v1(&terms.execution_expectation)
                    .unwrap()
                    .as_ref(),
            )),
        ),
        ("terms".into(), value(&terms)),
        ("vectors".into(), Value::Array(rows)),
        ("cancellation_quorum_corridor".into(), cancel_corridor),
    ]));
    println!("{}", json::to_json(&out).unwrap());
}
