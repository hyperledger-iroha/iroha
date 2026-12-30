//! Complete canonical envelope measurements for the fixed first-release proof ceiling.
//!
//! The 9,437,184-byte proof ceiling and the 10,485,760-byte signed-transaction cap are the
//! first-release defaults. The remaining 1 MiB must hold the required context of a ceiling-proof
//! transaction: up to the committed `max_signatures` signers of any supported algorithm with
//! their multisig authority, the whole statement including its encrypted outputs (at most
//! 262,144 bytes), the fixed 512-byte envelope allowance, the authority fee intent with its
//! Nexus and `PipelineGas` charge limits at their largest amounts and an executable gas bound,
//! the lifetime and nonce, the `tx_sequence` and `expires_at_height` metadata that the governed
//! `require_sequence` and `require_height_ttl` flags make mandatory (both at `u64::MAX`, so the
//! guarantee holds whatever the flags say), and the Submit and transaction framing, including
//! the direct X.509 proof attachment bound to the transaction authority. An optional
//! explicit account binding repeats the authority in the descriptor. That copy, larger
//! multisig member sets and other transaction metadata share the
//! same transaction cap with no promise that a ceiling proof still fits. Committed parameters
//! keep this guarantee:
//! coherence (`validate_privacy_action_context`) refuses any transaction cap, signature cap or
//! privacy profile under which one maximal action and this context no longer fit, using the
//! per-signer and framing bytes that `maximal_action_context_constants_are_the_measured_worst_case`
//! derives here from actual signed transactions. The tests print every
//! measurement (`MAXIMUM_PROOF_ENVELOPE`, `MAXIMUM_STATEMENT_ENVELOPE`, `ACTION_CONTEXT`) and
//! assert the caps and the derived constants.
//!
//! These are transport-shape fixtures: synthetic proof bytes and the current Exact12 fixture
//! statements. They are not valid proofs, privacy admission evidence or the widths of any native
//! proof catalog; a change to a native statement width changes the measured transport sizes,
//! never the fixed caps.

use std::{
    num::{NonZeroU32, NonZeroU64},
    time::Duration,
};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{AccountId, MultisigMember, MultisigPolicy},
    asset::AssetDefinitionId,
    isi::privacy::{
        SubmitPrivacyIronwoodProofV1, SubmitPrivacyProofV1, SubmitPrivacyZkX509CertificateV1,
    },
    parameter::{
        Parameters,
        system::resource_coherence::{
            MAX_TRANSACTION_SIGNER_BYTES, MAXIMAL_ACTION_TRANSACTION_FRAMING_BYTES,
            ResourceCoherenceError, maximal_action_transaction_bytes,
            validate_privacy_action_attachment, validate_privacy_action_context,
        },
    },
    privacy::{
        IrohaZkAmsProofV1, PrivacyConsensusLimitsV1, PrivacyProofBytesV1, PrivacyProofEnvelopeV1,
        PrivacyRuntimeProofEnvelopeV1, PrivacyRuntimeProofV1, PrivacyRuntimeStatementV1,
        PrivacyStatementValidationError, TAIRA_PRIVACY_MAX_ACTION_BYTES_V1,
        TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1,
        TAIRA_PRIVACY_PROOF_ENVELOPE_METADATA_ALLOWANCE_BYTES_V1, privacy_action_role_samples_v1,
        privacy_exact12_fixture_bundle_v1,
    },
    transaction::{
        Executable, FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction,
        TransactionBuilder,
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::{json::Json, numeric::Quantity};

/// Fixed transaction creation time (2024-08-30T06:40:00Z) shared by every fixture.
#[expect(
    clippy::duration_suboptimal_units,
    reason = "Unix timestamps stay in whole milliseconds"
)]
const CREATION_TIME: Duration = Duration::from_millis(1_725_000_000_000);

/// The metadata that the governed `require_sequence` and `require_height_ttl` admission flags
/// make mandatory, at its largest encoding: `tx_sequence` and `expires_at_height` at `u64::MAX`.
fn flag_required_metadata() -> Metadata {
    let mut metadata = Metadata::default();
    for key in ["tx_sequence", "expires_at_height"] {
        metadata.insert(key.parse().expect("metadata key"), Json::new(u64::MAX));
    }
    metadata
}

/// The flag-required entries read back exactly as admission parses them.
fn assert_flag_required_metadata(signed: &SignedTransaction) {
    assert_eq!(signed.tx_sequence().expect("u64 sequence"), Some(u64::MAX));
    assert_eq!(
        signed.expires_at_height().expect("u64 height"),
        Some(u64::MAX)
    );
}

/// The admissible authority fee intent with its largest encoding: the Nexus and `PipelineGas`
/// charge limits admission requires, in canonical order, each at the largest representable
/// amount (a limit at or above the charged bound is admissible), and a gas bound. Asset
/// definition identifiers and the gas bound have one fixed width.
fn maximal_fee_intent() -> FeePaymentIntent {
    let asset = AssetDefinitionId::from_uuid_bytes([
        0x5a, 0x5a, 0x5a, 0x5a, 0x5a, 0x5a, 0x4a, 0x5a, 0x9a, 0x5a, 0x5a, 0x5a, 0x5a, 0x5a, 0x5a,
        0x5a,
    ])
    .expect("canonical UUIDv4 asset definition");
    // The largest mantissa a quantity admits: 512-bit two's complement, non-negative.
    let amount: Quantity = (num_bigint_max_mantissa())
        .parse()
        .expect("largest admissible quantity");
    let intent = FeePaymentIntent::authority(
        vec![
            FeeChargeLimit::new(FeeChargeKind::Nexus, asset.clone(), amount.clone()),
            FeeChargeLimit::new(FeeChargeKind::PipelineGas, asset, amount),
        ],
        Some(NonZeroU64::MAX),
    );
    intent
        .validate()
        .expect("structurally admissible fee intent");
    intent
}

/// The longest lifetime admission accepts under the committed defaults. Lifetimes have one
/// fixed width, so every admissible lifetime encodes to the same length.
fn admissible_ttl() -> Duration {
    Duration::from_millis(
        Parameters::default()
            .transaction()
            .max_time_to_live_ms()
            .get(),
    )
}

/// Decimal text of `2^511 - 1`, the largest non-negative 512-bit two's-complement mantissa.
fn num_bigint_max_mantissa() -> String {
    // Repeated doubling in decimal keeps this independent of a big-integer dependency.
    let mut digits = vec![1_u8];
    for _ in 0..511 {
        let mut carry = 0;
        for digit in &mut digits {
            let doubled = *digit * 2 + carry;
            *digit = doubled % 10;
            carry = doubled / 10;
        }
        if carry > 0 {
            digits.push(carry);
        }
    }
    // Subtract one: `2^511` ends in 8, never 0.
    digits[0] -= 1;
    digits
        .iter()
        .rev()
        .map(|digit| char::from(b'0' + digit))
        .collect()
}

/// Build the single canonical execution carrier for this protocol; synthetic bytes remain signed.
fn transport_builder(
    envelope: &PrivacyRuntimeProofEnvelopeV1,
    authority: AccountId,
) -> (TransactionBuilder, usize) {
    use iroha_data_model::transaction::signed_attachments::*;
    let builder = TransactionBuilder::new(
        envelope.statement.context().network_id,
        authority.clone(),
        maximal_fee_intent(),
    )
    .with_metadata(flag_required_metadata());
    if let PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(inputs) = &envelope.statement {
        let mut inputs = inputs.clone();
        inputs.wallet_account = authority;
        inputs.context.transaction_intent_digest =
            iroha_data_model::privacy::PrivacyTransactionIntentDigestV1::new([0; 32]);
        let request = SubmitPrivacyZkX509CertificateV1::new(
            inputs,
            ActionAttachmentRefV1 {
                action_index: 0,
                slot_index: 0,
            },
        );
        let request_bytes = norito::canonical_frame_len(&request).unwrap();
        assert!(request_bytes <= SubmitPrivacyZkX509CertificateV1::canonical_frame_byte_limit_v1());
        let mut plan = SignedAttachmentPlanV1::new();
        plan.push_action(PlannedActionV1 {
            operation: ActionOperationV1::NativeInstruction(
                SubmitPrivacyZkX509CertificateV1::WIRE_ID.into(),
            ),
            role: ActionRoleV1::ProofEffect,
            authority: ActionAuthorityBindingV1::TransactionAuthority,
            invocation: ActionInvocationBindingV1::Direct {
                instruction_index: 0,
            },
            public_inputs_digest: request.public_inputs_digest_v1().unwrap(),
            attachments: vec![PlannedAttachmentV1 {
                kind: AttachmentKindV1::Proof,
                role: AttachmentRoleV1::ActionProof,
                bytes: envelope.proof.bytes().as_bytes().to_vec(),
            }],
        });
        (
            builder
                .with_instructions([request])
                .with_signed_attachments(plan.declare()),
            request_bytes
                .checked_add(envelope.proof.bytes().as_bytes().len())
                .unwrap(),
        )
    } else if let PrivacyRuntimeStatementV1::IronwoodHalo2ActionsV1(_) = &envelope.statement {
        let instruction = SubmitPrivacyIronwoodProofV1::new(
            envelope.clone().try_into().expect("Ironwood test input"),
        );
        let bytes = norito::canonical_frame_len(&instruction).unwrap();
        (builder.with_instructions([instruction]), bytes)
    } else {
        let instruction = SubmitPrivacyProofV1::new(
            (envelope.clone())
                .try_into()
                .expect("frozen Exact12 test input"),
        );
        let bytes = norito::canonical_frame_len(&instruction).unwrap();
        (builder.with_instructions([instruction]), bytes)
    }
}

/// Read the charge from the same borrowed request and occurrence as admission.
fn signed_x509_charge(signed: &SignedTransaction) -> usize {
    signed.validate_signed_attachments_v1().unwrap();
    let Executable::Instructions(instructions) = signed.instructions() else {
        panic!("expected a direct X.509 instruction");
    };
    let request = instructions[0]
        .as_any()
        .downcast_ref::<SubmitPrivacyZkX509CertificateV1>()
        .unwrap();
    let attachments = signed.attachments().unwrap();
    let [action] = attachments.actions() else {
        panic!("expected one X.509 action");
    };
    let [proof] = attachments.occurrences() else {
        panic!("expected one X.509 proof");
    };
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let statement = request
        .materialize_statement_v1(action, signed.ordered_intent_digest_v1().unwrap(), &limits)
        .unwrap();
    assert_eq!(&statement.wallet_account, signed.authority());
    let profile = privacy_action_role_samples_v1()
        .unwrap()
        .into_iter()
        .find(|sample| {
            matches!(
                sample.envelope.statement,
                PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(_)
            )
        })
        .unwrap()
        .profile;
    let (_, charged) = request
        .validate_materialized_against_profile_v1(
            &statement,
            &proof.bytes,
            &profile,
            &profile.protocol_limits,
            &limits,
        )
        .unwrap();
    usize::try_from(charged).unwrap()
}

/// Check both admission measurements against the bytes of the complete signed frame.
fn canonical_signed_frame(signed: &SignedTransaction) -> Vec<u8> {
    let frame = norito::encode_canonical(signed).expect("canonical signed transaction");
    assert_eq!(signed.canonical_frame_len().unwrap(), frame.len());
    // Private settlement counts the versioned wire and replaces its prefix
    // with the canonical frame header before applying the transaction cap.
    let wire_bytes = signed
        .wire_plan_v1()
        .expect("count signed wire")
        .wire_length();
    assert_eq!(
        SignedTransaction::canonical_frame_len_from_wire_len_v1(wire_bytes),
        Some(frame.len()),
        "signed wire and canonical frame disagree for {} signers",
        signed.signature_count()
    );
    frame
}

/// Measure the action charge and complete signed frame of the same transaction.
fn multisig_transport_bytes(
    envelope: &PrivacyRuntimeProofEnvelopeV1,
    algorithm: Algorithm,
    count: usize,
) -> (u32, u64) {
    let keys = roster_keys(&vec![algorithm; count]);
    let policy = roster_policy(&keys, count).expect("signature policy");
    signed_transport_bytes(envelope, &policy, &keys)
}

/// One distinct key for each member of a roster.
fn roster_keys(roster: &[Algorithm]) -> Vec<KeyPair> {
    roster
        .iter()
        .enumerate()
        .map(|(index, &algorithm)| {
            let seed = u16::try_from(index + 1).expect("signer seed");
            KeyPair::from_seed(
                [seed.to_le_bytes().as_slice(), &[0x7a; 30]].concat(),
                algorithm,
            )
        })
        .collect()
}

/// The equal-weight policy of these members, or `None` when no legal policy has them.
fn roster_policy(keys: &[KeyPair], signatures: usize) -> Option<MultisigPolicy> {
    MultisigPolicy::new(
        u16::try_from(signatures).expect("signature threshold"),
        keys.iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
            .collect(),
    )
    .ok()
}

/// Sign with exactly these members and measure the resulting transaction.
fn signed_transport_bytes(
    envelope: &PrivacyRuntimeProofEnvelopeV1,
    policy: &MultisigPolicy,
    signers: &[KeyPair],
) -> (u32, u64) {
    let (mut builder, submit_bytes) =
        transport_builder(envelope, AccountId::new_multisig(policy.clone()));
    builder.set_creation_time(CREATION_TIME);
    builder.set_nonce(NonZeroU32::MAX);
    builder.set_ttl(admissible_ttl());
    let signed = builder
        .try_sign_multisig_with_policy(policy, signers.iter().map(KeyPair::private_key))
        .expect("sign the measured transaction");
    signed
        .verify_signature()
        .expect("actual signature verification");
    assert_eq!(signed.signature_count(), signers.len());
    assert_flag_required_metadata(&signed);
    let charged = if signed.attachments().is_some() {
        assert_eq!(signed_x509_charge(&signed), submit_bytes);
        submit_bytes
    } else {
        envelope
            .canonical_wire_frame_len_v1()
            .expect("inline envelope")
    };
    let total = canonical_signed_frame(&signed).len();
    (
        u32::try_from(charged).expect("action fits u32"),
        u64::try_from(total).expect("signed frame fits u64"),
    )
}

/// Measure the complete signed frame beyond the action charge used by admission.
fn multisig_context_bytes(
    envelope: &PrivacyRuntimeProofEnvelopeV1,
    algorithm: Algorithm,
    count: usize,
) -> u64 {
    let (charged, total) = multisig_transport_bytes(envelope, algorithm, count);
    total - u64::from(charged)
}

/// A complete signed transaction carrying `envelope` from a single-key authority of `algorithm`,
/// with the maximal admissible fee intent, lifetime and nonce.
fn signed_by_single_key(
    envelope: &PrivacyRuntimeProofEnvelopeV1,
    algorithm: Algorithm,
) -> SignedTransaction {
    let key = KeyPair::from_seed(
        [0x01, 0x00].iter().copied().chain([0x7a; 30]).collect(),
        algorithm,
    );
    let (mut builder, _) = transport_builder(envelope, AccountId::new(key.public_key().clone()));
    builder.set_creation_time(CREATION_TIME);
    builder.set_nonce(NonZeroU32::MAX);
    builder.set_ttl(admissible_ttl());
    let signed = builder
        .try_sign(key.private_key())
        .expect("sign the single-key transaction");
    signed
        .verify_signature()
        .expect("actual signature verification");
    assert_eq!(signed.signature_count(), 1);
    assert_flag_required_metadata(&signed);
    signed
}

/// One fixture row's envelope. The Exact12 bundle carries the frozen wire envelope
/// (`PrivacyProofEnvelopeV1`); its runtime projection keeps every value and digest.
fn fixture_envelope(envelope_norito: &[u8]) -> PrivacyRuntimeProofEnvelopeV1 {
    norito::decode_canonical::<PrivacyProofEnvelopeV1>(envelope_norito)
        .expect("fixture envelope")
        .into()
}

/// The X.509 fixture with a ceiling-sized proof, before binding the signer roster.
fn ceiling_x509_envelope(limits: &PrivacyConsensusLimitsV1) -> PrivacyRuntimeProofEnvelopeV1 {
    let mut x509 = privacy_exact12_fixture_bundle_v1()
        .unwrap()
        .rows
        .iter()
        .map(|row| fixture_envelope(&row.envelope_norito))
        .find(|envelope| {
            matches!(
                envelope.statement,
                PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(_)
            )
        })
        .expect("X.509 fixture");
    x509.proof.bytes_mut().bytes = vec![0x5a; limits.max_proof_bytes_per_action as usize];
    x509
}

/// The PQ-MASP fixture envelope with its statement saturated to the aggregate statement cap.
fn full_statement_envelope(limits: &PrivacyConsensusLimitsV1) -> PrivacyRuntimeProofEnvelopeV1 {
    let statement_cap = limits.max_statement_and_encrypted_output_bytes_per_transaction as usize;
    let fixtures = privacy_exact12_fixture_bundle_v1().expect("typed fixtures");
    let mut envelope = fixtures
        .rows
        .iter()
        .find_map(|row| {
            let envelope = fixture_envelope(&row.envelope_norito);
            matches!(
                envelope.statement,
                PrivacyRuntimeStatementV1::PqMaspStarkV1(_)
            )
            .then_some(envelope)
        })
        .expect("PQ-MASP fixture");
    let PrivacyRuntimeStatementV1::PqMaspStarkV1(statement) = &mut envelope.statement else {
        unreachable!("selected exact statement variant")
    };
    statement.encrypted_outputs[0].ciphertext = vec![0x5a; statement_cap];
    let oversized = norito::canonical_frame_len(&envelope.statement).expect("statement frame");
    let ciphertext_len = statement_cap - (oversized - statement_cap);
    let PrivacyRuntimeStatementV1::PqMaspStarkV1(statement) = &mut envelope.statement else {
        unreachable!("selected exact statement variant")
    };
    statement.encrypted_outputs[0]
        .ciphertext
        .truncate(ciphertext_len);
    assert_eq!(
        norito::canonical_frame_len(&envelope.statement).unwrap(),
        statement_cap
    );
    envelope.statement_digest = envelope
        .statement
        .digest()
        .expect("updated statement digest");
    envelope
}

/// Both closed ZK-AMS action variants add the same nested proof tag and field length.
#[test]
fn zk_ams_action_variants_have_the_same_proof_frame_size() {
    let bytes = PrivacyProofBytesV1::new(vec![
        0x5a;
        TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1 as usize
    ]);
    let batch = PrivacyRuntimeProofV1::IrohaZkAmsV1(
        IrohaZkAmsProofV1::MaskedRelaxedSpartanBatchAdmission(bytes.clone()),
    );
    let provision = PrivacyRuntimeProofV1::IrohaZkAmsV1(
        IrohaZkAmsProofV1::Ristretto255LsagProvisionAccount(bytes),
    );
    assert_eq!(
        norito::canonical_frame_len(&batch).expect("batch proof frame"),
        norito::canonical_frame_len(&provision).expect("provision proof frame"),
    );
}

/// Measure every signature algorithm with sixteen members and sixteen signatures.
///
/// This is not the maximum legal authority or metadata: account policies can contain more
/// non-signing members, and the complete transaction cap independently bounds all such context.
#[test]
fn ceiling_proof_complete_envelopes_fit_the_fixed_transaction_cap() {
    let parameters = Parameters::default();
    let proof_bytes = TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1 as usize;
    assert_eq!(proof_bytes, 9_437_184);
    let transaction_cap = usize::try_from(parameters.transaction().max_tx_bytes().get())
        .expect("transaction ceiling fits usize");
    assert_eq!(transaction_cap, 10_485_760);
    let largest = *Algorithm::ALL
        .iter()
        .max_by_key(|algorithm| algorithm.signature_payload_len())
        .expect("at least one supported signature algorithm");
    assert_eq!(largest, Algorithm::MlDsa87);
    let count = usize::try_from(parameters.transaction().max_signatures().get())
        .expect("signature ceiling fits usize");
    let fixtures = privacy_exact12_fixture_bundle_v1().expect("typed fixtures");
    assert_eq!(fixtures.rows.len(), 12);
    for &algorithm in Algorithm::ALL {
        let keys: Vec<_> = (0..count)
            .map(|index| {
                KeyPair::from_seed(
                    vec![u8::try_from(index + 1).expect("sixteen distinct signer seeds"); 32],
                    algorithm,
                )
            })
            .collect();
        let policy = MultisigPolicy::new(
            u16::try_from(count).expect("sixteen-member signature threshold"),
            keys.iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
                .collect(),
        )
        .expect("sixteen-member signature policy");
        let authority = AccountId::new_multisig(policy.clone());
        for row in &fixtures.rows {
            let mut envelope = fixture_envelope(&row.envelope_norito);
            if let PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(statement) =
                &mut envelope.statement
            {
                statement.wallet_account = authority.clone();
                envelope.statement_digest = envelope.statement.digest().unwrap();
            }
            envelope.proof.bytes_mut().bytes = vec![0x5a; proof_bytes];
            let statement_bytes = norito::canonical_frame_len(&envelope.statement)
                .expect("canonical statement frame");
            let envelope_bytes = envelope
                .canonical_wire_frame_len_v1()
                .expect("canonical envelope frame");
            // This declared allowance covers metadata and framing, never extra proof bytes.
            // Also account for the statement field prefix growing to the full 256 KiB budget,
            // even when this protocol's valid statement shapes cannot reach that ceiling.
            let flags = norito::core::default_encode_flags();
            let maximum_statement_bytes = PrivacyConsensusLimitsV1::taira_default()
                .max_statement_and_encrypted_output_bytes_per_transaction
                as usize;
            let statement_payload_bytes = {
                let _canonical = norito::core::DecodeFlagsGuard::enter(flags);
                norito::core::encoded_payload_len(&envelope.statement)
                    .expect("canonical statement payload")
            };
            let statement_header_bytes = statement_bytes - statement_payload_bytes;
            let statement_prefix_growth =
                norito::core::len_prefix_len_with_flags(
                    maximum_statement_bytes - statement_header_bytes,
                    flags,
                ) - norito::core::len_prefix_len_with_flags(statement_payload_bytes, flags);
            let metadata_bytes = envelope_bytes - proof_bytes - statement_bytes;
            assert!(
                metadata_bytes + statement_prefix_growth
                    <= TAIRA_PRIVACY_PROOF_ENVELOPE_METADATA_ALLOWANCE_BYTES_V1 as usize
            );
            assert!(envelope_bytes <= TAIRA_PRIVACY_MAX_ACTION_BYTES_V1 as usize);
            envelope
                .validate_with_limits(&PrivacyConsensusLimitsV1::taira_default())
                .expect("intrinsic envelope bounds and bindings, not native proof validity");
            let x509 = matches!(
                envelope.statement,
                PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(_)
            );
            let (mut builder, submit_bytes) = transport_builder(&envelope, authority.clone());
            if x509 {
                assert!(submit_bytes <= TAIRA_PRIVACY_MAX_ACTION_BYTES_V1 as usize);
            } else {
                assert_eq!(
                    submit_bytes - envelope_bytes,
                    4,
                    "one canonical compact V1 field length"
                );
            }
            builder.set_creation_time(CREATION_TIME);
            builder.set_nonce(NonZeroU32::MAX);
            builder.set_ttl(admissible_ttl());
            let signed = builder
                .try_sign_multisig_with_policy(&policy, keys.iter().map(KeyPair::private_key))
                .expect("sign maximum bundle");
            signed
                .verify_signature()
                .expect("actual signature verification");
            assert_eq!(signed.signature_count(), count);
            assert_flag_required_metadata(&signed);
            let canonical = canonical_signed_frame(&signed);
            assert!(canonical.len() <= transaction_cap, "{:?}", row.protocol_id);
            // Admission charges the inline envelope, or the X.509 request frame and raw
            // proof. The signed attachment descriptor belongs to the transaction context.
            let charged = if x509 { submit_bytes } else { envelope_bytes };
            let required = maximal_action_transaction_bytes(
                u32::try_from(charged).unwrap(),
                parameters.transaction().max_signatures(),
            )
            .unwrap();
            assert!(
                canonical.len() as u64 <= required,
                "{:?} {algorithm}: {} signed bytes exceed {required} for {charged} action bytes",
                row.protocol_id,
                canonical.len()
            );
            let decoded: SignedTransaction =
                norito::decode_canonical(&canonical).expect("canonical transaction roundtrip");
            assert_eq!(decoded, signed);
            println!(
                "MAXIMUM_PROOF_ENVELOPE protocol={:?} algorithm={} signatures={} proof={} action={} transaction={} remaining={}",
                row.protocol_id,
                algorithm.as_static_str(),
                count,
                proof_bytes,
                charged,
                canonical.len(),
                transaction_cap - canonical.len(),
            );
            println!(
                "PROOF_CONTEXT_FRAMING protocol={:?} statement={} envelope={} submit={} wrapper={}",
                row.protocol_id,
                statement_bytes,
                envelope_bytes,
                submit_bytes,
                submit_bytes - charged,
            );
            if x509 {
                assert_eq!(signed_x509_charge(&decoded), charged);
                assert_eq!(
                    signed
                        .attachments()
                        .unwrap()
                        .occurrence(0)
                        .unwrap()
                        .bytes
                        .len(),
                    proof_bytes
                );
            } else {
                assert!(submit_bytes <= SubmitPrivacyProofV1::canonical_frame_byte_limit_v1());
            }
        }
    }
}

/// Saturate the intrinsically validated statement frame, including its encrypted output.
///
/// PQ-MASP's typed statement validator permits a nonempty, nonzero ciphertext up to the
/// aggregate statement cap. This synthetic transport shape is not a native-valid ciphertext
/// or a valid proof; native proving and admission remain separate qualification boundaries.
#[test]
fn maximum_statement_and_proof_fit_with_sixteen_mldsa_signatures() {
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let statement_cap = limits.max_statement_and_encrypted_output_bytes_per_transaction as usize;
    assert_eq!(statement_cap, 262_144);
    let mut envelope = full_statement_envelope(&limits);
    assert_eq!(envelope.statement.validate(&limits), Ok(()));

    let mut one_over = envelope.statement.clone();
    let PrivacyRuntimeStatementV1::PqMaspStarkV1(statement) = &mut one_over else {
        unreachable!("selected exact statement variant")
    };
    let ciphertext = &mut statement.encrypted_outputs[0].ciphertext;
    let ciphertext_len = ciphertext.len();
    ciphertext.push(0x5a);
    assert_eq!(
        norito::canonical_frame_len(&one_over).unwrap(),
        statement_cap + 1
    );
    assert_eq!(
        one_over.validate(&limits),
        Err(
            PrivacyStatementValidationError::StatementAndEncryptedOutputsTooLarge {
                bytes: statement_cap as u64 + 1,
                max: u32::try_from(statement_cap).expect("statement ceiling fits u32"),
            }
        )
    );

    envelope.proof.bytes_mut().bytes = vec![0x5a; limits.max_proof_bytes_per_action as usize];
    let envelope_bytes = envelope
        .canonical_wire_frame_len_v1()
        .expect("envelope frame");
    assert!(envelope_bytes <= TAIRA_PRIVACY_MAX_ACTION_BYTES_V1 as usize);
    envelope
        .validate_with_limits(&limits)
        .expect("intrinsic maximum envelope, not native proof validity");
    let instruction =
        SubmitPrivacyProofV1::new((envelope).try_into().expect("frozen Exact12 test input"));
    let submit_bytes = norito::canonical_frame_len(&instruction).expect("submit frame");
    assert_eq!(submit_bytes - envelope_bytes, 4);
    let parameters = Parameters::default();
    let count = usize::try_from(parameters.transaction().max_signatures().get())
        .expect("signature ceiling fits usize");
    assert_eq!(count, 16);
    let keys: Vec<_> = (0..count)
        .map(|index| {
            KeyPair::from_seed(
                vec![u8::try_from(index + 1).expect("sixteen distinct signer seeds"); 32],
                Algorithm::MlDsa87,
            )
        })
        .collect();
    let policy = MultisigPolicy::new(
        u16::try_from(count).expect("sixteen-member signature threshold"),
        keys.iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
            .collect(),
    )
    .expect("sixteen-member policy");
    let mut builder = TransactionBuilder::new(
        instruction.envelope().statement.context().network_id,
        AccountId::new_multisig(policy.clone()),
        maximal_fee_intent(),
    )
    .with_instructions([instruction])
    .with_metadata(flag_required_metadata());
    builder.set_creation_time(CREATION_TIME);
    builder.set_nonce(NonZeroU32::MAX);
    builder.set_ttl(admissible_ttl());
    let signed = builder
        .try_sign_multisig_with_policy(&policy, keys.iter().map(KeyPair::private_key))
        .expect("sign sixteen-member bundle");
    signed
        .verify_signature()
        .expect("actual signature verification");
    let canonical = canonical_signed_frame(&signed);
    assert_eq!(signed.signature_count(), count);
    assert_flag_required_metadata(&signed);
    let decoded: SignedTransaction = norito::decode_canonical(&canonical).expect("roundtrip");
    assert_eq!(decoded, signed);
    let transaction_cap = usize::try_from(parameters.transaction().max_tx_bytes().get())
        .expect("transaction ceiling fits usize");
    assert!(canonical.len() <= transaction_cap);
    // The governed relation's bound covers this transaction at the committed signature cap.
    let bound = maximal_action_transaction_bytes(
        limits.max_action_bytes,
        parameters.transaction().max_signatures(),
    )
    .expect("representable required context");
    assert!(
        u64::try_from(canonical.len()).unwrap() <= bound
            && bound <= u64::try_from(transaction_cap).unwrap(),
        "{} <= {bound} <= {transaction_cap}",
        canonical.len()
    );
    println!(
        "MAXIMUM_STATEMENT_ENVELOPE statement={} ciphertext={} proof={} envelope={} submit={} wrapper={} transaction={} remaining={} authority_members={} signatures={}",
        statement_cap,
        ciphertext_len,
        limits.max_proof_bytes_per_action,
        envelope_bytes,
        submit_bytes,
        submit_bytes - envelope_bytes,
        canonical.len(),
        transaction_cap - canonical.len(),
        count,
        count,
    );
}

/// Derive the per-signer and framing terms of the required-context relation from actual signed
/// transactions of every supported algorithm, and check its bound against them.
///
/// `R(algorithm, n)` is a transaction's canonical length beyond its action envelope; every
/// measured transaction carries the maximal admissible fee intent, lifetime and nonce and the
/// flag-required `tx_sequence` and `expires_at_height` metadata at `u64::MAX`. At the
/// ceiling size (four-byte outer length prefixes, the largest a transaction within the protocol
/// transport limit has) the largest inline one-signer remainder and the largest per-signer
/// step pin the inline framing. The signed X.509 attachment adds a separate fixed cost,
/// measured with identical signers on both routes. Every measured remainder, across signer counts
/// whose vector length prefixes grow, stays within `framing + n * signer`. A single-key authority
/// carries one signature and no bundle, while a one-member multisig transaction repeats its
/// bundle entry as the primary signature, so the single-key remainder stays within the one-signer
/// bound too.
#[test]
fn maximal_action_context_constants_are_the_measured_worst_case() {
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let mut ceiling = full_statement_envelope(&limits);
    ceiling.proof.bytes_mut().bytes = vec![0x5a; limits.max_proof_bytes_per_action as usize];
    let mut small = ceiling.clone();
    small.proof.bytes_mut().bytes = vec![0x5a];
    let signer = MAX_TRANSACTION_SIGNER_BYTES;
    let framing = MAXIMAL_ACTION_TRANSACTION_FRAMING_BYTES;
    let (mut largest_step, mut largest_first) = (0, 0);
    for &algorithm in Algorithm::ALL {
        let first = multisig_context_bytes(&ceiling, algorithm, 1);
        let second = multisig_context_bytes(&ceiling, algorithm, 2);
        largest_step = largest_step.max(second - first);
        largest_first = largest_first.max(first);
        let single = {
            let transaction = signed_by_single_key(&ceiling, algorithm);
            let total = canonical_signed_frame(&transaction).len();
            u64::try_from(
                total
                    - ceiling
                        .canonical_wire_frame_len_v1()
                        .expect("envelope frame"),
            )
            .expect("remainder fits u64")
        };
        assert!(
            single <= framing + signer,
            "{algorithm} single-key authority: {single} context bytes"
        );
        println!(
            "ACTION_CONTEXT algorithm={} one_signer={first} step={} single_key={single}",
            algorithm.as_static_str(),
            second - first
        );
        // Both ML-DSA witness vectors cross a prefix boundary before the
        // tenth member. Include the largest homogeneous policy that section
        // 7.1 admits for each parameter set.
        let counts: Vec<usize> = match algorithm {
            Algorithm::MlDsa => (1..=10).chain([16, 17, 64, 65, 66]).collect(),
            Algorithm::MlDsa87 => (1..=10).chain([16, 17, 49, 50]).collect(),
            _ => (1..=6).chain([16, 17]).collect(),
        };
        let mut previous: Option<(usize, u64)> = None;
        for count in counts {
            let measured = multisig_context_bytes(&small, algorithm, count);
            assert!(
                measured <= framing + u64::try_from(count).unwrap() * signer,
                "{algorithm} with {count} signers: {measured} context bytes"
            );
            if let Some((last, before)) = previous
                && last + 1 == count
            {
                println!(
                    "ACTION_CONTEXT_STEP algorithm={} signers={count} step={}",
                    algorithm.as_static_str(),
                    measured - before
                );
                largest_step = largest_step.max(measured - before);
            }
            previous = Some((count, measured));
        }
    }
    println!(
        "ACTION_CONTEXT largest_step={largest_step} largest_first={largest_first} measured_framing={}",
        largest_first - largest_step
    );
    assert_eq!(largest_step, signer, "the measured worst per-signer bytes");
    // The request carries the fixed-width account commitment. Its size is
    // independent of the signing policy in the witness. Keep the ceiling proof
    // and the same sixteen signers on both routes to isolate attachment framing.
    let x509 = ceiling_x509_envelope(&limits);
    let (charged, signed) = multisig_transport_bytes(&x509, Algorithm::MlDsa87, 16);
    assert_eq!(charged, 9_438_011, "827-byte request and 9 MiB proof");
    let attached = signed - u64::from(charged);
    let inline = multisig_context_bytes(&ceiling, Algorithm::MlDsa87, 16);
    // Reserve the widest prefixes allowed by the statement cap for the
    // instruction tuple payload, sequence element, variant and executable.
    let flags = norito::core::default_encode_flags();
    let prefix = |bytes| norito::core::len_prefix_len_with_flags(bytes, flags);
    let request = (charged - limits.max_proof_bytes_per_action) as usize;
    let maximum = SubmitPrivacyZkX509CertificateV1::canonical_frame_byte_limit_v1();
    let prefix_growth = u64::try_from(prefix(maximum) - prefix(request)).unwrap();
    let attachment_framing = attached - inline + 4 * prefix_growth;
    assert_eq!(attachment_framing, 317, "direct X.509 attachment framing");
    println!("ACTION_CONTEXT inline={inline} attached={attached} extra={attachment_framing}");
    assert_eq!(
        largest_first - signer + attachment_framing,
        framing,
        "the measured worst framing bytes"
    );
    // The relation at the committed defaults: one maximal action with sixteen signers fits.
    let defaults = Parameters::default();
    let required = maximal_action_transaction_bytes(
        limits.max_action_bytes,
        defaults.transaction().max_signatures(),
    )
    .unwrap();
    assert!(required <= defaults.transaction().max_tx_bytes().get());
    println!(
        "ACTION_CONTEXT signer={signer} framing={framing} required_at_defaults={required} transaction_cap={}",
        defaults.transaction().max_tx_bytes()
    );
}

/// The dedicated Ironwood instruction has a longer wire identity than the Exact12 one. Its
/// extra framing stays inside the allowance already reserved for the X.509 attachment.
#[test]
fn ironwood_ceiling_proofs_stay_within_the_reserved_framing() {
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let parameters = Parameters::default().transaction();
    let proof = PrivacyProofBytesV1::new(vec![0x5a; limits.max_proof_bytes_per_action as usize]);
    let mut orchard = privacy_exact12_fixture_bundle_v1()
        .unwrap()
        .rows
        .iter()
        .map(|row| fixture_envelope(&row.envelope_norito))
        .find(|envelope| {
            matches!(
                envelope.statement,
                PrivacyRuntimeStatementV1::OrchardHalo2ActionsV1(_)
            )
        })
        .expect("Orchard fixture");
    orchard.proof.bytes_mut().bytes.clone_from(&proof.bytes);
    let PrivacyRuntimeStatementV1::OrchardHalo2ActionsV1(statement) = orchard.statement.clone()
    else {
        unreachable!("selected exact statement variant")
    };
    let ironwood = PrivacyRuntimeProofEnvelopeV1::bind_v1(
        PrivacyRuntimeStatementV1::IronwoodHalo2ActionsV1(statement),
        PrivacyRuntimeProofV1::IronwoodHalo2ActionsV1(proof),
    )
    .expect("Ironwood envelope");
    ironwood
        .validate_with_limits(&limits)
        .expect("intrinsic envelope bounds and bindings, not native proof validity");
    for &algorithm in Algorithm::ALL {
        for count in [1, 16] {
            let (charged, signed) = multisig_transport_bytes(&ironwood, algorithm, count);
            assert!(charged <= limits.max_action_bytes);
            let signers = NonZeroU64::new(count as u64).unwrap();
            let bound = maximal_action_transaction_bytes(charged, signers).unwrap();
            assert!(
                signed <= bound && signed <= parameters.max_tx_bytes().get(),
                "{algorithm} with {count} signers: {signed} bytes, bound {bound}"
            );
        }
    }
    let extra = multisig_context_bytes(&ironwood, Algorithm::MlDsa87, 16)
        - multisig_context_bytes(&orchard, Algorithm::MlDsa87, 16);
    println!("IRONWOOD_CONTEXT extra={extra}");
    assert!(extra <= 317, "{extra} extra framing bytes");
}

/// Policies may mix signature algorithms. Every signer is reserved as ML-DSA-87, so a mixed
/// roster never needs more than the same number of ML-DSA-87 signers.
#[test]
fn mixed_algorithm_rosters_stay_within_the_ceiling_reservation() {
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let parameters = Parameters::default().transaction();
    let signers = parameters.max_signatures();
    let count = usize::try_from(signers.get()).unwrap();
    let mut inline = full_statement_envelope(&limits);
    inline.proof.bytes_mut().bytes = vec![0x5a; limits.max_proof_bytes_per_action as usize];
    let x509 = ceiling_x509_envelope(&limits);

    // Every algorithm in one roster, then each one replacing a single ML-DSA-87 signer.
    let mut every = Algorithm::ALL.to_vec();
    every.resize(count, Algorithm::MlDsa87);
    let mut rosters = vec![every];
    rosters.extend(Algorithm::ALL.iter().map(|&algorithm| {
        let mut roster = vec![Algorithm::MlDsa87; count];
        roster[0] = algorithm;
        roster
    }));
    for envelope in [&inline, &x509] {
        let (charged, largest) = multisig_transport_bytes(envelope, Algorithm::MlDsa87, count);
        let bound = maximal_action_transaction_bytes(charged, signers).unwrap();
        assert!(largest <= bound && bound <= parameters.max_tx_bytes().get());
        for roster in &rosters {
            let keys = roster_keys(roster);
            let policy = roster_policy(&keys, count).expect("mixed policy");
            let (mixed_charge, mixed) = signed_transport_bytes(envelope, &policy, &keys);
            assert_eq!(mixed_charge, charged);
            assert!(
                mixed <= largest,
                "{roster:?}: {mixed} bytes, above {largest}"
            );
        }
    }

    // Members that do not sign are outside the reservation. At the default caps even the
    // largest legal policy fits beside a ceiling proof with sixteen of its largest signers.
    let mut roster = vec![Algorithm::MlDsa87; 50];
    let mut keys = roster_keys(&roster);
    let mut policy = roster_policy(&keys, count).expect("fifty ML-DSA-87 members");
    for &algorithm in [Algorithm::MlDsa, Algorithm::Ed25519].iter() {
        loop {
            roster.push(algorithm);
            let larger = roster_keys(&roster);
            let Some(accepted) = roster_policy(&larger, count) else {
                roster.pop();
                break;
            };
            (keys, policy) = (larger, accepted);
        }
    }
    assert!(roster.len() > 50, "the largest policy mixes algorithms");
    for envelope in [&inline, &x509] {
        let (_, signed) = signed_transport_bytes(envelope, &policy, &keys[..count]);
        println!(
            "LARGEST_POLICY members={} policy={} transaction={signed}",
            roster.len(),
            policy.canonical_encoded_len(),
        );
        assert!(signed <= parameters.max_tx_bytes().get());
    }
}

/// Admission counts every raw attachment byte, so the default expansion cap admits a ceiling
/// X.509 proof and committed policy refuses the first cap that would not.
#[test]
fn ceiling_x509_attachment_fits_the_committed_expansion_cap() {
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let defaults = Parameters::default().transaction();
    let (builder, _) = transport_builder(
        &ceiling_x509_envelope(&limits),
        AccountId::new(roster_keys(&[Algorithm::MlDsa87])[0].public_key().clone()),
    );
    let key = roster_keys(&[Algorithm::MlDsa87]).remove(0);
    let signed = builder.try_sign(key.private_key()).unwrap();
    let raw = u64::try_from(signed.attachments().unwrap().total_occurrence_bytes()).unwrap();
    assert_eq!(raw, u64::from(limits.max_proof_bytes_per_action));
    let check = |cap| validate_privacy_action_attachment(NonZeroU64::new(cap).unwrap(), &limits);
    assert_eq!(check(defaults.max_decompressed_bytes().get()), Ok(()));
    assert_eq!(check(raw), Ok(()));
    assert!(check(raw - 1).is_err());
}

/// All permitted X.509 usages and disclosures fit the one-member ML-DSA-87 reservation.
#[test]
fn signed_x509_full_disclosures_pin_the_one_signer_reservation() {
    use iroha_data_model::privacy::{
        PrivacyAttributeDigestV1, PrivacyX509ExtendedKeyUsageV1, PrivacyZkX509DisclosedAttributeV1,
        ZK_X509_MAX_DISCLOSED_ATTRIBUTES_V1, ZK_X509_MAX_EXTENDED_KEY_USAGES_V1,
    };

    let mut limits = PrivacyConsensusLimitsV1::taira_default();
    let mut envelope = ceiling_x509_envelope(&limits);
    let (sample_charge, sample_frame) = multisig_transport_bytes(&envelope, Algorithm::MlDsa87, 1);
    let PrivacyRuntimeStatementV1::IrohaZkX509StarkP256V1(statement) = &mut envelope.statement
    else {
        unreachable!("selected X.509 fixture")
    };
    statement.extended_key_usages = vec![
        PrivacyX509ExtendedKeyUsageV1::ClientAuthentication,
        PrivacyX509ExtendedKeyUsageV1::DocumentSigning,
        PrivacyX509ExtendedKeyUsageV1::WalletIdentity,
    ];
    assert_eq!(
        statement.extended_key_usages.len(),
        ZK_X509_MAX_EXTENDED_KEY_USAGES_V1
    );
    statement.disclosed_attributes = (0..ZK_X509_MAX_DISCLOSED_ATTRIBUTES_V1)
        .map(|index| {
            let index = u8::try_from(index).unwrap();
            PrivacyZkX509DisclosedAttributeV1 {
                index,
                attribute_digest: PrivacyAttributeDigestV1::new([index + 1; 32]),
            }
        })
        .collect();
    envelope.statement_digest = envelope.statement.digest().unwrap();
    envelope.validate_with_limits(&limits).unwrap();
    let (charged, frame) = multisig_transport_bytes(&envelope, Algorithm::MlDsa87, 1);
    assert!(charged > sample_charge);
    assert_eq!(frame - sample_frame, u64::from(charged - sample_charge));

    // A single multisig member has no spare allowance from later signers.
    // Only the four possible outer prefix expansions remain above this frame.
    let required = frame + 4;
    let signers = NonZeroU64::MIN;
    assert_eq!(
        maximal_action_transaction_bytes(charged, signers),
        Some(required)
    );
    limits.max_action_bytes = charged;
    limits.max_privacy_bytes_per_transaction = charged;
    limits.validate().unwrap();
    let check =
        |cap| validate_privacy_action_context(NonZeroU64::new(cap).unwrap(), signers, &limits);
    assert_eq!(check(required), Ok(()));
    assert_eq!(
        check(required - 1),
        Err(
            ResourceCoherenceError::PrivacyActionContextExceedsTransaction {
                max_action_bytes: charged,
                max_signatures: 1,
                required_transaction_bytes: required,
                max_transaction_bytes: required - 1,
            }
        )
    );
}

/// Check signed X.509 frames across witness prefix boundaries and both
/// sides of the maximum signer cap a default-sized action can reserve.
#[test]
fn signed_x509_mldsa87_covers_compact_prefix_and_policy_boundaries() {
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let envelope = ceiling_x509_envelope(&limits);
    let cap = Parameters::default().transaction().max_tx_bytes();
    let measure = |algorithm, count: u64| {
        let (charged, signed) =
            multisig_transport_bytes(&envelope, algorithm, usize::try_from(count).unwrap());
        assert!(charged <= limits.max_action_bytes);
        let bound =
            maximal_action_transaction_bytes(charged, NonZeroU64::new(count).unwrap()).unwrap();
        assert!(
            signed <= bound,
            "{count} signers require {signed} bytes, bound {bound}"
        );
        assert_eq!(charged - limits.max_proof_bytes_per_action, 827);
        signed
    };

    // The seventh ML-DSA-87 member pushes the witness past 16 KiB.
    // The account commitment in the X.509 request stays the same width.
    let [six, seven] = [6, 7].map(|count| measure(Algorithm::MlDsa87, count));
    assert_eq!(seven - six, MAX_TRANSACTION_SIGNER_BYTES);
    for count in [1, 2, 3, 4, 16, 50] {
        measure(Algorithm::MlDsa87, count);
    }
    // ML-DSA-87 admits at most 50 members, so use ML-DSA for the 65/66 policy boundary.
    for count in [65, 66] {
        measure(Algorithm::MlDsa, count);
        let signers = NonZeroU64::new(count).unwrap();
        let result = validate_privacy_action_context(cap, signers, &limits);
        if count == 65 {
            assert_eq!(result, Ok(()));
        } else {
            assert_eq!(
                result,
                Err(
                    ResourceCoherenceError::PrivacyActionContextExceedsTransaction {
                        max_action_bytes: limits.max_action_bytes,
                        max_signatures: count,
                        required_transaction_bytes: 10_494_389,
                        max_transaction_bytes: cap.get(),
                    }
                )
            );
        }
    }
}
