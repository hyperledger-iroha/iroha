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
    validate_with(block, root_scope, || None)
}

/// Reuse only the measured certificate-free graph that became this staged allocation.
pub(super) fn validate_for_append(
    block: &iroha_data_model::block::SharedSignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared: Option<&super::PreparedWireIdentity>,
) -> Result<(u64, iroha_crypto::Hash), Attempt<io::Error>> {
    validate_with(block, root_scope, || {
        prepared.and_then(|owner| owner.for_block(block))
    })
}

fn validate_with(
    block: &SignedBlock,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    prepared_identity: impl Fn() -> Option<(u64, Hash)>,
) -> Result<(u64, iroha_crypto::Hash), Attempt<io::Error>> {
    let invalid = |message: &'static str| io::Error::new(io::ErrorKind::InvalidData, message);
    let certificate = block
        .commit_certificate()
        .ok_or_else(|| invalid("executed block has no result certificate"))?;
    if !block.has_results() {
        return Err(invalid("certified block has no execution results").into());
    }
    let checked_inputs = if prepared_identity().is_some() {
        // The witness checked every output leaf and internal node before its sole
        // certificate-only move. Recheck the proposal and all row/policy/fee
        // structure, including their original fallible codecs. On this exact
        // graph the proposal commitments are unchanged, so a structural error
        // has the same InvalidLayout owner as validate_attached_output_merkle.
        block
            .validate_execution_result_structure()
            .map_err(|reason| {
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
    let (len, hash) = match prepared_identity() {
        Some(identity) => identity,
        None => block
            .executed_block_wire_identity()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    };
    let input_commitment = || {
        if let Some(read) = checked_inputs {
            return read();
        }
        // The structural check above recomputed this header root from all actual inputs.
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
    Ok((len, hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_allocation::AllocationBudget;
    use iroha_data_model::{
        block::{SharedSignedBlock, decode_framed_signed_block},
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    #[test]
    fn witnessed_merkle_validation_matches_full_validation_on_certified_outputs() {
        let fixture = NativeFinalityFixture::new();
        let wire = &fixture.latest().block_wire;
        let block = decode_framed_signed_block(wire).unwrap();
        let scope = fixture.root_scope();
        let identity = validate(&block, scope).unwrap();
        let budget = AllocationBudget::new(SharedSignedBlock::allocation_layout().size());
        let shared = SharedSignedBlock::reserve(&budget)
            .unwrap()
            .initialize(block);
        assert_eq!(validate_for_append(&shared, scope, None).unwrap(), identity);
        assert_eq!(
            validate_with(&shared, scope, || Some(identity)).unwrap(),
            identity
        );
        assert_eq!(shared.encode_wire().unwrap(), *wire);

        // Prepared roots carry no authority over the independently certified wire.
        let wrong = (identity.0, Hash::new(b"another execution"));
        let error = validate_with(&shared, scope, || Some(wrong)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("executed block differs from its certified result commitment")
        );
    }
}
