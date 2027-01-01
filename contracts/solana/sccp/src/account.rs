//! The loader's serialized parameters and the accounts in them.

use crate::Error;

/// Bytes the loader keeps free behind each account for growth.
const GROWTH: usize = 10_240;
/// Marker of an account that is not a repetition of an earlier one.
const FIRST_USE: u8 = 0xff;

/// One account of the running instruction, inside the loader's parameter memory.
///
/// Copies name the same account. Its fields may change during a cross-program call.
#[derive(Clone, Copy)]
pub struct Account(*mut u8);

impl Account {
    const KEY: usize = 8;
    const OWNER: usize = Self::KEY + 32;
    const LAMPORTS: usize = Self::OWNER + 32;
    const LEN: usize = Self::LAMPORTS + 8;
    const DATA: usize = Self::LEN + 8;

    fn at(&self, offset: usize) -> *mut u8 {
        // SAFETY: every offset used here lies in the fixed part of the account's record.
        unsafe { self.0.add(offset) }
    }

    /// The address.
    #[must_use]
    pub fn key(&self) -> &[u8; 32] {
        // SAFETY: 32 readable bytes that never change while the instruction runs.
        unsafe { &*self.at(Self::KEY).cast() }
    }

    /// The program that owns the account.
    #[must_use]
    pub fn owner(&self) -> [u8; 32] {
        // SAFETY: 32 readable bytes.
        unsafe { *self.at(Self::OWNER).cast() }
    }

    /// Pointer to the owner, for a cross-program call.
    #[must_use]
    pub fn owner_ptr(&self) -> *mut u8 {
        self.at(Self::OWNER)
    }

    /// Pointer to the balance.
    #[must_use]
    pub fn lamports_ptr(&self) -> *mut u64 {
        self.at(Self::LAMPORTS).cast()
    }

    /// The balance.
    #[must_use]
    pub fn lamports(&self) -> u64 {
        // SAFETY: the record starts at a multiple of 8.
        unsafe { *self.lamports_ptr() }
    }

    /// Pointer to the current data length.
    #[must_use]
    pub fn len_ptr(&self) -> *mut u64 {
        self.at(Self::LEN).cast()
    }

    /// Current data length.
    #[must_use]
    pub fn data_len(&self) -> usize {
        // SAFETY: as in `lamports`.
        (unsafe { *self.len_ptr() }) as usize
    }

    /// Pointer to the data.
    #[must_use]
    pub fn data_ptr(&self) -> *mut u8 {
        self.at(Self::DATA)
    }

    /// The data.
    ///
    /// # Safety
    ///
    /// No other reference to this account's data may be alive, and no cross-program call may run
    /// while the returned one is.
    #[must_use]
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn data(&self) -> &mut [u8] {
        // SAFETY: the loader maps `data_len` bytes here; the caller keeps the reference unique.
        unsafe { std::slice::from_raw_parts_mut(self.data_ptr(), self.data_len()) }
    }

    fn flag(&self, offset: usize) -> bool {
        // SAFETY: the flags are the second to fourth byte of the record.
        unsafe { *self.at(offset) != 0 }
    }

    /// Whether the account signed.
    #[must_use]
    pub fn is_signer(&self) -> bool {
        self.flag(1)
    }

    /// Whether the account may change.
    #[must_use]
    pub fn is_writable(&self) -> bool {
        self.flag(2)
    }

    /// Whether the account is a program.
    #[must_use]
    pub fn is_executable(&self) -> bool {
        self.flag(3)
    }

    /// Fails unless the account signed and may change.
    ///
    /// # Errors
    ///
    /// [`Error::BadAccount`].
    pub fn require_payer(&self) -> Result<(), Error> {
        require(self.is_signer() && self.is_writable())
    }

    /// Fails unless the account has this address.
    ///
    /// # Errors
    ///
    /// [`Error::BadAccount`].
    pub fn require_key(&self, key: &[u8; 32]) -> Result<(), Error> {
        require(self.key() == key)
    }
}

/// [`Error::BadAccount`] unless `condition` holds.
///
/// # Errors
///
/// [`Error::BadAccount`].
pub fn require(condition: bool) -> Result<(), Error> {
    if condition {
        Ok(())
    } else {
        Err(Error::BadAccount)
    }
}

/// The parameters of one instruction.
pub struct Input {
    /// Accounts in the order of the instruction.
    pub accounts: Vec<Account>,
    /// Instruction data.
    pub data: &'static [u8],
    /// Address of the running program.
    pub program: &'static [u8; 32],
}

impl Input {
    /// Reads the loader's parameters.
    ///
    /// # Safety
    ///
    /// `input` points to the parameters that the Solana loader serializes for an aligned program,
    /// and they stay valid until the program ends.
    #[must_use]
    pub unsafe fn read(input: *mut u8) -> Self {
        // SAFETY: the layout is fixed by the loader: counts and lengths describe what follows them.
        unsafe {
            let count = *input.cast::<u64>() as usize;
            let mut at = input.add(8);
            let mut accounts: Vec<Account> = Vec::with_capacity(count);
            for _ in 0..count {
                let marker = *at;
                if marker == FIRST_USE {
                    let account = Account(at);
                    let end = Account::DATA + account.data_len() + GROWTH;
                    // The record ends with 8 bytes of rent epoch at the next multiple of 8.
                    at = at.add(end.next_multiple_of(8) + 8);
                    accounts.push(account);
                } else {
                    accounts.push(accounts[usize::from(marker)]);
                    at = at.add(8);
                }
            }
            let len = *at.cast::<u64>() as usize;
            let data = std::slice::from_raw_parts(at.add(8), len);
            Self {
                accounts,
                data,
                program: &*at.add(8 + len).cast(),
            }
        }
    }
}
