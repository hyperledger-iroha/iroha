//! Construct both inclusion proofs for an independently verified block output.

use eyre::{Result, eyre};
use iroha_data_model::{block::SignedBlock, query::CommittedTransaction};

pub fn evidence(block: &SignedBlock, index: u32) -> Result<CommittedTransaction> {
    let entrypoint = block
        .network_entrypoint_at(index as usize)
        .ok_or_else(|| eyre!("input absent"))?
        .clone();
    let (output_index, _) = block
        .network_output_at(index)
        .ok_or_else(|| eyre!("output absent"))?;
    let output = block.execution_outputs()[output_index as usize].clone();
    Ok(CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint,
        entrypoint_proof: block
            .network_input_proof(index)
            .ok_or_else(|| eyre!("input proof absent"))?,
        output_hash: iroha_crypto::HashOf::new(&output),
        output,
        output_proof: block
            .output_proof(output_index)
            .ok_or_else(|| eyre!("output proof absent"))?,
    })
}
