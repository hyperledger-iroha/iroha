//! The SCCP v1 destination for Solana: wrapped Taira XOR (`specs/sccp.md` §5.1 and §5.6).
//!
//! The program verifies the commit certificates of Taira's committee, mints an SPL token for
//! each proven transfer once, follows Taira's pause controls and records burns for the way back.
//! It has no owner and no administrator, and [`processor`] refuses to create a route while the
//! program can still be upgraded.
//!
//! A deployment is one *route account*, whose address is derived from a hash of all its
//! parameters. That address is the destination word that Taira's messages name.

pub mod account;
#[rustfmt::skip]
pub mod constants;
pub mod field;
pub mod hash;
pub mod processor;
pub mod record;
pub mod route;
pub mod sys;
pub mod token;
pub mod wire;

/// Why an instruction failed. The value is the custom error code of the transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    /// The instruction bytes are malformed.
    BadInstruction = 1,
    /// An account is missing, has the wrong address or owner, or lacks a signature.
    BadAccount = 2,
    /// The program can still be upgraded.
    Upgradeable = 3,
    /// The route account already exists.
    AlreadyInitialized = 4,
    /// The account is no route account.
    NotInitialized = 5,
    /// A deployment parameter is zero or out of range.
    BadConfig = 6,
    /// The committee keys are not the ones the root commits to.
    BadCommittee = 7,
    /// The finality header is malformed or names another network.
    BadHeader = 8,
    /// The certificate's signer set is malformed.
    BadCertificate = 9,
    /// The aggregate signature does not verify.
    BadSignature = 10,
    /// A field hint of the hash to the curve is wrong.
    BadHint = 11,
    /// The certificate or checkpoint is not of the current committee, or the route expired.
    CommitteeNotAccepted = 12,
    /// The route stopped for good because two certificates conflict.
    Equivocated = 13,
    /// The certificate changes nothing.
    NothingToDo = 14,
    /// The header is not a stored checkpoint.
    UnknownCheckpoint = 15,
    /// Minting is paused.
    MintingIsPaused = 16,
    /// The payload is malformed or names another route.
    BadPayload = 17,
    /// The recipient cannot receive the tokens.
    BadRecipient = 18,
    /// The transfer's deadline passed.
    DeadlinePassed = 19,
    /// The transfer's deadline has not passed yet.
    DeadlineNotReached = 20,
    /// The Merkle proof does not reach the certified root.
    BadProof = 21,
    /// The transfer was already minted or voided.
    AlreadyConsumed = 22,
    /// Minting would exceed the supply cap.
    SupplyCapExceeded = 23,
    /// The control's fields contradict each other.
    BadControl = 24,
    /// A later control was already applied.
    StaleControl = 25,
    /// The instruction must be part of the transaction itself, not a call from another program.
    NotTopLevel = 26,
    /// The route is still live.
    NotFrozen = 27,
    /// The amount is zero.
    BadAmount = 28,
    /// The owner already used this burn nonce, or it is the highest number.
    BadNonce = 29,
}

#[cfg(target_os = "solana")]
mod entry {
    use std::alloc::{GlobalAlloc, Layout};

    /// Allocates downwards from the end of the 32 KiB heap and never frees.
    struct Bump;

    const START: usize = 0x3_0000_0000;
    const LEN: usize = 32 * 1024;

    // SAFETY: a program runs on one thread, the VM zeroes the heap, and the position is kept in
    // its first word, which no allocation reaches.
    unsafe impl GlobalAlloc for Bump {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let position = START as *mut usize;
            // SAFETY: the first word of the heap is always mapped.
            let top = match unsafe { *position } {
                0 => START + LEN,
                top => top,
            };
            let next = top.saturating_sub(layout.size()) & !(layout.align() - 1);
            if next < START + 8 {
                return std::ptr::null_mut();
            }
            // SAFETY: as above.
            unsafe { *position = next };
            next as *mut u8
        }

        unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
    }

    #[global_allocator]
    static HEAP: Bump = Bump;

    /// Called by the standard library of the Solana VM before it aborts.
    #[no_mangle]
    fn custom_panic(_: &core::panic::PanicInfo<'_>) {}

    /// The program's entry point.
    ///
    /// # Safety
    ///
    /// Only the loader calls it, with its serialized parameters.
    #[no_mangle]
    pub unsafe extern "C" fn entrypoint(input: *mut u8) -> u64 {
        // SAFETY: the loader passes its parameters in the layout `run` reads.
        match unsafe { crate::processor::run(input) } {
            Ok(()) => 0,
            Err(error) => error as u64,
        }
    }
}
