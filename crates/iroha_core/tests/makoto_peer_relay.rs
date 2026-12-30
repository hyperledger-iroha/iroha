//! Check the Makoto observer's envelope fixtures against the real receive-credit record encoder.
//!
//! The records in `tests/fixtures/makoto_peer_relay` mirror the Makoto observer's fixtures in the
//! iroha-makoto repository (`bins/iroha3_peer/tests/fixtures`). A change here must be mirrored there.
use iroha_core::{NetworkMessage, sumeragi::net::SumeragiFrame};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_model_base::peer::PeerId;
use iroha_p2p::network::link_record_for_test;
use iroha_sumeragi::{
    message::{PayloadRequest, SyncRequest, SyncResponse, WireMessage, traffic_class_of_frame},
    types::Hash32,
};

#[test]
fn direct_request_and_response_match_makoto() {
    let peer = |seed| {
        PeerId::from(
            KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal)
                .public_key()
                .clone(),
        )
    };
    let observer = peer(1);
    let validator = peer(2);
    let instance = Hash32([3; 32]);
    let message = |wire: WireMessage| {
        NetworkMessage::Sumeragi(SumeragiFrame::new(instance, wire.encode().unwrap()).into())
    };
    let req = WireMessage::SyncRequest(SyncRequest {
        instance,
        from_height: 2,
        max_count: 1,
        max_bytes: 65535,
    });
    let resp = WireMessage::SyncResponse(SyncResponse {
        instance,
        blocks: vec![],
    });
    let sent =
        link_record_for_test(observer.clone(), Some(validator.clone()), message(req)).unwrap();
    let row = WireMessage::PayloadRequest(PayloadRequest {
        instance,
        height: 2,
        block_hash: Hash32([4; 32]),
    });
    let inner = row.encode().unwrap();
    let sent_row =
        link_record_for_test(observer.clone(), Some(validator.clone()), message(row)).unwrap();
    assert_eq!(
        sent_row.as_slice(),
        include_bytes!("fixtures/makoto_peer_relay/relay_row_request.bin")
    );
    // The production classifier reads the authenticated frame header and u32 tag.
    // The bytes after this prefix are immaterial to raw transport admission.
    let classes = [2, 0, 0, 0, 0, 0, 0, 4, 0, 2, 0, 4, 255];
    for (tag, expected) in classes.into_iter().enumerate() {
        let mut bytes = inner.clone();
        bytes[40..44].copy_from_slice(&(tag as u32).to_le_bytes());
        let class = traffic_class_of_frame(&bytes)
            .map(iroha_core::sumeragi::net::admission_of_class)
            .map_or(255, |c| c.index());
        assert_eq!(class, expected, "wire tag {tag}");
    }
    let received = link_record_for_test(validator, Some(observer), message(resp)).unwrap();
    assert_eq!(
        sent.as_slice(),
        include_bytes!("fixtures/makoto_peer_relay/relay_request.bin")
    );
    assert_eq!(
        received.as_slice(),
        include_bytes!("fixtures/makoto_peer_relay/relay_response.bin")
    );
}
