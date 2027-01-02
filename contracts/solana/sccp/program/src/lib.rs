//! SCCP v1 destination for Taira XOR on Solana (`specs/sccp_solana.md`).
pub mod bls;
pub mod error;
pub mod machine;
pub mod processor;
pub mod state;
pub mod wire;

#[cfg(not(feature = "no-entrypoint"))]
solana_program::entrypoint!(process_instruction);

#[cfg(not(feature = "no-entrypoint"))]
fn process_instruction(
    program: &solana_program::pubkey::Pubkey,
    accounts: &[solana_program::account_info::AccountInfo],
    data: &[u8],
) -> solana_program::entrypoint::ProgramResult {
    processor::process(program, accounts, data)
}
