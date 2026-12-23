//! Signed admission and completion on the same certified chain as the recovery issuer.

use super::*;
use iroha_core::{
    query::{
        provider_admission::read_finalized_provider_admission_v1,
        provider_ingest_source::{
            PublisherSourceBindingV1, authorize_provider_source_v1, authorize_provider_stream_v1,
            authorize_publisher_source_v1, recovery_source_candidates_v1,
        },
    },
    smartcontracts::isi::sorafs_provider_admission::test_fixture::ProviderAdmissionTestFixtureV1,
};
use iroha_data_model::{
    isi::sorafs::{CompleteReplicationOrder, InitializeSorafsProviderAdmissionV1},
    sorafs::{
        provider_admission::governance::{
            InitialProviderAdmissionCouncilV1, InitialProviderAdmissionV1,
        },
        publication::SorafsAssignedSourceRequestV1,
    },
};
use iroha_executor_data_model::permission::sorafs::{
    CanCompleteSorafsReplicationOrder, CanOperateSorafsRepair,
};
use iroha_torii::sorafs::delegated_routing::certified_providers_for_content_for_testing;
use sorafs_manifest::provider_admission::ProviderAdmissionGenesisMaterialV1;
use std::collections::BTreeSet;

// Genesis needs the exact ID before Core's placement fixture seeds its first slot.
pub(super) fn provider(seed: u8) -> ProviderId {
    let mut hash = blake3::Hasher::new();
    hash.update(b"iroha.sorafs.auto-replication.test-provider.v1\0");
    hash.update(account(seed).to_string().as_bytes());
    hash.update(&0_u16.to_le_bytes());
    let mut bytes = *hash.finalize().as_bytes();
    bytes[31] |= 1;
    ProviderId::new(bytes)
}

pub(super) fn install_admissions(config: &mut TestChainConfig, expiring: Option<ProviderId>) {
    let issued_at = config.genesis_time_ms / 1_000;
    let fixture = ProviderAdmissionTestFixtureV1::new_at(issued_at);
    let mut owners = [2, 3, 4].map(|seed| (provider(seed), account(seed)));
    owners.sort_by_key(|(id, _)| *id);
    let mut providers = Vec::new();
    for (provider_id, owner) in owners {
        let mut material = ProviderAdmissionGenesisMaterialV1 {
            proposal: fixture.envelope.proposal.clone(),
            advert_body: fixture.envelope.advert_body.clone(),
            issued_at,
            // Expire after the report and before delegation to the issuer.
            retention_epoch: issued_at
                + if Some(provider_id) == expiring {
                    7
                } else {
                    100_000
                },
        };
        material.proposal.provider_id = *provider_id.as_bytes();
        material.advert_body.provider_id = *provider_id.as_bytes();
        providers.push(InitialProviderAdmissionV1 {
            owner: owner.clone(),
            material: norito::encode_canonical(&material).unwrap(),
        });
        config.genesis_instructions.push(
            Grant::account_permission(
                Permission::from(CanCompleteSorafsReplicationOrder { provider_id }),
                owner,
            )
            .into(),
        );
    }
    // Establishing each admitted provider's owner also grants its scoped repair permission.
    config.genesis_instructions.extend([
        InitializeSorafsProviderAdmissionV1 {
            council: InitialProviderAdmissionCouncilV1 {
                policy_id: fixture.policy.policy_id,
                trusted_signers: fixture.policy.trusted_signers.clone(),
                signature_threshold: 1,
            },
            providers,
        }
        .into(),
        Grant::account_permission(Permission::from(CanIssueSorafsReplicationOrder), account(5))
            .into(),
    ]);
}

#[test]
fn admitted_owners_can_only_operate_repairs_for_their_own_provider() {
    let fixture = certified_failure();
    let view = fixture.chain.state().view();
    for seed in [2, 3, 4] {
        let permission = Permission::from(CanOperateSorafsRepair {
            provider_id: provider(seed),
        });
        for owner in [2, 3, 4] {
            assert_eq!(
                view.world()
                    .account_contains_inherent_permission(&account(owner), &permission),
                owner == seed
            );
        }
    }
}

pub(super) fn complete_replacement(
    chain: &mut CertifiedTestChain,
    original: &ReplicationOrderRecord,
    order_id: ReplicationOrderId,
    spare: ProviderId,
) {
    let lost = *provider(2).as_bytes();
    let survivor = *provider(3).as_bytes();
    let target = *spare.as_bytes();
    let signer = account(4);
    let routes = |chain: &CertifiedTestChain| {
        certified_providers_for_content_for_testing(chain.state(), &original.manifest_root_cid)
            .unwrap()
    };
    assert_eq!(routes(chain), BTreeSet::from([survivor]));
    let view = chain.state().view();
    let (floor, at_ms) = certified_tip(&view).unwrap();
    let now = at_ms / 1_000;
    let binding = PublisherSourceBindingV1 {
        provider_id: spare,
        order_id,
        manifest_digest: original.manifest_digest,
        assignment_revision: 1,
    };
    // The certified clock is past issuance. A lagging local clock must
    // still pass the provider credential's own not-before check.
    let issued = read_finalized_provider_admission_v1(&view, spare, now)
        .unwrap()
        .unwrap()
        .envelope()
        .issued_at;
    authorize_publisher_source_v1(&view, &account(2), &binding, now).unwrap();
    assert!(authorize_publisher_source_v1(&view, &account(2), &binding, issued - 1).is_err());
    assert_eq!(
        recovery_source_candidates_v1(&view, &binding, now).unwrap(),
        [survivor]
    );
    let request = SorafsAssignedSourceRequestV1 {
        target_provider: target,
        source_provider: survivor,
        order_id: *order_id.as_bytes(),
        assignment_revision: 1,
        manifest_digest: *original.manifest_digest.as_bytes(),
        chunk_index: None,
        floor_height: floor.height,
        floor_block_hash: floor.block_hash,
    };
    authorize_provider_source_v1(&view, &signer, &request, now).unwrap();
    assert!(authorize_provider_source_v1(&view, &signer, &request, issued - 1).is_err());
    let chunk = SorafsAssignedSourceRequestV1 {
        chunk_index: Some(0),
        ..request
    };
    authorize_provider_stream_v1(&view, &signer, &chunk, &[survivor], now).unwrap();
    // The lost peer still has valid admission. It cannot contribute to the stream.
    assert!(
        read_finalized_provider_admission_v1(&view, provider(2), now)
            .unwrap()
            .unwrap()
            .is_genesis_material()
    );
    let mut mixed = [lost, survivor];
    mixed.sort_unstable();
    assert!(authorize_provider_stream_v1(&view, &signer, &chunk, &mixed, now).is_err());
    assert!(
        authorize_provider_source_v1(
            &view,
            &signer,
            &SorafsAssignedSourceRequestV1 {
                source_provider: lost,
                ..request
            },
            now
        )
        .is_err()
    );
    let authority = view
        .world()
        .provider_ingest_completion_authorities()
        .get(&spare)
        .unwrap()
        .clone();
    drop(view);
    // Exercise a legal signed completion with a committed prefix from
    // before execution. The fetch itself used the current assignment.
    let prefix = floor.height - 1;
    let completion = CompleteReplicationOrder::new(
        order_id,
        spare,
        now,
        authority,
        1,
        ProviderIngestFinalizedAnchorV1 {
            height: prefix,
            block_hash: *chain.committed(prefix).block_hash().as_ref(),
        },
    );
    let stored = loopback::pull(chain, request, original.issued_epoch);
    // A durable local copy alone cannot advertise the spare as a certified replica.
    assert_eq!(routes(chain), BTreeSet::from([survivor]));
    let signed = chain.sign(&key(4), [completion.into()], at_ms);
    assert_eq!(chain.commit(vec![signed]), [true]);
    assert_eq!(routes(chain), BTreeSet::from([survivor, target]));
    assert_eq!(stored.0.stored_manifests().unwrap().len(), 1);
    let view = chain.state().view();
    let orders = view.world().replication_orders();
    assert_eq!(orders.get(&original.order_id), Some(original));
    let completed = orders.get(&order_id).unwrap();
    assert_eq!(completed.status, ReplicationOrderStatus::Completed(now));
    assert_eq!(
        completed.provider_completion(spare).unwrap().completed_by,
        signer
    );
    assert!(authorize_provider_source_v1(&view, &signer, &request, now).is_err());
}

#[test]
fn expired_native_admission_of_only_survivor_or_spare_prevents_signing() {
    for (expired, cause) in [
        (provider(3), "no eligible completed recovery source remains"),
        (provider(4), "no eligible independent recovery spare"),
    ] {
        let Fixture {
            mut chain,
            mut worker,
            scope,
            _dir,
            ..
        } = certified_failure_with_expiry(Some(expired));
        let view = chain.state().view();
        let (_, report_ms) = certified_tip(&view).unwrap();
        assert!(
            read_finalized_provider_admission_v1(&view, expired, report_ms / 1_000)
                .unwrap()
                .is_some()
        );
        drop(view);
        grant(&mut chain, &scope, true);
        let view = chain.state().view();
        let (_, at_ms) = certified_tip(&view).unwrap();
        assert!(read_finalized_provider_admission_v1(&view, expired, at_ms / 1_000).is_err());
        drop(view);
        let Outcome::Refused {
            after: None,
            reason,
        } = worker.tick().unwrap()
        else {
            panic!("a lost copy waits without a report");
        };
        assert!(reason.contains(cause), "{reason}");
        assert_eq!(worker.queue.queued_len(), 0);
        assert!(
            Slot::open_under(&worker.root, &scope)
                .unwrap()
                .read()
                .unwrap()
                .is_none()
        );
    }
}
