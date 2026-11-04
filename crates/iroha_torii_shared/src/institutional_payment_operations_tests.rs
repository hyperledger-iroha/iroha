//! Structural operational review and native payload tests; no fabricated finality or settlement.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{MultisigMember, MultisigPolicy},
    asset::{AssetDefinitionId, AssetId},
    institutional_fee::{InstitutionalFeeTermsV1, institutional_proposal_id_v1},
    runtime::{definition::DefinitionId, lifecycle::ExpectationV1},
    validation_fee::honiara_month_bounds,
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;
use iroha_model_base::{domain::DomainId, name::Name};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU16, NonZeroU64},
    str::FromStr,
};
const NOW: u64 = 1_793_451_601_000;
fn actor(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    )
}
fn fixture() -> InstitutionalProposalResolvedV1 {
    let spec = MultisigSpec::new(
        BTreeMap::from([(actor(21), 1), (actor(22), 1)]),
        NonZeroU16::new(2).unwrap(),
        NonZeroU64::new(86_400_000).unwrap(),
    );
    let payer = AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            [21, 22]
                .map(|n| {
                    MultisigMember::new(
                        actor(n).controller().single_signatory().unwrap().clone(),
                        1,
                    )
                    .unwrap()
                })
                .to_vec(),
        )
        .unwrap(),
    );
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"operation-test-network",
    )));
    let definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("fees", "validation").unwrap(),
        Name::from_str("fee").unwrap(),
    );
    let frame = norito::encode_canonical(&spec).unwrap();
    let (month, end) = honiara_month_bounds(NOW).unwrap();
    let terms = InstitutionalFeeTermsV1 {
        schema_version: 1,
        network_id: network,
        selector_definition_id: DefinitionId([1; 32]),
        selector_hash: Hash::new(b"structural-selector"),
        execution_expectation: ExpectationV1 {
            bindings: vec![],
            services_profile: DefinitionId([2; 32]),
            kernel: DefinitionId([3; 32]),
            commitment_profile: DefinitionId([4; 32]),
            definitions: vec![],
            exact_bindings: true,
        },
        account_id: payer.clone(),
        multisig_spec_hash: Hash::new(&frame),
        source_asset_id: AssetId::new(definition.clone(), payer.clone()),
        destination_account_id: actor(23),
        principal_minor_units: 100,
        fee_source_asset_id: AssetId::new(definition.clone(), payer.clone()),
        fee_destination_asset_id: AssetId::new(definition, actor(24)),
        pricing_policy_hash: Hash::new(b"structural-price"),
        pricing_policy_revision: 1,
        billing_month_start_ms: month,
        fee_minor_units: 10,
        expires_at_ms: (NOW + 86_400_000).min(end),
    };
    let original = InstitutionalFeeProposalV1 {
        schema_version: 1,
        proposal_id: institutional_proposal_id_v1(&network, &payer, &[9; 32]).unwrap(),
        proposal_nonce: [9; 32],
        terms_hash: terms.terms_hash().unwrap(),
        terms,
        original_multisig_spec: frame.clone(),
        proposer: actor(21),
        proposal_transaction_hash: Hash::new(b"structural-original-transaction"),
        proposed_at_ms: NOW,
        proposal_expires_at_ms: NOW + 86_400_000,
        approvals: BTreeSet::from([actor(21)]),
        status: InstitutionalFeeProposalStatusV1::Pending,
    };
    InstitutionalProposalResolvedV1 {
        observation: InstitutionalOperationalObservationV1 {
            schema_version: 1,
            network_id: network,
            account_id: payer,
            observed_height: "100".into(),
            observed_at_ms: NOW.to_string(),
            current_multisig_spec_base64: Some(
                base64::engine::general_purpose::STANDARD.encode(frame),
            ),
        },
        proposal: Some(original),
        cancellation: None,
    }
}
fn offered_wrapper(wrapper: &MultisigProposalValue) -> InstitutionalCancellationOriginalV1 {
    InstitutionalCancellationOriginalV1 {
        proposal_id: wrapper.proposal_id,
        instructions_hash_hex: hex::encode(HashOf::new(&wrapper.instructions).as_ref()),
        native_base64: base64::engine::general_purpose::STANDARD
            .encode(norito::encode_canonical(wrapper).unwrap()),
    }
}
fn with_wrapper(
    response: &InstitutionalProposalResolvedV1,
    wrapper: &MultisigProposalValue,
) -> InstitutionalProposalResolvedV1 {
    let mut offered = response.clone();
    offered.cancellation = Some(offered_wrapper(wrapper));
    offered
}

fn reviewed(
    response: &InstitutionalProposalResolvedV1,
) -> Result<ReviewedInstitutionalOriginalV1, String> {
    let original = response.proposal.as_ref().unwrap();
    ReviewedInstitutionalOriginalV1::from_operational_read(
        response,
        original.terms.network_id,
        &original.terms.account_id,
        original.proposal_id,
        original.terms_hash,
    )
}
fn fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), None)
}
fn nonce() -> NonZeroU32 {
    NonZeroU32::new(7).unwrap()
}
fn instructions(prepared: &PreparedInstitutionalCheckerActionV1) -> Vec<InstructionBox> {
    let builder = TransactionBuilder::decode_payload(prepared.payload()).unwrap();
    assert_eq!(builder.payload_hash_bytes(), *prepared.signing_message());
    assert_eq!(
        Hash::from(builder.hash_as_entrypoint()),
        prepared.pipeline_hash()
    );
    let payload = builder.into_payload().unwrap();
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        payload.instructions
    else {
        panic!("native instruction payload")
    };
    instructions.into_vec()
}
#[test]
fn operational_approve_keeps_exact_original_hashes_and_short_deadline() {
    let response = fixture();
    let original = response.proposal.as_ref().unwrap();
    let review = reviewed(&response).unwrap();
    let prepared = review
        .prepare_approve(actor(22), NOW + 8 * 3_600_000, nonce(), fee())
        .unwrap();
    assert_eq!(prepared.operation(), InstitutionalCheckerActionV1::Approve);
    let preimages = prepared.commitment_preimages();
    assert_eq!(
        Hash::new_from_chunks(&[
            b"iroha.institutional_fee.occurrence.v1\0",
            preimages.institutional_occurrence_frame()
        ]),
        original.proposal_id
    );
    assert!(preimages.cancellation_occurrence_frame().is_none());
    assert!(preimages.cancellation_instructions_frame().is_none());
    assert_eq!(prepared.expires_at_ms(), NOW + 8 * 3_600_000 + 60_000);
    assert_eq!(
        instructions(&prepared),
        vec![
            ApproveInstitutionalPaymentV1 {
                account_id: original.terms.account_id.clone(),
                proposal_id: original.proposal_id,
                terms_hash: original.terms_hash
            }
            .into()
        ]
    );
    assert!(
        review
            .prepare_approve(actor(21), NOW, nonce(), fee())
            .is_err()
    );
    assert!(
        review
            .prepare_approve(actor(25), NOW, nonce(), fee())
            .is_err()
    );
    assert!(
        review
            .prepare_approve(actor(22), original.terms.expires_at_ms, nonce(), fee())
            .is_err()
    );
    assert_eq!(
        review
            .prepare_approve(actor(22), original.terms.expires_at_ms - 1, nonce(), fee())
            .unwrap()
            .expires_at_ms(),
        original.terms.expires_at_ms
    );
}
#[test]
fn expired_target_can_only_prepare_exact_quorum_cancellation() {
    let response = fixture();
    let original = response.proposal.as_ref().unwrap();
    let review = reviewed(&response).unwrap();
    let now = original.terms.expires_at_ms + 1;
    let wrapper_nonce = MultisigProposalNonce::new([6; 32]).unwrap();
    let prepared = review
        .prepare_cancel_propose(actor(21), now, nonce(), wrapper_nonce, fee())
        .unwrap();
    assert_eq!(prepared.expires_at_ms(), now + 60_000);
    let wrapper = MultisigInstructionBox::try_from(&instructions(&prepared)[0]).unwrap();
    let MultisigInstructionBox::Propose(wrapper) = wrapper else {
        panic!("actual native multisig wrapper")
    };
    assert_eq!(
        wrapper.instructions,
        vec![
            CancelInstitutionalPaymentV1 {
                account_id: original.terms.account_id.clone(),
                proposal_id: original.proposal_id,
                terms_hash: original.terms_hash
            }
            .into()
        ]
    );
    assert_eq!(wrapper.transaction_ttl_ms.unwrap().get(), 86_400_000);
    let value = MultisigProposalValue {
        network_id: original.terms.network_id,
        proposal_nonce: wrapper_nonce,
        proposal_id: prepared.cancellation().unwrap().0,
        transaction_ttl_ms: wrapper.transaction_ttl_ms,
        instructions: wrapper.instructions,
        proposed_at_ms: now,
        expires_at_ms: now + 86_400_000,
        approvals: BTreeSet::from([actor(21)]),
    };
    let review = reviewed(&with_wrapper(&response, &value)).unwrap();
    let approved = review
        .prepare_cancel_approve(&value, actor(22), now + 5, nonce(), fee())
        .unwrap();
    assert_eq!(approved.cancellation(), prepared.cancellation());
    let proposed_preimages = prepared.commitment_preimages();
    let approved_preimages = approved.commitment_preimages();
    assert_eq!(
        proposed_preimages.institutional_occurrence_frame(),
        approved_preimages.institutional_occurrence_frame()
    );
    assert_eq!(
        proposed_preimages.cancellation_occurrence_frame(),
        approved_preimages.cancellation_occurrence_frame()
    );
    assert_eq!(
        proposed_preimages.cancellation_instructions_frame(),
        approved_preimages.cancellation_instructions_frame()
    );
    let occurrence =
        norito::core::from_bytes_view(proposed_preimages.cancellation_occurrence_frame().unwrap())
            .unwrap();
    let vector = norito::core::from_bytes_view(
        proposed_preimages
            .cancellation_instructions_frame()
            .unwrap(),
    )
    .unwrap();
    let (expected_id, expected_hash) = approved.cancellation().unwrap();
    assert_eq!(
        Hash::new(occurrence.as_bytes()).as_ref(),
        expected_id.as_ref()
    );
    assert_eq!(
        Hash::new(vector.as_bytes()).as_ref(),
        expected_hash.as_ref()
    );
    assert_eq!(
        norito::decode_canonical::<Vec<InstructionBox>>(
            proposed_preimages
                .cancellation_instructions_frame()
                .unwrap()
        )
        .unwrap(),
        value.instructions
    );
    let decoded = MultisigInstructionBox::try_from(&instructions(&approved)[0]).unwrap();
    assert!(matches!(decoded, MultisigInstructionBox::Approve(_)));
    assert!(
        review
            .prepare_cancel_approve(&value, actor(21), now + 5, nonce(), fee())
            .is_err()
    );
    assert!(
        review
            .prepare_cancel_approve(&value, actor(22), value.expires_at_ms, nonce(), fee())
            .is_err()
    );
    let mut later_registration = fixture();
    let retained = later_registration.proposal.as_ref().unwrap();
    let mut later_spec =
        exact_spec(&retained.terms.account_id, &retained.original_multisig_spec).unwrap();
    later_spec.transaction_ttl_ms = NonZeroU64::new(30_000).unwrap();
    later_registration.observation.current_multisig_spec_base64 = Some(
        base64::engine::general_purpose::STANDARD
            .encode(norito::encode_canonical(&later_spec).unwrap()),
    );
    let later_review = reviewed(&with_wrapper(&later_registration, &value)).unwrap();
    let still_original = later_review
        .prepare_cancel_approve(&value, actor(22), now + 5, nonce(), fee())
        .unwrap();
    assert_eq!(still_original.payload(), approved.payload());
    let mut changed = value.clone();
    changed.instructions.push(changed.instructions[0].clone());
    assert!(
        review
            .prepare_cancel_approve(&changed, actor(22), now + 5, nonce(), fee())
            .is_err()
    );
    changed = value.clone();
    changed.proposal_nonce = MultisigProposalNonce::new([7; 32]).unwrap();
    assert!(
        review
            .prepare_cancel_approve(&changed, actor(22), now + 5, nonce(), fee())
            .is_err()
    );
}
#[test]
fn current_spec_is_separate_and_never_rewrites_original_consent() {
    let mut response = fixture();
    let original = response.proposal.as_ref().unwrap().clone();
    let mut spec =
        exact_spec(&original.terms.account_id, &original.original_multisig_spec).unwrap();
    spec.transaction_ttl_ms = NonZeroU64::new(3_600_000).unwrap();
    response.observation.current_multisig_spec_base64 = Some(
        base64::engine::general_purpose::STANDARD.encode(norito::encode_canonical(&spec).unwrap()),
    );
    let review = reviewed(&response).unwrap();
    assert!(
        review
            .prepare_approve(actor(22), NOW, nonce(), fee())
            .is_err()
    );
    assert!(
        review
            .prepare_cancel_propose(
                actor(21),
                NOW,
                nonce(),
                MultisigProposalNonce::new([4; 32]).unwrap(),
                fee()
            )
            .is_ok()
    );
    assert_eq!(response.proposal.as_ref().unwrap(), &original);
    response.proposal.as_mut().unwrap().terms.fee_minor_units += 1;
    assert!(reviewed(&response).is_err());
}
#[test]
fn invalid_native_fee_limits_and_future_observation_never_reach_signer() {
    let mut response = fixture();
    let review = reviewed(&response).unwrap();
    let limit = iroha_data_model::transaction::FeeChargeLimit {
        kind: iroha_data_model::transaction::FeeChargeKind::Nexus,
        asset_definition_id: review.original.terms.source_asset_id.definition().clone(),
        max_amount: "1".parse().unwrap(),
    };
    assert!(
        review
            .prepare_approve(
                actor(22),
                NOW,
                nonce(),
                FeePaymentIntent::authority(vec![limit.clone(), limit], None)
            )
            .is_err()
    );
    assert!(
        review
            .prepare_cancel_propose(
                actor(21),
                u64::MAX,
                nonce(),
                MultisigProposalNonce::new([3; 32]).unwrap(),
                fee()
            )
            .is_err()
    );
    response.observation.observed_at_ms = (NOW + 1).to_string();
    assert!(
        reviewed(&response)
            .unwrap()
            .prepare_approve(actor(22), NOW, nonce(), fee())
            .is_err()
    );
}
#[test]
fn cursor_binds_exact_payer_filter_and_advances_native_order() {
    let response = fixture();
    let original = response.proposal.as_ref().unwrap();
    let mut request = InstitutionalProposalsQueryV1 {
        schema_version: 1,
        account_id: original.terms.account_id.clone(),
        statuses: vec![InstitutionalFeeProposalStatusV1::Pending],
        cursor: None,
        limit: 2,
    };
    let cursor = request.cursor_after(original.proposal_id).unwrap();
    request.cursor = Some(cursor.clone());
    assert_eq!(
        request.validate().unwrap(),
        Some(*original.proposal_id.as_ref())
    );
    request.statuses = vec![InstitutionalFeeProposalStatusV1::Canceled];
    assert!(request.validate().is_err());
    request.statuses = vec![InstitutionalFeeProposalStatusV1::Pending];
    request.account_id = actor(25);
    assert!(request.validate().is_err());
    assert!(institutional_operation_hash(&"00".repeat(32)).is_err());
    assert!(
        institutional_operation_hash(&hex::encode(original.proposal_id.as_ref()).to_uppercase())
            .is_err()
    );
}
#[test]
fn closed_operational_json_refuses_omitted_null_duplicate_and_unknown_fields() {
    let response = fixture();
    let encoded = norito::json::to_json(&response).unwrap();
    assert_eq!(
        norito::json::from_str::<InstitutionalProposalResolvedV1>(&encoded).unwrap(),
        response
    );
    assert!(
        norito::json::from_str::<InstitutionalProposalResolvedV1>(&encoded.replacen(
            '{',
            "{\"extra\":true,",
            1
        ))
        .is_err()
    );
    let request = InstitutionalProposalsQueryV1 {
        schema_version: 1,
        account_id: response.observation.account_id.clone(),
        statuses: vec![InstitutionalFeeProposalStatusV1::Pending],
        cursor: None,
        limit: 1,
    };
    let encoded = norito::json::to_json(&request).unwrap();
    assert!(
        norito::json::from_str::<InstitutionalProposalsQueryV1>(
            &encoded.replace("\"cursor\":null,", "")
        )
        .is_err()
    );
    assert!(
        norito::json::from_str::<InstitutionalProposalsQueryV1>(&encoded.replacen(
            '{',
            "{\"limit\":1,",
            1
        ))
        .is_err()
    );
}

#[test]
fn native_ordered_page_scan_is_bounded_and_continuation_never_skips_a_matching_original() {
    let response = fixture();
    let base = response.proposal.as_ref().unwrap();
    let mut rows = (0..200u64)
        .map(|index| {
            let mut row = base.clone();
            row.proposal_nonce[..8].copy_from_slice(&index.to_le_bytes());
            row.proposal_id = institutional_proposal_id_v1(
                &row.terms.network_id,
                &row.terms.account_id,
                &row.proposal_nonce,
            )
            .unwrap();
            row
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| *row.proposal_id.as_ref());
    let mut request = InstitutionalProposalsQueryV1 {
        schema_version: 1,
        account_id: base.terms.account_id.clone(),
        statuses: vec![InstitutionalFeeProposalStatusV1::Canceled],
        cursor: None,
        limit: 2,
    };
    let reads = std::cell::Cell::new(0);
    let page = collect_institutional_operational_page(
        &request,
        response.observation.clone(),
        rows.iter().map(|row| {
            reads.set(reads.get() + 1);
            (*row.proposal_id.as_ref(), row)
        }),
    )
    .unwrap();
    assert!(page.proposals.is_empty());
    assert!(page.next_cursor.is_some());
    assert_eq!(reads.get(), INSTITUTIONAL_OPERATION_SCAN_LIMIT + 1);
    request.cursor = page.next_cursor;
    let last = request.validate().unwrap().unwrap();
    assert_eq!(last, *rows[127].proposal_id.as_ref());
    let tail = collect_institutional_operational_page(
        &request,
        response.observation.clone(),
        rows.iter()
            .filter(|row| *row.proposal_id.as_ref() > last)
            .map(|row| (*row.proposal_id.as_ref(), row)),
    )
    .unwrap();
    assert!(tail.proposals.is_empty());
    assert!(tail.next_cursor.is_none());
    request.statuses = vec![InstitutionalFeeProposalStatusV1::Pending];
    request.cursor = None;
    let first = collect_institutional_operational_page(
        &request,
        response.observation.clone(),
        rows.iter().map(|row| (*row.proposal_id.as_ref(), row)),
    )
    .unwrap();
    assert_eq!(first.proposals, rows[..2]);
    request.cursor = first.next_cursor;
    let after = request.validate().unwrap().unwrap();
    let second = collect_institutional_operational_page(
        &request,
        response.observation,
        rows.iter()
            .filter(|row| *row.proposal_id.as_ref() > after)
            .map(|row| (*row.proposal_id.as_ref(), row)),
    )
    .unwrap();
    assert_eq!(second.proposals, rows[2..4]);
}

#[test]
fn oversized_or_foreign_original_refuses_without_partial_page_claim() {
    let response = fixture();
    let mut original = response.proposal.as_ref().unwrap().clone();
    let request = InstitutionalProposalsQueryV1 {
        schema_version: 1,
        account_id: original.terms.account_id.clone(),
        statuses: vec![InstitutionalFeeProposalStatusV1::Pending],
        cursor: None,
        limit: 1,
    };
    original
        .original_multisig_spec
        .resize(INSTITUTIONAL_OPERATION_ORIGINAL_MAX_BYTES + 1, 0);
    assert!(
        collect_institutional_operational_page(
            &request,
            response.observation.clone(),
            std::iter::once((*original.proposal_id.as_ref(), &original))
        )
        .is_err()
    );
    original = response.proposal.unwrap();
    original.terms.account_id = actor(25);
    assert!(
        collect_institutional_operational_page(
            &request,
            response.observation,
            std::iter::once((*original.proposal_id.as_ref(), &original))
        )
        .is_err()
    );
}

#[test]
#[ignore = "explicit native capture; structural fixture only, not finality qualification"]
fn emit_institutional_checker_payload_vectors() {
    let response = fixture();
    let original = response.proposal.as_ref().unwrap();
    let review = reviewed(&response).unwrap();
    let approve = review
        .prepare_approve(actor(22), NOW + 3_600_000, nonce(), fee())
        .unwrap();
    let cancellation_time = original.terms.expires_at_ms + 1;
    let wrapper_nonce = MultisigProposalNonce::new([6; 32]).unwrap();
    let cancel_propose = review
        .prepare_cancel_propose(actor(21), cancellation_time, nonce(), wrapper_nonce, fee())
        .unwrap();
    let MultisigInstructionBox::Propose(proposed) =
        MultisigInstructionBox::try_from(&instructions(&cancel_propose)[0]).unwrap()
    else {
        panic!("native cancellation wrapper")
    };
    let wrapper = MultisigProposalValue {
        network_id: original.terms.network_id,
        proposal_nonce: wrapper_nonce,
        proposal_id: cancel_propose.cancellation().unwrap().0,
        transaction_ttl_ms: proposed.transaction_ttl_ms,
        instructions: proposed.instructions,
        proposed_at_ms: cancellation_time,
        expires_at_ms: cancellation_time + 86_400_000,
        approvals: BTreeSet::from([actor(21)]),
    };
    let cancellation_response = with_wrapper(&response, &wrapper);
    let review = reviewed(&cancellation_response).unwrap();
    let cancel_approve = review
        .prepare_cancel_approve(&wrapper, actor(22), cancellation_time + 1, nonce(), fee())
        .unwrap();
    let mut cases = Vec::new();
    for (name, prepared) in [
        ("approve", approve),
        ("cancel_propose", cancel_propose),
        ("cancel_approve", cancel_approve),
    ] {
        let cancellation = prepared.cancellation().map(|(id, hash)| {
            let proposal_id = id.to_string();
            let instructions_hash_hex = hex::encode(hash.as_ref());
            norito::json!({
                "proposal_id": proposal_id,
                "instructions_hash_hex": instructions_hash_hex
            })
        });
        let payload_base64 = base64::engine::general_purpose::STANDARD.encode(prepared.payload());
        let signing_message_hex = hex::encode(prepared.signing_message());
        let pipeline_hash_hex = hex::encode(prepared.pipeline_hash().as_ref());
        let proposal_id_hex = hex::encode(prepared.proposal_id().as_ref());
        let terms_hash_hex = hex::encode(prepared.terms_hash().as_ref());
        let expires_at_ms = prepared.expires_at_ms().to_string();
        cases.push(norito::json!({
            "operation": name,
            "payload_base64": payload_base64,
            "signing_message_hex": signing_message_hex,
            "pipeline_hash_hex": pipeline_hash_hex,
            "proposal_id_hex": proposal_id_hex,
            "terms_hash_hex": terms_hash_hex,
            "expires_at_ms": expires_at_ms,
            "cancellation": cancellation
        }));
    }
    println!("INSTITUTIONAL_CHECKER_NATIVE_VECTORS_V1={}", norito::json::to_json(&norito::json!({
        "scope":"actual native payload construction from structural originals; no certified finality or monetary execution",
        "original_response":response,"cancellation_response":cancellation_response,"cases":cases
    })).unwrap());
}

#[test]
fn cancellation_native_transport_preserves_unsafe_integer_clock_and_exact_original() {
    let response = fixture();
    let original = response.proposal.as_ref().unwrap();
    let now = (1u64 << 53) + 1;
    let wrapper_nonce = MultisigProposalNonce::new([8; 32]).unwrap();
    let wrapper = MultisigProposalValue {
        network_id: original.terms.network_id,
        proposal_nonce: wrapper_nonce,
        proposal_id: MultisigProposalId::derive(
            &original.terms.network_id,
            &original.terms.account_id,
            &wrapper_nonce,
        ),
        transaction_ttl_ms: NonZeroU64::new(86_400_000),
        instructions: vec![
            CancelInstitutionalPaymentV1 {
                account_id: original.terms.account_id.clone(),
                proposal_id: original.proposal_id,
                terms_hash: original.terms_hash,
            }
            .into(),
        ],
        proposed_at_ms: now,
        expires_at_ms: now + 86_400_000,
        approvals: BTreeSet::from([actor(21)]),
    };
    let offered = with_wrapper(&response, &wrapper);
    let request = InstitutionalProposalResolveV1 {
        schema_version: 1,
        account_id: original.terms.account_id.clone(),
        proposal_id: hex::encode(original.proposal_id.as_ref()),
        cancellation_proposal_id: Some(wrapper.proposal_id),
    };
    offered
        .validate_for(&request, original.terms.network_id)
        .unwrap();
    let encoded = norito::json::to_json(&offered).unwrap();
    let decoded: InstitutionalProposalResolvedV1 = norito::json::from_str(&encoded).unwrap();
    let native = decoded
        .cancellation
        .as_ref()
        .unwrap()
        .decode_for(decoded.proposal.as_ref().unwrap())
        .unwrap();
    assert_eq!(native, wrapper);
    assert_eq!(native.proposed_at_ms, 9_007_199_254_740_993);
    let approved = reviewed(&decoded)
        .unwrap()
        .prepare_cancel_approve(&native, actor(22), now + 1, nonce(), fee())
        .unwrap();
    assert_eq!(approved.cancellation().unwrap().0, wrapper.proposal_id);
    assert!(
        reviewed(&response)
            .unwrap()
            .prepare_cancel_approve(&native, actor(22), now + 1, nonce(), fee())
            .is_err()
    );
    let mut changed = wrapper.clone();
    changed.proposed_at_ms += 1;
    changed.expires_at_ms += 1;
    assert!(
        reviewed(&decoded)
            .unwrap()
            .prepare_cancel_approve(&changed, actor(22), now + 2, nonce(), fee())
            .is_err()
    );
    let mut wrong = request.clone();
    wrong.cancellation_proposal_id = None;
    assert!(
        offered
            .validate_for(&wrong, original.terms.network_id)
            .is_err()
    );
    wrong.cancellation_proposal_id = Some(MultisigProposalId::derive(
        &original.terms.network_id,
        &original.terms.account_id,
        &MultisigProposalNonce::new([10; 32]).unwrap(),
    ));
    assert!(
        offered
            .validate_for(&wrong, original.terms.network_id)
            .is_err()
    );
    let mut changed = offered.clone();
    changed.cancellation.as_mut().unwrap().instructions_hash_hex =
        hex::encode(Hash::new(b"substituted").as_ref());
    assert!(
        changed
            .validate_for(&request, original.terms.network_id)
            .is_err()
    );
    let mut changed = offered.clone();
    changed
        .cancellation
        .as_mut()
        .unwrap()
        .native_base64
        .push('=');
    assert!(
        changed
            .validate_for(&request, original.terms.network_id)
            .is_err()
    );
    let mut changed = offered.clone();
    changed.cancellation.as_mut().unwrap().native_base64 =
        "A".repeat(INSTITUTIONAL_OPERATION_ORIGINAL_MAX_BYTES.div_ceil(3) * 4 + 1);
    assert!(
        changed
            .validate_for(&request, original.terms.network_id)
            .is_err()
    );
    let mut changed = offered.clone();
    changed.proposal = None;
    assert!(
        changed
            .validate_for(&request, original.terms.network_id)
            .is_err()
    );
    // The read remains available after wrapper expiry; preparation independently refuses.
    let mut expired = offered.clone();
    expired.observation.observed_at_ms = wrapper.expires_at_ms.to_string();
    expired
        .validate_for(&request, original.terms.network_id)
        .unwrap();
    assert!(
        reviewed(&expired)
            .unwrap()
            .prepare_cancel_approve(&wrapper, actor(22), wrapper.expires_at_ms, nonce(), fee())
            .is_err()
    );
}
#[test]
fn cancellation_lookup_and_response_require_explicit_null_without_alias_defaults() {
    let response = fixture();
    let original = response.proposal.as_ref().unwrap();
    let request = InstitutionalProposalResolveV1 {
        schema_version: 1,
        account_id: original.terms.account_id.clone(),
        proposal_id: hex::encode(original.proposal_id.as_ref()),
        cancellation_proposal_id: None,
    };
    let mut request_json = norito::json::to_value(&request).unwrap();
    let norito::json::Value::Object(ref mut members) = request_json else {
        panic!("request object")
    };
    members.remove("cancellation_proposal_id");
    assert!(
        norito::json::from_str::<InstitutionalProposalResolveV1>(
            &norito::json::to_json(&request_json).unwrap()
        )
        .is_err()
    );
    let mut response_json = norito::json::to_value(&response).unwrap();
    let norito::json::Value::Object(ref mut members) = response_json else {
        panic!("response object")
    };
    members.remove("cancellation");
    assert!(
        norito::json::from_str::<InstitutionalProposalResolvedV1>(
            &norito::json::to_json(&response_json).unwrap()
        )
        .is_err()
    );
    assert!(
        reviewed(&response)
            .unwrap()
            .prepare_cancel_propose(
                actor(21),
                u64::MAX - 60_001,
                nonce(),
                MultisigProposalNonce::new([5; 32]).unwrap(),
                fee()
            )
            .is_err()
    );
}
