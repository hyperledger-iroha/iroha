//! Refusals of the destination. The shared names carry the codes of `specs/sccp.md` §5.2.2.
use solana_program::program_error::ProgramError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SccpError {
    WrongChain = 400,
    MintingIsPaused = 401,
    CommitteeNotAccepted = 402,
    BadCommittee = 403,
    BadCertificate = 404,
    BadSignature = 405,
    BadHeader = 406,
    BadProof = 407,
    BadPayload = 408,
    SupplyCapExceeded = 410,
    UnknownCheckpoint = 411,
    BadRecipient = 412,
    BadAmount = 413,
    DeadlinePassed = 414,
    DeadlineNotReached = 415,
    NotFrozen = 416,
    StaleControl = 417,
    AlreadyInitialized = 419,
    BadControl = 420,
    BadNonce = 425,
    BadRange = 426,
    NothingToDo = 428,
    BadConfig = 429,
    Equivocated = 433,
    /// The nonce was minted or voided before. EVM: `AlreadyConsumed`.
    AlreadyConsumed = 500,
    /// The relayer's `hash_to_curve` hint is wrong. It says nothing about the signature.
    BadHint = 501,
    /// The instruction data is not one canonical encoding.
    BadInstruction = 502,
    /// An account is not the one that the instruction needs.
    BadAccount = 503,
    /// The program can still be upgraded, so no bridge may be initialized under it.
    ProgramUpgradeable = 504,
    /// The vote accounts of the set do not hold the whole stake of the epoch.
    IncompleteSet = 505,
}

impl From<SccpError> for ProgramError {
    fn from(e: SccpError) -> Self {
        ProgramError::Custom(e as u32)
    }
}
