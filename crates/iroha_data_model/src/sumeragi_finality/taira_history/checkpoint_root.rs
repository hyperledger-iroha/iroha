//! Root of a checkpoint above the format cut of the original Taira network.
//!
//! Every other network restores a checkpoint from its decoded signed genesis. This release
//! cannot decode the original genesis or any other block up to A, the last archived block. It
//! can only authenticate them. A checkpoint of this network therefore carries public proofs as
//! data: block 1 for the identity, block A as the parent of the first current block, and the
//! block that opened the epoch of A. All of them are verified again on every import.
//!
//! The root names the original genesis and selects no new one. Two honest nodes can hold
//! different valid signer sets for one archived block, so their roots can differ in bytes.
//!
//! The boundary inside a root is a claim. Only block 1 is pinned in this code. Nobody may use a
//! root before its boundary equals the one that the caller expects, in every field. The caller
//! pins that value in its own release, as it pins the network. This is the working choice under
//! owner question 26.
//!
//! The expected boundary is enough. The result of A commits to its schedule, and so to its
//! epoch and committee. The authorization of that epoch commits to the committee before it,
//! which signed the opening block. A changed root therefore needs a quorum of the real keys.

use super::*;
use crate::sumeragi::epoch::ValidatorEpochContextV1;
use std::sync::Arc;

/// The archived data that every checkpoint of the original network carries.
///
/// It travels as one canonical frame in the genesis field of [`SumeragiFinalityCheckpoint`].
/// Decoding it authenticates nothing.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::taira_history::TairaCheckpointRootV1")]
pub(in crate::sumeragi_finality) struct TairaCheckpointRootV1 {
    /// Claimed foundation, last archived block and first current block.
    boundary: TairaEncodingBoundaryV1,
    /// Exact public proof of height 1.
    genesis: SumeragiFinalityProof,
    /// Staged proof of the last archived block.
    archived: SumeragiFinalityProof,
    /// Staged proof of the boundary block before the epoch of the last archived block.
    /// It is absent only when that epoch is the genesis epoch.
    opening: Option<SumeragiFinalityProof>,
}

/// One archived decision, authenticated by its own quorum without decoding its body.
#[derive(Debug, Clone)]
pub(in crate::sumeragi_finality) struct ArchivedSlotV1 {
    pub(in crate::sumeragi_finality) core_header: CoreHeader,
    pub(in crate::sumeragi_finality) certified_result: CertifiedResultV1,
    pub(in crate::sumeragi_finality) decision: Decision,
}

impl ArchivedSlotV1 {
    // A slot owns a complete certified result, so it stays boxed. By value, every owner on the
    // way to a started verifier kept several copies on the stack below the next proof decode.
    #[inline(never)]
    pub(in crate::sumeragi_finality) fn authenticate(
        proof: &SumeragiFinalityProof,
        instance: Hash32,
    ) -> Result<Box<Self>, FinalityReadError> {
        let (decision, checked, _) = Image::read(proof)?.check(proof)?;
        let core_header = checked
            .header
            .ok_or_else(|| FinalityError("archived Taira slot has no consensus header".into()))?;
        need(
            core_header.instance == instance,
            "archived Taira slot names another consensus instance",
        )?;
        Ok(Box::new(Self {
            core_header,
            certified_result: checked.certified_result,
            decision,
        }))
    }

    pub(in crate::sumeragi_finality) fn height(&self) -> u64 {
        self.core_header.height
    }
}

/// Authenticated start of the current format on the original network.
///
/// The ordinary verifier uses it in place of a decoded genesis. It supplies the genesis
/// identity and the decision at A. It never supplies a signed body or signed parameters.
/// Its boundary is the one that the caller expected.
#[derive(Debug, Clone)]
pub(in crate::sumeragi_finality) struct TairaCurrentRootV1 {
    genesis_hash: HashOf<BlockHeader>,
    boundary: TairaEncodingBoundaryV1,
    frame: Vec<u8>,
    archived: Box<ArchivedSlotV1>,
    // The frozen election that the epoch of A still has to settle, if there is one.
    selection: Option<Box<ArchivedSlotV1>>,
}

// Its own phase: the origin's working copies leave the stack before the archived proofs are read.
#[inline(never)]
fn authenticate_origin(
    genesis: &SumeragiFinalityProof,
) -> Result<Box<TairaOriginV1>, FinalityReadError> {
    TairaOriginV1::authenticate(genesis).map(Box::new)
}

// Height of the boundary block before the current epoch. The genesis epoch has none.
fn opening_height(schedule: &ScheduleOutcome) -> Option<u64> {
    schedule
        .current
        .authorization
        .first_height
        .checked_sub(1)
        .filter(|height| *height != 0)
}

impl TairaCheckpointRootV1 {
    /// Decode one bounded canonical frame as data.
    ///
    /// # Errors
    /// An empty, oversized or noncanonical frame. A local decoder refusal stays typed.
    pub(in crate::sumeragi_finality) fn decode(frame: &[u8]) -> Result<Self, FinalityReadError> {
        need(
            !frame.is_empty() && frame.len() <= MAX_FINALITY_BLOCK_BYTES,
            "Taira checkpoint root exceeds bound",
        )?;
        norito::decode_canonical_for_admission(frame, norito::canonical_decode_limits(frame.len()))
            .map_err(FinalityReadError::from)
    }

    /// Claimed last archived height, A.
    pub(in crate::sumeragi_finality) const fn last_archived(&self) -> u64 {
        self.boundary.last_archived
    }

    /// Require the caller's boundary in every field. This reads no proof.
    ///
    /// # Errors
    /// Any difference between the claim of this root and `expected`.
    pub(in crate::sumeragi_finality) fn expect_boundary(
        &self,
        expected: &TairaEncodingBoundaryV1,
    ) -> Result<(), FinalityError> {
        let claimed = &self.boundary;
        if claimed == expected {
            return Ok(());
        }
        let differing = [
            ("network", claimed.network != expected.network),
            (
                "foundation_height",
                claimed.foundation_height != expected.foundation_height,
            ),
            (
                "foundation_block",
                claimed.foundation_block != expected.foundation_block,
            ),
            (
                "last_archived",
                claimed.last_archived != expected.last_archived,
            ),
            (
                "archived_block",
                claimed.archived_block != expected.archived_block,
            ),
            (
                "archived_result",
                claimed.archived_result != expected.archived_result,
            ),
            (
                "current_block",
                claimed.current_block != expected.current_block,
            ),
            (
                "current_result",
                claimed.current_result != expected.current_result,
            ),
        ]
        .into_iter()
        .filter_map(|(name, differs)| differs.then_some(name))
        .collect::<Vec<_>>();
        Err(FinalityError(format!(
            "Taira checkpoint names another encoding boundary than the caller expects: {}",
            differing.join(", ")
        )))
    }

    /// Authenticate every carried proof and start the ordinary verifier at A.
    ///
    /// `expected` is the boundary that the caller pins. `frame` must be the exact bytes from
    /// which this value was decoded.
    ///
    /// # Errors
    /// Another boundary or genesis, a changed archived decision, a wrong or missing opening block.
    pub(in crate::sumeragi_finality) fn into_verifier(
        self,
        expected: &TairaEncodingBoundaryV1,
        frame: Vec<u8>,
    ) -> Result<SumeragiFinalityVerifier, FinalityReadError> {
        let (origin, root) = self.authenticate(expected, frame)?;
        Ok(start(origin, root))
    }

    fn authenticate(
        &self,
        expected: &TairaEncodingBoundaryV1,
        frame: Vec<u8>,
    ) -> Result<(Box<TairaOriginV1>, TairaCurrentRootV1), FinalityReadError> {
        self.expect_boundary(expected)?;
        let origin = authenticate_origin(&self.genesis)?;
        let genesis_epoch = origin.initial_epoch();
        let genesis_hash = origin.header().hash();
        let boundary = *expected;
        let (foundation_height, foundation_block) = foundation(&boundary);
        boundary.validate(
            NetworkId::from_genesis_hash(genesis_hash),
            foundation_height,
            foundation_block,
        )?;
        let archived = ArchivedSlotV1::authenticate(&self.archived, origin.instance())?;
        need(
            archived.height() == boundary.last_archived
                && archived.decision.block_hash == boundary.archived_block
                && archived.decision.result.0 == boundary.archived_result,
            "archived Taira decision differs from the expected encoding boundary",
        )?;
        let opening = self
            .opening
            .as_ref()
            .map(|proof| ArchivedSlotV1::authenticate(proof, origin.instance()))
            .transpose()?;
        let schedule = &archived.decision.schedule;
        check_opening(
            genesis_epoch,
            schedule,
            opening
                .as_ref()
                .map(|slot| (slot.height(), &slot.decision.schedule)),
        )?;
        // A boundary at A settled the earlier election itself.
        let settled = schedule.boundary.is_some();
        let selection = opening.filter(|slot| {
            !settled
                && slot
                    .decision
                    .schedule
                    .boundary
                    .as_ref()
                    .is_some_and(|boundary| boundary.preparation.is_some())
        });
        Ok((
            origin,
            TairaCurrentRootV1 {
                genesis_hash,
                boundary,
                frame,
                archived,
                selection,
            },
        ))
    }
}

// The current epoch names its predecessor's authorization, so it also fixes the committee that
// signed the opening block. Without an opening block it must be the epoch that block 1 signed.
fn check_opening(
    genesis: &ValidatorEpochContextV1,
    archived: &ScheduleOutcome,
    opening: Option<(u64, &ScheduleOutcome)>,
) -> Result<(), FinalityError> {
    need(
        opening.map(|(height, _)| height) == opening_height(archived)
            && opening.is_none_or(|(_, opening)| {
                opening
                    .boundary
                    .as_ref()
                    .is_some_and(|boundary| boundary.next == archived.current)
            }),
        "Taira checkpoint omits or changes the block that opened the archived epoch",
    )?;
    need(
        opening.is_some() || archived.current == *genesis,
        "archived Taira epoch claims to be the genesis epoch and differs from it",
    )
}

// The foundation that this release ratifies. Only a test archive may end below it. It then
// names its own.
fn foundation(boundary: &TairaEncodingBoundaryV1) -> (u64, HashOf<BlockHeader>) {
    let test_archive = cfg!(any(
        test,
        all(feature = "test-fixtures", feature = "transparent_api")
    )) && boundary.last_archived <= migration::FOUNDATION_HEIGHT;
    if test_archive {
        return (boundary.foundation_height, boundary.foundation_block);
    }
    (
        migration::FOUNDATION_HEIGHT,
        HashOf::from_untyped_unchecked(Hash::prehashed(migration::FOUNDATION_BLOCK)),
    )
}

fn start(origin: Box<TairaOriginV1>, root: TairaCurrentRootV1) -> SumeragiFinalityVerifier {
    #[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
    let root = test_committee::expect(root);
    let mut native = origin.native;
    native.genesis = GenesisOrigin::TairaCurrent(Arc::new(root));
    native.into_start_verifier()
}

impl TairaCurrentRootV1 {
    /// Hash of the original signed genesis header.
    pub(in crate::sumeragi_finality) const fn genesis_hash(&self) -> HashOf<BlockHeader> {
        self.genesis_hash
    }

    /// The boundary that the caller expected when this root was authenticated.
    pub(in crate::sumeragi_finality) const fn boundary(&self) -> &TairaEncodingBoundaryV1 {
        &self.boundary
    }

    /// Exact canonical bytes for the next exported checkpoint.
    pub(in crate::sumeragi_finality) fn frame(&self) -> &[u8] {
        &self.frame
    }

    /// The last archived decision, A.
    pub(in crate::sumeragi_finality) fn archived(&self) -> &ArchivedSlotV1 {
        &self.archived
    }

    /// The archived decision that froze an election still open at A.
    pub(in crate::sumeragi_finality) fn selection(&self) -> Option<&ArchivedSlotV1> {
        self.selection.as_deref()
    }

    /// The archived decision that froze an election for the end of `epoch`, if there is one.
    ///
    /// That is the opening block of the epoch of A, or A itself when A ends an epoch.
    pub(in crate::sumeragi_finality) fn election_during(
        &self,
        epoch: &ValidatorEpochContextV1,
    ) -> Option<&ArchivedSlotV1> {
        core::iter::once(self.archived())
            .chain(self.selection())
            .find(|slot| {
                slot.decision
                    .schedule
                    .boundary
                    .as_ref()
                    .is_some_and(|boundary| {
                        boundary.next == *epoch && boundary.preparation.is_some()
                    })
            })
    }

    /// Epoch that signs the first current block.
    pub(in crate::sumeragi_finality) fn first_current_epoch(&self) -> &ValidatorEpochContextV1 {
        let schedule = &self.archived.decision.schedule;
        schedule
            .boundary
            .as_ref()
            .map_or(&schedule.current, |boundary| &boundary.next)
    }

    /// Require this epoch, and so its committee, at every current height that it governs.
    ///
    /// # Errors
    /// Another epoch at such a height. A later height passes: the root says nothing about it.
    pub(in crate::sumeragi_finality) fn check_first_current_epoch(
        &self,
        height: u64,
        epoch: &ValidatorEpochContextV1,
    ) -> Result<(), FinalityError> {
        let expected = self.first_current_epoch();
        need(
            height <= self.boundary.last_archived
                || height > expected.authorization.last_height
                || epoch == expected,
            "checkpoint changes the epoch that signs above the Taira archive",
        )
    }

    /// An archived decision that a checkpoint may repeat.
    pub(in crate::sumeragi_finality) fn archived_decision(&self, height: u64) -> Option<&Decision> {
        core::iter::once(self.archived())
            .chain(self.selection())
            .find(|slot| slot.height() == height)
            .map(|slot| &slot.decision)
    }

    /// Require the expected block and result at the first current height.
    ///
    /// # Errors
    /// Another block or another result at A+1. Every other height passes.
    pub(in crate::sumeragi_finality) fn check_first_current(
        &self,
        height: u64,
        block: HashOf<BlockHeader>,
        result: [u8; 32],
    ) -> Result<(), FinalityError> {
        need(
            height.checked_sub(1) != Some(self.boundary.last_archived)
                || (block == self.boundary.current_block && result == self.boundary.current_result),
            "first current Taira block differs from the expected encoding boundary",
        )
    }
}

impl SumeragiFinalityVerifier {
    /// The archived root of a verifier that starts above the cut. Every other verifier has none.
    pub(in crate::sumeragi_finality) fn taira_current_root(&self) -> Option<&TairaCurrentRootV1> {
        match &self.genesis {
            GenesisOrigin::TairaCurrent(root) => Some(root),
            GenesisOrigin::Current { .. } | GenesisOrigin::TairaArchive(_) => None,
        }
    }

    /// The expected encoding boundary under which this verifier was started.
    ///
    /// Only a verifier of the original Taira network above its archive has one. Pass it to
    /// [`Self::from_trusted_checkpoint_at_boundary`] to load a checkpoint that a client saved
    /// itself: the saved bytes then return to the root that the client already selected.
    #[must_use]
    pub fn taira_encoding_boundary(&self) -> Option<&TairaEncodingBoundaryV1> {
        self.taira_current_root().map(TairaCurrentRootV1::boundary)
    }
}

impl TairaSourceAnchorV1 {
    /// Height of the boundary block that opened the epoch of this decision.
    ///
    /// [`Self::start_current`] needs its staged proof. The genesis epoch has no such block.
    #[must_use]
    pub fn epoch_opening_height(&self) -> Option<u64> {
        opening_height(&self.commitment().schedule)
    }

    /// Start the ordinary verifier at this decision, the last one of the archive.
    ///
    /// The result verifies current blocks from A+1 on and exports their checkpoints. This
    /// anchor comes only from a complete walk of the archive, so it authenticates `archived`.
    /// The caller supplies the `boundary` that it expects, for a node the one of its own
    /// commissioned archive. `genesis` is the public proof of height 1;
    /// `archived` and `opening` are the staged proofs of A and of
    /// [`Self::epoch_opening_height`].
    ///
    /// # Errors
    /// Another genesis, a proof that is not this exact decision, a boundary that does not end
    /// the archive here, or a missing or wrong opening block.
    pub fn start_current(
        &self,
        boundary: &TairaEncodingBoundaryV1,
        genesis: &SumeragiFinalityProof,
        archived: &SumeragiFinalityProof,
        opening: Option<&SumeragiFinalityProof>,
    ) -> Result<SumeragiFinalityVerifier, FinalityReadError> {
        let root = TairaCheckpointRootV1 {
            boundary: *boundary,
            genesis: genesis.clone(),
            archived: archived.clone(),
            opening: opening.cloned(),
        };
        let frame = norito::encode_canonical(&root).map_err(malformed)?;
        need(
            frame.len() <= MAX_FINALITY_BLOCK_BYTES,
            "Taira checkpoint root exceeds bound",
        )?;
        let (origin, current) = root.authenticate(boundary, frame)?;
        let decision = &current.archived.decision;
        need(
            self.genesis_hash() == current.genesis_hash
                && self.block_hash() == decision.block_hash
                && self.core_hash() == decision.core_hash.0
                && self.result() == decision.result.0
                && self.commitment() == current.archived.certified_result.commitment(),
            "Taira checkpoint proof differs from the audited archive decision",
        )?;
        Ok(start(origin, current))
    }
}

/// Test-only seam, gated exactly like `TairaHistoryV1::with_test_committee_for_tests`.
///
/// The keys of the original committee are not available to tests, so no test can sign A+1 for
/// it. A test names its own committee for its exact A+1. Nothing else changes, and a boundary
/// that no test registered keeps the certified committee. The override runs after every check
/// of the carried proofs, so no test loads a root that a release would refuse.
///
/// A normal build does not contain this module: both features are test features.
#[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
mod test_committee {
    use super::*;
    use std::{
        collections::BTreeMap,
        sync::{Mutex, PoisonError},
    };

    #[derive(Clone)]
    struct Expected {
        schedule: ScheduleOutcome,
        selection: Option<Box<ArchivedSlotV1>>,
    }

    static SCHEDULES: Mutex<BTreeMap<[u8; 32], Expected>> = Mutex::new(BTreeMap::new());

    impl TairaEncodingBoundaryV1 {
        /// Let checkpoints over this exact cut expect a test committee after A. For tests only.
        pub fn use_test_committee_for_checkpoints(&self, schedule: ScheduleOutcome) {
            self.register(Expected {
                schedule,
                selection: None,
            });
        }

        /// Also let them expect an election that an archived block froze and A left open.
        ///
        /// No public original in the tests opened an epoch. `stand_in` takes the place of that
        /// block, at the height of `selecting` and with that schedule.
        pub(in crate::sumeragi_finality) fn use_test_election_for_checkpoints(
            &self,
            schedule: ScheduleOutcome,
            stand_in: Box<ArchivedSlotV1>,
            selecting: ScheduleOutcome,
        ) {
            let mut stand_in = with_schedule(stand_in, selecting);
            stand_in.core_header.height = stand_in.decision.schedule.height;
            self.register(Expected {
                schedule,
                selection: Some(stand_in),
            });
        }

        fn register(&self, expected: Expected) {
            SCHEDULES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(*self.current_block.as_ref(), expected);
        }
    }

    impl TairaCheckpointRootV1 {
        /// The root over public originals whose A lies in the genesis epoch. For tests only.
        pub(in crate::sumeragi_finality) fn over_originals(
            boundary: TairaEncodingBoundaryV1,
            genesis: SumeragiFinalityProof,
            archived: SumeragiFinalityProof,
        ) -> Self {
            Self {
                boundary,
                genesis,
                archived,
                opening: None,
            }
        }
    }

    fn with_schedule(
        mut slot: Box<ArchivedSlotV1>,
        schedule: ScheduleOutcome,
    ) -> Box<ArchivedSlotV1> {
        let (header, mut commitment) = slot.certified_result.into_parts();
        commitment.schedule = schedule.clone();
        slot.certified_result = CertifiedResultV1::from_parts_unvalidated(header, commitment);
        slot.decision.schedule = schedule;
        slot
    }

    pub(super) fn expect(mut root: TairaCurrentRootV1) -> TairaCurrentRootV1 {
        let selected = SCHEDULES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(root.boundary.current_block.as_ref())
            .cloned();
        if let Some(Expected {
            schedule,
            selection,
        }) = selected
        {
            root.archived = with_schedule(root.archived, schedule);
            root.selection = selection.or(root.selection);
        }
        root
    }
}

#[cfg(test)]
mod tests;
