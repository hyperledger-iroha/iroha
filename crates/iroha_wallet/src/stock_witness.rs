//! Offline, mirrorable Stock state witnesses for a locally authenticated Global decision.
//! A response carries neither the session nor any validator key. Only the receiving
//! wallet's prepared read selects the message, roster and quorum.

use super::{PendingStockReadV1, VerifiedStockReadV1};
use eyre::{Result, ensure, eyre};
use iroha_crypto::{Algorithm, KeyPair, ML_DSA_65_SIGNATURE_BYTES, PublicKey, Signature};
use std::collections::BTreeMap;

// The signed digest has its own domain in stock_state_witness_v1. This tag and
// version identify the one permitted transport, a canonical Norito V1 frame.
const DOMAIN: [u8; 4] = *b"SCWR";
const VERSION: u8 = 1;
const MAX_FRAME_BYTES: usize = 4096;

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockWitnessResponseV1")]
struct StockWitnessResponseV1 {
    domain: [u8; 4],
    version: u8,
    message: [u8; 48],
    slot: u8,
    // Packed octets. The only admitted length is the FIPS 204 ML-DSA-65 width.
    signature: Vec<u8>,
}

impl<'a> PendingStockReadV1<'a> {
    fn witness_key(&self, slot: u8) -> Result<&PublicKey> {
        let (_, key) = self
            .validators
            .get(usize::from(slot))
            .ok_or_else(|| eyre!("unknown Stock witness slot"))?;
        ensure!(
            key.try_algorithm().ok() == Some(Algorithm::MlDsa),
            "Stock witness key must use ML-DSA-65"
        );
        Ok(key)
    }

    /// Publish one independently checked witness for this locally finalized read.
    ///
    /// Validators prepare the read from their own executed state. Only their dedicated
    /// witness key for the specified slot may sign the retained digest. The resulting
    /// bytes are public and may be copied unchanged by any mirror.
    ///
    /// # Errors
    /// Rejects the wrong signer or slot, a signing failure, or an invalid response.
    pub fn publish_witness(&self, slot: u8, signer: &KeyPair) -> Result<Vec<u8>> {
        let pinned = self.witness_key(slot)?;
        ensure!(
            signer.algorithm() == Algorithm::MlDsa && signer.public_key() == pinned,
            "Stock signer does not match the pinned witness slot"
        );
        let signature = Signature::try_new(signer.private_key(), self.witness_message())
            .map_err(|_| eyre!("Stock witness signing failed"))?;
        ensure!(
            signature.payload().len() == ML_DSA_65_SIGNATURE_BYTES
                && signature.verify(pinned, self.witness_message()).is_ok(),
            "invalid locally generated Stock witness"
        );
        let response = StockWitnessResponseV1 {
            domain: DOMAIN,
            version: VERSION,
            message: *self.witness_message(),
            slot,
            signature: signature.payload().to_vec(),
        };
        let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::core::to_bytes_bounded(&response, MAX_FRAME_BYTES)
            .map_err(|_| eyre!("could not encode the bounded Stock witness"))
    }

    /// Retain this exact read while collecting signatures in any arrival order.
    #[must_use]
    pub fn collect_witnesses(self) -> StockWitnessCollectorV1<'a> {
        StockWitnessCollectorV1 {
            pending: self,
            accepted: BTreeMap::new(),
        }
    }
}

/// An offline collector bound to one locally prepared read. It retains at most
/// one verified signature per pinned slot, regardless of the number of mirrors.
pub struct StockWitnessCollectorV1<'a> {
    pending: PendingStockReadV1<'a>,
    accepted: BTreeMap<u8, Signature>,
}

impl<'a> StockWitnessCollectorV1<'a> {
    /// Maximum size of one complete response. Bound mirror reads before buffering.
    pub const MAX_RESPONSE_BYTES: usize = MAX_FRAME_BYTES;

    fn quorum_size(&self) -> usize {
        let n = self.pending.validators.len();
        n - (n - 1) / 3
    }

    /// Number of additional distinct valid witnesses needed to finish.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.quorum_size().saturating_sub(self.accepted.len())
    }

    /// Admit one complete canonical response from an untrusted mirror.
    ///
    /// # Errors
    /// Malformed, foreign, repeated or incorrectly signed responses leave the
    /// collection untouched. No invalid response can reserve a validator slot.
    pub fn accept(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_FRAME_BYTES,
            "Stock witness frame exceeds its bound"
        );
        let response: StockWitnessResponseV1 = norito::decode_canonical_with_limits(
            bytes,
            norito::DecodeLimits::new(
                ML_DSA_65_SIGNATURE_BYTES,
                MAX_FRAME_BYTES,
                MAX_FRAME_BYTES,
                64 * 1024,
                8,
            ),
        )?;
        ensure!(
            response.domain == DOMAIN
                && response.version == VERSION
                && response.message == *self.pending.witness_message()
                && response.signature.len() == ML_DSA_65_SIGNATURE_BYTES,
            "unexpected Stock witness domain, read or signature width"
        );
        let key = self.pending.witness_key(response.slot)?;
        ensure!(
            !self.accepted.contains_key(&response.slot),
            "repeated Stock witness slot"
        );
        let signature = Signature::try_from_bytes(&response.signature)
            .map_err(|_| eyre!("invalid Stock witness signature encoding"))?;
        signature
            .verify(key, self.pending.witness_message())
            .map_err(|_| eyre!("invalid Stock witness signature"))?;
        self.accepted.insert(response.slot, signature);
        Ok(())
    }

    /// Select the lowest quorum of verified slots, then authenticate the read
    /// through the same exact, ordered verifier used for a direct submission.
    ///
    /// # Errors
    /// Rejects a short collection or a failed final verification.
    pub fn finish(self) -> Result<VerifiedStockReadV1<'a>> {
        let quorum = self.quorum_size();
        let votes: Vec<_> = self.accepted.into_iter().take(quorum).collect();
        self.pending.verify(&votes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        StockTrustV1,
        tests::{forced_source, key, pq_verifier, snapshot},
    };
    use super::*;
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
    use norito::codec::Encode;

    fn with_read<T>(revision: u64, run: impl FnOnce(PendingStockReadV1<'_>) -> T) -> T {
        let mut chain = NativeFinalityFixture::start_pq("stock-witness");
        let mut source = forced_source(chain.network_id(), &[1]);
        source.revision = revision;
        let world = snapshot(&source);
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_with_world_root(block, world.root);
        let validators = proof
            .committee
            .iter()
            .enumerate()
            .map(|(i, member)| {
                (
                    member.public_key.clone(),
                    key(u8::try_from(i).unwrap()).public_key().clone(),
                )
            })
            .collect();
        let trust = StockTrustV1::from_pinned_roster(
            source.network_id,
            "stock-witness".into(),
            world.schema_hash,
            2..=2,
            validators,
        )
        .unwrap();
        let pending = trust
            .prepare(
                &pq_verifier(&chain, &[&proof]),
                &proof,
                &world,
                source.session_id,
                &source,
            )
            .unwrap();
        run(pending)
    }

    #[test]
    fn publication_requires_the_exact_dedicated_witness_key() {
        with_read(7, |read| {
            let classical = KeyPair::try_from_seed(vec![1; 32], Algorithm::Ed25519).unwrap();
            assert!(read.publish_witness(0, &classical).is_err());
            assert!(read.publish_witness(0, &key(1)).is_err());
            assert!(read.publish_witness(u8::MAX, &key(0)).is_err());
            let frame = read.publish_witness(0, &key(0)).unwrap();
            assert!(frame.len() <= StockWitnessCollectorV1::MAX_RESPONSE_BYTES);
            let mut collector = read.collect_witnesses();
            collector.accept(&frame).unwrap();
            assert!(collector.remaining() > 0);
            assert!(collector.finish().is_err());
        });
    }

    #[test]
    fn unordered_mirror_responses_use_an_exact_sorted_quorum() {
        with_read(7, |read| {
            let source = read.session.encode();
            let mut collector = read.collect_witnesses();
            assert_eq!(collector.remaining(), 3);
            for slot in [3, 1, 2, 0] {
                let response = collector.pending.publish_witness(slot, &key(slot)).unwrap();
                collector.accept(&response).unwrap();
                assert!(collector.accept(&response).is_err());
            }
            assert_eq!(collector.remaining(), 0);
            assert_eq!(
                collector
                    .accepted
                    .keys()
                    .copied()
                    .take(collector.quorum_size())
                    .collect::<Vec<_>>(),
                [0, 1, 2]
            );
            assert_eq!(
                collector.finish().unwrap().settlement_source().unwrap(),
                source
            );
        });
    }

    #[test]
    fn foreign_and_invalid_frames_cannot_poison_honest_accumulation() {
        let foreign = with_read(8, |read| read.publish_witness(1, &key(1)).unwrap());
        with_read(7, |read| {
            let first = read.publish_witness(0, &key(0)).unwrap();
            let second = read.publish_witness(1, &key(1)).unwrap();
            let third = read.publish_witness(2, &key(2)).unwrap();
            let mut collector = read.collect_witnesses();
            collector.accept(&first).unwrap();
            let mut suffix = second.clone();
            suffix.push(0);
            for bad in [
                &[][..],
                &foreign,
                &suffix,
                &second[..second.len() - 1],
                &vec![0; MAX_FRAME_BYTES + 1],
            ] {
                assert!(collector.accept(bad).is_err());
            }
            for mutation in 0..7 {
                let mut altered: StockWitnessResponseV1 =
                    norito::decode_canonical(&second).unwrap();
                match mutation {
                    0 => altered.domain[0] ^= 1,
                    1 => altered.version += 1,
                    2 => altered.message[0] ^= 1,
                    3 => altered.slot = u8::MAX,
                    4 => altered.slot = 2,
                    5 => altered.signature.truncate(64),
                    _ => altered.signature[0] ^= 1,
                }
                assert!(
                    collector
                        .accept(&norito::encode_canonical(&altered).unwrap())
                        .is_err()
                );
            }
            assert_eq!(collector.remaining(), 2);
            collector.accept(&third).unwrap();
            collector.accept(&second).unwrap();
            assert_eq!(collector.remaining(), 0);
            assert!(collector.finish().is_ok());
        });
    }
}
