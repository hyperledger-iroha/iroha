//! Compact transparent accumulators for first-release private-note pools.
//!
//! Native IVM private notes and PQ-MASP both use an append-only depth-32
//! commitment tree.  The leaf preimage binds the exact typed namespace and
//! commitment; internal nodes bind their level.  Persisted state stores the
//! compact frontier, not a caller-supplied root and not the complete historical
//! leaf set.  Restore therefore reconstructs and rehashes the frontier before
//! any proof can consume it.
//!
//! FCMP++ deliberately does not use this module.  Its canonical accumulator is
//! the Selene/Helios curve tree from the FCMP++ construction.
use incrementalmerkletree::{Hashable, Level, Position, frontier::Frontier};
use iroha_data_model::privacy::{
    PrivacyCommitmentV1, PrivacyRootV1, PrivacyRuntimeNamespaceV1, PrivacyRuntimeProtocolIdV1,
};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;
use thiserror::Error;
const TREE_DEPTH_V1: u8 = 32;
const EMPTY_LEAF_DOMAIN_V1: &[u8] = b"iroha.privacy.proof-managed-note-tree.empty-leaf.v1";
const LEAF_DOMAIN_V1: &[u8] = b"iroha.privacy.proof-managed-note-tree.leaf.v1";
const NODE_DOMAIN_V1: &[u8] = b"iroha.privacy.proof-managed-note-tree.node.v1";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NoteTreeNodeV1([u8; 32]);
impl Hashable for NoteTreeNodeV1 {
    fn empty_leaf() -> Self {
        let mut hasher = Sha256::new();
        hasher.update(EMPTY_LEAF_DOMAIN_V1);
        Self(hasher.finalize().into())
    }
    fn combine(level: Level, left: &Self, right: &Self) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(NODE_DOMAIN_V1);
        hasher.update([u8::from(level)]);
        hasher.update(left.0);
        hasher.update(right.0);
        Self(hasher.finalize().into())
    }
}
/// Canonical compact representation of an IVM/PQ note frontier.
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct ProofManagedFrontierPartsV1 {
    /// Number of leaves already appended.
    pub tree_size: u64,
    /// Most recently appended leaf hash, absent only for the empty tree.
    pub leaf: Option<[u8; 32]>,
    /// Past subtree roots required to continue appending.
    pub ommers: Vec<[u8; 32]>,
    /// Root reconstructed from the complete compact frontier.
    pub root: PrivacyRootV1,
}

#[cfg(any(test, feature = "test-utils"))]
/// Owner-wallet material for spending both leaves of a two-note origin tree.
///
/// This is the fixed first-release bootstrap shape used by atomic private
/// settlement.  The paths are returned in the caller's input order while the
/// origin commitments remain in the canonical order required by governance.
pub(crate) struct ProofManagedTwoLeafPlanV1 {
    pub(crate) initial_commitments: [PrivacyCommitmentV1; 2],
    pub(crate) input_positions: [u32; 2],
    pub(crate) authentication_paths: [[[u8; 32]; TREE_DEPTH_V1 as usize]; 2],
    pub(crate) old_root: PrivacyRootV1,
    pub(crate) new_root: PrivacyRootV1,
}

#[cfg(any(test, feature = "test-utils"))]
/// Canonical two-origin membership before any output transition is selected.
pub(crate) struct ProofManagedTwoLeafInputsV1 {
    pub(crate) initial_commitments: [PrivacyCommitmentV1; 2],
    pub(crate) input_positions: [u32; 2],
    pub(crate) authentication_paths: [[[u8; 32]; TREE_DEPTH_V1 as usize]; 2],
    origin: ProofManagedFrontierPartsV1,
}
/// Failure while constructing, restoring, or advancing a note frontier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[doc(hidden)]
pub enum ProofManagedAccumulatorErrorV1 {
    /// The namespace is malformed or belongs to another protocol.
    #[error("proof-managed note accumulator namespace is invalid")]
    Namespace,
    /// Canonical namespace encoding failed.
    #[error("proof-managed note accumulator namespace encoding failed")]
    NamespaceEncoding,
    /// A commitment is the reserved all-zero value.
    #[error("proof-managed note accumulator commitment {index} is zero")]
    ZeroCommitment {
        /// Zero-based commitment index.
        index: usize,
    },
    /// A commitment occurs more than once in the same append batch.
    #[error("proof-managed note accumulator commitment {index} is duplicated")]
    DuplicateCommitment {
        /// Index of the repeated commitment.
        index: usize,
    },
    /// A bootstrap or transition omitted every commitment.
    #[error("proof-managed note accumulator requires at least one commitment")]
    EmptyCommitments,
    /// Empty frontier fields disagree.
    #[error("proof-managed note accumulator has an inconsistent empty frontier")]
    EmptyShape,
    /// The compact frontier parts are not a valid depth-32 shape.
    #[error("proof-managed note accumulator frontier shape is invalid")]
    FrontierShape,
    /// Reconstructed and persisted roots differ.
    #[error("proof-managed note accumulator reconstructed root differs from persisted root")]
    RootMismatch,
    /// Appending would exceed the depth-32 capacity.
    #[error("proof-managed note accumulator tree is full")]
    TreeFull,
}
fn validate_namespace_v1(
    namespace: PrivacyRuntimeNamespaceV1,
) -> Result<(), ProofManagedAccumulatorErrorV1> {
    namespace
        .validate()
        .map_err(|_| ProofManagedAccumulatorErrorV1::Namespace)?;
    if !matches!(
        namespace.protocol_id(),
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1
            | PrivacyRuntimeProtocolIdV1::PqMaspStarkV1
    ) {
        return Err(ProofManagedAccumulatorErrorV1::Namespace);
    }
    Ok(())
}
fn commitment_leaf_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    commitment: PrivacyCommitmentV1,
    index: usize,
) -> Result<NoteTreeNodeV1, ProofManagedAccumulatorErrorV1> {
    validate_namespace_v1(namespace)?;
    if commitment.is_zero() {
        return Err(ProofManagedAccumulatorErrorV1::ZeroCommitment { index });
    }
    let encoded_namespace = namespace
        .canonical_wire_bytes_v1()
        .map_err(|_| ProofManagedAccumulatorErrorV1::NamespaceEncoding)?;
    let mut hasher = Sha256::new();
    hasher.update(LEAF_DOMAIN_V1);
    hasher.update(
        u64::try_from(encoded_namespace.len())
            .expect("canonical namespace length fits u64")
            .to_be_bytes(),
    );
    hasher.update(encoded_namespace);
    hasher.update(commitment.as_bytes());
    Ok(NoteTreeNodeV1(hasher.finalize().into()))
}
fn restore_frontier_v1(
    tree_size: u64,
    leaf: Option<[u8; 32]>,
    ommers: &[[u8; 32]],
) -> Result<Frontier<NoteTreeNodeV1, TREE_DEPTH_V1>, ProofManagedAccumulatorErrorV1> {
    if tree_size == 0 {
        if leaf.is_some() || !ommers.is_empty() {
            return Err(ProofManagedAccumulatorErrorV1::EmptyShape);
        }
        return Ok(Frontier::empty());
    }
    let leaf = leaf.ok_or(ProofManagedAccumulatorErrorV1::EmptyShape)?;
    Frontier::from_parts(
        Position::from(tree_size - 1),
        NoteTreeNodeV1(leaf),
        ommers.iter().copied().map(NoteTreeNodeV1).collect(),
    )
    .map_err(|_| ProofManagedAccumulatorErrorV1::FrontierShape)
}
fn frontier_parts_v1(
    frontier: Frontier<NoteTreeNodeV1, TREE_DEPTH_V1>,
) -> ProofManagedFrontierPartsV1 {
    let root = PrivacyRootV1::new(frontier.root().0);
    let tree_size = frontier.tree_size();
    let (leaf, ommers) = frontier.take().map_or((None, Vec::new()), |frontier| {
        let (_, leaf, ommers) = frontier.into_parts();
        (
            Some(leaf.0),
            ommers.into_iter().map(|ommer| ommer.0).collect(),
        )
    });
    ProofManagedFrontierPartsV1 {
        tree_size,
        leaf,
        ommers,
        root,
    }
}
/// A proof-only append of one externally funded note. The original ledger
/// frontier is untouched. Only the three certified settlement outputs can be
/// published as its successor.
pub struct PrivateSettlementFundingPathV1 {
    /// Root of the temporary input tree used by the ordinary membership proof.
    pub root: PrivacyRootV1,
    /// Position of the new leaf in the temporary tree.
    pub position: u32,
    /// Authentication path for the new leaf.
    pub path: [[u8; 32]; TREE_DEPTH_V1 as usize],
    leaf: NoteTreeNodeV1,
}

fn path_root(mut node: NoteTreeNodeV1, position: u32, path: &[[u8; 32]]) -> NoteTreeNodeV1 {
    for (height, sibling) in path.iter().enumerate() {
        let sibling = NoteTreeNodeV1(*sibling);
        let level = Level::from(u8::try_from(height).expect("depth-32 level fits u8"));
        node = if position & (1 << height) == 0 {
            NoteTreeNodeV1::combine(level, &node, &sibling)
        } else {
            NoteTreeNodeV1::combine(level, &sibling, &node)
        };
    }
    node
}

/// Rehash an owned path before spending or advancing a wallet checkpoint.
pub(crate) fn verify_proof_managed_path_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    commitment: PrivacyCommitmentV1,
    position: u32,
    path: &[[u8; 32]; TREE_DEPTH_V1 as usize],
    tree_size: u64,
    root: PrivacyRootV1,
) -> Result<(), ProofManagedAccumulatorErrorV1> {
    if u64::from(position) >= tree_size || tree_size > (1_u64 << TREE_DEPTH_V1) {
        return Err(ProofManagedAccumulatorErrorV1::FrontierShape);
    }
    let leaf = commitment_leaf_v1(namespace, commitment, position as usize)?;
    if PrivacyRootV1::new(path_root(leaf, position, path).0) != root {
        return Err(ProofManagedAccumulatorErrorV1::RootMismatch);
    }
    Ok(())
}

impl PrivateSettlementFundingPathV1 {
    /// Update an existing owner's membership path for this single append.
    /// At the highest bit on which the two positions differ, that earlier
    /// leaf's sibling is precisely the subtree now containing the funded leaf.
    ///
    /// # Errors
    /// Rejects a purported previous position outside the original prefix.
    pub fn update_prior_path(
        &self,
        position: u32,
        path: &mut [[u8; 32]; TREE_DEPTH_V1 as usize],
    ) -> Result<(), ProofManagedAccumulatorErrorV1> {
        if position >= self.position {
            return Err(ProofManagedAccumulatorErrorV1::FrontierShape);
        }
        let level = (self.position ^ position).ilog2() as usize;
        path[level] = path_root(self.leaf, self.position, &self.path[..level]).0;
        Ok(())
    }
}

/// Reconstruct a certified frontier and derive the funded note's membership
/// without persisting a free-standing private claim on refundable collateral.
///
/// # Errors
/// Refuses malformed frontiers, invalid commitments or a full tree.
pub fn private_settlement_funding_path_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    tree_size: u64,
    leaf: Option<[u8; 32]>,
    ommers: &[[u8; 32]],
    expected_root: PrivacyRootV1,
    funding: PrivacyCommitmentV1,
) -> Result<PrivateSettlementFundingPathV1, ProofManagedAccumulatorErrorV1> {
    validate_namespace_v1(namespace)?;
    let mut frontier = restore_frontier_v1(tree_size, leaf, ommers)?;
    if PrivacyRootV1::new(frontier.root().0) != expected_root {
        return Err(ProofManagedAccumulatorErrorV1::RootMismatch);
    }
    let position =
        u32::try_from(tree_size).map_err(|_| ProofManagedAccumulatorErrorV1::TreeFull)?;
    let leaf = commitment_leaf_v1(namespace, funding, 0)?;
    if !frontier.append(leaf.clone()) {
        return Err(ProofManagedAccumulatorErrorV1::TreeFull);
    }
    let root = PrivacyRootV1::new(frontier.root().0);
    let path = frontier
        .value()
        .ok_or(ProofManagedAccumulatorErrorV1::FrontierShape)?
        .witness(TREE_DEPTH_V1, |address| {
            Some(NoteTreeNodeV1::empty_root(address.level()))
        })
        .map_err(|_| ProofManagedAccumulatorErrorV1::FrontierShape)?
        .into_iter()
        .map(|node| node.0)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| ProofManagedAccumulatorErrorV1::FrontierShape)?;
    Ok(PrivateSettlementFundingPathV1 {
        root,
        position,
        path,
        leaf,
    })
}

/// Verify a temporary funding append against the leg's retained pool root.
///
/// The same path must open the next empty leaf under the anchor and the
/// funded commitment under the membership root. The canonical prefix at
/// that position has occupied left siblings and empty right siblings.
/// Subsequent appends to the ledger do not change either opening.
///
/// # Errors
/// Rejects invalid namespaces, zero commitments, non-prefix paths or
/// a mismatch with either root.
pub fn verify_private_settlement_funding_path_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    anchor: PrivacyRootV1,
    funding: &iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1,
) -> Result<(), ProofManagedAccumulatorErrorV1> {
    let mut empty = NoteTreeNodeV1::empty_leaf();
    let mut original = empty.clone();
    let mut funded = commitment_leaf_v1(namespace, funding.commitment, 0)?;
    for (height, sibling) in funding.path.iter().enumerate() {
        let level = Level::from(height as u8);
        let sibling = NoteTreeNodeV1(*sibling);
        let sibling_on_right = funding.position & (1 << height) == 0;
        if (sibling == empty) != sibling_on_right {
            return Err(ProofManagedAccumulatorErrorV1::FrontierShape);
        }
        let ascend = |child: &NoteTreeNodeV1| {
            if sibling_on_right {
                NoteTreeNodeV1::combine(level, child, &sibling)
            } else {
                NoteTreeNodeV1::combine(level, &sibling, child)
            }
        };
        original = ascend(&original);
        funded = ascend(&funded);
        empty = NoteTreeNodeV1::combine(level, &empty, &empty);
    }
    if PrivacyRootV1::new(original.0) != anchor || PrivacyRootV1::new(funded.0) != funding.root {
        return Err(ProofManagedAccumulatorErrorV1::RootMismatch);
    }
    Ok(())
}

/// Return the unique depth-32 authentication path for the sole leaf in a
/// canonical proof-managed frontier.
///
/// The helper is crate-private and exists for non-shipping native release
/// fixtures. Keeping it beside `NoteTreeNodeV1::empty_leaf` prevents those
/// fixtures from carrying a second copy of the consensus empty-node schedule.
#[cfg(any(test, feature = "privacy-release-evidence"))]
pub(crate) fn canonical_single_leaf_authentication_path_v1() -> [[u8; 32]; TREE_DEPTH_V1 as usize] {
    let mut empty = NoteTreeNodeV1::empty_leaf();
    core::array::from_fn(|level| {
        let sibling = empty.0;
        empty = NoteTreeNodeV1::combine(
            Level::from(u8::try_from(level).expect("depth-32 level fits u8")),
            &empty,
            &empty,
        );
        sibling
    })
}
/// Construct the unique frontier for a complete ordered genesis set.
///
/// # Errors
///
/// Rejects an empty set, zero commitment, malformed/cross-protocol namespace,
/// or a set that exceeds the depth-32 tree.
#[doc(hidden)]
pub fn build_proof_managed_frontier_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    commitments: &[PrivacyCommitmentV1],
) -> Result<ProofManagedFrontierPartsV1, ProofManagedAccumulatorErrorV1> {
    validate_namespace_v1(namespace)?;
    if commitments.is_empty() {
        return Err(ProofManagedAccumulatorErrorV1::EmptyCommitments);
    }
    let mut frontier = Frontier::empty();
    let mut seen = BTreeSet::new();
    for (index, commitment) in commitments.iter().copied().enumerate() {
        if !seen.insert(commitment) {
            return Err(ProofManagedAccumulatorErrorV1::DuplicateCommitment { index });
        }
        let leaf = commitment_leaf_v1(namespace, commitment, index)?;
        if !frontier.append(leaf) {
            return Err(ProofManagedAccumulatorErrorV1::TreeFull);
        }
    }
    Ok(frontier_parts_v1(frontier))
}
/// Reconstruct and authenticate a persisted compact frontier.
///
/// # Errors
///
/// Rejects a malformed namespace/frontier or a substituted root.
#[doc(hidden)]
pub fn validate_proof_managed_frontier_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    tree_size: u64,
    leaf: Option<[u8; 32]>,
    ommers: &[[u8; 32]],
    expected_root: PrivacyRootV1,
) -> Result<(), ProofManagedAccumulatorErrorV1> {
    validate_namespace_v1(namespace)?;
    let frontier = restore_frontier_v1(tree_size, leaf, ommers)?;
    if PrivacyRootV1::new(frontier.root().0) != expected_root {
        return Err(ProofManagedAccumulatorErrorV1::RootMismatch);
    }
    Ok(())
}
/// Append public output commitments in their exact statement order.
///
/// # Errors
///
/// Rejects a malformed persisted frontier, empty/zero output set, substituted
/// root, or capacity exhaustion.
#[doc(hidden)]
pub fn append_proof_managed_commitments_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    tree_size: u64,
    leaf: Option<[u8; 32]>,
    ommers: &[[u8; 32]],
    expected_root: PrivacyRootV1,
    output_commitments: &[PrivacyCommitmentV1],
) -> Result<ProofManagedFrontierPartsV1, ProofManagedAccumulatorErrorV1> {
    validate_namespace_v1(namespace)?;
    if output_commitments.is_empty() {
        return Err(ProofManagedAccumulatorErrorV1::EmptyCommitments);
    }
    let mut frontier = restore_frontier_v1(tree_size, leaf, ommers)?;
    if PrivacyRootV1::new(frontier.root().0) != expected_root {
        return Err(ProofManagedAccumulatorErrorV1::RootMismatch);
    }
    let mut seen = BTreeSet::new();
    for (index, commitment) in output_commitments.iter().copied().enumerate() {
        if !seen.insert(commitment) {
            return Err(ProofManagedAccumulatorErrorV1::DuplicateCommitment { index });
        }
        let leaf = commitment_leaf_v1(namespace, commitment, index)?;
        if !frontier.append(leaf) {
            return Err(ProofManagedAccumulatorErrorV1::TreeFull);
        }
    }
    Ok(frontier_parts_v1(frontier))
}

#[cfg(any(test, feature = "test-utils"))]
/// Plan the canonical two-origin-note bootstrap and one ordered output append.
///
/// The ledger requires genesis commitments to be strictly increasing.  Wallet
/// input slots, however, are semantic and need not already be ordered.  This
/// helper sorts only the public origin set, returns membership paths aligned
/// with the original input slots, and advances the exact compact frontier with
/// the supplied output commitments.
///
/// # Errors
///
/// Rejects zero/duplicate commitments, malformed namespaces, duplicate output
/// commitments, or an accumulator capacity failure.
pub(crate) fn plan_two_leaf_proof_managed_transition_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    input_commitments: [PrivacyCommitmentV1; 2],
    output_commitments: &[PrivacyCommitmentV1],
) -> Result<ProofManagedTwoLeafPlanV1, ProofManagedAccumulatorErrorV1> {
    let inputs = plan_two_leaf_proof_managed_inputs_v1(namespace, input_commitments)?;
    let origin = inputs.origin;
    let successor = append_proof_managed_commitments_v1(
        namespace,
        origin.tree_size,
        origin.leaf,
        &origin.ommers,
        origin.root,
        output_commitments,
    )?;
    Ok(ProofManagedTwoLeafPlanV1 {
        initial_commitments: inputs.initial_commitments,
        input_positions: inputs.input_positions,
        authentication_paths: inputs.authentication_paths,
        old_root: origin.root,
        new_root: successor.root,
    })
}

#[cfg(any(test, feature = "test-utils"))]
/// Plan original two-note membership without pretending an output append occurred.
/// # Errors
/// Invalid namespace, zero/duplicate original commitments or canonical frontier refusal.
pub(crate) fn plan_two_leaf_proof_managed_inputs_v1(
    namespace: PrivacyRuntimeNamespaceV1,
    input_commitments: [PrivacyCommitmentV1; 2],
) -> Result<ProofManagedTwoLeafInputsV1, ProofManagedAccumulatorErrorV1> {
    let mut initial_commitments = input_commitments;
    initial_commitments.sort_unstable();
    let origin = build_proof_managed_frontier_v1(namespace, &initial_commitments)?;

    let leaves = [
        commitment_leaf_v1(namespace, initial_commitments[0], 0)?,
        commitment_leaf_v1(namespace, initial_commitments[1], 1)?,
    ];
    let mut empty = NoteTreeNodeV1::empty_leaf();
    let empty_roots: [[u8; 32]; TREE_DEPTH_V1 as usize] = core::array::from_fn(|level| {
        let current = empty.0;
        empty = NoteTreeNodeV1::combine(
            Level::from(u8::try_from(level).expect("depth-32 level fits u8")),
            &empty,
            &empty,
        );
        current
    });
    let ordered_paths = [
        core::array::from_fn(|level| {
            if level == 0 {
                leaves[1].0
            } else {
                empty_roots[level]
            }
        }),
        core::array::from_fn(|level| {
            if level == 0 {
                leaves[0].0
            } else {
                empty_roots[level]
            }
        }),
    ];
    let input_positions =
        input_commitments.map(|commitment| u32::from(commitment != initial_commitments[0]));
    let authentication_paths = input_commitments.map(|commitment| {
        if commitment == initial_commitments[0] {
            ordered_paths[0]
        } else {
            ordered_paths[1]
        }
    });
    Ok(ProofManagedTwoLeafInputsV1 {
        initial_commitments,
        input_positions,
        authentication_paths,
        origin,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::privacy::{
        PrivacyNamespaceScopeV1, PrivacyPoolIdV1, PrivacyPoolNamespaceV1,
        PrivacyPoolProgramNamespaceV1, PrivacyProgramIdV1,
    };
    fn commitment(byte: u8) -> PrivacyCommitmentV1 {
        PrivacyCommitmentV1::new([byte; 32])
    }
    fn pq_namespace() -> PrivacyRuntimeNamespaceV1 {
        PrivacyRuntimeNamespaceV1::new(
            PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
            PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
                pool_id: PrivacyPoolIdV1::new([0x31; 32]),
            }),
        )
    }
    fn ivm_namespace() -> PrivacyRuntimeNamespaceV1 {
        PrivacyRuntimeNamespaceV1::new(
            PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
                pool_id: PrivacyPoolIdV1::new([0x41; 32]),
                program_id: PrivacyProgramIdV1::new([0x42; 32]),
            }),
        )
    }
    #[test]
    fn account_funding_append_binds_the_retained_prefix_and_both_roots() {
        use ProofManagedAccumulatorErrorV1::{FrontierShape, RootMismatch};
        use iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1;

        let namespace = ivm_namespace();
        let mut frontier = build_proof_managed_frontier_v1(namespace, &[commitment(1)]).unwrap();
        for value in 2..=18 {
            let anchor = frontier.root;
            let next = commitment(value);
            let temporary = private_settlement_funding_path_v1(
                namespace,
                frontier.tree_size,
                frontier.leaf,
                &frontier.ommers,
                anchor,
                next,
            )
            .unwrap();
            let funding = PrivateSettlementFundingRootV1 {
                batch_digest: iroha_crypto::Hash::new([0x41]),
                commitment: next,
                retirement_nonce: [0x43; 32],
                root: temporary.root,
                position: temporary.position,
                path: temporary.path,
            };
            frontier = append_proof_managed_commitments_v1(
                namespace,
                frontier.tree_size,
                frontier.leaf,
                &frontier.ommers,
                anchor,
                &[commitment(value + 32)],
            )
            .unwrap();
            let verify = |candidate: &PrivateSettlementFundingRootV1| {
                verify_private_settlement_funding_path_v1(namespace, anchor, candidate)
            };
            assert_eq!(verify(&funding), Ok(()));
            assert_eq!(
                verify_private_settlement_funding_path_v1(namespace, frontier.root, &funding),
                Err(RootMismatch)
            );
            assert_eq!(
                verify(&PrivateSettlementFundingRootV1 {
                    root: frontier.root,
                    ..funding
                }),
                Err(RootMismatch)
            );
            assert_eq!(
                verify(&PrivateSettlementFundingRootV1 {
                    commitment: commitment(value + 32),
                    ..funding
                }),
                Err(RootMismatch)
            );
            assert_eq!(
                verify(&PrivateSettlementFundingRootV1 {
                    position: funding.position ^ 1,
                    ..funding
                }),
                Err(FrontierShape)
            );
            let mut altered = funding;
            altered.path[31][0] ^= 1;
            assert_eq!(verify(&altered), Err(FrontierShape));
            let left = funding.position.trailing_zeros() as usize;
            altered = funding;
            altered.path[left][0] ^= 1;
            assert_eq!(verify(&altered), Err(RootMismatch));
            altered.path[left] = NoteTreeNodeV1::empty_root(Level::from(left as u8)).0;
            assert_eq!(verify(&altered), Err(FrontierShape));
        }
    }
    #[test]
    fn account_funding_overlay_rewrites_exactly_the_changed_prior_subtree() {
        let namespace = ivm_namespace();
        let mut frontier = build_proof_managed_frontier_v1(namespace, &[commitment(1)]).unwrap();
        let mut previous = Vec::new();
        for value in 2..=18 {
            let next = commitment(value);
            let temporary = private_settlement_funding_path_v1(
                namespace,
                frontier.tree_size,
                frontier.leaf,
                &frontier.ommers,
                frontier.root,
                next,
            )
            .unwrap();
            let successor = append_proof_managed_commitments_v1(
                namespace,
                frontier.tree_size,
                frontier.leaf,
                &frontier.ommers,
                frontier.root,
                &[next],
            )
            .unwrap();
            assert_eq!(temporary.root, successor.root);
            for (position, leaf, path) in &mut previous {
                temporary.update_prior_path(*position, path).unwrap();
                let mut node = commitment_leaf_v1(namespace, *leaf, 0).unwrap();
                for (level, sibling) in path.iter().enumerate() {
                    let sibling = NoteTreeNodeV1(*sibling);
                    let level_id = Level::from(level as u8);
                    node = if *position & (1 << level) == 0 {
                        NoteTreeNodeV1::combine(level_id, &node, &sibling)
                    } else {
                        NoteTreeNodeV1::combine(level_id, &sibling, &node)
                    };
                }
                assert_eq!(node.0, *successor.root.as_bytes());
            }
            let mut path = temporary.path;
            assert!(
                temporary
                    .update_prior_path(temporary.position, &mut path)
                    .is_err()
            );
            previous.push((temporary.position, next, temporary.path));
            frontier = successor;
        }
    }
    #[test]
    fn compact_frontier_round_trips_and_advances_in_order() {
        for (namespace, expected_origin, expected_successor) in [
            (
                pq_namespace(),
                "2bd2034e6ff160bb58284113396dfe267150d8b3457106452b3bbe1183920193",
                "13156e8af8ecf533b342ff01b14f2e4b74d6a6694e874332947a3384adace9a8",
            ),
            (
                ivm_namespace(),
                "b8ae846db865b4f4bb7d03182c281ea9df51f0bcc32d8a493b60ae700bda98e6",
                "5b21783a03f4660f596ad3abaf34cca1601f33d4179af7985a12d9c66b09c000",
            ),
        ] {
            let origin =
                build_proof_managed_frontier_v1(namespace, &[commitment(1), commitment(2)])
                    .expect("canonical origin");
            assert_eq!(origin.tree_size, 2);
            validate_proof_managed_frontier_v1(
                namespace,
                origin.tree_size,
                origin.leaf,
                &origin.ommers,
                origin.root,
            )
            .expect("origin frontier authenticates");
            let successor = append_proof_managed_commitments_v1(
                namespace,
                origin.tree_size,
                origin.leaf,
                &origin.ommers,
                origin.root,
                &[commitment(3), commitment(4)],
            )
            .expect("canonical append");
            assert_eq!(hex::encode(origin.root.as_bytes()), expected_origin);
            assert_eq!(hex::encode(successor.root.as_bytes()), expected_successor);
            assert_eq!(successor.tree_size, 4);
            assert_ne!(successor.root, origin.root);
            validate_proof_managed_frontier_v1(
                namespace,
                successor.tree_size,
                successor.leaf,
                &successor.ommers,
                successor.root,
            )
            .expect("successor frontier authenticates");
            let reversed =
                build_proof_managed_frontier_v1(namespace, &[commitment(2), commitment(1)])
                    .expect("ordered alternate origin");
            assert_ne!(reversed.root, origin.root);
        }
    }

    #[test]
    fn two_leaf_plan_sorts_governance_origin_but_preserves_input_witness_order() {
        let namespace = ivm_namespace();
        let plan = plan_two_leaf_proof_managed_transition_v1(
            namespace,
            [commitment(2), commitment(1)],
            &[commitment(3), commitment(4), commitment(5)],
        )
        .expect("two-leaf transition");
        assert_eq!(plan.initial_commitments, [commitment(1), commitment(2)]);
        assert_eq!(plan.input_positions, [1, 0]);
        assert_ne!(plan.old_root, plan.new_root);
        let inputs =
            plan_two_leaf_proof_managed_inputs_v1(namespace, [commitment(2), commitment(1)])
                .unwrap();
        assert_eq!(inputs.initial_commitments, plan.initial_commitments);
        assert_eq!(inputs.input_positions, plan.input_positions);
        assert_eq!(inputs.authentication_paths, plan.authentication_paths);
        assert_eq!(inputs.origin.root, plan.old_root);
        assert!(
            matches!(
                plan_two_leaf_proof_managed_transition_v1(
                    namespace,
                    [commitment(2), commitment(1)],
                    &[]
                ),
                Err(ProofManagedAccumulatorErrorV1::EmptyCommitments)
            ),
            "membership planning must not relax an actual output transition"
        );

        for (input_index, (input, input_position)) in [commitment(2), commitment(1)]
            .into_iter()
            .zip(plan.input_positions)
            .enumerate()
        {
            let mut current = commitment_leaf_v1(namespace, input, 0).expect("input leaf");
            let mut position = u64::from(input_position);
            for (level, sibling) in plan.authentication_paths[input_index].iter().enumerate() {
                let sibling = NoteTreeNodeV1(*sibling);
                current = if position & 1 == 0 {
                    NoteTreeNodeV1::combine(
                        Level::from(u8::try_from(level).expect("level fits u8")),
                        &current,
                        &sibling,
                    )
                } else {
                    NoteTreeNodeV1::combine(
                        Level::from(u8::try_from(level).expect("level fits u8")),
                        &sibling,
                        &current,
                    )
                };
                position >>= 1;
            }
            assert_eq!(PrivacyRootV1::new(current.0), plan.old_root);
        }
    }
    #[test]
    fn protocol_and_namespace_are_cryptographically_separated() {
        let commitments = [commitment(7), commitment(8)];
        let pq =
            build_proof_managed_frontier_v1(pq_namespace(), &commitments).expect("PQ frontier");
        let ivm =
            build_proof_managed_frontier_v1(ivm_namespace(), &commitments).expect("IVM frontier");
        assert_ne!(pq.root, ivm.root);
        let other_pq = PrivacyRuntimeNamespaceV1::new(
            PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
            PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
                pool_id: PrivacyPoolIdV1::new([0x32; 32]),
            }),
        );
        let other =
            build_proof_managed_frontier_v1(other_pq, &commitments).expect("other PQ frontier");
        assert_ne!(pq.root, other.root);
    }
    #[test]
    fn malformed_frontiers_and_commitments_fail_closed() {
        let namespace = pq_namespace();
        assert_eq!(
            build_proof_managed_frontier_v1(namespace, &[]),
            Err(ProofManagedAccumulatorErrorV1::EmptyCommitments)
        );
        assert_eq!(
            build_proof_managed_frontier_v1(namespace, &[PrivacyCommitmentV1::new([0; 32])]),
            Err(ProofManagedAccumulatorErrorV1::ZeroCommitment { index: 0 })
        );
        assert_eq!(
            build_proof_managed_frontier_v1(namespace, &[commitment(1), commitment(1)]),
            Err(ProofManagedAccumulatorErrorV1::DuplicateCommitment { index: 1 })
        );
        let origin = build_proof_managed_frontier_v1(namespace, &[commitment(1), commitment(2)])
            .expect("canonical origin");
        let mut wrong_root = origin.root;
        wrong_root.0[0] ^= 1;
        assert_eq!(
            validate_proof_managed_frontier_v1(
                namespace,
                origin.tree_size,
                origin.leaf,
                &origin.ommers,
                wrong_root,
            ),
            Err(ProofManagedAccumulatorErrorV1::RootMismatch)
        );
        assert_eq!(
            validate_proof_managed_frontier_v1(namespace, 0, Some([1; 32]), &[], origin.root),
            Err(ProofManagedAccumulatorErrorV1::EmptyShape)
        );
        assert_eq!(
            validate_proof_managed_frontier_v1(namespace, 1, None, &[], origin.root),
            Err(ProofManagedAccumulatorErrorV1::EmptyShape)
        );
        assert_eq!(
            append_proof_managed_commitments_v1(
                namespace,
                origin.tree_size,
                origin.leaf,
                &origin.ommers,
                origin.root,
                &[],
            ),
            Err(ProofManagedAccumulatorErrorV1::EmptyCommitments)
        );
        assert_eq!(
            append_proof_managed_commitments_v1(
                namespace,
                origin.tree_size,
                origin.leaf,
                &origin.ommers,
                origin.root,
                &[commitment(3), commitment(3)],
            ),
            Err(ProofManagedAccumulatorErrorV1::DuplicateCommitment { index: 1 })
        );
        let mut substituted_predecessor = origin.root;
        substituted_predecessor.0[31] ^= 1;
        assert_eq!(
            append_proof_managed_commitments_v1(
                namespace,
                origin.tree_size,
                origin.leaf,
                &origin.ommers,
                substituted_predecessor,
                &[commitment(3)],
            ),
            Err(ProofManagedAccumulatorErrorV1::RootMismatch)
        );
        let full_tree_size = 1_u64 << TREE_DEPTH_V1;
        let full_leaf = Some([0xA5; 32]);
        let full_ommers = vec![[0x5A; 32]; usize::from(TREE_DEPTH_V1)];
        let full_frontier =
            restore_frontier_v1(full_tree_size, full_leaf, &full_ommers).expect("full frontier");
        let full_root = PrivacyRootV1::new(full_frontier.root().0);
        assert_eq!(
            append_proof_managed_commitments_v1(
                namespace,
                full_tree_size,
                full_leaf,
                &full_ommers,
                full_root,
                &[commitment(9)],
            ),
            Err(ProofManagedAccumulatorErrorV1::TreeFull)
        );
        assert_eq!(
            validate_proof_managed_frontier_v1(
                namespace,
                full_tree_size + 1,
                full_leaf,
                &full_ommers,
                full_root,
            ),
            Err(ProofManagedAccumulatorErrorV1::FrontierShape)
        );
    }
}
