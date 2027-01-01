//! Whether a Solana program is final, and which code it runs.
//!
//! Whoever may upgrade the program could mint without a certificate. So a route counts only if
//! its program has no upgrade authority and runs the expected code.

use std::fmt;

use iroha_sccp::solana::member::SolanaAccountV1;
use sha2::{Digest as _, Sha256};

use super::{
    SolanaClient,
    addresses::{self, UPGRADEABLE_LOADER},
};
use crate::http::RpcError;

/// Bytes of a program account: its kind and the address of its data.
const PROGRAM_BYTES: usize = 4 + 32;
/// Bytes before the code: the kind, the slot of the deployment and the upgrade authority.
const CODE_OFFSET: usize = 4 + 8 + 1 + 32;
/// Where the account says if there is an upgrade authority.
const AUTHORITY: usize = 4 + 8;

/// Why a program is not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaProgramError {
    /// The accounts are no program of the upgradeable loader.
    NoProgram,
    /// Somebody may still replace the code.
    Upgradeable,
}

impl fmt::Display for SolanaProgramError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoProgram => "the account is no Solana program",
            Self::Upgradeable => "the Solana program still has an upgrade authority",
        })
    }
}

impl std::error::Error for SolanaProgramError {}

/// SHA-256 of a program file or of deployed code without the zero bytes at its end. The loader
/// fills an account that is larger than the program with zeros.
#[must_use]
pub fn code_hash(code: &[u8]) -> [u8; 32] {
    let end = code
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |last| last + 1);
    Sha256::digest(&code[..end]).into()
}

/// The hash of a final program's code, from its account and the account at `data_address`.
///
/// # Errors
///
/// Any [`SolanaProgramError`].
pub fn final_code(
    program: &SolanaAccountV1,
    data_address: &[u8; 32],
    data: &SolanaAccountV1,
) -> Result<[u8; 32], SolanaProgramError> {
    let named = program.data.len() == PROGRAM_BYTES
        && program.data[..4] == 2_u32.to_le_bytes()
        && program.data[4..] == *data_address;
    let owned = program.owner == UPGRADEABLE_LOADER && data.owner == UPGRADEABLE_LOADER;
    if !named || !owned || data.data.len() <= CODE_OFFSET || data.data[..4] != 3_u32.to_le_bytes() {
        return Err(SolanaProgramError::NoProgram);
    }
    if data.data[AUTHORITY] != 0 {
        return Err(SolanaProgramError::Upgradeable);
    }
    Ok(code_hash(&data.data[CODE_OFFSET..]))
}

impl SolanaClient {
    /// The [`code_hash`] of `program`, if it is final. `None` means that there is no account.
    ///
    /// # Errors
    ///
    /// Any [`RpcError`]; the inner result is the program's own fault.
    pub fn final_program(
        &self,
        program: &[u8; 32],
    ) -> Result<Option<Result<[u8; 32], SolanaProgramError>>, RpcError> {
        let Some(data_address) = addresses::program_data(program) else {
            return Ok(None);
        };
        let (Some(account), Some(data)) = (self.account(program)?, self.account(&data_address)?)
        else {
            return Ok(None);
        };
        Ok(Some(final_code(&account, &data_address, &data)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: [u8; 32] = [7; 32];

    fn accounts(authority: u8) -> (SolanaAccountV1, SolanaAccountV1) {
        let account = |fields: &[&[u8]]| SolanaAccountV1 {
            owner: UPGRADEABLE_LOADER,
            data: fields.concat(),
        };
        (
            account(&[&[2, 0, 0, 0], &DATA]),
            account(&[&[3, 0, 0, 0], &[9; 8], &[authority], &[1; 32], b"code\0\0"]),
        )
    }

    #[test]
    fn only_a_final_program_has_a_code_hash() {
        let (program, data) = accounts(0);
        let found = final_code(&program, &DATA, &data).expect("a final program");
        assert_eq!(found, code_hash(b"code"));
        assert_ne!(found, code_hash(b"other code"));
        let (program, data) = accounts(1);
        assert_eq!(
            final_code(&program, &DATA, &data),
            Err(SolanaProgramError::Upgradeable)
        );
    }

    #[test]
    fn other_accounts_are_no_program() {
        let (program, data) = accounts(0);
        let refused = Err(SolanaProgramError::NoProgram);
        assert_eq!(final_code(&program, &[8; 32], &data), refused);
        assert_eq!(final_code(&data, &DATA, &data), refused);
        assert_eq!(final_code(&program, &DATA, &program), refused);
        let foreign = SolanaAccountV1 {
            owner: [1; 32],
            ..data.clone()
        };
        assert_eq!(final_code(&program, &DATA, &foreign), refused);
        let mut empty = data;
        empty.data.truncate(CODE_OFFSET);
        assert_eq!(final_code(&program, &DATA, &empty), refused);
    }

    #[test]
    fn zeros_at_the_end_do_not_change_the_hash() {
        assert_eq!(code_hash(b"a\0b\0\0"), code_hash(b"a\0b"));
        assert_ne!(code_hash(b"a\0b"), code_hash(b"ab"));
        assert_eq!(code_hash(&[0; 4]), code_hash(&[]));
    }
}
