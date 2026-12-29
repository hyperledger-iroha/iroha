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

/// Three files of which `b` is read in several parts, with an empty file between the others.
#[cfg(unix)]
fn multi_read_site(site: &Path) -> Vec<u8> {
    fs::create_dir_all(site.join("nested")).unwrap();
    let files = [bytes(1_000), bytes(300_000), Vec::new(), bytes(2_000)];
    for (name, content) in ["a", "nested/b", "nested/c", "z"].iter().zip(&files) {
        fs::write(site.join(name), content).unwrap();
    }
    files.concat()
}

#[cfg(unix)]
#[test]
fn a_file_changed_between_reads_is_refused_by_the_next_read() {
    use std::os::unix::fs::PermissionsExt as _;
    type Change = fn(&Path);
    let changes: [(&str, Change); 7] = [
        ("rewritten in place", |file| {
            let mut content = fs::read(file).unwrap();
            // Only bytes that were already read change; the length does not.
            content[0] ^= 1;
            let mut target = fs::File::options().write(true).open(file).unwrap();
            io::Write::write_all(&mut target, &content).unwrap();
        }),
        ("grown", |file| {
            let mut target = fs::File::options().append(true).open(file).unwrap();
            io::Write::write_all(&mut target, b"!").unwrap();
        }),
        ("truncated", |file| {
            let target = fs::File::options().write(true).open(file).unwrap();
            target.set_len(299_999).unwrap();
        }),
        ("replaced by an equal file", |file| {
            let copy = file.with_extension("copy");
            fs::copy(file, &copy).unwrap();
            fs::rename(copy, file).unwrap();
        }),
        ("removed", |file| fs::remove_file(file).unwrap()),
        ("hard linked", |file| {
            fs::hard_link(file, file.with_extension("link")).unwrap();
        }),
        ("made writable by others", |file| {
            fs::set_permissions(file, fs::Permissions::from_mode(0o666)).unwrap();
        }),
    ];
    for (description, change) in changes {
        let directory = tempfile::tempdir().unwrap();
        let site = directory.path().join("site");
        let payload = multi_read_site(&site);
        let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
        // Stop inside `nested/b`, after a read that continued an earlier one.
        let mut observed = vec![0; 101_000];
        for part in observed.chunks_mut(20_200) {
            source.payload.read_exact(part).unwrap();
        }
        assert_eq!(observed, payload[..observed.len()], "{description}");
        change(&site.join("nested/b"));
        assert!(
            source.payload.read_exact(&mut [0; 16]).is_err(),
            "{description}"
        );
        // The refusal is not consumed by the read that reported it.
        assert!(
            source.payload.read_exact(&mut [0; 16]).is_err(),
            "{description}"
        );
        assert!(source.payload.revalidate().is_err(), "{description}");
    }
}

#[cfg(unix)]
#[test]
fn a_replaced_ancestor_is_refused_before_the_file_is_complete() {
    // The held file is unchanged and its replacement is equal, so only a path check can object.
    for read_from_start in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let site = directory.path().join("site");
        let payload = multi_read_site(&site);
        let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
        if read_from_start {
            source.payload.read_exact(&mut vec![0; 101_000]).unwrap();
        }
        fs::rename(&site, directory.path().join("moved")).unwrap();
        multi_read_site(&site);
        if !read_from_start {
            assert!(source.payload.read_exact(&mut [0; 1]).is_err());
            continue;
        }
        let mut position = 101_000;
        let refused = loop {
            let mut part = [0; 10_000];
            if source.payload.read_exact(&mut part).is_err() {
                break position;
            }
            // Bytes returned before the refusal are the admitted original's.
            assert_eq!(part, payload[position..position + part.len()]);
            position += part.len();
        };
        // `nested/b` ends at 301,000: its last read must not succeed.
        assert!(refused < 301_000, "refused only at {refused}");
        assert!(source.payload.revalidate().is_err());
    }
}

#[cfg(unix)]
#[test]
fn a_seek_away_from_a_replaced_ancestor_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let site = directory.path().join("site");
    multi_read_site(&site);
    let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
    source.payload.read_exact(&mut vec![0; 101_000]).unwrap();
    fs::rename(site.join("nested"), directory.path().join("moved")).unwrap();
    // `a` itself is untouched; the check that `nested/b` still owes refuses.
    source.payload.rewind().unwrap();
    assert!(source.payload.read_exact(&mut [0; 1]).is_err());
}

#[cfg(unix)]
#[test]
fn files_changed_before_or_after_their_turn_are_refused_by_the_pass() {
    for (changed, refused_at) in [("z", 301_000), ("nested/c", 303_000), ("a", 303_000)] {
        let directory = tempfile::tempdir().unwrap();
        let site = directory.path().join("site");
        multi_read_site(&site);
        let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
        source.payload.read_exact(&mut vec![0; 101_000]).unwrap();
        fs::write(site.join(changed), "changed").unwrap();
        source.payload.read_exact(&mut vec![0; 200_000]).unwrap();
        let rest = source.payload.read_exact(&mut [0; 2_000]);
        assert_eq!(rest.is_err(), refused_at == 301_000, "{changed}");
        // Reaching the end checks the complete inventory again.
        assert!(source.payload.read(&mut [0; 1]).is_err(), "{changed}");
    }
}

#[cfg(unix)]
#[test]
fn path_checks_do_not_grow_with_the_number_of_reads() {
    use iroha_fs::CustodyWorkV1;
    let directory = tempfile::tempdir().unwrap();
    let site = directory.path().join("site");
    let payload = multi_read_site(&site);
    let mut source = SourceCarInput::open(&site, ChunkProfile::DEFAULT).unwrap();
    let mut walks = Vec::new();
    for read_size in [303_000, 10_000, 100] {
        source.payload.rewind().unwrap();
        let before = CustodyWorkV1::current_thread();
        let mut observed = vec![0; payload.len()];
        for part in observed.chunks_mut(read_size) {
            source.payload.read_exact(part).unwrap();
        }
        assert_eq!(observed, payload);
        walks.push(CustodyWorkV1::current_thread().since(before).ancestry_walks);
    }
    assert!(walks[0] > 0);
    // A sequential pass pays for each file's path once, whatever its read size.
    assert_eq!(walks, vec![walks[0]; 3]);

    // Reads that do not follow one another keep their own complete checks.
    let before = CustodyWorkV1::current_thread();
    for offset in [200_000, 100_000, 150_000] {
        source.payload.seek(SeekFrom::Start(offset)).unwrap();
        let mut part = [0; 10];
        source.payload.read_exact(&mut part).unwrap();
        let offset = usize::try_from(offset).unwrap();
        assert_eq!(part, payload[offset..offset + 10]);
    }
    let scattered = CustodyWorkV1::current_thread().since(before);
    assert!(scattered.ancestry_walks >= 3 * 2);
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
