//! Independently pinned Taira archive limits. These are constraints on a
//! verified journal, never an authority to change execution or voting policy.

use super::*;

/// The immutable foundation anchor F, the last predecessor-format block A and
/// the first full current block A+1. The last BLS vote at H is pinned separately.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(
    name = "iroha_data_model::sumeragi_finality::taira_history::TairaEncodingBoundaryV1"
)]
pub struct TairaEncodingBoundaryV1 {
    /// Original genesis-derived network.
    pub network: NetworkId,
    /// Foundation checkpoint, unchanged by later releases.
    pub foundation_height: u64,
    /// Ratified foundation block.
    pub foundation_block: HashOf<BlockHeader>,
    /// Last height requiring the isolated archive reader.
    pub last_archived: u64,
    /// Last archived block.
    pub archived_block: HashOf<BlockHeader>,
    /// Execution result certified for the last archived block.
    pub archived_result: [u8; 32],
    /// First block requiring full body verification.
    pub current_block: HashOf<BlockHeader>,
    /// Execution result certified for the first current block.
    pub current_result: [u8; 32],
}

impl TairaEncodingBoundaryV1 {
    /// Match the separately configured foundation checkpoint before reading any body.
    ///
    /// # Errors
    /// Rejects foreign, missing, overlapping or unrepresentable pins.
    pub fn validate(
        &self,
        network: NetworkId,
        height: u64,
        block: HashOf<BlockHeader>,
    ) -> Result<(), FinalityError> {
        need(
            network.as_bytes() == &pq::TAIRA_NETWORK_ID_V1
                && self.network == network
                && height >= 2
                && self.foundation_height == height
                && self.foundation_block == block
                && self.last_archived > height
                && self
                    .last_archived
                    .checked_add(2)
                    .and_then(|n| usize::try_from(n).ok())
                    .is_some()
                && self.archived_block != self.foundation_block
                && self.current_block != self.foundation_block
                && self.current_block != self.archived_block
                && self.archived_result != [0; 32]
                && self.current_result != [0; 32],
            "invalid Taira foundation or encoding boundary",
        )
    }

    /// Match both sides against a journal or a prefix ending at a current snapshot.
    /// The enclosing restore must separately check the snapshot's certified successor.
    ///
    /// # Errors
    /// Rejects any substituted block or missing current successor.
    pub fn check_prefix(&self, hashes: &[HashOf<BlockHeader>]) -> Result<(), FinalityError> {
        self.validate(self.network, self.foundation_height, self.foundation_block)?;
        let at = |height: u64| {
            let index = usize::try_from(height).ok()?.checked_sub(1)?;
            hashes.get(index).copied()
        };
        need(
            hashes.first() == Some(&self.network.into_genesis_hash())
                && at(self.foundation_height) == Some(self.foundation_block)
                && at(self.last_archived) == Some(self.archived_block)
                && at(self.last_archived + 1) == Some(self.current_block),
            "Taira journal differs from the pinned history",
        )
    }

    /// Verify the complete current body immediately after the archived prefix.
    /// The already authenticated parent result, parent header and current
    /// decision must agree with the independently selected pins.
    ///
    /// # Errors
    /// Rejects a wrong height, parent, successor, scope, certificate or result.
    /// The bounded input walk remains unchanged on every failure.
    pub fn advance_first_current(
        &self,
        history: &mut TairaHistoryV1,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        self.validate(self.network, self.foundation_height, self.foundation_block)?;
        let (height, _, result) = history.tip();
        need(
            height == self.last_archived
                && result == self.archived_result
                && proof.height() == self.last_archived + 1
                && proof.block_header.prev_block_hash() == Some(self.archived_block)
                && proof.block_header.hash() == self.current_block,
            "Taira encoding boundary differs from the archived decision or successor",
        )?;
        let mut candidate = history.clone();
        let current = candidate.advance_current(proof)?;
        current.verify_global_scope(self.network, pq::TAIRA_CHAIN_ID_V1)?;
        need(
            current.result().0 == self.current_result,
            "Taira first current execution result differs",
        )?;
        *history = candidate;
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (TairaEncodingBoundaryV1, [HashOf<BlockHeader>; 4]) {
        let hashes = [1, 2, 3, 31].map(|h| super::super::tests::proof(h).block_header.hash());
        (
            TairaEncodingBoundaryV1 {
                network: NetworkId::from_genesis_hash(hashes[0]),
                foundation_height: 2,
                foundation_block: hashes[1],
                last_archived: 3,
                archived_block: hashes[2],
                archived_result: [3; 32],
                current_block: hashes[3],
                current_result: [4; 32],
            },
            hashes,
        )
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn archive_is_strictly_after_the_immutable_foundation() {
        let (cut, hashes) = fixture();
        let bytes = norito::encode_canonical(&cut).unwrap();
        let restored: TairaEncodingBoundaryV1 = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .unwrap();
        assert_eq!(cut, restored);
        cut.validate(cut.network, 2, hashes[1]).unwrap();
        cut.check_prefix(&hashes).unwrap();
        assert!(cut.validate(cut.network, 3, hashes[2]).is_err());
        assert!(cut.validate(cut.network, 2, hashes[2]).is_err());
        assert!(
            cut.validate(NetworkId::from_genesis_hash(hashes[1]), 2, hashes[1])
                .is_err()
        );
        for last_archived in [0, 1, 2, u64::MAX - 1, u64::MAX] {
            let invalid = TairaEncodingBoundaryV1 {
                last_archived,
                ..cut
            };
            assert!(invalid.check_prefix(&hashes).is_err());
        }
        for i in 0..hashes.len() {
            let mut replaced = hashes;
            replaced[i] = hashes[(i + 1) % hashes.len()];
            assert!(cut.check_prefix(&replaced).is_err());
            assert!(cut.check_prefix(&hashes[..i]).is_err());
        }
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn a_gap_or_wrong_result_cannot_advance_the_verified_prefix() {
        let (mut cut, _) = fixture();
        let mut history = TairaOriginV1::authenticate(&super::super::tests::proof(1))
            .unwrap()
            .into_history();
        history.advance(&super::super::tests::proof(2)).unwrap();
        let third = super::super::tests::proof(3);
        let future = super::super::tests::proof(31);
        let prior = history.tip();
        assert!(cut.advance_first_current(&mut history, &third).is_err());
        assert_eq!(history.tip(), prior);
        history.advance(&third).unwrap();
        let archived = history.tip();
        cut.archived_result = archived.2;
        assert!(cut.advance_first_current(&mut history, &future).is_err());
        assert_eq!(history.tip(), archived);
        cut.archived_result[0] ^= 1;
        assert!(cut.advance_first_current(&mut history, &future).is_err());
        assert_eq!(history.tip(), archived);
    }
}
