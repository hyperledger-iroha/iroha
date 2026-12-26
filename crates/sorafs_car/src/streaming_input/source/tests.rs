//! Streaming source planning, equality with the eager planner, bounds and change detection.

use super::*;
use crate::{CarStreamingWriter, CarWriter};

fn bytes(length: usize) -> Vec<u8> {
    // A multiplicative generator gives content-defined boundaries a non-periodic input.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..length)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 56) as u8
        })
        .collect()
}

fn refused(path: &Path) -> io::Error {
    match SourceCarInput::open(path, ChunkProfile::DEFAULT) {
        Ok(_) => panic!("source must be refused"),
        Err(error) => error,
    }
}

fn assert_same_archive(source: &mut SourceCarInput, eager: &CarBuildPlan, payload: &[u8]) {
    assert_eq!(&source.plan, eager);
    let mut expected = Vec::new();
    CarWriter::new(eager, payload)
        .unwrap()
        .write_to(&mut expected)
        .unwrap();
    let mut actual = Vec::new();
    CarStreamingWriter::new(&source.plan)
        .write_from_reader(&mut source.payload, &mut actual)
        .unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn directory_plan_and_archive_match_the_eager_planner() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir(directory.path().join("nested")).unwrap();
    fs::create_dir(directory.path().join("no-files")).unwrap();
    fs::write(directory.path().join("empty"), []).unwrap();
    fs::write(directory.path().join("index.html"), b"<h1>index</h1>").unwrap();
    // Files sort by path component: joined with '/', this name would precede "nested/file".
    fs::write(directory.path().join("nested-sibling"), bytes(9)).unwrap();
    fs::write(directory.path().join("nested/file"), bytes(900_123)).unwrap();
    let (eager, payload) = CarBuildPlan::from_directory(directory.path()).unwrap();
    let mut source = SourceCarInput::open(directory.path(), ChunkProfile::DEFAULT).unwrap();
    assert!(source.is_directory);
    assert_same_archive(&mut source, &eager, &payload);
    assert_eq!(source.file_digests.len(), eager.files.len());
    let mut offset = 0;
    for (file, digest) in eager.files.iter().zip(&source.file_digests) {
        let end = offset + usize::try_from(file.size).unwrap();
        assert_eq!(digest, blake3::hash(&payload[offset..end]).as_bytes());
        offset = end;
    }
    assert_eq!(offset, payload.len());

    source.payload.rewind().unwrap();
    let mut actual = Vec::new();
    source.payload.read_to_end(&mut actual).unwrap();
    assert_eq!(actual, payload);
    assert_eq!(
        source.payload.seek(SeekFrom::End(-4)).unwrap(),
        payload.len() as u64 - 4
    );
    let mut tail = [0; 4];
    source.payload.read_exact(&mut tail).unwrap();
    assert_eq!(tail, payload[payload.len() - 4..]);
    assert!(source.payload.seek(SeekFrom::End(1)).is_err());
    assert!(source.payload.seek(SeekFrom::Start(u64::MAX)).is_err());
    source.payload.rewind().unwrap();
    assert_eq!(source.payload.seek(SeekFrom::Current(3)).unwrap(), 3);
    assert!(source.payload.seek(SeekFrom::Current(-4)).is_err());
    assert_eq!(source.payload.stream_position().unwrap(), 3);
}

#[test]
fn directory_of_empty_files_matches_the_eager_planner() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("empty"), []).unwrap();
    let (eager, _) = CarBuildPlan::from_directory(directory.path()).unwrap();
    let source = SourceCarInput::open(directory.path(), ChunkProfile::DEFAULT).unwrap();
    assert_eq!(source.plan, eager);
    assert_eq!(source.file_digests, vec![*blake3::hash(&[]).as_bytes()]);
}

#[test]
fn file_plans_match_the_eager_planner_across_read_buffers() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload.bin");
    for length in [
        1,
        READ_BUFFER_BYTES - 1,
        READ_BUFFER_BYTES,
        READ_BUFFER_BYTES + 1,
        ChunkProfile::DEFAULT.max_size,
        ChunkProfile::DEFAULT.max_size + 1,
        1_700_003,
    ] {
        for payload in [bytes(length), vec![0; length]] {
            fs::write(&path, &payload).unwrap();
            let eager = CarBuildPlan::single_file(&payload).unwrap();
            let mut source = SourceCarInput::open(&path, ChunkProfile::DEFAULT).unwrap();
            assert!(!source.is_directory);
            assert_eq!(
                source.file_digests,
                vec![*blake3::hash(&payload).as_bytes()],
                "{length} bytes"
            );
            assert_same_archive(&mut source, &eager, &payload);
        }
    }
}

#[cfg(unix)]
#[test]
fn changed_files_are_refused() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload.bin");
    let payload = bytes(200_000);
    fs::write(&path, &payload).unwrap();
    let mut source = SourceCarInput::open(&path, ChunkProfile::DEFAULT).unwrap();
    source.payload.revalidate().unwrap();
    fs::write(&path, &payload[..payload.len() - 1]).unwrap();
    assert!(source.payload.revalidate().is_err());
    assert!(source.payload.read_exact(&mut [0; 1]).is_err());

    let site = directory.path().join("site");
    fs::create_dir(&site).unwrap();
    fs::write(site.join("empty"), []).unwrap();
    fs::write(site.join("index.html"), b"index").unwrap();
    let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
    source.payload.revalidate().unwrap();
    fs::write(site.join("empty"), "no longer empty").unwrap();
    assert!(source.payload.revalidate().is_err());
}

#[test]
fn relative_components_resolve_before_acquisition() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir(directory.path().join("other")).unwrap();
    fs::create_dir(directory.path().join("site")).unwrap();
    fs::write(directory.path().join("site/index.html"), b"index").unwrap();
    let path = directory.path().join("other").join("..").join("site");
    let source = SourceCarInput::open(&path, ChunkProfile::DEFAULT).unwrap();
    assert_eq!(source.plan.files.len(), 1);
    let path = path.join("..").join("site").join("index.html");
    let source = SourceCarInput::open(&path, ChunkProfile::DEFAULT).unwrap();
    assert_eq!(source.plan.content_length, 5);
}

#[test]
fn empty_absent_and_oversized_sources_are_refused_before_reading() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(
        refused(&directory.path().join("absent")).kind(),
        io::ErrorKind::NotFound
    );
    assert!(
        refused(directory.path())
            .to_string()
            .contains("contains no files")
    );
    let path = directory.path().join("payload.bin");
    fs::write(&path, []).unwrap();
    assert!(refused(&path).to_string().contains("nonempty"));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(MAX_STREAMING_INPUT_BYTES + 1)
        .unwrap();
    assert!(refused(&path).to_string().contains("at most 4 GiB"));
    assert!(
        refused(directory.path())
            .to_string()
            .contains("exceeds the 4 GiB limit")
    );
}

#[test]
fn inventory_refuses_entry_overflow_before_retaining_files() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("payload"), b"not retained").unwrap();
    for entries in [CAR_DIRECTORY_MAX_ENTRIES, usize::MAX] {
        let mut inventory = Inventory {
            entries,
            ..Inventory::default()
        };
        let error = inventory
            .scan(
                &ReaderDirectory::open(directory.path()).unwrap(),
                &mut Vec::new(),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("too many entries"));
        assert!(inventory.files.is_empty());
        assert!(inventory.directories.is_empty());
        assert_eq!(inventory.length, 0);
    }
}

#[test]
fn inventory_refuses_nonportable_names() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir(directory.path().join("site")).unwrap();
    // A reserved device name is an ordinary file name on Unix and stays refused there.
    if fs::write(directory.path().join("site/aux.txt"), b"reserved").is_ok() {
        assert_eq!(
            refused(&directory.path().join("site")).kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[cfg(unix)]
#[test]
fn links_and_added_files_are_refused() {
    use std::{
        os::unix::fs::symlink,
        time::{Duration, UNIX_EPOCH},
    };
    let directory = tempfile::tempdir().unwrap();
    let site = directory.path().join("site");
    fs::create_dir(&site).unwrap();
    fs::write(site.join("source"), "bytes").unwrap();
    symlink(&site, directory.path().join("linked-site")).unwrap();
    assert_eq!(
        refused(&directory.path().join("linked-site")).kind(),
        io::ErrorKind::InvalidData
    );
    symlink("source", site.join("link")).unwrap();
    assert!(
        refused(&site)
            .to_string()
            .contains("only regular files and directories")
    );
    fs::remove_file(site.join("link")).unwrap();
    fs::hard_link(site.join("source"), site.join("link")).unwrap();
    refused(&site);
    fs::remove_file(site.join("link")).unwrap();
    // A past modification time keeps the change visible on coarse filesystem clocks.
    fs::File::open(&site)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1))
        .unwrap();
    let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
    fs::write(site.join("new"), "new").unwrap();
    assert!(source.payload.revalidate().is_err());
    let mut bytes = Vec::new();
    assert!(source.payload.read_to_end(&mut bytes).is_err());
}

#[test]
#[ignore = "release qualification: streams more than the eager 512 MiB bound"]
fn planning_crosses_the_eager_directory_bound() {
    let directory = tempfile::tempdir().unwrap();
    let size = 513 * 1024 * 1024;
    fs::File::create(directory.path().join("large"))
        .unwrap()
        .set_len(size)
        .unwrap();
    assert!(CarBuildPlan::from_directory(directory.path()).is_err());
    let mut source = SourceCarInput::open(directory.path(), ChunkProfile::DEFAULT).unwrap();
    assert_eq!(source.plan.content_length, size);
    let stats = CarStreamingWriter::new(&source.plan)
        .write_from_reader(&mut source.payload, io::sink())
        .unwrap();
    assert!(stats.car_size > size);
}

fn payload_file(path: &[&str], size: u64) -> FilePlan {
    FilePlan {
        path: path.iter().map(|part| (*part).to_owned()).collect(),
        size,
        first_chunk: usize::MAX,
        chunk_count: usize::MAX,
    }
}

#[test]
fn payload_reader_derives_file_ranges_and_matches_eager_plans() {
    let body = bytes(READ_BUFFER_BYTES + 117);
    let raw = CarBuildPlan::single_file(&body).unwrap();
    let files = vec![payload_file(&[], body.len() as u64)];
    let streamed =
        CarBuildPlan::from_payload_reader(ChunkProfile::DEFAULT, files, &mut body.as_slice())
            .unwrap();
    assert_eq!(streamed, raw);

    let (eager, payload) = CarBuildPlan::from_files(vec![
        crate::FileEntry {
            path: vec!["a".into()],
            data: vec![123],
        },
        crate::FileEntry {
            path: vec!["empty".into()],
            data: vec![],
        },
        crate::FileEntry {
            path: vec!["z".into()],
            data: body,
        },
    ])
    .unwrap();
    let files = vec![
        payload_file(&["a"], 1),
        payload_file(&["empty"], 0),
        payload_file(&["z"], eager.files[2].size),
    ];
    let streamed =
        CarBuildPlan::from_payload_reader(ChunkProfile::DEFAULT, files, &mut payload.as_slice())
            .unwrap();
    assert_eq!(streamed, eager);

    let empty = CarBuildPlan::from_payload_reader(
        ChunkProfile::DEFAULT,
        vec![payload_file(&["empty"], 0)],
        &mut io::empty(),
    )
    .unwrap();
    assert_eq!(empty.content_length, 0);
    assert_eq!(empty.payload_digest, blake3::hash(&[]));
    assert_eq!(empty.files[0].first_chunk, 0);
    assert_eq!(empty.files[0].chunk_count, 0);
    assert!(empty.chunks.is_empty());
}

#[test]
fn payload_reader_checks_profile_paths_and_bounds_before_reading() {
    let normal = ChunkProfile::DEFAULT;
    for (profile, files) in [
        (
            ChunkProfile {
                min_size: 0,
                ..normal
            },
            vec![payload_file(&[], 1)],
        ),
        (
            ChunkProfile {
                max_size: crate::CHUNK_STORE_MAX_CHUNK_BYTES as usize + 1,
                ..normal
            },
            vec![payload_file(&[], 1)],
        ),
        (normal, vec![]),
        (normal, vec![payload_file(&[], u64::MAX)]),
        (
            normal,
            vec![
                payload_file(&["a"], MAX_STREAMING_INPUT_BYTES),
                payload_file(&["b"], 1),
            ],
        ),
        (
            ChunkProfile {
                min_size: 1,
                ..normal
            },
            vec![payload_file(&[], CAR_PLAN_MAX_CHUNKS as u64 + 1)],
        ),
        (normal, vec![payload_file(&[".."], 1)]),
        (normal, vec![payload_file(&[], 1), payload_file(&["b"], 1)]),
        (
            normal,
            vec![payload_file(&["b"], 1), payload_file(&["a"], 1)],
        ),
        (
            normal,
            vec![payload_file(&["a"], 1), payload_file(&["a"], 1)],
        ),
        (
            normal,
            vec![payload_file(&["a"], 1), payload_file(&["a", "b"], 1)],
        ),
    ] {
        let mut reader = io::Cursor::new([5; 8]);
        assert_eq!(
            CarBuildPlan::from_payload_reader(profile, files, &mut reader)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(reader.position(), 0);
    }
}

#[test]
fn payload_reader_checks_exact_eof_and_consumes_at_most_one_trailing_byte() {
    for (declared, kind, consumed) in [
        (2, io::ErrorKind::InvalidData, 3),
        (0, io::ErrorKind::InvalidData, 1),
        (9, io::ErrorKind::UnexpectedEof, 8),
    ] {
        let mut reader = io::Cursor::new([4; 8]);
        let error = CarBuildPlan::from_payload_reader(
            ChunkProfile::DEFAULT,
            vec![payload_file(&[], declared)],
            &mut reader,
        )
        .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(reader.position(), consumed);
    }
}
