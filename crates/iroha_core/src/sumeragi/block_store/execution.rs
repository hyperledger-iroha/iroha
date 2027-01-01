//! Bind the exact executed block, including all outputs, to its certified result preimage.
use crate::execution_attempt::ExecutionAttemptError as Attempt;
use iroha_crypto::{Hash, MerkleError, MerkleTreeCommitment};
use iroha_data_model::{
    block::SignedBlock,
    sumeragi_finality::{CertifiedResultError, CertifiedResultV1, CommitmentError},
};
use std::{io, num::NonZeroU64};

pub(super) fn validate(
    block: &SignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
) -> Result<(u64, iroha_crypto::Hash), Attempt<io::Error>> {
    validate_with(block, root_scope, || None).map(|validated| validated.identity)
}

/// Certified identity and whether both validation passes used the original seal.
#[derive(Debug)]
pub(super) struct AppendValidation {
    /// Exact certificate-free length and hash verified against the preimage.
    pub(super) identity: (u64, Hash),
    /// A successful remeasurement still requires the ordinary stored writer.
    pub(super) original: bool,
}

/// Reuse only the measured certificate-free graph that became this staged allocation.
pub(super) fn validate_for_append(
    block: &iroha_data_model::block::SharedSignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared: Option<&super::PreparedWireIdentity>,
) -> Result<AppendValidation, Attempt<io::Error>> {
    validate_with(block, root_scope, || {
        prepared.and_then(|owner| owner.for_append(block))
    })
}

fn validate_with(
    block: &SignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared_identity: impl Fn() -> Option<((u64, Hash), bool)>,
) -> Result<AppendValidation, Attempt<io::Error>> {
    let invalid = |message: &'static str| io::Error::new(io::ErrorKind::InvalidData, message);
    let certificate = block
        .commit_certificate()
        .ok_or_else(|| invalid("executed block has no result certificate"))?;
    if !block.has_results() {
        return Err(invalid("certified block has no execution results").into());
    }
    let structure_source = prepared_identity();
    let checked_inputs = if let Some((_, original_inputs)) = structure_source {
        // Only the still-attached original had its input root and routing
        // hash checked by OutputProposal::install on this exact graph.
        // Always recheck the other commitments, every row, fee and policy.
        let structure = if original_inputs {
            block.validate_execution_result_after_checked_inputs()
        } else {
            block.validate_execution_result_structure()
        };
        structure.map_err(|reason| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                MerkleError::InvalidLayout(reason),
            )
        })?;
        None
    } else {
        Some(
            block
                .validate_finality_merkle_commitments()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        )
    };
    // The owning decoder enforces the finite result-preimage ceiling and input-derived
    // cumulative decode budgets. No schedule decoded here selects availability authority.
    let result = CertifiedResultV1::decode(certificate.result_preimage(), root_scope.into())
        .map_err(|error| {
            if let CertifiedResultError::Body(CommitmentError::Resource(resource)) = error {
                if !cfg!(all(test, sumeragi_core_mutation = "HC20")) {
                    #[cfg(all(test, sumeragi_core_mutation = "HC24"))]
                    return io::Error::new(
                        io::ErrorKind::WouldBlock,
                        CommitmentError::Resource(resource),
                    )
                    .into();
                    #[cfg(not(all(test, sumeragi_core_mutation = "HC24")))]
                    return crate::execution_attempt::canonical_decode_attempt_error(
                        resource,
                        |resource| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                CommitmentError::Resource(resource),
                            )
                        },
                    );
                }
                return io::Error::new(
                    io::ErrorKind::InvalidData,
                    CommitmentError::Resource(resource),
                )
                .into();
            }
            io::Error::new(io::ErrorKind::InvalidData, error).into()
        })?;
    let timestamp_ms = u64::try_from(block.header().creation_time().as_millis())
        .map_err(|_| invalid("block time exceeds u64 milliseconds"))?;
    result
        .check_block(block.header().height().get(), timestamp_ms)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let result = result.commitment();
    let wire_source = prepared_identity();
    let (len, hash) = match wire_source {
        Some((identity, _)) => identity,
        None => block
            .executed_block_wire_identity()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    };
    let input_commitment = || {
        if let Some(read) = checked_inputs {
            return read();
        }
        // The original seal or the structural check recomputed this exact header root.
        let count = NonZeroU64::new(u64::try_from(block.network_entrypoint_count()).ok()?)?;
        Some(MerkleTreeCommitment::new(
            block.header().merkle_root()?,
            count,
        ))
    };
    if result.height != block.header().height().get()
        || result.execution.executed_block_wire_len != len
        || result.execution.executed_block_wire_hash != hash
        || result.execution.transaction_input_commitment != input_commitment()
        || result.execution.transaction_output_commitment != block.output_merkle_commitment()
    {
        return Err(invalid("executed block differs from its certified result commitment").into());
    }
    let identity = (len, hash);
    Ok(AppendValidation {
        identity,
        original: structure_source == Some((identity, true)) && wire_source == structure_source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_allocation::AllocationBudget;
    use iroha_data_model::{
        block::{SharedSignedBlock, decode_framed_signed_block},
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    impl super::super::KuraBlockStore {
        /// Isolate the actual append validation from independent Kura index checks.
        pub(in crate::sumeragi) fn assert_append_traversals(
            &self,
            block: &SharedSignedBlock,
            prepared: &super::super::PreparedWireIdentity,
            expected: usize,
        ) {
            let reference = validate(block, self.root_scope).unwrap();
            let _ = SignedBlock::take_input_traversals_for_tests();
            let validated = validate_for_append(block, self.root_scope, Some(prepared)).unwrap();
            assert_eq!(validated.identity, reference);
            assert_eq!(validated.original, expected == 0);
            assert_eq!(SignedBlock::take_input_traversals_for_tests(), expected);
        }
    }

    /// Received blocks and remeasurements must traverse the inputs even if
    /// their certified wire identity equals that of a retained execution.
    #[test]
    fn witnessed_merkle_validation_matches_full_validation_on_certified_outputs() {
        let fixture = NativeFinalityFixture::new();
        let wire = &fixture.latest().block_wire;
        let block = decode_framed_signed_block(wire).unwrap();
        let scope = fixture.root_scope();
        let _ = SignedBlock::take_input_traversals_for_tests();
        let identity = validate(&block, scope).unwrap();
        assert_eq!(SignedBlock::take_input_traversals_for_tests(), 1);
        let budget = AllocationBudget::new(SharedSignedBlock::allocation_layout().size());
        let shared = SharedSignedBlock::reserve(&budget)
            .unwrap()
            .initialize(block);
        let received = validate_for_append(&shared, scope, None).unwrap();
        assert_eq!(received.identity, identity);
        assert!(!received.original);
        assert_eq!(SignedBlock::take_input_traversals_for_tests(), 1);
        for original in [false, true] {
            let validated = validate_with(&shared, scope, || Some((identity, original))).unwrap();
            assert_eq!(validated.identity, identity);
            assert_eq!(validated.original, original);
            assert_eq!(
                SignedBlock::take_input_traversals_for_tests(),
                usize::from(!original)
            );
        }
        // Losing either check independently disallows result reuse even
        // when the other check and the full remeasurement agree.
        for first in [false, true] {
            let original = std::cell::Cell::new(first);
            let mixed = validate_with(&shared, scope, || {
                original.replace(!first).then_some((identity, true))
            })
            .unwrap();
            assert_eq!(mixed.identity, identity);
            assert!(!mixed.original);
        }
        assert_eq!(shared.encode_wire().unwrap(), *wire);

        // Prepared roots carry no authority over the independently certified wire.
        let wrong = (identity.0, Hash::new(b"another execution"));
        let error = validate_with(&shared, scope, || Some((wrong, true))).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("executed block differs from its certified result commitment")
        );
    }
}
