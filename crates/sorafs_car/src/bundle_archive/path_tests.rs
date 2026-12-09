use super::*;

#[test]
fn writer_checks_entry_budget_before_processing_paths() {
    let files = vec![
        BundleArchiveFile::new("invalid path", 0o644, b"");
        BUNDLE_ARCHIVE_PROTOCOL_MAX_ENTRIES as usize + 1
    ];
    let mut output = Vec::new();
    let error = write_gzip_ustar(&mut output, &files).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("entry ceiling"));
    assert!(output.is_empty());
}

#[test]
fn reader_rejects_directory_spelling_aliases_before_visiting_the_entry() {
    for (first, first_kind, last, last_kind) in [
        ("App/bin/main", TestKind::File, "app/config", TestKind::File),
        ("App", TestKind::Directory, "app/main", TestKind::File),
        ("App/lib", TestKind::Directory, "app/main", TestKind::File),
        ("App/main", TestKind::File, "app", TestKind::Directory),
        (
            "App/Lib/main",
            TestKind::File,
            "App/lib/util",
            TestKind::File,
        ),
    ] {
        let entries = [
            TestEntry {
                path: first,
                kind: first_kind,
                data: b"x",
            },
            TestEntry {
                path: last,
                kind: last_kind,
                data: b"y",
            },
        ];
        let archive = gzip(&tar(&entries));
        let mut visited = Vec::new();
        let error = visit_gzip_ustar(&archive[..], limits(), |entry, payload| {
            visited.push(entry.path().to_owned());
            io::copy(payload, &mut io::sink())?;
            Ok(())
        })
        .unwrap_err();
        assert!(
            error.to_string().contains("case-fold"),
            "{first}, {last}: {error}"
        );
        assert_eq!(visited, [first], "{first}, {last}");
    }
}

#[test]
fn writer_rejects_nonadjacent_directory_alias_without_emitting_bytes() {
    // In raw USTAR order, unrelated paths separate the two uses of the directory.
    let files = [
        BundleArchiveFile::new("pkg/lib/z", 0o644, b"z"),
        BundleArchiveFile::new("pkg/Lib/a", 0o644, b"a"),
        BundleArchiveFile::new("pkg/Separate", 0o644, b"s"),
    ];
    let mut output = Vec::new();
    let error = write_gzip_ustar(&mut output, &files).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("case-fold"), "{error}");
    assert!(output.is_empty());
}

#[test]
fn reader_accepts_consistent_explicit_and_implicit_directories() {
    let entries = [
        ("App", TestKind::Directory),
        ("App-tools/main", TestKind::File),
        ("App/Lib", TestKind::Directory),
        ("App/Lib/bin/a", TestKind::File),
        ("App/Lib/bin/b", TestKind::File),
        ("App/Lib/bin2", TestKind::File),
        ("App/bin/main", TestKind::File),
        ("appdata/Lib", TestKind::File),
    ]
    .map(|(path, kind)| TestEntry {
        path,
        kind,
        data: b"x",
    });
    let (summary, visited) = visit_all(&gzip(&tar(&entries)), limits()).unwrap();
    assert_eq!(summary.file_count(), 6);
    assert_eq!(
        visited
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        entries.map(|entry| entry.path)
    );
}

/// Compare two file paths directly, independently of insertion or collation order.
fn compatible_file_paths(left: &str, right: &str) -> bool {
    for (a, b) in left.split('/').zip(right.split('/')) {
        if !a.eq_ignore_ascii_case(b) {
            return true;
        }
        if a != b {
            return false;
        }
    }
    // Equal files and a file that would have to be the other's directory both conflict.
    false
}

#[test]
fn reader_and_writer_agree_with_all_pairs_path_oracle() {
    // Cover both raw and component order, mixed-case prefixes, file ancestors, duplicate
    // leaves, and names that share a byte prefix without sharing a directory component.
    let mut names = [
        "A", "A-b/c", "A.b/c", "A/B", "A/B/c", "A/b/d", "A_/b", "a", "a/b/e", "a/ba", "aa/b",
        "b/B/c", "b/b/d",
    ];
    names.sort_unstable();
    for (i, &left) in names.iter().enumerate() {
        for (j, &middle) in names.iter().enumerate().skip(i) {
            for &right in &names[j..] {
                let paths = [left, middle, right];
                let expected = compatible_file_paths(left, middle)
                    && compatible_file_paths(left, right)
                    && compatible_file_paths(middle, right);
                let files = paths.map(|path| BundleArchiveFile::new(path, 0o644, b"x"));
                assert_eq!(
                    write_gzip_ustar(Vec::new(), &files).is_ok(),
                    expected,
                    "writer {paths:?}"
                );
                let entries = paths.map(|path| TestEntry {
                    path,
                    kind: TestKind::File,
                    data: b"x",
                });
                assert_eq!(
                    visit_all(&gzip(&tar(&entries)), limits()).is_ok(),
                    expected,
                    "reader {paths:?}"
                );
            }
        }
    }
}
