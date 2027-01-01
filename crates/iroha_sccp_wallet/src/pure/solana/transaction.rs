//! Solana's legacy transactions: instructions, the message they form, and its signatures.

use std::path::Path;

use ed25519_dalek::{Signer as _, SigningKey};
use zeroize::Zeroizing;

use super::SolanaError;
use crate::pure::evm::load_key_file_secret;

/// Longest transaction that Solana's network carries.
pub const MAX_TRANSACTION_BYTES: usize = 1_232;
/// The compute budget program (`ComputeBudget111111111111111111111111111111`).
const COMPUTE_BUDGET: [u8; 32] = [
    3, 6, 70, 111, 229, 33, 23, 50, 255, 236, 173, 186, 114, 195, 155, 231, 188, 140, 229, 187,
    197, 247, 18, 107, 44, 67, 155, 58, 64, 0, 0, 0,
];

/// How an instruction uses an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountUseV1 {
    /// The account.
    pub key: [u8; 32],
    /// Whether its key signs the transaction.
    pub signer: bool,
    /// Whether the instruction may change it.
    pub writable: bool,
}

impl AccountUseV1 {
    /// An account that is only read.
    #[must_use]
    pub const fn readonly(key: [u8; 32]) -> Self {
        Self {
            key,
            signer: false,
            writable: false,
        }
    }

    /// An account that changes and does not sign.
    #[must_use]
    pub const fn writable(key: [u8; 32]) -> Self {
        Self {
            key,
            signer: false,
            writable: true,
        }
    }

    /// An account that signs and does not change.
    #[must_use]
    pub const fn signer(key: [u8; 32]) -> Self {
        Self {
            key,
            signer: true,
            writable: false,
        }
    }

    /// An account that signs and pays.
    #[must_use]
    pub const fn payer(key: [u8; 32]) -> Self {
        Self {
            key,
            signer: true,
            writable: true,
        }
    }
}

/// One call of a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionV1 {
    /// The program.
    pub program: [u8; 32],
    /// Its accounts, in the program's order.
    pub accounts: Vec<AccountUseV1>,
    /// Its data.
    pub data: Vec<u8>,
}

/// The compute budget of a transaction: its limit in units and what a unit costs in
/// micro-lamports above the base fee.
#[must_use]
pub fn compute_budget(units: u32, price: u64) -> [InstructionV1; 2] {
    let call = |tag: u8, value: &[u8]| InstructionV1 {
        program: COMPUTE_BUDGET,
        accounts: Vec::new(),
        data: [&[tag], value].concat(),
    };
    [call(2, &units.to_le_bytes()), call(3, &price.to_le_bytes())]
}

/// Solana's variable-length count: seven bits per byte, the lowest first.
fn count(out: &mut Vec<u8>, value: usize) -> Result<(), SolanaError> {
    let mut rest = u16::try_from(value).map_err(|_| SolanaError::TooLarge)?;
    while rest > 0x7f {
        out.push(rest.to_le_bytes()[0] | 0x80);
        rest >>= 7;
    }
    out.push(rest.to_le_bytes()[0]);
    Ok(())
}

/// A transaction without its signatures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaMessageV1 {
    signers: Vec<[u8; 32]>,
    bytes: Vec<u8>,
}

impl SolanaMessageV1 {
    /// Forms the message of `instructions`, which `payer` pays for.
    ///
    /// # Errors
    ///
    /// [`SolanaError::TooLarge`] if the signed transaction would exceed
    /// [`MAX_TRANSACTION_BYTES`].
    pub fn new(
        payer: [u8; 32],
        recent_blockhash: &[u8; 32],
        instructions: &[InstructionV1],
    ) -> Result<Self, SolanaError> {
        let mut accounts = vec![AccountUseV1::payer(payer)];
        for instruction in instructions {
            let program = AccountUseV1::readonly(instruction.program);
            for used in instruction.accounts.iter().chain([&program]) {
                if let Some(known) = accounts.iter_mut().find(|known| known.key == used.key) {
                    known.signer |= used.signer;
                    known.writable |= used.writable;
                } else {
                    accounts.push(*used);
                }
            }
        }
        // The payer is first already, and the sort keeps the order within each class.
        accounts.sort_by_key(|used| (!used.signer, !used.writable));
        let number = |wanted: fn(&AccountUseV1) -> bool| {
            u8::try_from(accounts.iter().filter(|used| wanted(used)).count())
                .map_err(|_| SolanaError::TooLarge)
        };
        let mut bytes = vec![
            number(|used| used.signer)?,
            number(|used| used.signer && !used.writable)?,
            number(|used| !used.signer && !used.writable)?,
        ];
        let index = |key: &[u8; 32]| {
            accounts
                .iter()
                .position(|used| used.key == *key)
                .and_then(|index| u8::try_from(index).ok())
                .ok_or(SolanaError::TooLarge)
        };
        count(&mut bytes, accounts.len())?;
        for used in &accounts {
            bytes.extend_from_slice(&used.key);
        }
        bytes.extend_from_slice(recent_blockhash);
        count(&mut bytes, instructions.len())?;
        for instruction in instructions {
            bytes.push(index(&instruction.program)?);
            count(&mut bytes, instruction.accounts.len())?;
            for used in &instruction.accounts {
                bytes.push(index(&used.key)?);
            }
            count(&mut bytes, instruction.data.len())?;
            bytes.extend_from_slice(&instruction.data);
        }
        let signers: Vec<_> = accounts
            .iter()
            .filter(|used| used.signer)
            .map(|used| used.key)
            .collect();
        // One byte counts the signatures: more than 19 of them do not fit anyway.
        if 1 + 64 * signers.len() + bytes.len() > MAX_TRANSACTION_BYTES {
            return Err(SolanaError::TooLarge);
        }
        Ok(Self { signers, bytes })
    }

    /// The keys that must sign, the payer first.
    #[must_use]
    pub fn signers(&self) -> &[[u8; 32]] {
        &self.signers
    }

    /// The bytes that each of them signs.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The transaction with zeros instead of signatures, for a trial run. Nobody can send it.
    #[must_use]
    pub fn unsigned(&self) -> Vec<u8> {
        let mut out = vec![self.signers.len().to_le_bytes()[0]];
        out.resize(1 + 64 * self.signers.len(), 0);
        out.extend_from_slice(&self.bytes);
        out
    }

    /// The signed transaction. Its first signature is its id.
    ///
    /// # Errors
    ///
    /// [`SolanaError::MissingSigner`] if `keys` lacks one of [`Self::signers`].
    pub fn sign(&self, keys: &[&SolanaKeyV1]) -> Result<Vec<u8>, SolanaError> {
        let mut out = Vec::with_capacity(MAX_TRANSACTION_BYTES);
        count(&mut out, self.signers.len())?;
        for signer in &self.signers {
            let key = keys
                .iter()
                .find(|key| key.public_key() == *signer)
                .ok_or(SolanaError::MissingSigner)?;
            out.extend_from_slice(&key.key.sign(&self.bytes).to_bytes());
        }
        out.extend_from_slice(&self.bytes);
        Ok(out)
    }
}

/// An Ed25519 key of a Solana account; the seed is zeroized on drop and never printed.
pub struct SolanaKeyV1 {
    key: SigningKey,
}

impl core::fmt::Debug for SolanaKeyV1 {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("SolanaKeyV1")
            .field("public_key", &hex::encode(self.public_key()))
            .finish_non_exhaustive()
    }
}

impl SolanaKeyV1 {
    /// Wraps a 32-byte Ed25519 seed.
    #[must_use]
    pub fn from_seed(seed: &Zeroizing<[u8; 32]>) -> Self {
        Self {
            key: SigningKey::from_bytes(seed),
        }
    }

    /// Loads an owner-only key file holding the 32-byte seed as 64 hex digits.
    ///
    /// # Errors
    ///
    /// [`SolanaError::KeyFile`].
    pub fn load(path: &Path) -> Result<Self, SolanaError> {
        load_key_file_secret(path)
            .map(|seed| Self::from_seed(&seed))
            .map_err(SolanaError::KeyFile)
    }

    /// The account of the key.
    #[must_use]
    pub fn public_key(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature, VerifyingKey};
    use iroha_sccp::solana::address;

    use super::*;

    fn key(seed: u8) -> SolanaKeyV1 {
        SolanaKeyV1::from_seed(&Zeroizing::new([seed; 32]))
    }

    #[test]
    fn the_budget_program_has_its_published_address() {
        assert_eq!(
            address::encode(&COMPUTE_BUDGET),
            "ComputeBudget111111111111111111111111111111"
        );
        let [limit, price] = compute_budget(1_400_000, 7);
        assert_eq!(limit.data, [2, 0xc0, 0x5c, 0x15, 0]);
        assert_eq!(price.data, [3, 7, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn counts_have_seven_bits_per_byte() {
        for (value, expected) in [
            (0, vec![0]),
            (127, vec![0x7f]),
            (128, vec![0x80, 1]),
            (818, vec![0xb2, 6]),
            (16_384, vec![0x80, 0x80, 1]),
        ] {
            let mut out = Vec::new();
            count(&mut out, value).expect("a count");
            assert_eq!(out, expected);
        }
        assert_eq!(count(&mut Vec::new(), 65_536), Err(SolanaError::TooLarge));
    }

    #[test]
    fn accounts_are_merged_and_ordered_by_what_they_may_do() {
        let (payer, owner) = (key(1), key(2));
        let [read, changed, program] = [[3; 32], [4; 32], [5; 32]];
        let call = InstructionV1 {
            program,
            accounts: vec![
                AccountUseV1::readonly(read),
                AccountUseV1::readonly(changed),
                AccountUseV1::signer(owner.public_key()),
                AccountUseV1::writable(changed),
            ],
            data: vec![9],
        };
        let message =
            SolanaMessageV1::new(payer.public_key(), &[7; 32], &[call]).expect("a message");
        assert_eq!(message.signers(), [payer.public_key(), owner.public_key()]);
        let mut expected = vec![2, 1, 2, 5];
        for account in [
            payer.public_key(),
            owner.public_key(),
            changed,
            read,
            program,
            [7; 32],
        ] {
            expected.extend_from_slice(&account);
        }
        expected.extend_from_slice(&[1, 4, 4, 3, 2, 1, 2, 1, 9]);
        assert_eq!(message.as_bytes(), expected);

        let signed = message.sign(&[&owner, &payer]).expect("a transaction");
        assert_eq!((signed[0], &signed[129..]), (2, message.as_bytes()));
        let trial = message.unsigned();
        assert_eq!((trial[0], &trial[129..]), (2, message.as_bytes()));
        assert_eq!(trial[1..129], [0; 128]);
        for (index, signer) in message.signers().iter().enumerate() {
            let at = 1 + 64 * index;
            let signature = Signature::from_slice(&signed[at..at + 64]).expect("a signature");
            VerifyingKey::from_bytes(signer)
                .expect("a key")
                .verify_strict(message.as_bytes(), &signature)
                .expect("a valid signature");
        }
        assert_eq!(message.sign(&[&payer]), Err(SolanaError::MissingSigner));
    }

    #[test]
    fn a_transaction_fits_one_packet() {
        let call = |length| InstructionV1 {
            program: [5; 32],
            accounts: Vec::new(),
            data: vec![0; length],
        };
        // A signature, the header, two keys, the blockhash and the call's own six bytes.
        let most = MAX_TRANSACTION_BYTES - 65 - 4 - 64 - 32 - 5;
        let payer = key(1);
        let message = SolanaMessageV1::new(payer.public_key(), &[7; 32], &[call(most)])
            .expect("the longest message");
        let signed = message.sign(&[&payer]).expect("a transaction");
        assert_eq!(signed.len(), MAX_TRANSACTION_BYTES);
        assert_eq!(
            SolanaMessageV1::new(payer.public_key(), &[7; 32], &[call(most + 1)]),
            Err(SolanaError::TooLarge)
        );
    }

    #[test]
    fn a_key_never_prints_its_seed() {
        let text = format!("{:?}", key(0xab));
        assert!(!text.contains("abab"), "{text}");
    }
}
