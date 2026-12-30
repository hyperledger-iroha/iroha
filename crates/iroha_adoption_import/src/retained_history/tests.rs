use super::*;

fn sample() -> String {
    let mut rows = std::str::from_utf8(HEADER).unwrap().to_owned();
    for (key, h, i, a, r) in [(1, 1, 0, 0, 0), (3, 2, 1, 0, 1), (5, 2, 0, 1, 0)] {
        rows.push_str(&format!(
            "{}\t{h}\t{i}\t{a}\t{r}\t{}\t{}\n",
            hex::encode([key; 32]),
            "aa".repeat(32),
            "bb".repeat(32)
        ));
    }
    rows
}

#[test]
fn complete_and_external_scopes_keep_rejections_and_separate_ballots() {
    let source = RetainedHistory::read(sample().as_bytes(), 2).unwrap();
    assert_eq!(source.through(), 2);
    assert_eq!(source.external_index().len(), 2);
    assert_eq!(source.receipts().len(), 3);
    assert_eq!(source.external_index()[1].entrypoint, [3; 32]);
    assert!(source.receipt(2, 0).unwrap().anonymous);
    assert!(source.receipt(2, 1).unwrap().rejected);
    assert_eq!(source.receipt(2, 2), None);
    // Independent big-endian reference calculations for this synthetic TSV.
    assert_eq!(
        source.commitments().map(hex::encode),
        [
            "db43cd60cc70af606902a8cbd5367d86afa3f211b9cb0a2d7d1ddd9f233f8d35",
            "ee60c8d32fc69c7a1a9d307633ec5d98a45266fc669765d4284085541f745472",
            "a0782649c48fcc349091ea983448c433ef1b4430e19cd5fd3e41109029e52848",
            "d5c32132e9678817e229edcfd85ac3088bd487926bc0104807c19d40424d56e4",
        ]
    );
}

#[test]
fn readback_requires_complete_independent_tables_and_exact_canonical_image() {
    let source = RetainedHistory::read(sample().as_bytes(), 2).unwrap();
    let bytes = source.to_bytes().unwrap();
    source.verify_readback(&bytes).unwrap();
    assert_eq!(RetainedHistory::from_bytes(&bytes).unwrap(), source);
    let mut raw = bytes.clone();
    raw.push(0);
    assert!(source.verify_readback(&raw).is_err());
    assert!(source.verify_readback(&bytes[..bytes.len() - 1]).is_err());
    let mut mismatch = source.image.clone();
    mismatch.external_index[1].entrypoint = [5; 32];
    assert_eq!(
        source.verify_readback(&norito::encode_canonical(&mismatch).unwrap()),
        Err(HistoryError::Index)
    );
    let mut target = source.receipts().to_vec();
    target[1].rejected = false;
    let independently_read =
        RetainedHistory::from_target(2, source.external_index().to_vec(), target).unwrap();
    assert_eq!(
        source.verify_readback(&independently_read.to_bytes().unwrap()),
        Err(HistoryError::Readback)
    );
    let same_rows = RetainedHistory::read(sample().as_bytes(), 3).unwrap();
    assert_eq!(same_rows.commitments(), source.commitments());
    assert_eq!(
        source.verify_readback(&same_rows.to_bytes().unwrap()),
        Err(HistoryError::Readback)
    );
}

#[test]
fn invalid_text_or_ambiguous_positions_cannot_reach_publication() {
    let text = sample();
    for bad in [
        text.replacen("entrypoint_hex", "key", 1),
        text.replacen("aa", "AA", 1),
        text.replacen("\t1\t0\t0", "\t01\t0\t0", 1),
        text.replacen("\t1\t0\t0", "\t0\t0\t0", 1),
        text.replacen("\t1\t0\t0", "\t1\t0\t1", 1),
        text.replacen("\t2\t1\t0", "\t2\t0\t0", 1),
        text.replacen("\t2\t1\t0", "\t2\t3\t0", 1),
        text.replacen("\t2\t1\t0", "\t2\t1\t2", 1),
        text.replace(&"03".repeat(32), &"01".repeat(32)),
        text.replace(&"03".repeat(32), &"07".repeat(32)),
        text.replace(&"03".repeat(32), &"02".repeat(32)),
        text.replace('\n', "\r\n"),
        text.trim_end().to_owned(),
        format!("{text}{}\n", "x".repeat(257)),
    ] {
        assert!(RetainedHistory::read(bad.as_bytes(), 2).is_err());
    }
    assert!(RetainedHistory::read(text.as_bytes(), 1).is_err());
    assert!(RetainedHistory::read(HEADER, 2).is_err());
}

#[test]
fn the_row_limit_is_exact() {
    let text = sample();
    let count = |maximum| read_rows(text.as_bytes(), maximum).map(|rows| rows.len());
    assert_eq!(count(4), Ok(3));
    assert_eq!(count(3), Ok(3));
    assert_eq!(count(2), Err(HistoryError::Limit));
}

// This is more than the earlier limit of 262,144 rows, and more than the 64 MiB of one codec frame.
#[test]
fn a_table_above_one_codec_frame_passes_in_every_form() {
    let rows = (0..500_000_u32)
        .map(|index| {
            let mut entrypoint = [1; 32];
            entrypoint[..4].copy_from_slice(&index.to_be_bytes());
            RetainedReceiptV1 {
                entrypoint,
                height: if index == 0 { 1 } else { 2 },
                position: index.saturating_sub(1),
                anonymous: false,
                rejected: index % 7 == 1,
                input_sha256: [2; 32],
                output_sha256: [3; 32],
            }
        })
        .collect();
    let source = RetainedHistory::from_rows(2, rows).unwrap();
    // No `assert_eq!` here: a failure must not print the table.
    let table = source.to_tsv().unwrap();
    assert!(RetainedHistory::read(table.as_slice(), 2).unwrap() == source);
    let mut image = source.to_bytes().unwrap();
    assert!(u64::try_from(image.len()).unwrap() > codec::max_archive_len());
    source.verify_readback(&image).unwrap();
    // The way around the frame limit still checks the header and its checksum.
    for at in [0, codec::Header::SIZE - 1, image.len() - 1] {
        image[at] ^= 1;
        assert!(source.verify_readback(&image).is_err());
        image[at] ^= 1;
    }
}

fn edges() -> [SumeragiFinalityProof; 3] {
    let fixtures: [&[u8]; 3] = [
        crate::archive_fixture::proof(1),
        crate::archive_fixture::proof(2),
        crate::archive_fixture::proof(3),
    ];
    fixtures.map(|bytes| {
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap()
    })
}

fn inventory(proofs: &[SumeragiFinalityProof; 3]) -> Inventory {
    let mut receipts = Vec::new();
    for edge in proofs {
        project(
            edge.height(),
            &edge.block_wire,
            |row| {
                receipts.push(row);
                Ok(())
            },
            |_| {},
        )
        .unwrap();
    }
    receipts.sort_by_key(|row| row.entrypoint);
    let external_index = receipts
        .iter()
        .map(|row| RetainedReplayEntryV1 {
            entrypoint: row.entrypoint,
            height: row.height,
        })
        .collect();
    Inventory {
        through: 3,
        external_index,
        receipts,
    }
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn retained_transaction_store_preserves_every_original_and_refuses_substitution() {
    use super::producer::{OriginalBuilder, ReplayOwnersV1};
    let proofs = edges();
    let data = inventory(&proofs);
    let source =
        RetainedHistory::from_target(data.through, data.external_index, data.receipts).unwrap();
    let mut builder = OriginalBuilder::default();
    for p in &proofs {
        builder.push(&source, p).unwrap();
    }
    let mut store = builder.finish(&source).unwrap();
    assert_eq!(store.readback(&source).unwrap(), source);
    let original = store.membership.clone();
    let mut membership: ReplayOwnersV1 = norito::decode_canonical_with_limits(
        &original,
        norito::canonical_decode_limits(original.len()),
    )
    .unwrap();
    membership.height -= 1;
    store.membership = norito::encode_canonical(&membership).unwrap();
    assert!(store.readback(&source).is_err());
    store.membership = original;
    let last = store.pages.pop().unwrap();
    assert!(store.readback(&source).is_err());
    store.pages.push(last.clone());
    store.pages.push(last.clone());
    assert!(store.readback(&source).is_err());
    store.pages.pop();
    let mut altered = last;
    *altered.last_mut().unwrap() ^= 1;
    *store.pages.last_mut().unwrap() = altered;
    assert!(store.readback(&source).is_err());
    let mut partial = OriginalBuilder::default();
    partial.push(&source, &proofs[0]).unwrap();
    assert!(partial.push(&source, &proofs[2]).is_err());
    assert!(partial.push(&source, &proofs[1]).is_err());
    assert!(partial.finish(&source).is_err());
}

#[test]
fn owner_split_includes_rejected_intents_and_excludes_anonymous_ballots() {
    let source = RetainedHistory::read(sample().as_bytes(), 2).unwrap();
    let owners = producer::ReplayOwnersV1::from_inventory(&source);
    assert_eq!(owners.blocks, BTreeMap::from([([1; 32], 1)]));
    assert_eq!(owners.latest_block, vec![[3; 32]]);
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn authentic_archive_reconstructs_original_genesis_and_certified_receipt_roots() {
    let proofs = edges();
    let image = inventory(&proofs);
    let source =
        RetainedHistory::from_target(image.through, image.external_index, image.receipts).unwrap();
    assert_eq!(source.receipts().len(), 13);
    // Independently computed on the published original H1-H3 proof fixtures.
    let roots = source.commitments();
    assert_eq!(
        hex::encode(roots[0]),
        "df30ed9d03a36e21d5265a776362467ef1f32ece5358c7f069491b73f558c4d0"
    );
    assert_eq!(
        hex::encode(roots[1]),
        "ae51933b0cb2d623fc156841d908d23be3f0c541ffdf5fac2637491e7d8e0c50"
    );
    assert_eq!(roots[..2], roots[2..]);
    let mut audit = source.audit(&proofs[0]).unwrap();
    audit.advance(&proofs[1]).unwrap();
    let prefix = audit.history().clone();
    audit.advance(&proofs[2]).unwrap();
    let (previous, anchor, consensus) = audit.finish_with_archive_parent().unwrap();
    assert_eq!(previous.height(), 2);
    assert_eq!(
        anchor.header().prev_block_hash(),
        Some(previous.block_hash())
    );
    assert_eq!(anchor.core_header().parent_hash.0, previous.core_hash());
    assert_eq!(anchor.core_header().parent_result.0, previous.result());
    assert_eq!(consensus.schedule().tip(), Some(anchor.height()));
    assert_eq!(consensus.next().unwrap().height, 4);
    assert_eq!(prefix.tip().0, 2);
    assert_eq!(anchor.height(), 3);
    assert_eq!(anchor.block_hash(), proofs[2].block_header.hash());
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn partial_invalid_and_invented_receipt_exports_never_complete_an_audit() {
    let proofs = edges();
    let image = inventory(&proofs);
    let check =
        |rows: Vec<_>| RetainedHistory::from_target(3, image.external_index.clone(), rows).unwrap();
    let source = check(image.receipts.clone());
    assert!(source.audit(&proofs[0]).unwrap().finish().is_err());
    let mut gap = source.audit(&proofs[0]).unwrap();
    assert!(gap.advance(&proofs[2]).is_err());
    assert!(gap.advance(&proofs[1]).is_err());
    assert!(gap.finish().is_err());

    let mut forged = image.receipts.clone();
    forged
        .iter_mut()
        .find(|row| row.height == 1)
        .unwrap()
        .input_sha256[0] ^= 1;
    assert!(check(forged).audit(&proofs[0]).is_err());
    let mut forged = image.receipts.clone();
    forged
        .iter_mut()
        .find(|row| row.height == 2)
        .unwrap()
        .rejected = true;
    let changed = check(forged);
    let mut audit = changed.audit(&proofs[0]).unwrap();
    assert_eq!(audit.advance(&proofs[1]), Err(HistoryError::Receipt));
    assert!(audit.finish().is_err());

    let mut missing = image;
    missing.receipts.retain(|row| row.height != 3);
    missing.external_index.retain(|row| row.height != 3);
    let partial =
        RetainedHistory::from_target(3, missing.external_index, missing.receipts).unwrap();
    let mut audit = partial.audit(&proofs[0]).unwrap();
    audit.advance(&proofs[1]).unwrap();
    assert_eq!(audit.advance(&proofs[2]), Err(HistoryError::Receipt));
    assert!(audit.finish().is_err());
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn reconstructed_table_binds_every_archived_decision_and_round_trips() {
    let proofs = edges();
    let block = <[u8; 32]>::from(Hash::from(proofs[2].block_header.hash()));
    let result: [u8; 32] =
        hex::decode("6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e")
            .unwrap()
            .try_into()
            .unwrap();
    let make = |hash, execution, order: [usize; 3]| {
        RetainedHistory::from_archive(3, hash, execution, |h| {
            Ok(proofs[order[h as usize - 1]].clone())
        })
    };
    let history = make(block, result, [0, 1, 2]).unwrap();
    assert_eq!(history.image, inventory(&proofs));
    assert_eq!(
        RetainedHistory::read(history.to_tsv().unwrap().as_slice(), 3).unwrap(),
        history
    );
    assert_eq!(make([0; 32], result, [0, 1, 2]), Err(HistoryError::Source));
    assert_eq!(make(block, [0; 32], [0, 1, 2]), Err(HistoryError::Source));
    for order in [[1, 0, 2], [0, 2, 1], [0, 1, 1]] {
        assert!(make(block, result, order).is_err());
    }
    assert_eq!(
        RetainedHistory::from_archive(3, block, result, |_| Err(HistoryError::Read)),
        Err(HistoryError::Read)
    );
    let mixed = sample();
    assert_eq!(
        RetainedHistory::read(mixed.as_bytes(), 2)
            .unwrap()
            .to_tsv()
            .unwrap(),
        mixed.as_bytes()
    );
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn original_projection_borrows_inputs_and_outputs_from_the_supplied_frame() {
    let proofs = edges();
    let mut count = 0;
    for proof in &proofs {
        let wire = proof.block_wire.clone();
        let range = wire.as_ptr_range();
        project_original(
            proof.height(),
            &wire,
            |row, input, output| {
                assert_eq!(row.height, proof.height());
                for field in [input, output] {
                    assert!(range.contains(&field.as_ptr()));
                    assert!(field.as_ptr_range().end <= range.end);
                }
                count += 1;
                Ok(())
            },
            |_| {},
        )
        .unwrap();
    }
    assert!(count > 0);
    assert_eq!(count, inventory(&proofs).receipts.len());
}

#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
#[test]
fn restored_projection_matches_original_receipts_and_refuses_substituted_frames() {
    let proofs = edges();
    let expected = inventory(&proofs);
    let mut rows = Vec::new();
    for proof in &proofs {
        rows.extend(restored_receipts(proof, &proof.block_wire).unwrap());
        let mut corrupt = proof.block_wire.clone();
        corrupt.truncate(corrupt.len() - 1);
        assert_eq!(
            restored_receipts(proof, &corrupt),
            Err(HistoryError::Readback)
        );
    }
    rows.sort_unstable_by_key(|row| row.entrypoint);
    assert_eq!(rows, expected.receipts);
    assert_eq!(
        restored_receipts(&proofs[1], &proofs[2].block_wire),
        Err(HistoryError::Readback)
    );
}
