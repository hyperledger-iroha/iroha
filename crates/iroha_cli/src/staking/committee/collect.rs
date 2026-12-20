//! Collect original block frames. Only an evidence export authenticates the
//! complete native history against the configured network and committee attempt.
use std::{
    num::NonZeroU64,
    path::PathBuf,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, ensure, eyre};
use iroha::client::Client;
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_BLOCK_COUNT,
        NATIVE_FINALITY_MAX_JOURNAL_BYTES, NativeFinalityArtifact, NativeFinalityJournal,
    },
    sumeragi_finality::SumeragiFinalityProof,
};

use super::{Run, RunContext, write_new};

#[derive(clap::Args, Debug)]
pub struct Page {
    /// First height, inclusive. Start with 1, then continue after the previous page
    #[arg(long)]
    from: NonZeroU64,
    /// Last height, inclusive. Use a shorter range if the canonical page exceeds 64 MiB
    #[arg(long)]
    through: NonZeroU64,
    /// Shared deadline in milliseconds for all public proof reads in this page
    #[arg(long, default_value = "120000")]
    timeout_ms: NonZeroU64,
    /// New file in an existing private directory. Keep each original page for
    /// export and the daemon. Use the last page as --journal at export
    #[arg(long)]
    output: PathBuf,
}

impl Run for Page {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        ensure!(context.has_client_config(), "client configuration required");
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(self.timeout_ms.get()))
            .ok_or_else(|| eyre!("history request deadline overflow"))?;
        iroha_genesis::init_instruction_registry();
        // Public proof reads need the configured transport but no operator signer.
        let config = context.config();
        let client = Client::builder(config.clone())
            .build()?
            .with_request_deadline(deadline);
        let bytes = collect(
            self.from,
            self.through,
            config.network_id,
            NATIVE_FINALITY_MAX_JOURNAL_BYTES,
            |height, scope| client.get_sumeragi_finality_proof(height, scope),
        )?;
        write_new(&self.output, &bytes)?;
        context.println(format!(
            "Collected unverified Global heights {} through {} ({} bytes). Verify all pages from signed genesis with an evidence export.",
            self.from, self.through, bytes.len()
        ))
    }
}

// Fetch one bounded, structurally checked proof at a time. The caller selects
// both endpoints and the scope independently of any response. Retain only the
// exact signed block wire, never a reconstructed block or a proposed trust root.
fn collect(
    from: NonZeroU64,
    through: NonZeroU64,
    network: NetworkId,
    page_limit: usize,
    mut fetch_checked: impl FnMut(NonZeroU64, SumeragiRootScope) -> Result<SumeragiFinalityProof>,
) -> Result<Vec<u8>> {
    let count = through
        .get()
        .checked_sub(from.get())
        .and_then(|span| span.checked_add(1))
        .ok_or_else(|| eyre!("--through must be at least --from"))?;
    let count = usize::try_from(count)?;
    ensure!(
        count <= NATIVE_FINALITY_MAX_BLOCK_COUNT,
        "too many blocks in one history page"
    );

    let mut blocks = Vec::new();
    blocks.try_reserve_exact(count)?;
    let mut remaining = page_limit;
    let mut previous = None;
    for raw in from.get()..=through.get() {
        let height = NonZeroU64::new(raw).ok_or_else(|| eyre!("zero history height"))?;
        let proof = fetch_checked(height, SumeragiRootScope::Global)
            .wrap_err_with(|| format!("cannot collect Global proof at height {height}"))?;
        ensure!(
            proof.height() == raw,
            "wrong source height for block {height}"
        );
        ensure!(
            (1..=NATIVE_FINALITY_MAX_BLOCK_BYTES).contains(&proof.block_wire.len()),
            "invalid native frame length at height {height}"
        );
        remaining = remaining
            .checked_sub(proof.block_wire.len())
            .ok_or_else(|| eyre!("history page exceeds byte bound at height {height}"))?;
        let hash = proof.block_header.try_hash()?;
        let parent = proof.block_header.prev_block_hash();
        if raw == 1 {
            ensure!(
                parent.is_none() && hash == network.into_genesis_hash(),
                "signed genesis differs from configured network"
            );
        } else {
            ensure!(
                parent.is_some() && previous.is_none_or(|expected| parent == Some(expected)),
                "disconnected source at height {height}"
            );
        }
        previous = Some(hash);
        blocks.push(NativeFinalityArtifact {
            block_wire: proof.block_wire,
        });
    }
    // Charge the archive envelope and length prefixes before allocating output.
    let journal = NativeFinalityJournal { blocks };
    let length = norito::canonical_frame_len(&journal)?;
    ensure!(
        length <= page_limit,
        "canonical history page exceeds byte bound"
    );
    let bytes = norito::encode_canonical(&journal)?;
    ensure!(
        bytes.len() == length,
        "history page length changed during encoding"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;

    fn height(value: u64) -> NonZeroU64 {
        NonZeroU64::new(value).unwrap()
    }

    fn other_network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"other")))
    }

    #[test]
    fn collects_exact_mldsa_frames_inclusive_and_charges_the_canonical_archive() -> Result<()> {
        iroha_genesis::init_instruction_registry();
        let mut chain = NativeFinalityFixture::start_pq("committee-collection");
        let block = chain.block_with_submitted_work(chain.next_header());
        let proofs = [chain.genesis_proof().clone(), chain.certify(block)];
        let network = chain.network_id();
        let fetch = |height: NonZeroU64, scope: SumeragiRootScope| -> Result<_> {
            assert_eq!(scope, SumeragiRootScope::Global);
            let proof = &proofs[usize::try_from(height.get() - 1)?];
            proof.decode_checked(scope.into())?;
            Ok(proof.clone())
        };
        let expected = |rows: &[SumeragiFinalityProof]| {
            norito::encode_canonical(&NativeFinalityJournal {
                blocks: rows
                    .iter()
                    .map(|row| NativeFinalityArtifact {
                        block_wire: row.block_wire.clone(),
                    })
                    .collect(),
            })
            .unwrap()
        };
        let full = expected(&proofs);
        let mut requested = Vec::new();
        let page = collect(height(1), height(2), network, full.len(), |h, scope| {
            requested.push(h.get());
            fetch(h, scope)
        })?;
        assert_eq!(requested, [1, 2]);
        assert_eq!(page, full);
        assert_eq!(
            collect(height(2), height(2), network, full.len(), fetch)?,
            expected(&proofs[1..])
        );
        assert!(collect(height(1), height(2), network, full.len() - 1, fetch).is_err());
        let raw = proofs
            .iter()
            .map(|proof| proof.block_wire.len())
            .sum::<usize>();
        assert!(collect(height(1), height(2), network, raw - 1, fetch).is_err());
        Ok(())
    }

    #[test]
    fn rejects_bad_ranges_before_reading_and_stops_on_source_errors() {
        let never = |_, _| panic!("invalid range must not issue a proof request");
        let too_many = u64::try_from(NATIVE_FINALITY_MAX_BLOCK_COUNT).unwrap() + 1;
        for (first, last) in [(2, 1), (1, too_many), (1, u64::MAX)] {
            assert!(collect(height(first), height(last), other_network(), 100, never).is_err());
        }
        let mut calls = 0;
        let result = collect(height(4), height(6), other_network(), 100, |h, scope| {
            assert_eq!(h, height(4));
            assert_eq!(scope, SumeragiRootScope::Global);
            calls += 1;
            Err(eyre!("checked source rejected certificate"))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn rejects_substituted_height_network_parent_and_invalid_frame_sizes() {
        iroha_genesis::init_instruction_registry();
        let mut chain = NativeFinalityFixture::start_pq("committee-collection");
        let network = chain.network_id();
        let first = chain.genesis_proof().clone();
        let read = |h, network, proof: SumeragiFinalityProof| {
            let mut row = Some(proof);
            collect(
                height(h),
                height(h),
                network,
                NATIVE_FINALITY_MAX_JOURNAL_BYTES,
                |_, _| Ok(row.take().unwrap()),
            )
        };
        assert!(read(2, network, first.clone()).is_err());
        assert!(read(1, other_network(), first.clone()).is_err());
        for length in [0, NATIVE_FINALITY_MAX_BLOCK_BYTES + 1] {
            let mut invalid = first.clone();
            invalid.block_wire = vec![0; length];
            assert!(read(1, network, invalid).is_err());
        }
        let block = chain.block_with_submitted_work(chain.next_header());
        let mut disconnected = chain.certify(block);
        disconnected
            .block_header
            .set_prev_block_hash(Some(other_network().into_genesis_hash()));
        let mut rows = [first, disconnected].into_iter();
        assert!(
            collect(
                height(1),
                height(2),
                network,
                NATIVE_FINALITY_MAX_JOURNAL_BYTES,
                |_, _| Ok(rows.next().unwrap())
            )
            .is_err()
        );
    }
}
