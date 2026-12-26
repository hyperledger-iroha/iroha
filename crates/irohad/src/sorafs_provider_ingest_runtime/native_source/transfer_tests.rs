//! Native transfer tests with deterministic transport outcomes and changing authority.
use super::*;
use sorafs_car::publisher::PublisherSourceChunkV1;
use std::cell::{Cell, RefCell};

fn request() -> SorafsAssignedSourceRequestV1 {
    SorafsAssignedSourceRequestV1 {
        target_provider: [1; 32],
        source_provider: [4; 32],
        order_id: [2; 32],
        assignment_revision: 1,
        manifest_digest: [7; 32],
        chunk_index: None,
        floor_height: 1,
        floor_block_hash: [8; 32],
    }
}

fn header() -> PublisherSourceHeaderV1 {
    let request = request();
    PublisherSourceHeaderV1 {
        version: 1,
        provider_id: request.target_provider,
        order_id: request.order_id,
        assignment_revision: request.assignment_revision,
        manifest_bytes: Vec::new(),
        payload_digest: *blake3::hash(b"abcdef").as_bytes(),
        chunks: [b"abc", b"def"]
            .into_iter()
            .enumerate()
            .map(|(i, bytes)| PublisherSourceChunkV1 {
                offset: 3 * i as u64,
                length: 3,
                digest: *blake3::hash(bytes).as_bytes(),
            })
            .collect(),
        files: Vec::new(),
    }
}

fn run(first: u32, chunks: &[&[u8]]) -> ProviderSourceResponseV1 {
    ProviderSourceResponseV1::Chunks(
        (first..)
            .zip(chunks)
            .map(|(index, bytes)| PublisherSourceUploadV1 {
                index,
                bytes: bytes.to_vec(),
            })
            .collect(),
    )
}

fn chunk(index: u32, bytes: &[u8]) -> ProviderSourceResponseV1 {
    run(index, &[bytes])
}

fn candidates() -> Vec<SourcePeerV1> {
    [3, 4, 5]
        .into_iter()
        .map(|id| SourcePeerV1::new([id; 32], origin(&format!("https://p{id}.example")).unwrap()))
        .collect()
}

#[test]
fn each_untried_peer_gets_time_without_extending_the_deadline() {
    let now = Instant::now();
    let end = now + Duration::from_secs(12);
    assert_eq!(
        peer_deadline(now, end, 3),
        Some(now + Duration::from_secs(4))
    );
    // A fast failure one second later leaves 11 seconds for the two remaining peers.
    assert_eq!(
        peer_deadline(now + Duration::from_secs(1), end, 2),
        Some(now + Duration::from_millis(6500))
    );
    assert_eq!(peer_deadline(now, end, 1), Some(end));
    assert_eq!(peer_deadline(now, end, 0), None);
    assert_eq!(peer_deadline(end, end, 1), None);
    assert_eq!(peer_deadline(end, now, 1), None);
    let mut peers = SourcePeers {
        candidates: candidates(),
        deadline: now,
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url,
                _: &SorafsAssignedSourceRequestV1,
                _: Instant|
         -> SourceResult<ProviderSourceResponseV1> {
            panic!("expired request reached transport")
        },
    };
    assert!(peers.verified(request(), Some).is_err());
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
    assert!(reader.read(&mut [0]).is_err());
}

#[test]
fn mismatched_metadata_and_corrupt_chunks_fail_over_and_promote_the_healthy_peer() {
    let calls = RefCell::new(Vec::new());
    let checks = RefCell::new(Vec::new());
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut peers = SourcePeers {
        candidates: candidates(),
        deadline,
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |endpoint: &Url, wire: &SorafsAssignedSourceRequestV1, until: Instant| {
            assert!(until <= deadline);
            let id = wire.source_provider[0];
            assert_eq!(
                endpoint,
                &origin(&format!("https://p{id}.example")).unwrap()
            );
            calls.borrow_mut().push((id, wire.chunk_index));
            Ok(match (id, wire.chunk_index) {
                (3, None) => {
                    let mut bad = header();
                    bad.order_id = [9; 32];
                    ProviderSourceResponseV1::Metadata(bad)
                }
                (4, None) => ProviderSourceResponseV1::Metadata(header()),
                (4, Some(0)) => chunk(0, b"bad"),
                (3, Some(0)) => chunk(1, b"abc"),
                (5, Some(0)) => chunk(0, b"abc"),
                (5, Some(1)) => chunk(1, b"def"),
                _ => panic!("unexpected source attempt"),
            })
        },
    };
    let (metadata, accepted) = peers
        .verified(request(), |response| match response {
            ProviderSourceResponseV1::Metadata(h) => Some(h),
            _ => None,
        })
        .unwrap();
    assert_eq!(metadata, request());
    let mut reader = AssignedChunkReaderV1::new(peers, metadata, accepted, |wire, ids| {
        assert_eq!(wire, &metadata);
        checks.borrow_mut().push(ids.to_vec());
        Ok(())
    });
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abcdef");
    assert_eq!(
        *calls.borrow(),
        [
            (3, None),
            (4, None),
            (4, Some(0)),
            (3, Some(0)),
            (5, Some(0)),
            (5, Some(1))
        ]
    );
    let checks = checks.borrow();
    assert!(checks.len() >= 6);
    assert_eq!(checks[0], [[4; 32]]);
    assert!(checks[1..].iter().all(|ids| ids == &[[4; 32], [5; 32]]));
}

#[test]
fn revoked_contributor_interrupts_buffered_reads_later_chunks_and_eof_permanently() {
    // Peer 3 supplies chunk 0. Even after a switch to peer 4, its admission
    // must hold through the final read.
    for prefix in [1, 4, 6] {
        let revoked = Cell::new(false);
        let peers = SourcePeers {
            candidates: candidates(),
            deadline: Instant::now() + Duration::from_secs(30),
            stall: Duration::from_secs(30),
            stopping: Box::new(|| false),
            fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| match (
                wire.source_provider[0],
                wire.chunk_index,
            ) {
                (3, Some(0)) => Ok(chunk(0, b"abc")),
                (3, Some(1)) => Err(rejected()),
                (4, Some(1)) => Ok(chunk(1, b"def")),
                _ => panic!("unexpected fetch"),
            },
        };
        let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, ids| {
            if revoked.get() && ids.contains(&[3; 32]) {
                Err(rejected())
            } else {
                Ok(())
            }
        });
        let mut bytes = [0; 6];
        reader.read_exact(&mut bytes[..prefix]).unwrap();
        assert_eq!(&bytes[..prefix], &b"abcdef"[..prefix]);
        revoked.set(true);
        assert!(reader.read(&mut [0]).is_err());
        revoked.set(false);
        assert!(reader.read(&mut [0]).is_err());
        assert_eq!(reader.read(&mut []).unwrap(), 0);
    }
}

#[test]
fn an_unreadable_local_authority_interrupts_a_transfer_and_a_refusal_is_charged() {
    for (cause, interrupted) in [(unavailable(), true), (rejected(), false)] {
        let checks = Cell::new(0);
        let peers = SourcePeers {
            candidates: candidates(),
            deadline: Instant::now() + Duration::from_secs(30),
            stall: Duration::from_secs(30),
            stopping: Box::new(|| false),
            fetch: |_: &Url, _: &SorafsAssignedSourceRequestV1, _: Instant| Ok(chunk(0, b"abc")),
        };
        let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                Err(cause)
            } else {
                Ok(())
            }
        });
        let mut bytes = [9; 6];
        let error = reader.read(&mut bytes).unwrap_err();
        assert_eq!(error.kind() == SOURCE_INTERRUPTED_V1, interrupted);
        assert_eq!(bytes, [0, 0, 0, 9, 9, 9]);
        // Either answer closes this stream.
        assert!(reader.read(&mut bytes).is_err());
        assert_eq!(checks.get(), 2);
    }
}

#[test]
fn loss_of_authority_during_fetch_clears_only_the_copied_bytes() {
    let peers = SourcePeers {
        candidates: candidates(),
        deadline: Instant::now() + Duration::from_secs(30),
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, _: &SorafsAssignedSourceRequestV1, _: Instant| Ok(chunk(0, b"abc")),
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, ids| {
        if ids == [[4; 32]] {
            Ok(())
        } else {
            Err(rejected())
        }
    });
    let mut bytes = [9; 4];
    assert!(reader.read(&mut bytes).is_err());
    assert_eq!(bytes, [0, 0, 0, 9]);
    assert!(reader.read(&mut bytes).is_err());
}

#[test]
fn rejected_metadata_consumes_retry_budget_even_when_another_peer_is_busy() {
    use ProviderIngestSourceFetchErrorV1::{ContentRejected, Unavailable};
    for (invalid, busy, expected) in [
        (false, false, Unavailable),
        (false, true, Unavailable),
        (true, false, ContentRejected),
        (true, true, ContentRejected),
    ] {
        let mut peers = SourcePeers {
            candidates: candidates(),
            deadline: Instant::now() + Duration::from_secs(30),
            stall: Duration::from_secs(30),
            stopping: Box::new(|| false),
            fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| match wire
                .source_provider[0]
            {
                3 if invalid => Ok(chunk(0, b"wrong response variant")),
                4 if invalid => Err(ContentRejected),
                5 if busy => Err(Unavailable),
                _ => Err(rejected()),
            },
        };
        assert_eq!(peers.verified(request(), Some).unwrap_err(), expected);
    }
}

#[test]
fn valid_frame_with_rejected_manifest_does_not_defer_as_unavailable() {
    let mut peers = SourcePeers {
        candidates: candidates(),
        deadline: Instant::now() + Duration::from_secs(30),
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, _: &SorafsAssignedSourceRequestV1, _: Instant| {
            Ok(ProviderSourceResponseV1::Metadata(header()))
        },
    };
    assert_eq!(
        peers.verified(request(), |_| None::<()>).unwrap_err(),
        ProviderIngestSourceFetchErrorV1::ContentRejected
    );
}

#[test]
fn contributor_revoked_after_authenticated_eof_cannot_publish() {
    let permitted = Cell::new(true);
    let peers = SourcePeers {
        candidates: candidates(),
        deadline: Instant::now() + Duration::from_secs(30),
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| match wire.chunk_index {
            Some(0) => Ok(chunk(0, b"abc")),
            Some(1) => Ok(chunk(1, b"def")),
            _ => panic!("unexpected fetch"),
        },
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, ids| {
        if !permitted.get() && ids.contains(&[3; 32]) {
            Err(rejected())
        } else {
            Ok(())
        }
    });
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abcdef");
    reader.check().unwrap();
    permitted.set(false);
    assert!(reader.check().is_err());
    permitted.set(true);
    assert!(reader.check().is_err());
}

#[test]
fn one_request_supplies_consecutive_chunks_and_a_bad_tail_rejects_the_whole_run() {
    let calls = RefCell::new(Vec::new());
    let peers = SourcePeers {
        candidates: candidates(),
        deadline: Instant::now() + Duration::from_secs(30),
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| {
            let id = wire.source_provider[0];
            calls.borrow_mut().push((id, wire.chunk_index));
            Ok(match id {
                // A corrupt later chunk must not leave the first one accepted.
                3 => run(0, &[b"abc", b"bad"]),
                // Bytes past the retained plan are refused too.
                4 => run(0, &[b"abc", b"def", b"ghi"]),
                _ => run(0, &[b"abc", b"def"]),
            })
        },
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, ids| {
        // Only the peer that supplied the accepted run becomes a contributor.
        assert!(!ids.contains(&[3; 32]));
        Ok(())
    });
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abcdef");
    assert_eq!(reader.contributors, [[4; 32], [5; 32]]);
    assert_eq!(
        *calls.borrow(),
        [(3, Some(0)), (4, Some(0)), (5, Some(0))],
        "the second chunk needs no request of its own"
    );
}

#[test]
fn a_short_outage_of_the_only_source_does_not_discard_the_transfer() {
    let attempts = Cell::new(0);
    let peers = SourcePeers {
        candidates: vec![candidates().remove(1)],
        deadline: Instant::now() + Duration::from_secs(30),
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| {
            attempts.set(attempts.get() + 1);
            match (wire.chunk_index, attempts.get()) {
                (Some(0), 1) => Ok(chunk(0, b"abc")),
                // The source restarts while the second chunk is requested.
                (Some(1), 2 | 3) => Err(unavailable()),
                (Some(1), 4) => Ok(chunk(1, b"def")),
                other => panic!("unexpected request {other:?}"),
            }
        },
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abcdef");
    assert_eq!(attempts.get(), 4);
}

#[test]
fn a_source_that_stays_away_ends_the_transfer_as_interrupted_after_the_stall_limit() {
    let started = Instant::now();
    let peers = SourcePeers {
        candidates: vec![candidates().remove(1)],
        deadline: started + Duration::from_secs(600),
        stall: Duration::from_millis(600),
        stopping: Box::new(|| false),
        fetch: |_: &Url, _: &SorafsAssignedSourceRequestV1, until: Instant| {
            assert!(until <= started + Duration::from_secs(60));
            Err(unavailable())
        },
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
    let error = reader.read(&mut [0; 6]).unwrap_err();
    assert_eq!(error.kind(), SOURCE_INTERRUPTED_V1);
    assert!(started.elapsed() < Duration::from_secs(30));

    // A source that only sends other bytes is a payload failure, not an outage.
    let peers = SourcePeers {
        candidates: vec![candidates().remove(1)],
        deadline: Instant::now() + Duration::from_secs(30),
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, _: &SorafsAssignedSourceRequestV1, _: Instant| Ok(chunk(0, b"bad")),
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
    let error = reader.read(&mut [0; 6]).unwrap_err();
    assert_ne!(error.kind(), SOURCE_INTERRUPTED_V1);
}

#[test]
fn a_transfer_that_uses_up_its_own_time_is_charged() {
    let started = Instant::now();
    let budget = Duration::from_secs(5);
    let peers = SourcePeers {
        candidates: vec![candidates().remove(1)],
        deadline: started + budget,
        // The source may stay away for longer than the whole transfer may take.
        stall: Duration::from_secs(30),
        stopping: Box::new(|| false),
        fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| {
            if wire.chunk_index == Some(0) {
                Ok(chunk(0, b"abc"))
            } else {
                Err(unavailable())
            }
        },
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
    let mut bytes = [0; 3];
    reader.read_exact(&mut bytes).unwrap();
    let error = reader.read(&mut bytes).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() <= budget + Duration::from_secs(5));
}

#[test]
fn sources_that_offer_the_payload_and_refuse_its_chunks_are_charged() {
    for one_is_away in [false, true] {
        let asked = Cell::new(0);
        let peers = SourcePeers {
            candidates: candidates(),
            deadline: Instant::now() + Duration::from_secs(600),
            stall: Duration::from_secs(5),
            stopping: Box::new(|| false),
            fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| {
                asked.set(asked.get() + 1);
                if one_is_away && wire.source_provider == [5; 32] {
                    Err(unavailable())
                } else {
                    Err(rejected())
                }
            },
        };
        let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
        let error = reader.read(&mut [0; 6]).unwrap_err();
        // While one source is away, nothing is known about its chunks.
        assert_eq!(error.kind() == SOURCE_INTERRUPTED_V1, one_is_away);
        assert_eq!(asked.get() == 3, !one_is_away);
    }
}

#[test]
fn a_stopping_node_ends_a_waiting_transfer_without_a_charge() {
    let stop = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&stop);
    let started = Instant::now();
    let peers = SourcePeers {
        candidates: vec![candidates().remove(1)],
        deadline: started + Duration::from_secs(600),
        stall: Duration::from_secs(600),
        stopping: Box::new(move || observed.load(Ordering::Acquire)),
        fetch: |_: &Url, _: &SorafsAssignedSourceRequestV1, _: Instant| {
            stop.store(true, Ordering::Release);
            Err(unavailable())
        },
    };
    let mut reader = AssignedChunkReaderV1::new(peers, request(), header(), |_, _| Ok(()));
    let error = reader.read(&mut [0; 6]).unwrap_err();
    assert_eq!(error.kind(), SOURCE_INTERRUPTED_V1);
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn a_slow_source_gives_way_to_a_faster_one_but_not_to_a_failing_one() {
    for (other_works, expected) in [
        (true, vec![(4, 0), (5, 1), (5, 2)]),
        (false, vec![(4, 0), (5, 1), (4, 1), (4, 2)]),
    ] {
        let mut header = header();
        header.chunks.push(PublisherSourceChunkV1 {
            offset: 6,
            length: 3,
            digest: *blake3::hash(b"ghi").as_bytes(),
        });
        let calls = RefCell::new(Vec::new());
        let peers = SourcePeers {
            candidates: candidates().split_off(1),
            deadline: Instant::now() + Duration::from_secs(600),
            stall: Duration::from_secs(600),
            stopping: Box::new(|| false),
            fetch: |_: &Url, wire: &SorafsAssignedSourceRequestV1, _: Instant| {
                let (id, index) = (wire.source_provider[0], wire.chunk_index.unwrap());
                calls.borrow_mut().push((id, index));
                if id == 4 {
                    std::thread::sleep(SOURCE_PACE_TOLERANCE_V1 + Duration::from_millis(100));
                } else if !other_works {
                    return Err(rejected());
                }
                Ok(chunk(index, [b"abc", b"def", b"ghi"][index as usize]))
            },
        };
        let mut reader = AssignedChunkReaderV1::new(peers, request(), header, |_, _| Ok(()));
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"abcdefghi");
        assert_eq!(*calls.borrow(), expected);
    }
}
