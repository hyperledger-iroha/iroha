//! Installed settlement pins, canonical framing and signed history.

use iroha_crypto::{Algorithm, KeyPair};
use norito::{
    NoritoDeserialize, NoritoSchema, NoritoSerialize,
    json::{self, JsonDeserialize, JsonSerialize},
};

use super::*;
use crate::{
    isi::{private_settlement as successor, registry::payload_layout},
    nexus::{
        PrivateSettlementPhaseV1, PrivateSettlementQuorumSignatureV1,
        measured_private_settlement_receipt,
    },
    privacy::{
        PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1,
        PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1,
    },
};

// Recreate the original transcripts independently of the current helper.
fn transcript(domain: &[u8], material: &impl NoritoSerialize) -> Vec<u8> {
    let frame = norito::encode_canonical(material).unwrap();
    let len = u64::try_from(frame.len()).unwrap().to_le_bytes();
    [domain, &len, &frame].concat()
}

fn certify(body: PrivateSettlementPhaseBodyV1) -> PrivateSettlementPhaseCertificateV1 {
    // The first three members of the measured receipt's deterministic BLS roster.
    let keys =
        [0xB0, 0xB1, 0xB2].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal));
    let bytes = transcript(
        b"iroha:nexus:private-settlement:participant-phase-signature:v1\0",
        &body,
    );
    assert_eq!(body.signature_preimage().unwrap(), bytes);
    let PrivateSettlementQuorumSignatureV1::BlsNormal(signature) =
        PrivateSettlementQuorumSignatureV1::sign_by_members(keys.each_ref(), &bytes).unwrap()
    else {
        panic!("fixture uses BLS-normal")
    };
    PrivateSettlementPhaseCertificateV1 {
        body,
        authority_catalog_index: body.leg_ordinal,
        signers_bitmap: 0b0111,
        aggregate_signature: signature.as_bytes().to_vec(),
    }
}

fn receipt() -> PrivateSettlementReceiptV1 {
    let mut fixture = measured_private_settlement_receipt(2);
    for (intent, leg) in fixture.manifest.legs.iter_mut().zip(&mut fixture.legs) {
        for output in &mut leg.delta.encrypted_outputs {
            output
                .ciphertext
                .truncate(PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1);
            output.ciphertext[..4].copy_from_slice(b"IPNE");
        }
        intent.delta_digest = leg.delta.digest().unwrap();
        leg.prepare.body.delta_digest = intent.delta_digest;
    }
    let manifest_digest = fixture.manifest.manifest_digest().unwrap();
    let deltas: Vec<_> = fixture.legs.iter().map(|leg| leg.delta.clone()).collect();
    let statements: Vec<_> = fixture
        .legs
        .iter_mut()
        .map(|leg| {
            leg.prepare.body.manifest_digest = manifest_digest;
            (leg.prepare.authority_catalog_index, leg.prepare.body)
        })
        .collect();
    let prepared_bundle_digest = Hash::new(transcript(
        b"iroha:nexus:private-settlement:prepared-bundle:v1\0",
        &(
            fixture.manifest.clone(),
            fixture.authority_catalog.clone(),
            deltas,
            statements,
        ),
    ));
    let legs = fixture
        .legs
        .into_iter()
        .map(|leg| PrivateSettlementLegReceiptV1 {
            delta: leg.delta,
            prepare: certify(leg.prepare.body),
            commit: certify(PrivateSettlementPhaseBodyV1 {
                phase: PrivateSettlementPhaseV1::Commit,
                prepared_bundle_digest,
                ..leg.prepare.body
            }),
        })
        .collect();
    PrivateSettlementReceiptV1 {
        version: fixture.version,
        manifest: fixture.manifest,
        authority_catalog: fixture.authority_catalog,
        legs,
        finalized_height: fixture.finalized_height,
    }
}

fn roundtrip<T>(value: &T) -> Vec<u8>
where
    T: Eq
        + std::fmt::Debug
        + NoritoSerialize
        + for<'a> NoritoDeserialize<'a>
        + JsonSerialize
        + JsonDeserialize,
{
    let frame = norito::encode_canonical(value).unwrap();
    assert_eq!(&norito::decode_canonical::<T>(&frame).unwrap(), value);
    let mut longer = frame.clone();
    longer.push(0);
    assert!(norito::decode_canonical::<T>(&longer).is_err());
    assert!(norito::decode_canonical::<T>(&frame[..frame.len() - 1]).is_err());
    let document = json::to_json(value).unwrap();
    assert_eq!(&json::from_str::<T>(&document).unwrap(), value);
    frame
}

#[test]
fn both_installed_carriers_keep_their_pins_and_require_drain() {
    const PINS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../specs/runtime_baseline_instruction_layouts.tsv"
    ));
    macro_rules! carrier {
        ($name:ident, $value:expr) => {{
            let value = $value;
            let row = format!("{}\t{}", $name::WIRE_ID, payload_layout::<$name>());
            assert!(PINS.lines().any(|pin| pin == row), "{row}");
            assert_eq!(
                <$name as NoritoSchema>::nominal_name(),
                concat!(
                    "iroha_data_model::isi::private_settlement::",
                    stringify!($name)
                )
            );
            let frame = roundtrip(&value);
            assert!(norito::decode_canonical::<successor::$name>(&frame).is_err());
            assert_eq!(
                successor::$name::try_from(value),
                Err(MigrationError::DrainRequired)
            );
        }};
    }
    let evidence = receipt();
    let barrier = PrivateSettlementPrepareBarrierV1 {
        version: evidence.version,
        manifest: evidence.manifest.clone(),
        authority_catalog: evidence.authority_catalog.clone(),
        deltas: evidence.legs.iter().map(|leg| leg.delta.clone()).collect(),
        prepare_certificates: evidence
            .legs
            .iter()
            .map(|leg| leg.prepare.clone())
            .collect(),
        prepared_bundle_digest: evidence.legs[0].commit.body.prepared_bundle_digest,
    };
    let id = evidence.manifest.bundle_id;
    assert_eq!(
        barrier.clone().migrate(&Hash::new(b"substitution")),
        Err(MigrationError::WrongKey)
    );
    assert_eq!(
        barrier.clone().migrate(&id),
        Err(MigrationError::DrainRequired)
    );
    carrier!(
        RegisterAtomicPrivateSettlementPrepareV1,
        RegisterAtomicPrivateSettlementPrepareV1 {
            account_batch: None,
            barrier,
        }
    );
    carrier!(
        FinalizeAtomicPrivateSettlementV1,
        FinalizeAtomicPrivateSettlementV1 {
            account_batch: None,
            commit_bundle: PrivateSettlementCommitBundleV1 {
                version: evidence.version,
                manifest: evidence.manifest,
                authority_catalog: evidence.authority_catalog,
                legs: evidence.legs,
            },
        }
    );
}

#[test]
fn receipt_migration_retains_every_canonical_byte_and_uses_disjoint_codecs() {
    let old = receipt();
    assert_eq!(
        PrivateSettlementReceiptV1::nominal_name(),
        "iroha_data_model::nexus::private_settlement::PrivateSettlementReceiptV1"
    );
    let original = roundtrip(&old);
    assert!(norito::decode_canonical::<current::PrivateSettlementReceiptV1>(&original).is_err());
    assert!(norito::decode_canonical::<PrivateSettlementReceiptRecordV1>(&original).is_err());
    let record = old.clone().migrate(&old.manifest.bundle_id).unwrap();
    let tagged = roundtrip(&record);
    assert!(norito::decode_canonical::<PrivateSettlementReceiptV1>(&tagged).is_err());
    let PrivateSettlementReceiptRecordV1::Installed(frame) = record else {
        panic!("installed receipt was relabelled")
    };
    assert_eq!(frame.canonical_bytes(), original);
    assert_eq!(frame.receipt().unwrap(), old);
    let current = measured_private_settlement_receipt(2);
    let hybrid_frame = norito::encode_canonical(&current).unwrap();
    assert!(norito::decode_canonical::<PrivateSettlementReceiptV1>(&hybrid_frame).is_err());
    roundtrip(&PrivateSettlementReceiptRecordV1::Current(current));
}

#[test]
fn nested_receipt_preserves_the_callers_decode_refusal() {
    use norito::core::{DecodeAttemptErrorKind, classify_decode_attempt};

    let retained = InstalledReceiptFrameV1 {
        canonical: norito::encode_canonical(&receipt()).unwrap(),
    };
    // Call the validation hook on the already-read outer frame. Only the
    // nested decoder can hit the enclosing limit here.
    let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
    let refusal = norito::with_decode_limits_scope(limits, || {
        classify_decode_attempt(|| retained.clone().checked())
    })
    .unwrap_err();
    assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    // The JSON field is an array of integers, with no length-delimited
    // strings. This same limit therefore reaches the nested binary frame.
    let array = json::to_json(&retained.canonical).unwrap();
    let read_array = |text: &str| {
        classify_decode_attempt(|| {
            receipt_frame_json::deserialize(&mut json::Parser::new(text))
                .map_err(json::Error::into_core_error)
        })
    };
    let refusal = norito::with_decode_limits_scope(limits, || read_array(&array)).unwrap_err();
    assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    assert_eq!(read_array(&array).unwrap(), retained.canonical);
    let mut invalid = retained.checked().unwrap();
    invalid.canonical.pop();
    let malformed = classify_decode_attempt(|| invalid.checked()).unwrap_err();
    assert_eq!(malformed.kind(), DecodeAttemptErrorKind::Invalid);
}

#[test]
fn receipt_json_refuses_unfunded_storage_before_checking_inner_bytes() {
    use norito::core::{DecodeAttemptErrorKind, classify_decode_attempt};

    let read = || {
        classify_decode_attempt(|| {
            receipt_frame_json::deserialize(&mut json::Parser::new("[0]"))
                .map_err(json::Error::into_core_error)
        })
    };
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let refusal = norito::with_decode_limits_scope(limits, read).unwrap_err();
    assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
    assert_eq!(read().unwrap_err().kind(), DecodeAttemptErrorKind::Invalid);
}

#[test]
fn nested_retained_frame_is_checked_by_binary_and_json_decoders() {
    let mut old = receipt();
    old.legs[1].commit.aggregate_signature[0] ^= 1;
    let mut canonical = norito::encode_canonical(&old).unwrap();
    let bad_signature = InstalledReceiptFrameV1 {
        canonical: canonical.clone(),
    };
    assert_eq!(
        bad_signature.receipt(),
        Err(MigrationError::InvalidSignature)
    );
    canonical.push(0);
    let trailing = InstalledReceiptFrameV1 { canonical };
    for frame in [bad_signature, trailing] {
        let value = PrivateSettlementReceiptRecordV1::Installed(frame);
        let encoded = norito::encode_canonical(&value).unwrap();
        assert!(norito::decode_canonical::<PrivateSettlementReceiptRecordV1>(&encoded).is_err());
        let document = json::to_json(&value).unwrap();
        assert!(json::from_str::<PrivateSettlementReceiptRecordV1>(&document).is_err());
    }
    let oversized = InstalledReceiptFrameV1 {
        canonical: vec![0; current::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 + 1],
    };
    assert_eq!(oversized.receipt(), Err(MigrationError::ReceiptTooLarge));
}

#[test]
fn even_valid_commit_signatures_cannot_substitute_the_complete_prepare_digest() {
    let mut old = receipt();
    let id = old.manifest.bundle_id;
    for leg in &mut old.legs {
        leg.commit = certify(PrivateSettlementPhaseBodyV1 {
            prepared_bundle_digest: Hash::new(b"wrong complete barrier"),
            ..leg.commit.body
        });
    }
    assert_eq!(old.migrate(&id), Err(MigrationError::BindingMismatch));
}

#[test]
fn migration_rejects_wrong_key_geometry_body_and_output_contract() {
    let original = receipt();
    let key = original.manifest.bundle_id;
    assert_eq!(
        original.clone().migrate(&Hash::new(b"other")),
        Err(MigrationError::WrongKey)
    );
    let reject = |change: fn(&mut PrivateSettlementReceiptV1)| {
        let mut modified = original.clone();
        change(&mut modified);
        assert!(modified.migrate(&key).is_err());
    };
    reject(|row| row.finalized_height = 0);
    reject(|row| row.finalized_height = u64::MAX);
    reject(|row| row.legs.swap(0, 1));
    reject(|row| row.legs[0].prepare.signers_bitmap = 0b1111);
    reject(|row| row.legs[0].prepare.signers_bitmap = 0b1011);
    reject(|row| row.legs[1].commit.aggregate_signature.truncate(95));
    reject(|row| row.legs[0].prepare.aggregate_signature[2] ^= 1);
    reject(|row| row.legs[1].commit.authority_catalog_index = 0);
    reject(|row| row.legs[0].prepare.body.bundle_id = Hash::new(b"another bundle"));
    reject(|row| row.authority_catalog.rosters[0].validator_pops[3][0] ^= 1);
    reject(|row| row.legs[0].delta.encrypted_outputs[0].ciphertext[4..28].fill(0));
    reject(|row| row.legs[0].delta.encrypted_outputs[0].ciphertext[28..].fill(0));
    reject(|row| {
        let bytes = &mut row.legs[0].delta.encrypted_outputs[0].ciphertext;
        bytes.resize(PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1, 1);
        bytes[..4].copy_from_slice(b"IPH1");
    });
    let mut large = original;
    large.legs[0]
        .prepare
        .aggregate_signature
        .resize(current::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1, 0);
    assert_eq!(large.migrate(&key), Err(MigrationError::ReceiptTooLarge));
}
