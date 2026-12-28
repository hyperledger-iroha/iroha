//! Shared prices for the Oracle candidate's native instruction reservations.
//!
//! Core charges instructions individually and returns the sum to the VM. The
//! candidate commits to the rates and each syscall's quote independently so
//! both net debits and peak reservations are part of its identity.

use super::NATIVE_TRANSFER_GAS as BASE_TRANSFER;

/// Maximum recipients of one `CREATE_NFTS_FOR_ALL_USERS` call. Core and
/// the prepared normal-return checker use the same work limit.
pub const CREATE_NFTS_FOR_ALL_MAX_RECIPIENTS: usize = 256;

/// Base price of a registration.
pub const BASE_REGISTER: u64 = 200;
/// Base price of an unregistration.
pub const BASE_UNREGISTER: u64 = 150;
/// Price of minting a quantity.
pub const BASE_MINT: u64 = 150;
/// Price of burning a quantity.
pub const BASE_BURN: u64 = 150;
/// Base price of a metadata write.
pub const BASE_SET_KV: u64 = 64;
/// Price of granting a role or permission.
pub const BASE_GRANT: u64 = 96;
/// Price of revoking a role or permission.
pub const BASE_REVOKE: u64 = 96;
/// Fixed price of a native instruction with no separate weight.
pub const BASE_CUSTOM: u64 = 128;
/// Price of registering a contract manifest.
pub const BASE_REGISTER_SMART_CONTRACT: u64 = 320;
/// Price per byte of a stored canonical JSON value.
pub const PER_BYTE_JSON: u64 = 1;
/// One bounded read of the retained Kaigi metadata during account or domain changes.
pub const KAIGI_RECORD_READ_ESCROW: u64 = 32 * 1024;
/// Additional charge when transferring ownership of a domain or asset definition.
pub const OWNERSHIP_TRANSFER_SURCHARGE: u64 = 20;
/// Additional charge to register a trigger.
pub const TRIGGER_REGISTRATION_SURCHARGE: u64 = 50;

/// Additional charge to register a peer.
pub const PEER_REGISTRATION_SURCHARGE: u64 = 20;
/// Reserve of a contract syscall that only queues native instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedInstructionGas {
    /// Largest sum that Core's native meter charges for the queued instructions, without the
    /// bytes of an attached document.
    pub price: u64,
    /// Argument register of an attached document, and the gas reserved per payload byte.
    ///
    /// The byte is charged for a stored metadata value. The other documents are priced flat, so
    /// their bytes are reserved to keep the decoding work in proportion to the limit, and refunded.
    pub document: Option<(usize, u64)>,
}
/// Return the reserve of a syscall whose queued native instructions have a known price.
///
/// The arms must stay an upper bound of Core's native meter for the instructions that the
/// contract host builds: the VM treats a charge above its reserve as a local fault, not as an
/// exhausted limit. Prices cover queueing only. Controller records computed
/// from State at settlement remain separate transaction-level charges.
#[must_use]
pub fn queued_instruction_gas(number: u32) -> Option<QueuedInstructionGas> {
    use crate::{gas::CONSERVATIVE_SYSCALL_INPUT_MULTIPLIER as FLAT, syscalls as sys};
    let (price, document) = match number {
        sys::SYSCALL_REGISTER_DOMAIN | sys::SYSCALL_REGISTER_ASSET => (BASE_REGISTER, None),
        // A contract registers an account by its identifier alone, so no controller is revealed.
        sys::SYSCALL_REGISTER_ACCOUNT => (BASE_REGISTER + KAIGI_RECORD_READ_ESCROW, None),
        sys::SYSCALL_UNREGISTER_DOMAIN | sys::SYSCALL_UNREGISTER_ACCOUNT => {
            (BASE_UNREGISTER + KAIGI_RECORD_READ_ESCROW, None)
        }
        sys::SYSCALL_REGISTER_PEER => (
            BASE_REGISTER + PEER_REGISTRATION_SURCHARGE,
            Some((10, FLAT)),
        ),
        sys::SYSCALL_UNREGISTER_PEER => (BASE_UNREGISTER, Some((10, FLAT))),
        sys::SYSCALL_CREATE_ROLE => (BASE_REGISTER, Some((11, FLAT))),
        sys::SYSCALL_CREATE_TRIGGER => (
            BASE_REGISTER + TRIGGER_REGISTRATION_SURCHARGE,
            Some((10, FLAT)),
        ),
        sys::SYSCALL_UNREGISTER_ASSET
        | sys::SYSCALL_DELETE_ROLE
        | sys::SYSCALL_REMOVE_TRIGGER
        | sys::SYSCALL_NFT_BURN_ASSET => (BASE_UNREGISTER, None),
        sys::SYSCALL_TRANSFER_DOMAIN => (BASE_TRANSFER + OWNERSHIP_TRANSFER_SURCHARGE, None),
        sys::SYSCALL_TRANSFER_V1
        | sys::SYSCALL_TRANSFER_ASSET_SCOPED
        | sys::SYSCALL_NFT_TRANSFER_ASSET => (BASE_TRANSFER, None),
        // Registration, then a transfer when the owner is not the issuer.
        sys::SYSCALL_NFT_MINT_ASSET => (BASE_REGISTER + BASE_TRANSFER, None),
        sys::SYSCALL_MINT_ASSET => (BASE_MINT, None),
        sys::SYSCALL_BURN_ASSET => (BASE_BURN, None),
        sys::SYSCALL_ADD_SIGNATORY | sys::SYSCALL_REMOVE_SIGNATORY => {
            (BASE_CUSTOM + KAIGI_RECORD_READ_ESCROW, Some((11, FLAT)))
        }
        sys::SYSCALL_SET_ACCOUNT_QUORUM => (BASE_CUSTOM + KAIGI_RECORD_READ_ESCROW, None),
        sys::SYSCALL_SET_ACCOUNT_DETAIL | sys::SYSCALL_NFT_SET_METADATA => {
            (BASE_SET_KV, Some((12, PER_BYTE_JSON)))
        }
        // The stored value is the JSON word `true` or `false`.
        sys::SYSCALL_SET_TRIGGER_ENABLED => (BASE_SET_KV + 5 * PER_BYTE_JSON, None),
        sys::SYSCALL_GRANT_ROLE | sys::SYSCALL_GRANT_CONTRACT_PERMISSION => (BASE_GRANT, None),
        sys::SYSCALL_REVOKE_ROLE | sys::SYSCALL_REVOKE_CONTRACT_PERMISSION => (BASE_REVOKE, None),
        sys::SYSCALL_GRANT_PERMISSION => (BASE_GRANT, Some((11, FLAT))),
        sys::SYSCALL_REVOKE_PERMISSION => (BASE_REVOKE, Some((11, FLAT))),
        sys::SYSCALL_REGISTER_SMART_CONTRACT_CODE => {
            (BASE_REGISTER_SMART_CONTRACT, Some((10, FLAT)))
        }
        sys::SYSCALL_REGISTER_SMART_CONTRACT_BYTES
        | sys::SYSCALL_ACTIVATE_CONTRACT_INSTANCE
        | sys::SYSCALL_DEACTIVATE_CONTRACT_INSTANCE
        | sys::SYSCALL_REMOVE_SMART_CONTRACT_BYTES => (BASE_CUSTOM, Some((10, FLAT))),
        sys::SYSCALL_ESCROW_ACCEPT
        | sys::SYSCALL_ESCROW_MARK_PAYMENT_SENT
        | sys::SYSCALL_ESCROW_RELEASE
        | sys::SYSCALL_ESCROW_CANCEL
        | sys::SYSCALL_ASSET_LOCK_DRAWDOWN
        | sys::SYSCALL_ASSET_LOCK_CANCEL
        | sys::SYSCALL_ASSET_LOCK_EXPIRE
        | sys::SYSCALL_ASSET_LOCK_DRAWDOWN_WATERFALL
        | sys::SYSCALL_ASSET_LOCK_CANCEL_WATERFALL
        | sys::SYSCALL_ASSET_LOCK_EXPIRE_WATERFALL
        | sys::SYSCALL_TRANSFER_TO_LINKED_FI => (BASE_CUSTOM, None),
        // The evidence hashes are optional; a call without them has no document.
        sys::SYSCALL_ESCROW_OPEN_OFFER | sys::SYSCALL_ESCROW_RESOLVE_DISPUTE => {
            (BASE_CUSTOM, Some((13, FLAT)))
        }
        sys::SYSCALL_ESCROW_OPEN_DISPUTE => (BASE_CUSTOM, Some((11, FLAT))),
        _ => return None,
    };
    Some(QueuedInstructionGas { price, document })
}

/// Component rates also bind charges smaller than the peak quote, including
/// an NFT registration without the optional transfer and a Boolean metadata write.
pub(super) const PARAMETERS: &[(&str, u64)] = &[
    ("native_instruction_formula_version", 1),
    ("native_transfer", BASE_TRANSFER),
    ("native_register", BASE_REGISTER),
    ("native_unregister", BASE_UNREGISTER),
    ("native_mint", BASE_MINT),
    ("native_burn", BASE_BURN),
    ("native_set_kv", BASE_SET_KV),
    ("native_grant", BASE_GRANT),
    ("native_revoke", BASE_REVOKE),
    ("native_custom", BASE_CUSTOM),
    (
        "native_register_smart_contract",
        BASE_REGISTER_SMART_CONTRACT,
    ),
    ("native_per_byte_json", PER_BYTE_JSON),
    ("native_kaigi_record_read", KAIGI_RECORD_READ_ESCROW),
    (
        "native_ownership_transfer_surcharge",
        OWNERSHIP_TRANSFER_SURCHARGE,
    ),
    (
        "native_peer_registration_surcharge",
        PEER_REGISTRATION_SURCHARGE,
    ),
    (
        "native_trigger_registration_surcharge",
        TRIGGER_REGISTRATION_SURCHARGE,
    ),
    ("state_value_codec_base", super::STATE_VALUE_CODEC_BASE),
];
