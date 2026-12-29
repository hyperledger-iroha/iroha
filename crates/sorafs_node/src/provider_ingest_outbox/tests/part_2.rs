#[test]
fn checkpoint_validation_rejects_signed_transaction_substitution() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x5A, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    observe_finalized(&outbox, cursor(8));
    let transaction = signed_completion(&authorization, 8, 8);
    let signing_claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    outbox
        .store_completion_transaction(&signing_claim, transaction)
        .unwrap();

    let mut checkpoint = outbox.state.lock().unwrap().checkpoint.clone();
    let completion = local_completion_mut(&mut checkpoint.active[0]).unwrap();
    let substituted = signed_completion_for([0x99; 32], authorization.order_id(), 8, 9);
    completion.transaction_hash = Some(*substituted.hash().as_ref());
    completion.signed_transaction = Some(substituted);
    assert_eq!(
        validate_checkpoint(&checkpoint, policy()),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );

    let mut substituted_context = outbox.state.lock().unwrap().checkpoint.clone();
    let completion = local_completion_mut(&mut substituted_context.active[0]).unwrap();
    completion
        .signing_context
        .as_mut()
        .expect("signed context")
        .chain_id = ChainId::from("substituted-chain");
    assert_eq!(
        validate_checkpoint(&substituted_context, policy()),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
}

#[test]
fn terminal_finalization_requires_this_provider_not_only_order_completion() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x5B, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    let transaction = signed_completion(&authorization, 8, 8);
    let signing_claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    let transaction_hash = outbox
        .store_completion_transaction(&signing_claim, transaction)
        .unwrap();
    begin_submission(&outbox, job_id, transaction_hash, 103).unwrap();
    outbox
        .mark_completion_submitted(job_id, transaction_hash)
        .unwrap();

    observe_finalized(&outbox, cursor(9));
    let mut other_provider = finalized_evidence(&authorization, 8, Some(transaction_hash), 9);
    other_provider.provider_id = [0x99; 32];
    assert_eq!(
        outbox.mark_finalized_complete(job_id, other_provider),
        Err(ProviderIngestOutboxError::InvalidCompletionEvidence)
    );
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Submitted { .. },
            ..
        }
    ));
}

#[test]
fn source_lease_renewal_is_durable_and_invalidates_the_previous_token() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let initial_authorization = authorization(0x64, 7);
    let outbox = ProviderIngestOutbox::open(&path, policy()).expect("outbox");
    outbox.enqueue(initial_authorization.clone()).unwrap();
    let original = outbox
        .claim_source(initial_authorization.job_id(), owner(1), 100, cursor(7))
        .unwrap();
    let renewed = outbox
        .renew_source_claim(&original, 105, cursor(8))
        .expect("renew lease");
    assert_eq!(renewed.generation, original.generation);
    assert!(renewed.lease_expires_at_ms() > original.lease_expires_at_ms());
    assert_eq!(
        outbox.mark_local_stored(&original, 106, manifest_id(&initial_authorization)),
        Err(ProviderIngestOutboxError::InvalidSourceClaim)
    );
    drop(outbox);

    let reopened = ProviderIngestOutbox::open(&path, policy()).expect("reopen");
    reopened
        .mark_local_stored(&renewed, 106, manifest_id(&initial_authorization))
        .expect("renewed token survives restart");

    let expired = authorization(0x65, 7);
    reopened.enqueue(expired.clone()).unwrap();
    let expired_claim = reopened
        .claim_source(expired.job_id(), owner(2), 200, cursor(7))
        .unwrap();
    assert_eq!(
        reopened.renew_source_claim(&expired_claim, 210, cursor(8)),
        Err(ProviderIngestOutboxError::SourceClaimExpired)
    );
}

#[test]
fn prepared_signing_context_binds_chain_owner_payload_and_claim_generation() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x66, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    observe_finalized(&outbox, cursor(8));
    let transaction = signed_completion(&authorization, 8, 8);
    let valid = completion_context(&transaction, 8, cursor(8));

    let mut wrong_chain = valid.clone();
    wrong_chain.chain_id = ChainId::from("wrong-chain");
    assert_eq!(
        outbox.claim_completion_signing(job_id, wrong_chain, 102),
        Err(ProviderIngestOutboxError::InvalidSigningContext)
    );
    assert!(
        "x".repeat(provider_ingest_outbox_defaults::COMPLETION_CHAIN_ID_MAX_BYTES_V1 + 1)
            .parse::<ChainId>()
            .is_err(),
        "oversized chain id must fail before reaching the signing context"
    );
    let mut wrong_owner = valid.clone();
    wrong_owner.provider_owner = completed_by(0x77);
    assert_eq!(
        outbox.claim_completion_signing(job_id, wrong_owner, 102),
        Err(ProviderIngestOutboxError::InvalidSigningContext)
    );
    let mut missing_ttl = valid.clone();
    missing_ttl.expected_payload.time_to_live_ms = None;
    assert_eq!(
        outbox.claim_completion_signing(job_id, missing_ttl, 102),
        Err(ProviderIngestOutboxError::InvalidSigningContext)
    );
    for invalid_policy in [
        ProviderIngestCompletionSignerPolicyV1 {
            policy_id: [0; 32],
            ..signer_policy(1)
        },
        ProviderIngestCompletionSignerPolicyV1 {
            revision: 0,
            ..signer_policy(1)
        },
        ProviderIngestCompletionSignerPolicyV1 {
            policy_digest: [0; 32],
            ..signer_policy(1)
        },
    ] {
        let mut invalid = valid.clone();
        invalid.signer_policy = invalid_policy;
        assert_eq!(
            outbox.claim_completion_signing(job_id, invalid, 102),
            Err(ProviderIngestOutboxError::InvalidSignerPolicy)
        );
    }

    let first_claim = outbox
        .claim_completion_signing(job_id, valid.clone(), 102)
        .unwrap();
    let substituted = signed_completion(&authorization, 8, 9);
    assert_eq!(
        outbox.store_completion_transaction(&first_claim, substituted),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
    let mut bad_signature = transaction.clone();
    let other_signature = signed_completion(&authorization, 8, 9);
    bad_signature.set_signature(other_signature.signature().clone());
    assert_eq!(
        outbox.store_completion_transaction(&first_claim, bad_signature),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
    outbox
        .release_completion_signing(&first_claim, 103, cursor(8))
        .unwrap();
    assert_eq!(
        outbox.store_completion_transaction(&first_claim, transaction.clone()),
        Err(ProviderIngestOutboxError::InvalidSigningClaim)
    );
    let second_claim = outbox
        .claim_completion_signing(job_id, valid, 113)
        .expect("reclaim after backoff");
    assert!(second_claim.generation() > first_claim.generation());
    outbox
        .store_completion_transaction(&second_claim, transaction)
        .expect("exact signature");
}

#[test]
fn signer_policy_floor_rejects_rollback_equivocation_and_identity_substitution() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x67, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    observe_finalized(&outbox, cursor(8));
    let transaction =
        signed_completion_with_policy_at(&authorization, 8, cursor(8), 8, signer_policy(2));
    let mut revision_two = completion_context(&transaction, 8, cursor(8));
    revision_two.signer_policy = signer_policy(2);
    let claim = outbox
        .claim_completion_signing(job_id, revision_two.clone(), 102)
        .expect("claim revision two");
    outbox
        .release_completion_signing(&claim, 103, cursor(8))
        .expect("release revision two");
    observe_finalized(&outbox, cursor(9));
    let mut identity_substitution_policy = signer_policy(3);
    identity_substitution_policy.policy_id = [0xB1; 32];
    let revision_rollback_policy = signer_policy(1);
    let mut digest_equivocation_policy = signer_policy(2);
    digest_equivocation_policy.policy_digest = [0xEE; 32];
    let mut unchanged_digest_policy = signer_policy(3);
    unchanged_digest_policy.policy_digest = signer_policy(2).policy_digest;

    for invalid_policy in [
        identity_substitution_policy,
        revision_rollback_policy,
        digest_equivocation_policy,
        unchanged_digest_policy,
    ] {
        let transaction =
            signed_completion_with_policy_at(&authorization, 8, cursor(9), 8, invalid_policy);
        let mut invalid = completion_context(&transaction, 8, cursor(9));
        invalid.signer_policy = invalid_policy;
        assert_eq!(
            outbox.claim_completion_signing(job_id, invalid, 113),
            Err(ProviderIngestOutboxError::SignerPolicyRollback)
        );
    }
    let successor_policy = signer_policy(3);
    let successor_transaction =
        signed_completion_with_policy_at(&authorization, 8, cursor(9), 8, successor_policy);
    let mut canonical_successor = completion_context(&successor_transaction, 8, cursor(9));
    canonical_successor.signer_policy = successor_policy;
    outbox
        .claim_completion_signing(job_id, canonical_successor, 113)
        .expect("claim canonical strict policy successor");
}

#[test]
fn signer_policy_floor_accepts_canonical_replacement_identity() {
    let replacement = ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0xB1; 32],
        revision: 1,
        predecessor_digest: None,
        policy_digest: [0xB2; 32],
    };
    validate_signer_policy_progress(Some(signer_policy(2)), false, replacement)
        .expect("replacement policy identity may restart at canonical revision one");
    validate_signer_policy_progress(Some(signer_policy(2)), true, replacement)
        .expect("canonical replacement satisfies a required post-revocation successor");
}

#[test]
fn finalized_owner_rotation_invalidates_only_unexposed_prepared_state() {
    let prepared_states = [
        StoredDeliveryStateV1::Signing,
        StoredDeliveryStateV1::Signed,
        StoredDeliveryStateV1::Ambiguous,
        StoredDeliveryStateV1::Submitted,
    ];
    for (index, prepared_state) in prepared_states.into_iter().enumerate() {
        let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
        let order = 0x80_u8.saturating_add(u8::try_from(index).unwrap());
        let authorization = authorization(order, 7);
        let job_id = authorization.job_id();
        enqueue_and_store_local(&outbox, &authorization, 100);

        let old_transaction = signed_completion(&authorization, 8, 8);
        let old_owner = old_transaction.authority().clone();
        let old_claim = claim_for_transaction(&outbox, job_id, &old_transaction, 8, 102, cursor(8));
        let old_hash = if prepared_state == StoredDeliveryStateV1::Signing {
            None
        } else {
            Some(
                outbox
                    .store_completion_transaction(&old_claim, old_transaction.clone())
                    .unwrap(),
            )
        };
        if matches!(
            prepared_state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) {
            begin_submission(&outbox, job_id, old_hash.unwrap(), 103).unwrap();
        }
        if prepared_state == StoredDeliveryStateV1::Submitted {
            outbox
                .mark_completion_submitted(job_id, old_hash.unwrap())
                .unwrap();
        }
        let prepared = stored_completion(&outbox, job_id);
        assert_eq!(prepared.state, prepared_state);

        observe_finalized(&outbox, cursor(9));
        assert_eq!(
            outbox
                .invalidate_stale_completion_authority(
                    job_id,
                    Some(&old_owner),
                    ProviderIngestSignerPolicyObservationV1::NotChecked,
                    104,
                    cursor(9),
                )
                .unwrap(),
            None,
            "current owner must be idempotent for {prepared_state:?}"
        );
        let before_rotation = stored_completion(&outbox, job_id);
        assert_eq!(before_rotation.state, prepared.state);
        assert_eq!(before_rotation.signing_context, prepared.signing_context);
        assert_eq!(before_rotation.transaction_hash, prepared.transaction_hash);
        assert_eq!(
            before_rotation.signed_transaction,
            prepared.signed_transaction
        );

        let replacement_seed = 0x40_u8.saturating_add(u8::try_from(index).unwrap());
        let replacement_owner = completed_by(replacement_seed);
        assert_eq!(
            outbox.invalidate_stale_completion_authority(
                job_id,
                Some(&replacement_owner),
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(8),
            ),
            Err(ProviderIngestOutboxError::StaleFinalizedCursor),
            "same-baseline owner substitution must fail for {prepared_state:?}"
        );
        assert_eq!(stored_completion(&outbox, job_id), before_rotation);
        assert_eq!(
            outbox.invalidate_stale_completion_authority(
                job_id,
                Some(&replacement_owner),
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(9),
            ),
            Err(ProviderIngestOutboxError::FinalizedAuthorityConflict),
            "one finalized cursor cannot equivocate about provider ownership"
        );
        assert_eq!(stored_completion(&outbox, job_id), before_rotation);

        observe_finalized(&outbox, cursor(10));
        let invalidation = outbox
            .invalidate_stale_completion_authority(
                job_id,
                Some(&replacement_owner),
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(10),
            )
            .unwrap();
        if matches!(
            prepared_state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) {
            assert_eq!(
                invalidation, None,
                "exposed {prepared_state:?} bytes must remain quarantined"
            );
            let retained = stored_completion(&outbox, job_id);
            assert_eq!(retained.state, prepared_state);
            assert_eq!(retained.signing_context, before_rotation.signing_context);
            assert_eq!(retained.transaction_hash, before_rotation.transaction_hash);
            assert_eq!(
                retained.signed_transaction,
                before_rotation.signed_transaction
            );
            assert!(retained.ever_exposed);
            assert_eq!(
                retained.finalized_authority_observation,
                Some(StoredFinalizedCompletionAuthorityObservationV1 {
                    cursor: cursor(10),
                    provider_owner: Some(replacement_owner.clone()),
                    signer_policy: ProviderIngestSignerPolicyObservationV1::NotChecked,
                })
            );
            assert_eq!(
                retained.signer_policy_owner.as_ref(),
                Some(&replacement_owner)
            );
            assert_eq!(retained.signer_policy_floor, None);
            assert_eq!(
                outbox.store_completion_transaction(&old_claim, old_transaction),
                Err(ProviderIngestOutboxError::InvalidSigningClaim)
            );
            continue;
        }
        assert_eq!(
            invalidation,
            Some(ProviderIngestRetryOutcomeV1::RetryScheduled {
                attempts: 1,
                next_attempt_at_ms: 114,
            }),
            "new finalized owner must invalidate unexposed {prepared_state:?}"
        );
        let cleared = stored_completion(&outbox, job_id);
        assert_eq!(cleared.state, StoredDeliveryStateV1::Ready);
        assert_eq!(cleared.attempts, 1);
        assert_eq!(cleared.baseline_finalized_height, 0);
        assert_eq!(cleared.baseline_finalized_block_hash, [0; 32]);
        assert_eq!(cleared.completion_epoch, None);
        assert_eq!(cleared.signing_context, None);
        assert_eq!(cleared.transaction_hash, None);
        assert_eq!(cleared.signed_transaction, None);
        assert_eq!(cleared.next_attempt_at_ms, 114);
        assert_eq!(
            cleared.last_failure_class,
            Some(ProviderIngestFailureClassV1::ProviderOwnerChanged)
        );
        assert_eq!(
            outbox
                .invalidate_stale_completion_authority(
                    job_id,
                    Some(&replacement_owner),
                    ProviderIngestSignerPolicyObservationV1::NotChecked,
                    105,
                    cursor(10),
                )
                .unwrap(),
            None,
            "already-cleared state must be idempotent"
        );
        assert_eq!(
            outbox.store_completion_transaction(&old_claim, old_transaction),
            Err(ProviderIngestOutboxError::InvalidSigningClaim)
        );

        let replacement_transaction = signed_completion(&authorization, 10, replacement_seed);
        assert_eq!(replacement_transaction.authority(), &replacement_owner);
        outbox
            .claim_completion_signing(
                job_id,
                completion_context(&replacement_transaction, 10, cursor(10)),
                114,
            )
            .expect("replacement owner may sign after bounded backoff");
    }
}

#[test]
fn newer_matching_authority_observation_is_restart_safe_for_unexposed_state() {
    for prepared_state in [
        StoredDeliveryStateV1::Signing,
        StoredDeliveryStateV1::Signed,
    ] {
        let directory = tempdir().expect("tempdir");
        let path = checkpoint_path(&directory);
        let authorization = authorization(
            if prepared_state == StoredDeliveryStateV1::Signing {
                0x91
            } else {
                0x92
            },
            7,
        );
        let job_id = authorization.job_id();
        let transaction = signed_completion(&authorization, 8, 8);
        let owner = transaction.authority().clone();
        let mut outbox = ProviderIngestOutbox::open(&path, policy()).expect("outbox");
        enqueue_and_store_local(&outbox, &authorization, 100);
        let claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
        if prepared_state == StoredDeliveryStateV1::Signed {
            outbox
                .store_completion_transaction(&claim, transaction)
                .expect("store exact signed completion");
        }

        observe_finalized(&outbox, cursor(9));
        outbox
            .invalidate_stale_completion_authority(
                job_id,
                Some(&owner),
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(9),
            )
            .expect("record owner-only observation");
        drop(outbox);

        outbox = ProviderIngestOutbox::open(&path, policy())
            .expect("restart after owner-only observation");
        let owner_checked = stored_completion(&outbox, job_id);
        assert_eq!(owner_checked.state, prepared_state);
        assert_eq!(
            owner_checked.finalized_authority_observation,
            Some(StoredFinalizedCompletionAuthorityObservationV1 {
                cursor: cursor(9),
                provider_owner: Some(owner.clone()),
                signer_policy: ProviderIngestSignerPolicyObservationV1::NotChecked,
            })
        );
        outbox
            .invalidate_stale_completion_authority(
                job_id,
                Some(&owner),
                ProviderIngestSignerPolicyObservationV1::Active(signer_policy(1)),
                105,
                cursor(9),
            )
            .expect("refine exact active policy");
        drop(outbox);

        outbox =
            ProviderIngestOutbox::open(&path, policy()).expect("restart after exact active policy");
        let fully_checked = stored_completion(&outbox, job_id);
        assert_eq!(fully_checked.state, prepared_state);
        assert_eq!(
            fully_checked.finalized_authority_observation,
            Some(StoredFinalizedCompletionAuthorityObservationV1 {
                cursor: cursor(9),
                provider_owner: Some(owner),
                signer_policy: ProviderIngestSignerPolicyObservationV1::Active(signer_policy(1),),
            })
        );
    }
}

#[test]
fn finalized_signer_policy_change_invalidates_only_unexposed_bytes_after_restart() {
    let prepared_states = [
        StoredDeliveryStateV1::Signed,
        StoredDeliveryStateV1::Ambiguous,
        StoredDeliveryStateV1::Submitted,
    ];
    for (index, prepared_state) in prepared_states.into_iter().enumerate() {
        let directory = tempdir().expect("tempdir");
        let path = checkpoint_path(&directory);
        let authorization = authorization(0xA0_u8.saturating_add(u8::try_from(index).unwrap()), 7);
        let job_id = authorization.job_id();
        let transaction = signed_completion(&authorization, 8, 8);
        let owner = transaction.authority().clone();
        let mut outbox = ProviderIngestOutbox::open(&path, policy()).expect("outbox");
        enqueue_and_store_local(&outbox, &authorization, 100);
        let claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
        let transaction_hash = outbox
            .store_completion_transaction(&claim, transaction.clone())
            .expect("store signed completion");
        if matches!(
            prepared_state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) {
            begin_submission(&outbox, job_id, transaction_hash, 103).expect("begin submission");
        }
        if prepared_state == StoredDeliveryStateV1::Submitted {
            outbox
                .mark_completion_submitted(job_id, transaction_hash)
                .expect("mark submitted");
        }
        assert_eq!(stored_completion(&outbox, job_id).state, prepared_state);
        drop(outbox);

        outbox = ProviderIngestOutbox::open(&path, policy()).expect("restart");
        let restored = stored_completion(&outbox, job_id);
        assert_eq!(restored.state, prepared_state);
        observe_finalized(&outbox, cursor(9));
        assert_eq!(
            outbox
                .invalidate_stale_completion_authority(
                    job_id,
                    Some(&owner),
                    ProviderIngestSignerPolicyObservationV1::NotChecked,
                    104,
                    cursor(9),
                )
                .expect("owner-only reconciliation"),
            None
        );
        assert_eq!(
            outbox
                .invalidate_stale_completion_authority(
                    job_id,
                    Some(&owner),
                    ProviderIngestSignerPolicyObservationV1::Active(signer_policy(1)),
                    104,
                    cursor(9),
                )
                .expect("same signer policy"),
            None
        );
        let before_policy_change = stored_completion(&outbox, job_id);
        let changed_policy = if index == 0 {
            ProviderIngestSignerPolicyObservationV1::Missing
        } else {
            ProviderIngestSignerPolicyObservationV1::Active(signer_policy(2))
        };
        assert_eq!(
            outbox.invalidate_stale_completion_authority(
                job_id,
                Some(&owner),
                changed_policy,
                104,
                cursor(8),
            ),
            Err(ProviderIngestOutboxError::StaleFinalizedCursor),
            "same-baseline policy substitution must fail closed"
        );
        assert_eq!(stored_completion(&outbox, job_id), before_policy_change);
        assert_eq!(
            outbox.invalidate_stale_completion_authority(
                job_id,
                Some(&owner),
                changed_policy,
                104,
                cursor(9),
            ),
            Err(ProviderIngestOutboxError::FinalizedAuthorityConflict),
            "one finalized cursor cannot equivocate about signer policy"
        );
        assert_eq!(stored_completion(&outbox, job_id), before_policy_change);
        observe_finalized(&outbox, cursor(10));
        let invalidation = outbox
            .invalidate_stale_completion_authority(
                job_id,
                Some(&owner),
                changed_policy,
                104,
                cursor(10),
            )
            .expect("newer signer policy is reconciled");
        if matches!(
            prepared_state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) {
            assert_eq!(invalidation, None);
            let retained = stored_completion(&outbox, job_id);
            assert_eq!(retained.state, prepared_state);
            assert_eq!(
                retained.signing_context,
                before_policy_change.signing_context
            );
            assert_eq!(
                retained.transaction_hash,
                before_policy_change.transaction_hash
            );
            assert_eq!(
                retained.signed_transaction,
                before_policy_change.signed_transaction
            );
            assert!(retained.ever_exposed);
            assert_eq!(retained.signer_policy_owner.as_ref(), Some(&owner));
            assert_eq!(
                retained.finalized_authority_observation,
                Some(StoredFinalizedCompletionAuthorityObservationV1 {
                    cursor: cursor(10),
                    provider_owner: Some(owner.clone()),
                    signer_policy: changed_policy,
                })
            );
            match changed_policy {
                ProviderIngestSignerPolicyObservationV1::Missing => {
                    assert_eq!(retained.signer_policy_floor, Some(signer_policy(1)));
                    assert!(retained.signer_policy_successor_required);
                }
                ProviderIngestSignerPolicyObservationV1::Active(policy) => {
                    assert_eq!(retained.signer_policy_floor, Some(policy));
                    assert!(!retained.signer_policy_successor_required);
                }
                ProviderIngestSignerPolicyObservationV1::NotChecked => unreachable!(),
            }
            assert_eq!(
                outbox.store_completion_transaction(&claim, transaction),
                Err(ProviderIngestOutboxError::InvalidSigningClaim)
            );
            continue;
        }
        assert_eq!(
            invalidation,
            Some(ProviderIngestRetryOutcomeV1::RetryScheduled {
                attempts: 1,
                next_attempt_at_ms: 114,
            })
        );
        let cleared = stored_completion(&outbox, job_id);
        assert_eq!(cleared.state, StoredDeliveryStateV1::Ready);
        assert_eq!(cleared.signing_context, None);
        assert_eq!(cleared.transaction_hash, None);
        assert_eq!(cleared.signed_transaction, None);
        assert_eq!(
            cleared.last_failure_class,
            Some(ProviderIngestFailureClassV1::SignerPolicyChanged)
        );
        if changed_policy == ProviderIngestSignerPolicyObservationV1::Missing {
            observe_finalized(&outbox, cursor(11));
            let same_policy_transaction = signed_completion(&authorization, 11, 8);
            let same_policy = completion_context(&same_policy_transaction, 11, cursor(11));
            assert_eq!(
                outbox.claim_completion_signing(job_id, same_policy.clone(), 114),
                Err(ProviderIngestOutboxError::SignerPolicyRollback),
                "revocation requires a strict policy successor"
            );
            let successor_policy = signer_policy(2);
            let successor_transaction = signed_completion_with_policy_at(
                &authorization,
                11,
                cursor(11),
                8,
                successor_policy,
            );
            let mut strict_successor = completion_context(&successor_transaction, 11, cursor(11));
            strict_successor.signer_policy = successor_policy;
            outbox
                .claim_completion_signing(job_id, strict_successor, 114)
                .expect("strict successor may resume after revocation");
        }
        assert_eq!(
            outbox.store_completion_transaction(&claim, transaction),
            Err(ProviderIngestOutboxError::InvalidSigningClaim)
        );
    }
}

#[test]
fn missing_finalized_owner_retains_exposed_states_across_restart() {
    let prepared_states = [
        StoredDeliveryStateV1::Signing,
        StoredDeliveryStateV1::Signed,
        StoredDeliveryStateV1::Ambiguous,
        StoredDeliveryStateV1::Submitted,
    ];
    for (index, prepared_state) in prepared_states.into_iter().enumerate() {
        let directory = tempdir().expect("tempdir");
        let path = checkpoint_path(&directory);
        let mut outbox = ProviderIngestOutbox::open(&path, policy()).expect("outbox");
        let order = 0x90_u8.saturating_add(u8::try_from(index).unwrap());
        let authorization = authorization(order, 7);
        let job_id = authorization.job_id();
        enqueue_and_store_local(&outbox, &authorization, 100);
        let transaction = signed_completion(&authorization, 8, 8);
        let claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
        let transaction_hash = if prepared_state == StoredDeliveryStateV1::Signing {
            None
        } else {
            Some(
                outbox
                    .store_completion_transaction(&claim, transaction)
                    .unwrap(),
            )
        };
        if matches!(
            prepared_state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) {
            begin_submission(&outbox, job_id, transaction_hash.unwrap(), 103).unwrap();
        }
        if prepared_state == StoredDeliveryStateV1::Submitted {
            outbox
                .mark_completion_submitted(job_id, transaction_hash.unwrap())
                .unwrap();
        }
        let prepared = stored_completion(&outbox, job_id);
        assert_eq!(prepared.state, prepared_state);
        assert_eq!(
            outbox.invalidate_stale_completion_authority(
                job_id,
                None,
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(8),
            ),
            Err(ProviderIngestOutboxError::FinalizedAuthorityConflict),
            "one finalized cursor cannot remove the retained owner for {prepared_state:?}"
        );
        assert_eq!(stored_completion(&outbox, job_id), prepared);

        observe_finalized(&outbox, cursor(9));
        let invalidation = outbox
            .invalidate_stale_completion_authority(
                job_id,
                None,
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(9),
            )
            .unwrap();
        let reconciled = stored_completion(&outbox, job_id);
        if matches!(
            prepared_state,
            StoredDeliveryStateV1::Ambiguous | StoredDeliveryStateV1::Submitted
        ) {
            assert_eq!(invalidation, None);
            assert_eq!(reconciled.state, prepared_state);
            assert_eq!(reconciled.signing_context, prepared.signing_context);
            assert_eq!(reconciled.transaction_hash, prepared.transaction_hash);
            assert_eq!(reconciled.signed_transaction, prepared.signed_transaction);
            assert!(reconciled.ever_exposed);
        } else {
            assert_eq!(
                invalidation,
                Some(ProviderIngestRetryOutcomeV1::RetryScheduled {
                    attempts: 1,
                    next_attempt_at_ms: 114,
                }),
                "missing finalized owner must invalidate unexposed {prepared_state:?}"
            );
            assert_eq!(reconciled.state, StoredDeliveryStateV1::Ready);
            assert_eq!(reconciled.attempts, 1);
            assert_eq!(reconciled.baseline_finalized_height, 0);
            assert_eq!(reconciled.baseline_finalized_block_hash, [0; 32]);
            assert_eq!(reconciled.completion_epoch, None);
            assert_eq!(reconciled.signing_context, None);
            assert_eq!(reconciled.transaction_hash, None);
            assert_eq!(reconciled.signed_transaction, None);
            assert_eq!(reconciled.next_attempt_at_ms, 114);
            assert_eq!(
                reconciled.last_failure_class,
                Some(ProviderIngestFailureClassV1::ProviderOwnerChanged)
            );
        }
        assert_eq!(reconciled.signer_policy_owner, None);
        assert_eq!(reconciled.signer_policy_floor, None);
        assert!(!reconciled.signer_policy_successor_required);
        assert_eq!(
            reconciled.finalized_authority_observation,
            Some(StoredFinalizedCompletionAuthorityObservationV1 {
                cursor: cursor(9),
                provider_owner: None,
                signer_policy: ProviderIngestSignerPolicyObservationV1::NotChecked,
            })
        );
        drop(outbox);

        outbox = ProviderIngestOutbox::open(&path, policy()).expect("restart");
        assert_eq!(
            stored_completion(&outbox, job_id),
            reconciled,
            "authority reconciliation and exact bytes must survive restart"
        );
    }
}

#[test]
fn exposed_expiry_uses_finalized_chain_time_and_preserves_revocation_lineage() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let authorization = authorization(0x85, 7);
    let job_id = authorization.job_id();
    let transaction = signed_completion(&authorization, 8, 8);
    let owner = transaction.authority().clone();
    let mut outbox = ProviderIngestOutbox::open(&path, policy()).expect("outbox");
    enqueue_and_store_local(&outbox, &authorization, 100);
    let claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    let transaction_hash = outbox
        .store_completion_transaction(&claim, transaction)
        .expect("store exact transaction");
    begin_submission(&outbox, job_id, transaction_hash, 103).expect("begin submission");
    outbox
        .mark_completion_submitted(job_id, transaction_hash)
        .expect("mark submitted");

    observe_finalized(&outbox, cursor(9));
    outbox
        .mark_completion_finalized_absent(job_id, transaction_hash, 200, cursor(9))
        .expect("prove finalized absence");
    outbox
        .observe_finalized_snapshot(cursor(10), 20_000)
        .expect("advance below transaction expiry");
    outbox
        .invalidate_stale_completion_authority(
            job_id,
            Some(&owner),
            ProviderIngestSignerPolicyObservationV1::Missing,
            201,
            cursor(10),
        )
        .expect("latch revoked policy");
    let quarantined = stored_completion(&outbox, job_id);
    assert_eq!(quarantined.state, StoredDeliveryStateV1::Signed);
    assert!(quarantined.ever_exposed);
    assert!(quarantined.signer_policy_successor_required);
    drop(outbox);

    outbox = ProviderIngestOutbox::open(&path, policy()).expect("restart");
    assert_eq!(stored_completion(&outbox, job_id), quarantined);
    assert_eq!(
        outbox.expire_absent_exposed_completion(ProviderIngestExposedCompletionExpiryV1 {
            job_id,
            expected_transaction_hash: transaction_hash,
            current_provider_owner: Some(&owner),
            current_signer_policy: ProviderIngestSignerPolicyObservationV1::Missing,
            runtime_now_ms: 1_000_000,
            finalized_block_time_ms: 40_000,
            observed_finalized_cursor: cursor(10),
        }),
        Err(ProviderIngestOutboxError::FinalizedSnapshotConflict)
    );
    assert_eq!(stored_completion(&outbox, job_id), quarantined);
    assert_eq!(
        outbox
            .expire_absent_exposed_completion(ProviderIngestExposedCompletionExpiryV1 {
                job_id,
                expected_transaction_hash: transaction_hash,
                current_provider_owner: Some(&owner),
                current_signer_policy: ProviderIngestSignerPolicyObservationV1::Missing,
                runtime_now_ms: 1_000_000,
                finalized_block_time_ms: 20_000,
                observed_finalized_cursor: cursor(10),
            })
            .expect("runtime time alone cannot expire"),
        None
    );
    assert_eq!(stored_completion(&outbox, job_id), quarantined);

    outbox
        .observe_finalized_snapshot(cursor(11), 39_000)
        .expect("advance to exact transaction expiry");
    assert_eq!(
        outbox.invalidate_stale_completion_authority(
            job_id,
            Some(&owner),
            ProviderIngestSignerPolicyObservationV1::Active(signer_policy(1)),
            202,
            cursor(11),
        ),
        Err(ProviderIngestOutboxError::SignerPolicyRollback)
    );
    outbox
        .invalidate_stale_completion_authority(
            job_id,
            Some(&owner),
            ProviderIngestSignerPolicyObservationV1::Missing,
            202,
            cursor(11),
        )
        .expect("retain revocation at exact expiry");
    assert_eq!(
        outbox
            .expire_absent_exposed_completion(ProviderIngestExposedCompletionExpiryV1 {
                job_id,
                expected_transaction_hash: transaction_hash,
                current_provider_owner: Some(&owner),
                current_signer_policy: ProviderIngestSignerPolicyObservationV1::Missing,
                runtime_now_ms: 1_000_000,
                finalized_block_time_ms: 39_000,
                observed_finalized_cursor: cursor(11),
            })
            .expect("exact expiry remains live"),
        None
    );

    outbox
        .observe_finalized_snapshot(cursor(12), 39_001)
        .expect("advance beyond transaction expiry");
    outbox
        .invalidate_stale_completion_authority(
            job_id,
            Some(&owner),
            ProviderIngestSignerPolicyObservationV1::Missing,
            203,
            cursor(12),
        )
        .expect("retain revocation beyond expiry");
    assert!(matches!(
        outbox
            .expire_absent_exposed_completion(ProviderIngestExposedCompletionExpiryV1 {
                job_id,
                expected_transaction_hash: transaction_hash,
                current_provider_owner: Some(&owner),
                current_signer_policy: ProviderIngestSignerPolicyObservationV1::Missing,
                runtime_now_ms: 500,
                finalized_block_time_ms: 39_001,
                observed_finalized_cursor: cursor(12),
            })
            .expect("expire quarantined bytes"),
        Some(ProviderIngestRetryOutcomeV1::RetryScheduled { .. })
    ));
    let expired = stored_completion(&outbox, job_id);
    assert_eq!(expired.state, StoredDeliveryStateV1::Ready);
    assert_eq!(expired.signing_context, None);
    assert_eq!(expired.transaction_hash, None);
    assert_eq!(expired.signed_transaction, None);
    assert_eq!(expired.signer_policy_owner.as_ref(), Some(&owner));
    assert_eq!(expired.signer_policy_floor, Some(signer_policy(1)));
    assert!(expired.signer_policy_successor_required);
    drop(outbox);

    outbox = ProviderIngestOutbox::open(&path, policy()).expect("restart after expiry");
    assert_eq!(stored_completion(&outbox, job_id), expired);
    outbox
        .observe_finalized_snapshot(cursor(13), 40_000)
        .expect("advance after transaction expiry");
    let successor_transaction = signed_completion(&authorization, 13, 8);
    let same_policy = completion_context(&successor_transaction, 13, cursor(13));
    assert_eq!(
        outbox.claim_completion_signing(job_id, same_policy.clone(), 1_000_001),
        Err(ProviderIngestOutboxError::SignerPolicyRollback)
    );
    let successor_policy = signer_policy(2);
    let successor_transaction =
        signed_completion_with_policy_at(&authorization, 13, cursor(13), 8, successor_policy);
    let mut successor = completion_context(&successor_transaction, 13, cursor(13));
    successor.signer_policy = successor_policy;
    outbox
        .claim_completion_signing(job_id, successor, 1_000_001)
        .expect("strict successor resumes after chain-proven expiry");
}

#[test]
fn missing_finalized_owner_dead_letter_is_durable_and_payload_free() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let mut one_attempt = policy();
    one_attempt.max_attempts = 1;
    let authorization = authorization(0x84, 7);
    let job_id = authorization.job_id();
    let mut outbox = ProviderIngestOutbox::open(&path, one_attempt).expect("outbox");
    enqueue_and_store_local(&outbox, &authorization, 100);
    let transaction = signed_completion(&authorization, 8, 8);
    let claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    let _transaction_hash = outbox
        .store_completion_transaction(&claim, transaction)
        .unwrap();

    observe_finalized(&outbox, cursor(9));
    assert_eq!(
        outbox
            .invalidate_stale_completion_authority(
                job_id,
                None,
                ProviderIngestSignerPolicyObservationV1::NotChecked,
                104,
                cursor(9),
            )
            .unwrap(),
        Some(ProviderIngestRetryOutcomeV1::DeadLettered)
    );
    assert_eq!(
        outbox.aggregate_counts().unwrap(),
        ProviderIngestOutboxCountsV1 {
            active: 0,
            terminal: 1,
            dead_letters: 1,
        }
    );
    drop(outbox);

    outbox = ProviderIngestOutbox::open(&path, one_attempt).expect("restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::DeadLetter {
            attempts: 1,
            reason: ProviderIngestDeadLetterReasonV1::RetryExhausted,
            last_failure_class: ProviderIngestFailureClassV1::ProviderOwnerChanged,
            observed_finalized_cursor,
        } if observed_finalized_cursor == cursor(9)
    ));
    assert_eq!(
        outbox.aggregate_counts().unwrap(),
        ProviderIngestOutboxCountsV1 {
            active: 0,
            terminal: 1,
            dead_letters: 1,
        }
    );
}

#[test]
fn completion_preparation_preflight_and_signing_recovery_are_bounded() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");

    let preparation = authorization(0x70, 7);
    enqueue_and_store_local(&outbox, &preparation, 100);
    observe_finalized(&outbox, cursor(8));
    assert_eq!(
        outbox
            .record_completion_preparation_failure(preparation.job_id(), 102, cursor(8),)
            .unwrap(),
        ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts: 1,
            next_attempt_at_ms: 112,
        }
    );
    assert!(matches!(
        outbox.status(preparation.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Ready {
                attempts: 1,
                next_attempt_at_ms: 112,
                last_failure_class: Some(ProviderIngestFailureClassV1::PayloadPreparationFailed),
            },
            ..
        }
    ));

    let preflight = authorization(0x71, 7);
    enqueue_and_store_local(&outbox, &preflight, 100);
    let transaction = signed_completion(&preflight, 8, 8);
    let claim = claim_for_transaction(&outbox, preflight.job_id(), &transaction, 8, 102, cursor(8));
    let provider_owner = claim.context().provider_owner.clone();
    let signer_policy = claim.context().signer_policy;
    let transaction_hash = outbox
        .store_completion_transaction(&claim, transaction)
        .unwrap();
    let signed = stored_completion(&outbox, preflight.job_id());
    assert_eq!(
        outbox.mark_completion_preflight_rejected(
            preflight.job_id(),
            transaction_hash,
            0,
            cursor(8),
        ),
        Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp)
    );
    assert_eq!(stored_completion(&outbox, preflight.job_id()), signed);
    assert_eq!(
        outbox
            .mark_completion_preflight_unavailable(
                preflight.job_id(),
                transaction_hash,
                103,
                cursor(8),
            )
            .unwrap(),
        ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts: 2,
            next_attempt_at_ms: 123,
        }
    );
    assert_eq!(
        outbox.completion_transaction_for_authorized_preflight(
            preflight.job_id(),
            &provider_owner,
            signer_policy,
            cursor(8),
            122,
        ),
        Err(ProviderIngestOutboxError::RetryNotDue)
    );
    outbox
        .completion_transaction_for_authorized_preflight(
            preflight.job_id(),
            &provider_owner,
            signer_policy,
            cursor(8),
            123,
        )
        .expect("preflight becomes available exactly when due");

    let interrupted = authorization(0x72, 7);
    enqueue_and_store_local(&outbox, &interrupted, 100);
    let transaction = signed_completion(&interrupted, 8, 8);
    let stale_claim = claim_for_transaction(
        &outbox,
        interrupted.job_id(),
        &transaction,
        8,
        102,
        cursor(8),
    );
    assert_eq!(
        outbox
            .recover_expired_completion_signing(121, cursor(8))
            .unwrap(),
        0
    );
    assert_eq!(
        outbox
            .recover_expired_completion_signing(122, cursor(8))
            .unwrap(),
        1
    );
    assert!(matches!(
        outbox.status(interrupted.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Ready {
                attempts: 1,
                next_attempt_at_ms: 132,
                last_failure_class: Some(ProviderIngestFailureClassV1::SignerUnavailable),
            },
            ..
        }
    ));
    assert_eq!(
        outbox.store_completion_transaction(&stale_claim, transaction),
        Err(ProviderIngestOutboxError::InvalidSigningClaim)
    );
}

#[test]
fn finalized_completion_inserts_an_absent_terminal_without_active_capacity() {
    let mut bounded = policy();
    bounded.max_active_entries = 1;
    let outbox = ProviderIngestOutbox::in_memory(bounded).expect("outbox");
    let active = authorization(0x73, 7);
    outbox.enqueue(active).expect("fill active capacity");

    let completed = authorization(0x74, 7);
    let before_reconciliation = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.reconcile_finalized_completion(
            completed.clone(),
            finalized_evidence(&completed, 8, None, 8),
        ),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(
        outbox.state.lock().unwrap().checkpoint,
        before_reconciliation
    );
    assert_eq!(
        outbox.status(completed.job_id()),
        Err(ProviderIngestOutboxError::UnknownJob)
    );
    observe_finalized(&outbox, cursor(8));
    outbox
        .reconcile_finalized_completion(
            completed.clone(),
            finalized_evidence(&completed, 8, None, 8),
        )
        .expect("direct finalized tombstone");
    assert!(matches!(
        outbox.status(completed.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::FinalizedCompleted {
            manifest_id: None,
            completion_epoch: 8,
            ..
        }
    ));
    assert_eq!(outbox.state.lock().unwrap().checkpoint.active.len(), 1);

    observe_finalized(&outbox, cursor(9));
    let finalized = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.reconcile_finalized_completion(
            completed.clone(),
            finalized_evidence(&completed, 8, None, 8),
        ),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint, finalized);
}

#[test]
fn finalized_cancellation_inserts_absent_and_supersedes_dead_letter() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let absent = authorization(0x75, 7);
    let before_reconciliation = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.reconcile_finalized_cancellation(
            absent.clone(),
            cancellation_evidence(&absent, ProviderIngestCancellationReasonV1::OrderExpired, 8,),
        ),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(
        outbox.state.lock().unwrap().checkpoint,
        before_reconciliation
    );
    assert_eq!(
        outbox.status(absent.job_id()),
        Err(ProviderIngestOutboxError::UnknownJob)
    );
    observe_finalized(&outbox, cursor(8));
    outbox
        .reconcile_finalized_cancellation(
            absent.clone(),
            cancellation_evidence(&absent, ProviderIngestCancellationReasonV1::OrderExpired, 8),
        )
        .expect("absent cancellation tombstone");
    assert!(matches!(
        outbox.status(absent.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::Cancelled {
            reason: ProviderIngestCancellationReasonV1::OrderExpired,
            ..
        }
    ));

    let dead = authorization(0x76, 7);
    outbox.enqueue(dead.clone()).unwrap();
    let claim = outbox
        .claim_source(dead.job_id(), owner(4), 100, cursor(8))
        .unwrap();
    outbox
        .dead_letter_source(
            &claim,
            101,
            cursor(8),
            ProviderIngestDeadLetterReasonV1::BindingMismatch,
            ProviderIngestFailureClassV1::BindingMismatch,
        )
        .unwrap();
    observe_finalized(&outbox, cursor(9));
    outbox
        .reconcile_finalized_cancellation(
            dead.clone(),
            cancellation_evidence(
                &dead,
                ProviderIngestCancellationReasonV1::ManifestRetired,
                9,
            ),
        )
        .expect("newer finalized cancellation overrides local failure");
    assert!(matches!(
        outbox.status(dead.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::Cancelled {
            reason: ProviderIngestCancellationReasonV1::ManifestRetired,
            observed_finalized_cursor,
        } if observed_finalized_cursor == cursor(9)
    ));
}

#[test]
fn semantic_finalization_accepts_other_replica_and_overrides_terminal_tombstones() {
    let mut roomy = policy();
    roomy.max_terminal_entries = 16;
    let outbox = ProviderIngestOutbox::in_memory(roomy).expect("outbox");

    let pending = authorization(0x67, 7);
    outbox.enqueue(pending.clone()).unwrap();
    observe_finalized(&outbox, cursor(8));
    outbox
        .mark_finalized_complete(pending.job_id(), finalized_evidence(&pending, 8, None, 8))
        .expect("semantic completion needs no local bytes");
    assert!(matches!(
        outbox.status(pending.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::FinalizedCompleted {
            manifest_id: None,
            committed_transaction_hash: None,
            ..
        }
    ));

    let signed = authorization(0x68, 7);
    enqueue_and_store_local(&outbox, &signed, 100);
    let transaction = signed_completion(&signed, 8, 8);
    let claim = claim_for_transaction(&outbox, signed.job_id(), &transaction, 8, 102, cursor(8));
    let local_hash = outbox
        .store_completion_transaction(&claim, transaction)
        .unwrap();
    let other_hash = [0xAB; 32];
    assert_ne!(local_hash, other_hash);
    observe_finalized(&outbox, cursor(9));
    outbox
        .mark_finalized_complete(
            signed.job_id(),
            finalized_evidence(&signed, 9, Some(other_hash), 9),
        )
        .expect("another replica may commit the same semantic completion");
    assert!(matches!(
        outbox.status(signed.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::FinalizedCompleted {
            manifest_id: Some(_),
            completion_epoch: 9,
            committed_transaction_hash: Some(hash),
            ..
        } if hash == other_hash
    ));

    let signing = authorization(0x6C, 7);
    enqueue_and_store_local(&outbox, &signing, 120);
    let transaction = signed_completion_at(&signing, 8, cursor(9), 8);
    let signing_claim =
        claim_for_transaction(&outbox, signing.job_id(), &transaction, 8, 122, cursor(9));
    observe_finalized(&outbox, cursor(10));
    outbox
        .mark_finalized_complete(signing.job_id(), finalized_evidence(&signing, 9, None, 10))
        .expect("semantic completion safely supersedes signer-only state");
    assert_eq!(
        outbox.store_completion_transaction(&signing_claim, transaction),
        Err(ProviderIngestOutboxError::UnknownJob)
    );

    let cancelled = authorization(0x69, 7);
    outbox.enqueue(cancelled.clone()).unwrap();
    outbox
        .cancel(
            cancelled.job_id(),
            cancellation_evidence(
                &cancelled,
                ProviderIngestCancellationReasonV1::OrderExpired,
                10,
            ),
        )
        .unwrap();
    observe_finalized(&outbox, cursor(11));
    outbox
        .mark_finalized_complete(
            cancelled.job_id(),
            finalized_evidence(&cancelled, 9, None, 11),
        )
        .expect("later semantic success supersedes cancellation");

    let dead = authorization(0x6A, 7);
    outbox.enqueue(dead.clone()).unwrap();
    let claim = outbox
        .claim_source(dead.job_id(), owner(3), 200, cursor(11))
        .unwrap();
    outbox
        .dead_letter_source(
            &claim,
            201,
            cursor(11),
            ProviderIngestDeadLetterReasonV1::BindingMismatch,
            ProviderIngestFailureClassV1::BindingMismatch,
        )
        .unwrap();
    observe_finalized(&outbox, cursor(12));
    let evidence = finalized_evidence(&dead, 9, None, 12);
    outbox
        .mark_finalized_complete(dead.job_id(), evidence.clone())
        .expect("later semantic success supersedes dead letter");
    outbox
        .mark_finalized_complete(dead.job_id(), evidence)
        .expect("semantic replay is idempotent");
}

#[test]
fn typed_cancellation_rejects_substituted_binding_and_stale_cursor() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x6B, 7);
    outbox.enqueue(authorization.clone()).unwrap();
    let before_cancellation = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.cancel(
            authorization.job_id(),
            cancellation_evidence(
                &authorization,
                ProviderIngestCancellationReasonV1::ManifestRetired,
                8,
            ),
        ),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint, before_cancellation);
    observe_finalized(&outbox, cursor(8));
    let mut wrong_provider = cancellation_evidence(
        &authorization,
        ProviderIngestCancellationReasonV1::ManifestRetired,
        8,
    );
    wrong_provider.provider_id = [0x99; 32];
    assert_eq!(
        outbox.cancel(authorization.job_id(), wrong_provider),
        Err(ProviderIngestOutboxError::InvalidCancellationEvidence)
    );
    let stale = cancellation_evidence(
        &authorization,
        ProviderIngestCancellationReasonV1::ManifestRetired,
        6,
    );
    assert_eq!(
        outbox.cancel(authorization.job_id(), stale),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    let evidence = cancellation_evidence(
        &authorization,
        ProviderIngestCancellationReasonV1::ManifestRetired,
        8,
    );
    outbox
        .cancel(authorization.job_id(), evidence.clone())
        .unwrap();
    outbox
        .cancel(authorization.job_id(), evidence.clone())
        .expect("matching cancellation replay is idempotent");
    observe_finalized(&outbox, cursor(9));
    let cancelled = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.cancel(authorization.job_id(), evidence),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint, cancelled);
}

#[test]
fn canonical_manifest_digest_type_matches_status_binding() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x5C, 7);
    outbox.enqueue(authorization.clone()).unwrap();
    let status = outbox.status(authorization.job_id()).unwrap();
    assert_eq!(
        ManifestDigest::new(status.manifest_digest),
        ManifestDigest::new(authorization.manifest_digest())
    );
}
