//! Bounded owner collection across late generated token acknowledgements.
use super::super::{
    CLIENT_HEADER, HeaderMap, NONCE_HEADER, bounded_stream::bounded_car_reader, integrity,
    paid_token_ack,
};
use super::*;
use std::{sync::mpsc, thread};

const BOUND: Duration = Duration::from_secs(10);
const OPERATION: [u8; 32] = [0x45; 32];
const PAID: AccountTokenCollection = AccountTokenCollection::Publication(OPERATION);

#[test]
fn ordinary_client_cannot_open_an_owner_polled_reader() {
    use iroha_data_model::{
        musubi::MusubiContentDigestV1,
        sorafs::pin_registry::{ChunkerProfileHandle, ManifestRootCid},
    };
    use sorafs_car::{
        CarWriter, chunker_registry, compute_chunk_plan_digest_sha3, compute_por_root,
    };

    let mut client = ordinary_client();
    let payload = b"plain transport";
    let plan = CarBuildPlan::single_file(payload).unwrap();
    let stats = CarWriter::new(&plan, payload)
        .unwrap()
        .write_to(&mut Vec::new())
        .unwrap();
    let profile = chunker_registry::default_descriptor();
    let commitment = MusubiArchiveCommitmentV1 {
        root_cid: ManifestRootCid::try_from(stats.root_cids[0].clone()).unwrap(),
        chunker: ChunkerProfileHandle {
            profile_id: profile.id.0,
            namespace: profile.namespace.to_owned(),
            name: profile.name.to_owned(),
            semver: profile.semver.to_owned(),
            multihash_code: profile.multihash_code,
        },
        chunk_plan_digest: MusubiContentDigestV1::new(compute_chunk_plan_digest_sha3(&plan.chunks)),
        por_root: MusubiContentDigestV1::new(compute_por_root(payload, &plan).unwrap()),
        content_length: plan.content_length,
        car_digest: MusubiContentDigestV1::new(*stats.car_archive_digest.as_bytes()),
        car_size: stats.car_size,
        bundle_digest: MusubiContentDigestV1::new([1; 32]),
        source_tree_digest: MusubiContentDigestV1::new([2; 32]),
        descriptor_digest: MusubiContentDigestV1::new([3; 32]),
        file_count: 1,
        chunk_count: 1,
    };
    let outcome = client.open_generated_readback(
        &ManifestDigest::new([1; 32]),
        ProviderId::new([2; 32]),
        &commitment,
        &plan,
        OPERATION,
    );
    assert_eq!(
        outcome.err(),
        Some(permanent("MUSUBI_ARCHIVE_PAID_OPERATION_INVALID"))
    );
}

fn acknowledged(chunk: u64) -> Error {
    let provider = [0x63; 32];
    let manifest = [0x72; 32];
    let body = format!(
        r#"{{"schema":"sorafs.account_token.pending.v1","paid_readback":"{}:{chunk}","provider":"{}","manifest":"{}"}}"#,
        hex::encode(OPERATION),
        hex::encode(provider),
        hex::encode(manifest)
    );
    let mut headers = HeaderMap::new();
    headers.insert(CLIENT_HEADER, "client".parse().unwrap());
    headers.insert(NONCE_HEADER, "fresh".parse().unwrap());
    let ack = paid_token_ack(
        body.as_bytes(),
        Some((OPERATION, chunk)),
        &headers,
        "client",
        "fresh",
        &provider,
        &manifest,
    );
    assert!(ack.is_account_token_pending());
    ack
}

fn waiting(gate: &Gate) -> Instant {
    let start = Instant::now();
    loop {
        if let Phase::Waiting { until, .. } = *gate.phase.lock().unwrap() {
            return until;
        }
        assert!(start.elapsed() < BOUND);
        thread::yield_now();
    }
}

#[test]
fn only_authenticated_later_generated_sessions_wait() {
    let gate = Gate::default();
    for (mode, chunk, selected, error) in [
        (PAID, 0, Some(&gate), acknowledged(0)),
        (PAID, 60, None, acknowledged(60)),
        (
            AccountTokenCollection::Direct,
            60,
            Some(&gate),
            acknowledged(60),
        ),
        (
            PAID,
            60,
            Some(&gate),
            retryable("MUSUBI_ARCHIVE_ACCOUNT_TOKEN_PENDING"),
        ),
        (
            PAID,
            60,
            Some(&gate),
            integrity("MUSUBI_ARCHIVE_CHUNK_INTEGRITY_FAILED"),
        ),
    ] {
        let mut calls = 0;
        let result = collect_session::<()>(mode, chunk, selected, Duration::ZERO, |_, limit| {
            assert!(limit.is_none());
            calls += 1;
            Err(error)
        });
        assert_eq!(result, Err(error));
        assert_eq!(calls, 1);
    }
    let deadline = Instant::now() + BOUND;
    let http = Duration::from_secs(1);
    let result = collect_session(
        AccountTokenCollection::Build {
            operation: OPERATION,
            deadline,
        },
        60,
        Some(&gate),
        http,
        |binding, limit| {
            assert_eq!(binding, Some((OPERATION, 60)));
            assert_eq!(limit.unwrap().remaining(), Ok(http));
            Ok(())
        },
    );
    assert_eq!(result, Ok(()));
    assert!(matches!(*gate.phase.lock().unwrap(), Phase::Idle));
}

#[test]
fn a_poll_releases_one_existing_ack_and_never_extends_its_deadline() {
    let gate = Arc::new(Gate::default());
    let owner = GeneratedReadbackRenewalV1(Arc::clone(&gate));
    owner.poll();
    let (entered, started) = mpsc::sync_channel(1);
    let (finish, resume) = mpsc::sync_channel(1);
    let producer = thread::spawn(move || {
        let mut calls = 0;
        let result = collect_session(PAID, 60, Some(&gate), BOUND, |binding, limit| {
            calls += 1;
            assert_eq!(binding, Some((OPERATION, 60)));
            assert_eq!(limit.is_some(), calls > 1);
            match calls {
                1 => Err(acknowledged(60)),
                2 => {
                    entered.send(()).unwrap();
                    resume.recv_timeout(BOUND).unwrap();
                    Err(acknowledged(60))
                }
                3 => Ok(60),
                _ => panic!("automatic retry"),
            }
        });
        (result, calls)
    });
    let until = waiting(&owner.0);
    assert_eq!(started.try_recv(), Err(mpsc::TryRecvError::Empty));
    let other = GeneratedReadbackRenewalV1(Arc::new(Gate::default()));
    other.poll();
    assert_eq!(waiting(&owner.0), until);
    owner.poll();
    started.recv_timeout(BOUND).unwrap();
    let client = ordinary_client();
    let provider = ProviderId::new([0x45; 32]);
    // Both same-service polls and cached responses use this nonblocking path.
    // The second mint cannot be racing discovery on the foreground cursor.
    assert_eq!(
        owner.resolve_current_origin(&client, provider),
        Err(retryable("MUSUBI_ARCHIVE_PROVIDER_DISCOVERY_BUSY"))
    );
    // The owner polls again while the first collection is in flight.
    owner.poll();
    owner.poll();
    finish.send(()).unwrap();
    assert_eq!(waiting(&owner.0), until);
    // No stale success or permanent refusal from the occupied slot.
    assert_eq!(
        owner.resolve_current_origin(&client, provider),
        client.resolve_provider_gateway_origin(provider),
    );
    owner.poll();
    assert_eq!(producer.join().unwrap(), (Ok(60), 3));
}

#[test]
fn no_owner_poll_expires_without_issuing_another_request() {
    let gate = Gate::default();
    let mut calls = 0;
    let result = collect_session::<()>(PAID, 60, Some(&gate), Duration::from_millis(5), |_, _| {
        calls += 1;
        Err(acknowledged(60))
    });
    assert_eq!(calls, 1);
    assert_eq!(result, Err(expired()));
    assert!(!result.unwrap_err().is_account_token_pending());
    let late = RequestLimit::Renewal {
        gate: &Gate::default(),
        until: Instant::now(),
    };
    assert_eq!(late.remaining(), Err(expired()));
}

#[test]
fn cancellation_rejects_late_success_and_preserves_classified_failure() {
    let gate = Gate::default();
    gate.cancel();
    assert_eq!(
        collect_session::<()>(PAID, 60, Some(&gate), BOUND, |_, _| panic!(
            "cancelled before session"
        )),
        Err(cancelled())
    );
    for response in [
        Ok(()),
        Err(integrity("MUSUBI_ARCHIVE_CHUNK_INTEGRITY_FAILED")),
    ] {
        let gate = Arc::new(Gate::default());
        let owner = GeneratedReadbackRenewalV1(Arc::clone(&gate));
        let producer = thread::spawn(move || {
            collect_session(PAID, 60, Some(&gate), BOUND, |_, limit| {
                if limit.is_none() {
                    return Err(acknowledged(60));
                }
                gate.cancel();
                response
            })
        });
        waiting(&owner.0);
        owner.poll();
        assert_eq!(
            producer.join().unwrap(),
            response.and_then(|_| Err::<(), _>(cancelled()))
        );
    }
}

#[test]
fn either_end_cancels_a_parked_producer_before_reader_join() {
    for close_owner in [false, true] {
        let gate = Arc::new(Gate::default());
        let owner = GeneratedReadbackRenewalV1(Arc::clone(&gate));
        let worker_gate = Arc::clone(&gate);
        let (report, reported) = mpsc::sync_channel(1);
        let reader = bounded_car_reader(1, move |_| {
            let result = collect_session::<()>(PAID, 60, Some(&worker_gate), BOUND, |_, _| {
                Err(acknowledged(60))
            });
            report.send(result).unwrap();
            Err("RENEWAL_CANCELLED")
        })
        .unwrap();
        let mut reader = CancellableReader { reader, gate };
        waiting(&owner.0);
        if close_owner {
            drop(owner);
            assert!(reader.read(&mut [0_u8; 1]).is_err());
        } else {
            drop(reader);
        }
        assert_eq!(reported.recv_timeout(BOUND).unwrap(), Err(cancelled()));
    }
}

#[test]
fn sixty_first_chunk_keeps_the_same_bounded_stream_and_prefix() {
    let gate = Arc::new(Gate::default());
    let owner = GeneratedReadbackRenewalV1(Arc::clone(&gate));
    let worker_gate = Arc::clone(&gate);
    let (report, reported) = mpsc::sync_channel(1);
    let reader = bounded_car_reader(61, move |output| {
        let mut openings = Vec::new();
        let mut remaining = 0_usize;
        for chunk in 0..61 {
            if remaining == 0 {
                remaining = collect_session(PAID, chunk, Some(&worker_gate), BOUND, |id, limit| {
                    let binding = id.unwrap();
                    openings.push(binding);
                    if chunk == 60 && limit.is_none() {
                        return Err(acknowledged(60));
                    }
                    Ok(60)
                })
                .map_err(|error| error.code())?;
            }
            output
                .write_all(&[u8::try_from(chunk).unwrap()])
                .map_err(|_| "READER_DROPPED")?;
            remaining -= 1;
        }
        report.send(openings).unwrap();
        Ok(())
    })
    .unwrap();
    let mut reader = CancellableReader { gate, reader };
    let mut prefix = [0_u8; 60];
    reader.read_exact(&mut prefix).unwrap();
    let expected: [u8; 60] = std::array::from_fn(|index| u8::try_from(index).unwrap());
    assert_eq!(prefix, expected);
    waiting(&owner.0);
    owner.poll();
    let mut suffix = Vec::new();
    reader.read_to_end(&mut suffix).unwrap();
    assert_eq!(suffix, [60]);
    assert_eq!(
        reported.recv_timeout(BOUND).unwrap(),
        [(OPERATION, 0), (OPERATION, 60), (OPERATION, 60),]
    );
}

fn ordinary_client() -> AuthenticatedMusubiArchiveFetchClientV1 {
    AuthenticatedMusubiArchiveFetchClientV1 {
        managed_build_deadline: None,
        account_registry: None,
        providers: Default::default(),
        network_id: "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
            .parse()
            .unwrap(),
        client_id: "ordinary".to_owned(),
        request_timeout: BOUND,
        prepared: Default::default(),
        stream_failure: None,
    }
}

#[test]
fn generated_later_mint_excludes_discovery_only_during_the_request() {
    let gate = Arc::new(Gate::default());
    let owner = GeneratedReadbackRenewalV1(Arc::clone(&gate));
    let client = ordinary_client();
    let provider = ProviderId::new([0x12; 32]);
    let direct = client.resolve_provider_gateway_origin(provider);
    assert!(direct.is_err());
    for chunk in [0, 60] {
        assert_eq!(
            collect_session(PAID, chunk, Some(&gate), BOUND, |_, _| {
                let result = owner.resolve_current_origin(&client, provider);
                if chunk == 0 {
                    assert_eq!(result, direct);
                } else {
                    assert_eq!(
                        result,
                        Err(retryable("MUSUBI_ARCHIVE_PROVIDER_DISCOVERY_BUSY"))
                    );
                }
                Err::<(), _>(integrity("MUSUBI_ARCHIVE_CHUNK_INTEGRITY_FAILED"))
            }),
            Err(integrity("MUSUBI_ARCHIVE_CHUNK_INTEGRITY_FAILED")),
        );
        assert_eq!(owner.resolve_current_origin(&client, provider), direct);
    }
}
