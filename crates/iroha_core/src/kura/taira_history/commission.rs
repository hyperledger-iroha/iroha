//! Private commissioning inputs for the original ratified Taira transition.
//! No directory lookup, roster selection or signature generation during replay.
use crate::smartcontracts::isi::multisig::TairaReservationCommitment;
use iroha_data_model::{
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        VerifiedSumeragiBlock,
        taira_history::{
            TairaEncodingBoundaryV1, TairaSourceAnchorV1,
            migration::{
                FOUNDATION_BLOCK, FOUNDATION_HEIGHT, TairaMigrationCertificateV1,
                TairaMigrationEvidenceV1, TairaMigrationPlanV1,
            },
        },
    },
};
use iroha_fs::PrivateDirectory;
use std::sync::OnceLock;

pub(crate) struct Commission {
    local: TairaMigrationEvidenceV1,
    certificate: Vec<u8>,
    // These observations belong to this single immutable archive and its
    // exact boundary. Reading a file or matching a snapshot grants none.
    signed: OnceLock<()>,
    first: OnceLock<()>,
    published: OnceLock<iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>>,
    // Synthetic facts of a test. No normal build has this field.
    #[cfg(test)]
    unsigned: bool,
}

impl Commission {
    // A pre-foundation prefix remains readable for archive inspection.
    // State restoration always requires a commission.
    // At and beyond the original foundation, a later substitute F cannot
    // turn off certification. Both files are mandatory, independent of A.
    pub(crate) fn read(
        root: &PrivateDirectory,
        pins: &TairaEncodingBoundaryV1,
    ) -> Result<Option<Self>, String> {
        if pins.last_archived < FOUNDATION_HEIGHT {
            return Ok(None);
        }
        if pins.foundation_height != FOUNDATION_HEIGHT
            || pins.foundation_block.as_ref() != &FOUNDATION_BLOCK
        {
            return Err("Taira migration requires the original ratified foundation".into());
        }
        let bytes = root
            .read("taira-migration-evidence.norito", 2048)
            .map_err(|_| "missing local Taira migration evidence")?;
        let local: TairaMigrationEvidenceV1 = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| "invalid local Taira migration evidence")?;
        let certificate = root
            .read("taira-migration-certificate.norito", 8192)
            .map_err(|_| "missing Taira migration certificate")?
            .to_vec();
        if certificate.is_empty()
            || norito::encode_canonical(&local).map_err(|_| "Taira evidence encoding")?
                != bytes.as_slice()
        {
            return Err("invalid Taira migration commissioning inputs".into());
        }
        Ok(Some(Self {
            local,
            certificate,
            signed: OnceLock::new(),
            first: OnceLock::new(),
            published: OnceLock::new(),
            #[cfg(test)]
            unsigned: false,
        }))
    }

    pub(super) fn published_source_snapshot(
        &self,
    ) -> Option<(
        [u8; 32],
        iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
    )> {
        Some((self.local.source_snapshot, *self.published.get()?))
    }

    // Only the authenticated archive walk can supply a source anchor.
    pub(crate) fn verify_source(
        &self,
        pins: &TairaEncodingBoundaryV1,
        anchor: &TairaSourceAnchorV1,
    ) -> Result<(), String> {
        if anchor.network_id() != pins.network
            || anchor.height() != pins.last_archived
            || anchor.block_hash() != pins.archived_block
            || anchor.result() != pins.archived_result
        {
            return Err("authenticated Taira cut differs from commissioned pins".into());
        }
        #[cfg(test)]
        if self.unsigned {
            let _ = self.signed.set(());
            return Ok(());
        }
        let expected = TairaMigrationPlanV1::prepare(
            anchor,
            pins.current_block,
            pins.current_result,
            self.local,
        )
        .map_err(|e| e.to_string())?;
        TairaMigrationCertificateV1::verify_bytes(&self.certificate, &expected)
            .map_err(|e| e.to_string())?;
        let _ = self.signed.set(());
        Ok(())
    }

    // Bind the first current-format snapshot to the local statement before
    // decoding any State. Later generations have their own signed payload
    // and are authenticated by their own certified successor.
    pub(crate) fn verify_snapshot(
        &self,
        pins: &TairaEncodingBoundaryV1,
        height: u64,
        tip: Option<iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>>,
        payload_sha256: [u8; 32],
    ) -> Result<(), String> {
        match height.checked_sub(pins.last_archived) {
            Some(1)
                if tip == Some(pins.current_block)
                    && payload_sha256 == self.local.target_snapshot =>
            {
                Ok(())
            }
            Some(1) => {
                Err("Taira first current snapshot differs from the commissioned payload".into())
            }
            // A snapshot at A+2 has its own payload. Its tip is the block that all four signed.
            Some(2) if tip == Some(self.local.successor_block) => Ok(()),
            Some(2) => Err("Taira second current snapshot differs from the signed block".into()),
            Some(3..) => Ok(()),
            _ => Err("Taira requires a snapshot after the commissioned archive".into()),
        }
    }

    // Called only after ordinary full-body, QC, schedule and parent verification.
    // A+2 can be the snapshot successor or an interior journal block. It is the exact block
    // of the signed facts: a second valid A+2 over the same A+1 has the same parent root.
    pub(crate) fn verify_publication(
        &self,
        pins: &TairaEncodingBoundaryV1,
        current: &VerifiedSumeragiBlock,
    ) -> Result<(), String> {
        let height = current.header().height().get();
        let root = match height.checked_sub(pins.last_archived) {
            Some(1)
                if current.header().hash() == pins.current_block
                    && current.result().0 == pins.current_result
                    && current.header().prev_block_hash() == Some(pins.archived_block) =>
            {
                self.local.published_source
            }
            Some(2) if current.header().prev_block_hash() == Some(pins.current_block) => {
                self.local
                    .check_successor(current.header().hash(), current.result().0)
                    .map_err(|_| "certified Taira A+2 differs from the signed migration facts")?;
                self.local.published_target
            }
            Some(3..) => return Ok(()),
            _ => return Err("unexpected Taira migration decision".into()),
        };
        let commitment = current.commitment();
        if commitment.schedule.current.mode != ConsensusMode::Npos
            || commitment
                .schedule
                .boundary
                .as_ref()
                .is_some_and(|b| b.next.mode != ConsensusMode::Npos)
            || commitment.execution.parent_world_state_root.0 != root
        {
            return Err("Taira migration published World or NPoS continuity differs".into());
        }
        // Keep structural staging and the publication walk independent of
        // historical receipt reads. The latter require all three checks, in
        // order, on this store. Never publish an intermediate capability.
        match height.checked_sub(pins.last_archived) {
            Some(1) if self.signed.get().is_some() => {
                let _ = self.first.set(());
            }
            Some(2) if self.first.get().is_some() => {
                let hash = current.header().hash();
                if *self.published.get_or_init(|| hash) != hash {
                    return Err("conflicting certified Taira successor".into());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Commission {
    /// The certified World roots published at A and at A + 1, in that order.
    ///
    /// They are authenticated only after [`Self::verify_source`] accepts the migration
    /// certificate over this same local statement.
    pub(super) fn published_roots(&self) -> [[u8; 32]; 2] {
        [self.local.published_source, self.local.published_target]
    }

    /// Hash and execution result of A + 2 as the four validators signed them.
    ///
    /// Like [`Self::published_roots`], they come from the statement that [`Self::verify_source`]
    /// authenticates, never from the store that a reader checks with them.
    pub(super) fn signed_successor(
        &self,
    ) -> (
        iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
        [u8; 32],
    ) {
        (self.local.successor_block, self.local.successor_result)
    }

    /// Count and digest of the reserved multisig proposals as the four validators signed them.
    ///
    /// Unavailable until [`Self::verify_source`] accepts their certificate.
    pub(super) fn signed_reservations(&self) -> Option<TairaReservationCommitment> {
        self.signed.get()?;
        Some(TairaReservationCommitment {
            count: self.local.reservations_count,
            sha256: self.local.reservations_sha256,
        })
    }
}

/// Facts without signatures, for a test that needs a whole adopted store.
///
/// The public fixture archive ends below the foundation, and nobody can sign for its committee.
/// Only the signature and the foundation are skipped. The comparison of the authenticated A with
/// the pins and all later checks are the ordinary ones. A normal build has none of this.
#[cfg(test)]
impl super::TairaArchiveV1 {
    pub(crate) fn commission_unsigned_for_tests(&mut self, local: TairaMigrationEvidenceV1) {
        self.commission = Some(Commission::unsigned_for_tests(local));
    }
}

#[cfg(test)]
impl Commission {
    fn unsigned_for_tests(local: TairaMigrationEvidenceV1) -> Self {
        Self {
            local,
            certificate: Vec::new(),
            signed: OnceLock::new(),
            first: OnceLock::new(),
            published: OnceLock::new(),
            unsigned: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{NetworkId, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1};
    use iroha_fs::{OwnerDirectory, PublishMode};

    fn pins() -> TairaEncodingBoundaryV1 {
        let block = |value| HashOf::from_untyped_unchecked(Hash::prehashed(value));
        TairaEncodingBoundaryV1 {
            network: NetworkId::from_genesis_hash(block(TAIRA_NETWORK_ID_V1)),
            foundation_height: FOUNDATION_HEIGHT,
            foundation_block: block(FOUNDATION_BLOCK),
            last_archived: FOUNDATION_HEIGHT + 1,
            archived_block: block([3; 32]),
            archived_result: [4; 32],
            current_block: block([5; 32]),
            current_result: [6; 32],
        }
    }

    #[test]
    fn cannot_move_foundation_or_substitute_encoding_pins_for_local_evidence() {
        let home = tempfile::tempdir().unwrap();
        let owner = OwnerDirectory::open(home.path()).unwrap();
        let root = owner.create_private_child("pq-finality").unwrap();
        let expected = pins();
        assert!(Commission::read(&root, &expected).is_err());
        let local = TairaMigrationEvidenceV1 {
            source_snapshot: [1; 32],
            published_source: [2; 32],
            monetary_rows: [3; 32],
            external_index: [4; 32],
            external_receipts: [5; 32],
            all_index: [6; 32],
            all_receipts: [7; 32],
            obligations: [8; 32],
            authorization: [9; 32],
            release: [10; 32],
            target_snapshot: [11; 32],
            published_target: [12; 32],
            target_context: [27; 32],
            successor_block: HashOf::from_untyped_unchecked(Hash::prehashed([23; 32])),
            successor_result: [24; 32],
            reservations_count: 87,
            reservations_sha256: [26; 32],
        };
        let bytes = norito::encode_canonical(&local).unwrap();
        root.write_atomic(
            "taira-migration-evidence.norito",
            &bytes,
            PublishMode::CreateNew,
        )
        .unwrap();
        assert!(Commission::read(&root, &expected).is_err());
        // The committee is unknown until the authenticated walk reaches A.
        // This file can be read but can never be used as a valid certificate.
        root.write_atomic(
            "taira-migration-certificate.norito",
            b"unverified",
            PublishMode::CreateNew,
        )
        .unwrap();
        let loaded = Commission::read(&root, &expected).unwrap().unwrap();
        assert_eq!(loaded.local, local);
        assert!(loaded.published_source_snapshot().is_none());
        // Nobody has verified a signature yet, so no reader gets the reserved names.
        assert!(loaded.signed_reservations().is_none());
        let first = expected.last_archived + 1;
        let tip = Some(expected.current_block);
        loaded
            .verify_snapshot(&expected, first, tip, local.target_snapshot)
            .unwrap();
        assert!(loaded.published_source_snapshot().is_none());
        for (height, block, digest) in [
            (0, tip, local.target_snapshot),
            (first - 1, tip, local.target_snapshot),
            (first, None, local.target_snapshot),
            (first, Some(expected.archived_block), local.target_snapshot),
            (first, tip, local.source_snapshot),
            (first, tip, local.published_target),
            // At A+2 only the signed block is a tip, whatever the payload is.
            (first + 1, tip, [55; 32]),
            (first + 1, None, [55; 32]),
            (
                first + 1,
                Some(HashOf::from_untyped_unchecked(Hash::prehashed([25; 32]))),
                [55; 32],
            ),
        ] {
            assert!(
                loaded
                    .verify_snapshot(&expected, height, block, digest)
                    .is_err()
            );
        }
        loaded
            .verify_snapshot(
                &expected,
                first + 1,
                Some(HashOf::from_untyped_unchecked(Hash::prehashed([23; 32]))),
                [55; 32],
            )
            .unwrap();
        let mut changed = expected;
        changed.foundation_block = expected.archived_block;
        assert!(Commission::read(&root, &changed).is_err());
        changed = expected;
        changed.foundation_height -= 1;
        assert!(Commission::read(&root, &changed).is_err());
        root.remove_private("taira-migration-evidence.norito")
            .unwrap();
        let mut tainted = bytes;
        tainted.push(1);
        root.write_atomic(
            "taira-migration-evidence.norito",
            &tainted,
            PublishMode::CreateNew,
        )
        .unwrap();
        assert!(Commission::read(&root, &expected).is_err());
    }

    /// Real certified blocks A+1 and A+2 of a fixture committee over the public archive. The
    /// parent, the parent root and the certificate of A+2 are right in every case below. Only
    /// the signed hash and result tell this A+2 from the A+2 of another run.
    #[test]
    fn a_certified_a_plus_2_that_the_four_did_not_sign_is_refused() {
        use crate::{
            kura::taira_fixture::ArchiveFixture,
            state::native_execution_tip::advance_taira_current,
            sumeragi::{
                certified_chain::taira_suffix_fixture::{PARENT_WORLD, SuffixAuthor},
                test_chain::fixture_keys,
            },
        };

        let archive = ArchiveFixture::new();
        let blocks = SuffixAuthor::after(archive.anchor(), fixture_keys(), 1_000).extend(2);
        let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
        let mut walk = archive.origin().clone().into_history();
        for height in 2..=pins.last_archived {
            walk.advance(archive.proof(height)).unwrap();
        }
        let [first, second] = [0, 1].map(|index: usize| {
            advance_taira_current(&mut walk, &pins, &blocks[index].block).unwrap()
        });
        let root: [u8; 32] = Hash::new(PARENT_WORLD).into();
        let signed = |successor_block, successor_result| Commission {
            local: TairaMigrationEvidenceV1 {
                source_snapshot: [1; 32],
                published_source: root,
                monetary_rows: [3; 32],
                external_index: [4; 32],
                external_receipts: [5; 32],
                all_index: [6; 32],
                all_receipts: [7; 32],
                obligations: [8; 32],
                authorization: [9; 32],
                release: [10; 32],
                target_snapshot: [11; 32],
                published_target: root,
                target_context: [27; 32],
                successor_block,
                successor_result,
                reservations_count: 87,
                reservations_sha256: [26; 32],
            },
            certificate: Vec::new(),
            // The certificate is not the subject of this test.
            signed: OnceLock::from(()),
            first: OnceLock::new(),
            published: OnceLock::new(),
            unsigned: false,
        };
        let (hash, result) = (second.header().hash(), second.result().0);

        let own = signed(hash, result);
        own.verify_publication(&pins, &first).unwrap();
        assert!(own.published_source_snapshot().is_none());
        let reserved = TairaReservationCommitment {
            count: 87,
            sha256: [26; 32],
        };
        assert_eq!(own.signed_reservations(), Some(reserved));
        own.verify_publication(&pins, &second).unwrap();
        assert_eq!(own.published_source_snapshot(), Some(([1; 32], hash)));

        let other_hash = HashOf::from_untyped_unchecked(Hash::new(b"A+2 of another run"));
        let mut other_result = result;
        other_result[0] ^= 1;
        for other in [signed(other_hash, result), signed(hash, other_result)] {
            other.verify_publication(&pins, &first).unwrap();
            let refusal = other.verify_publication(&pins, &second).unwrap_err();
            assert!(refusal.contains("signed migration facts"), "{refusal}");
            assert!(other.published_source_snapshot().is_none());
        }
    }

    /// The test constructor replaces the four signatures and nothing else. A file that a node
    /// reads always needs them, also in this test build.
    #[test]
    fn unsigned_test_facts_still_need_the_authenticated_last_block() {
        use crate::kura::taira_fixture::ArchiveFixture;

        let archive = ArchiveFixture::new();
        let block = |tag| HashOf::from_untyped_unchecked(Hash::prehashed([tag; 32]));
        let pins = archive.pins(block(5), [6; 32]);
        let local = TairaMigrationEvidenceV1 {
            source_snapshot: [1; 32],
            published_source: [2; 32],
            monetary_rows: [3; 32],
            external_index: [4; 32],
            external_receipts: [5; 32],
            all_index: [6; 32],
            all_receipts: [7; 32],
            obligations: [8; 32],
            authorization: [9; 32],
            release: [10; 32],
            target_snapshot: [11; 32],
            published_target: [12; 32],
            target_context: [27; 32],
            successor_block: block(23),
            successor_result: [24; 32],
            reservations_count: 87,
            reservations_sha256: [26; 32],
        };
        let mut opened = archive.open(&pins).unwrap();
        assert!(opened.commission.is_none());
        opened.commission_unsigned_for_tests(local);
        let commission = opened.commission.as_ref().unwrap();
        assert!(commission.signed_reservations().is_none());

        let mut other = pins;
        other.archived_result[0] ^= 1;
        assert!(commission.verify_source(&other, archive.anchor()).is_err());
        assert!(commission.signed_reservations().is_none());
        commission.verify_source(&pins, archive.anchor()).unwrap();
        assert!(commission.signed_reservations().is_some());

        let signed = Commission {
            unsigned: false,
            ..Commission::unsigned_for_tests(local)
        };
        assert!(signed.verify_source(&pins, archive.anchor()).is_err());
        assert!(signed.signed_reservations().is_none());
    }
}
