//! The repeated text of `build_state`, compared as source. This needs no feature.
//!
//! `build_state` is pinned by a formal model, so the offline opener of the original Taira State
//! has its own copy. A change of the original that the copy does not follow fails here.
//!
//! TODO: delete this file with the feature `taira-cut` after the adoption.

const ORIGINAL: &str = include_str!("../deserialize_world.rs");
const COPY: &str = include_str!("source_build.rs");

/// The name, and the three places that differ: the original text, then the text of the copy.
const DIFFERENCES: [[&str; 2]; 4] = [
    [
        "fn build_state(
",
        "pub(super) fn build_source_state(
",
    ],
    [
        r#"    if restored_tip > durable_blocks {
        return Err(MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored committed height {restored_tip} exceeds durable Kura height {durable_blocks}"
        )));
    }
"#,
        r#"    // Difference 1: the State may be ahead of an empty temporary store, and nowhere else.
    if !at_taira_cut(&kura, durable_blocks, restored_tip) {
        return Err(MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored committed height {restored_tip} over {durable_blocks} stored blocks is not the end of the original Taira archive"
        )));
    }
"#,
    ],
    [
        r#"    // The restored tip, not the Kura tip: Kura may hold the blocks replay applies next, and
    // the next block's time triggers start from this header's creation time.
    let latest_block_header = if emergency_fast {
        None
    } else if let Some(approval) = kura
        .verified_adoption()
        .filter(|approval| approval.record().height == restored_height)
    {
        // The tip restore checked this ledger header against the original durable
        // journal. Never ask the current body decoder to read the predecessor's H.
        Some(*approval.checkpoint_header())
    } else if kura.checkpoint_prefix_height() == Some(restored_height) {
        let hashes = block_hashes.view();
        let portable = kura
            .walk_checkpoint_prefix_lookup(
                &chain_id,
                network_id,
                hashes.len(),
                &|index| hashes.get(index).copied(),
                &mut |_| Ok(()),
            )
            .map_err(|error| match error {
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    MergeLedgerCommitError::ExecutionDeferred(original)
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(original) => {
                    MergeLedgerCommitError::ExecutionStatePublication(original.to_string())
                }
            })?
            .ok_or_else(|| {
                MergeLedgerCommitError::ExecutionStatePublication(
                    "original portable checkpoint header disappeared".into(),
                )
            })?;
        Some(*portable.checkpoint().header())
    } else {
        NonZeroUsize::new(restored_tip)
            .map(|height| kura.get_block(height, &execution_budget))
            .transpose()
            .map_err(|error| match error {
                crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                    MergeLedgerCommitError::ExecutionDeferred(reason)
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                    MergeLedgerCommitError::ExecutionStatePublication(format!(
                        "cannot read original latest block: {error}"
                    ))
                }
            })?
            .flatten()
            .map(|block| block.header())
    };
"#,
        "    // Difference 2: the last archived body is not readable as a current block. The opener
    // installs its audited header as soon as this function returns.
    let latest_block_header = None;
",
    ],
    [
        "    crate::sumeragi::evidence::validate_persisted_records(&state)
        .map_err(crate::sumeragi::evidence::restoration_failure)?;
",
        "    // Difference 3: the check of the evidence rows and of the SCCP records reads a current block
    // after the archive. The opener refuses every row and replays the archived records itself.
",
    ],
];

/// One function from its first line to its closing brace.
fn function<'a>(source: &'a str, first_line: &str) -> &'a str {
    assert_eq!(source.matches(first_line).count(), 1, "{first_line}");
    let body = &source[source.find(first_line).unwrap()..];
    &body[..body.find("\n}\n").unwrap() + 3]
}

#[test]
fn the_state_at_the_cut_is_built_like_every_restored_state_except_for_three_places() {
    let mut expected = function(ORIGINAL, DIFFERENCES[0][0]).to_owned();
    for [original, copy] in DIFFERENCES {
        assert_eq!(expected.matches(original).count(), 1, "{original}");
        expected = expected.replacen(original, copy, 1);
    }
    let actual = function(COPY, DIFFERENCES[0][1]);
    for (line, (expected, actual)) in expected.lines().zip(actual.lines()).enumerate() {
        assert_eq!(expected, actual, "line {} of the function", line + 1);
    }
    assert_eq!(expected, actual);
}
