//! The full canonical block reader must publish the original funded field-four graph.
use super::*;
use crate::da::types::StorageTicketId;
use crate::sorafs::pin_registry::ManifestDigest;
use iroha_model_base::topology::LaneId;

#[test]
fn da_pin_intent_block_reader_keeps_original_alias_and_signature_allocations() {
    let mut original = fixture(0);
    let mut intent = crate::block::tests::test_pin_intent(
        LaneId::new(1),
        2,
        3,
        StorageTicketId::new([4; 32]),
        ManifestDigest::new([5; 32]),
    );
    intent.alias = Some("outer".into());
    intent.pin_scope_authorization.scope.alias = Some("inner".into());
    intent.pin_scope_authorization.signatures[0].signature =
        iroha_crypto::Signature::from_bytes(&[0x67; 349]);
    let pins = DaPinIntentBundle::new(vec![intent]);
    original
        .payload
        .header
        .set_da_pin_intents_hash(pins.merkle_commitment());
    original.payload.da_pin_intents = Some(pins);
    let wire = original.encode_wire().unwrap();
    let pool = AllocationBudget::new(4 << 20);
    let (input, span) = source_for(&original, &pool);
    let floor = pool.reserved_bytes();
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
    let block = decoder
        .decode(&input, span, norito::canonical_decode_limits(wire.len()))
        .unwrap();
    assert_eq!(wire, block.encode_wire().unwrap());
    let original_owner = decoder.retained_da_pin_intents(&input).unwrap().unwrap();
    assert!(DaPinIntentBundle::ptr_eq(
        original_owner,
        block.da_pin_intents().unwrap()
    ));
    // Only the scope witness exceeds this per-sequence ceiling. A cached reader
    // must still pay the full Norito work under the current attempt's limits.
    let narrow = norito::core::DecodeLimits::new(348, 1 << 20, 1 << 20, 1 << 20, 64);
    let fresh_pool = AllocationBudget::new(4 << 20);
    let (fresh_input, fresh_span) = source_for(&original, &fresh_pool);
    let mut fresh = PreparedSignedBlockSignaturesDecode::new(&fresh_pool).unwrap();
    assert!(fresh.decode(&fresh_input, fresh_span, narrow).is_err());
    assert!(decoder.decode(&input, span, narrow).is_err());
    let funded = pool.reserved_bytes();
    pool.set_limit_bytes(funded);
    let replay = decoder
        .decode(&input, span, norito::canonical_decode_limits(wire.len()))
        .unwrap();
    assert_eq!(funded, pool.reserved_bytes());
    assert!(DaPinIntentBundle::ptr_eq(
        replay.da_pin_intents().unwrap(),
        block.da_pin_intents().unwrap()
    ));
    drop(replay);
    let reader = block.clone();
    drop(block);
    decoder.clear_consumed();
    drop(decoder);
    assert!(reader.da_pin_intents().unwrap().admitted_to(&pool));
    drop(reader);
    assert_eq!(pool.reserved_bytes(), floor);
}
