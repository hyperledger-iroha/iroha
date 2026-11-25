//! Physical allocator refusals inside both independent pin authorizations.
use super::*;
use iroha_allocation::{AllocationBudget, ChargedBuffer, ChargedBufferError};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    da::{
        ingest::{
            DaIngestAuthorizationV1, DaIngestSignatureV1, DaPinScopeAuthorizationV1,
            DaPinScopeSignatureV1, DaPinScopeV1,
        },
        pin_intent::{
            DaPinIntent, DaPinIntentBundle, DaPinIntentCustodyError, PreparedDaPinIntentBundle,
        },
        types::{BlobDigest, StorageTicketId},
    },
    sorafs::pin_registry::ManifestDigest,
};
use iroha_model_base::topology::LaneId;
use norito::core::SequenceSpan;

fn fixture() -> DaPinIntentBundle {
    let kp = KeyPair::try_from_seed(vec![29; 32], Algorithm::Ed25519).unwrap();
    let signer = kp.public_key();
    let ingest = DaIngestAuthorizationV1 {
        network_id: NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"pin-custody"),
        )),
        owner: AccountId::new(signer.clone()),
        lane_id: LaneId::new(0),
        epoch: 7,
        sequence: 1,
        payload_hash: BlobDigest::new([1; 32]),
        payload_bytes: 17,
        request_content_hash: BlobDigest::new([2; 32]),
        signatures: vec![DaIngestSignatureV1 {
            signer: signer.clone(),
            signature: Signature::from_bytes(&[17; 947]),
        }],
    };
    let scope = DaPinScopeV1::new(
        &ingest,
        StorageTicketId::new([3; 32]),
        ManifestDigest::new([4; 32]),
        Default::default(),
        Some("b".repeat(935)),
    );
    // Distinct nonempty lengths identify four separate real allocator requests.
    let mut intent = DaPinIntent::new(
        ingest,
        DaPinScopeAuthorizationV1 {
            scope,
            signatures: vec![DaPinScopeSignatureV1 {
                signer: signer.clone(),
                signature: Signature::from_bytes(&[19; 953]),
            }],
        },
    );
    intent.alias = Some("a".repeat(937));
    DaPinIntentBundle::new(vec![intent])
}

#[test]
fn same_prepaid_alias_and_witness_backings_resume_after_physical_refusal() {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let original = fixture();
    let mut wire = Vec::new();
    original
        .serialize(&mut Encoder::for_buffer(&mut wire))
        .unwrap();
    // A controller and a signer in each authorization use identical 33-byte Ed25519
    // compact backings. Select each original allocation by its position in the walk.
    for (layout, skip) in [
        (Layout::new::<SequenceSpan>(), 0),
        (Layout::new::<DaPinIntent>(), 0),
        (Layout::array::<u8>(937).unwrap(), 0),
        (Layout::array::<u8>(947).unwrap(), 0),
        (Layout::array::<u8>(935).unwrap(), 0),
        (Layout::array::<u8>(953).unwrap(), 0),
        (Layout::array::<u8>(33).unwrap(), 0),
        (Layout::array::<u8>(33).unwrap(), 1),
        (Layout::array::<u8>(33).unwrap(), 2),
        (Layout::array::<u8>(33).unwrap(), 3),
    ] {
        let pool = AllocationBudget::new(1 << 20);
        let mut source = ChargedBuffer::new(wire.len(), &pool).unwrap();
        source.append(&wire).unwrap();
        let floor = pool.reserved_bytes();
        let mut pending = PreparedDaPinIntentBundle::from_source(
            &source,
            SequenceSpan {
                start: 0,
                end: wire.len(),
            },
            &pool,
        )
        .unwrap();
        let attempt = refused(layout, skip, || pending.prepare(&source));
        assert!(
            matches!(
                attempt,
                Err(DaPinIntentCustodyError::Buffer(
                    ChargedBufferError::Allocator { .. }
                ))
            ),
            "{attempt:?}"
        );
        let reserved = pool.reserved_bytes();
        assert!(reserved >= floor + layout.size());
        assert!(pending.belongs_to(&pool));
        // A fresh charge would now be refused. The allocator must still receive
        // exactly the original prepaid request when this attempt resumes.
        pool.set_limit_bytes(reserved - 1);
        let attempt = refused(layout, 0, || pending.prepare(&source));
        assert!(
            matches!(
                attempt,
                Err(DaPinIntentCustodyError::Buffer(
                    ChargedBufferError::Allocator { .. }
                ))
            ),
            "{attempt:?}"
        );
        assert_eq!(reserved, pool.reserved_bytes());
        pool.set_limit_bytes(1 << 20);
        pending.prepare(&source).unwrap();
        let admitted = pending
            .finish(&source)
            .unwrap_or_else(|_| panic!("prepared graph must finish"));
        assert_eq!(original, admitted);
        let other = admitted.clone();
        assert!(DaPinIntentBundle::ptr_eq(&admitted, &other));
        drop(admitted);
        assert!(other.admitted_to(&pool));
        drop(other);
        assert_eq!(floor, pool.reserved_bytes());
    }
}

#[test]
fn immutable_control_keeps_its_original_charge_on_allocator_refusal() {
    let _flags = DecodeFlagsGuard::enter(0);
    let original = fixture();
    let mut wire = Vec::new();
    original
        .serialize(&mut Encoder::for_buffer(&mut wire))
        .unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let mut source = ChargedBuffer::new(wire.len(), &pool).unwrap();
    source.append(&wire).unwrap();
    let floor = pool.reserved_bytes();
    let prepare = || {
        let mut p = PreparedDaPinIntentBundle::from_source(
            &source,
            SequenceSpan {
                start: 0,
                end: wire.len(),
            },
            &pool,
        )
        .unwrap();
        p.prepare(&source).unwrap();
        p
    };
    // Record the only allocation in a successful final transfer. Use that
    // observed layout to refuse the exact immutable shell in the second pass.
    let warm = prepare();
    CAPTURE_NEXT.with(|next| assert!(!next.replace(true)));
    let mut result = None;
    let count = allocations_during(|| {
        result = Some(
            warm.finish(&source)
                .unwrap_or_else(|_| panic!("warm transfer")),
        )
    });
    assert_eq!(count, 1);
    drop(result);
    let layout = CAPTURED.with(|slot| slot.take().expect("exact shell allocation"));
    let prepared = prepare();
    let before = pool.reserved_bytes();
    let (plan, cause) = refused(layout, 0, || prepared.finish(&source)).unwrap_err();
    assert!(matches!(
        cause,
        DaPinIntentCustodyError::Control(iroha_allocation::SharedFromChargeError::Allocator { .. })
    ));
    assert_eq!(pool.reserved_bytes(), before + layout.size());
    pool.set_limit_bytes(before);
    let (plan, cause) = refused(layout, 0, || plan.finish(&source)).unwrap_err();
    assert!(matches!(
        cause,
        DaPinIntentCustodyError::Control(iroha_allocation::SharedFromChargeError::Allocator { .. })
    ));
    let owner = plan
        .finish(&source)
        .unwrap_or_else(|_| panic!("finish with original prepaid control"));
    assert_eq!(owner, original);
    drop(owner);
    assert_eq!(pool.reserved_bytes(), floor);
}
