#[test]
fn consensus_ingress_rate_limit_drops_burst() {
    let peer = sample_peer();
    let msg = limited_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        None,
        None,
        None,
        None,
        PenaltyConfig {
            threshold: 0,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(1),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &msg, 32), None);
    assert_eq!(
        limiter.should_drop(&peer, &msg, 32),
        Some(ConsensusIngressDropReason::Rate)
    );
}

#[test]
fn consensus_ingress_critical_bypasses_limited_bucket() {
    let peer = sample_peer();
    let msg = limited_msg();
    let vote = v2_vote_msg();
    let proposal = v2_proposal_msg();
    let chunk = sumeragi_msg(v2_payload_chunk_block_message());
    let request = sumeragi_msg(sumeragi_v2_commit_certificate_request());
    let lane_proposal = lane_block_proposal_msg();
    let lane_vote = lane_block_vote_msg(Phase::Prepare);
    let lane_qc = lane_block_qc_msg(Phase::Commit);
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        None,
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(32),
            burst: nz_u32(32),
        }),
        None,
        PenaltyConfig {
            threshold: 1,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(10),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &msg, 1), None);
    assert_eq!(
        limiter.should_drop(&peer, &msg, 1),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(limiter.should_drop(&peer, &vote, 1), None);
    assert_eq!(limiter.should_drop(&peer, &proposal, 1), None);
    assert_eq!(limiter.should_drop(&peer, &chunk, 1), None);
    assert_eq!(limiter.should_drop(&peer, &request, 1), None);
    assert_eq!(limiter.should_drop(&peer, &lane_proposal, 1), None);
    assert_eq!(limiter.should_drop(&peer, &lane_vote, 1), None);
    assert_eq!(limiter.should_drop(&peer, &lane_qc, 1), None);
}

#[test]
fn consensus_ingress_proposal_uses_critical_bucket() {
    let peer = sample_peer();
    let msg = limited_msg();
    let proposal = v2_proposal_msg();
    let lane_proposal = lane_block_proposal_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        None,
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(20),
            burst: nz_u32(20),
        }),
        None,
        PenaltyConfig {
            threshold: 0,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(1),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &msg, 1), None);
    assert_eq!(
        limiter.should_drop(&peer, &msg, 1),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(limiter.should_drop(&peer, &proposal, 1), None);
    assert_eq!(limiter.should_drop(&peer, &lane_proposal, 1), None);
}

#[test]
fn consensus_ingress_v2_uses_critical_bucket() {
    let policy = ConsensusIngressLimiter::ingress_policy(&v2_vote_msg());

    assert_eq!(policy.rate_class, Some(IngressRateClass::Critical));
    assert!(!policy.apply_penalty);
}

#[test]
fn block_message_meta_labels_lane_block_messages() {
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockProposal(
            sample_lane_block_proposal()
        )),
        ("LaneBlockProposal", Some(5), Some(7))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneExecutablePayload(
            sample_lane_executable_payload()
        )),
        ("LaneExecutablePayload", Some(5), Some(7))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockNewViewVote(
            sample_lane_block_new_view_vote()
        )),
        ("LaneBlockNewViewVote", Some(5), Some(8))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockNewViewCertificate(
            sample_lane_block_new_view_certificate()
        )),
        ("LaneBlockNewViewCertificate", Some(5), Some(8))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockVote(
            sample_lane_block_vote(Phase::Prepare)
        )),
        ("LaneBlockPrepareVote", Some(5), Some(7))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockVote(
            sample_lane_block_vote(Phase::Commit)
        )),
        ("LaneBlockVote", Some(5), Some(7))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockQc(sample_lane_block_qc(
            Phase::Prepare
        ))),
        ("LaneBlockPrepareCert", Some(5), Some(7))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&BlockMessage::LaneBlockQc(sample_lane_block_qc(
            Phase::Commit
        ))),
        ("LaneBlockCert", Some(5), Some(7))
    );
}

#[test]
fn block_message_meta_reports_v2_round_when_available() {
    assert_eq!(
        NetworkRelayShared::block_message_meta(&v2_vote_block_message()),
        ("SumeragiV2PrepareVote", Some(5), Some(7))
    );
    assert_eq!(
        NetworkRelayShared::block_message_meta(&v2_payload_chunk_block_message()),
        ("SumeragiV2PayloadChunk", None, None)
    );
}

#[test]
fn autonomous_lane_messages_use_expected_ingress_buckets() {
    let payload = sumeragi_msg(BlockMessage::LaneExecutablePayload(
        sample_lane_executable_payload(),
    ));
    let new_view_vote = sumeragi_msg(BlockMessage::LaneBlockNewViewVote(
        sample_lane_block_new_view_vote(),
    ));
    let new_view_certificate = sumeragi_msg(BlockMessage::LaneBlockNewViewCertificate(
        sample_lane_block_new_view_certificate(),
    ));
    let drain_vote = lane_drain_vote_msg();

    assert_eq!(
        ConsensusIngressLimiter::ingress_policy(&payload).rate_class,
        Some(IngressRateClass::Critical)
    );
    assert_eq!(
        ConsensusIngressLimiter::ingress_policy(&new_view_vote).rate_class,
        Some(IngressRateClass::Critical)
    );
    assert_eq!(
        ConsensusIngressLimiter::ingress_policy(&new_view_certificate).rate_class,
        Some(IngressRateClass::Critical)
    );
    assert_eq!(
        ConsensusIngressLimiter::ingress_policy(&drain_vote).rate_class,
        Some(IngressRateClass::Critical)
    );
}

#[test]
fn certified_merge_sidecar_close_is_limited_but_responder_controls_are_critical() {
    let (close, close_ack, generation_hint) = certified_merge_sidecar_control_messages();

    let close_policy = ConsensusIngressLimiter::ingress_policy(&close);
    assert_eq!(close_policy.rate_class, Some(IngressRateClass::Limited));
    assert!(close_policy.apply_penalty);

    for message in [&close_ack, &generation_hint] {
        let policy = ConsensusIngressLimiter::ingress_policy(message);
        assert_eq!(policy.rate_class, Some(IngressRateClass::Critical));
        assert!(!policy.apply_penalty);
    }
}

#[test]
fn certified_merge_sidecar_messages_preserve_ingress_reply_route() {
    use iroha_core::merge_sidecar::{
        CERTIFIED_MERGE_SIDECAR_VERSION_V1, CertifiedMergeSidecarChunkV1,
        CertifiedMergeSidecarMessage, CertifiedMergeSidecarRequestV1,
        CertifiedMergeSidecarSemanticSequenceV1, CertifiedMergeSidecarServiceGenerationV1,
        CertifiedMergeSidecarStreamEpochV1,
    };
    use iroha_p2p::network::NetworkReplyRouteTestFixture;

    let (close, close_ack, generation_hint) = certified_merge_sidecar_control_messages();
    let into_sidecar = |message| {
        let iroha_core::NetworkMessage::CertifiedMergeSidecar(message) = message else {
            panic!("fixture must contain a certified merge-sidecar message");
        };
        std::sync::Arc::unwrap_or_clone(message)
    };
    let close = into_sidecar(close);
    let close_ack = into_sidecar(close_ack);
    let generation_hint = into_sidecar(generation_hint);

    let requester = PeerId::new(KeyPair::random().public_key().clone());
    let responder = PeerId::new(KeyPair::random().public_key().clone());
    let stream_epoch = CertifiedMergeSidecarStreamEpochV1(
        NonZeroU64::new(1).expect("sidecar stream epoch is non-zero"),
    );
    let entry_hash = HashOf::from_untyped_unchecked(Hash::new(b"sidecar route entry"));
    let reference_digest = Hash::new(b"sidecar route reference");
    let mut request = CertifiedMergeSidecarRequestV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        stream_epoch,
        semantic_sequence: CertifiedMergeSidecarSemanticSequenceV1(
            NonZeroU64::new(1).expect("sidecar semantic sequence is non-zero"),
        ),
        closed_through: 0,
        request_id: Hash::prehashed([0; Hash::LENGTH]),
        entry_hash,
        encoded_len: 1,
        epoch_id: 1,
        reference_digest,
        requester: requester.clone(),
        responder: responder.clone(),
    };
    request.request_id = request.canonical_request_id();
    let chunk = CertifiedMergeSidecarChunkV1 {
        version: request.version,
        service_generation: request.service_generation,
        stream_epoch: request.stream_epoch,
        semantic_sequence: request.semantic_sequence,
        request_id: request.request_id,
        entry_hash: request.entry_hash,
        encoded_len: request.encoded_len,
        epoch_id: request.epoch_id,
        reference_digest: request.reference_digest,
        requester,
        responder,
        chunk_index: 0,
        chunk_count: 1,
        bytes: vec![0xA5],
    };

    let authenticated_via = PeerId::new(KeyPair::random().public_key().clone());
    let semantic_sender = PeerId::new(KeyPair::random().public_key().clone());
    let mut routes = NetworkReplyRouteTestFixture::new(authenticated_via);
    for message in [
        CertifiedMergeSidecarMessage::Request(request),
        close,
        close_ack,
        generation_hint,
        CertifiedMergeSidecarMessage::Chunk(chunk),
    ] {
        let route = routes.mint(semantic_sender.clone());
        let retained = super::certified_merge_sidecar_ingress_reply_route(&message, route.clone());
        assert!(retained.same_delivery(&route));
    }
}

#[test]
fn lane_drain_vote_cannot_bypass_critical_rate_or_wire_size_limits() {
    let peer = sample_peer();
    let vote = lane_drain_vote_msg();
    let encoded_len = norito::to_bytes(&vote)
        .expect("encode lane-drain vote")
        .len();
    assert!(encoded_len <= MAX_LANE_DRAIN_VOTE_WIRE_BYTES);

    let mut unconfigured = ConsensusIngressLimiter::new(
        None,
        None,
        None,
        None,
        None,
        None,
        PenaltyConfig {
            threshold: 0,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(1),
        },
    );
    assert_eq!(
        unconfigured.should_drop(&peer, &vote, MAX_LANE_DRAIN_VOTE_WIRE_BYTES + 1),
        Some(ConsensusIngressDropReason::Bytes),
        "the hard cap must apply even when configurable byte buckets are disabled"
    );

    let mut rate_limited = ConsensusIngressLimiter::new(
        None,
        None,
        None,
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        PenaltyConfig {
            threshold: 0,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(1),
        },
    );
    assert_eq!(rate_limited.should_drop(&peer, &vote, encoded_len), None);
    assert_eq!(
        rate_limited.should_drop(&peer, &vote, encoded_len),
        Some(ConsensusIngressDropReason::Rate)
    );
}

#[test]
fn consensus_ingress_critical_rate_limit_drops_burst() {
    let peer = sample_peer();
    let vote = v2_vote_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        None,
        None,
        None,
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        PenaltyConfig {
            threshold: 1,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(10),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &vote, 1), None);
    assert_eq!(
        limiter.should_drop(&peer, &vote, 1),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(
        limiter.should_drop(&peer, &vote, 1),
        Some(ConsensusIngressDropReason::Rate)
    );
}

#[test]
fn consensus_ingress_bulk_messages_use_bulk_bucket() {
    fn assert_bulk(peer: &Peer, msg: &iroha_core::NetworkMessage) {
        let standard = limited_msg();
        let mut limiter = ConsensusIngressLimiter::new(
            Some(BucketConfig {
                rate_per_sec: nz_u32(1),
                burst: nz_u32(1),
            }),
            None,
            Some(BucketConfig {
                rate_per_sec: nz_u32(2),
                burst: nz_u32(2),
            }),
            None,
            None,
            None,
            PenaltyConfig {
                threshold: 0,
                window: Duration::from_secs(1),
                cooldown: Duration::from_secs(1),
            },
        );

        assert_eq!(limiter.should_drop(peer, &standard, 1), None);
        assert_eq!(
            limiter.should_drop(peer, &standard, 1),
            Some(ConsensusIngressDropReason::Rate)
        );
        assert_eq!(limiter.should_drop(peer, msg, 1), None);
        assert_eq!(limiter.should_drop(peer, msg, 1), None);
        assert_eq!(
            limiter.should_drop(peer, msg, 1),
            Some(ConsensusIngressDropReason::Rate)
        );
    }

    let peer = sample_peer();
    assert_bulk(&peer, &v2_certified_body_response_msg());
}

#[test]
fn consensus_ingress_bytes_limit_drops_oversize() {
    let peer = sample_peer();
    let msg = limited_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(10),
            burst: nz_u32(10),
        }),
        None,
        None,
        None,
        None,
        PenaltyConfig {
            threshold: 0,
            window: Duration::from_secs(1),
            cooldown: Duration::from_secs(1),
        },
    );

    assert_eq!(
        limiter.should_drop(&peer, &msg, 20),
        Some(ConsensusIngressDropReason::Bytes)
    );
    assert_eq!(limiter.should_drop(&peer, &msg, 5), None);
}

#[test]
fn low_priority_ingress_rate_limit_drops_burst() {
    let peer = sample_peer();
    let mut limiter = LowPriorityIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
    );

    assert_eq!(limiter.should_drop(&peer, 32), None);
    assert_eq!(
        limiter.should_drop(&peer, 32),
        Some(LowPriorityIngressDropReason::Rate)
    );
}

#[test]
fn low_priority_ingress_bytes_limit_drops_oversize() {
    let peer = sample_peer();
    let mut limiter = LowPriorityIngressLimiter::new(
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
    );

    assert_eq!(
        limiter.should_drop(&peer, 2),
        Some(LowPriorityIngressDropReason::Bytes)
    );
    assert_eq!(limiter.should_drop(&peer, 1), None);
}

#[test]
fn dedicated_subscriber_message_set_includes_torii_proxy_frames() {
    let request = torii_proxy_request_msg();
    let response = torii_proxy_response_msg();

    assert!(NetworkRelayShared::is_handled_by_dedicated_subscriber(
        &request
    ));
    assert!(NetworkRelayShared::is_handled_by_dedicated_subscriber(
        &response
    ));
    assert!(!NetworkRelayShared::is_handled_by_dedicated_subscriber(
        &v2_vote_msg()
    ));
}

#[test]
fn consensus_ingress_penalty_skips_critical_messages() {
    let peer = sample_peer();
    let msg = limited_msg();
    let vote = v2_vote_msg();
    let proposal = v2_proposal_msg();
    let chunk = sumeragi_msg(v2_payload_chunk_block_message());
    let request = sumeragi_msg(sumeragi_v2_commit_certificate_request());
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        None,
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(10),
            burst: nz_u32(10),
        }),
        None,
        PenaltyConfig {
            threshold: 1,
            window: Duration::from_secs(5),
            cooldown: Duration::from_secs(30),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &msg, 8), None);
    assert_eq!(
        limiter.should_drop(&peer, &msg, 8),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(limiter.should_drop(&peer, &vote, 8), None);
    assert_eq!(limiter.should_drop(&peer, &proposal, 8), None);
    assert_eq!(limiter.should_drop(&peer, &chunk, 8), None);
    assert_eq!(limiter.should_drop(&peer, &request, 8), None);
}

#[test]
fn consensus_ingress_penalty_skips_bulk_messages() {
    let peer = sample_peer();
    let bulk = v2_certified_body_response_msg();
    let standard = limited_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        Some(BucketConfig {
            rate_per_sec: nz_u32(10),
            burst: nz_u32(10),
        }),
        None,
        PenaltyConfig {
            threshold: 1,
            window: Duration::from_secs(5),
            cooldown: Duration::from_secs(30),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &bulk, 8), None);
    assert_eq!(
        limiter.should_drop(&peer, &bulk, 8),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(limiter.should_drop(&peer, &standard, 8), None);
}

#[test]
fn consensus_ingress_critical_fallback_applies_penalty_when_unset() {
    let peer = sample_peer();
    let vote = v2_vote_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        None,
        None,
        None,
        None,
        PenaltyConfig {
            threshold: 1,
            window: Duration::from_secs(5),
            cooldown: Duration::from_secs(30),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &vote, 1), None);
    assert_eq!(
        limiter.should_drop(&peer, &vote, 1),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(
        limiter.should_drop(&peer, &vote, 1),
        Some(ConsensusIngressDropReason::Penalty)
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn consensus_ingress_topic_label_tracks_payload_topics() {
    let payload = v2_certified_body_response_msg();
    assert_eq!(
        NetworkRelayShared::consensus_ingress_topic_label(&payload),
        Some("ConsensusPayload")
    );

    let chunk = sumeragi_msg(v2_payload_chunk_block_message());
    assert_eq!(
        NetworkRelayShared::consensus_ingress_topic_label(&chunk),
        Some("ConsensusChunk")
    );

    let vote = v2_vote_msg();
    assert_eq!(
        NetworkRelayShared::consensus_ingress_topic_label(&vote),
        None
    );

    let drain_vote = lane_drain_vote_msg();
    assert_eq!(
        NetworkRelayShared::consensus_ingress_topic_label(&drain_vote),
        Some("LaneDrainVote")
    );
}

#[test]
fn consensus_ingress_penalty_suppresses_after_threshold() {
    let peer = sample_peer();
    let msg = limited_msg();
    let mut limiter = ConsensusIngressLimiter::new(
        Some(BucketConfig {
            rate_per_sec: nz_u32(1),
            burst: nz_u32(1),
        }),
        None,
        None,
        None,
        None,
        None,
        PenaltyConfig {
            threshold: 2,
            window: Duration::from_secs(5),
            cooldown: Duration::from_secs(30),
        },
    );

    assert_eq!(limiter.should_drop(&peer, &msg, 8), None);
    assert_eq!(
        limiter.should_drop(&peer, &msg, 8),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(
        limiter.should_drop(&peer, &msg, 8),
        Some(ConsensusIngressDropReason::Rate)
    );
    assert_eq!(
        limiter.should_drop(&peer, &msg, 8),
        Some(ConsensusIngressDropReason::Penalty)
    );
}
