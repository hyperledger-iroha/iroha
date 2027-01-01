//! Event records: accounts that the program writes once and never changes or closes.
//!
//! Taira's validators attest the data of a record as it stands (`specs/sccp.md` §5.6). A record
//! therefore names its route and the time of its transaction, and no other account of the program
//! starts with the magic of one.

/// First bytes of a burn. The message id and the payload follow.
pub const BURN: &[u8; 8] = b"SCCPBRN1";
/// First bytes of a checkpoint. The height, the header id and the installed successor follow: its
/// generation, deadline and root, or zeros if the certificate rotated nothing.
pub const CHECKPOINT: &[u8; 8] = b"SCCPCKP1";
/// First bytes of a void. The nonce and the message id follow, zeros for a stopped route.
pub const VOID: &[u8; 8] = b"SCCPVOD1";
/// First bytes of a mint. The nonce and the message id follow.
pub const MINT: &[u8; 8] = b"SCCPMNT1";

/// Bytes of a checkpoint and the place of its header id.
const CHECKPOINT_LEN: usize = 136;
const CHECKPOINT_ID: std::ops::Range<usize> = 56..88;

/// The data of a record: magic, route, time and the fields of its kind.
#[must_use]
pub fn record(magic: &[u8; 8], route: &[u8; 32], now_ms: u64, fields: &[&[u8]]) -> Vec<u8> {
    let len: usize = fields.iter().map(|field| field.len()).sum();
    let mut out = Vec::with_capacity(48 + len);
    out.extend_from_slice(magic);
    out.extend_from_slice(route);
    out.extend_from_slice(&now_ms.to_be_bytes());
    fields.iter().for_each(|field| out.extend_from_slice(field));
    out
}

/// The header id in a checkpoint, or `None` for other data.
#[must_use]
pub fn checkpoint_id(data: &[u8]) -> Option<&[u8; 32]> {
    if data.len() != CHECKPOINT_LEN || !data.starts_with(CHECKPOINT) {
        return None;
    }
    data[CHECKPOINT_ID].try_into().ok()
}
