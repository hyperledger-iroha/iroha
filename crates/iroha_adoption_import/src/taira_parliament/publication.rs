//! Bind an independent read-back to the published World committed by its successor.

use iroha_data_model::sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaHistoryV1};

use super::{Error, Result, proofs};

// Original decision digests from scripts/taira_parliament_archive/finality.rs.
const RESULT: &str = "91b4f635d76f74854600686236bdffacc53a5f9e286f33aa308701c7c509d5df";
const SUCCESSOR_RESULT: &str = "98a3194ae1a7316569ac086879c09f9d07aaf7dc3a96fb70658151b738f10fd4";

/// A publication authenticated by a contiguous walk from the original Taira genesis.
/// This authenticates a commitment and grants no authority to install a snapshot.
#[derive(Clone, Copy)]
pub struct PublishedTairaCut {
    height: u64,
    block: [u8; 32],
    result: [u8; 32],
    successor_block: [u8; 32],
    successor_result: [u8; 32],
    world_root: [u8; 32],
}

impl PublishedTairaCut {
    /// Consume verified history through H and match the independently computed
    /// donor World root to the parent root certified at H+1.
    ///
    /// # Errors
    /// Rejects a missing predecessor, an invalid successor or a different World.
    pub fn from_history(
        mut history: TairaHistoryV1,
        successor: &SumeragiFinalityProof,
        world_root: [u8; 32],
    ) -> Result<Self> {
        let (height, _, result) = history.tip();
        let commitment = history
            .advance_with_commitment(successor)
            .map_err(|_| Error::Anchor)?;
        if commitment.execution.parent_world_state_root.0 != world_root {
            return Err(Error::Anchor);
        }
        let parent = successor
            .block_header
            .prev_block_hash()
            .ok_or(Error::Anchor)?;
        Ok(Self {
            height,
            block: *parent.as_ref(),
            result,
            successor_block: *successor.block_header.hash().as_ref(),
            successor_result: history.tip().2,
            world_root,
        })
    }

    pub(super) fn check_parliament_snapshot(&self) -> Result<()> {
        if self.height != 22_411
            || hex::encode(self.block) != proofs::BLOCK
            || hex::encode(self.result) != RESULT
            || hex::encode(self.successor_block) != proofs::SUCCESSOR
            || hex::encode(self.successor_result) != SUCCESSOR_RESULT
            || hex::encode(self.world_root) != proofs::PUBLISHED
        {
            return Err(Error::Anchor);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1;

    use super::*;

    fn proof(height: u64) -> SumeragiFinalityProof {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../fixtures/sumeragi/taira-adoption/{height}.norito"
        ));
        let bytes = std::fs::read(path).unwrap();
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap()
    }

    fn pin(value: &str) -> [u8; 32] {
        hex::decode(value).unwrap().try_into().unwrap()
    }

    #[test]
    fn publication_uses_the_authenticated_successors_parent_root() {
        let mut history = TairaOriginV1::authenticate(&proof(1))
            .unwrap()
            .into_history();
        history.advance(&proof(2)).unwrap();
        let root = pin("e53f91b49a3f3f6255d9377da8a4662021d581d42d27caccc6367da652ad5fbf");
        let mut changed = proof(3);
        changed.committee.swap(0, 1);
        for invalid in [changed, proof(2), proof(31)] {
            assert!(matches!(
                PublishedTairaCut::from_history(history.clone(), &invalid, root),
                Err(Error::Anchor)
            ));
        }
        assert!(matches!(
            PublishedTairaCut::from_history(history.clone(), &proof(3), [0; 32]),
            Err(Error::Anchor)
        ));
        let cut = PublishedTairaCut::from_history(history, &proof(3), root).unwrap();
        assert_eq!(cut.height, 2);
        assert_eq!(
            hex::encode(cut.block),
            "e5001af7e0019d6c2082c614e6ff446565275828751024ae656c248a9aea60dd"
        );
        assert_eq!(
            hex::encode(cut.result),
            "49b89168da28902aaa0cbef25949b8d406d9d446ebbca4cd8279b54f12207fab"
        );
        assert_eq!(
            hex::encode(cut.successor_block),
            "8d4d0dc92f7c8762b7cf5bebb162dae2e240293e442b275a76cb419d70d5d113"
        );
        assert_eq!(
            hex::encode(cut.successor_result),
            "6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e"
        );
        assert_eq!(cut.check_parliament_snapshot(), Err(Error::Anchor));
    }

    #[test]
    fn only_the_published_parliament_snapshot_matches_both_decisions() {
        let mut cut = PublishedTairaCut {
            height: 22_411,
            block: pin(proofs::BLOCK),
            result: pin(RESULT),
            successor_block: pin(proofs::SUCCESSOR),
            successor_result: pin(SUCCESSOR_RESULT),
            world_root: pin(proofs::PUBLISHED),
        };
        assert_eq!(cut.check_parliament_snapshot(), Ok(()));
        cut.world_root = pin(proofs::EXECUTED);
        assert_eq!(cut.check_parliament_snapshot(), Err(Error::Anchor));
        cut.world_root = pin(proofs::PUBLISHED);
        cut.successor_result[0] ^= 1;
        assert_eq!(cut.check_parliament_snapshot(), Err(Error::Anchor));
        cut.successor_result = pin(SUCCESSOR_RESULT);
        cut.block[0] ^= 1;
        assert_eq!(cut.check_parliament_snapshot(), Err(Error::Anchor));
    }
}
