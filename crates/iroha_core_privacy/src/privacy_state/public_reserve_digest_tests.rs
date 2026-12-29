// Keep the streamed public-reserve key identical to its original framed Norito preimage.

#[test]
fn public_reserve_key_streaming_preserves_exact_framed_asset_id_digest() {
    let fixture = orchard_persisted_fixture();
    let state = fixture.state();
    let original = AssetId::with_scope(
        state.asset_definition_id().clone(),
        state.reserve_account().clone(),
        state.public_balance_scope(),
    );
    let other_account = AssetId::with_scope(
        original.definition().clone(),
        account(0xD7),
        *original.scope(),
    );
    let mut previous_digest = None;
    for asset_id in [original, other_account] {
        let original_frame = norito::to_bytes(&asset_id).expect("original Norito frame");
        let mut hasher = blake3::Hasher::new();
        hasher.update(PRIVACY_PUBLIC_RESERVE_ASSET_DIGEST_DOMAIN_V1);
        hasher.update(&original_frame);
        let expected_digest = *hasher.finalize().as_bytes();
        assert_ne!(previous_digest, Some(expected_digest));
        previous_digest = Some(expected_digest);
        for protocol_id in PRIVACY_PUBLIC_RESERVE_PROTOCOLS_V1 {
            assert_eq!(
                PrivacyCommitmentKeyV1::public_reserve_custody(protocol_id, &asset_id)
                    .expect("streamed reserve key"),
                PrivacyCommitmentKeyV1::PublicReserveCustody {
                    protocol_id,
                    reserve_asset_digest: expected_digest,
                }
            );
        }
    }
}

#[test]
fn public_reserve_digest_reuse_binds_scope_and_matches_stream_after_eviction() {
    use iroha_model_base::topology::DataSpaceId;

    let original = reserve_lookup_fixture_asset_id(&orchard_persisted_fixture().state());
    let scoped = |space| {
        AssetId::with_scope(
            original.definition().clone(),
            original.account().clone(),
            AssetBalanceScope::Dataspace(DataSpaceId::new(space)),
        )
    };
    let left = scoped(31);
    let right = scoped(32);
    for asset in [&original, &left, &original, &right, &left, &original] {
        let mut expected = blake3::Hasher::new();
        expected.update(PRIVACY_PUBLIC_RESERVE_ASSET_DIGEST_DOMAIN_V1);
        norito::core::write_canonical_to_writer(asset, &mut expected).unwrap();
        assert_eq!(
            PrivacyCommitmentKeyV1::public_reserve_asset_digest(asset).unwrap(),
            *expected.finalize().as_bytes()
        );
    }
}

#[test]
fn public_reserve_key_ignores_ambient_norito_layout_flags() {
    let state = orchard_persisted_fixture().state();
    let asset_id = AssetId::with_scope(
        state.asset_definition_id().clone(),
        state.reserve_account().clone(),
        state.public_balance_scope(),
    );
    let protocol = PrivacyRuntimeProtocolIdV1::OrchardHalo2ActionsV1;
    let canonical = PrivacyCommitmentKeyV1::public_reserve_custody(protocol, &asset_id)
        .expect("canonical custody key");
    let alternate = norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let under_alternate_layout = {
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate);
        PrivacyCommitmentKeyV1::public_reserve_custody(protocol, &asset_id)
            .expect("ambient flags must not change custody key")
    };
    assert_eq!(under_alternate_layout, canonical);
}

fn reserve_lookup_fixture_asset_id(state: &PrivacyOrchardPoolStateV1) -> AssetId {
    AssetId::with_scope(
        state.asset_definition_id().clone(),
        state.reserve_account().clone(),
        state.public_balance_scope(),
    )
}

#[test]
fn public_reserve_asset_digest_is_every_lookup_protocol_key_digest() {
    let state = orchard_persisted_fixture().state();
    let original = reserve_lookup_fixture_asset_id(&state);
    let other = AssetId::with_scope(
        original.definition().clone(),
        account(0xD9),
        *original.scope(),
    );
    for asset_id in [original, other] {
        let digest = PrivacyCommitmentKeyV1::public_reserve_asset_digest(&asset_id)
            .expect("canonical asset digest");
        for protocol_id in PRIVACY_PUBLIC_RESERVE_PROTOCOLS_V1 {
            assert_eq!(
                PrivacyCommitmentKeyV1::public_reserve_custody(protocol_id, &asset_id)
                    .expect("every lookup protocol is a reserve protocol"),
                PrivacyCommitmentKeyV1::PublicReserveCustody {
                    protocol_id,
                    reserve_asset_digest: digest,
                }
            );
        }
    }
    assert_eq!(
        PrivacyCommitmentKeyV1::public_reserve_custody(
            PrivacyRuntimeProtocolIdV1::AnonymousPgcKOutOfNV1,
            &reserve_lookup_fixture_asset_id(&state),
        )
        .expect_err("non-reserve protocol is refused before encoding"),
        "public-reserve custody requires Orchard or private-IVM"
    );
}

#[test]
fn public_reserve_lookup_observes_first_insert_and_last_remove_in_one_child() {
    let fixture = orchard_persisted_fixture();
    let asset = reserve_lookup_fixture_asset_id(&fixture.state());
    let owner = PrivacyPublicReserveOwnerV1::Orchard {
        namespace: fixture.namespace,
        bootstrap_digest: fixture.bootstrap_digest,
    };
    let key = PrivacyCommitmentKeyV1::public_reserve_custody(owner.protocol_id(), &asset).unwrap();
    let record = PrivacyStateItemRecordV1::public_reserve_custody(asset.clone(), owner).unwrap();
    let storage = Storage::new();
    let mut block = storage.block();
    let mut child = block.deferred_transaction();
    assert_eq!(privacy_public_reserve_owner_v1(&child, &asset), Ok(None));
    assert!(child.insert(key, record).is_none());
    assert_eq!(
        privacy_public_reserve_owner_v1(&child, &asset),
        Ok(Some(owner))
    );
    assert!(child.remove(key).is_some());
    assert_eq!(privacy_public_reserve_owner_v1(&child, &asset), Ok(None));
}

#[test]
fn public_reserve_owner_lookup_charges_bounded_scopes_three_original_encodes() {
    use norito::core::{
        BoundedEncodeWorkError, EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work,
        with_cumulative_encode_work,
    };
    const AMPLE: usize = 1 << 24;
    let limits = |max_byte_visits, max_operations| EncodeWorkLimits {
        max_frame_bytes: AMPLE,
        max_byte_visits,
        max_operations,
        max_depth: 64,
    };
    let fixture = orchard_persisted_fixture();
    let asset_id = reserve_lookup_fixture_asset_id(&fixture.state());
    let view = fixture.commitments.view();
    let expected = PrivacyPublicReserveOwnerV1::Orchard {
        namespace: fixture.namespace,
        bootstrap_digest: fixture.bootstrap_digest,
    };
    let unbounded = privacy_public_reserve_owner_v1(&view, &asset_id).expect("unbounded lookup");
    assert_eq!(unbounded, Some(expected));
    let direct = || -> Result<Option<PrivacyPublicReserveOwnerV1>, norito::Error> {
        for protocol_id in PRIVACY_PUBLIC_RESERVE_PROTOCOLS_V1 {
            PrivacyCommitmentKeyV1::public_reserve_custody(protocol_id, &asset_id)
                .map_err(|_| norito::Error::LengthMismatch)?;
        }
        Ok(None)
    };
    let lookup = || {
        privacy_public_reserve_owner_v1(&view, &asset_id).map_err(|_| norito::Error::LengthMismatch)
    };
    let consumed = |run: &dyn Fn()
        -> Result<Option<PrivacyPublicReserveOwnerV1>, norito::Error>| {
        let mut budget = EncodeWorkBudget::new(AMPLE, AMPLE);
        let result = with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(limits(AMPLE, AMPLE), run).expect("ample scope")
        })
        .expect("outer cumulative scope");
        (
            AMPLE - budget.remaining_byte_visits(),
            AMPLE - budget.remaining_operations(),
            result,
        )
    };
    let empty = Storage::new();
    let empty_view = empty.view();
    let lookup_empty = || {
        privacy_public_reserve_owner_v1(&empty_view, &asset_id)
            .map_err(|_| norito::Error::LengthMismatch)
    };
    let (direct_bytes, direct_operations, _) = consumed(&direct);
    let (empty_bytes, empty_operations, absent) = consumed(&lookup_empty);
    assert_eq!(
        (empty_bytes, empty_operations),
        (direct_bytes, direct_operations)
    );
    assert_eq!(absent, None);
    let (lookup_bytes, lookup_operations, bounded) = consumed(&lookup);
    assert!(direct_bytes > 0 && direct_operations > 0);
    assert_eq!(
        (lookup_bytes, lookup_operations),
        (direct_bytes, direct_operations)
    );
    assert_eq!(bounded, unbounded);
    let refusal = |run: &dyn Fn() -> Result<Option<PrivacyPublicReserveOwnerV1>, norito::Error>,
                   max_byte_visits,
                   max_operations| {
        match with_bounded_encode_work(limits(max_byte_visits, max_operations), run) {
            Ok(value) => Ok(value),
            Err(BoundedEncodeWorkError::Refused(reason)) => Err(reason),
            Err(BoundedEncodeWorkError::Codec(error)) => panic!("unexpected codec error {error}"),
        }
    };
    assert_eq!(
        refusal(&lookup, direct_bytes, direct_operations),
        Ok(unbounded)
    );
    for (bytes, operations) in [
        (direct_bytes - 1, direct_operations),
        (direct_bytes, direct_operations - 1),
    ] {
        let reason = refusal(&lookup, bytes, operations).expect_err("one unit short refuses");
        assert_eq!(refusal(&lookup_empty, bytes, operations), Err(reason));
        assert_eq!(refusal(&direct, bytes, operations), Err(reason));
    }
}
