//! Cold origin resolution over real generated genesis, paid custody and native account proofs.
//! These component controls do not claim running-network discovery or TLS readback qualification.
use super::*;
use crate::managed::{
    native_operation::test_support::native_fixture::{NativeFixture, quote_instructions},
    service_policies::GeneratedServicePolicies,
};
use iroha_core::state::{AllocationBudget, State};
use iroha_data_model::{
    asset::AssetDefinitionId,
    isi::{InstructionBox, Log},
    sorafs::provider_admission::discovery::{
        ProviderDiscoveryProofRefV1, ProviderDiscoveryProofV1,
    },
    transaction::FeePaymentIntent,
};
use iroha_primitives::numeric::Quantity;
use iroha_storage_client::musubi_archive_fetch::MusubiArchiveProviderDiscoveryV1;
use iroha_wallet::operations::BoundedTransactionOptions;
use sorafs_manifest::provider_advert::{CapabilityType, account_read::RegisteredAccountReadV1};
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, TcpListener},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

fn discovery_fixture() -> (
    tempfile::TempDir,
    PreparedLocalnet,
    ServiceAuthority,
    NativeFixture,
) {
    let temporary = tempfile::tempdir().unwrap();
    let ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let prepared = crate::localnet::prepare_localnet_at(
        "discovery-order",
        &temporary.path().join("generation"),
        &ports,
        LocalnetServiceProfile::StreamTokenAuthorities,
        None,
    )
    .unwrap();
    let owner =
        ServiceAuthority::open_network(&prepared, NetworkPurpose::ServiceObservation).unwrap();
    let mut native = NativeFixture::from_generated(&prepared, &owner);
    native.retain_http_listeners(&prepared, &ports);
    (temporary, prepared, owner, native)
}

fn commit_discovery_cut(
    native: &mut NativeFixture,
    owner: &ServiceAuthority,
    message: &str,
) -> VerifiedSumeragiBlock {
    let log = quote_instructions(
        native,
        &owner.config,
        [InstructionBox::from(Log::new(
            iroha_data_model::Level::INFO,
            message.into(),
        ))],
    );
    assert_eq!(native.chain.commit(vec![log]), vec![true]);
    native.observe(owner).verified_tip().unwrap()
}

#[test]
fn provider_discovery_starts_at_its_original_validator_and_visits_each_fallback_once() {
    let _resources = crate::managed::native_test_guard();
    let (_tmp, prepared, owner, mut native) = discovery_fixture();
    let block = commit_discovery_cut(&mut native, &owner, "peer order");
    let mut peers = native.unavailable_peers(&prepared);
    let deadline = Instant::now() + Duration::from_secs(30);
    let plans = owner.provider_plans().unwrap();
    for plan in plans {
        assert!(read_discovery_at(&owner, plan.provider_id(), &block, deadline).is_err());
    }
    peers.finish();
    let requests = peers.requests.lock().unwrap();
    for (slot, plan) in plans.iter().enumerate() {
        let path = format!(
            "/v1/sorafs/providers/{}/discovery/{}",
            hex::encode(plan.provider_id().as_bytes()),
            block.height()
        );
        let visited: Vec<_> = requests
            .iter()
            .filter(|r| r.method == "GET" && r.path == path)
            .map(|r| r.peer)
            .collect();
        let expected = (0..4).cycle().skip(slot).take(4).collect::<Vec<_>>();
        assert_eq!(visited, expected);
    }
}

#[test]
fn only_a_typed_discovery_refusal_from_every_selected_peer_can_request_a_new_cut() {
    let _resources = crate::managed::native_test_guard();
    let (_tmp, prepared, owner, mut native) = discovery_fixture();
    let block = commit_discovery_cut(&mut native, &owner, "typed discovery refusal");
    let provider = owner.provider_plans().unwrap()[1].provider_id();
    let path = format!(
        "/v1/sorafs/providers/{}/discovery/{}",
        hex::encode(provider.as_bytes()),
        block.height()
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    for (status, code, unavailable) in [
        (
            "503 Service Unavailable",
            "provider_discovery_unavailable",
            true,
        ),
        (
            "503 Service Unavailable",
            "stream_token_custody_unavailable",
            false,
        ),
        ("400 Bad Request", "provider_discovery_unavailable", false),
    ] {
        let body =
            norito::json::to_vec(&norito::json!({"code": code, "message": "unavailable"})).unwrap();
        let mut peers = native.proof_peers(
            &prepared,
            BTreeMap::from([(path.clone(), (status, "application/json", body))]),
        );
        let result = read_discovery_at(&owner, provider, &block, deadline);
        if unavailable {
            assert!(matches!(result, Ok(None)));
        } else {
            assert!(result.is_err());
        }
        peers.finish();
        let requests = peers.requests.lock().unwrap();
        let reads = requests
            .iter()
            .filter(|r| r.path != "/v1/node/capabilities")
            .collect::<Vec<_>>();
        assert_eq!(reads.len(), 4);
        assert!(reads.iter().all(|r| r.path == path && r.method == "GET"));
        assert_eq!(
            reads.iter().map(|r| r.peer).collect::<Vec<_>>(),
            [1, 2, 3, 0]
        );
    }
}

#[test]
fn each_fresh_cut_holds_original_provider_custody_only_for_its_own_round() {
    let _resources = crate::managed::native_test_guard();
    let (_tmp, _prepared, mut owner, mut native) = discovery_fixture();
    let providers = owner
        .provider_plans()
        .unwrap()
        .each_ref()
        .map(|plan| plan.provider_id());
    for provider in providers {
        assert!(open_observation_custody(&owner, provider).is_err());
        drop(ManagedStreamTokenCustody::open_from_original(&owner, provider).unwrap());
    }
    let cuts = ["missed rows", "complete rows"]
        .map(|message| commit_discovery_cut(&mut native, &owner, message));
    let first_height = cuts[0].height();
    let mut next = cuts.iter();
    let rows = read_current_service_rows(
        &mut owner,
        Instant::now() + Duration::from_secs(60),
        |owner| Ok(providers.map(|provider| open_observation_custody(owner, provider).unwrap())),
        |owner| {
            for provider in providers {
                assert!(open_observation_custody(owner, provider).is_err());
            }
            Ok(next.next().unwrap().clone())
        },
        |owner, block, custody| {
            let [first, _second, _third] = custody;
            drop(first);
            assert!(open_observation_custody(owner, providers[0]).is_ok());
            assert!(open_observation_custody(owner, providers[1]).is_err());
            assert!(open_observation_custody(owner, providers[2]).is_err());
            Ok(if block.height() == first_height {
                [None; 3]
            } else {
                [Some(block.height()); 3]
            })
        },
    )
    .unwrap();
    assert_eq!(rows, [cuts[1].height(); 3]);
    for provider in providers {
        assert!(open_observation_custody(&owner, provider).is_ok());
    }
}

#[test]
fn provider_discovery_retries_complete_rows_across_successive_advancing_cuts() {
    let _resources = crate::managed::native_test_guard();
    let (_tmp, _prepared, mut owner, mut native) = discovery_fixture();
    let cuts = ["first", "second", "third", "fourth"]
        .map(|message| commit_discovery_cut(&mut native, &owner, message));
    let [first, second, third, fourth] = &cuts;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut available = [first, first, second, third].into_iter();
    let mut heights = Vec::new();
    let rows = read_current_service_rows(
        &mut owner,
        deadline,
        |_| Ok(()),
        |_| Ok(available.next().unwrap().clone()),
        |_, block, ()| {
            let height = block.height();
            heights.push(height);
            if height == first.height() {
                Ok([Some(height), None, Some(height)])
            } else if height == second.height() {
                Ok([None, Some(height), Some(height)])
            } else {
                Ok([Some(height); 3])
            }
        },
    )
    .unwrap();
    assert_eq!(
        heights,
        [
            first.height(),
            first.height(),
            second.height(),
            third.height()
        ]
    );
    assert_eq!(rows, [third.height(); 3]);
    assert!(available.next().is_none());

    for (sequence, expected) in [
        (vec![first; 4], vec![first; 4]),
        (vec![second, first], vec![second]),
        (
            vec![first, second, third, fourth],
            vec![first, second, third, fourth],
        ),
    ] {
        let mut available = sequence.into_iter();
        let mut heights = Vec::new();
        assert!(
            read_current_service_rows(
                &mut owner,
                deadline,
                |_| Ok(()),
                |_| Ok(available.next().expect("bounded cut acquisition").clone()),
                |_, block, ()| {
                    heights.push(block.height());
                    Ok([None, Some(block.height()), None])
                },
            )
            .is_err()
        );
        assert_eq!(
            heights,
            expected
                .into_iter()
                .map(|cut| cut.height())
                .collect::<Vec<_>>()
        );
        assert!(available.next().is_none());
    }
    let mut available = cuts.iter();
    let result = read_current_service_rows::<u64, _>(
        &mut owner,
        deadline,
        |_| Ok(()),
        |_| Ok(available.next().unwrap().clone()),
        |_, _, ()| Err(invalid("original scope differs")),
    );
    assert!(
        matches!(result, Err(crate::managed::Error::Invalid(message)) if message == "original scope differs")
    );
    assert_eq!(available.len(), 3);

    let result = read_current_service_rows::<u64, ()>(
        &mut owner,
        deadline,
        |_| Err(invalid("original provider custody is absent")),
        |_| panic!("invalid local custody must refuse before the quorum request"),
        |_, _, ()| panic!("invalid local custody must refuse before reading provider rows"),
    );
    assert!(
        matches!(result, Err(crate::managed::Error::Invalid(message)) if message == "original provider custody is absent")
    );

    let result = read_current_service_rows::<u64, _>(
        &mut owner,
        Instant::now(),
        |_| panic!("expired turn opened custody"),
        |_| panic!("expired turn acquired a cut"),
        |_, _, ()| panic!("expired turn read rows"),
    );
    assert!(matches!(result, Err(crate::managed::Error::NativeDeadline)));
}

#[test]
fn fresh_identical_decision_retries_all_provider_rows_without_reusing_partial_evidence() {
    let _resources = crate::managed::native_test_guard();
    let (_tmp, _prepared, mut owner, mut native) = discovery_fixture();
    let cut = commit_discovery_cut(&mut native, &owner, "unchanged decision");
    let mut custody_rounds = 0;
    let mut outcomes = [
        [Some(1), None, Some(1)],
        [None, Some(2), None],
        [Some(3); 3],
    ]
    .into_iter();
    let rows = read_current_service_rows(
        &mut owner,
        Instant::now() + Duration::from_secs(60),
        |_| {
            custody_rounds += 1;
            Ok(())
        },
        |_| Ok(cut.clone()),
        |_, block, ()| {
            assert_eq!(block.header().hash(), cut.header().hash());
            Ok(outcomes
                .next()
                .expect("each fresh cut reads a complete row set"))
        },
    )
    .unwrap();
    assert_eq!(custody_rounds, 3);
    assert_eq!(rows, [3; 3]);
}

#[test]
fn cold_origin_joins_genuine_native_account_proof_before_any_provider_data_request() {
    let _resources = crate::managed::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let prepared = crate::localnet::prepare_localnet_at(
        "readback-origin",
        &temporary.path().join("generation"),
        &ports,
        LocalnetServiceProfile::StreamTokenAuthorities,
        None,
    )
    .unwrap();
    let authority =
        ServiceAuthority::open_network(&prepared, NetworkPurpose::BuildRegistry).unwrap();
    let config = authority.config.clone();
    let policies = GeneratedServicePolicies::select(&authority).unwrap();
    let policy = &policies.providers[2];
    let provider = policy.provider_id;
    let deadline = Instant::now() + Duration::from_secs(600);
    let now = now_ms().unwrap();
    let interval = policy.initial_enrollment(now, now + 600_000).unwrap();
    let mut native = NativeFixture::from_generated(&prepared, &authority);
    native.retain_http_listeners(&prepared, &ports);
    let log = quote_instructions(
        &native,
        &config,
        [InstructionBox::from(Log::new(
            iroha_data_model::Level::INFO,
            "native readback origin prerequisites".into(),
        ))],
    );
    assert_eq!(native.chain.commit(vec![log]), vec![true]);
    drop(ports);
    let options = BoundedTransactionOptions {
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        max_total_fees: BTreeMap::from([(
            AssetDefinitionId::parse_address_literal(
                crate::genesis::profile::TAIRA_XOR_ASSET_DEFINITION_ID,
            )
            .unwrap(),
            Quantity::from(1_000u64),
        )]),
        deadline,
    };
    let lock_path = ServiceAuthority::open_provider(
        &prepared,
        provider,
        crate::managed::service_authority::ProviderPurpose::Custody,
    )
    .unwrap()
    .directory
    .path()
    .join("operation.lock");
    let mut custody = ManagedStreamTokenCustody::open(&prepared, provider).unwrap();
    assert_eq!(
        custody
            .bootstrap_native_configure(
                &mut native,
                &policy.custody,
                interval.deadline_unix_ms,
                &options
            )
            .finalized
            .unwrap()
            .height,
        3
    );
    let before_enrollment = native.observe(&authority).verified_tip().unwrap();
    assert_eq!(
        custody
            .bootstrap_native_enroll(&mut native, &policy.custody, interval, &options)
            .finalized
            .unwrap()
            .height,
        4
    );
    let retained = custody
        .retained_initial_enrollment(&policy.custody, interval, deadline)
        .unwrap();
    let observed = native.observe(&authority);
    let block = observed.verified_tip().unwrap();
    assert_eq!(block.height(), 4);
    let advert = norito::encode_canonical(
        &prepared
            .provider_advert(provider, now_ms().unwrap() / 1000)
            .unwrap(),
    )
    .unwrap();
    let tip = native.chain.committed(native.chain.height());
    let budget = AllocationBudget::new(32 * 1024 * 1024);
    let bytes = native
        .chain
        .state()
        .with_native_provider_admission_snapshot_v1(&tip, provider, &budget, |originals| {
            assert_eq!(
                tip.commitment().execution.world_state_root,
                originals.world.root().unwrap()
            );
            norito::encode_canonical(&ProviderDiscoveryProofRefV1::new(
                originals.world,
                (originals.council_head, originals.council_predecessor),
                originals.council_history,
                (originals.provider_head, originals.provider_predecessor),
                originals.owner,
                &advert,
                originals.stream_token,
            ))
            .map_err(|error| error.to_string())
        })
        .unwrap();
    assert_eq!(budget.reserved_bytes(), 0);
    let proof = ProviderDiscoveryProofV1::decode_frame(&bytes).unwrap();
    let service_read = ServiceRead {
        provider,
        enrollment: &retained,
        required: *retained.finalized(),
    };
    let floor = crate::managed::stream_token_custody::EnrollmentFloor {
        height: service_read.required.height,
        block_hash: *service_read.required.block_hash.as_ref(),
    };
    let discovery_path = format!(
        "/v1/sorafs/providers/{}/discovery/{}",
        hex::encode(provider.as_bytes()),
        block.height()
    );
    let custody_path = format!(
        "/v1/sorafs/providers/{}/custody/{}",
        hex::encode(provider.as_bytes()),
        block.height()
    );
    let originals = StreamTokenCustodyProofV1 {
        world: proof.world.clone(),
        owner: proof.owner.clone(),
        current: proof.stream_token.clone(),
    };
    let custody_bytes = norito::encode_canonical(&originals).unwrap();
    let mut peers = native.proof_peers(
        &prepared,
        BTreeMap::from([
            (
                discovery_path.clone(),
                ("200 OK", "application/x-norito", bytes),
            ),
            (
                custody_path.clone(),
                ("200 OK", "application/x-norito", custody_bytes),
            ),
        ]),
    );
    let proof_requests = || {
        peers
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path != "/v1/node/capabilities")
            .map(|r| (r.peer, r.method.clone(), r.path.clone()))
            .collect::<Vec<_>>()
    };
    let send = |path: &str, peer| (peer, String::from("GET"), path.to_owned());
    // The finite reader still performs both physical SDK GETs on its own decoder.
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 128);
    let scope = norito::core::DecodeBudgetContext::new(limits);
    scope.with(|| {
        let _account = read_discovery_at(&authority, provider, &block, deadline)
            .unwrap()
            .unwrap();
        let discovery_charge = scope.consumed_allocated_bytes();
        assert!(discovery_charge > 0);
        assert_eq!(
            service_read
                .verify_custody(&custody, policy, &block, deadline)
                .unwrap(),
            Some(())
        );
        assert!(scope.consumed_allocated_bytes() > discovery_charge);
    });
    assert_eq!(
        proof_requests(),
        [send(&discovery_path, 2), send(&custody_path, 0)]
    );
    peers.requests.lock().unwrap().clear();
    let discovery = custody
        .prepare_discovery(&policy.custody, deadline)
        .unwrap();
    scope.with(|| {
        assert!(
            discovery
                .verify_enrollment::<()>(&retained, floor, &block, deadline, || panic!(
                    "finite observation must not project a shared frame"
                ))
                .is_err()
        );
    });
    let verified = service_read
        .read_discovery_and_custody(&authority, &discovery, &block, deadline)
        .unwrap()
        .unwrap();
    assert_eq!(
        verified.token_public_key(),
        &policy.custody.binding.public_key
    );
    assert_eq!(proof_requests(), [send(&discovery_path, 2)]);
    peers.requests.lock().unwrap().clear();

    peers.finish();

    // The custody owner still rejects substituted or hidden material after account authentication.
    for mutation in 0..4 {
        let mut bad = originals.clone();
        match mutation {
            0 => {
                bad.owner = iroha_data_model::account::AccountId::new(
                    policy.custody.binding.public_key.clone(),
                )
            }
            1 => bad.current = None,
            2 => bad.current.as_mut().unwrap().record.push(0),
            _ => bad.world.schema_hash = iroha_crypto::Hash::new(b"unqualified native schema"),
        }
        if mutation == 0 {
            assert_ne!(bad.owner, originals.owner);
        }
        assert!(
            discovery
                .verify_enrollment(&retained, floor, &block, deadline, || Ok(Some(((), bad))))
                .is_err()
        );
    }
    assert!(
        discovery
            .verify_enrollment(&retained, floor, &before_enrollment, deadline, || Ok(Some(
                ((), originals)
            )),)
            .is_err()
    );
    // A profile change during finality verification must refuse before any provider GET.
    let config_path = &prepared.peers[0].config_path;
    let original_config = config_path.with_extension("saved-toml");
    std::fs::rename(config_path, &original_config).unwrap();
    std::fs::write(config_path, b"# replaced validator configuration").unwrap();
    assert!(
        discovery
            .verify_enrollment::<()>(&retained, floor, &block, deadline, || panic!(
                "replaced original profile must refuse before reading"
            ))
            .is_err()
    );
    std::fs::rename(&original_config, config_path).unwrap();

    // The separately held provider operation lock must also retain its file identity.
    let original_lock = lock_path.with_extension("saved");
    #[cfg(not(windows))]
    {
        std::fs::rename(&lock_path, &original_lock).unwrap();
        std::fs::copy(&original_lock, &lock_path).unwrap();
    }
    #[cfg(windows)]
    let (mut discovery, held_lock) = {
        // Windows pins the named lock. Keep it held and give the verifier a
        // different live lock with the same bytes to exercise the identity check.
        let error = std::fs::rename(&lock_path, &original_lock).unwrap_err();
        assert!(matches!(error.raw_os_error(), Some(5 | 32)));
        assert!(!original_lock.try_exists().unwrap());
        let other =
            iroha_fs::PrivateDirectory::open_or_create(temporary.path().join("other")).unwrap();
        let lock = other.create_lock("operation.lock").unwrap();
        lock.try_lock().unwrap();
        let mut discovery = discovery;
        let held = discovery.replace_operation_lock_for_test(lock);
        (discovery, held)
    };
    let error = discovery
        .verify_enrollment::<()>(&retained, floor, &block, deadline, || {
            panic!("replaced original lock must refuse before reading")
        })
        .unwrap_err();
    assert!(matches!(error, crate::managed::Error::Invalid(message)
        if message == "managed native operation lock was replaced"));
    #[cfg(not(windows))]
    std::fs::rename(&original_lock, &lock_path).unwrap();
    #[cfg(windows)]
    drop(discovery.replace_operation_lock_for_test(held_lock));
    assert!(
        discovery
            .verify_enrollment::<()>(&retained, floor, &block, deadline, || Ok(None))
            .unwrap()
            .is_none()
    );
    drop(discovery);
    // A local policy refusal is terminal before the network selects a live height.
    let mut wrong_scope = policy.custody.clone();
    wrong_scope.binding.chain_id.push_str("-foreign");
    assert!(
        ManagedStreamTokenCustody::open(&prepared, provider)
            .unwrap()
            .prepare_discovery(&wrong_scope, deadline)
            .is_err()
    );
    let schema = State::native_world_schema_hash_v1().unwrap();
    let verified = proof
        .verify_account_read(
            config.chain.as_str(),
            config.network_id,
            provider,
            schema,
            &block,
            now_ms().unwrap(),
        )
        .unwrap();
    assert_eq!(
        verified.token_public_key(),
        &policy.custody.binding.public_key
    );
    assert_eq!(
        verified.enrollment_expires_at_unix_ms(),
        interval.expires_at_unix_ms
    );
    let plans = prepared.provider_service_plans().unwrap().unwrap();
    let originals = plans.each_ref().map(|plan| {
        GeneratedLocalProviderTransportV1::select(
            plan.network_id(),
            config.chain.as_str(),
            plan.provider_id(),
            &plan.reserve_terms().provider_account,
            plan.admission_material(),
        )
        .unwrap()
    });
    let expected_origin = format!("{}/", plans[2].https_origin());
    let url: url::Url = expected_origin.parse().unwrap();
    assert_ne!(url.port_or_known_default(), Some(443));
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, url.port_or_known_default().unwrap())).unwrap();
    listener.set_nonblocking(true).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let reject = Arc::new(AtomicBool::new(false));
    let counted = Arc::clone(&calls);
    let refusal = Arc::clone(&reject);
    let registry_config = config.clone();
    let discovery: Arc<MusubiArchiveProviderDiscoveryV1> = Arc::new(move |requested| {
        counted.fetch_add(1, Ordering::SeqCst);
        if refusal.load(Ordering::SeqCst) {
            return Err(MusubiArchiveDiscoveryErrorV1::Rejected);
        }
        proof
            .verify_account_read(
                registry_config.chain.as_str(),
                registry_config.network_id,
                requested,
                schema,
                &block,
                now_ms().unwrap(),
            )
            .map_err(|_| MusubiArchiveDiscoveryErrorV1::Rejected)
    });
    let transport = PreparedMusubiArchiveFetchConfigV1::from_generated_local_account_registry(
        config.clone(),
        Arc::clone(&discovery),
        originals.clone(),
        Duration::from_secs(1),
    )
    .unwrap();
    let client = transport.build_client().unwrap();
    assert!(format!("{client:?}").contains("provider_count: 0"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        client
            .resolve_provider_gateway_origin(ProviderId::new([0; 32]))
            .unwrap_err()
            .code(),
        "MUSUBI_ARCHIVE_LOCAL_TRANSPORT_MISMATCH"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for count in 1..=2 {
        assert_eq!(
            client.resolve_provider_gateway_origin(provider).unwrap(),
            expected_origin
        );
        assert_eq!(calls.load(Ordering::SeqCst), count);
        assert!(format!("{client:?}").contains("provider_count: 0"));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    reject.store(true, Ordering::SeqCst);
    assert_eq!(
        client
            .resolve_provider_gateway_origin(provider)
            .unwrap_err()
            .code(),
        "MUSUBI_ARCHIVE_PROVIDER_DISCOVERY_INVALID"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    reject.store(false, Ordering::SeqCst);
    // Alter only caller-selected original intent. The actual certified proof stays unchanged;
    // neither a different port nor another original TLS certificate can join it.
    for tls in [false, true] {
        let mut changed = plans[2].admission_material().clone();
        if tls {
            changed.proposal.endpoints[0].attestation.leaf_certificate =
                plans[1].admission_material().proposal.endpoints[0]
                    .attestation
                    .leaf_certificate
                    .clone();
        } else {
            let mut read =
                RegisteredAccountReadV1::from_capabilities(&changed.proposal.capabilities)
                    .unwrap()
                    .unwrap();
            read.https_port = if read.https_port == 8443 { 8444 } else { 8443 };
            let cap = changed
                .proposal
                .capabilities
                .iter_mut()
                .find(|cap| cap.cap_type == CapabilityType::RegisteredAccountRead)
                .unwrap();
            *cap = read.to_capability().unwrap();
            changed.advert_body.capabilities = changed.proposal.capabilities.clone();
        }
        let mut selected = originals.clone();
        selected[2] = GeneratedLocalProviderTransportV1::select(
            config.network_id,
            config.chain.as_str(),
            provider,
            &plans[2].reserve_terms().provider_account,
            &changed,
        )
        .unwrap();
        let wrong = PreparedMusubiArchiveFetchConfigV1::from_generated_local_account_registry(
            config.clone(),
            Arc::clone(&discovery),
            selected,
            Duration::from_secs(1),
        )
        .unwrap()
        .build_client()
        .unwrap();
        assert_eq!(
            wrong
                .resolve_provider_gateway_origin(provider)
                .unwrap_err()
                .code(),
            "MUSUBI_ARCHIVE_LOCAL_TRANSPORT_MISMATCH"
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    assert_eq!(
        client.resolve_provider_gateway_origin(provider).unwrap(),
        expected_origin
    );
    assert_eq!(calls.load(Ordering::SeqCst), 6);
    // Generic account reads cannot borrow this generated-only loopback exception. Fresh native
    // policy alone also cannot substitute the independently selected registry network/chain.
    for mismatch in 0..3 {
        let mut selected_config = config.clone();
        let expected = match mismatch {
            0 => "MUSUBI_ARCHIVE_FETCH_GATEWAY_URL_INVALID",
            1 => {
                selected_config.chain = "different-registry-chain".parse().unwrap();
                "MUSUBI_ARCHIVE_PROVIDER_DISCOVERY_SCOPE_MISMATCH"
            }
            _ => {
                selected_config.network_id = iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                        b"different-registry-network",
                    )),
                );
                "MUSUBI_ARCHIVE_PROVIDER_DISCOVERY_SCOPE_MISMATCH"
            }
        };
        let remote = PreparedMusubiArchiveFetchConfigV1::from_account_registry(
            selected_config,
            Arc::clone(&discovery),
            Duration::from_secs(1),
        )
        .unwrap()
        .build_client()
        .unwrap();
        assert_eq!(
            remote
                .resolve_provider_gateway_origin(provider)
                .unwrap_err()
                .code(),
            expected
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 9);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
