//! Native admission transitions and finalized readers over a certified four-validator chain.

use super::test_fixture::{
    NOW, ProviderAdmissionTestFixtureV1 as Fixture, key, raw, sign_envelope,
};
use super::*;
use iroha_data_model::sorafs::capacity::ProviderId;
use iroha_data_model::sorafs::provider_admission::history::AdmissionHistoryPathV1;
use sorafs_manifest::provider_admission::compute_envelope_digest;
#[test]
fn finalized_admission_expiry_cannot_be_reopened_by_a_lagging_local_clock() {
    let mut fixture = Fixture::new();
    fixture.envelope.retention_epoch = NOW + 3;
    sign_envelope(&mut fixture.envelope, &fixture.policy, &fixture.signer);
    fixture.admit();
    let provider = fixture.provider();
    assert!(
        native::read_finalized_provider_admission_v1(&fixture.state.view(), provider, NOW - 1)
            .is_err(),
        "finalized time cannot replace the local issuance lower bound"
    );
    fixture.commit(|_| {}, true);
    assert!(
        native::read_finalized_provider_admission_v1(&fixture.state.view(), provider, NOW + 1)
            .unwrap()
            .is_some(),
        "both clocks remain before admission expiry"
    );
    assert!(
        native::read_finalized_provider_admission_v1(&fixture.state.view(), provider, NOW + 3)
            .is_err(),
        "local expiry still closes admission before committed time reaches it"
    );
    fixture.commit(|_| {}, true);
    assert!(
        native::read_finalized_provider_admission_v1(&fixture.state.view(), provider, NOW + 1)
            .is_err(),
        "exact finalized expiry cannot be rolled back by local time"
    );
}
#[test]
fn finalized_admission_revocation_and_tombstones_share_one_native_history() {
    let mut f = Fixture::new();
    assert_eq!(f.chain().height(), 1);
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), f.provider(), NOW + 1)
            .is_err(),
        "signed genesis alone cannot export finalized execution, including an absent admission"
    );
    f.commit(|_| {}, true);
    assert_eq!(f.chain().height(), 2);
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), f.provider(), NOW + 1)
            .unwrap()
            .is_none(),
        "no council and no admission before the first enactment"
    );
    f.admit();
    let provider = f.provider();
    assert_eq!(
        native::retained_provider_count_v1(&f.state.view()).unwrap(),
        1
    );
    let record = native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 2)
        .unwrap()
        .unwrap();
    assert_eq!(record.envelope(), &f.envelope);
    let revoke = f.revocation();
    f.commit(
        |tx| {
            assert!(apply(&(Action::Revoke(native::encode(&revoke).unwrap())), tx).unwrap());
        },
        true,
    );
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 3)
            .unwrap()
            .is_none()
    );
    assert!(native::retains_provider_identity_v1(&f.state.view(), provider).unwrap());
    let original = f.envelope.clone();
    f.commit(
        |tx| {
            assert!(apply(&(Action::Admit(native::encode(&original).unwrap())), tx).is_err());
            assert!(
                governed_head(
                    tx.world(),
                    &Action::Admit(native::encode(&original).unwrap())
                )
                .unwrap()
                .is_some()
            );
        },
        true,
    );
}
#[test]
fn renewal_requires_exact_predecessor_and_follows_governed_council_rotation() {
    let mut f = Fixture::new();
    f.admit();
    let old_digest = compute_envelope_digest(&f.envelope).unwrap();
    let mut policy = f.policy.clone();
    policy.revision += 1;
    policy.predecessor_policy_digest = Some(f.policy.canonical_digest().unwrap());
    let new_signer = key(32);
    policy.trusted_signers = vec![raw(&new_signer)];
    let mut next = f.envelope.clone();
    next.admission_revision += 1;
    next.expected_current_event_digest = Some(old_digest);
    next.retention_epoch += 60;
    sign_envelope(&mut next, &policy, &new_signer);
    let renewal = ProviderAdmissionRenewalV1 {
        version: sorafs_manifest::provider_admission::PROVIDER_ADMISSION_RENEWAL_VERSION_V1,
        provider_id: next.proposal.provider_id,
        previous_envelope_digest: old_digest,
        envelope_digest: compute_envelope_digest(&next).unwrap(),
        envelope: next.clone(),
        notes: None,
    };
    let provider = f.provider();
    f.commit(
        |tx| {
            assert!(
                apply(
                    &(Action::ConfigureCouncil(native::encode(&policy).unwrap())),
                    tx
                )
                .unwrap()
            );
            let mut wrong = renewal.clone();
            wrong.previous_envelope_digest[0] ^= 1;
            assert!(apply(&(Action::Renew(native::encode(&wrong).unwrap())), tx).is_err());
            assert!(apply(&(Action::Renew(native::encode(&renewal).unwrap())), tx).unwrap());
            assert!(apply(&(Action::Renew(native::encode(&renewal).unwrap())), tx).is_err());
        },
        true,
    );
    assert_eq!(
        native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 3)
            .unwrap()
            .unwrap()
            .envelope(),
        &next
    );
}
#[test]
fn candidate_scan_skips_only_authenticated_superseded_councils() {
    let mut f = Fixture::new();
    f.admit();
    let old = f.provider();
    let new = ProviderId::new([0xD1; 32]);
    let mut policy = f.policy.clone();
    let mut admitted = f.envelope.clone();
    admitted.proposal.provider_id = *new.as_bytes();
    admitted.advert_body.provider_id = *new.as_bytes();
    for seed in [32, 33] {
        let signer = key(seed);
        policy.predecessor_policy_digest = Some(policy.canonical_digest().unwrap());
        policy.revision += 1;
        policy.trusted_signers = vec![raw(&signer)];
        sign_envelope(&mut admitted, &policy, &signer);
        f.commit(
            |tx| {
                assert!(
                    apply(
                        &Action::ConfigureCouncil(native::encode(&policy).unwrap()),
                        tx
                    )
                    .unwrap()
                );
            },
            true,
        );
    }
    f.commit(
        |tx| {
            let owner = tx.world.provider_owners.get(&old).unwrap().clone();
            tx.world.provider_owners.insert(new, owner);
            assert!(apply(&Action::Admit(native::encode(&admitted).unwrap()), tx).unwrap());
        },
        true,
    );
    let scan = |f: &Fixture| {
        native::with_finalized_provider_admission_records(&f.state.view(), NOW + 8, |_, lookup| {
            [lookup(new), lookup(old), lookup(old)]
        })
    };
    assert!(native::read_finalized_provider_admission_v1(&f.state.view(), old, NOW + 8).is_err());
    let [active, stale, again] = scan(&f).unwrap();
    assert_eq!(active.unwrap().unwrap().envelope(), &admitted);
    assert!(stale.unwrap().is_none() && again.unwrap().is_none());

    // The council head and immediate predecessor are intact, but the
    // provider's actual council must also authenticate before it can be skipped.
    f.commit(
        |tx| {
            tx.world
                .smart_contract_state
                .remove(native::path(None, AdmissionHistoryPathV1::Revision(1)));
        },
        true,
    );
    assert!(scan(&f).is_err());
}

#[test]
fn candidate_scan_never_skips_an_invalid_signature_after_council_rotation() {
    let mut f = Fixture::new();
    f.admit();
    let provider = f.provider();
    let mut policy = f.policy.clone();
    policy.predecessor_policy_digest = Some(policy.canonical_digest().unwrap());
    policy.revision += 1;
    policy.trusted_signers = vec![raw(&key(33))];
    let mut corrupt = f.envelope.clone();
    corrupt.council_signatures[0].signature[0] ^= 1;
    f.commit(
        |tx| {
            assert!(
                apply(
                    &Action::ConfigureCouncil(native::encode(&policy).unwrap()),
                    tx
                )
                .unwrap()
            );
            let mut record = native::read_head(tx.world(), Some(provider))
                .unwrap()
                .unwrap();
            record.material = native::encode(&corrupt).unwrap();
            for suffix in [
                AdmissionHistoryPathV1::Head,
                AdmissionHistoryPathV1::Revision(1),
            ] {
                tx.world.smart_contract_state.insert(
                    native::path(Some(provider), suffix),
                    native::encode(&record).unwrap(),
                );
            }
        },
        true,
    );
    assert!(
        native::with_finalized_provider_admission_records(&f.state.view(), NOW + 3, |_, lookup| {
            let _ = lookup(provider);
        })
        .is_err()
    );
}

#[test]
fn candidate_scan_checks_retained_owner_evidence_after_governed_rebind_and_removal() {
    use crate::smartcontracts::isi::sorafs::apply_governed_provider_owner_action;
    use iroha_data_model::{
        IntoKeyValue, Registrable,
        account::{Account, AccountId},
        isi::sorafs::{
            RebindSorafsProviderOwnerV1, RemoveSorafsProviderOwnerV1,
            SorafsProviderGovernanceActionV1 as Change,
        },
    };

    let mut f = Fixture::new();
    f.admit();
    let provider = f.provider();
    let original = AccountId::new(key(1).public_key().clone());
    let successor = AccountId::new(key(78).public_key().clone());
    let other = ProviderId::new([0xD2; 32]);
    let mut healthy = f.envelope.clone();
    healthy.proposal.provider_id = *other.as_bytes();
    healthy.advert_body.provider_id = *other.as_bytes();
    sign_envelope(&mut healthy, &f.policy, &f.signer);
    let check = |f: &Fixture| {
        assert!(
            native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 9)
                .is_err()
        );
        native::with_finalized_provider_admission_records(&f.state.view(), NOW + 9, |_, lookup| {
            [lookup(provider), lookup(other)]
        })
    };
    let rebind = Change::Rebind(RebindSorafsProviderOwnerV1 {
        provider_id: provider,
        expected_owner: original.clone(),
        next_owner: successor.clone(),
    });
    f.commit(
        |tx| {
            let (id, account) = Account::new(successor.clone())
                .build(&successor)
                .into_key_value();
            tx.world.accounts.insert(id, account);
            tx.world.provider_owners.insert(other, original.clone());
            assert!(apply(&Action::Admit(native::encode(&healthy).unwrap()), tx).unwrap());
            assert!(apply_governed_provider_owner_action(rebind, tx).unwrap());
        },
        true,
    );
    let [rebound, active] = check(&f).unwrap();
    assert!(rebound.unwrap().is_none());
    assert_eq!(active.unwrap().unwrap().envelope(), &healthy);

    let remove = Change::Remove(RemoveSorafsProviderOwnerV1 {
        provider_id: provider,
        expected_owner: successor,
    });
    f.commit(
        |tx| {
            assert!(apply_governed_provider_owner_action(remove, tx).unwrap());
        },
        true,
    );
    let [removed, active] = check(&f).unwrap();
    assert!(removed.unwrap().is_none());
    assert_eq!(active.unwrap().unwrap().envelope(), &healthy);

    // Removal cannot disguise either missing owner evidence or a bad signature.
    let original_record = native::read_head(f.state.view().world(), Some(provider))
        .unwrap()
        .unwrap();
    assert_eq!(original_record.owner.as_ref(), Some(&original));
    let mut ownerless = original_record.clone();
    ownerless.owner = None;
    let mut invalid = original_record;
    let mut corrupt = f.envelope.clone();
    corrupt.council_signatures[0].signature[0] ^= 1;
    invalid.material = native::encode(&corrupt).unwrap();
    for substituted in [ownerless, invalid] {
        f.commit(
            |tx| {
                for suffix in [
                    AdmissionHistoryPathV1::Head,
                    AdmissionHistoryPathV1::Revision(1),
                ] {
                    tx.world.smart_contract_state.insert(
                        native::path(Some(provider), suffix),
                        native::encode(&substituted).unwrap(),
                    );
                }
            },
            true,
        );
        assert!(check(&f).is_err());
    }
}

#[test]
fn native_head_needs_durable_qc_and_exact_owner_and_retained_predecessor() {
    let mut f = Fixture::new();
    f.admit();
    let provider = f.provider();
    // A tip whose local CommitQC does not verify is not a finalized cut.
    f.commit(|_| {}, true);
    let original = f.chain().committed(3);
    f.chain()
        .corrupt_local_quorum_for_test(3, crate::sumeragi::test_chain::Signers::BelowQuorum);
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 3).is_err()
    );
    // Recover the exact original local QC; a new successor cannot repair a
    // missing or invalid historical certificate in the verifier's prefix.
    f.state
        .kura()
        .corrupt_commit_certificate_for_testing(
            std::num::NonZeroUsize::new(3).unwrap(),
            Some(
                original
                    .block()
                    .commit_certificate()
                    .unwrap()
                    .commit_qc()
                    .to_vec(),
            ),
        )
        .unwrap();
    assert_eq!(
        f.chain()
            .committed(3)
            .block()
            .executed_block_wire_identity()
            .unwrap(),
        original.block().executed_block_wire_identity().unwrap()
    );
    f.commit(|_| {}, true);
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 3)
            .unwrap()
            .is_some()
    );
    f.commit(
        |tx| {
            tx.world.provider_owners.remove(provider);
        },
        true,
    );
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 4).is_err()
    );
    f.commit(
        |tx| {
            tx.world.smart_contract_state.remove(native::path(
                Some(provider),
                AdmissionHistoryPathV1::Revision(1),
            ));
            assert!(native::read_head(tx.world(), Some(provider)).is_err());
        },
        true,
    );
}
#[test]
fn initial_policy_and_signed_claim_substitution_are_rejected_before_any_write() {
    let mut f = Fixture::new();
    let policy = f.policy.clone();
    let envelope = f.envelope.clone();
    f.commit(
        |tx| {
            let mut skipped = policy.clone();
            skipped.revision = 2;
            skipped.predecessor_policy_digest = Some([1; 32]);
            assert!(
                apply(
                    &(Action::ConfigureCouncil(native::encode(&skipped).unwrap())),
                    tx
                )
                .is_err()
            );
            assert!(native::read_head(tx.world(), None).unwrap().is_none());
            apply(
                &(Action::ConfigureCouncil(native::encode(&policy).unwrap())),
                tx,
            )
            .unwrap();
            let mut substituted = envelope.clone();
            substituted.policy_digest[0] ^= 1;
            assert!(apply(&(Action::Admit(native::encode(&substituted).unwrap())), tx).is_err());
            assert!(
                native::read_head(
                    tx.world(),
                    Some(ProviderId::new(envelope.proposal.provider_id))
                )
                .unwrap()
                .is_none()
            );
        },
        true,
    );
}

#[test]
fn rollback_to_retained_head_is_rejected_and_full_history_preserves_emergency_revocation() {
    let mut f = Fixture::new();
    f.admit();
    let provider = f.provider();
    let revoke = f.revocation();
    f.commit(
        |tx| {
            // Exhausted ordinary history must never prevent a terminal revocation.
            tx.world.smart_contract_state.insert(
                native::path(None, AdmissionHistoryPathV1::HistoryBytes),
                native::encode(&PROVIDER_ADMISSION_HISTORY_MAX_BYTES_V1).unwrap(),
            );
            assert!(apply(&(Action::Revoke(native::encode(&revoke).unwrap())), tx).unwrap());
            let latest = tx
                .world
                .smart_contract_state
                .get(&native::path(Some(provider), AdmissionHistoryPathV1::Head))
                .unwrap()
                .clone();
            let original = tx
                .world
                .smart_contract_state
                .get(&native::path(
                    Some(provider),
                    AdmissionHistoryPathV1::Revision(1),
                ))
                .unwrap()
                .clone();
            tx.world.smart_contract_state.insert(
                native::path(Some(provider), AdmissionHistoryPathV1::Head),
                original,
            );
            assert!(native::read_head(tx.world(), Some(provider)).is_err());
            tx.world.smart_contract_state.insert(
                native::path(Some(provider), AdmissionHistoryPathV1::Head),
                latest,
            );
            assert!(
                native::read_head(tx.world(), Some(provider))
                    .unwrap()
                    .unwrap()
                    .revoked
            );
        },
        true,
    );
    assert!(
        native::read_finalized_provider_admission_v1(&f.state.view(), provider, NOW + 3)
            .unwrap()
            .is_none()
    );
}
