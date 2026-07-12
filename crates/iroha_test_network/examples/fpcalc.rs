use iroha_core::sumeragi::consensus::{
    PERMISSIONED_TAG, compute_consensus_fingerprint_from_params,
};
use iroha_data_model::{
    block::consensus::ConsensusGenesisParams, parameter::system::Parameters, prelude::ChainId,
};

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn main() {
    let chain: ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let default_params = Parameters::default();
    let baseline = ConsensusGenesisParams {
        block_time_ms: 333,
        block_max_transactions: 10,
        epoch_length_blocks: 0,
        npos: None,
        protocol_version: 2,
        round_timeout_ms: 10_000,
        v2_context: Some(
            iroha_data_model::block::consensus_v2::SumeragiV2GenesisContextParameters::recommended(
            ),
        ),
    };
    let default_like = ConsensusGenesisParams {
        block_time_ms: default_params.sumeragi().block_time_ms(),
        block_max_transactions: default_params.block().max_transactions().get(),
        epoch_length_blocks: 0,
        npos: None,
        protocol_version: 2,
        round_timeout_ms: 10_000,
        v2_context: Some(
            iroha_data_model::block::consensus_v2::SumeragiV2GenesisContextParameters::recommended(
            ),
        ),
    };

    let scenarios = [
        ("actual", baseline.clone()),
        ("default_params", default_like.clone()),
        (
            "actual_time_default_block_max",
            ConsensusGenesisParams {
                block_max_transactions: default_params.block().max_transactions().get(),
                ..baseline.clone()
            },
        ),
        (
            "default_time_actual_block_max",
            ConsensusGenesisParams {
                block_time_ms: default_params.sumeragi().block_time_ms(),
                ..baseline
            },
        ),
    ];

    for (label, params) in scenarios {
        let fp = compute_consensus_fingerprint_from_params(&chain, &params, PERMISSIONED_TAG);
        println!("{label}: fp=0x{}", hex(&fp));
    }
}
