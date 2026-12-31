// DA admission assertions on original native proposals over genuinely committed history.
impl NativeValidationFixture {
    fn pin_intent(
        &self,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: StorageTicketId,
        manifest_hash: ManifestDigest,
    ) -> DaPinIntent {
        self.sized_pin_intent(lane_id, epoch, sequence, storage_ticket, manifest_hash, 1)
    }

    fn sized_pin_intent(
        &self,
        lane_id: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: StorageTicketId,
        manifest_hash: ManifestDigest,
        payload_bytes: u64,
    ) -> DaPinIntent {
        crate::da::signed_test_pin_intent(
            crate::da::signed_test_ingest_authorization(
                self.chain.network_id(),
                &self.user,
                lane_id,
                epoch,
                sequence,
                payload_bytes,
            ),
            &self.user,
            storage_ticket,
            manifest_hash,
            None,
        )
    }
}
#[test]
fn native_validation_rejects_unknown_da_lane() {
    let fixture = NativeValidationFixture::new();
    let record = DaCommitmentRecord::new(
        LaneId::new(7),
        1,
        1,
        BlobDigest::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([0xCC; 32]),
        None,
        RetentionClass::default(),
        StorageTicketId::new([0xEE; 32]),
        checked_da_ack_signature(0x11),
    );
    let bundle = DaCommitmentBundle::new(vec![record]);
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_commitments(Some(bundle));
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA commitment bundle rejection");
    };
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaCommitmentBundle(DaCommitmentValidationError::ProofPolicy(
                crate::da::DaProofPolicyError::UnknownLane { .. }
            ))
        ),
        "expected unknown DA lane rejection, got {err:?}"
    );

    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_duplicate_da_manifest() {
    let fixture = NativeValidationFixture::new();
    let make_record = |sequence: u64, tag: u8| {
        DaCommitmentRecord::new(
            LaneId::new(0),
            1,
            sequence,
            BlobDigest::new([tag; 32]),
            ManifestDigest::new([0xBB; 32]),
            DaProofScheme::SorafsPorBlake3,
            BlobDigest::new([tag; 32]),
            None,
            RetentionClass::default(),
            StorageTicketId::new([tag; 32]),
            checked_da_ack_signature(tag),
        )
    };
    let bundle = DaCommitmentBundle::new(vec![make_record(1, 0xC1), make_record(2, 0xC2)]);
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_commitments(Some(bundle));
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA commitment duplicate-manifest rejection");
    };
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaCommitmentBundle(
            DaCommitmentValidationError::DuplicateManifest { lane }
        ) if *lane == LaneId::new(0)
    ));

    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_duplicate_da_storage_ticket() {
    let fixture = NativeValidationFixture::new();
    let make_record = |sequence: u64, tag: u8| {
        DaCommitmentRecord::new(
            LaneId::new(0),
            1,
            sequence,
            BlobDigest::new([tag; 32]),
            ManifestDigest::new([tag; 32]),
            DaProofScheme::SorafsPorBlake3,
            BlobDigest::new([tag; 32]),
            None,
            RetentionClass::default(),
            StorageTicketId::new([0xDD; 32]),
            checked_da_ack_signature(tag),
        )
    };
    let bundle = DaCommitmentBundle::new(vec![make_record(1, 0xC1), make_record(2, 0xC2)]);
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_commitments(Some(bundle));
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA commitment duplicate-storage-ticket rejection");
    };
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaCommitmentBundle(
            DaCommitmentValidationError::DuplicateStorageTicket { lane, epoch, sequence }
        ) if *lane == LaneId::new(0) && *epoch == 1 && *sequence == 2
    ));

    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_da_commitment_hash_mismatch() {
    let fixture = NativeValidationFixture::new();
    let record = DaCommitmentRecord::new(
        LaneId::new(0),
        1,
        1,
        BlobDigest::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([0xCC; 32]),
        None,
        RetentionClass::default(),
        StorageTicketId::new([0xDD; 32]),
        checked_da_ack_signature(0xEE),
    );
    let bundle = DaCommitmentBundle::new(vec![record]);
    let expected = bundle.merkle_commitment();
    let forged = Some(HashOf::<DaCommitmentBundle>::from_untyped_unchecked(
        Hash::prehashed([0xFA; 32]),
    ));
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_commitments(Some(bundle));
    let mut header = signed.header();
    header.set_da_commitments_hash(forged);
    signed.replace_header_for_testing(header);
    assert_ne!(expected, forged, "fixture forged hash must differ");
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA commitment hash mismatch rejection");
    };
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaCommitmentHashMismatch { expected: seen_expected, actual }
            if *seen_expected == expected && *actual == forged
    ));

    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_da_pin_intent_hash_mismatch() {
    let fixture = NativeValidationFixture::new();
    let intent = fixture.pin_intent(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
    );
    let bundle = DaPinIntentBundle::new(vec![intent]);
    let expected = bundle.merkle_commitment();
    let forged = Some(HashOf::<DaPinIntentBundle>::from_untyped_unchecked(
        Hash::prehashed([0xFB; 32]),
    ));
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_pin_intents(Some(bundle));
    let mut header = signed.header();
    header.set_da_pin_intents_hash(forged);
    signed.replace_header_for_testing(header);
    assert_ne!(expected, forged, "fixture forged hash must differ");
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA pin-intent hash mismatch rejection");
    };
    match err.as_ref() {
        BlockValidationError::DaPinIntentHashMismatch {
            expected: seen_expected,
            actual,
        } if *seen_expected == expected && *actual == forged => {}
        other => panic!("expected DA pin-intent hash mismatch, got {other:?}"),
    }

    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_duplicate_da_pin_intent_ticket() {
    let fixture = NativeValidationFixture::new();
    let first = fixture.pin_intent(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xB1; 32]),
    );
    let duplicate_ticket = fixture.pin_intent(
        LaneId::new(0),
        1,
        2,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xB2; 32]),
    );
    let bundle = DaPinIntentBundle::new(vec![first, duplicate_ticket]);
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_pin_intents(Some(bundle));
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA pin-intent duplicate-ticket rejection");
    };
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::DuplicateStorageTicket {
                    lane,
                    epoch: 1,
                    sequence: 2
                }
            ) if *lane == LaneId::new(0)
        ),
        "unexpected duplicate-ticket error: {err:?}"
    );

    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_unsupported_da_pin_intent_version() {
    let fixture = NativeValidationFixture::new();
    let intent = fixture.pin_intent(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
    );
    let bundle =
        DaPinIntentBundle::from_untrusted_parts(DaPinIntentBundle::VERSION_V1 + 1, vec![intent]);
    let mut signed = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    signed.set_da_pin_intents(Some(bundle));
    let result = fixture.validate(signed).unpack(|_| {});
    let Err((_, err)) = result else {
        panic!("expected DA pin-intent version rejection");
    };
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaPinIntentBundle(
            DaPinIntentValidationError::UnsupportedVersion { version }
        ) if *version == DaPinIntentBundle::VERSION_V1 + 1
    ));

    assert_eq!(fixture.chain.state().view().height(), 2);
}

impl NativeValidationFixture {
    fn install_da_policy(&mut self) {
        use iroha_data_model::da::ingest::{DaIngestAdmissionLaneV1, DaIngestAdmissionPolicyV1};
        let state = self.chain.state();
        let view = state.view();
        let incarnation = StateReadOnly::lane_incarnation_at_height(
            &view,
            LaneId::SINGLE,
            self.chain.height() + 1,
        )
        .unwrap();
        drop(view);
        let policy = DaIngestAdmissionPolicyV1 {
            version: DaIngestAdmissionPolicyV1::VERSION,
            revision: 1,
            expected_previous_policy_hash: None,
            lanes: vec![DaIngestAdmissionLaneV1 {
                lane_id: LaneId::SINGLE,
                lane_incarnation: incarnation,
                producers: vec![AccountId::new(self.user.public_key().clone())],
                current_epoch: 1,
                grace_epoch: None,
            }],
        };
        policy.validate_transition(None).unwrap();
        let update = self.chain.sign(
            &self.user,
            [InstructionBox::from(
                iroha_data_model::isi::SetParameter::new(Parameter::Custom(
                    policy.into_custom_parameter(),
                )),
            )],
            2_001,
        );
        assert_eq!(self.chain.commit(vec![update]), vec![true]);
    }
}

#[test]
fn native_validation_rejects_stale_geometry_da_pin_intent_lane() {
    let fixture = NativeValidationFixture::new();
    let stale_lane = LaneId::new(1);
    let stale = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: stale_lane,
                alias: "stale-derived-da-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    fixture.chain.state().nexus.write().lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&stale);
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![fixture.pin_intent(
        stale_lane,
        1,
        1,
        StorageTicketId::new([0xA1; 32]),
        ManifestDigest::new([0xB1; 32]),
    )])));
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(matches!(*error, BlockValidationError::DaPinIntentBundle(
        DaPinIntentValidationError::UnknownLane { lane }
    ) if lane == stale_lane));
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_enforces_consensus_da_ingest_quota() {
    // The chain does not recognize `nexus_quota_policy_v1`, so its blocks apply the protocol
    // default ceilings; no node setting can change them.
    let ceiling = iroha_data_model::nexus_quota_policy::NexusQuotaPolicyV1::protocol_default()
        .max_da_ingest_bytes_per_account;
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    // Two intents that together declare two bytes more than one account may ingest in a window.
    proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![
        fixture.sized_pin_intent(
            LaneId::SINGLE,
            1,
            1,
            StorageTicketId::new([0xC1; 32]),
            ManifestDigest::new([0xD1; 32]),
            ceiling / 2 + 1,
        ),
        fixture.sized_pin_intent(
            LaneId::SINGLE,
            1,
            2,
            StorageTicketId::new([0xC2; 32]),
            ManifestDigest::new([0xD2; 32]),
            ceiling / 2 + 1,
        ),
    ])));
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(
            *error,
            BlockValidationError::DaPinIntentBundle(DaPinIntentValidationError::QuotaExceeded {
                count: 2,
                bytes,
                max_bytes,
                ..
            }) if bytes == ceiling + 2 && max_bytes == ceiling
        ),
        "{error:?}"
    );
    assert_eq!(fixture.chain.state().view().height(), 3);
}

#[test]
fn native_validation_rejects_committed_da_pin_intent_identity_reuse() {
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let original = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        1,
        StorageTicketId::new([0xA1; 32]),
        ManifestDigest::new([0xB1; 32]),
    );
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    proposal.set_da_commitments(Some(DaCommitmentBundle::new(vec![
        crate::da::test_pin_commitment(
            &original.authorization,
            original.storage_ticket,
            original.manifest_hash,
        ),
    ])));
    proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![original.clone()])));
    fixture.chain.commit_proposal(
        proposal,
        crate::sumeragi::test_chain::Signers::Quorum,
        iroha_sumeragi::types::ControlWitness::default(),
    );
    for (intent, expected) in [
        (
            fixture.pin_intent(
                LaneId::SINGLE,
                1,
                2,
                original.storage_ticket,
                ManifestDigest::new([0xB2; 32]),
            ),
            "ticket",
        ),
        (
            fixture.pin_intent(
                LaneId::SINGLE,
                1,
                2,
                StorageTicketId::new([0xA2; 32]),
                original.manifest_hash,
            ),
            "manifest",
        ),
        (
            fixture.pin_intent(
                LaneId::SINGLE,
                1,
                1,
                StorageTicketId::new([0xA3; 32]),
                ManifestDigest::new([0xB3; 32]),
            ),
            "identity",
        ),
    ] {
        let mut proposal =
            fixture.proposal(vec![fixture.transaction(2_010, None)], fixture.cadence());
        proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![intent])));
        let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
        assert!(
            match (expected, error.as_ref()) {
                (
                    "ticket",
                    BlockValidationError::DaPinIntentBundle(
                        DaPinIntentValidationError::DuplicateStorageTicket { lane, .. },
                    ),
                )
                | (
                    "manifest",
                    BlockValidationError::DaPinIntentBundle(
                        DaPinIntentValidationError::DuplicateManifest { lane, .. },
                    ),
                )
                | (
                    "identity",
                    BlockValidationError::DaPinIntentBundle(
                        DaPinIntentValidationError::DuplicateIntent { lane, .. },
                    ),
                ) => *lane == LaneId::SINGLE,
                _ => false,
            },
            "unexpected committed {expected} reuse error: {error:?}"
        );
        assert_eq!(fixture.chain.state().view().height(), 4);
    }
}

#[test]
fn native_validation_enforces_height_aware_da_policy_before_lane_creation() {
    let fixture = NativeValidationFixture::new();
    let lane = LaneId::new(1);
    let nexus = future_created_autoscale_nexus(fixture.chain.state(), lane, 7);
    let height = fixture.chain.height() + 1;
    let correct = crate::da::active_proof_policy_bundle_at_height(&nexus, height);
    let heightless = crate::da::active_proof_policy_bundle(&nexus);
    assert!(
        correct
            .policies()
            .iter()
            .all(|policy| policy.lane_id != lane)
    );
    assert!(
        heightless
            .policies()
            .iter()
            .any(|policy| policy.lane_id == lane)
    );
    assert_ne!(HashOf::new(&correct), HashOf::new(&heightless));
    *fixture.chain.state().nexus.write() = nexus;
    let mut valid = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    valid.set_da_proof_policies(Some(correct.clone()));
    let (_, overlay) = fixture.validate(valid).unpack(|_| {}).unwrap();
    drop(overlay);
    let mut invalid = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    invalid.set_da_proof_policies(Some(heightless.clone()));
    let (_, error) = fixture.validate(invalid).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(*error, BlockValidationError::ProofPolicyHashMismatch { expected, actual }
        if expected == HashOf::new(&correct) && actual == Some(HashOf::new(&heightless)))
    );
    assert_eq!(fixture.chain.state().view().height(), 2);

    let mut future_intent =
        fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    future_intent.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![fixture.pin_intent(
        lane,
        1,
        1,
        StorageTicketId::new([0xA9; 32]),
        ManifestDigest::new([0xB9; 32]),
    )])));
    let (_, error) = fixture
        .validate(future_intent)
        .unpack(|_| {})
        .err()
        .unwrap();
    assert!(matches!(*error, BlockValidationError::DaPinIntentBundle(
        DaPinIntentValidationError::UnknownLane { lane: rejected }
    ) if rejected == lane));
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_stale_geometry_da_proof_policy() {
    let fixture = NativeValidationFixture::new();
    let stale = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                alias: "stale-proof-policy".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    let stale_policies = crate::da::proof_policy_bundle(
        &iroha_config::parameters::actual::LaneConfig::from_catalog(&stale),
    );
    let expected =
        crate::da::active_proof_policy_bundle_hash(&fixture.chain.state().nexus_snapshot());
    let actual = Some(HashOf::new(&stale_policies));
    assert_ne!(actual, Some(expected));
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    proposal.set_da_proof_policies(Some(stale_policies));
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(*error, BlockValidationError::ProofPolicyHashMismatch { expected: e, actual: a }
        if e == expected && a == actual)
    );
    assert_eq!(fixture.chain.state().view().height(), 2);
}

#[test]
fn native_validation_rejects_da_cursor_regression() {
    let mut fixture = NativeValidationFixture::new();
    // A block carries a DA commitment only with its producer-authorized pin intent.
    fixture.install_da_policy();
    let paired = |fixture: &NativeValidationFixture, sequence, byte| {
        let intent = fixture.pin_intent(
            LaneId::SINGLE,
            1,
            sequence,
            StorageTicketId::new([byte; 32]),
            ManifestDigest::new([byte; 32]),
        );
        let record = crate::da::test_pin_commitment(
            &intent.authorization,
            intent.storage_ticket,
            intent.manifest_hash,
        );
        (
            Some(DaCommitmentBundle::new(vec![record])),
            Some(DaPinIntentBundle::new(vec![intent])),
        )
    };
    let mut predecessor =
        fixture.proposal(vec![fixture.transaction(2_001, None)], fixture.cadence());
    let (records, pins) = paired(&fixture, 3, 0xAB);
    predecessor.set_da_commitments(records);
    predecessor.set_da_pin_intents(pins);
    fixture.chain.commit_proposal(
        predecessor,
        crate::sumeragi::test_chain::Signers::Quorum,
        iroha_sumeragi::types::ControlWitness::default(),
    );
    let committed = fixture.chain.height();
    {
        let cursors = fixture
            .chain
            .state()
            .da_shard_cursor_index()
            .expect("original DA hydration");
        let cursor = cursors.get(0, LaneId::SINGLE).unwrap();
        assert_eq!((cursor.epoch, cursor.sequence), (1, 3));
    }
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_010, None)], fixture.cadence());
    let (records, pins) = paired(&fixture, 2, 0xBC);
    proposal.set_da_commitments(records);
    proposal.set_da_pin_intents(pins);
    let generation = fixture.chain.state().state_view_generation();
    let receipts = fixture
        .chain
        .state()
        .da_receipt_cursors()
        .expect("original DA hydration")
        .snapshot();
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    // The original committed receipt cursor rejects this regression before the
    // shard cursor is advanced; both indexes must retain their certified values.
    assert!(
        matches!(
            *error,
            BlockValidationError::DaReceiptCursor(
                crate::da::receipts::DaReceiptCursorError::Regression {
                    lane: LaneId::SINGLE,
                    epoch: 1,
                    observed: 2,
                    recorded: 3,
                }
            )
        ),
        "unexpected regression rejection: {error:?}"
    );
    let cursors = fixture
        .chain
        .state()
        .da_shard_cursor_index()
        .expect("original DA hydration");
    let cursor = cursors.get(0, LaneId::SINGLE).unwrap();
    assert_eq!(
        (cursor.epoch, cursor.sequence, cursor.last_block_height),
        (1, 3, committed)
    );
    assert_eq!(
        fixture
            .chain
            .state()
            .da_receipt_cursors()
            .expect("original DA hydration")
            .snapshot(),
        receipts
    );
    assert_eq!(fixture.chain.state().state_view_generation(), generation);
    assert_eq!(
        fixture.chain.state().view().height(),
        usize::try_from(committed).unwrap()
    );
}

#[test]
fn native_da_proposal_queue_authors_verified_pairs_with_ordinary_work_and_retries_after_commit() {
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let intent = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        1,
        StorageTicketId::new([0x71; 32]),
        ManifestDigest::new([0x72; 32]),
    );
    let record = crate::da::test_pin_commitment(
        &intent.authorization,
        intent.storage_ticket,
        intent.manifest_hash,
    );
    let state = Arc::clone(fixture.chain.state());
    let mut changed = record.clone();
    changed.proof_digest = Some(Hash::prehashed([0x73; 32]));
    assert!(
        state
            .enqueue_da_proposal_candidate(&changed, &intent)
            .is_err()
    );
    state
        .enqueue_da_proposal_candidate(&record, &intent)
        .unwrap();
    state
        .enqueue_da_proposal_candidate(&record, &intent)
        .unwrap();

    let parent = fixture.chain.committed(fixture.chain.height());
    let assembly = Assembly {
        parent: parent.block(),
        view: 0,
        cadence: fixture.cadence(),
        proposed_time: Duration::ZERO,
    };
    assert!(matches!(
        payload::assemble(&state, assembly, &[]),
        Err(payload::PayloadError::EmptyBlock)
    ));
    let proposal = fixture.proposal(vec![fixture.transaction(2_010, None)], fixture.cadence());
    assert_eq!(proposal.external_entrypoint_count(), 1);
    assert_eq!(
        proposal.da_commitments().unwrap().commitments(),
        std::slice::from_ref(&record)
    );
    assert_eq!(
        proposal.da_pin_intents().unwrap().intents(),
        std::slice::from_ref(&intent)
    );

    // Recompute a consistent block header over the substituted record. The producer's scope
    // witnesses sign the original record's digest, so they no longer verify against it; the
    // independently verified producer scope, rather than the proposal header, rejects it.
    let mut forged = proposal.clone();
    forged.set_da_commitments(Some(DaCommitmentBundle::new(vec![changed])));
    let (_, error) = fixture.validate(forged).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(
            *error,
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::InvalidPinScopeSignatures { .. }
            )
        ),
        "{error:?}"
    );
    let mut unpaired = proposal.clone();
    unpaired.set_da_commitments(None);
    let (_, error) = fixture.validate(unpaired).unpack(|_| {}).err().unwrap();
    assert!(matches!(
        *error,
        BlockValidationError::DaPinIntentBundle(
            DaPinIntentValidationError::CommitmentScopeMismatch
        )
    ));

    fixture.chain.commit_proposal(
        proposal,
        crate::sumeragi::test_chain::Signers::Quorum,
        Default::default(),
    );
    // The ordinary relay timer sweeps a finalized entry without requiring another upload.
    // Reopening the actual owner-directory journal must observe that same empty inventory.
    assert!(crate::da::proposal_queue::pending_after_sweep(&state).is_empty());
    let local = fixture
        .chain
        .committed(fixture.chain.height())
        .commitment()
        .schedule
        .current
        .committee[0]
        .validator
        .clone();
    let frame = crate::da::proposal_queue::relay_bytes_for_test(&record, &intent);
    state
        .accept_relayed_da_proposal_candidate(&local, &frame)
        .unwrap();
    state
        .enqueue_da_proposal_candidate(&record, &intent)
        .unwrap();
    assert!(crate::da::proposal_queue::pending_after_sweep(&state).is_empty());
    // Another record for the settled slot is a completed refusal: no later State reopens the
    // slot, so a submitter releases it instead of retrying (second review of B3, queue
    // classification). The exact committed retry above still succeeds.
    let other = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        1,
        StorageTicketId::new([0x74; 32]),
        ManifestDigest::new([0x75; 32]),
    );
    let other_record = crate::da::test_pin_commitment(
        &other.authorization,
        other.storage_ticket,
        other.manifest_hash,
    );
    let error = state
        .enqueue_da_proposal_candidate(&other_record, &other)
        .unwrap_err();
    assert!(crate::da::is_refused_da_candidate(&error), "{error}");
    assert!(crate::da::proposal_queue::pending_after_sweep(&state).is_empty());
    let next = fixture.proposal(vec![fixture.transaction(2_020, None)], fixture.cadence());
    assert!(next.da_commitments().is_none() && next.da_pin_intents().is_none());
}

#[test]
fn native_da_relay_rejects_stale_cursors_and_reclaims_retired_epochs() {
    use iroha_data_model::da::ingest::DaIngestAdmissionPolicyV1;
    use std::io::ErrorKind;
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let state = Arc::clone(fixture.chain.state());
    let offer = |fixture: &NativeValidationFixture, epoch: u64, seq: u8| {
        let tag = seq + 16 * u8::try_from(epoch).unwrap();
        let intent = fixture.pin_intent(
            LaneId::SINGLE,
            epoch,
            u64::from(seq),
            StorageTicketId::new([tag; 32]),
            ManifestDigest::new([tag; 32]),
        );
        let record = crate::da::test_pin_commitment(
            &intent.authorization,
            intent.storage_ticket,
            intent.manifest_hash,
        );
        (record, intent)
    };
    let (first, pin) = offer(&fixture, 1, 4);
    state.enqueue_da_proposal_candidate(&first, &pin).unwrap();
    let committed = fixture.proposal(vec![fixture.transaction(2_010, None)], fixture.cadence());
    fixture.chain.commit_proposal(
        committed,
        crate::sumeragi::test_chain::Signers::Quorum,
        Default::default(),
    );
    let local = fixture
        .chain
        .committed(fixture.chain.height())
        .commitment()
        .schedule
        .current
        .committee[0]
        .validator
        .clone();
    let relay = |record: &DaCommitmentRecord, intent: &DaPinIntent| {
        state.accept_relayed_da_proposal_candidate(
            &local,
            &crate::da::proposal_queue::relay_bytes_for_test(record, intent),
        )
    };
    // A sequence behind the committed cursor is settled: a completed refusal.
    let (stale, pin) = offer(&fixture, 1, 2);
    let error = relay(&stale, &pin).unwrap_err();
    assert!(crate::da::is_refused_da_candidate(&error), "{error}");
    let (six, six_pin) = offer(&fixture, 1, 6);
    assert_eq!(
        relay(&six, &six_pin).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    let (five, five_pin) = offer(&fixture, 1, 5);
    relay(&five, &five_pin).unwrap();
    relay(&six, &six_pin).unwrap();
    assert_eq!(
        crate::da::proposal_queue::pending_after_sweep(&state),
        vec![five.clone(), six.clone()]
    );

    // A remote proposer can commit a governance transition without these local candidates.
    let rotate = |fixture: &mut NativeValidationFixture, stamp: u64, epoch, grace_epoch| {
        let custom = state
            .view()
            .world()
            .parameters()
            .custom()
            .get(&DaIngestAdmissionPolicyV1::parameter_id())
            .unwrap()
            .clone();
        let previous = DaIngestAdmissionPolicyV1::from_custom_parameter(&custom)
            .unwrap()
            .unwrap();
        let mut policy = previous.clone();
        policy.revision += 1;
        policy.expected_previous_policy_hash = Some(previous.policy_hash());
        policy.lanes[0].current_epoch = epoch;
        policy.lanes[0].grace_epoch = grace_epoch;
        policy.validate_transition(Some(&previous)).unwrap();
        let tx = fixture.chain.sign(
            &fixture.user,
            [InstructionBox::from(
                iroha_data_model::isi::SetParameter::new(Parameter::Custom(
                    policy.into_custom_parameter(),
                )),
            )],
            stamp,
        );
        let mut block = fixture.proposal(vec![tx], fixture.cadence());
        block.set_da_commitments(None);
        block.set_da_pin_intents(None);
        fixture.chain.commit_proposal(
            block,
            crate::sumeragi::test_chain::Signers::Quorum,
            Default::default(),
        );
    };
    rotate(&mut fixture, 2_021, 2, Some(1));
    assert_eq!(
        crate::da::proposal_queue::pending_after_sweep(&state),
        vec![five.clone(), six.clone()]
    );
    rotate(&mut fixture, 2_035, 3, Some(2));
    assert!(crate::da::proposal_queue::pending_after_sweep(&state).is_empty());
    // Even a change of producers must advance the epoch. The oldest possible
    // grace epoch after this transition is 2. Epoch 1 cannot come back.
    let error = relay(&five, &five_pin).unwrap_err();
    assert!(crate::da::is_refused_da_candidate(&error), "{error}");
    // An offer for the next epoch can become admissible.
    let (future, future_pin) = offer(&fixture, 4, 1);
    let error = relay(&future, &future_pin).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert!(!crate::da::is_refused_da_candidate(&error), "{error}");
    let (new, pin) = offer(&fixture, 3, 1);
    let oversized = crate::da::signed_test_pin_intent(
        pin.authorization.clone(),
        &fixture.user,
        pin.storage_ticket,
        pin.manifest_hash,
        Some("a".repeat(crate::da::proposal_queue::MAX_RELAY_BYTES)),
    );
    oversized
        .pin_scope_authorization
        .verify_canonical_signatures(&new.pin_scope_digest())
        .unwrap();
    let too_large = state
        .enqueue_da_proposal_candidate(&new, &oversized)
        .unwrap_err();
    assert!(
        crate::da::is_refused_da_candidate(&too_large),
        "{too_large}"
    );
    assert_eq!(
        too_large.to_string(),
        "DA candidate alone exceeds the proposal queue's byte limit",
        "the journal check must run before alias validation"
    );
    relay(&new, &pin).unwrap();
    assert_eq!(
        crate::da::proposal_queue::pending_after_sweep(&state),
        vec![new]
    );
}

/// A pin witness the node cannot verify defers the proposal, unless a DA check refuses it, and
/// a witness that cannot authorize the owner is refused before any signature work. With every
/// verifier present, block validation hands each witness to verification once. The probe
/// stands in for a node lacking the verifier.
/// A validator of the route receives the same pending pair on every relay tick, from every
/// peer that holds it. Only the first copy is verified. A copy that settled or lost its
/// authority is not pending, and a local submission always runs every check.
#[test]
fn native_da_relay_acknowledges_a_pending_pair_without_verifying_it_again() {
    use crate::da::witness_probe::Watch;
    let missing = iroha_crypto::UnsupportedImplementation {
        algorithm: iroha_crypto::Algorithm::Ed25519,
        operation: iroha_crypto::CryptoOperation::VerifySignature,
    };
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let state = Arc::clone(fixture.chain.state());
    let intent = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        1,
        StorageTicketId::new([0x91; 32]),
        ManifestDigest::new([0x92; 32]),
    );
    let record = crate::da::test_pin_commitment(
        &intent.authorization,
        intent.storage_ticket,
        intent.manifest_hash,
    );
    let local = fixture
        .chain
        .committed(fixture.chain.height())
        .commitment()
        .schedule
        .current
        .committee[0]
        .validator
        .clone();
    let frame = crate::da::proposal_queue::relay_bytes_for_test(&record, &intent);
    let relay = || state.accept_relayed_da_proposal_candidate(&local, &frame);
    {
        let watch = Watch::new(None);
        relay().unwrap();
        let first = watch.verified();
        assert!(first > 0, "the first copy is verified");
        relay().unwrap();
        assert_eq!(watch.verified(), first, "the resend verifies nothing");
        state
            .enqueue_da_proposal_candidate(&record, &intent)
            .unwrap();
        assert_eq!(
            watch.verified(),
            2 * first,
            "a local submission is verified in full"
        );
    }
    assert_eq!(
        crate::da::proposal_queue::pending_after_sweep(&state),
        vec![record.clone()]
    );
    // A resend does not depend on what this build can verify; a pair that is not pending does.
    let watch = Watch::new(Some(missing));
    relay().unwrap();
    assert_eq!(watch.verified(), 0);
    let other = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        2,
        StorageTicketId::new([0x93; 32]),
        ManifestDigest::new([0x94; 32]),
    );
    let other_record = crate::da::test_pin_commitment(
        &other.authorization,
        other.storage_ticket,
        other.manifest_hash,
    );
    let other_frame = crate::da::proposal_queue::relay_bytes_for_test(&other_record, &other);
    assert!(
        state
            .accept_relayed_da_proposal_candidate(&local, &other_frame)
            .is_err()
    );
    assert!(watch.verified() > 0);
    drop(watch);
    assert_eq!(
        crate::da::proposal_queue::pending_after_sweep(&state),
        vec![record]
    );
}

#[test]
fn native_validation_defers_an_unverifiable_pin_witness_unless_a_da_check_refuses() {
    use crate::da::witness_probe::Watch;
    let missing = iroha_crypto::UnsupportedImplementation {
        algorithm: iroha_crypto::Algorithm::Ed25519,
        operation: iroha_crypto::CryptoOperation::VerifySignature,
    };
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let intent = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        1,
        StorageTicketId::new([0x81; 32]),
        ManifestDigest::new([0x82; 32]),
    );
    let record = crate::da::test_pin_commitment(
        &intent.authorization,
        intent.storage_ticket,
        intent.manifest_hash,
    );
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_030, None)], fixture.cadence());
    proposal.set_da_commitments(Some(DaCommitmentBundle::new(vec![record])));
    proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![intent.clone()])));
    {
        let watch = Watch::new(None);
        let result = fixture.validate(proposal.clone()).unpack(|_| {});
        assert!(result.is_ok(), "{:?}", result.err().map(|(_, error)| error));
        assert_eq!(
            watch.verified(),
            2,
            "one producer witness and one pin-scope witness, each verified once"
        );
    }
    let watch = Watch::new(Some(missing));
    let (_, error) = fixture
        .validate(proposal.clone())
        .unpack(|_| {})
        .err()
        .unwrap();
    let BlockValidationError::ExecutionDeferred(original) = *error else {
        panic!("a witness this node cannot verify is no verdict on the block: {error:?}");
    };
    assert_eq!(
        original.reason(),
        ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(missing)
    );
    let mut unpaired = proposal.clone();
    unpaired.set_da_commitments(None);
    let (_, error) = fixture.validate(unpaired).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(
            *error,
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::CommitmentScopeMismatch
            )
        ),
        "{error:?}"
    );
    // A witness by another key, with an invalid signature, cannot authorize the owner.
    let other =
        iroha_crypto::KeyPair::try_from_seed(vec![0x83; 32], iroha_crypto::Algorithm::Ed25519)
            .unwrap();
    let mut unauthorized = intent;
    unauthorized.authorization.signatures[0].signer = other.public_key().clone();
    unauthorized.authorization.signatures[0].signature =
        iroha_crypto::Signature::try_new(other.private_key(), b"another message").unwrap();
    let mut refused = proposal;
    refused.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![unauthorized])));
    let before = watch.verified();
    let (_, error) = fixture.validate(refused).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(
            *error,
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::UnauthorizedOwner { .. }
            )
        ),
        "{error:?}"
    );
    assert_eq!(watch.verified(), before);
}

/// A pin witness this node cannot verify does not hide a later static refusal: a proposal whose
/// DA proof-policy bundle is self-consistent but not the active one is refused with
/// `ProofPolicyHashMismatch` by a node with every verifier and by one without the pin's
/// verifier alike (`specs/account_id_commitment.md` section 9.4). The probe stands in for the
/// node without the verifier.
#[test]
fn native_validation_reports_an_inactive_proof_policy_even_beside_an_unverifiable_pin() {
    use crate::da::witness_probe::Watch;
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let parent_height = fixture.chain.state().view().height();
    let intent = fixture.pin_intent(
        LaneId::SINGLE,
        1,
        1,
        StorageTicketId::new([0x91; 32]),
        ManifestDigest::new([0x92; 32]),
    );
    let record = crate::da::test_pin_commitment(
        &intent.authorization,
        intent.storage_ticket,
        intent.manifest_hash,
    );
    let inactive_catalog = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                alias: "inactive-proof-policy".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    let inactive = crate::da::proof_policy_bundle(
        &iroha_config::parameters::actual::LaneConfig::from_catalog(&inactive_catalog),
    );
    let expected =
        crate::da::active_proof_policy_bundle_hash(&fixture.chain.state().nexus_snapshot());
    let actual = Some(HashOf::new(&inactive));
    assert_ne!(actual, Some(expected));
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_040, None)], fixture.cadence());
    proposal.set_da_commitments(Some(DaCommitmentBundle::new(vec![record])));
    proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![intent])));
    proposal.set_da_proof_policies(Some(inactive));
    for missing in [
        None,
        Some(iroha_crypto::UnsupportedImplementation {
            algorithm: iroha_crypto::Algorithm::Ed25519,
            operation: iroha_crypto::CryptoOperation::VerifySignature,
        }),
    ] {
        let _watch = Watch::new(missing);
        let (_, error) = fixture
            .validate(proposal.clone())
            .unpack(|_| {})
            .err()
            .unwrap();
        assert!(
            matches!(*error, BlockValidationError::ProofPolicyHashMismatch { expected: e, actual: a }
                if e == expected && a == actual),
            "{missing:?}: {error:?}"
        );
    }
    assert_eq!(fixture.chain.state().view().height(), parent_height);
}

/// Section 9.4's order holds in block validation: a pin signed for another network by an owner
/// this chain does not know is refused for its network, not for its owner.
#[test]
fn native_validation_refuses_a_foreign_network_pin_for_its_network_before_its_owner() {
    let mut fixture = NativeValidationFixture::new();
    fixture.install_da_policy();
    let parent_height = fixture.chain.state().view().height();
    let stranger =
        iroha_crypto::KeyPair::try_from_seed(vec![0x93; 32], iroha_crypto::Algorithm::Ed25519)
            .unwrap();
    let foreign = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x94; 32])),
    );
    assert_ne!(foreign, fixture.chain.network_id());
    let intent = crate::da::signed_test_pin_intent(
        crate::da::signed_test_ingest_authorization(foreign, &stranger, LaneId::SINGLE, 1, 1, 1),
        &stranger,
        StorageTicketId::new([0x95; 32]),
        ManifestDigest::new([0x96; 32]),
        None,
    );
    let record = crate::da::test_pin_commitment(
        &intent.authorization,
        intent.storage_ticket,
        intent.manifest_hash,
    );
    let mut proposal = fixture.proposal(vec![fixture.transaction(2_050, None)], fixture.cadence());
    proposal.set_da_commitments(Some(DaCommitmentBundle::new(vec![record])));
    proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![intent])));
    let (_, error) = fixture.validate(proposal).unpack(|_| {}).err().unwrap();
    assert!(
        matches!(
            *error,
            BlockValidationError::DaPinIntentBundle(DaPinIntentValidationError::WrongNetwork {
                expected,
                actual,
                ..
            }) if expected == fixture.chain.network_id() && actual == foreign
        ),
        "{error:?}"
    );
    assert_eq!(fixture.chain.state().view().height(), parent_height);
}
