//! Distinguish verified slice capacity refusals from unverified stream declarations.
use norito::{self, Error, core};
#[cfg(target_pointer_width = "32")]
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(target_pointer_width = "32")]
use std::sync::Mutex;
use std::{
    collections::{BTreeMap, HashMap},
    io::Cursor,
};
#[cfg(target_pointer_width = "32")]
fn with_limit<R>(limit: u64, f: impl FnOnce() -> R) -> R {
    static LIMIT_GUARD: Mutex<()> = Mutex::new(());
    let _lock = LIMIT_GUARD.lock().expect("limit mutex poisoned");
    let previous = core::max_archive_len();
    core::set_max_archive_len(limit);
    let outcome = catch_unwind(AssertUnwindSafe(f));
    core::set_max_archive_len(previous);
    match outcome {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
fn mutate_header_len(bytes: &[u8], new_len: u64) -> Vec<u8> {
    const LEN_OFFSET: usize = 4 + 1 + 1 + 16 + 1;
    let mut mutated = bytes.to_vec();
    mutated[LEN_OFFSET..LEN_OFFSET + 8].copy_from_slice(&new_len.to_le_bytes());
    mutated
}
#[test]
fn rejects_payloads_exceeding_configured_limit() {
    let payload = vec![1u8, 2, 3, 4, 5];
    let bytes = core::to_bytes(&payload).expect("serialize");
    let limit = core::max_archive_len();
    let inflated = mutate_header_len(&bytes, limit + 1);
    let err = match core::from_compressed_bytes::<Vec<u8>>(&inflated) {
        Ok(_) => panic!("from_compressed_bytes accepted oversize payload"),
        Err(err) => err,
    };
    assert!(matches!(err, Error::LengthMismatch));
    let err = match norito::deserialize_stream::<_, Vec<u8>>(Cursor::new(&inflated)) {
        Ok(_) => panic!("deserialize_stream accepted oversize payload"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == limit + 1 && lim == limit
    ));
}
#[test]
fn streaming_sequences_reject_oversize_payloads() {
    let payload = vec![1u32, 2, 3];
    let bytes = norito::to_bytes(&payload).expect("serialize");
    let limit = core::max_archive_len();
    let inflated = mutate_header_len(&bytes, limit + 1);
    let err = norito::stream_vec_collect_from_reader::<_, u32>(Cursor::new(&inflated))
        .expect_err("stream vec must reject oversize payload");
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == limit + 1 && lim == limit
    ));
    let err = match norito::stream_seq_iter::<_, u32>(Cursor::new(inflated)) {
        Ok(_) => panic!("stream seq iter accepted oversize payload"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == limit + 1 && lim == limit
    ));
}
#[test]
fn streaming_maps_reject_oversize_payloads() {
    let limit = core::max_archive_len();
    let mut map = HashMap::new();
    map.insert("k".to_string(), 7u32);
    let bytes = norito::to_bytes(&map).expect("serialize hashmap");
    let inflated = mutate_header_len(&bytes, limit + 1);
    let err = norito::stream_hashmap_collect_from_reader::<_, String, u32>(Cursor::new(&inflated))
        .expect_err("stream hashmap must reject oversize payload");
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == limit + 1 && lim == limit
    ));
    let err = match norito::StreamMapIter::<String, u32>::new_hash(Cursor::new(inflated)) {
        Ok(_) => panic!("stream map iter accepted oversize payload"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == limit + 1 && lim == limit
    ));
    let mut btree = BTreeMap::new();
    btree.insert("k".to_string(), 9u32);
    let bytes = norito::to_bytes(&btree).expect("serialize btreemap");
    let inflated = mutate_header_len(&bytes, limit + 1);
    let err = norito::stream_btreemap_collect_from_reader::<_, String, u32>(Cursor::new(&inflated))
        .expect_err("stream btreemap must reject oversize payload");
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == limit + 1 && lim == limit
    ));
}
#[test]
fn streaming_sequence_counts_respect_archive_limit() {
    let limit = core::max_archive_len();
    let oversized = limit + 1;
    let mut payload = Vec::new();
    payload.extend_from_slice(&oversized.to_le_bytes());
    let framed =
        core::frame_bare_with_header_flags::<Vec<u32>>(&payload, 0).expect("frame payload");
    let err = norito::stream_vec_collect_from_reader::<_, u32>(Cursor::new(&framed))
        .expect_err("stream vec must reject oversize count");
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == oversized && lim == limit
    ));
}
#[test]
fn streaming_map_entry_lengths_respect_archive_limit() {
    let limit = core::max_archive_len();
    let oversized = limit + 1;
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u64.to_le_bytes());
    payload.extend_from_slice(&oversized.to_le_bytes());
    payload.extend_from_slice(&0u64.to_le_bytes());
    let framed = core::frame_bare_with_header_flags::<HashMap<String, u32>>(&payload, 0)
        .expect("frame payload");
    let err = norito::stream_hashmap_collect_from_reader::<_, String, u32>(Cursor::new(&framed))
        .expect_err("stream hashmap must reject oversize key length");
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == oversized && lim == limit
    ));
    let framed = core::frame_bare_with_header_flags::<BTreeMap<String, u32>>(&payload, 0)
        .expect("frame payload");
    let err = norito::stream_btreemap_collect_from_reader::<_, String, u32>(Cursor::new(&framed))
        .expect_err("stream btreemap must reject oversize key length");
    assert!(matches!(
        err,
        Error::ArchiveLengthExceeded {
            length,
            limit: lim
        } if length == oversized && lim == limit
    ));
}
#[cfg(target_pointer_width = "32")]
#[test]
fn rejects_lengths_overflowing_usize_on_32bit() {
    with_limit(u64::MAX, || {
        let payload = vec![0u8; 1];
        let bytes = core::to_bytes(&payload).expect("serialize");
        let pointer_cap = usize::MAX as u64;
        let oversized = mutate_header_len(&bytes, pointer_cap + 1);
        let err = match core::from_compressed_bytes::<Vec<u8>>(&oversized) {
            Ok(_) => panic!("from_compressed_bytes accepted overflow length"),
            Err(err) => err,
        };
        assert!(matches!(err, Error::LengthMismatch));
    });
}

/// Run both ceilings in an isolated harness because this setting is process-wide.
#[test]
fn verified_slice_ceiling_follows_every_frame_check() {
    const CHILD: &str = "NORITO_VERIFIED_SLICE_CEILING_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("verified_slice_ceiling_follows_every_frame_check")
            .arg("--test-threads=1")
            .arg("--nocapture")
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let value = vec![7_u8; 128];
    let frame = norito::encode_canonical(&value).unwrap();
    let header = core::Header::read(frame.as_slice()).unwrap();
    let fixed = core::FixedFrameLayout::<Vec<u8>>::new(
        usize::try_from(header.length).unwrap(),
        header.layout_code(),
    )
    .unwrap();
    let narrow = header.length - 1;
    let wide = header.length + 1;
    let short = &frame[..frame.len() - 1];
    let mut corrupt = frame.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let decode = |bytes: &[u8]| {
        [
            fixed.payload(bytes).map(drop),
            core::from_bytes::<Vec<u8>>(bytes).map(drop),
            core::from_compressed_bytes::<Vec<u8>>(bytes).map(drop),
            core::from_bytes_view(bytes).map(drop),
            norito::decode_from_bytes::<Vec<u8>>(bytes).map(drop),
            norito::decode_canonical::<Vec<u8>>(bytes).map(drop),
            norito::canonical_frame_payload::<Vec<u8>>(bytes, header.layout_code()).map(drop),
        ]
    };
    for limit in [narrow, wide] {
        core::set_max_archive_len(limit);
        for result in decode(short) {
            assert!(matches!(result, Err(Error::LengthMismatch)), "{result:?}");
        }
        for result in decode(&corrupt) {
            assert!(matches!(result, Err(Error::ChecksumMismatch)), "{result:?}");
        }
        for result in decode(&frame) {
            if limit == narrow {
                let error = result.unwrap_err();
                assert!(
                    matches!(error, Error::ConfiguredArchiveLimit(_)),
                    "{error:?}"
                );
                assert!(core::decode_error_matches_active_limits(&error));
                let json = norito::json::Error::from_decode_resource(error);
                let observed =
                    core::classify_decode_attempt(|| Err::<(), _>(json.into_core_error()))
                        .unwrap_err();
                assert_eq!(
                    observed.kind(),
                    core::DecodeAttemptErrorKind::EnclosingLimit
                );
                assert!(observed.refused_by_enclosing_layer());
                let original = observed.local_refusal().unwrap();
                assert_eq!(
                    original.kind(),
                    core::DecodeLocalRefusalKind::EnclosingLimit
                );
                assert_eq!(original.allocation_bytes(), None);
                assert_eq!(observed.into_local_refusal().unwrap(), original);
                assert!(matches!(
                    original.into_error(),
                    Error::ConfiguredArchiveLimit(_)
                ));
            } else {
                result.unwrap();
            }
        }
        let explicit = norito::canonical_frame_payload_with_archive_limit::<Vec<u8>>(
            &frame,
            header.layout_code(),
            narrow,
        )
        .unwrap_err();
        assert!(matches!(explicit, Error::ArchiveLengthExceeded { .. }));
        assert!(!core::decode_error_matches_active_limits(&explicit));
    }
    core::set_max_archive_len(narrow);
    let stream = norito::deserialize_stream::<_, Vec<u8>>(frame.as_slice()).unwrap_err();
    assert!(matches!(stream, Error::ArchiveLengthExceeded { .. }));
    assert!(!core::decode_error_matches_active_limits(&stream));

    #[cfg(feature = "compression")]
    {
        core::set_max_archive_len(0);
        let stored = norito::to_storage_bytes(&value).unwrap();
        let storage_header = core::Header::read(stored.as_slice()).unwrap();
        assert_eq!(storage_header.compression, core::Compression::Zstd);
        let mut checksum = stored.clone();
        checksum[core::Header::SIZE - 9] ^= 1;
        let mut suffix = stored.clone();
        suffix.push(0);
        let excessive = mutate_header_len(&stored, 1 << 20);
        let short_expansion = mutate_header_len(&stored, storage_header.length + 1);
        let compressed = |bytes: &[u8]| {
            [
                core::from_compressed_bytes::<Vec<u8>>(bytes).map(drop),
                norito::decode_from_bytes::<Vec<u8>>(bytes).map(drop),
                norito::decode_storage_bytes_bounded::<Vec<u8>>(bytes, 2 << 20, 1 << 20).map(drop),
            ]
        };
        for limit in [storage_header.length - 1, 2 << 20] {
            core::set_max_archive_len(limit);
            for result in compressed(&excessive) {
                assert!(
                    matches!(result, Err(Error::TotalAllocationExceeded { .. })),
                    "{result:?}"
                );
            }
            for result in compressed(&short_expansion)
                .into_iter()
                .chain(compressed(&suffix))
            {
                assert!(matches!(result, Err(Error::LengthMismatch)), "{result:?}");
            }
            for result in compressed(&checksum) {
                assert!(matches!(result, Err(Error::ChecksumMismatch)), "{result:?}");
            }
            for result in compressed(&stored) {
                if limit < storage_header.length {
                    assert!(
                        matches!(result, Err(Error::ConfiguredArchiveLimit(_))),
                        "{result:?}"
                    );
                } else {
                    result.unwrap();
                }
            }
        }
    }
}
