//! Verify physical accounting against actual canonical records and independently calculated layouts.
use super::*;
use crate::account::{AccountController, AccountId, MultisigMember, MultisigPolicy};
use crate::da::{
    ingest::{DaIngestSignatureV1, DaPinScopeSignatureV1},
    pin_intent::tests::test_intent,
    types::StorageTicketId,
};
use crate::sorafs::pin_registry::ManifestDigest;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_model_base::topology::LaneId;
use norito::core::{DecodeFlagsGuard, Encoder, SerializePayload, header_flags};

fn fixture() -> DaPinIntentBundle {
    let mut first = test_intent(
        LaneId::new(4),
        8,
        2,
        StorageTicketId::new([2; 32]),
        ManifestDigest::new([3; 32]),
        Some("é漢🙂".into()),
    );
    let k = |seed| {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    };
    first.authorization.owner = AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            vec![
                MultisigMember::new(k(1), 1).unwrap(),
                MultisigMember::new(k(2), 2).unwrap(),
            ],
        )
        .unwrap(),
    );
    first.pin_scope_authorization.scope.alias = Some("different inner alias".into());
    first.authorization.signatures.push(DaIngestSignatureV1 {
        signer: k(2),
        signature: iroha_crypto::Signature::from_bytes(&[9; 96]),
    });
    first
        .pin_scope_authorization
        .signatures
        .push(DaPinScopeSignatureV1 {
            signer: k(1),
            signature: iroha_crypto::Signature::from_bytes(&[1; 3]),
        });
    let mut second = test_intent(
        LaneId::new(1),
        1,
        1,
        StorageTicketId::new([1; 32]),
        ManifestDigest::new([4; 32]),
        None,
    );
    second.pin_scope_authorization.scope.alias = Some(String::new());
    second.pin_scope_authorization.scope.owner = first.authorization.owner.clone();
    second.authorization.signatures.clear();
    // Invalid authentication, order and version remain independently observable to semantic validation.
    DaPinIntentBundle::from_untrusted_parts(17, vec![first, second])
}
fn bytes(v: &impl SerializePayload) -> Vec<u8> {
    let mut out = Vec::new();
    v.serialize(&mut Encoder::for_buffer(&mut out)).unwrap();
    out
}
fn source(v: &DaPinIntentBundle, pool: &AllocationBudget) -> (ChargedBuffer<u8>, SequenceSpan) {
    let wire = bytes(v);
    let mut input = ChargedBuffer::new(wire.len() + 5, pool).unwrap();
    input.append(&[7; 5]).unwrap();
    input.append(&wire).unwrap();
    (
        input,
        SequenceSpan {
            start: 5,
            end: 5 + wire.len(),
        },
    )
}
fn expected_bytes(v: &DaPinIntentBundle) -> usize {
    let mut total = ChargedShared::<Funded>::allocation_layout().size()
        + Layout::array::<DaPinIntent>(v.intents().len())
            .unwrap()
            .size()
        + Layout::array::<IntentCustody>(v.intents().len())
            .unwrap()
            .size();
    for row in v.intents() {
        total += row.alias.as_ref().map_or(0, String::len)
            + row
                .pin_scope_authorization
                .scope
                .alias
                .as_ref()
                .map_or(0, String::len);
        for owner in [
            &row.authorization.owner,
            &row.pin_scope_authorization.scope.owner,
        ] {
            owner
                .controller()
                .for_each_admission_clone_layout(|layout| total += layout.size())
                .unwrap();
            if let AccountController::Multisig(policy) = owner.controller() {
                total += Layout::array::<AllocationCharge>(policy.members().len())
                    .unwrap()
                    .size();
            }
        }
        let ingest = &row.authorization.signatures;
        let scope = &row.pin_scope_authorization.signatures;
        total += Layout::array::<DaIngestSignatureV1>(ingest.len())
            .unwrap()
            .size()
            + Layout::array::<DaPinScopeSignatureV1>(scope.len())
                .unwrap()
                .size()
            + Layout::array::<(AllocationCharge, AllocationCharge)>(ingest.len() + scope.len())
                .unwrap()
                .size();
        for (k, s) in ingest
            .iter()
            .map(|w| (&w.signer, &w.signature))
            .chain(scope.iter().map(|w| (&w.signer, &w.signature)))
        {
            total += k.retained_allocation_layout().size() + s.retained_allocation_layout().size();
        }
    }
    total
}
#[test]
fn exact_alias_controller_and_witness_charges_live_to_last_reader() {
    #[derive(norito::codec::Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::da::pin_intent::DaPinIntentBundle")]
    struct SoleWire {
        version: u16,
        intents: Vec<DaPinIntent>,
    }
    for flags in [
        0,
        header_flags::COMPACT_LEN,
        ncore::WireLayout::Dense.code(),
    ] {
        let _guard = DecodeFlagsGuard::enter(flags);
        for original in [fixture(), DaPinIntentBundle::default()] {
            let independent = SoleWire {
                version: original.version(),
                intents: original.intents().to_vec(),
            };
            assert_eq!(bytes(&independent), bytes(&original));
            let pool = AllocationBudget::new(8 << 20);
            let (input, span) = source(&original, &pool);
            let floor = pool.reserved_bytes();
            let mut plan = PreparedDaPinIntentBundle::from_source(&input, span, &pool).unwrap();
            plan.prepare(&input).unwrap();
            let result = plan
                .finish(&input)
                .unwrap_or_else(|_| panic!("complete pin graph"));
            assert_eq!(pool.reserved_bytes() - floor, expected_bytes(&original));
            assert!(result.admitted_to(&pool));
            assert!(!original.admitted_to(&pool));
            assert_eq!(original, result);
            assert_eq!(result.merkle_commitment(), original.merkle_commitment());
            assert_eq!(bytes(&result), bytes(&independent));
            let json = norito::json::to_json(&result).unwrap();
            assert_eq!(json, norito::json::to_json(&original).unwrap());
            let decoded: DaPinIntentBundle = norito::json::from_json(&json).unwrap();
            assert_eq!(decoded, original);
            assert!(!decoded.admitted_to(&pool));
            let other = result.clone();
            assert!(DaPinIntentBundle::ptr_eq(&result, &other));
            assert_eq!(result.intents().as_ptr(), other.intents().as_ptr());
            drop(result);
            drop(input);
            assert_eq!(pool.reserved_bytes(), expected_bytes(&original));
            drop(other);
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }
}
#[test]
fn control_refusal_retains_complete_graph_and_rejects_foreign_or_changed_input() {
    let _guard = DecodeFlagsGuard::enter(0);
    let pool = AllocationBudget::new(8 << 20);
    let v = fixture();
    let (mut input, span) = source(&v, &pool);
    let floor = pool.reserved_bytes();
    let mut plan = PreparedDaPinIntentBundle::from_source(&input, span, &pool).unwrap();
    let other_pool = AllocationBudget::new(8 << 20);
    let (foreign, _) = source(&v, &other_pool);
    assert!(matches!(plan.prepare(&foreign), Err(Error::ForeignPool)));
    pool.set_limit_bytes(floor);
    assert!(matches!(
        plan.prepare(&input),
        Err(Error::Buffer(ChargedBufferError::Admission(_))) | Err(Error::Admission(_))
    ));
    pool.set_limit_bytes(8 << 20);
    plan.prepare(&input).unwrap();
    let before = pool.reserved_bytes();
    let rows = plan.rows.value.as_ref().unwrap().as_slice().as_ptr();
    pool.set_limit_bytes(before);
    let (mut plan, cause) = plan.finish(&input).unwrap_err();
    assert!(matches!(cause, Error::Admission(_)));
    assert_eq!(plan.rows.value.as_ref().unwrap().as_slice().as_ptr(), rows);
    assert_eq!(pool.reserved_bytes(), before);
    input.as_mut_slice()[0] ^= 1;
    assert!(matches!(plan.prepare(&input), Err(Error::SourceChanged)));
    input.as_mut_slice()[0] ^= 1;
    {
        let _different = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
        assert!(matches!(plan.prepare(&input), Err(Error::SourceChanged)));
    }
    pool.set_limit_bytes(8 << 20);
    let result = plan
        .finish(&input)
        .unwrap_or_else(|_| panic!("same complete graph must resume"));
    drop(result);
    assert_eq!(pool.reserved_bytes(), floor);
}
#[test]
fn prepared_scope_witness_remains_bound_to_the_external_commitment() {
    use crate::da::types::BlobDigest;

    let intent = test_intent(
        LaneId::new(3),
        5,
        7,
        StorageTicketId::new([2; 32]),
        ManifestDigest::new([3; 32]),
        Some("pinned".into()),
    );
    let original = DaPinIntentBundle::new(vec![intent]);
    for flags in [
        0,
        header_flags::COMPACT_LEN,
        ncore::WireLayout::Dense.code(),
    ] {
        let _guard = DecodeFlagsGuard::enter(flags);
        let pool = AllocationBudget::new(8 << 20);
        let (input, span) = source(&original, &pool);
        let mut plan = PreparedDaPinIntentBundle::from_source(&input, span, &pool).unwrap();
        plan.prepare(&input).unwrap();
        let decoded = plan
            .finish(&input)
            .unwrap_or_else(|_| panic!("complete signed pin"));
        let authorization = &decoded.intents()[0].pin_scope_authorization;
        assert!(
            authorization
                .verify_canonical_signatures(&BlobDigest::default())
                .is_ok()
        );
        assert!(
            authorization
                .verify_canonical_signatures(&BlobDigest::new([1; 32]))
                .is_err()
        );
        assert_eq!(bytes(&decoded), bytes(&original));
    }
}

#[test]
fn prepared_ingest_rejects_a_request_content_hash_without_its_marker() {
    let _guard = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let mut intents = fixture().into_untrusted_intents();
    let hash = Hash::new(b"prepared pin request content marker");
    intents[0].authorization.request_content_hash = hash;
    let original = DaPinIntentBundle::from_untrusted_parts(1, intents);
    let pool = AllocationBudget::new(8 << 20);
    let (mut input, span) = source(&original, &pool);
    let offset = input
        .as_slice()
        .windows(Hash::LENGTH)
        .position(|window| window == hash.as_ref())
        .expect("encoded request content hash");
    input.as_mut_slice()[offset + Hash::LENGTH - 1] &= !1;
    let floor = pool.reserved_bytes();
    let mut plan = PreparedDaPinIntentBundle::from_source(&input, span, &pool).unwrap();
    assert!(matches!(
        plan.prepare(&input),
        Err(Error::Decode(error))
            if matches!(error.error(), norito::Error::InvalidValue { context: "hash lsb" })
    ));
    assert!(plan.published().is_none());
    drop(plan);
    assert_eq!(pool.reserved_bytes(), floor);
}

#[test]
fn truncated_record_refunds_every_partial_child() {
    let _guard = DecodeFlagsGuard::enter(0);
    let pool = AllocationBudget::new(8 << 20);
    let (input, span) = source(&fixture(), &pool);
    let floor = pool.reserved_bytes();
    for end in [span.start, span.start + 1, span.end - 1] {
        let mut plan = PreparedDaPinIntentBundle::from_source(
            &input,
            SequenceSpan {
                start: span.start,
                end,
            },
            &pool,
        )
        .unwrap();
        assert!(matches!(plan.prepare(&input), Err(Error::Decode(_))));
        drop(plan);
        assert_eq!(pool.reserved_bytes(), floor);
    }
}

#[test]
fn invalid_last_scope_signature_retains_the_original_cause_and_sets_no_ready_value() {
    let _layout = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let mut intents = fixture().into_untrusted_intents();
    let scope = &mut intents.last_mut().unwrap().pin_scope_authorization;
    scope.signatures.last_mut().unwrap().signature = iroha_crypto::Signature::from_bytes(&[0; 64]);
    let original = DaPinIntentBundle::from_untrusted_parts(1, intents);
    let pool = AllocationBudget::new(8 << 20);
    let (source, span) = source(&original, &pool);
    let initial = pool.reserved_bytes();
    let mut plan = PreparedDaPinIntentBundle::from_source(&source, span, &pool).unwrap();
    assert!(matches!(
        plan.prepare(&source),
        Err(Error::Signature(PreparedCryptoDecodeError::Signature(_)))
    ));
    assert!(pool.reserved_bytes() > initial);
    assert!(plan.published().is_none());
    let (plan, error) = plan.finish(&source).unwrap_err();
    assert!(matches!(error, Error::Invariant(_)));
    drop(plan);
    assert_eq!(pool.reserved_bytes(), initial);
}
