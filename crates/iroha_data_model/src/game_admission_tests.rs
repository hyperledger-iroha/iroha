use super::*;
use iroha_crypto::{Algorithm, KeyPair};
fn body() -> GameAdmissionBodyV1 {
    GameAdmissionBodyV1 {
        version: 1,
        participants: (0..2)
            .map(|seed| GameAdmissionParticipantV1 {
                account: AccountId::new(
                    KeyPair::try_from_seed(vec![seed + 10; 32], Algorithm::Ed25519)
                        .unwrap()
                        .public_key()
                        .clone(),
                ),
                input_key: KeyPair::try_from_seed(vec![seed + 1; 32], Algorithm::Ed25519)
                    .unwrap()
                    .public_key()
                    .clone(),
                application_data: vec![seed],
            })
            .collect(),
        wagers: vec![GameAdmissionWagerV1 {
            slot: 0,
            nft_id: "paint$equipment.universal".parse().unwrap(),
            metadata_hash: Hash::new(b"paint metadata"),
        }],
        resources: vec![GameAdmissionResourceV1 {
            slot: 1,
            nft_id: "engine$equipment.universal".parse().unwrap(),
            metadata_hash: Hash::new(b"engine metadata"),
            role_id: Hash::new(b"engine"),
            policy: GameResourceReturnPolicyV1::ReturnToOriginalOwnerAtTerminal,
        }],
    }
}
#[test]
fn compact_admission_roundtrips_bare_and_framed_without_mutable_fields() {
    let value = body();
    value.validate().unwrap();
    let bare = value.encode();
    assert_eq!(
        GameAdmissionBodyV1::decode(&mut bare.as_slice()).unwrap(),
        value
    );
    let framed = norito::to_bytes(&value).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<GameAdmissionBodyV1>(&framed).unwrap(),
        value
    );
    let empty = GameAdmissionBodyV1 {
        version: 1,
        participants: vec![],
        wagers: vec![],
        resources: vec![],
    };
    empty.validate().unwrap();
}
#[test]
fn compact_admission_rejects_aliases_colliding_nfts_roles_and_unbounded_data() {
    for kind in 0..10 {
        let mut invalid = body();
        match kind {
            0 => invalid.version = 2,
            1 => invalid.participants[1].account = invalid.participants[0].account.clone(),
            2 => invalid.participants[1].input_key = invalid.participants[0].input_key.clone(),
            3 => {
                invalid.participants[0].application_data =
                    vec![0; GAME_ADMISSION_MAX_PARTICIPANT_DATA_BYTES_V1 + 1]
            }
            4 => invalid.wagers[0].slot = 2,
            5 => invalid.resources[0].nft_id = invalid.wagers[0].nft_id.clone(),
            6 => invalid.resources.push(invalid.resources[0].clone()),
            7 => invalid.resources[0].slot = 2,
            8 => invalid.wagers.push(invalid.wagers[0].clone()),
            _ => {
                invalid.participants[0].input_key =
                    KeyPair::try_from_seed(vec![7; 32], Algorithm::Secp256k1)
                        .unwrap()
                        .public_key()
                        .clone()
            }
        }
        assert!(invalid.validate().is_err(), "mutation {kind}");
    }
}
#[test]

fn compact_admission_json_rejects_omitted_authorization_vectors_and_mutable_record_fields() {
    let value = norito::json::to_value(&body()).unwrap();
    for field in ["version", "participants", "wagers", "resources"] {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(norito::json::from_value::<GameAdmissionBodyV1>(missing).is_err());
    }
    let mut leaked = value;
    leaked
        .as_object_mut()
        .unwrap()
        .get_mut("participants")
        .unwrap()
        .as_array_mut()
        .unwrap()[0]
        .as_object_mut()
        .unwrap()
        .insert("dnf_at_tick".into(), norito::json::Value::Null);
    assert!(norito::json::from_value::<GameAdmissionBodyV1>(leaked).is_err());
}

#[test]
fn ambiguous_typed_nft_identities_are_rejected_before_admission() {
    use crate::game_resources::identity_test_support::assert_ambiguous_domain_label_rejected;
    use crate::nft::NftId;
    use iroha_model_base::domain::DomainId;

    assert!("kit$art.gallery.universal".parse::<NftId>().is_err());
    for (domain, dataspace, label) in [
        ("art-gallery", "universal", "art-gallery"),
        ("art", "gallery-universal", "gallery-universal"),
    ] {
        // Ambiguous components are rejected before a typed NFT can exist.
        assert!(DomainId::try_new(domain.replace('-', "."), dataspace.replace('-', ".")).is_err());
        let nft_id = NftId::new(
            DomainId::try_new(domain, dataspace).unwrap(),
            "kit".parse().unwrap(),
        );
        validate_game_nft_identity_v1(&nft_id).unwrap();
        assert_ambiguous_domain_label_rejected(&nft_id, label);
        let mut wager = body();
        wager.wagers[0].nft_id = nft_id.clone();
        wager.validate().unwrap();
        assert_ambiguous_domain_label_rejected(&wager, label);
        let mut resource = body();
        resource.resources[0].nft_id = nft_id.clone();
        resource.validate().unwrap();
        assert_ambiguous_domain_label_rejected(&resource, label);
        let clause = GameResourceReservationClauseV1 {
            nft_id: nft_id.clone(),
            expected_metadata_hash: Hash::new(b"metadata"),
            role_id: Hash::new(b"role"),
            policy: GameResourceReturnPolicyV1::ReturnToOriginalOwnerAtTerminal,
        };
        let clauses = vec![clause.clone()];
        validate_resource_clauses_v1(&clauses).unwrap();
        assert_ambiguous_domain_label_rejected(&clauses, label);
        let requirements = vec![GameResourceRequirementV1 {
            nft_id,
            expected_metadata_hash: clause.expected_metadata_hash,
            role_id: clause.role_id,
            policy: clause.policy,
        }];
        validate_resource_requirements_v1(&requirements).unwrap();
        assert_ambiguous_domain_label_rejected(&requirements, label);
    }
    let control = NftId::new(
        DomainId::try_new("art", "universal").unwrap(),
        "kit".parse().unwrap(),
    );
    validate_game_nft_identity_v1(&control).unwrap();
    let mut admissible = body();
    admissible.wagers[0].nft_id = control;
    admissible.validate().unwrap();
}

#[cfg(feature = "pqc")]
#[test]
fn stock_admission_binds_invitation_wallet_input_and_asset_rules_to_the_profile() {
    let public_key = |seed| {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa)
            .unwrap()
            .public_key()
            .clone()
    };
    let mut manifest = GameManifestV1 {
        version: 1,
        application_id: stock::stock_application_id_v1(),
        profile_id: stock_replay_profile_id_v1(),
        application_parameters: Vec::new(),
        min_participants: 2,
        max_participants: 8,
        batch_ticks: 6,
        max_ticks: 8100,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Invite(public_key(101)),
        payout_policy: GamePayoutPolicyV1::EqualWinnersOrRefund,
    };
    let original = body();
    let mut value = original.clone();
    value.wagers.clear();
    value.resources.clear();
    for (participant, slot) in value.participants.iter_mut().zip(0_u8..) {
        participant.account = AccountId::new(public_key(102 + slot));
        participant.input_key = public_key(112 + slot);
    }
    value.validate_for_manifest(&manifest).unwrap();
    assert_eq!(
        GameAdmissionBodyV1::decode(&mut value.encode().as_slice()).unwrap(),
        value
    );
    assert!(value.validate().is_err());
    for kind in 0..6 {
        let mut bad = value.clone();
        match kind {
            0 => bad.participants[0].account = original.participants[0].account.clone(),
            1 => bad.participants[0].input_key = original.participants[0].input_key.clone(),
            2 => {
                bad.participants[0].account = AccountId::new(bad.participants[0].input_key.clone())
            }
            3 => bad.participants[1].input_key = bad.participants[0].input_key.clone(),
            4 => bad.wagers.clone_from(&original.wagers),
            _ => bad.resources.clone_from(&original.resources),
        }
        assert!(
            bad.validate_for_manifest(&manifest).is_err(),
            "mutation {kind}"
        );
    }
    manifest.access = GameAccessV1::Invite(original.participants[0].input_key.clone());
    assert!(value.validate_for_manifest(&manifest).is_err());
    manifest.profile_id = Hash::new(b"original game profile");
    original.validate_for_manifest(&manifest).unwrap();
    assert!(value.validate_for_manifest(&manifest).is_err());
}

#[test]
fn stock_checkpoint_requires_an_explicit_replay_field_even_when_empty() {
    let genesis = SignedStockCheckpointV1 {
        checkpoint: GameCheckpointV1 {
            session_id: Hash::new(b"genesis checkpoint"),
            epoch: 0,
            tick: 0,
            transcript_root: Hash::new(b"transcript"),
            state_root: Hash::new(b"state"),
            terminal: false,
        },
        signatures: Vec::new(),
        replay: Vec::new(),
    };
    let (payload, flags) = norito::codec::encode_with_header_flags(&genesis);
    let mut end = 0;
    for _ in 0..2 {
        crate::isi::read_aos_field(&payload, &mut end, flags).unwrap();
    }
    let mut missing = &payload[..end];
    assert!(missing.len() < payload.len());
    let installed = SignedGameCheckpointV1::try_from(genesis.clone()).unwrap();
    let (original, original_flags) = norito::codec::encode_with_header_flags(&installed);
    assert_eq!(original_flags, flags);
    assert_eq!(original.as_slice(), missing);
    assert_eq!(SignedStockCheckpointV1::from(installed.clone()), genesis);
    let installed_frame = norito::to_bytes(&installed).unwrap();
    let stock_frame = norito::to_bytes(&genesis).unwrap();
    assert!(norito::decode_from_bytes::<SignedGameCheckpointV1>(&stock_frame).is_err());
    assert!(norito::decode_from_bytes::<SignedStockCheckpointV1>(&installed_frame).is_err());
    assert!(
        norito::json::from_value::<SignedGameCheckpointV1>(
            norito::json::to_value(&genesis).unwrap()
        )
        .is_err()
    );
    let frame = |bytes| {
        norito::core::frame_bare_with_header_flags::<SignedStockCheckpointV1>(bytes, flags).unwrap()
    };
    assert_eq!(
        norito::decode_from_bytes::<SignedStockCheckpointV1>(&frame(&payload)).unwrap(),
        genesis
    );
    // Reframe the exact two-field prefix so length and checksum are valid.
    assert!(norito::decode_from_bytes::<SignedStockCheckpointV1>(&frame(missing)).is_err());
    assert!(SignedStockCheckpointV1::decode(&mut missing).is_err());
}

#[test]
fn checkpoint_instructions_accept_only_their_selected_canonical_fields() {
    use crate::isi::game::{CommitGameCheckpointV1, CommitStockCheckpointV1};
    use norito::core::DecodeFromSlice;

    let session_id = Hash::new(b"checkpoint-instruction");
    let installed = SignedGameCheckpointV1 {
        checkpoint: GameCheckpointV1 {
            session_id,
            epoch: 1,
            tick: 6,
            transcript_root: Hash::new(b"transcript"),
            state_root: Hash::new(b"state"),
            terminal: false,
        },
        signatures: vec![],
    };
    let mut stock = SignedStockCheckpointV1::from(installed.clone());
    stock.replay = vec![1, 2, 3];
    let old = CommitGameCheckpointV1::new(session_id, installed, None);
    let new = CommitStockCheckpointV1::new(session_id, stock, None);
    let (original, original_flags) = norito::codec::encode_with_header_flags(&old);
    let (mut addition, flags) = norito::codec::encode_with_header_flags(&new);
    {
        let _guard = norito::core::DecodeFlagsGuard::enter(original_flags);
        assert_eq!(
            CommitGameCheckpointV1::decode_from_slice(&original).unwrap(),
            (old, original.len())
        );
        assert!(CommitStockCheckpointV1::decode_from_slice(&original).is_err());
    }
    let _guard = norito::core::DecodeFlagsGuard::enter(flags);
    assert_eq!(
        CommitStockCheckpointV1::decode_from_slice(&addition).unwrap(),
        (new, addition.len())
    );
    assert!(CommitGameCheckpointV1::decode_from_slice(&addition).is_err());
    addition.push(0);
    assert!(CommitStockCheckpointV1::decode_from_slice(&addition).is_err());
}

#[test]
fn replay_session_migration_preserves_admission_and_dispute_without_losing_evidence() {
    use crate::query::{
        SingularQuery, SingularQueryBox, SingularQueryOutputBox, game::FindReplayGameSessionById,
    };
    let network_id = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"migration-network"),
    ));
    let session_id = Hash::new(b"migration-session");
    let asset_definition = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("session", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let profile_id = Hash::new(b"original game profile");
    let manifest = GameManifestV1 {
        version: 1,
        application_id: Hash::new(b"game"),
        profile_id,
        application_parameters: vec![7],
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: 12,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::EqualWinnersOrRefund,
    };
    let mut row = GameSessionRecordV1 {
        version: 1,
        network_id,
        session_id,
        manifest_hash: game_message_hash_v1(&network_id, "session-manifest", &manifest),
        manifest,
        profile_id,
        custody: game_custody_account_v1(&network_id, &session_id, &asset_definition),
        asset_definition,
        stake: Quantity::one(),
        payout_scale: 2,
        liability: Quantity::from(2_u32),
        payout_claims: vec![],
        item_stakes: vec![],
        resources: vec![],
        participants: body()
            .participants
            .into_iter()
            .map(|p| GameParticipantV1 {
                account: p.account,
                input_key: p.input_key,
                application_data: p.application_data,
                dnf_at_tick: None,
            })
            .collect(),
        roster_hash: Hash::new(b"roster"),
        phase: GamePhaseV1::Playing,
        revision: 3,
        epoch: 1,
        deadline_height: 30,
        checkpoint: None,
        pending_certificate: None,
        next_tick: 6,
        input_commitments: vec![None; 2],
        input_reveals: vec![None; 2],
        transcript_anchors: vec![GameTranscriptAnchorV1 {
            tick: 6,
            transcript_root: Hash::new(b"anchor"),
        }],
        forced_batches: vec![],
        dispute_root: Hash::new([]),
        verification_id: None,
        terminal_at_height: None,
        result: None,
    };
    let admission = GameAdmissionBodyV1::from_session(&row);
    row.roster_hash = game_roster_hash_v1(&network_id, &session_id, &admission);
    let absent = ReplayGameSessionV1::from(row.clone());
    assert!(absent.checkpoint.is_none());
    assert!(absent.matches_predecessor(&row));
    assert_eq!(absent.deadline_ms, 0);
    assert_eq!(GameSessionRecordV1::try_from(absent.clone()).unwrap(), row);
    // A row without a minimum time ends by height alone.
    assert!(!absent.deadline_passed(30, u64::MAX));
    assert!(absent.deadline_passed(31, 0));
    // A timed row needs both limits and never becomes an original row.
    let mut timed = absent.clone();
    timed.deadline_ms = 90_000;
    assert!(!timed.deadline_passed(30, 90_001));
    assert!(!timed.deadline_passed(10_000, 90_000));
    assert!(timed.deadline_passed(31, 90_001));
    assert!(!timed.matches_predecessor(&row));
    assert!(GameSessionRecordV1::try_from(timed.clone()).is_err());
    let bytes = norito::to_bytes(&timed).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<ReplayGameSessionV1>(&bytes).unwrap(),
        timed
    );
    // The ledger's own race state exists only in replay storage.
    let mut driven = absent;
    assert!(driven.simulation_state.is_empty());
    driven.simulation_state = vec![1, 2, 3];
    assert!(!driven.matches_predecessor(&row));
    assert!(GameSessionRecordV1::try_from(driven.clone()).is_err());
    let bytes = norito::to_bytes(&driven).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<ReplayGameSessionV1>(&bytes).unwrap(),
        driven
    );
    row.checkpoint = Some(SignedGameCheckpointV1 {
        checkpoint: GameCheckpointV1 {
            session_id,
            epoch: row.epoch,
            tick: row.next_tick,
            transcript_root: row.transcript_anchors[0].transcript_root,
            state_root: Hash::new(b"state"),
            terminal: false,
        },
        signatures: vec![GameSlotSignatureV1 {
            slot: 0,
            signature: Signature::from_bytes(&[17; 64]),
        }],
    });
    row.dispute_root = game_dispute_root_v1(&row);
    let mut migrated = ReplayGameSessionV1::from(row.clone());
    assert!(migrated.matches_predecessor(&row));
    let mut changed = row.clone();
    changed.checkpoint = None;
    assert!(!migrated.matches_predecessor(&changed));
    changed = row.clone();
    changed.revision += 1;
    assert!(!migrated.matches_predecessor(&changed));
    changed.revision -= 1;
    changed.next_tick += 1;
    assert!(!migrated.matches_predecessor(&changed));
    assert_eq!(
        GameAdmissionBodyV1::from_replay_session(&migrated),
        admission
    );
    assert_eq!(replay_game_dispute_root_v1(&migrated), row.dispute_root);
    assert!(migrated.checkpoint.as_ref().unwrap().replay.is_empty());
    assert_eq!(
        GameSessionRecordV1::try_from(migrated.clone()).unwrap(),
        row
    );
    let original = norito::to_bytes(&row).unwrap();
    assert!(norito::decode_from_bytes::<ReplayGameSessionV1>(&original).is_err());
    let source = stock::stock_source_commitment_v1(&migrated);
    let witness = stock::stock_state_witness_v1(&migrated, 10, &[1; 32], &[2; 32], &[]);
    let checkpoint_message = |session: &ReplayGameSessionV1| {
        stock::stock_checkpoint_message_v1(session, session.checkpoint.as_ref().unwrap())
    };
    let message = checkpoint_message(&migrated);
    migrated.checkpoint.as_mut().unwrap().replay.push(7);
    assert!(!migrated.matches_predecessor(&row));
    assert_ne!(source, stock::stock_source_commitment_v1(&migrated));
    assert_ne!(
        witness,
        stock::stock_state_witness_v1(&migrated, 10, &[1; 32], &[2; 32], &[])
    );
    assert_ne!(message, checkpoint_message(&migrated));
    assert!(GameSessionRecordV1::try_from(migrated.clone()).is_err());
    let bytes = norito::to_bytes(&migrated).unwrap();
    assert!(norito::decode_from_bytes::<GameSessionRecordV1>(&bytes).is_err());
    assert_eq!(
        norito::decode_from_bytes::<ReplayGameSessionV1>(&bytes).unwrap(),
        migrated
    );

    let query = FindReplayGameSessionById::new(session_id);
    assert_eq!(query.dyn_encode(), query.encode());
    assert!(query.as_any().is::<FindReplayGameSessionById>());
    let boxed = SingularQueryBox::FindReplayGameSessionById(query);
    let bytes = norito::to_bytes(&boxed).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<SingularQueryBox>(&bytes).unwrap(),
        boxed
    );
    let output = SingularQueryOutputBox::ReplayGameSession(migrated);
    let bytes = norito::to_bytes(&output).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<SingularQueryOutputBox>(&bytes).unwrap(),
        output
    );
}

#[cfg(feature = "pqc")]
#[test]
fn stock_checkpoint_keeps_replay_and_full_signatures_in_bare_framed_and_json_codecs() {
    let signer = KeyPair::try_from_seed(vec![133; 32], Algorithm::MlDsa).unwrap();
    let signed = SignedStockCheckpointV1 {
        checkpoint: GameCheckpointV1 {
            session_id: Hash::new(b"Stock codec test"),
            epoch: 2,
            tick: 12,
            transcript_root: Hash::new(b"transcript"),
            state_root: Hash::new(b"state"),
            terminal: false,
        },
        signatures: vec![GameSlotSignatureV1 {
            slot: 0,
            signature: Signature::new(signer.private_key(), &[55; 48]),
        }],
        replay: vec![0, 1, 2, 3],
    };
    assert_eq!(
        signed.signatures[0].signature.payload().len(),
        iroha_crypto::ML_DSA_65_SIGNATURE_BYTES
    );
    let bare = signed.encode();
    assert_eq!(
        SignedStockCheckpointV1::decode(&mut bare.as_slice()).unwrap(),
        signed
    );
    let framed = norito::to_bytes(&signed).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<SignedStockCheckpointV1>(&framed).unwrap(),
        signed
    );
    let mut json = norito::json::to_value(&signed).unwrap();
    assert_eq!(
        norito::json::from_value::<SignedStockCheckpointV1>(json.clone()).unwrap(),
        signed
    );
    json.as_object_mut().unwrap().remove("replay");
    assert!(norito::json::from_value::<SignedStockCheckpointV1>(json).is_err());

    // The gameplay signature is opaque evidence. Only the distinct relayer key
    // can authenticate this instruction under the relayer's account witness.
    use crate::{
        isi::game::CommitStockCheckpointV1,
        transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
    };
    let relayer = KeyPair::try_from_seed(vec![134; 32], Algorithm::MlDsa).unwrap();
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"Stock native transaction test"),
    ));
    let relay = || {
        let mut builder = TransactionBuilder::new(
            network,
            AccountId::new(relayer.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        builder.set_creation_time(std::time::Duration::from_millis(1_000));
        builder.with_instructions([CommitStockCheckpointV1::new(
            signed.checkpoint.session_id,
            signed.clone(),
            None,
        )])
    };
    assert!(relay().try_sign(signer.private_key()).is_err());
    let tx = relay().try_sign(relayer.private_key()).unwrap();
    tx.verify_signature().unwrap();
    let bytes = norito::to_bytes(&tx).unwrap();
    let decoded = norito::decode_from_bytes::<SignedTransaction>(&bytes).unwrap();
    decoded.verify_signature().unwrap();
    assert_eq!(decoded, tx);
}
