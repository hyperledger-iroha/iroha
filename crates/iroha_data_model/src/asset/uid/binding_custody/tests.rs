//! Binding decode controls, retries and canonical parity.
use super::*;
use crate::{
    account::{MultisigMember, MultisigPolicy},
    amx_prepare_streaming_allocations::with_nth_exact_allocation_denial,
};
use iroha_crypto::{Algorithm, KeyPair};

fn fixture(multisig: bool) -> AssetUidBindingV1 {
    let key = |seed| {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    };
    let account = if multisig {
        AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(key(11), 1).unwrap(),
                    MultisigMember::new(key(22), 2).unwrap(),
                ],
            )
            .unwrap(),
        )
    } else {
        AccountId::new(key(11))
    };
    AssetUidBindingV1 {
        asset_definition_id: crate::sccp::escrow::sccp_taira_xor_asset_definition_id(),
        account_id: account,
        uid: [7; 32],
    }
}
fn decode(
    bytes: &[u8],
    pool: &AllocationBudget,
) -> Result<AssetUidBindingV1, OwnedPreparedDecodeError<Error>> {
    decode_asset_uid_binding_with_owned_controls(
        bytes,
        norito::canonical_decode_limits(bytes.len()),
        pool,
    )
}

#[test]
fn binding_matches_ordinary_and_retires_its_controls() {
    for multi in [false, true] {
        let expected = fixture(multi);
        let bytes = norito::encode_canonical(&expected).unwrap();
        assert_eq!(
            norito::decode_canonical::<AssetUidBindingV1>(&bytes).unwrap(),
            expected
        );
        let pool = AllocationBudget::new(1 << 20);
        let complete = decode(&bytes, &pool).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(complete, expected);
        assert_eq!(norito::encode_canonical(&complete).unwrap(), bytes);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn binding_retry_of_the_same_source_completes_and_a_finished_decoder_refuses() {
    let expected = fixture(true);
    let frame = norito::encode_canonical(&expected).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let mut pending = PendingAssetUidBindingDecodeV1::new(&pool);
    assert!(pending.finish().is_err(), "nothing was decoded yet");
    let limits = norito::canonical_decode_limits(frame.len());
    pending.decode(&frame, limits).unwrap();
    pending.decode(&frame, limits).unwrap();
    assert!(pending.belongs_to(&pool));
    assert_eq!(pending.finish().unwrap(), expected);
    assert!(matches!(
        pending.decode(&frame, limits),
        Err(OwnedPreparedDecodeError::Decode(
            PreparedDecodeError::Destination(Error::Invariant(_))
        ))
    ));
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn binding_header_precedes_exhausted_pool_and_malformed_frames_match_ordinary() {
    let frame = norito::encode_canonical(&fixture(false)).unwrap();
    let mut bad_magic = frame.clone();
    bad_magic[0] = 0;
    let empty = AllocationBudget::new(0);
    assert!(
        matches!(decode(&bad_magic, &empty), Err(OwnedPreparedDecodeError::Decode(PreparedDecodeError::Codec(error))) if matches!(error.error(), norito::Error::InvalidMagic))
    );
    assert!(matches!(
        decode(&frame, &empty),
        Err(OwnedPreparedDecodeError::Admission(_))
    ));
    let mut trailing = frame.clone();
    trailing.push(0);
    let mut changed = frame.clone();
    *changed.last_mut().unwrap() ^= 1;
    for invalid in [&frame[..4], &frame[..frame.len() - 1], &trailing, &changed] {
        assert!(norito::decode_canonical::<AssetUidBindingV1>(invalid).is_err());
        let pool = AllocationBudget::new(1 << 20);
        assert!(decode(invalid, &pool).is_err());
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn binding_owned_prepared_entry_retains_both_physical_control_failures() {
    let frame = norito::encode_canonical(&fixture(false)).unwrap();
    let layout = PreparedDecodeWorkspace::allocation_layouts()[0];
    for index in 0..2 {
        let pool = AllocationBudget::new(1 << 20);
        let (result, refused) =
            with_nth_exact_allocation_denial(layout, index, || decode(&frame, &pool));
        assert!(refused);
        assert!(
            matches!(result, Err(OwnedPreparedDecodeError::Decode(PreparedDecodeError::Scope(ncore::PreparedDecodeScopeError::Allocation(iroha_allocation::PrepaidSharedError::Allocator {requested_bytes})))) if requested_bytes == layout.size())
        );
        assert_eq!(pool.reserved_bytes(), 0);
        assert!(decode(&frame, &pool).is_ok());
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
