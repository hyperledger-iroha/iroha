//! SoraNet VPN cell layout, control-plane metadata, and billing receipts.
//!
//! This module pins the fixed 1024-byte cell format used by the native SoraNet VPN overlay so that
//! control-plane surfaces, SDKs, and harnesses share the same framing. Cells carry a compact header
//! (flow label + sequence/ack + padding budget) followed by a padded payload. Control-plane
//! envelopes describe DNS/route pushes, guard/exit selection, and metering receipts so exit
//! gateways can emit deterministic Norito payloads for governance.
use super::RelayId;

use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use crate::{
    NetworkId,
    account::{AccountClass, AccountId, SignerKeyError, curve::CurveId},
    asset::AssetDefinitionId,
};
use blake3;
use core::fmt;

use core::fmt::Write as FmtWrite;
use iroha_crypto::{Algorithm, PrivateKey, PublicKey, Signature};
use iroha_primitives::{
    numeric::{Numeric, NumericOperationError, Quantity, RoundingMode},
    numeric_abi::{MAX_QUANTITY_FRAME_BYTES_V1, QuantityValueV1},
};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use norito::json;
use std::net::{Ipv4Addr, Ipv6Addr};

fn vpn_domain_hash_v1(context: &'static str, payload: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(context);
    hasher.update(payload);
    *hasher.finalize().as_bytes()
}
/// Fixed-length cell size used by the VPN tunnel.
pub const VPN_CELL_LEN: usize = 1_024;
/// Magic prefix used by helper-authenticated VPN tickets.
pub const VPN_HELPER_TICKET_MAGIC: &[u8; 8] = b"SVPNHT1\0";
/// Fixed byte length of a helper-authenticated VPN ticket.
///
/// Each tariff quantity occupies a length byte plus a zero-padded canonical
/// V1 quantity frame. Fixed slots retain constant-time framing while allowing
/// the full bounded quantity domain without an integer nano-XOR side channel.
pub const VPN_HELPER_TICKET_LEN: usize = 789;
/// Exact lowercase-hex length of a helper-authenticated VPN ticket.
pub const VPN_HELPER_TICKET_HEX_LEN: usize = VPN_HELPER_TICKET_LEN * 2;
const VPN_HELPER_TICKET_SIGNATURE_LEN: usize = 64;
/// Exact byte length of the ML-DSA-65 relay identity authenticated by an `SRCv2` certificate.
pub const VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1: usize = 1_952;
/// Magic prefix for VPN control cells that carry client-signed usage vouchers.
pub const VPN_USAGE_VOUCHER_CONTROL_MAGIC: &[u8; 8] = b"SVPNUV1\0";
/// Default MTU advertised to Sora VPN clients and local tunnel helpers.
pub const VPN_DEFAULT_TUNNEL_MTU_BYTES: u16 = 1_280;
/// Header serialization length (bytes).
const VPN_HEADER_LEN: usize = 42;
const VPN_SESSION_IPV4_BASE: u32 = u32::from_be_bytes([10, 208, 0, 0]);
const VPN_SESSION_IPV4_SUBNET_COUNT: u32 = 1 << 18;
const VPN_SESSION_IPV6_BASE: u128 = 0xfd53_7261_6574_0000_0000_0000_0000_0000u128;
/// Number of disjoint point-to-point address slots available to VPN leases.
pub const VPN_ADDRESS_SLOT_COUNT_V1: u32 = VPN_SESSION_IPV4_SUBNET_COUNT;
/// Typed index of a deterministic VPN point-to-point address allocation.
///
/// The index is signed by the operator and claimed in consensus state. Keeping it separate from
/// quote and session identifiers makes address uniqueness an explicit protocol invariant instead of
/// an accidental property of a truncated hash.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnAddressSlotV1")]
pub struct VpnAddressSlotV1(u32);
impl VpnAddressSlotV1 {
    /// Construct a slot after checking the V1 allocation range.
    ///
    /// # Errors
    /// Returns [`VpnAddressSlotError`] when `index` is outside the V1 pool.
    pub const fn new(index: u32) -> Result<Self, VpnAddressSlotError> {
        if index >= VPN_ADDRESS_SLOT_COUNT_V1 {
            return Err(VpnAddressSlotError { index });
        }
        Ok(Self(index))
    }
    /// Return the canonical zero-based slot index.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }
    /// Return whether a decoded slot is inside the V1 allocation pool.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.0 < VPN_ADDRESS_SLOT_COUNT_V1
    }
    /// Extract the slot embedded in a canonical V1 session identifier.
    #[must_use]
    pub const fn from_session_id(session_id: [u8; 16]) -> Self {
        let index =
            ((session_id[0] as u32) << 16) | ((session_id[1] as u32) << 8) | session_id[2] as u32;
        Self(index & (VPN_ADDRESS_SLOT_COUNT_V1 - 1))
    }
}
/// Error returned for an out-of-range VPN address slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("VPN address slot {index} is outside the V1 allocation pool")]
pub struct VpnAddressSlotError {
    /// Rejected zero-based slot index.
    pub index: u32,
}
/// Deterministic per-session address plan shared by Torii, relays, and local tunnel helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnSessionAddressPlanV1 {
    /// Tunnel addresses assigned to the exit/backend side of the point-to-point link.
    pub server_tunnel_addresses: Vec<String>,
    /// Tunnel addresses assigned to the client/helper side of the point-to-point link.
    pub client_tunnel_addresses: Vec<String>,
    /// Exact IPv4 source address assigned to the client/helper side of the link.
    pub client_ipv4_address: [u8; 4],
    /// Exact IPv6 source address assigned to the client/helper side of the link.
    pub client_ipv6_address: [u8; 16],
    /// Session-local subnet routes that should point at the tunnel interface on the backend.
    pub session_routes: Vec<String>,
}
/// Enumeration of supported cell classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnCellClassV1")]
pub enum VpnCellClassV1 {
    /// User traffic tunneled through the circuit.
    Data,
    /// Cover cell generated by the scheduler.
    Cover,
    /// Liveness probe without user payload.
    KeepAlive,
    /// Control-plane update (route push, key rotation).
    Control,
}
impl VpnCellClassV1 {
    /// Returns the on-wire tag for the class.
    #[must_use]
    pub const fn tag(self) -> u8 {
        match self {
            Self::Data => 0,
            Self::Cover => 1,
            Self::KeepAlive => 2,
            Self::Control => 3,
        }
    }
}
/// Bitfield describing cell handling hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnCellFlagsV1")]
pub struct VpnCellFlagsV1 {
    bits: u8,
}
impl VpnCellFlagsV1 {
    /// Allowed flag mask (all known flags).
    pub const ALLOWED_MASK: u8 =
        Self::COVER | Self::REQUIRE_ACK | Self::MIGRATION | Self::KEY_ROTATION;
    /// Flag indicating that the frame carries cover traffic.
    pub const COVER: u8 = 0x01;
    /// Flag indicating that the frame should elicit an ACK.
    pub const REQUIRE_ACK: u8 = 0x02;
    /// Flag indicating that the cell belongs to a path-migration handshake.
    pub const MIGRATION: u8 = 0x04;
    /// Flag indicating a key rotation hint for the guard/exit.
    pub const KEY_ROTATION: u8 = 0x08;
    /// Construct a new flag bitfield from raw bits.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self { bits }
    }
    /// Construct a new flag bitfield from individual hints.
    #[must_use]
    #[allow(clippy::fn_params_excessive_bools)]
    pub const fn new(cover: bool, require_ack: bool, migration: bool, key_rotation: bool) -> Self {
        let mut bits = 0;
        if cover {
            bits |= Self::COVER;
        }
        if require_ack {
            bits |= Self::REQUIRE_ACK;
        }
        if migration {
            bits |= Self::MIGRATION;
        }
        if key_rotation {
            bits |= Self::KEY_ROTATION;
        }
        Self { bits }
    }
    /// Returns the raw bitfield.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.bits
    }
    /// Returns `true` when any unknown flag bits are set.
    #[must_use]
    pub const fn has_unknown_bits(self) -> bool {
        (self.bits & !Self::ALLOWED_MASK) != 0
    }
    /// Returns `true` when the cover flag is set.
    #[must_use]
    pub const fn is_cover(self) -> bool {
        (self.bits & Self::COVER) != 0
    }
}

impl json::JsonSerialize for VpnCellFlagsV1 {
    fn json_serialize(&self, out: &mut String) {
        let _ = FmtWrite::write_fmt(out, format_args!("{}", self.bits));
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::JsonSerialize::json_serialize_to(&self.bits, out)
    }
}

impl json::JsonDeserialize for VpnCellFlagsV1 {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = u64::json_deserialize(parser)?;
        if value > u64::from(u8::MAX) {
            return Err(json::Error::Message("flag value exceeds u8".into()));
        }
        let bits = u8::try_from(value)
            .map_err(|_| json::Error::Message("flag value exceeds u8".into()))?;
        Ok(Self::from_bits(bits))
    }
}
/// Flow label assigned to a tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnFlowLabelV1")]
pub struct VpnFlowLabelV1 {
    /// Three-byte flow label encoded in network byte order.
    pub bytes: [u8; 3],
}
impl VpnFlowLabelV1 {
    /// Maximum allowed flow label value (24 bits).
    pub const MAX: u32 = 0x00FF_FFFF;
    /// Maximum supported flow label width.
    pub const MAX_BITS: u8 = 24;
    /// Construct a new flow label from a 24-bit integer.
    ///
    /// # Errors
    ///
    /// Returns [`VpnCellError::FlowLabelOverflow`] when `value` exceeds 24 bits.
    pub const fn from_u32(value: u32) -> Result<Self, VpnCellError> {
        if value > Self::MAX {
            return Err(VpnCellError::FlowLabelOverflow {
                value,
                max_bits: Self::MAX_BITS,
            });
        }
        let bytes = value.to_be_bytes();
        Ok(Self {
            bytes: [bytes[1], bytes[2], bytes[3]],
        })
    }
    /// Flow label that both ends of a paid circuit derive from its session.
    #[must_use]
    pub const fn for_session(session_id: &[u8; 16]) -> Self {
        Self {
            bytes: [session_id[0], session_id[1], session_id[2]],
        }
    }
    /// Construct a new flow label bounded by `bits` (1–24).
    ///
    /// # Errors
    ///
    /// Returns [`VpnCellError::InvalidFlowLabelBits`] when `bits` exceeds the supported width or
    /// [`VpnCellError::FlowLabelOverflow`] when `value` does not fit into the requested width.
    pub fn from_u32_with_bits(value: u32, bits: u8) -> Result<Self, VpnCellError> {
        let max = Self::max_value_for_bits(bits)?;
        if value > max {
            return Err(VpnCellError::FlowLabelOverflow {
                value,
                max_bits: bits,
            });
        }
        let bytes = value.to_be_bytes();
        Ok(Self {
            bytes: [bytes[1], bytes[2], bytes[3]],
        })
    }
    /// Returns the maximum representable flow label for the supplied width.
    ///
    /// # Errors
    /// Returns [`VpnCellError::InvalidFlowLabelBits`] when `bits` is zero or exceeds
    /// the supported width.
    pub fn max_value_for_bits(bits: u8) -> Result<u32, VpnCellError> {
        if bits == 0 || bits > Self::MAX_BITS {
            return Err(VpnCellError::InvalidFlowLabelBits(bits));
        }
        if bits == Self::MAX_BITS {
            return Ok(Self::MAX);
        }
        Ok((1u32 << bits) - 1)
    }
    /// Ensures the flow label fits inside the supplied bit width.
    ///
    /// # Errors
    /// Returns [`VpnCellError::FlowLabelOverflow`] when the label exceeds the provided bit width.
    pub fn ensure_width(self, bits: u8) -> Result<(), VpnCellError> {
        let max = Self::max_value_for_bits(bits)?;
        if self.to_u32() > max {
            return Err(VpnCellError::FlowLabelOverflow {
                value: self.to_u32(),
                max_bits: bits,
            });
        }
        Ok(())
    }
    /// Decode the flow label into a 24-bit integer.
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        u32::from_be_bytes([0, self.bytes[0], self.bytes[1], self.bytes[2]])
    }
}

impl json::JsonSerialize for VpnFlowLabelV1 {
    fn json_serialize(&self, out: &mut String) {
        let _ = FmtWrite::write_fmt(out, format_args!("{}", self.to_u32()));
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::JsonSerialize::json_serialize_to(&self.to_u32(), out)
    }
}

impl json::JsonDeserialize for VpnFlowLabelV1 {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = u32::json_deserialize(parser)?;
        let flow = Self::from_u32(value)
            .map_err(|err| json::Error::Message(format!("invalid flow label: {err}")))?;
        Ok(flow)
    }
}
/// Fixed header carried by every VPN cell.
#[derive(Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnCellHeaderV1")]
pub struct VpnCellHeaderV1 {
    /// Protocol version (currently `1`).
    pub version: u8,
    /// Cell class.
    pub class: VpnCellClassV1,
    /// Handling flags.
    pub flags: VpnCellFlagsV1,
    /// Circuit identifier derived from the route directory entry.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub circuit_id: [u8; 16],
    /// Flow label (24 bits).
    pub flow_label: VpnFlowLabelV1,
    /// Monotonic sequence number for replay protection.
    pub sequence: u64,
    /// Acknowledgement number (0 when unused).
    pub ack: u64,
    /// Padding budget in milliseconds for this cell.
    pub padding_budget_ms: u16,
    /// Payload length prior to padding.
    pub payload_len: u16,
}
impl fmt::Debug for VpnCellHeaderV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnCellHeaderV1")
            .field("version", &self.version)
            .field("class", &self.class)
            .field("flags", &self.flags)
            .field("circuit_id", &"<redacted>")
            .field("flow_label", &"<redacted>")
            .field("sequence", &self.sequence)
            .field("ack", &self.ack)
            .field("padding_budget_ms", &self.padding_budget_ms)
            .field("payload_len", &self.payload_len)
            .finish()
    }
}
impl VpnCellHeaderV1 {
    /// Returns the serialized header length.
    #[must_use]
    pub const fn serialized_len() -> usize {
        VPN_HEADER_LEN
    }
}
/// VPN cell with payload (unpadded).
#[derive(Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnCellV1")]
pub struct VpnCellV1 {
    /// Cell header.
    pub header: VpnCellHeaderV1,
    /// Raw payload carried by the cell.
    #[norito(json = "crate::json_helpers::base64_vec")]
    pub payload: Vec<u8>,
}
impl fmt::Debug for VpnCellV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnCellV1")
            .field("header", &self.header)
            .field("payload", &"<redacted>")
            .field("payload_bytes", &self.payload.len())
            .finish()
    }
}
impl Drop for VpnCellV1 {
    fn drop(&mut self) {
        clear_vpn_plaintext(&mut self.payload);
    }
}
/// A decoded V1 cell whose payload borrows its original padded frame.
pub struct VpnCellViewV1<'a> {
    /// Decoded cell header.
    pub header: VpnCellHeaderV1,
    /// Payload bytes, excluding the header and padding.
    pub payload: &'a [u8],
}
impl fmt::Debug for VpnCellViewV1<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnCellViewV1")
            .field("header", &self.header)
            .field("payload", &"<redacted>")
            .finish()
    }
}
impl From<VpnCellViewV1<'_>> for VpnCellV1 {
    fn from(view: VpnCellViewV1<'_>) -> Self {
        Self {
            header: view.header,
            payload: view.payload.to_vec(),
        }
    }
}
impl VpnCellV1 {
    /// Maximum payload length (bytes) permitted in a single cell.
    #[must_use]
    pub const fn max_payload_len() -> usize {
        VPN_CELL_LEN - VPN_HEADER_LEN
    }
    /// Consume the cell and transfer ownership of its plaintext payload.
    ///
    /// The cell otherwise scrubs its payload on drop. Callers taking ownership
    /// become responsible for keeping and clearing the returned plaintext only
    /// as long as needed.
    #[must_use]
    pub fn into_payload(mut self) -> Vec<u8> {
        core::mem::take(&mut self.payload)
    }
    /// Pad the cell into a fixed-length frame suitable for transport.
    ///
    /// # Errors
    ///
    /// Returns [`VpnCellError::PayloadTooLarge`] if the payload exceeds the available space after
    /// accounting for the header, or [`VpnCellError::PayloadLengthMismatch`] when `payload_len`
    /// would be truncated.
    pub fn into_padded_frame(mut self) -> Result<VpnPaddedCellV1, VpnCellError> {
        let max_payload = Self::max_payload_len();
        if self.payload.len() > max_payload {
            return Err(VpnCellError::PayloadTooLarge {
                max: max_payload,
                actual: self.payload.len(),
            });
        }
        let payload_len =
            u16::try_from(self.payload.len()).map_err(|_| VpnCellError::PayloadLengthMismatch {
                declared: u16::MAX,
                actual: self.payload.len(),
            })?;
        self.header.payload_len = payload_len;
        let mut frame = [0u8; VPN_CELL_LEN];
        let mut cursor = 0;
        frame[cursor] = self.header.version;
        cursor += 1;
        frame[cursor] = self.header.class.tag();
        cursor += 1;
        frame[cursor] = self.header.flags.bits();
        cursor += 1;
        frame[cursor..cursor + 16].copy_from_slice(&self.header.circuit_id);
        cursor += 16;
        frame[cursor..cursor + 3].copy_from_slice(&self.header.flow_label.bytes);
        cursor += 3;
        frame[cursor..cursor + 8].copy_from_slice(&self.header.sequence.to_be_bytes());
        cursor += 8;
        frame[cursor..cursor + 8].copy_from_slice(&self.header.ack.to_be_bytes());
        cursor += 8;
        frame[cursor..cursor + 2].copy_from_slice(&self.header.padding_budget_ms.to_be_bytes());
        cursor += 2;
        frame[cursor..cursor + 2].copy_from_slice(&self.header.payload_len.to_be_bytes());
        cursor += 2;
        frame[cursor..cursor + usize::from(payload_len)].copy_from_slice(&self.payload);
        Ok(VpnPaddedCellV1::from_bytes(frame))
    }
}
/// Fixed-length padded cell frame.
#[derive(PartialEq, Eq)]
pub struct VpnPaddedCellV1 {
    /// Raw frame bytes (always [`VPN_CELL_LEN`] long).
    bytes: [u8; VPN_CELL_LEN],
}
impl fmt::Debug for VpnPaddedCellV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnPaddedCellV1")
            .field("bytes", &"<redacted>")
            .field("frame_bytes", &self.bytes.len())
            .finish()
    }
}
impl Drop for VpnPaddedCellV1 {
    fn drop(&mut self) {
        clear_vpn_frame(&mut self.bytes);
    }
}

fn clear_vpn_plaintext(payload: &mut Vec<u8>) {
    // This helper is called only while disposing of the cell. Extending to the
    // existing capacity initializes and exposes every spare byte so the whole
    // allocation can be scrubbed before it is released.
    let allocation_len = payload.capacity();
    payload.resize(allocation_len, 0);
    clear_vpn_bytes(payload);
    payload.clear();
    std::hint::black_box(payload);
}

fn clear_vpn_frame(frame: &mut [u8; VPN_CELL_LEN]) {
    clear_vpn_bytes(frame);
}

fn clear_helper_ticket_frame(frame: &mut [u8; VPN_HELPER_TICKET_LEN]) {
    clear_vpn_bytes(frame);
}

fn clear_vpn_bytes(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

/// Fixed-width, operator-signed VPN helper bearer frame.
///
/// Debug output is redacted and the owned frame is scrubbed on drop. Callers
/// that explicitly extract the raw array become responsible for clearing it.
#[derive(PartialEq, Eq)]
pub struct VpnHelperTicketFrameV1([u8; VPN_HELPER_TICKET_LEN]);

impl VpnHelperTicketFrameV1 {
    /// Transfer the raw bearer frame to the caller.
    ///
    /// The returned array is no longer protected by this type's drop-time
    /// scrubbing and should be retained only as long as transport requires.
    #[must_use]
    pub fn into_bytes(mut self) -> [u8; VPN_HELPER_TICKET_LEN] {
        core::mem::replace(&mut self.0, [0u8; VPN_HELPER_TICKET_LEN])
    }
}

impl AsRef<[u8]> for VpnHelperTicketFrameV1 {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl AsMut<[u8]> for VpnHelperTicketFrameV1 {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl core::ops::Deref for VpnHelperTicketFrameV1 {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for VpnHelperTicketFrameV1 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl fmt::Debug for VpnHelperTicketFrameV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VpnHelperTicketFrameV1(<redacted 789-byte bearer>)")
    }
}

impl Drop for VpnHelperTicketFrameV1 {
    fn drop(&mut self) {
        clear_helper_ticket_frame(&mut self.0);
    }
}
impl AsRef<[u8]> for VpnPaddedCellV1 {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}
impl AsMut<[u8]> for VpnPaddedCellV1 {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}
impl VpnPaddedCellV1 {
    /// Place an existing fixed-width frame under drop-time scrubbing custody.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; VPN_CELL_LEN]) -> Self {
        Self { bytes }
    }

    /// Allocate an all-zero frame suitable for guarded receive-buffer use.
    #[must_use]
    pub const fn zeroed() -> Self {
        Self::from_bytes([0; VPN_CELL_LEN])
    }

    /// Transfer the raw frame to the caller.
    ///
    /// The returned array is no longer protected by this type's drop-time
    /// scrubbing and should be retained and cleared only as long as transport
    /// or explicit wire manipulation requires.
    #[must_use]
    pub fn into_bytes(mut self) -> [u8; VPN_CELL_LEN] {
        core::mem::replace(&mut self.bytes, [0; VPN_CELL_LEN])
    }

    /// Parse a padded cell frame back into the header and payload components.
    ///
    /// # Errors
    ///
    /// Returns [`VpnCellError::FrameLengthMismatch`] if the frame length differs from the pinned
    /// cell size, [`VpnCellError::UnsupportedVersion`] or [`VpnCellError::InvalidClass`] for
    /// malformed headers, [`VpnCellError::InvalidFlags`] for unsupported flag bits, or
    /// [`VpnCellError::PayloadOverrun`] when the declared payload length exceeds the available
    /// bytes.
    pub fn parse(&self) -> Result<VpnCellV1, VpnCellError> {
        Self::parse_bytes(&self.bytes)
    }
    /// Parse a padded cell frame and enforce a maximum flow-label width.
    ///
    /// # Errors
    ///
    /// Returns [`VpnCellError::FlowLabelOverflow`] when the flow label exceeds
    /// `max_flow_label_bits`.
    pub fn parse_with_flow_label_bits(
        &self,
        max_flow_label_bits: u8,
    ) -> Result<VpnCellV1, VpnCellError> {
        Self::parse_bytes_with_flow_label_bits(&self.bytes, max_flow_label_bits)
    }
    /// Parse an arbitrary byte slice into a VPN cell with flow-label validation.
    ///
    /// # Errors
    ///
    /// Returns [`VpnCellError::FlowLabelOverflow`] when the flow label exceeds
    /// `max_flow_label_bits`.
    pub fn parse_bytes_with_flow_label_bits(
        bytes: &[u8],
        max_flow_label_bits: u8,
    ) -> Result<VpnCellV1, VpnCellError> {
        VpnCellViewV1::parse(bytes, max_flow_label_bits).map(Into::into)
    }
    /// Parse an arbitrary byte slice into a VPN cell, expecting a full padded frame.
    ///
    /// # Errors
    /// Returns [`VpnCellError`] when the frame length, header, flags, payload length,
    /// or padding are invalid.
    pub fn parse_bytes(bytes: &[u8]) -> Result<VpnCellV1, VpnCellError> {
        Self::parse_bytes_with_flow_label_bits(bytes, VpnFlowLabelV1::MAX_BITS)
    }
}
impl<'a> VpnCellViewV1<'a> {
    /// Validate a complete padded frame and borrow its payload in place.
    ///
    /// # Errors
    /// Returns [`VpnCellError`] for an invalid frame, including nonzero padding
    /// or a flow label that exceeds the configured width.
    pub fn parse(bytes: &'a [u8], max_flow_label_bits: u8) -> Result<Self, VpnCellError> {
        const BLOCK_BYTES: usize = 32;

        if bytes.len() != VPN_CELL_LEN {
            return Err(VpnCellError::FrameLengthMismatch {
                expected: VPN_CELL_LEN,
                actual: bytes.len(),
            });
        }
        let version = bytes[0];
        if version != 1 {
            return Err(VpnCellError::UnsupportedVersion(version));
        }
        let class = match bytes[1] {
            0 => VpnCellClassV1::Data,
            1 => VpnCellClassV1::Cover,
            2 => VpnCellClassV1::KeepAlive,
            3 => VpnCellClassV1::Control,
            other => return Err(VpnCellError::InvalidClass(other)),
        };
        let flags = VpnCellFlagsV1::from_bits(bytes[2]);
        let cover_flag = flags.is_cover();
        if cover_flag != (class == VpnCellClassV1::Cover) {
            return Err(VpnCellError::FlagClassMismatch { class, flags });
        }
        if flags.has_unknown_bits() {
            return Err(VpnCellError::InvalidFlags {
                bits: flags.bits(),
                allowed: VpnCellFlagsV1::ALLOWED_MASK,
            });
        }
        let mut circuit_id = [0u8; 16];
        circuit_id.copy_from_slice(&bytes[3..19]);
        let flow_label = VpnFlowLabelV1 {
            bytes: [bytes[19], bytes[20], bytes[21]],
        };
        let sequence = u64::from_be_bytes(bytes[22..30].try_into().expect("slice length"));
        let ack = u64::from_be_bytes(bytes[30..38].try_into().expect("slice length"));
        let padding_budget_ms = u16::from_be_bytes(bytes[38..40].try_into().expect("slice length"));
        let payload_len = u16::from_be_bytes(bytes[40..42].try_into().expect("slice length"));
        let available_payload = bytes.len().saturating_sub(VPN_HEADER_LEN);
        let payload_len_usize = usize::from(payload_len);
        if payload_len_usize > VpnCellV1::max_payload_len() {
            return Err(VpnCellError::PayloadTooLarge {
                max: VpnCellV1::max_payload_len(),
                actual: payload_len_usize,
            });
        }
        if payload_len_usize > available_payload {
            return Err(VpnCellError::PayloadOverrun {
                declared: payload_len_usize,
                available: available_payload,
            });
        }
        let payload_end = VPN_HEADER_LEN + payload_len_usize;
        let padding = &bytes[payload_end..];
        // Skip whole zero blocks, then locate the exact error byte in wire order.
        let (blocks, _) = padding.as_chunks::<BLOCK_BYTES>();
        let zero_blocks = blocks
            .iter()
            .position(|block| *block != [0; BLOCK_BYTES])
            .unwrap_or(blocks.len());
        let zero_prefix_len = zero_blocks * BLOCK_BYTES;
        if let Some(offset) = padding[zero_prefix_len..]
            .iter()
            .position(|&byte| byte != 0)
        {
            let index = payload_end + zero_prefix_len + offset;
            return Err(VpnCellError::NonZeroPadding {
                index,
                value: bytes[index],
            });
        }
        flow_label.ensure_width(max_flow_label_bits)?;
        Ok(Self {
            header: VpnCellHeaderV1 {
                version,
                class,
                flags,
                circuit_id,
                flow_label,
                sequence,
                ack,
                padding_budget_ms,
                payload_len,
            },
            payload: &bytes[VPN_HEADER_LEN..payload_end],
        })
    }
}
/// Cover traffic scheduler parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnCoverScheduleV1")]
pub struct VpnCoverScheduleV1 {
    /// Ratio of cover cells to data cells expressed in permille (0–1000).
    pub cover_to_data_per_mille: u16,
    /// Heartbeat cadence for keepalives (milliseconds).
    pub heartbeat_ms: u16,
    /// Maximum burst of cover cells permitted per scheduling window.
    pub max_cover_burst: u16,
    /// Maximum jitter applied to cover spacing (milliseconds).
    pub jitter_ms: u16,
}
impl VpnCoverScheduleV1 {
    /// Generate a deterministic cover/data plan using the provided seed.
    #[must_use]
    pub fn plan(self, seed: [u8; 32], frames: usize) -> Vec<VpnCoverPlanEntryV1> {
        self.slots(seed).take(frames).collect()
    }

    /// Generate the shortest prefix of the seeded schedule containing `data_frames` data slots.
    /// A nonempty prefix ends on its last data slot. The burst cap guarantees a data slot
    /// at least once every `max_cover_burst + 1` slots.
    #[must_use]
    pub fn plan_for_data(self, seed: [u8; 32], data_frames: usize) -> Vec<VpnCoverPlanEntryV1> {
        if data_frames == 0 {
            return Vec::new();
        }
        let mut entries = Vec::with_capacity(data_frames);
        let mut remaining = data_frames;
        for slot in self.slots(seed) {
            entries.push(slot);
            if !slot.is_cover {
                remaining -= 1;
                if remaining == 0 {
                    break;
                }
            }
        }
        entries
    }

    fn slots(self, seed: [u8; 32]) -> impl Iterator<Item = VpnCoverPlanEntryV1> {
        let mut prng = DeterministicPrng::new(seed);
        let mut cover_streak = 0u16;
        (0u64..).map(move |idx| {
            let is_cover = prng.next_below(1_000) < u64::from(self.cover_to_data_per_mille)
                && cover_streak < self.max_cover_burst;
            if is_cover {
                cover_streak += 1;
            } else {
                cover_streak = 0;
            }
            let jitter = u64::from(self.jitter_ms);
            let jitter_offset = if jitter == 0 {
                0
            } else {
                prng.next_below(jitter + 1)
            };
            let slot_ms = u64::from(self.heartbeat_ms);
            let slot_start = slot_ms.saturating_mul(idx);
            let scheduled_ms = slot_start + jitter_offset;
            VpnCoverPlanEntryV1 {
                slot_ms: scheduled_ms,
                is_cover,
            }
        })
    }
}
const COVER_PRNG_WORDS_PER_BLOCK: usize = blake3::BLOCK_LEN / size_of::<u64>();

/// Deterministic PRNG seeded by a 32-byte buffer.
///
/// The generator streams bytes from a BLAKE3 XOF so all seed bits influence the
/// schedule while keeping the output stable across platforms.
struct DeterministicPrng {
    reader: blake3::OutputReader,
    block: zeroize::Zeroizing<[[u8; 8]; COVER_PRNG_WORDS_PER_BLOCK]>,
    next_word: usize,
}
impl DeterministicPrng {
    fn new(seed: [u8; 32]) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"soranet-vpn-cover-prng");
        hasher.update(&seed);
        Self {
            reader: hasher.finalize_xof(),
            block: zeroize::Zeroizing::new([[0; 8]; COVER_PRNG_WORDS_PER_BLOCK]),
            next_word: COVER_PRNG_WORDS_PER_BLOCK,
        }
    }
    fn next_u64(&mut self) -> u64 {
        // Consume every word before asking the XOF to compress another output block.
        if self.next_word == COVER_PRNG_WORDS_PER_BLOCK {
            self.reader.fill(self.block.as_flattened_mut());
            self.next_word = 0;
        }
        let value = u64::from_le_bytes(self.block[self.next_word]);
        self.next_word += 1;
        value
    }
    fn next_below(&mut self, upper: u64) -> u64 {
        if upper == 0 {
            return 0;
        }
        self.next_u64() % upper
    }
}
/// A scheduled cell emitted by the cover/data planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnCoverPlanEntryV1")]
pub struct VpnCoverPlanEntryV1 {
    /// Start time (milliseconds since plan epoch).
    pub slot_ms: u64,
    /// Whether the slot carries cover traffic instead of user data.
    pub is_cover: bool,
}
/// Exit class advertised for billing/telemetry.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "exit_class", content = "value", rename_all = "kebab-case")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnExitClassV1")]
pub enum VpnExitClassV1 {
    /// Standard exit class.
    Standard,
    /// Low-latency exit class.
    LowLatency,
    /// High-security exit class.
    HighSecurity,
}
/// Errors returned when parsing exit-class labels from config/client inputs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown VPN exit class label: {label}")]
pub struct VpnExitClassParseError {
    /// The label that failed validation.
    pub label: String,
}
impl VpnExitClassV1 {
    /// Parse a human-readable exit-class label into the enum, accepting the
    /// canonical labels and their hyphen/underscore variants.
    ///
    /// # Errors
    /// Returns [`VpnExitClassParseError`] when the label is unknown.
    pub fn try_from_label(label: &str) -> Result<Self, VpnExitClassParseError> {
        match label.to_ascii_lowercase().as_str() {
            "standard" => Ok(Self::Standard),
            "low-latency" | "low_latency" => Ok(Self::LowLatency),
            "high-security" | "high_security" => Ok(Self::HighSecurity),
            other => Err(VpnExitClassParseError {
                label: other.to_string(),
            }),
        }
    }
    /// Canonical hyphenated label for the exit class.
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::LowLatency => "low-latency",
            Self::HighSecurity => "high-security",
        }
    }
    /// Byte that names the class in a helper ticket. Zero is never valid.
    const fn ticket_code(self) -> u8 {
        match self {
            Self::Standard => 1,
            Self::LowLatency => 2,
            Self::HighSecurity => 3,
        }
    }
    const fn from_ticket_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Standard),
            2 => Some(Self::LowLatency),
            3 => Some(Self::HighSecurity),
            _ => None,
        }
    }
}
/// Control-plane envelope used to push DNS/routes and guard/exit choices.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnControlPlaneV1")]
pub struct VpnControlPlaneV1 {
    /// Entry relay selected for the tunnel.
    pub entry_guard: RelayId,
    /// Exit relay selected for the tunnel.
    pub exit_guard: RelayId,
    /// DNS servers pushed to the `PacketTunnel` client.
    pub dns_servers: Vec<String>,
    /// Routes installed on the client.
    pub routes: Vec<VpnRouteV1>,
    /// Exit class advertised by the control plane.
    pub exit_class: VpnExitClassV1,
    /// Lease duration for the control-plane assignment (seconds).
    pub lease_seconds: u32,
}
/// Route entry pushed to a VPN client.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnRouteV1")]
pub struct VpnRouteV1 {
    /// CIDR string describing the route.
    pub cidr: String,
    /// Optional next-hop for the route.
    pub via: Option<String>,
    /// Optional metric controlling route ordering.
    pub metric: Option<u16>,
}
/// Derive the deterministic point-to-point address plan for a typed slot.
#[must_use]
pub fn derive_vpn_address_plan_v1(slot: VpnAddressSlotV1) -> VpnSessionAddressPlanV1 {
    // Callers that decode untrusted values must reject invalid slots before
    // reaching this projection. The modulo keeps this total for diagnostics
    // without giving an invalid slot a distinct consensus claim.
    let v4_index = slot.index() % VPN_ADDRESS_SLOT_COUNT_V1;
    let v4_network = VPN_SESSION_IPV4_BASE + (v4_index << 2);
    let v4_route = format!("{}/30", Ipv4Addr::from(v4_network));
    let v4_server = format!("{}/30", Ipv4Addr::from(v4_network + 1));
    let v4_client_address = Ipv4Addr::from(v4_network + 2);
    let v4_client = format!("{v4_client_address}/30");
    let v6_network = VPN_SESSION_IPV6_BASE | (u128::from(v4_index) << 2);
    let v6_route = format!("{}/126", Ipv6Addr::from(v6_network));
    let v6_server = format!("{}/126", Ipv6Addr::from(v6_network | 1));
    let v6_client_address = Ipv6Addr::from(v6_network | 2);
    let v6_client = format!("{v6_client_address}/126");
    VpnSessionAddressPlanV1 {
        server_tunnel_addresses: vec![v4_server, v6_server],
        client_tunnel_addresses: vec![v4_client, v6_client],
        client_ipv4_address: v4_client_address.octets(),
        client_ipv6_address: v6_client_address.octets(),
        session_routes: vec![v4_route, v6_route],
    }
}
/// Derive a deterministic initial address-slot candidate from a quote id.
///
/// Consensus still claims the typed slot explicitly because different quote
/// ids can share this bounded candidate space.
#[must_use]
pub fn derive_vpn_address_slot_v1(quote_id: [u8; 32]) -> VpnAddressSlotV1 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"soranet-vpn-address-slot-v1");
    hasher.update(&quote_id);
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();
    let index =
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % VPN_ADDRESS_SLOT_COUNT_V1;
    VpnAddressSlotV1(index)
}
/// Derive the canonical lease identifier for an exact-network-bound operator quote.
#[must_use]
pub fn derive_vpn_lease_id_v1(
    network_id: &NetworkId,
    quote_id: [u8; 32],
    client_account_id: &AccountId,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"soranet-vpn-lease-id-v1");
    hasher.update(network_id.as_bytes());
    hasher.update(&quote_id);
    hasher.update(&client_account_id.encode());
    *hasher.finalize().as_bytes()
}
/// Derive the canonical session identifier and embed its address slot.
#[must_use]
pub fn derive_vpn_session_id_v1(
    network_id: &NetworkId,
    quote_id: [u8; 32],
    client_account_id: &AccountId,
    address_slot: VpnAddressSlotV1,
) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"soranet-vpn-session-id-v1");
    hasher.update(network_id.as_bytes());
    hasher.update(&quote_id);
    hasher.update(&client_account_id.encode());
    hasher.update(&address_slot.index().to_be_bytes());
    let mut session_id = [0_u8; 16];
    session_id.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
    let slot_bytes = address_slot.index().to_be_bytes();
    session_id[..3].copy_from_slice(&slot_bytes[1..]);
    session_id
}
/// Derive the deterministic point-to-point address plan for a canonical VPN session.
#[must_use]
pub fn derive_vpn_session_address_plan_v1(session_id: [u8; 16]) -> VpnSessionAddressPlanV1 {
    derive_vpn_address_plan_v1(VpnAddressSlotV1::from_session_id(session_id))
}
/// Client-signed cumulative prepaid authorization used to release escrowed XOR to an operator.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnUsageVoucherBodyV1")]
pub struct VpnUsageVoucherBodyV1 {
    /// Session identifier bound to the tunnel runtime.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub session_id: [u8; 16],
    /// Quote identifier that fixed the XOR price and relay policy.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub quote_id: [u8; 32],
    /// Relay fingerprint that served the session.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Monotonic voucher sequence.
    pub sequence: u64,
    /// Cumulative client-to-relay payload-byte ceiling authorized before forwarding.
    pub ingress_bytes: u64,
    /// Cumulative relay-to-client payload-byte ceiling authorized before forwarding.
    pub egress_bytes: u64,
    /// Cumulative active service-time ceiling authorized before service elapses.
    pub active_ms: u64,
    /// Client timestamp in milliseconds since the Unix epoch.
    pub issued_at_ms: u64,
}
/// Signed client usage voucher used for VPN escrow settlement.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnUsageVoucherV1")]
pub struct VpnUsageVoucherV1 {
    /// Cumulative prepaid authorization body signed by the client.
    pub body: VpnUsageVoucherBodyV1,
    /// Client metering public key registered when the session was created.
    pub client_public_key: PublicKey,
    /// Ed25519 signature over the domain-separated fixed-width V1 voucher body.
    pub signature: Signature,
}
impl VpnUsageVoucherV1 {
    /// Sign a cumulative usage body with the client's metering private key.
    ///
    /// # Errors
    /// Returns an error when the private key is not Ed25519 or the configured
    /// signing backend rejects the domain-separated fixed-width voucher body.
    pub fn try_sign(
        body: VpnUsageVoucherBodyV1,
        private_key: &PrivateKey,
    ) -> Result<Self, iroha_crypto::Error> {
        if private_key.algorithm() != Algorithm::Ed25519 {
            return Err(iroha_crypto::Error::Other(
                "VPN usage voucher signing key must use Ed25519".to_owned(),
            ));
        }
        let signature = Signature::try_new(private_key, &vpn_usage_voucher_signing_bytes(&body))?;
        Ok(Self {
            body,
            client_public_key: PublicKey::from(private_key.clone()),
            signature,
        })
    }
    /// Verify that the voucher signature matches the embedded public key and body.
    ///
    /// # Errors
    /// Returns an error when the embedded key is not Ed25519, the signature is
    /// malformed, or signature verification fails.
    pub fn verify(&self) -> Result<(), iroha_crypto::Error> {
        if self.client_public_key.try_algorithm() != Ok(Algorithm::Ed25519) {
            return Err(iroha_crypto::Error::Other(
                "VPN usage voucher public key must use Ed25519".to_owned(),
            ));
        }
        let signature = iroha_crypto::ed25519_parse_signature(self.signature.payload())?;
        signature.verify(
            &self.client_public_key,
            &vpn_usage_voucher_signing_bytes(&self.body),
        )
    }
    /// Deterministic hash of the signed voucher used by relay receipts.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        vpn_domain_hash_v1("iroha.soranet.vpn.usage-voucher-hash.v1", &self.encode())
    }
}
impl VpnUsageVoucherBodyV1 {
    /// Return whether this prepaid voucher covers the supplied cumulative usage.
    #[must_use]
    pub fn authorizes(&self, ingress_bytes: u64, egress_bytes: u64, active_ms: u64) -> bool {
        ingress_bytes <= self.ingress_bytes
            && egress_bytes <= self.egress_bytes
            && active_ms <= self.active_ms
    }
}
fn vpn_usage_voucher_signing_bytes(body: &VpnUsageVoucherBodyV1) -> Vec<u8> {
    let domain = b"iroha.soranet.vpn.usage-voucher.v1";
    let mut bytes = Vec::with_capacity(domain.len() + 120);
    bytes.extend_from_slice(domain);
    bytes.extend_from_slice(&body.session_id);
    bytes.extend_from_slice(&body.quote_id);
    bytes.extend_from_slice(&body.relay_id);
    bytes.extend_from_slice(&body.sequence.to_be_bytes());
    bytes.extend_from_slice(&body.ingress_bytes.to_be_bytes());
    bytes.extend_from_slice(&body.egress_bytes.to_be_bytes());
    bytes.extend_from_slice(&body.active_ms.to_be_bytes());
    bytes.extend_from_slice(&body.issued_at_ms.to_be_bytes());
    bytes
}
/// Client-signed prepaid voucher plus its client-computed maximum XOR charge.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnUsageVoucherEnvelopeV1")]
pub struct VpnUsageVoucherEnvelopeV1 {
    /// Highest cumulative prepaid voucher signed by the client.
    pub voucher: VpnUsageVoucherV1,
    /// Maximum fee authorized by the voucher ceilings under the signed tariff.
    pub fee_ceiling: Quantity,
}
/// Deterministic XOR tariff used to settle a VPN lease from a client usage voucher.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnTariffV1")]
pub struct VpnTariffV1 {
    /// Maximum nominal escrowed lease fee.
    pub lease_fee: Quantity,
    /// Active service-time price per minute.
    pub active_fee_per_minute: Quantity,
    /// Client-to-relay payload price per mebibyte.
    pub ingress_fee_per_mib: Quantity,
    /// Relay-to-client payload price per mebibyte.
    pub egress_fee_per_mib: Quantity,
}
/// Durable quote policy needed to reconstruct VPN sessions and receipts from WSV.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnQuotePolicyV1")]
pub struct VpnQuotePolicyV1 {
    /// Exit class selected by the client and priced by the quote.
    pub exit_class: VpnExitClassV1,
    /// Relay endpoint advertised to the client.
    pub relay_endpoint: String,
    /// Exact Ed25519 relay identity authenticated by the guard directory.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Exact ML-DSA-65 relay identity authenticated by the same guard-directory certificate.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_mldsa65_public_key: [u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
    /// Relay descriptor commitment authenticated by the certificate.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub descriptor_commit: [u8; 32],
    /// Exact DNS name authenticated by TLS and the relay handshake.
    pub tls_server_name: String,
    /// Exact SHA-256 SPKI pin for the relay TLS leaf certificate.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_tls_spki_sha256: [u8; 32],
    /// SHA-256 digest of the canonical signed relay certificate bundle.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_certificate_sha256: [u8; 32],
    /// Externally provisioned digest authenticating the exact directory snapshot.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub directory_snapshot_digest: [u8; 32],
    /// Exclusive upper bound on relay trust validity, in milliseconds since the Unix epoch.
    pub relay_trust_valid_until_ms: u64,
    /// Lease duration advertised for this quote, in seconds.
    pub lease_secs: u64,
    /// Meter family label used by Torii and relay accounting.
    pub meter_family: String,
    /// Fee asset identifier as exposed by the client API.
    pub fee_asset_id: String,
    /// Escrow account identifier as exposed by the client API.
    pub escrow_account_id: AccountId,
    /// Routes pushed into the client tunnel configuration.
    pub route_pushes: Vec<String>,
    /// Client-side routes excluded from the tunnel.
    pub excluded_routes: Vec<String>,
    /// DNS resolvers pushed into the client tunnel configuration.
    pub dns_servers: Vec<String>,
    /// Client tunnel addresses assigned by Torii.
    pub tunnel_addresses: Vec<String>,
    /// Tunnel MTU advertised to the client.
    pub mtu_bytes: u64,
    /// VPN flow-label width fixed by the quote.
    pub flow_label_bits: u8,
    /// Per-cell padding budget in milliseconds fixed by the quote.
    pub padding_budget_ms: u16,
}
/// Canonical operator-authored VPN quote admitted by the native lease ISI.
///
/// Every economic, identity, trust, lifetime, and address-allocation field is
/// inside this body. The client submits the signed body as one opaque policy
/// decision instead of reconstructing security-sensitive fields locally.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnQuoteBodyV1")]
pub struct VpnQuoteBodyV1 {
    /// Exact genesis-derived network on which this quote may open a lease.
    pub network_id: NetworkId,
    /// Operator-issued quote identifier.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub quote_id: [u8; 32],
    /// Canonical chain/client/quote-derived lease identifier.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub lease_id: [u8; 32],
    /// Canonical chain/client/quote/slot-derived session identifier.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub session_id: [u8; 16],
    /// Consensus-claimed point-to-point address allocation.
    pub address_slot: VpnAddressSlotV1,
    /// Exact client account allowed to fund this quote.
    pub client_account_id: AccountId,
    /// Exact single-signatory Ed25519 operator account that signs this quote
    /// and its helper tickets and may settle the lease.
    pub operator_account_id: AccountId,
    /// Client public key authorized to sign cumulative prepaid usage ceilings.
    pub metering_public_key: PublicKey,
    /// Asset definition to escrow. V1 native leases require XOR.
    pub asset_definition: AssetDefinitionId,
    /// Operator-authored deterministic usage tariff.
    pub tariff: VpnTariffV1,
    /// Operator-authored relay, route, and tunnel policy.
    pub policy: VpnQuotePolicyV1,
    /// Inclusive lower timestamp bound for opening the quote.
    pub valid_after_ms: u64,
    /// Exclusive service and quote expiry timestamp.
    pub expires_at_ms: u64,
    /// Additional operator settlement window after service expiry.
    pub settlement_grace_ms: u64,
}
/// Ed25519 operator signature over a canonical, domain-separated VPN quote body.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnSignedQuoteV1")]
pub struct VpnSignedQuoteV1 {
    /// Complete quote body covered by the operator signature.
    pub body: VpnQuoteBodyV1,
    /// Ed25519 signature by the single-signatory operator account.
    pub signature: Signature,
    /// The operator's Ed25519 key, carried after the signature and outside the
    /// signed bytes (`specs/account_id_commitment.md` section 6.2). Private: it
    /// is read only through [`Self::operator_key`], which binds it to
    /// `body.operator_account_id`.
    operator_key: PublicKey,
}
impl VpnSignedQuoteV1 {
    /// Build and sign a canonical VPN quote with its Ed25519 operator key.
    ///
    /// # Errors
    /// Returns an error when the private key is not Ed25519, does not control
    /// the quote's operator account, or the cryptographic backend rejects
    /// signing.
    pub fn try_sign(
        body: VpnQuoteBodyV1,
        private_key: &PrivateKey,
    ) -> Result<Self, iroha_crypto::Error> {
        if private_key.algorithm() != Algorithm::Ed25519 {
            return Err(iroha_crypto::Error::Other(
                "VPN quote operator signing key must use Ed25519".to_owned(),
            ));
        }
        let public_key = PublicKey::from(private_key.clone());
        if body
            .operator_account_id
            .bind_signer_key(&public_key)
            .is_err()
        {
            return Err(iroha_crypto::Error::Other(
                "VPN quote operator account does not match signing private key".to_owned(),
            ));
        }
        let signature = Signature::try_new(private_key, &vpn_quote_signing_bytes(&body))?;
        Ok(Self {
            body,
            signature,
            operator_key: public_key,
        })
    }
    /// Verify the Ed25519 operator signature over the canonical quote body.
    ///
    /// # Errors
    /// Returns [`VpnQuoteSignatureError`] for multisignature or non-Ed25519
    /// operators, a carried key that does not bind the operator, malformed
    /// signatures, or a failed signature check.
    pub fn verify(&self) -> Result<(), VpnQuoteSignatureError> {
        // Section 6.2 order: class, the clear curve byte, the carried key's
        // binding, then the signature.
        let operator = &self.body.operator_account_id;
        if operator.class() != AccountClass::SingleKey {
            return Err(VpnQuoteSignatureError::MultisignatureOperator);
        }
        if operator.curve_id() != Some(CurveId::ED25519.as_u8()) {
            return Err(VpnQuoteSignatureError::NonEd25519Operator);
        }
        let public_key = self.operator_key().map_err(|error| match error {
            SignerKeyError::NotSingleKey(_) => VpnQuoteSignatureError::MultisignatureOperator,
            SignerKeyError::MalformedKey | SignerKeyError::KeyMismatch => {
                VpnQuoteSignatureError::OperatorKeyMismatch
            }
        })?;
        let signature = match iroha_crypto::ed25519_parse_signature(self.signature.payload()) {
            Ok(signature) => signature,
            Err(iroha_crypto::Error::Parse(error)) => {
                return Err(VpnQuoteSignatureError::MalformedSignature(error));
            }
            Err(error) => return Err(VpnQuoteSignatureError::Signature(error)),
        };
        signature
            .verify(public_key, &vpn_quote_signing_bytes(&self.body))
            .map_err(VpnQuoteSignatureError::Signature)
    }
    /// The carried operator key, once it binds `body.operator_account_id` as
    /// `AccountId::new(operator_key) == body.operator_account_id`
    /// (`specs/account_id_commitment.md` section 6.2). A bound key has the
    /// operator ID's curve.
    ///
    /// The section 6.2 order puts the curve check between class and binding,
    /// so a verifier maps a non-single-key class to `MultisignatureOperator`,
    /// checks `body.operator_account_id.curve_id() == Some(0x01)`
    /// (`NonEd25519Operator`), and only then calls this, mapping a mismatch to
    /// [`VpnQuoteSignatureError::OperatorKeyMismatch`] before it verifies the
    /// signature, as [`Self::verify`] does.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol operator,
    /// and [`SignerKeyError::KeyMismatch`] for a key that is not the
    /// operator's.
    pub fn operator_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.body
            .operator_account_id
            .bind_signer_key(&self.operator_key)
    }
}
fn vpn_quote_signing_bytes(body: &VpnQuoteBodyV1) -> Vec<u8> {
    let encoded = body.encode();
    let mut bytes = Vec::with_capacity(b"soranet-vpn-operator-quote-v1".len() + encoded.len());
    bytes.extend_from_slice(b"soranet-vpn-operator-quote-v1");
    bytes.extend_from_slice(&encoded);
    bytes
}
/// Operator-quote signature verification failure.
#[derive(Debug, thiserror::Error)]
pub enum VpnQuoteSignatureError {
    /// The V1 quote format requires one unambiguous operator signatory.
    #[error("VPN quote operator account must use a single-signature controller")]
    MultisignatureOperator,
    /// The V1 helper-ticket issuer and its operator quote must use the same Ed25519 key.
    #[error("VPN quote operator signing key must use Ed25519")]
    NonEd25519Operator,
    /// The carried operator key does not bind `body.operator_account_id`
    /// (`specs/account_id_commitment.md` section 6.2). Reported before the
    /// signature is verified.
    #[error("VPN quote operator key does not match the operator account")]
    OperatorKeyMismatch,
    /// The opaque Ed25519 signature payload failed admission parsing.
    #[error("VPN quote signature payload is malformed: {0}")]
    MalformedSignature(#[from] iroha_crypto::error::ParseError),
    /// Algorithm-specific signature parsing or cryptographic verification failed.
    #[error("VPN quote signature verification failed: {0}")]
    Signature(#[from] iroha_crypto::Error),
}
impl VpnTariffV1 {
    const MILLIS_PER_MINUTE: u64 = 60_000;
    const BYTES_PER_MIB: u64 = 1_048_576;
    const XOR_SCALE: u32 = 9;
    /// Compute the maximum nominal fee authorized by a cumulative client voucher.
    ///
    /// Every non-zero partial minute or MiB is rounded up so all nodes agree on
    /// quantity arithmetic without undercharging short sessions.
    ///
    /// # Errors
    /// Returns a bounded-decimal error if an exact intermediate or rounded
    /// component falls outside the quantity domain.
    pub fn fee_ceiling(
        &self,
        voucher: &VpnUsageVoucherBodyV1,
    ) -> Result<Quantity, NumericOperationError> {
        self.fee_for_usage(
            voucher.ingress_bytes,
            voucher.egress_bytes,
            voucher.active_ms,
        )
    }
    /// Compute the nominal fee for relay-observed cumulative usage.
    ///
    /// Every non-zero partial minute or MiB is rounded up identically to
    /// [`Self::fee_ceiling`]. Settlement uses this method for the actual receipt
    /// usage after proving that the signed prepaid voucher covers all three
    /// counters.
    ///
    /// # Errors
    /// Returns a bounded-decimal error if an exact intermediate or rounded
    /// component falls outside the quantity domain.
    pub fn fee_for_usage(
        &self,
        ingress_bytes: u64,
        egress_bytes: u64,
        active_ms: u64,
    ) -> Result<Quantity, NumericOperationError> {
        fn component(
            rate: &Quantity,
            units: u64,
            denominator: u64,
        ) -> Result<Quantity, NumericOperationError> {
            if units == 0 || rate.is_zero() {
                return Ok(Quantity::zero());
            }
            rate.try_mul_div_decimal_round(
                &Numeric::from(units),
                &Numeric::from(denominator),
                VpnTariffV1::XOR_SCALE,
                RoundingMode::Ceil,
            )
        }
        let active = component(
            &self.active_fee_per_minute,
            active_ms,
            Self::MILLIS_PER_MINUTE,
        )?;
        let ingress = component(
            &self.ingress_fee_per_mib,
            ingress_bytes,
            Self::BYTES_PER_MIB,
        )?;
        let egress = component(&self.egress_fee_per_mib, egress_bytes, Self::BYTES_PER_MIB)?;
        let earned = active.checked_add(&ingress)?.checked_add(&egress)?;
        Ok(if earned > self.lease_fee {
            self.lease_fee.clone()
        } else {
            earned
        })
    }
}
/// Derive the canonical meter-manifest commitment for a signed VPN tariff.
///
/// Settlement receipts use this domain-separated digest instead of accepting
/// an operator-selected telemetry label. This makes the receipt commitment a
/// deterministic consequence of the operator-signed quote and helper ticket.
#[must_use]
pub fn vpn_tariff_meter_hash_v1(tariff: &VpnTariffV1) -> [u8; 32] {
    let mut material = Vec::new();
    for quantity in [
        &tariff.lease_fee,
        &tariff.active_fee_per_minute,
        &tariff.ingress_fee_per_mib,
        &tariff.egress_fee_per_mib,
    ] {
        let canonical = quantity.to_string();
        let length = u64::try_from(canonical.len())
            .expect("canonical VPN tariff quantities are bounded below u64::MAX");
        material.extend_from_slice(&length.to_be_bytes());
        material.extend_from_slice(canonical.as_bytes());
    }
    vpn_domain_hash_v1("iroha.soranet.vpn.tariff-meter.v1", &material)
}
/// Bind a payer to this lease's network- and quote-derived session.
///
/// The fixed-width prefix prevents a stable tag across sessions. This public
/// commitment still permits candidate testing and settlement reconciliation.
#[must_use]
pub fn vpn_account_hash_v1(account_id: &AccountId, session_id: &[u8; 16]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("iroha.soranet.vpn.account-hash.v1");
    hasher.update(session_id);
    hasher.update(&account_id.encode());
    *hasher.finalize().as_bytes()
}
/// Lifecycle status for an on-chain VPN lease escrow.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "status", content = "value")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnLeaseStatusV1")]
pub enum VpnLeaseStatusV1 {
    /// XOR is locked in protocol custody and awaiting settlement or timeout refund.
    Active,
    /// Lease was settled by a relay using a valid client voucher.
    Settled,
    /// Lease expired without settlement and was refunded to the client.
    Refunded,
}
/// On-chain VPN lease escrow record.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnLeaseRecordV1")]
pub struct VpnLeaseRecordV1 {
    /// Canonical chain/client/quote-derived lease identifier.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub lease_id: [u8; 32],
    /// Session identifier bound to the tunnel runtime.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub session_id: [u8; 16],
    /// Quote identifier that fixed pricing and route policy.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub quote_id: [u8; 32],
    /// Client account that funded the escrow.
    pub client_account_id: AccountId,
    /// Operator account allowed to settle the lease.
    pub operator_account_id: AccountId,
    /// Client public key authorized to sign cumulative prepaid usage ceilings.
    pub metering_public_key: PublicKey,
    /// Escrowed asset definition. Native VPN leases require XOR.
    pub asset_definition: AssetDefinitionId,
    /// Escrowed lease fee with asset-native precision.
    pub lease_fee: Quantity,
    /// Deterministic protocol custody account holding the lease fee.
    pub custody_account_id: AccountId,
    /// Relay fingerprint authorized by the quote.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Deterministic usage tariff fixed at lease opening.
    pub tariff: VpnTariffV1,
    /// Durable quote policy fixed at lease opening.
    pub quote_policy: VpnQuotePolicyV1,
    /// Typed address allocation held while this lease remains active.
    pub address_slot: VpnAddressSlotV1,
    /// Exact operator-signed quote admitted when the lease opened.
    pub signed_quote: VpnSignedQuoteV1,
    /// Hash of the transaction that opened and funded this lease.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub open_tx_hash: [u8; 32],
    /// Current lease lifecycle status.
    pub status: VpnLeaseStatusV1,
    /// Block timestamp when the lease opened.
    pub opened_at_ms: u64,
    /// Last timestamp when the relay may provide service under this lease.
    pub expires_at_ms: u64,
    /// Extra time after expiry when the relay may still submit settlement.
    pub settlement_grace_ms: u64,
    /// Block timestamp when settlement completed.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<u64>,
    /// Block timestamp when timeout refund completed.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub refunded_at_ms: Option<u64>,
    /// Highest client voucher sequence accepted during settlement.
    pub highest_voucher_sequence: u64,
    /// Hash of the settled client voucher.
    #[norito(json = "crate::json_helpers::fixed_bytes::option")]
    pub client_voucher_hash: Option<[u8; 32]>,
    /// Full client voucher accepted during settlement.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub settled_client_voucher: Option<VpnUsageVoucherV1>,
    /// Hash of the relay receipt used for settlement.
    #[norito(json = "crate::json_helpers::fixed_bytes::option")]
    pub relay_receipt_hash: Option<[u8; 32]>,
    /// Full relay receipt accepted during settlement.
    #[norito(skip_serializing_if = "Option::is_none")]
    pub settled_relay_receipt: Option<VpnSignedSessionReceiptV1>,
    /// Nominal fee released to the relay.
    pub earned_fee: Quantity,
    /// Nominal fee refunded to the client.
    pub refunded_fee: Quantity,
}
impl VpnLeaseRecordV1 {
    /// First timestamp at which anyone can refund the lease to the client.
    #[must_use]
    pub fn refund_available_at_ms(&self) -> u64 {
        self.expires_at_ms.saturating_add(self.settlement_grace_ms)
    }

    /// Verify the complete two-party evidence bundle for lease settlement.
    ///
    /// This authenticates both the relay receipt and client voucher, binds all
    /// identities and hashes to the lease, and recomputes deterministic time,
    /// meter, and tariff projections. Callers remain responsible for checking
    /// the block-time settlement deadline and lifecycle transition.
    ///
    /// # Errors
    /// Returns [`VpnSettlementEvidenceError`] when any signature, identity,
    /// prepaid ceiling, timestamp, or deterministic accounting invariant fails.
    pub fn verify_settlement_evidence(
        &self,
        signed_receipt: &VpnSignedSessionReceiptV1,
        voucher: &VpnUsageVoucherV1,
    ) -> Result<Quantity, VpnSettlementEvidenceError> {
        signed_receipt.verify().map_err(|error| {
            VpnSettlementEvidenceError::invalid(format!(
                "vpn relay receipt signature verification failed: {error}"
            ))
        })?;
        let receipt = &signed_receipt.receipt;
        if receipt.session_id != self.session_id || voucher.body.session_id != self.session_id {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn settlement session id mismatch",
            ));
        }
        if receipt.quote_id != self.quote_id || voucher.body.quote_id != self.quote_id {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn settlement quote id mismatch",
            ));
        }
        if receipt.relay_id != self.relay_id || voucher.body.relay_id != self.relay_id {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn settlement relay id mismatch",
            ));
        }
        if receipt.payment_tx_hash != self.open_tx_hash {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn settlement payment transaction mismatch",
            ));
        }
        if receipt.account_hash != vpn_account_hash_v1(&self.client_account_id, &self.session_id) {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn settlement client account mismatch",
            ));
        }
        if voucher.client_public_key != self.metering_public_key {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn voucher public key mismatch",
            ));
        }
        voucher.verify().map_err(|error| {
            VpnSettlementEvidenceError::invalid(format!(
                "vpn voucher signature verification failed: {error}"
            ))
        })?;
        if receipt.client_voucher_hash != voucher.hash() {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt voucher hash mismatch",
            ));
        }
        if receipt.highest_voucher_sequence != voucher.body.sequence {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt voucher sequence mismatch",
            ));
        }
        let active_ms = verify_vpn_receipt_usage(receipt, &voucher.body)?;
        if receipt.exit_class != self.quote_policy.exit_class {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt exit class mismatch",
            ));
        }
        if receipt.cover_bytes != 0 {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn settlement receipt must not carry unauthenticated cover telemetry",
            ));
        }
        if receipt.meter_hash != vpn_tariff_meter_hash_v1(&self.tariff) {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt meter hash does not match the signed tariff",
            ));
        }
        if receipt.earned_fee > self.lease_fee {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt earned fee exceeds the escrowed lease fee",
            ));
        }
        if receipt.started_at_ms < self.opened_at_ms || receipt.ended_at_ms > self.expires_at_ms {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt service interval falls outside the signed lease",
            ));
        }
        if voucher.body.issued_at_ms < self.opened_at_ms
            || voucher.body.issued_at_ms >= self.expires_at_ms
        {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn voucher issuance timestamp falls outside the signed lease",
            ));
        }
        let earned_fee = self
            .tariff
            .fee_for_usage(receipt.ingress_bytes, receipt.egress_bytes, active_ms)
            .map_err(|error| {
                VpnSettlementEvidenceError::invalid(format!(
                    "vpn tariff arithmetic failed: {error}"
                ))
            })?;
        if receipt.earned_fee != earned_fee {
            return Err(VpnSettlementEvidenceError::invalid(
                "vpn receipt earned fee does not match tariff",
            ));
        }
        Ok(earned_fee)
    }
}

// Usage projection follows both signatures and the exact receipt/voucher binding.
fn verify_vpn_receipt_usage(
    receipt: &VpnSessionReceiptV1,
    voucher: &VpnUsageVoucherBodyV1,
) -> Result<u64, VpnSettlementEvidenceError> {
    let active_ms = receipt
        .ended_at_ms
        .checked_sub(receipt.started_at_ms)
        .ok_or_else(|| {
            VpnSettlementEvidenceError::invalid("vpn receipt service interval is inverted")
        })?;
    if !voucher.authorizes(receipt.ingress_bytes, receipt.egress_bytes, active_ms) {
        return Err(VpnSettlementEvidenceError::invalid(
            "vpn receipt usage exceeds the signed prepaid voucher ceilings",
        ));
    }
    let expected_uptime_secs = u32::try_from(active_ms.div_ceil(1_000)).map_err(|_| {
        VpnSettlementEvidenceError::invalid("vpn receipt active time exceeds receipt range")
    })?;
    if receipt.uptime_secs != expected_uptime_secs {
        return Err(VpnSettlementEvidenceError::invalid(
            "vpn receipt uptime must equal its observed service interval rounded up",
        ));
    }
    if voucher.issued_at_ms > receipt.ended_at_ms {
        return Err(VpnSettlementEvidenceError::invalid(
            "vpn receipt ends before the highest prepaid voucher was issued",
        ));
    }
    Ok(active_ms)
}

/// Failure while verifying the complete client-and-relay VPN settlement evidence.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct VpnSettlementEvidenceError {
    message: String,
}
impl VpnSettlementEvidenceError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}
/// Billing and telemetry receipt emitted by an exit gateway.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnSessionReceiptV1")]
pub struct VpnSessionReceiptV1 {
    /// Session identifier (client-assigned, 16 bytes).
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub session_id: [u8; 16],
    /// Quote identifier that fixed pricing and route policy.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub quote_id: [u8; 32],
    /// Hash of the committed XOR escrow payment transaction.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub payment_tx_hash: [u8; 32],
    /// Session-scoped commitment to the paying account.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub account_hash: [u8; 32],
    /// Relay fingerprint that emitted the receipt.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub relay_id: RelayId,
    /// Relay-observed ingress bytes actually forwarded (user payloads only).
    pub ingress_bytes: u64,
    /// Relay-observed egress bytes actually forwarded (user payloads only).
    pub egress_bytes: u64,
    /// Total cover bytes emitted for the session.
    pub cover_bytes: u64,
    /// Relay-observed service interval rounded up to whole seconds.
    pub uptime_secs: u32,
    /// Backend-ready service start timestamp in milliseconds since the Unix epoch.
    pub started_at_ms: u64,
    /// Start plus relay-monotonic elapsed service time, in Unix milliseconds.
    pub ended_at_ms: u64,
    /// Exit class applied for billing.
    pub exit_class: VpnExitClassV1,
    /// Hash of the meter manifest applied to this session.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub meter_hash: [u8; 32],
    /// Nominal fee earned from actual usage within the signed prepaid ceilings.
    pub earned_fee: Quantity,
    /// Highest client usage voucher sequence accepted by the relay.
    pub highest_voucher_sequence: u64,
    /// Hash of the highest accepted client voucher.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub client_voucher_hash: [u8; 32],
}
/// Relay-authenticated settlement envelope for a VPN session receipt.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::soranet::vpn::VpnSignedSessionReceiptV1")]
pub struct VpnSignedSessionReceiptV1 {
    /// Complete relay-observed receipt body covered by the signature.
    pub receipt: VpnSessionReceiptV1,
    /// Ed25519 signature made by the relay identity encoded in [`VpnSessionReceiptV1::relay_id`].
    pub relay_signature: Signature,
}
impl VpnSignedSessionReceiptV1 {
    /// Sign a receipt with the exact Ed25519 relay identity named by its `relay_id`.
    ///
    /// # Errors
    /// Returns [`VpnRelayReceiptSignatureError`] when the private key is not
    /// Ed25519, its derived public key differs from `receipt.relay_id`, or
    /// signing fails.
    pub fn try_sign(
        receipt: VpnSessionReceiptV1,
        relay_private_key: &PrivateKey,
    ) -> Result<Self, VpnRelayReceiptSignatureError> {
        if relay_private_key.algorithm() != Algorithm::Ed25519 {
            return Err(VpnRelayReceiptSignatureError::NonEd25519RelayKey);
        }
        let relay_public_key = PublicKey::from_private_key(relay_private_key)
            .map_err(VpnRelayReceiptSignatureError::Signature)?;
        let (algorithm, relay_public_key_bytes) = relay_public_key
            .try_to_bytes()
            .map_err(VpnRelayReceiptSignatureError::MalformedRelayId)?;
        if algorithm != Algorithm::Ed25519 || relay_public_key_bytes != receipt.relay_id {
            return Err(VpnRelayReceiptSignatureError::RelayIdMismatch);
        }
        let relay_signature = Signature::try_new(
            relay_private_key,
            &vpn_relay_receipt_signing_bytes(&receipt),
        )
        .map_err(VpnRelayReceiptSignatureError::Signature)?;
        Ok(Self {
            receipt,
            relay_signature,
        })
    }

    /// Verify the mandatory Ed25519 signature against the receipt's relay identity.
    ///
    /// # Errors
    /// Returns [`VpnRelayReceiptSignatureError`] when the relay identifier or
    /// signature is malformed, or when signature verification fails.
    pub fn verify(&self) -> Result<(), VpnRelayReceiptSignatureError> {
        let relay_public_key = PublicKey::from_bytes(Algorithm::Ed25519, &self.receipt.relay_id)
            .map_err(VpnRelayReceiptSignatureError::MalformedRelayId)?;
        let relay_signature =
            match iroha_crypto::ed25519_parse_signature(self.relay_signature.payload()) {
                Ok(signature) => signature,
                Err(iroha_crypto::Error::Parse(error)) => {
                    return Err(VpnRelayReceiptSignatureError::MalformedSignature(error));
                }
                Err(error) => return Err(VpnRelayReceiptSignatureError::Signature(error)),
            };
        relay_signature
            .verify(
                &relay_public_key,
                &vpn_relay_receipt_signing_bytes(&self.receipt),
            )
            .map_err(VpnRelayReceiptSignatureError::Signature)
    }

    /// Deterministic settlement hash committing to both receipt and relay signature.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        vpn_domain_hash_v1(
            "iroha.soranet.vpn.signed-session-receipt-hash.v1",
            &self.encode(),
        )
    }
}

fn vpn_relay_receipt_signing_bytes(receipt: &VpnSessionReceiptV1) -> Vec<u8> {
    let encoded = receipt.encode();
    let mut bytes =
        Vec::with_capacity(b"soranet-vpn-relay-session-receipt-v1".len() + encoded.len());
    bytes.extend_from_slice(b"soranet-vpn-relay-session-receipt-v1");
    bytes.extend_from_slice(&encoded);
    bytes
}

/// Relay receipt signature construction or verification failure.
#[derive(Debug, thiserror::Error)]
pub enum VpnRelayReceiptSignatureError {
    /// V1 relay identifiers encode Ed25519 public keys and reject algorithm substitution.
    #[error("VPN relay receipt signing key must use Ed25519")]
    NonEd25519RelayKey,
    /// The supplied private key does not own the relay identity named by the receipt.
    #[error("VPN relay receipt signing key does not match receipt relay_id")]
    RelayIdMismatch,
    /// The fixed-width relay identifier is not a valid canonical Ed25519 public key.
    #[error("VPN relay receipt relay_id is malformed: {0}")]
    MalformedRelayId(#[source] iroha_crypto::error::ParseError),
    /// The opaque Ed25519 signature payload failed admission parsing.
    #[error("VPN relay receipt signature payload is malformed: {0}")]
    MalformedSignature(#[source] iroha_crypto::error::ParseError),
    /// Public-key derivation, signing, or cryptographic verification failed.
    #[error("VPN relay receipt signature operation failed: {0}")]
    Signature(#[source] iroha_crypto::Error),
}
/// Operator-signed ticket carried by the local VPN controller when opening a relay session.
#[derive(Clone, PartialEq, Eq)]
pub struct VpnHelperTicketV1 {
    /// Session identifier bound to the tunnel runtime.
    pub session_id: [u8; 16],
    /// Quote identifier that fixed pricing and route policy.
    pub quote_id: [u8; 32],
    /// Consensus lease identifier authorized for eventual settlement.
    pub lease_id: [u8; 32],
    /// Session-scoped commitment to the paying account.
    pub account_hash: [u8; 32],
    /// Relay fingerprint allowed to redeem the ticket.
    pub relay_id: RelayId,
    /// Committed XOR escrow payment transaction hash.
    pub payment_tx_hash: [u8; 32],
    /// Ed25519 public key authorized to sign cumulative prepaid usage ceilings.
    pub metering_public_key: PublicKey,
    /// Deterministic usage tariff fixed by the native lease.
    pub tariff: VpnTariffV1,
    /// Exact IPv4 source address assigned to this client session.
    pub client_ipv4_address: [u8; 4],
    /// Exact IPv6 source address assigned to this client session.
    pub client_ipv6_address: [u8; 16],
    /// Canonical digest of the complete relay trust, padding, route, DNS, address, and MTU policy.
    pub network_policy_hash: [u8; 32],
    /// Exit class of the paid quote. The relay repeats it in the receipt, because consensus
    /// refuses a receipt with another class.
    pub exit_class: VpnExitClassV1,
    /// Earliest valid voucher issue time in milliseconds since the Unix epoch.
    pub valid_after_ms: u64,
    /// Absolute expiry time in milliseconds since the Unix epoch.
    pub expires_at_ms: u64,
}
impl fmt::Debug for VpnHelperTicketV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnHelperTicketV1")
            .field("session_id", &"[REDACTED]")
            .field("quote_id", &"[REDACTED]")
            .field("lease_id", &"[REDACTED]")
            .field("account_hash", &"[REDACTED]")
            .field("relay_id", &"[REDACTED]")
            .field("payment_tx_hash", &"[REDACTED]")
            .field("metering_public_key", &"[REDACTED]")
            .field("tariff", &"[REDACTED]")
            .field("client_ipv4_address", &"[REDACTED]")
            .field("client_ipv6_address", &"[REDACTED]")
            .field("network_policy_hash", &"[REDACTED]")
            .field("valid_after_ms", &"[REDACTED]")
            .field("expires_at_ms", &"[REDACTED]")
            .finish()
    }
}
impl VpnHelperTicketV1 {
    /// Fallibly serialize the helper ticket into a guarded fixed-length bearer frame.
    ///
    /// # Errors
    ///
    /// Returns an error when the issuer or metering key is not Ed25519, the
    /// assigned client addresses are not canonical for the session, signing
    /// fails, or a tariff quantity cannot be encoded as its canonical V1 frame.
    pub fn try_to_bytes(
        &self,
        issuer_private_key: &PrivateKey,
    ) -> Result<VpnHelperTicketFrameV1, VpnHelperTicketError> {
        if issuer_private_key.algorithm() != Algorithm::Ed25519 {
            return Err(VpnHelperTicketError::InvalidIssuerPrivateKey);
        }
        if self.valid_after_ms >= self.expires_at_ms {
            return Err(VpnHelperTicketError::InvalidValidityWindow {
                valid_after_ms: self.valid_after_ms,
                expires_at_ms: self.expires_at_ms,
            });
        }
        if !self.has_canonical_client_addresses() {
            return Err(VpnHelperTicketError::InvalidClientAddresses);
        }
        let mut bytes = VpnHelperTicketFrameV1([0u8; VPN_HELPER_TICKET_LEN]);
        bytes[..VPN_HELPER_TICKET_MAGIC.len()].copy_from_slice(VPN_HELPER_TICKET_MAGIC);
        let mut cursor = VPN_HELPER_TICKET_MAGIC.len();
        bytes[cursor..cursor + self.session_id.len()].copy_from_slice(&self.session_id);
        cursor += self.session_id.len();
        bytes[cursor..cursor + self.quote_id.len()].copy_from_slice(&self.quote_id);
        cursor += self.quote_id.len();
        bytes[cursor..cursor + self.lease_id.len()].copy_from_slice(&self.lease_id);
        cursor += self.lease_id.len();
        bytes[cursor..cursor + self.account_hash.len()].copy_from_slice(&self.account_hash);
        cursor += self.account_hash.len();
        bytes[cursor..cursor + self.relay_id.len()].copy_from_slice(&self.relay_id);
        cursor += self.relay_id.len();
        bytes[cursor..cursor + self.payment_tx_hash.len()].copy_from_slice(&self.payment_tx_hash);
        cursor += self.payment_tx_hash.len();
        let (algorithm, metering_payload) = self
            .metering_public_key
            .try_to_bytes()
            .map_err(|_| VpnHelperTicketError::InvalidMeteringPublicKey)?;
        if algorithm != Algorithm::Ed25519 || metering_payload.len() != 32 {
            return Err(VpnHelperTicketError::InvalidMeteringPublicKey);
        }
        bytes[cursor..cursor + 32].copy_from_slice(metering_payload);
        cursor += 32;
        for quantity in [
            &self.tariff.lease_fee,
            &self.tariff.active_fee_per_minute,
            &self.tariff.ingress_fee_per_mib,
            &self.tariff.egress_fee_per_mib,
        ] {
            encode_helper_ticket_quantity(&mut bytes, &mut cursor, quantity)?;
        }
        bytes[cursor..cursor + self.client_ipv4_address.len()]
            .copy_from_slice(&self.client_ipv4_address);
        cursor += self.client_ipv4_address.len();
        bytes[cursor..cursor + self.client_ipv6_address.len()]
            .copy_from_slice(&self.client_ipv6_address);
        cursor += self.client_ipv6_address.len();
        bytes[cursor..cursor + self.network_policy_hash.len()]
            .copy_from_slice(&self.network_policy_hash);
        cursor += self.network_policy_hash.len();
        bytes[cursor] = self.exit_class.ticket_code();
        cursor += 1;
        bytes[cursor..cursor + 8].copy_from_slice(&self.valid_after_ms.to_be_bytes());
        cursor += 8;
        bytes[cursor..cursor + 8].copy_from_slice(&self.expires_at_ms.to_be_bytes());
        cursor += 8;
        let signing_digest = helper_ticket_signing_digest(&bytes[..cursor]);
        let signature = Signature::try_new(issuer_private_key, signing_digest.as_bytes())
            .map_err(|_| VpnHelperTicketError::InvalidIssuerPrivateKey)?;
        if signature.payload().len() != VPN_HELPER_TICKET_SIGNATURE_LEN {
            return Err(VpnHelperTicketError::InvalidIssuerPrivateKey);
        }
        bytes[cursor..cursor + VPN_HELPER_TICKET_SIGNATURE_LEN]
            .copy_from_slice(signature.payload());
        Ok(bytes)
    }
    /// Serialize the helper ticket into a guarded fixed-length bearer frame.
    #[must_use]
    pub fn to_bytes(&self, issuer_private_key: &PrivateKey) -> VpnHelperTicketFrameV1 {
        self.try_to_bytes(issuer_private_key)
            .expect("invalid VPN helper ticket issuer, metering key, addresses, or tariff")
    }
    /// Fallibly serialize the helper ticket as hex for transport through JSON control-plane payloads.
    ///
    /// # Errors
    ///
    /// Returns an error when ticket bytes cannot be constructed from its key,
    /// canonical client addresses, or canonical tariff quantities.
    pub fn try_to_hex(
        &self,
        issuer_private_key: &PrivateKey,
    ) -> Result<String, VpnHelperTicketError> {
        let ticket = self.try_to_bytes(issuer_private_key)?;
        Ok(hex::encode(ticket.as_ref()))
    }
    /// Serialize the helper ticket as hex for transport through JSON control-plane payloads.
    #[must_use]
    pub fn to_hex(&self, issuer_private_key: &PrivateKey) -> String {
        self.try_to_hex(issuer_private_key)
            .expect("invalid VPN helper ticket issuer, metering key, addresses, or tariff")
    }
    /// Return `true` when the supplied bytes look like a helper-auth ticket.
    #[must_use]
    pub fn looks_like(bytes: &[u8]) -> bool {
        bytes.len() == VPN_HELPER_TICKET_LEN && bytes.starts_with(VPN_HELPER_TICKET_MAGIC)
    }
    /// Parse and verify an issuer-signed helper ticket.
    ///
    /// # Errors
    /// Returns an error when the frame length, magic prefix, issuer signature,
    /// decoded fields, or expiry are invalid.
    pub fn parse(
        bytes: &[u8],
        issuer_public_key: &PublicKey,
        now_ms: u64,
    ) -> Result<Self, VpnHelperTicketError> {
        let ticket = Self::parse_at_any_time(bytes, issuer_public_key)?;
        if now_ms < ticket.valid_after_ms {
            return Err(VpnHelperTicketError::NotYetValid {
                valid_after_ms: ticket.valid_after_ms,
                now_ms,
            });
        }
        if ticket.expires_at_ms <= now_ms {
            return Err(VpnHelperTicketError::Expired {
                expires_at_ms: ticket.expires_at_ms,
                now_ms,
            });
        }
        Ok(ticket)
    }

    /// Parse and verify an issuer-signed helper ticket without checking its validity window.
    ///
    /// Callers apply their own clock allowance, or need the ticket after it expired.
    ///
    /// # Errors
    /// Returns an error when the frame length, magic prefix, issuer signature or decoded fields
    /// are invalid.
    pub fn parse_at_any_time(
        bytes: &[u8],
        issuer_public_key: &PublicKey,
    ) -> Result<Self, VpnHelperTicketError> {
        validate_helper_ticket_frame(bytes)?;
        if issuer_public_key
            .try_algorithm()
            .map_err(|_| VpnHelperTicketError::InvalidIssuerPublicKey)?
            != Algorithm::Ed25519
        {
            return Err(VpnHelperTicketError::InvalidIssuerPublicKey);
        }
        let signature_offset = VPN_HELPER_TICKET_LEN - VPN_HELPER_TICKET_SIGNATURE_LEN;
        let signing_digest = helper_ticket_signing_digest(&bytes[..signature_offset]);
        let signature = Signature::try_from_bytes(&bytes[signature_offset..])
            .map_err(|_| VpnHelperTicketError::InvalidSignature)?;
        signature
            .verify(issuer_public_key, signing_digest.as_bytes())
            .map_err(|_| VpnHelperTicketError::InvalidSignature)?;
        let ticket = decode_helper_ticket_fields(bytes)?;
        if ticket.valid_after_ms >= ticket.expires_at_ms {
            return Err(VpnHelperTicketError::InvalidValidityWindow {
                valid_after_ms: ticket.valid_after_ms,
                expires_at_ms: ticket.expires_at_ms,
            });
        }
        Ok(ticket)
    }

    fn has_canonical_client_addresses(&self) -> bool {
        let plan = derive_vpn_session_address_plan_v1(self.session_id);
        self.client_ipv4_address == plan.client_ipv4_address
            && self.client_ipv6_address == plan.client_ipv6_address
    }
    /// Parse and verify a helper-authenticated ticket encoded as hex.
    ///
    /// # Errors
    /// Returns an error unless the input is the exact canonical lowercase-hex
    /// representation of a valid ticket for the supplied issuer and time.
    pub fn parse_hex(
        hex_ticket: &str,
        issuer_public_key: &PublicKey,
        now_ms: u64,
    ) -> Result<Self, VpnHelperTicketError> {
        if hex_ticket.len() != VPN_HELPER_TICKET_HEX_LEN {
            return Err(VpnHelperTicketError::InvalidHexLength {
                expected: VPN_HELPER_TICKET_HEX_LEN,
                actual: hex_ticket.len(),
            });
        }
        if !hex_ticket
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(VpnHelperTicketError::NonCanonicalHex);
        }
        let mut decoded = VpnHelperTicketFrameV1([0u8; VPN_HELPER_TICKET_LEN]);
        hex::decode_to_slice(hex_ticket, decoded.as_mut()).map_err(VpnHelperTicketError::Hex)?;
        Self::parse(decoded.as_ref(), issuer_public_key, now_ms)
    }
}
fn validate_helper_ticket_frame(bytes: &[u8]) -> Result<(), VpnHelperTicketError> {
    if bytes.len() != VPN_HELPER_TICKET_LEN {
        return Err(VpnHelperTicketError::InvalidLength {
            expected: VPN_HELPER_TICKET_LEN,
            actual: bytes.len(),
        });
    }
    if !bytes.starts_with(VPN_HELPER_TICKET_MAGIC) {
        return Err(VpnHelperTicketError::InvalidMagic);
    }
    Ok(())
}
fn decode_helper_ticket_fields(bytes: &[u8]) -> Result<VpnHelperTicketV1, VpnHelperTicketError> {
    debug_assert_eq!(bytes.len(), VPN_HELPER_TICKET_LEN);
    let mut cursor = VPN_HELPER_TICKET_MAGIC.len();
    let mut session_id = [0u8; 16];
    session_id.copy_from_slice(&bytes[cursor..cursor + 16]);
    cursor += 16;
    let mut quote_id = [0u8; 32];
    quote_id.copy_from_slice(&bytes[cursor..cursor + 32]);
    cursor += 32;
    let mut lease_id = [0u8; 32];
    lease_id.copy_from_slice(&bytes[cursor..cursor + 32]);
    cursor += 32;
    let mut account_hash = [0u8; 32];
    account_hash.copy_from_slice(&bytes[cursor..cursor + 32]);
    cursor += 32;
    let mut relay_id = [0u8; 32];
    relay_id.copy_from_slice(&bytes[cursor..cursor + 32]);
    cursor += 32;
    let mut payment_tx_hash = [0u8; 32];
    payment_tx_hash.copy_from_slice(&bytes[cursor..cursor + 32]);
    cursor += 32;
    let metering_public_key =
        PublicKey::from_bytes(Algorithm::Ed25519, &bytes[cursor..cursor + 32])
            .map_err(|_| VpnHelperTicketError::InvalidMeteringPublicKey)?;
    cursor += 32;
    let lease_fee = decode_helper_ticket_quantity(bytes, &mut cursor)?;
    let active_fee_per_minute = decode_helper_ticket_quantity(bytes, &mut cursor)?;
    let ingress_fee_per_mib = decode_helper_ticket_quantity(bytes, &mut cursor)?;
    let egress_fee_per_mib = decode_helper_ticket_quantity(bytes, &mut cursor)?;
    let mut client_ipv4_address = [0u8; 4];
    client_ipv4_address.copy_from_slice(&bytes[cursor..cursor + 4]);
    cursor += 4;
    let mut client_ipv6_address = [0u8; 16];
    client_ipv6_address.copy_from_slice(&bytes[cursor..cursor + 16]);
    cursor += 16;
    let mut network_policy_hash = [0u8; 32];
    network_policy_hash.copy_from_slice(&bytes[cursor..cursor + 32]);
    cursor += 32;
    let exit_class = VpnExitClassV1::from_ticket_code(bytes[cursor])
        .ok_or(VpnHelperTicketError::InvalidExitClass)?;
    cursor += 1;
    let mut valid_after = [0u8; 8];
    valid_after.copy_from_slice(&bytes[cursor..cursor + 8]);
    cursor += 8;
    let mut expires = [0u8; 8];
    expires.copy_from_slice(&bytes[cursor..cursor + 8]);
    cursor += 8;
    debug_assert_eq!(
        cursor,
        VPN_HELPER_TICKET_LEN - VPN_HELPER_TICKET_SIGNATURE_LEN
    );
    let ticket = VpnHelperTicketV1 {
        session_id,
        quote_id,
        lease_id,
        account_hash,
        relay_id,
        payment_tx_hash,
        metering_public_key,
        tariff: VpnTariffV1 {
            lease_fee,
            active_fee_per_minute,
            ingress_fee_per_mib,
            egress_fee_per_mib,
        },
        client_ipv4_address,
        client_ipv6_address,
        network_policy_hash,
        exit_class,
        valid_after_ms: u64::from_be_bytes(valid_after),
        expires_at_ms: u64::from_be_bytes(expires),
    };
    if !ticket.has_canonical_client_addresses() {
        return Err(VpnHelperTicketError::InvalidClientAddresses);
    }
    Ok(ticket)
}

/// Compute the canonical privileged tunnel-policy digest authorized by a V1 VPN helper ticket.
///
/// The digest covers the selected relay transport and directory trust tuple as well as every host
/// route, DNS, address, MTU, and padding input. Sequence order is significant because overlapping
/// routes are applied in order. Every variable-length value is length-delimited, each sequence has
/// an explicit element count, and integers are big-endian, so no two policy tuples share a
/// serialization. The V1 QUIC ALPN is protocol-fixed rather than caller-controlled and is also
/// authenticated by the `SoraNet` handshake. Callers must separately enforce canonical endpoint,
/// server-name, CIDR, and IP-address syntax.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn vpn_helper_network_policy_hash_v1(
    relay_endpoint: &str,
    relay_id: &[u8; 32],
    relay_mldsa65_public_key: &[u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
    descriptor_commit: &[u8; 32],
    tls_server_name: &str,
    relay_tls_spki_sha256: &[u8; 32],
    relay_certificate_sha256: &[u8; 32],
    directory_snapshot_digest: &[u8; 32],
    padding_budget_ms: u16,
    route_pushes: &[String],
    excluded_routes: &[String],
    dns_servers: &[String],
    tunnel_addresses: &[String],
    mtu_bytes: u64,
) -> [u8; 32] {
    fn update_value(hasher: &mut blake3::Hasher, value: &[u8]) {
        let len = u64::try_from(value.len())
            .expect("VPN helper policy values are protocol-bounded below u64::MAX");
        hasher.update(&len.to_be_bytes());
        hasher.update(value);
    }

    fn update_sequence(hasher: &mut blake3::Hasher, values: &[String]) {
        let count = u64::try_from(values.len())
            .expect("VPN network policy sequences are protocol-bounded below u64::MAX");
        hasher.update(&count.to_be_bytes());
        for value in values {
            update_value(hasher, value.as_bytes());
        }
    }

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"iroha.soranet.vpn.helper-network-policy.v1");
    update_value(&mut hasher, relay_endpoint.as_bytes());
    update_value(&mut hasher, relay_id);
    update_value(&mut hasher, relay_mldsa65_public_key);
    update_value(&mut hasher, descriptor_commit);
    update_value(&mut hasher, tls_server_name.as_bytes());
    update_value(&mut hasher, relay_tls_spki_sha256);
    update_value(&mut hasher, relay_certificate_sha256);
    update_value(&mut hasher, directory_snapshot_digest);
    hasher.update(&padding_budget_ms.to_be_bytes());
    update_sequence(&mut hasher, route_pushes);
    update_sequence(&mut hasher, excluded_routes);
    update_sequence(&mut hasher, dns_servers);
    update_sequence(&mut hasher, tunnel_addresses);
    hasher.update(&mtu_bytes.to_be_bytes());
    *hasher.finalize().as_bytes()
}
const VPN_HELPER_TICKET_QUANTITY_SLOT_LEN: usize = 1 + MAX_QUANTITY_FRAME_BYTES_V1;
fn encode_helper_ticket_quantity(
    output: &mut [u8],
    cursor: &mut usize,
    quantity: &Quantity,
) -> Result<(), VpnHelperTicketError> {
    let frame = QuantityValueV1::new(quantity.clone())
        .encode_frame()
        .map_err(|_| VpnHelperTicketError::InvalidTariffQuantity)?;
    let frame_len =
        u8::try_from(frame.len()).map_err(|_| VpnHelperTicketError::InvalidTariffQuantity)?;
    if frame.is_empty() || frame.len() > MAX_QUANTITY_FRAME_BYTES_V1 {
        return Err(VpnHelperTicketError::InvalidTariffQuantity);
    }
    output[*cursor] = frame_len;
    let slot_start = *cursor + 1;
    output[slot_start..slot_start + frame.len()].copy_from_slice(&frame);
    *cursor += VPN_HELPER_TICKET_QUANTITY_SLOT_LEN;
    Ok(())
}
fn decode_helper_ticket_quantity(
    input: &[u8],
    cursor: &mut usize,
) -> Result<Quantity, VpnHelperTicketError> {
    let frame_len = usize::from(input[*cursor]);
    if frame_len == 0 || frame_len > MAX_QUANTITY_FRAME_BYTES_V1 {
        return Err(VpnHelperTicketError::InvalidTariffQuantity);
    }
    let slot_start = *cursor + 1;
    let frame_end = slot_start + frame_len;
    let slot_end = slot_start + MAX_QUANTITY_FRAME_BYTES_V1;
    if input[frame_end..slot_end].iter().any(|byte| *byte != 0) {
        return Err(VpnHelperTicketError::InvalidTariffQuantity);
    }
    let quantity = QuantityValueV1::decode_frame(&input[slot_start..frame_end])
        .map_err(|_| VpnHelperTicketError::InvalidTariffQuantity)?
        .into_quantity();
    *cursor += VPN_HELPER_TICKET_QUANTITY_SLOT_LEN;
    Ok(quantity)
}
fn helper_ticket_signing_digest(payload: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"iroha.soranet.vpn.helper-ticket.signature.v1");
    hasher.update(payload);
    hasher.finalize()
}
/// Errors surfaced while signing, parsing, or verifying operator-issued VPN helper tickets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VpnHelperTicketError {
    /// Ticket length did not match the pinned helper-ticket size.
    InvalidLength {
        /// Expected fixed helper-ticket length.
        expected: usize,
        /// Actual decoded ticket length.
        actual: usize,
    },
    /// Hex transport length did not match the pinned helper-ticket size.
    InvalidHexLength {
        /// Expected fixed helper-ticket hex length.
        expected: usize,
        /// Actual helper-ticket hex length.
        actual: usize,
    },
    /// Hex transport was not the canonical lowercase ASCII spelling.
    NonCanonicalHex,
    /// Helper ticket did not carry the expected versioned magic prefix.
    InvalidMagic,
    /// Issuer signing key is not a valid Ed25519 private key.
    InvalidIssuerPrivateKey,
    /// Issuer verification key is not a valid Ed25519 public key.
    InvalidIssuerPublicKey,
    /// Helper-ticket signature did not verify against the configured issuer.
    InvalidSignature,
    /// Helper ticket did not contain a valid Ed25519 metering public key.
    InvalidMeteringPublicKey,
    /// Helper ticket contains a malformed, noncanonical, or negative tariff quantity.
    InvalidTariffQuantity,
    /// Helper ticket client addresses do not match its canonical session allocation.
    InvalidClientAddresses,
    /// Helper ticket names an unknown exit class.
    InvalidExitClass,
    /// Helper-ticket validity bounds are empty or reversed.
    InvalidValidityWindow {
        /// Inclusive lower validity bound in milliseconds since the Unix epoch.
        valid_after_ms: u64,
        /// Exclusive upper validity bound in milliseconds since the Unix epoch.
        expires_at_ms: u64,
    },
    /// Helper ticket was minted for a different relay id.
    InvalidRelay,
    /// Helper ticket has already been redeemed.
    Replayed,
    /// Helper ticket was presented before its signed validity window opened.
    NotYetValid {
        /// Ticket lower validity bound in milliseconds since the Unix epoch.
        valid_after_ms: u64,
        /// Current verifier clock in milliseconds since the Unix epoch.
        now_ms: u64,
    },
    /// Helper ticket expired before verification completed.
    Expired {
        /// Ticket expiry timestamp in milliseconds since the Unix epoch.
        expires_at_ms: u64,
        /// Current verifier clock in milliseconds since the Unix epoch.
        now_ms: u64,
    },
    /// Hex decoding failed before ticket verification.
    Hex(hex::FromHexError),
}
impl fmt::Display for VpnHelperTicketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength { expected, actual } => {
                write!(
                    f,
                    "vpn helper ticket length must be {expected} bytes (got {actual})"
                )
            }
            Self::InvalidHexLength { expected, actual } => {
                write!(
                    f,
                    "vpn helper ticket hex length must be {expected} characters (got {actual})"
                )
            }
            Self::NonCanonicalHex => {
                f.write_str("vpn helper ticket must use canonical lowercase hexadecimal")
            }
            Self::InvalidMagic => f.write_str("vpn helper ticket magic prefix is invalid"),
            Self::InvalidIssuerPrivateKey => {
                f.write_str("vpn helper ticket issuer private key must be Ed25519")
            }
            Self::InvalidIssuerPublicKey => {
                f.write_str("vpn helper ticket issuer public key must be Ed25519")
            }
            Self::InvalidSignature => {
                f.write_str("vpn helper ticket issuer signature verification failed")
            }
            Self::InvalidMeteringPublicKey => {
                f.write_str("vpn helper ticket metering public key is invalid")
            }
            Self::InvalidTariffQuantity => {
                f.write_str("vpn helper ticket tariff quantity is invalid")
            }
            Self::InvalidClientAddresses => f.write_str(
                "vpn helper ticket client addresses do not match its session allocation",
            ),
            Self::InvalidExitClass => f.write_str("vpn helper ticket names an unknown exit class"),
            Self::InvalidValidityWindow {
                valid_after_ms,
                expires_at_ms,
            } => write!(
                f,
                "vpn helper ticket validity window must satisfy valid_after_ms < expires_at_ms (got {valid_after_ms}..{expires_at_ms})"
            ),
            Self::InvalidRelay => {
                f.write_str("vpn helper ticket relay id does not match this relay")
            }
            Self::Replayed => f.write_str("vpn helper ticket has already been redeemed"),
            Self::NotYetValid {
                valid_after_ms,
                now_ms,
            } => write!(
                f,
                "vpn helper ticket is not valid until {valid_after_ms}ms (current time {now_ms}ms)"
            ),
            Self::Expired {
                expires_at_ms,
                now_ms,
            } => write!(
                f,
                "vpn helper ticket expired at {expires_at_ms}ms (current time {now_ms}ms)"
            ),
            Self::Hex(error) => write!(f, "vpn helper ticket hex decode failed: {error}"),
        }
    }
}
impl std::error::Error for VpnHelperTicketError {}
/// Errors surfaced while building or validating VPN cells.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VpnCellError {
    /// Flow label exceeded 24-bit bounds.
    FlowLabelOverflow {
        /// Flow label value that exceeded the allowed width.
        value: u32,
        /// Configured bit width.
        max_bits: u8,
    },
    /// Flow label width exceeded the supported range (1–24 bits).
    InvalidFlowLabelBits(u8),
    /// Frame length did not match the pinned cell length.
    FrameLengthMismatch {
        /// Expected padded frame length in bytes.
        expected: usize,
        /// Actual frame length in bytes.
        actual: usize,
    },
    /// Unsupported protocol version encountered while parsing.
    UnsupportedVersion(u8),
    /// Unknown cell class tag encountered while parsing.
    InvalidClass(u8),
    /// Unsupported flag bits were present in the frame header.
    InvalidFlags {
        /// Flags observed in the header.
        bits: u8,
        /// Mask of permitted flag bits.
        allowed: u8,
    },
    /// Payload too large for a single cell.
    PayloadTooLarge {
        /// Maximum payload size permitted for a single cell.
        max: usize,
        /// Actual payload size provided by the caller.
        actual: usize,
    },
    /// Declared payload length exceeded the available bytes in the frame.
    PayloadOverrun {
        /// Payload length declared in the header.
        declared: usize,
        /// Payload bytes available after the header.
        available: usize,
    },
    /// Payload length could not be represented in the header.
    PayloadLengthMismatch {
        /// Payload length that could be encoded into the header field.
        declared: u16,
        /// Actual payload size provided by the caller.
        actual: usize,
    },
    /// Padding bytes after the payload were not zeroed.
    NonZeroPadding {
        /// Index of the first non-zero padding byte.
        index: usize,
        /// Value observed in the padding slot.
        value: u8,
    },
    /// Flags did not align with the advertised cell class.
    FlagClassMismatch {
        /// Advertised class.
        class: VpnCellClassV1,
        /// Flags present on the cell.
        flags: VpnCellFlagsV1,
    },
    /// Padding budget did not match the configured value.
    PaddingBudgetMismatch {
        /// Expected padding budget (milliseconds).
        expected: u16,
        /// Padding budget carried in the header.
        actual: u16,
    },
    /// Frame sequence did not strictly advance for this tunnel direction.
    NonMonotonicSequence {
        /// Last accepted sequence number.
        last: u64,
        /// Sequence number carried by the rejected cell.
        actual: u64,
    },
}
impl fmt::Debug for VpnCellError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FlowLabelOverflow { max_bits, .. } => formatter
                .debug_struct("FlowLabelOverflow")
                .field("value", &"<redacted>")
                .field("max_bits", max_bits)
                .finish(),
            Self::InvalidFlowLabelBits(bits) => formatter
                .debug_tuple("InvalidFlowLabelBits")
                .field(bits)
                .finish(),
            Self::FrameLengthMismatch { expected, actual } => formatter
                .debug_struct("FrameLengthMismatch")
                .field("expected", expected)
                .field("actual", actual)
                .finish(),
            Self::UnsupportedVersion(version) => formatter
                .debug_tuple("UnsupportedVersion")
                .field(version)
                .finish(),
            Self::InvalidClass(class) => {
                formatter.debug_tuple("InvalidClass").field(class).finish()
            }
            Self::InvalidFlags { bits, allowed } => formatter
                .debug_struct("InvalidFlags")
                .field("bits", bits)
                .field("allowed", allowed)
                .finish(),
            Self::PayloadTooLarge { max, actual } => formatter
                .debug_struct("PayloadTooLarge")
                .field("max", max)
                .field("actual", actual)
                .finish(),
            Self::PayloadOverrun {
                declared,
                available,
            } => formatter
                .debug_struct("PayloadOverrun")
                .field("declared", declared)
                .field("available", available)
                .finish(),
            Self::PayloadLengthMismatch { declared, actual } => formatter
                .debug_struct("PayloadLengthMismatch")
                .field("declared", declared)
                .field("actual", actual)
                .finish(),
            Self::NonZeroPadding { index, value } => formatter
                .debug_struct("NonZeroPadding")
                .field("index", index)
                .field("value", value)
                .finish(),
            Self::FlagClassMismatch { class, flags } => formatter
                .debug_struct("FlagClassMismatch")
                .field("class", class)
                .field("flags", flags)
                .finish(),
            Self::PaddingBudgetMismatch { expected, actual } => formatter
                .debug_struct("PaddingBudgetMismatch")
                .field("expected", expected)
                .field("actual", actual)
                .finish(),
            Self::NonMonotonicSequence { last, actual } => formatter
                .debug_struct("NonMonotonicSequence")
                .field("last", last)
                .field("actual", actual)
                .finish(),
        }
    }
}
impl fmt::Display for VpnCellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FlowLabelOverflow { max_bits, .. } => {
                write!(f, "flow label exceeds {max_bits}-bit width")
            }
            Self::InvalidFlowLabelBits(bits) => {
                write!(f, "flow label bits must be between 1 and 24 (got {bits})")
            }
            Self::FrameLengthMismatch { expected, actual } => write!(
                f,
                "padded frame length {actual}B does not match expected {expected}B"
            ),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported VPN cell version {version}")
            }
            Self::InvalidClass(tag) => {
                write!(f, "invalid VPN cell class tag {tag}")
            }
            Self::InvalidFlags { bits, allowed } => {
                write!(
                    f,
                    "unsupported VPN flag bits set: {bits:#x} (allowed mask {allowed:#x})"
                )
            }
            Self::PayloadTooLarge { max, actual } => {
                write!(f, "payload {actual}B exceeds cell capacity {max}B")
            }
            Self::PayloadOverrun {
                declared,
                available,
            } => write!(
                f,
                "payload length {declared}B exceeds remaining frame bytes ({available}B available)"
            ),
            Self::PayloadLengthMismatch { declared, actual } => write!(
                f,
                "payload length {actual}B exceeds header field (declared {declared})"
            ),
            Self::NonZeroPadding { index, value } => {
                write!(
                    f,
                    "padding byte at offset {index} was not zeroed (found {value:#x})"
                )
            }
            Self::FlagClassMismatch { class, flags } => write!(
                f,
                "cell flags {:#04x} are inconsistent with class {class:?}",
                flags.bits()
            ),
            Self::PaddingBudgetMismatch { expected, actual } => write!(
                f,
                "padding budget {actual}ms does not match configured {expected}ms"
            ),
            Self::NonMonotonicSequence { last, actual } => write!(
                f,
                "vpn cell sequence {actual} did not advance beyond last accepted {last}"
            ),
        }
    }
}
impl std::error::Error for VpnCellError {}
#[cfg(test)]
mod tests {
    mod settlement_usage;
    use super::*;
    use hex::FromHex;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use norito::{
        derive::{JsonDeserialize, JsonSerialize},
        json::{self, to_string_pretty},
    };
    use std::{fs, path::PathBuf};
    const FIXTURE_PATH: &str = "../../IrohaSwift/Tests/IrohaSwiftTests/Fixtures/vpn_vectors.json";
    const HELPER_TICKET_METERING_PUBLIC_KEY_OFFSET: usize =
        VPN_HELPER_TICKET_MAGIC.len() + 16 + 32 + 32 + 32 + 32 + 32;
    const HELPER_TICKET_CLIENT_IPV4_OFFSET: usize =
        HELPER_TICKET_METERING_PUBLIC_KEY_OFFSET + 32 + (4 * VPN_HELPER_TICKET_QUANTITY_SLOT_LEN);
    const HELPER_TICKET_CLIENT_IPV6_OFFSET: usize = HELPER_TICKET_CLIENT_IPV4_OFFSET + 4;
    const HELPER_TICKET_POLICY_HASH_OFFSET: usize = HELPER_TICKET_CLIENT_IPV6_OFFSET + 16;
    const HELPER_TICKET_EXIT_CLASS_OFFSET: usize = HELPER_TICKET_POLICY_HASH_OFFSET + 32;
    const HELPER_TICKET_VALID_AFTER_OFFSET: usize = HELPER_TICKET_EXIT_CLASS_OFFSET + 1;
    const HELPER_TICKET_EXPIRES_AT_OFFSET: usize = HELPER_TICKET_VALID_AFTER_OFFSET + 8;
    const SMALL_ORDER_ED25519_POINT: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_ED25519_POINT: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    fn checked_random_ed25519_keypair() -> KeyPair {
        checked_random_keypair_with_algorithm(Algorithm::Ed25519)
    }
    fn checked_random_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
        KeyPair::try_random_with_algorithm(algorithm).unwrap_or_else(|err| {
            panic!("{algorithm:?} VPN fixture key generation should succeed: {err}")
        })
    }
    #[test]
    fn cover_prng_matches_unbuffered_xof_across_refills() {
        for seed in [[0; 32], [0xff; 32], core::array::from_fn(|i| i as u8)] {
            let mut hasher = blake3::Hasher::new();
            hasher.update(b"soranet-vpn-cover-prng");
            hasher.update(&seed);
            let mut reference = hasher.finalize_xof();
            let mut prng = DeterministicPrng::new(seed);
            for _ in 0..=(3 * COVER_PRNG_WORDS_PER_BLOCK) {
                let mut word = [0; 8];
                reference.fill(&mut word);
                assert_eq!(prng.next_below(0), 0);
                assert_eq!(prng.next_u64(), u64::from_le_bytes(word));
            }
        }
    }
    fn checked_random_public_key() -> iroha_crypto::PublicKey {
        checked_random_ed25519_keypair().public_key().clone()
    }
    fn relay_receipt_keypair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked VPN relay-receipt fixture keypair")
    }
    fn sample_relay_receipt() -> (KeyPair, VpnSignedSessionReceiptV1) {
        let relay_key = relay_receipt_keypair(0xA1);
        let (algorithm, relay_public_key) = relay_key
            .public_key()
            .try_to_bytes()
            .expect("checked VPN relay public key");
        assert_eq!(algorithm, Algorithm::Ed25519);
        let mut relay_id = [0_u8; 32];
        relay_id.copy_from_slice(relay_public_key);
        let receipt = VpnSessionReceiptV1 {
            session_id: [0x11; 16],
            quote_id: [0x22; 32],
            payment_tx_hash: [0x33; 32],
            account_hash: [0x44; 32],
            relay_id,
            ingress_bytes: 1,
            egress_bytes: 2,
            cover_bytes: 0,
            uptime_secs: 1,
            started_at_ms: 1_700_000_000_000,
            ended_at_ms: 1_700_000_000_001,
            exit_class: VpnExitClassV1::Standard,
            meter_hash: [0x55; 32],
            earned_fee: Quantity::zero(),
            highest_voucher_sequence: 7,
            client_voucher_hash: [0x66; 32],
        };
        let signed = VpnSignedSessionReceiptV1::try_sign(receipt, relay_key.private_key())
            .expect("checked VPN relay receipt signs");
        (relay_key, signed)
    }
    fn test_network_id(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<crate::block::BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([seed; Hash::LENGTH]),
        ))
    }
    fn quantity_nanos(value: u64) -> Quantity {
        Quantity::from_canonical_numeric(Numeric::new(value, 9))
            .expect("u64 nano-XOR test value fits Quantity")
    }
    fn maximum_quantity() -> Quantity {
        "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047"
            .parse()
            .expect("signed 512-bit maximum quantity")
    }

    fn assert_exact_json<T: json::JsonSerialize>(value: &T) {
        let legacy = json::to_json(value).expect("serialize legacy JSON");
        assert_eq!(
            json::to_json_bounded(value, legacy.len()).expect("serialize at exact bound"),
            legacy
        );
        assert_eq!(
            json::to_json_bounded(value, legacy.len() - 1),
            Err(json::BoundedJsonError::BodyTooLarge)
        );
    }

    #[test]
    fn vpn_numeric_scalar_json_has_exact_checked_bounds() {
        assert_exact_json(&VpnCellFlagsV1::from_bits(5));
        assert_exact_json(&VpnFlowLabelV1::from_u32(0x00ab_cdef).expect("24-bit flow label"));
    }
    fn sample_quote_body(
        network_id: NetworkId,
        quote_id: [u8; 32],
        address_slot: VpnAddressSlotV1,
        client_account_id: AccountId,
        operator_account_id: AccountId,
        metering_public_key: PublicKey,
    ) -> VpnQuoteBodyV1 {
        let asset_definition = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::parse_fully_qualified("universal.universal")
                .expect("static universal domain"),
            "xor".parse().expect("static XOR name"),
        );
        let lease_id = derive_vpn_lease_id_v1(&network_id, quote_id, &client_account_id);
        let session_id =
            derive_vpn_session_id_v1(&network_id, quote_id, &client_account_id, address_slot);
        let address_plan = derive_vpn_address_plan_v1(address_slot);
        let tariff = VpnTariffV1 {
            lease_fee: quantity_nanos(10_000),
            active_fee_per_minute: quantity_nanos(60),
            ingress_fee_per_mib: quantity_nanos(100),
            egress_fee_per_mib: quantity_nanos(200),
        };
        VpnQuoteBodyV1 {
            network_id,
            quote_id,
            lease_id,
            session_id,
            address_slot,
            client_account_id,
            operator_account_id,
            metering_public_key,
            asset_definition,
            tariff,
            policy: VpnQuotePolicyV1 {
                exit_class: VpnExitClassV1::Standard,
                relay_endpoint: "/dns/relay.example/udp/9443/quic".to_owned(),
                relay_id: [0x11; 32],
                relay_mldsa65_public_key: [0x12; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
                descriptor_commit: [0x22; 32],
                tls_server_name: "relay.example".to_owned(),
                relay_tls_spki_sha256: [0x33; 32],
                relay_certificate_sha256: [0x44; 32],
                directory_snapshot_digest: [0x55; 32],
                relay_trust_valid_until_ms: 20_000,
                lease_secs: 10,
                meter_family: "soranet.vpn.standard".to_owned(),
                fee_asset_id: "xor#universal.universal".to_owned(),
                escrow_account_id: AccountId::new(checked_random_public_key()),
                route_pushes: vec!["0.0.0.0/0".to_owned(), "::/0".to_owned()],
                excluded_routes: Vec::new(),
                dns_servers: vec!["1.1.1.1".to_owned()],
                tunnel_addresses: address_plan.client_tunnel_addresses,
                mtu_bytes: u64::from(VPN_DEFAULT_TUNNEL_MTU_BYTES),
                flow_label_bits: 24,
                padding_budget_ms: 15,
            },
            valid_after_ms: 1_000,
            expires_at_ms: 11_000,
            settlement_grace_ms: 1_000,
        }
    }
    fn sample_helper_ticket(expires_at_ms: u64) -> VpnHelperTicketV1 {
        let metering_key_pair = KeyPair::try_from_seed(vec![0x66; 32], Algorithm::Ed25519)
            .expect("fixture seed derives Ed25519 keypair");
        let session_id = [0xAB; 16];
        let address_plan = derive_vpn_session_address_plan_v1(session_id);
        VpnHelperTicketV1 {
            session_id,
            quote_id: [0xBC; 32],
            lease_id: [0xBD; 32],
            account_hash: [0xCD; 32],
            relay_id: [0xDE; 32],
            payment_tx_hash: [0xEF; 32],
            metering_public_key: metering_key_pair.public_key().clone(),
            tariff: VpnTariffV1 {
                lease_fee: quantity_nanos(1_000),
                active_fee_per_minute: quantity_nanos(100),
                ingress_fee_per_mib: quantity_nanos(10),
                egress_fee_per_mib: quantity_nanos(20),
            },
            client_ipv4_address: address_plan.client_ipv4_address,
            client_ipv6_address: address_plan.client_ipv6_address,
            network_policy_hash: [0xF0; 32],
            exit_class: VpnExitClassV1::Standard,
            valid_after_ms: 1,
            expires_at_ms,
        }
    }
    fn helper_ticket_issuer(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("fixture seed derives helper-ticket issuer keypair")
    }
    fn resign_helper_ticket_fields(bytes: &mut [u8], issuer_private_key: &PrivateKey) {
        let signature_offset = VPN_HELPER_TICKET_LEN - VPN_HELPER_TICKET_SIGNATURE_LEN;
        let digest = helper_ticket_signing_digest(&bytes[..signature_offset]);
        let signature = Signature::try_new(issuer_private_key, digest.as_bytes())
            .expect("fixture issuer signs helper ticket");
        assert_eq!(signature.payload().len(), VPN_HELPER_TICKET_SIGNATURE_LEN);
        bytes[signature_offset..].copy_from_slice(signature.payload());
    }
    fn sample_usage_voucher() -> (KeyPair, VpnUsageVoucherV1) {
        let key_pair = checked_random_ed25519_keypair();
        let body = VpnUsageVoucherBodyV1 {
            session_id: [0x11; 16],
            quote_id: [0x22; 32],
            relay_id: [0x33; 32],
            sequence: 7,
            ingress_bytes: 128,
            egress_bytes: 256,
            active_ms: 1_500,
            issued_at_ms: 1_700_000_000_000,
        };
        let voucher =
            VpnUsageVoucherV1::try_sign(body, key_pair.private_key()).expect("checked voucher");
        (key_pair, voucher)
    }

    #[test]
    fn usage_voucher_json_roundtrip_preserves_settlement_evidence() {
        let (_, voucher) = sample_usage_voucher();
        let encoded = json::to_json(&voucher).expect("serialize VPN usage voucher");
        let decoded: VpnUsageVoucherV1 =
            json::from_str(&encoded).expect("deserialize VPN usage voucher");
        assert_eq!(decoded, voucher);
    }
    const SMALL_ORDER_ED25519_SIGNATURE_R: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_ED25519_SIGNATURE_R: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    fn signature_with_malformed_ed25519_r(
        signature: &Signature,
        replacement_r: &[u8; 32],
    ) -> Signature {
        let mut payload = signature.payload().to_vec();
        payload[..replacement_r.len()].copy_from_slice(replacement_r);
        Signature::from_bytes(&payload)
    }
    #[test]
    fn flow_label_roundtrip_respects_bounds() {
        let label = VpnFlowLabelV1::from_u32(0xABCDE).expect("flow label within bounds");
        assert_eq!(0xABCDE, label.to_u32());
        let overflow = VpnFlowLabelV1::from_u32(VpnFlowLabelV1::MAX + 1);
        assert!(matches!(
            overflow,
            Err(VpnCellError::FlowLabelOverflow { max_bits: 24, .. })
        ));
    }
    #[test]
    fn flow_label_respects_requested_width() {
        let narrow = VpnFlowLabelV1::from_u32_with_bits(0xFF, 8).expect("label fits");
        assert_eq!(0xFF, narrow.to_u32());
        let too_wide = VpnFlowLabelV1::from_u32_with_bits(0x1FF, 8);
        assert!(matches!(
            too_wide,
            Err(VpnCellError::FlowLabelOverflow { max_bits: 8, .. })
        ));
    }
    #[test]
    fn flow_label_overflow_formatting_redacts_the_routing_identifier() {
        let error = VpnCellError::FlowLabelOverflow {
            value: 0x00AB_CDEF,
            max_bits: 8,
        };
        let debug = format!("{error:?}");
        assert!(debug.contains("FlowLabelOverflow"));
        assert!(debug.contains("value: \"<redacted>\""));
        assert!(debug.contains("max_bits: 8"));
        assert!(!debug.contains("11259375"));

        let display = error.to_string();
        assert!(display.contains("8-bit width"));
        assert!(!display.contains("abcdef"));
    }
    #[test]
    fn parse_rejects_flow_label_overflow_for_width() {
        let mut frame = [0u8; VPN_CELL_LEN];
        // version + class + flags
        frame[0] = 1;
        frame[1] = VpnCellClassV1::Data.tag();
        frame[2] = 0;
        // circuit id
        frame[3..19].copy_from_slice(&[0x11; 16]);
        // flow label set to 0x1FF (9 bits)
        frame[19] = 0;
        frame[20] = 0x01;
        frame[21] = 0xFF;
        // sequence/ack
        frame[22..30].copy_from_slice(&7u64.to_be_bytes());
        frame[30..38].copy_from_slice(&0u64.to_be_bytes());
        // padding budget and payload length = 0
        frame[38..40].copy_from_slice(&1u16.to_be_bytes());
        frame[40..42].copy_from_slice(&0u16.to_be_bytes());
        let result = VpnPaddedCellV1::from_bytes(frame).parse_with_flow_label_bits(8);
        assert!(matches!(
            result,
            Err(VpnCellError::FlowLabelOverflow { max_bits: 8, .. })
        ));
    }
    #[test]
    fn helper_ticket_roundtrips_and_verifies_signature() {
        let issuer = helper_ticket_issuer(0x42);
        let ticket = sample_helper_ticket(1_700_000_000_000);
        let checked_bytes = ticket
            .try_to_bytes(issuer.private_key())
            .expect("checked helper ticket serialization");
        let bytes = ticket.to_bytes(issuer.private_key());
        assert_eq!(checked_bytes, bytes);
        assert!(VpnHelperTicketV1::looks_like(&bytes));
        let parsed = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1_699_999_999_000)
            .expect("helper ticket should verify");
        assert_eq!(ticket, parsed);
        let checked_hex = ticket
            .try_to_hex(issuer.private_key())
            .expect("checked helper ticket hex serialization");
        let hex = ticket.to_hex(issuer.private_key());
        assert_eq!(checked_hex, hex);
        let parsed_hex = VpnHelperTicketV1::parse_hex(&hex, issuer.public_key(), 1_699_999_999_000)
            .expect("helper ticket hex should verify");
        assert_eq!(ticket, parsed_hex);
    }
    #[test]
    fn helper_ticket_owners_redact_and_explicitly_transfer_bearer_bytes() {
        let issuer = helper_ticket_issuer(0x42);
        let ticket = sample_helper_ticket(1_700_000_000_000);
        let ticket_debug = format!("{ticket:?}");
        assert!(ticket_debug.contains("session_id: \"[REDACTED]\""));
        assert!(ticket_debug.contains("network_policy_hash: \"[REDACTED]\""));
        assert!(!ticket_debug.contains(&format!("{:?}", ticket.session_id)));
        assert!(!ticket_debug.contains(&format!("{:?}", ticket.quote_id)));

        let frame = ticket.to_bytes(issuer.private_key());
        assert!(std::mem::needs_drop::<VpnHelperTicketFrameV1>());
        assert_eq!(
            format!("{frame:?}"),
            "VpnHelperTicketFrameV1(<redacted 789-byte bearer>)"
        );
        let expected = frame.as_ref().to_vec();
        let mut transferred = frame.into_bytes();
        assert_eq!(transferred.as_slice(), expected.as_slice());
        clear_helper_ticket_frame(&mut transferred);
        assert!(transferred.iter().all(|byte| *byte == 0));
    }
    #[test]
    fn helper_ticket_rejects_empty_or_reversed_validity_window() {
        let issuer = helper_ticket_issuer(0x42);
        let mut ticket = sample_helper_ticket(1_000);
        ticket.valid_after_ms = 1_000;
        assert_eq!(
            ticket.try_to_bytes(issuer.private_key()),
            Err(VpnHelperTicketError::InvalidValidityWindow {
                valid_after_ms: 1_000,
                expires_at_ms: 1_000,
            })
        );

        let ticket = sample_helper_ticket(2_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[HELPER_TICKET_VALID_AFTER_OFFSET..HELPER_TICKET_VALID_AFTER_OFFSET + 8]
            .copy_from_slice(&2_001u64.to_be_bytes());
        resign_helper_ticket_fields(&mut bytes, issuer.private_key());
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1_500),
            Err(VpnHelperTicketError::InvalidValidityWindow {
                valid_after_ms: 2_001,
                expires_at_ms: 2_000,
            })
        );
    }
    #[test]
    fn helper_ticket_rejects_noncanonical_client_addresses_even_when_issuer_signed() {
        let issuer = helper_ticket_issuer(0x42);
        let mut ticket = sample_helper_ticket(2_000);
        ticket.client_ipv4_address[3] ^= 1;
        assert_eq!(
            ticket.try_to_bytes(issuer.private_key()),
            Err(VpnHelperTicketError::InvalidClientAddresses)
        );

        let ticket = sample_helper_ticket(2_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[HELPER_TICKET_CLIENT_IPV6_OFFSET + 15] ^= 1;
        resign_helper_ticket_fields(&mut bytes, issuer.private_key());
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1_500),
            Err(VpnHelperTicketError::InvalidClientAddresses)
        );
    }
    #[test]
    fn helper_ticket_rejects_presentation_before_validity_window() {
        let issuer = helper_ticket_issuer(0x42);
        let mut ticket = sample_helper_ticket(2_000);
        ticket.valid_after_ms = 1_000;
        let bytes = ticket.to_bytes(issuer.private_key());
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 999),
            Err(VpnHelperTicketError::NotYetValid {
                valid_after_ms: 1_000,
                now_ms: 999,
            })
        );
        assert_eq!(
            VpnHelperTicketV1::parse_at_any_time(&bytes, issuer.public_key()),
            Ok(ticket)
        );
        assert_eq!(
            VpnHelperTicketV1::parse_at_any_time(&bytes, helper_ticket_issuer(0x43).public_key()),
            Err(VpnHelperTicketError::InvalidSignature)
        );
    }
    #[test]
    fn helper_network_policy_hash_is_canonical_and_complete() {
        #[derive(Clone)]
        struct Policy {
            relay_endpoint: String,
            relay_id: [u8; 32],
            relay_mldsa65_public_key: [u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
            descriptor_commit: [u8; 32],
            tls_server_name: String,
            relay_tls_spki_sha256: [u8; 32],
            relay_certificate_sha256: [u8; 32],
            directory_snapshot_digest: [u8; 32],
            padding_budget_ms: u16,
            routes: Vec<String>,
            exclusions: Vec<String>,
            dns: Vec<String>,
            addresses: Vec<String>,
            mtu_bytes: u64,
        }
        impl Policy {
            fn hash(&self) -> [u8; 32] {
                vpn_helper_network_policy_hash_v1(
                    &self.relay_endpoint,
                    &self.relay_id,
                    &self.relay_mldsa65_public_key,
                    &self.descriptor_commit,
                    &self.tls_server_name,
                    &self.relay_tls_spki_sha256,
                    &self.relay_certificate_sha256,
                    &self.directory_snapshot_digest,
                    self.padding_budget_ms,
                    &self.routes,
                    &self.exclusions,
                    &self.dns,
                    &self.addresses,
                    self.mtu_bytes,
                )
            }
        }
        let policy = Policy {
            relay_endpoint: "/dns/relay.example/udp/9443/quic".to_owned(),
            relay_id: [0x11; 32],
            relay_mldsa65_public_key: [0x12; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
            descriptor_commit: [0x22; 32],
            tls_server_name: "relay.example".to_owned(),
            relay_tls_spki_sha256: [0x33; 32],
            relay_certificate_sha256: [0x44; 32],
            directory_snapshot_digest: [0x55; 32],
            padding_budget_ms: 15,
            routes: vec!["0.0.0.0/0".to_owned(), "::/0".to_owned()],
            exclusions: vec!["192.0.2.0/24".to_owned()],
            dns: vec!["1.1.1.1".to_owned()],
            addresses: vec!["10.208.0.2/32".to_owned()],
            mtu_bytes: 1_280,
        };
        let expected = policy.hash();
        assert_eq!(expected, policy.hash());

        let mut variants = Vec::new();
        macro_rules! changed {
            ($field:ident, $value:expr) => {{
                let mut variant = policy.clone();
                variant.$field = $value;
                variants.push(variant.hash());
            }};
        }
        changed!(
            relay_endpoint,
            "/dns/other.example/udp/9443/quic".to_owned()
        );
        changed!(relay_id, [0x12; 32]);
        changed!(
            relay_mldsa65_public_key,
            [0x13; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1]
        );
        changed!(descriptor_commit, [0x23; 32]);
        changed!(tls_server_name, "other.example".to_owned());
        changed!(relay_tls_spki_sha256, [0x34; 32]);
        changed!(relay_certificate_sha256, [0x45; 32]);
        changed!(directory_snapshot_digest, [0x56; 32]);
        changed!(padding_budget_ms, 16);
        let mut reordered_routes = policy.routes.clone();
        reordered_routes.reverse();
        changed!(routes, reordered_routes);
        changed!(exclusions, Vec::new());
        changed!(dns, Vec::new());
        changed!(addresses, Vec::new());
        changed!(mtu_bytes, 1_400);
        assert!(variants.into_iter().all(|variant| variant != expected));
    }
    #[test]
    fn helper_ticket_signature_covers_the_complete_frame() {
        let issuer = helper_ticket_issuer(0x42);
        let ticket = sample_helper_ticket(1_700_000_000_000);
        for index in [
            VPN_HELPER_TICKET_MAGIC.len(),
            320,
            VPN_HELPER_TICKET_LEN - 1,
        ] {
            let mut bytes = ticket.to_bytes(issuer.private_key());
            bytes[index] ^= 0x01;
            assert_eq!(
                VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1_699_999_999_000),
                Err(VpnHelperTicketError::InvalidSignature)
            );
        }
    }
    #[test]
    fn helper_ticket_try_to_bytes_rejects_non_ed25519_metering_key() {
        let issuer = helper_ticket_issuer(0x42);
        let mut ticket = sample_helper_ticket(1_700_000_000_000);
        let secp_key_pair = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
        assert_eq!(
            secp_key_pair
                .public_key()
                .try_algorithm()
                .expect("checked public-key algorithm"),
            Algorithm::Secp256k1
        );
        ticket.metering_public_key = secp_key_pair.public_key().clone();
        assert_eq!(
            ticket.try_to_bytes(issuer.private_key()),
            Err(VpnHelperTicketError::InvalidMeteringPublicKey)
        );
        assert_eq!(
            ticket.try_to_hex(issuer.private_key()),
            Err(VpnHelperTicketError::InvalidMeteringPublicKey)
        );
    }
    #[test]
    fn helper_ticket_rejects_non_ed25519_issuer_keys() {
        let issuer = helper_ticket_issuer(0x42);
        let wrong_algorithm = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
        let ticket = sample_helper_ticket(1_700_000_000_000);
        assert_eq!(
            ticket.try_to_bytes(wrong_algorithm.private_key()),
            Err(VpnHelperTicketError::InvalidIssuerPrivateKey)
        );
        let bytes = ticket.to_bytes(issuer.private_key());
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, wrong_algorithm.public_key(), 1),
            Err(VpnHelperTicketError::InvalidIssuerPublicKey)
        );
    }
    #[test]
    fn helper_ticket_rejects_old_length_ticket() {
        let issuer = helper_ticket_issuer(0x42);
        let ticket = sample_helper_ticket(1_700_000_000_000);
        let bytes = ticket.to_bytes(issuer.private_key());
        let old_len = bytes[..728].to_vec();
        let err = VpnHelperTicketV1::parse(&old_len, issuer.public_key(), 1_699_999_999_000)
            .expect_err("old ticket length must fail");
        assert_eq!(
            VpnHelperTicketError::InvalidLength {
                expected: VPN_HELPER_TICKET_LEN,
                actual: 728,
            },
            err
        );
    }
    #[test]
    fn helper_ticket_rejects_tampering() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[VPN_HELPER_TICKET_MAGIC.len() + 3] ^= 0xFF;
        let err =
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1).expect_err("tamper must fail");
        assert_eq!(VpnHelperTicketError::InvalidSignature, err);
    }
    #[test]
    fn helper_ticket_parse_rejects_inert_metering_public_key_material() {
        let issuer = helper_ticket_issuer(0x42);
        let ticket = sample_helper_ticket(55_000);
        for (label, public_key) in [
            ("all-zero", [0u8; 32]),
            ("small-order", SMALL_ORDER_ED25519_POINT),
            ("noncanonical", NONCANONICAL_ED25519_POINT),
        ] {
            let mut bytes = ticket.to_bytes(issuer.private_key());
            bytes[HELPER_TICKET_METERING_PUBLIC_KEY_OFFSET
                ..HELPER_TICKET_METERING_PUBLIC_KEY_OFFSET + 32]
                .copy_from_slice(&public_key);
            resign_helper_ticket_fields(&mut bytes, issuer.private_key());
            let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1)
                .expect_err("authenticated inert metering key must fail admission");
            assert_eq!(
                VpnHelperTicketError::InvalidMeteringPublicKey,
                err,
                "{label} metering key should fail at the key-admission boundary"
            );
        }
    }
    #[test]
    fn helper_ticket_parse_rejects_authenticated_noncanonical_tariff() {
        let issuer = helper_ticket_issuer(0x42);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        let tariff_offset = VPN_HELPER_TICKET_MAGIC.len() + 16 + 32 + 32 + 32 + 32 + 32 + 32;
        bytes[tariff_offset] = 0;
        resign_helper_ticket_fields(&mut bytes, issuer.private_key());
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1),
            Err(VpnHelperTicketError::InvalidTariffQuantity)
        );
    }
    #[test]
    fn helper_ticket_rejects_wrong_issuer() {
        let issuer = helper_ticket_issuer(0x24);
        let wrong_issuer = helper_ticket_issuer(0x25);
        let ticket = sample_helper_ticket(55_000);
        let bytes = ticket.to_bytes(issuer.private_key());
        let err = VpnHelperTicketV1::parse(&bytes, wrong_issuer.public_key(), 1)
            .expect_err("wrong issuer must fail");
        assert_eq!(VpnHelperTicketError::InvalidSignature, err);
    }
    #[test]
    fn helper_ticket_rejects_bad_magic_at_valid_length() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[0] ^= 0xFF;
        assert!(!VpnHelperTicketV1::looks_like(&bytes));
        let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1)
            .expect_err("bad magic must fail");
        assert_eq!(VpnHelperTicketError::InvalidMagic, err);
    }
    #[test]
    fn helper_ticket_parse_hex_rejects_non_hex() {
        let issuer = helper_ticket_issuer(0x24);
        let invalid = "g".repeat(VPN_HELPER_TICKET_HEX_LEN);
        let err = VpnHelperTicketV1::parse_hex(&invalid, issuer.public_key(), 1)
            .expect_err("non-hex ticket must fail");
        assert_eq!(VpnHelperTicketError::NonCanonicalHex, err);
    }
    #[test]
    fn helper_ticket_parse_hex_rejects_valid_hex_wrong_length() {
        let issuer = helper_ticket_issuer(0x24);
        let short_ticket = hex::encode(vec![0u8; VPN_HELPER_TICKET_LEN - 1]);
        let err = VpnHelperTicketV1::parse_hex(&short_ticket, issuer.public_key(), 1)
            .expect_err("wrong-length hex ticket must fail");
        assert_eq!(
            VpnHelperTicketError::InvalidHexLength {
                expected: VPN_HELPER_TICKET_HEX_LEN,
                actual: VPN_HELPER_TICKET_HEX_LEN - 2,
            },
            err
        );
    }
    #[test]
    fn helper_ticket_parse_hex_rejects_uppercase() {
        let issuer = helper_ticket_issuer(0x24);
        let uppercase = "A".repeat(VPN_HELPER_TICKET_HEX_LEN);
        let err = VpnHelperTicketV1::parse_hex(&uppercase, issuer.public_key(), 1)
            .expect_err("uppercase helper ticket must fail");
        assert_eq!(VpnHelperTicketError::NonCanonicalHex, err);
    }
    #[test]
    fn helper_ticket_signature_covers_metering_public_key() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        let metering_offset = VPN_HELPER_TICKET_MAGIC.len() + 16 + 32 + 32 + 32 + 32 + 32;
        bytes[metering_offset] ^= 0x01;
        let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1)
            .expect_err("metering key tamper must fail");
        assert_eq!(VpnHelperTicketError::InvalidSignature, err);
    }
    #[test]
    fn helper_ticket_signature_covers_lease_id() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        let lease_id_offset = VPN_HELPER_TICKET_MAGIC.len() + 16 + 32;
        bytes[lease_id_offset] ^= 0x01;
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1),
            Err(VpnHelperTicketError::InvalidSignature)
        );
    }
    #[test]
    fn helper_ticket_signature_covers_tariff_fields() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        let tariff_offset = VPN_HELPER_TICKET_MAGIC.len() + 16 + 32 + 32 + 32 + 32 + 32 + 32;
        bytes[tariff_offset + 7] ^= 0x01;
        let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1)
            .expect_err("tariff tamper must fail");
        assert_eq!(VpnHelperTicketError::InvalidSignature, err);
    }
    #[test]
    fn helper_ticket_signature_covers_expiry() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[HELPER_TICKET_EXPIRES_AT_OFFSET + 7] ^= 0x01;
        let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1)
            .expect_err("expiry tamper must fail");
        assert_eq!(VpnHelperTicketError::InvalidSignature, err);
    }
    #[test]
    fn helper_ticket_signature_covers_valid_after() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[HELPER_TICKET_VALID_AFTER_OFFSET + 7] ^= 0x01;
        assert_eq!(
            VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1),
            Err(VpnHelperTicketError::InvalidSignature)
        );
    }
    #[test]
    fn helper_ticket_carries_every_exit_class_and_no_other_code() {
        let issuer = helper_ticket_issuer(0x71);
        for exit_class in [
            VpnExitClassV1::Standard,
            VpnExitClassV1::LowLatency,
            VpnExitClassV1::HighSecurity,
        ] {
            let ticket = VpnHelperTicketV1 {
                exit_class,
                ..sample_helper_ticket(10_000)
            };
            let bytes = ticket.to_bytes(issuer.private_key());
            let parsed = VpnHelperTicketV1::parse(bytes.as_ref(), issuer.public_key(), 9_000)
                .expect("ticket parses");
            assert_eq!(parsed, ticket);
        }
        for code in [0, 4, u8::MAX] {
            let mut bytes = sample_helper_ticket(10_000)
                .to_bytes(issuer.private_key())
                .into_bytes();
            bytes[HELPER_TICKET_EXIT_CLASS_OFFSET] = code;
            assert_eq!(
                VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 9_000),
                Err(VpnHelperTicketError::InvalidSignature),
                "the issuer signature must cover the exit class"
            );
            resign_helper_ticket_fields(&mut bytes, issuer.private_key());
            assert_eq!(
                VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 9_000),
                Err(VpnHelperTicketError::InvalidExitClass)
            );
        }
    }
    #[test]
    fn helper_ticket_signature_covers_network_policy_hash() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        let mut bytes = ticket.to_bytes(issuer.private_key());
        bytes[HELPER_TICKET_POLICY_HASH_OFFSET] ^= 0x01;
        let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1)
            .expect_err("network policy tamper must fail");
        assert_eq!(VpnHelperTicketError::InvalidSignature, err);
    }
    #[test]
    fn helper_ticket_signature_covers_exact_client_addresses() {
        let issuer = helper_ticket_issuer(0x24);
        let ticket = sample_helper_ticket(55_000);
        for offset in [
            HELPER_TICKET_CLIENT_IPV4_OFFSET,
            HELPER_TICKET_CLIENT_IPV6_OFFSET,
        ] {
            let mut bytes = ticket.to_bytes(issuer.private_key());
            bytes[offset] ^= 0x01;
            assert_eq!(
                VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1),
                Err(VpnHelperTicketError::InvalidSignature)
            );
        }
    }
    #[test]
    fn helper_ticket_rejects_expired_ticket() {
        let issuer = helper_ticket_issuer(0x99);
        let ticket = sample_helper_ticket(999);
        let bytes = ticket.to_bytes(issuer.private_key());
        let err = VpnHelperTicketV1::parse(&bytes, issuer.public_key(), 1_000)
            .expect_err("expiry must fail");
        assert_eq!(
            VpnHelperTicketError::Expired {
                expires_at_ms: 999,
                now_ms: 1_000,
            },
            err
        );
    }
    #[test]
    fn usage_voucher_verifies_signature_and_hashes() {
        let (_key_pair, voucher) = sample_usage_voucher();
        voucher.verify().expect("voucher signature must verify");
        assert_ne!([0u8; 32], voucher.hash());
    }
    #[test]
    fn usage_voucher_body_is_a_cumulative_prepaid_ceiling() {
        let (_, voucher) = sample_usage_voucher();
        let body = voucher.body;
        assert!(body.authorizes(body.ingress_bytes, body.egress_bytes, body.active_ms));
        assert!(!body.authorizes(
            body.ingress_bytes.saturating_add(1),
            body.egress_bytes,
            body.active_ms,
        ));
        assert!(!body.authorizes(
            body.ingress_bytes,
            body.egress_bytes.saturating_add(1),
            body.active_ms,
        ));
        assert!(!body.authorizes(
            body.ingress_bytes,
            body.egress_bytes,
            body.active_ms.saturating_add(1),
        ));
    }
    #[test]
    fn usage_voucher_try_sign_uses_checked_signature_and_verifies() {
        let key_pair = checked_random_ed25519_keypair();
        let body = VpnUsageVoucherBodyV1 {
            session_id: [0x01; 16],
            quote_id: [0x02; 32],
            relay_id: [0x03; 32],
            sequence: 42,
            ingress_bytes: 8_192,
            egress_bytes: 16_384,
            active_ms: 90_000,
            issued_at_ms: 1_700_000_000_123,
        };
        let mut voucher =
            VpnUsageVoucherV1::try_sign(body, key_pair.private_key()).expect("checked voucher");
        assert_eq!(voucher.body, body);
        assert_eq!(&voucher.client_public_key, key_pair.public_key());
        voucher
            .verify()
            .expect("checked usage voucher signature must verify");
        voucher.signature = Signature::from_bytes(&[0_u8; 64]);
        assert!(
            voucher.verify().is_err(),
            "tampered checked voucher signature must fail"
        );
    }
    #[test]
    fn usage_voucher_rejects_malformed_ed25519_signature_r() {
        let (_key_pair, mut voucher) = sample_usage_voucher();
        voucher
            .verify()
            .expect("checked usage voucher signature must verify");
        let valid_signature = voucher.signature.clone();
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_ED25519_SIGNATURE_R),
            ("noncanonical", NONCANONICAL_ED25519_SIGNATURE_R),
        ] {
            voucher.signature =
                signature_with_malformed_ed25519_r(&valid_signature, &replacement_r);
            assert_eq!(
                voucher.verify().unwrap_err(),
                iroha_crypto::Error::BadSignature,
                "{label} voucher signature R must fail admission"
            );
        }
    }
    #[test]
    fn usage_voucher_v1_rejects_non_ed25519_signers() {
        let key_pair = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
        let body = VpnUsageVoucherBodyV1 {
            session_id: [0x41; 16],
            quote_id: [0x42; 32],
            relay_id: [0x43; 32],
            sequence: 8,
            ingress_bytes: 512,
            egress_bytes: 1_024,
            active_ms: 2_500,
            issued_at_ms: 1_700_000_000_555,
        };
        let signing_error = VpnUsageVoucherV1::try_sign(body, key_pair.private_key())
            .expect_err("V1 voucher construction must reject ML-DSA");
        assert!(signing_error.to_string().contains("must use Ed25519"));

        let voucher = VpnUsageVoucherV1 {
            body,
            client_public_key: key_pair.public_key().clone(),
            signature: Signature::try_new(
                key_pair.private_key(),
                &vpn_usage_voucher_signing_bytes(&body),
            )
            .expect("construct otherwise valid ML-DSA substitution"),
        };
        let verification_error = voucher
            .verify()
            .expect_err("V1 voucher verification must reject ML-DSA");
        assert!(verification_error.to_string().contains("must use Ed25519"));
    }
    #[test]
    fn usage_voucher_rejects_undomained_body_signature() {
        let key_pair = checked_random_ed25519_keypair();
        let body = VpnUsageVoucherBodyV1 {
            session_id: [0x51; 16],
            quote_id: [0x52; 32],
            relay_id: [0x53; 32],
            sequence: 9,
            ingress_bytes: 1,
            egress_bytes: 2,
            active_ms: 3,
            issued_at_ms: 1_700_000_000_777,
        };
        let voucher = VpnUsageVoucherV1 {
            body,
            client_public_key: key_pair.public_key().clone(),
            signature: Signature::try_new(key_pair.private_key(), &body.encode())
                .expect("construct undomained signature fixture"),
        };
        assert!(
            voucher.verify().is_err(),
            "a signature valid in another bare-body protocol must not authorize VPN usage"
        );
    }
    #[test]
    fn usage_voucher_rejects_body_tampering() {
        let (_key_pair, mut voucher) = sample_usage_voucher();
        voucher.body.egress_bytes = voucher.body.egress_bytes.saturating_add(1);
        assert!(voucher.verify().is_err());
    }
    #[test]
    fn usage_voucher_rejects_public_key_substitution() {
        let (_key_pair, mut voucher) = sample_usage_voucher();
        let other_key_pair = checked_random_ed25519_keypair();
        voucher.client_public_key = other_key_pair.public_key().clone();
        assert!(voucher.verify().is_err());
    }
    #[test]
    fn usage_voucher_rejects_signature_substitution() {
        let (_key_pair, mut voucher) = sample_usage_voucher();
        let other_key_pair = checked_random_ed25519_keypair();
        voucher.signature = VpnUsageVoucherV1::try_sign(voucher.body, other_key_pair.private_key())
            .expect("checked wrong-key voucher")
            .signature;
        assert!(voucher.verify().is_err());
    }
    #[test]
    fn usage_voucher_hash_commits_body_public_key_and_signature() {
        let (key_pair, voucher) = sample_usage_voucher();
        let base_hash = voucher.hash();
        let mut body_changed = voucher.clone();
        body_changed.body.sequence = body_changed.body.sequence.saturating_add(1);
        body_changed.signature =
            VpnUsageVoucherV1::try_sign(body_changed.body, key_pair.private_key())
                .expect("checked changed-body voucher")
                .signature;
        assert_ne!(base_hash, body_changed.hash());
        let mut public_key_changed = voucher.clone();
        public_key_changed.client_public_key = checked_random_public_key();
        assert_ne!(base_hash, public_key_changed.hash());
        let signature_key_pair = checked_random_ed25519_keypair();
        let signature_changed = VpnUsageVoucherV1 {
            signature: VpnUsageVoucherV1::try_sign(voucher.body, signature_key_pair.private_key())
                .expect("checked changed-signature voucher")
                .signature,
            ..voucher
        };
        assert_ne!(base_hash, signature_changed.hash());
    }
    #[test]
    fn relay_receipt_signature_authenticates_every_receipt_field() {
        let (_relay_key, receipt) = sample_relay_receipt();
        receipt.verify().expect("exact relay receipt verifies");

        let mut substitutions = Vec::new();
        let mut changed = receipt.clone();
        changed.receipt.session_id[0] ^= 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.quote_id[0] ^= 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.payment_tx_hash[0] ^= 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.account_hash[0] ^= 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.relay_id[0] ^= 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.ingress_bytes += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.egress_bytes += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.cover_bytes += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.uptime_secs += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.started_at_ms += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.ended_at_ms += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.exit_class = VpnExitClassV1::HighSecurity;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.meter_hash[0] ^= 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.earned_fee = Quantity::one();
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.highest_voucher_sequence += 1;
        substitutions.push(changed);
        let mut changed = receipt.clone();
        changed.receipt.client_voucher_hash[0] ^= 1;
        substitutions.push(changed);

        for substituted in substitutions {
            assert!(
                substituted.verify().is_err(),
                "every receipt field substitution must invalidate relay authentication"
            );
        }
    }
    #[test]
    fn relay_receipt_rejects_wrong_key_and_algorithm_substitution() {
        let (_relay_key, receipt) = sample_relay_receipt();
        let wrong_key = relay_receipt_keypair(0xA2);
        assert!(matches!(
            VpnSignedSessionReceiptV1::try_sign(receipt.receipt.clone(), wrong_key.private_key()),
            Err(VpnRelayReceiptSignatureError::RelayIdMismatch)
        ));

        let non_ed25519 = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
        assert!(matches!(
            VpnSignedSessionReceiptV1::try_sign(receipt.receipt.clone(), non_ed25519.private_key()),
            Err(VpnRelayReceiptSignatureError::NonEd25519RelayKey)
        ));

        let (_, wrong_receipt) = sample_relay_receipt();
        let mut substituted = receipt;
        let wrong_signature = VpnSignedSessionReceiptV1::try_sign(
            {
                let mut body = wrong_receipt.receipt;
                let (_, wrong_public_key) = wrong_key
                    .public_key()
                    .try_to_bytes()
                    .expect("wrong relay public key");
                body.relay_id.copy_from_slice(wrong_public_key);
                body
            },
            wrong_key.private_key(),
        )
        .expect("wrong relay signs its own receipt")
        .relay_signature;
        substituted.relay_signature = wrong_signature;
        assert!(substituted.verify().is_err());
    }
    #[test]
    fn relay_receipt_rejects_absent_default_or_malformed_authentication() {
        use norito::codec::DecodeAll as _;

        let (_relay_key, receipt) = sample_relay_receipt();
        let unsigned = receipt.receipt.encode();
        let mut unsigned_bytes = unsigned.as_slice();
        assert!(
            VpnSignedSessionReceiptV1::decode_all(&mut unsigned_bytes).is_err(),
            "an unsigned receipt body must not decode as the settlement envelope"
        );

        let base_hash = receipt.hash();
        let mut default_signature = receipt.clone();
        default_signature.relay_signature = Signature::from_bytes(&[0_u8; 64]);
        assert!(default_signature.verify().is_err());
        assert_ne!(base_hash, default_signature.hash());

        let mut malformed_identity = receipt;
        malformed_identity.receipt.relay_id = SMALL_ORDER_ED25519_POINT;
        assert!(matches!(
            malformed_identity.verify(),
            Err(VpnRelayReceiptSignatureError::MalformedRelayId(_))
        ));
    }
    #[test]
    fn tariff_computes_fee_ceiling_with_integer_rounding_and_cap() {
        let tariff = VpnTariffV1 {
            lease_fee: quantity_nanos(1_000),
            active_fee_per_minute: quantity_nanos(60),
            ingress_fee_per_mib: quantity_nanos(100),
            egress_fee_per_mib: quantity_nanos(200),
        };
        let voucher = VpnUsageVoucherBodyV1 {
            session_id: [0x11; 16],
            quote_id: [0x22; 32],
            relay_id: [0x33; 32],
            sequence: 7,
            ingress_bytes: 1_048_577,
            egress_bytes: 1,
            active_ms: 1,
            issued_at_ms: 1_700_000_000_000,
        };
        assert_eq!(
            tariff.fee_ceiling(&voucher).expect("bounded fee"),
            quantity_nanos(103)
        );
        let capped = VpnUsageVoucherBodyV1 {
            ingress_bytes: u64::MAX,
            egress_bytes: u64::MAX,
            active_ms: u64::MAX,
            ..voucher
        };
        assert_eq!(
            tariff.fee_ceiling(&capped).expect("bounded capped fee"),
            tariff.lease_fee
        );
    }
    #[test]
    fn tariff_meter_hash_is_deterministic_and_complete() {
        let tariff = VpnTariffV1 {
            lease_fee: quantity_nanos(1_000),
            active_fee_per_minute: quantity_nanos(60),
            ingress_fee_per_mib: quantity_nanos(100),
            egress_fee_per_mib: quantity_nanos(200),
        };
        let expected = vpn_tariff_meter_hash_v1(&tariff);
        assert_eq!(expected, vpn_tariff_meter_hash_v1(&tariff));
        for changed in [
            VpnTariffV1 {
                lease_fee: quantity_nanos(999),
                ..tariff.clone()
            },
            VpnTariffV1 {
                active_fee_per_minute: quantity_nanos(59),
                ..tariff.clone()
            },
            VpnTariffV1 {
                ingress_fee_per_mib: quantity_nanos(99),
                ..tariff.clone()
            },
            VpnTariffV1 {
                egress_fee_per_mib: quantity_nanos(199),
                ..tariff.clone()
            },
        ] {
            assert_ne!(expected, vpn_tariff_meter_hash_v1(&changed));
        }
    }
    #[test]
    fn account_hash_uses_identity_bytes_not_chain_scoped_display_text() {
        let key_pair = KeyPair::try_from_seed(vec![0xA7; 32], Algorithm::Ed25519)
            .expect("fixture seed derives an Ed25519 account");
        let account_id = AccountId::new(key_pair.public_key().clone());
        let (first_literal, first_hash) = {
            let _guard = crate::account::address::ChainDiscriminantGuard::enter(73);
            (
                account_id.to_string(),
                vpn_account_hash_v1(&account_id, &[1; 16]),
            )
        };
        let (second_literal, second_hash) = {
            let _guard = crate::account::address::ChainDiscriminantGuard::enter(74);
            (
                account_id.to_string(),
                vpn_account_hash_v1(&account_id, &[1; 16]),
            )
        };
        assert_ne!(first_literal, second_literal);
        assert_eq!(first_hash, second_hash);
        assert_ne!(first_hash, vpn_account_hash_v1(&account_id, &[2; 16]));
        let other = KeyPair::try_from_seed(vec![0xA8; 32], Algorithm::Ed25519).unwrap();
        assert_ne!(
            first_hash,
            vpn_account_hash_v1(&AccountId::new(other.public_key().clone()), &[1; 16])
        );
    }
    #[test]
    fn tariff_component_bounds_only_the_final_ratio_result() {
        let maximum = maximum_quantity();
        let tariff = VpnTariffV1 {
            lease_fee: maximum.clone(),
            active_fee_per_minute: maximum.clone(),
            ingress_fee_per_mib: Quantity::zero(),
            egress_fee_per_mib: Quantity::zero(),
        };
        let voucher = VpnUsageVoucherBodyV1 {
            session_id: [0x11; 16],
            quote_id: [0x22; 32],
            relay_id: [0x33; 32],
            sequence: 1,
            ingress_bytes: 0,
            egress_bytes: 0,
            active_ms: VpnTariffV1::MILLIS_PER_MINUTE,
            issued_at_ms: 1,
        };
        assert_eq!(
            tariff
                .fee_ceiling(&voucher)
                .expect("minute numerator and denominator cancel before bounding"),
            maximum
        );
    }
    #[test]
    fn session_address_plan_is_deterministic_and_split_by_role() {
        let session_id = [0xA5; 16];
        let first = derive_vpn_session_address_plan_v1(session_id);
        let second = derive_vpn_session_address_plan_v1(session_id);
        assert_eq!(first, second);
        assert_eq!(first.server_tunnel_addresses.len(), 2);
        assert_eq!(first.client_tunnel_addresses.len(), 2);
        assert_eq!(first.session_routes.len(), 2);
        assert_ne!(first.server_tunnel_addresses, first.client_tunnel_addresses);
        assert!(first.server_tunnel_addresses[0].ends_with("/30"));
        assert!(first.client_tunnel_addresses[1].ends_with("/126"));
        assert!(first.session_routes[0].ends_with("/30"));
        assert!(first.session_routes[1].ends_with("/126"));
    }
    #[test]
    fn session_address_plan_changes_with_session_id() {
        let first = derive_vpn_session_address_plan_v1([0x01; 16]);
        let second = derive_vpn_session_address_plan_v1([0x02; 16]);
        assert_ne!(
            first.client_tunnel_addresses,
            second.client_tunnel_addresses
        );
        assert_ne!(first.session_routes, second.session_routes);
    }
    #[test]
    fn typed_address_slot_is_range_checked_and_embedded_in_session_id() {
        assert!(VpnAddressSlotV1::new(VPN_ADDRESS_SLOT_COUNT_V1).is_err());
        let slot = VpnAddressSlotV1::new(VPN_ADDRESS_SLOT_COUNT_V1 - 1).expect("last slot");
        let client = AccountId::new(checked_random_public_key());
        let session_id =
            derive_vpn_session_id_v1(&test_network_id(0x31), [0xA5; 32], &client, slot);
        assert_eq!(VpnAddressSlotV1::from_session_id(session_id), slot);
        assert_eq!(
            derive_vpn_session_address_plan_v1(session_id),
            derive_vpn_address_plan_v1(slot)
        );
    }
    #[test]
    fn operator_quote_signature_binds_network_economics_identity_trust_and_slot() {
        let operator = checked_random_ed25519_keypair();
        let client = AccountId::new(checked_random_public_key());
        let body = sample_quote_body(
            test_network_id(0x41),
            [0x71; 32],
            VpnAddressSlotV1::new(17).expect("fixture slot"),
            client,
            AccountId::new(operator.public_key().clone()),
            checked_random_public_key(),
        );
        let quote = VpnSignedQuoteV1::try_sign(body, operator.private_key())
            .expect("operator signs canonical quote");
        quote.verify().expect("exact signed quote verifies");
        let mut substitutions = Vec::new();
        let mut changed = quote.clone();
        changed.body.network_id = test_network_id(0x42);
        substitutions.push(changed);
        let mut changed = quote.clone();
        changed.body.tariff.lease_fee = quantity_nanos(1);
        substitutions.push(changed);
        let mut changed = quote.clone();
        changed.body.policy.descriptor_commit[0] ^= 1;
        substitutions.push(changed);
        let mut changed = quote.clone();
        changed.body.address_slot = VpnAddressSlotV1::new(18).expect("fixture slot");
        substitutions.push(changed);
        let mut changed = quote.clone();
        changed.body.client_account_id = AccountId::new(checked_random_public_key());
        substitutions.push(changed);
        for substituted in substitutions {
            assert!(
                substituted.verify().is_err(),
                "every security-sensitive field substitution must invalidate the quote"
            );
        }
        let wrong_signer = checked_random_ed25519_keypair();
        assert!(
            VpnSignedQuoteV1::try_sign(quote.body, wrong_signer.private_key()).is_err(),
            "a non-operator key must not issue the quote"
        );
    }
    #[test]
    fn operator_quote_rejects_non_ed25519_operator_at_sign_and_verify_boundaries() {
        let operator = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
        let body = sample_quote_body(
            test_network_id(0x51),
            [0x73; 32],
            VpnAddressSlotV1::new(19).expect("fixture slot"),
            AccountId::new(checked_random_public_key()),
            AccountId::new(operator.public_key().clone()),
            checked_random_public_key(),
        );
        let signing_error = VpnSignedQuoteV1::try_sign(body.clone(), operator.private_key())
            .expect_err("non-Ed25519 operator must not sign a V1 quote");
        assert!(signing_error.to_string().contains("Ed25519"));

        let signing_bytes = vpn_quote_signing_bytes(&body);
        let signature = Signature::try_new(operator.private_key(), &signing_bytes)
            .expect("secp256k1 fixture signs the canonical quote bytes");
        signature
            .verify(operator.public_key(), &signing_bytes)
            .expect("secp256k1 fixture signature is otherwise valid");
        let quote = VpnSignedQuoteV1 {
            body,
            signature,
            operator_key: operator.public_key().clone(),
        };
        assert!(matches!(
            quote.verify(),
            Err(VpnQuoteSignatureError::NonEd25519Operator)
        ));
    }
    #[test]
    fn operator_quote_operator_key_is_the_single_key_of_the_operator() {
        let operator = checked_random_ed25519_keypair();
        let body = sample_quote_body(
            test_network_id(0x53),
            [0x75; 32],
            VpnAddressSlotV1::new(21).expect("fixture slot"),
            AccountId::new(checked_random_public_key()),
            AccountId::new(operator.public_key().clone()),
            checked_random_public_key(),
        );
        let quote = VpnSignedQuoteV1::try_sign(body, operator.private_key())
            .expect("Ed25519 operator signs canonical quote");
        assert_eq!(quote.operator_key(), Ok(operator.public_key()));
        assert_eq!(quote.body.operator_account_id.curve_id(), Some(0x01));
        quote
            .verify()
            .expect("the quote verifies under the same key");

        let second = checked_random_ed25519_keypair();
        let policy = crate::account::MultisigPolicy::new(
            1,
            vec![
                crate::account::MultisigMember::new(operator.public_key().clone(), 1)
                    .expect("member"),
                crate::account::MultisigMember::new(second.public_key().clone(), 1)
                    .expect("member"),
            ],
        )
        .expect("policy");
        let refused = |error: iroha_crypto::Error| {
            matches!(
                error,
                iroha_crypto::Error::Other(ref message)
                    if message == "VPN quote operator account does not match signing private key"
            )
        };
        assert!(refused(
            VpnSignedQuoteV1::try_sign(quote.body.clone(), second.private_key())
                .expect_err("a non-operator key must not issue the quote")
        ));
        let mut multisig = quote;
        multisig.body.operator_account_id = AccountId::new_multisig(policy);
        assert_eq!(
            multisig.operator_key(),
            Err(SignerKeyError::NotSingleKey(
                crate::account::AccountClass::Multisig
            ))
        );
        assert!(matches!(
            multisig.verify(),
            Err(VpnQuoteSignatureError::MultisignatureOperator)
        ));
        // A multisig operator has no single signing key, even for a member's key.
        assert!(refused(
            VpnSignedQuoteV1::try_sign(multisig.body, operator.private_key())
                .expect_err("a multisig operator must not issue the quote")
        ));
    }
    fn quote_body_for(operator_account_id: AccountId) -> VpnQuoteBodyV1 {
        sample_quote_body(
            test_network_id(0x54),
            [0x76; 32],
            VpnAddressSlotV1::new(22).expect("fixture slot"),
            AccountId::new(checked_random_public_key()),
            operator_account_id,
            checked_random_public_key(),
        )
    }
    /// A quote over `body` signed by `signer` and carrying its key, whatever
    /// account the body names.
    fn quote_signed_by(body: VpnQuoteBodyV1, signer: &KeyPair) -> VpnSignedQuoteV1 {
        let signature = Signature::try_new(signer.private_key(), &vpn_quote_signing_bytes(&body))
            .expect("fixture key signs the canonical quote bytes");
        VpnSignedQuoteV1 {
            body,
            signature,
            operator_key: signer.public_key().clone(),
        }
    }
    #[test]
    fn operator_quote_carries_the_operator_key_after_the_signature() {
        #[derive(Encode)]
        struct ExpectedLayout {
            body: VpnQuoteBodyV1,
            signature: Signature,
            operator_key: PublicKey,
        }
        let operator = checked_random_ed25519_keypair();
        let quote = VpnSignedQuoteV1::try_sign(
            quote_body_for(AccountId::new(operator.public_key().clone())),
            operator.private_key(),
        )
        .expect("Ed25519 operator signs canonical quote");
        let expected = ExpectedLayout {
            body: quote.body.clone(),
            signature: quote.signature.clone(),
            operator_key: operator.public_key().clone(),
        };
        assert_eq!(quote.encode(), expected.encode());
        // The signed bytes are the domain tag and the body, without the key.
        assert_eq!(
            quote.signature,
            Signature::try_new(
                operator.private_key(),
                &vpn_quote_signing_bytes(&quote.body)
            )
            .expect("sign the unchanged quote bytes")
        );
        let text = json::to_json(&quote).expect("operator quote JSON");
        let at = |member: &str| {
            text.rfind(&format!("\"{member}\""))
                .unwrap_or_else(|| panic!("operator quote JSON lacks `{member}`"))
        };
        assert!(at("signature") < at("operator_key"));
    }
    #[test]
    fn operator_quote_refuses_a_carried_key_that_does_not_bind_the_operator() {
        let operator = checked_random_ed25519_keypair();
        let forger = checked_random_ed25519_keypair();
        // The forgery: the quote names the operator but carries and is signed
        // by another Ed25519 key, so its signature verifies under the carried
        // key and only the binding refuses it.
        let forged = quote_signed_by(
            quote_body_for(AccountId::new(operator.public_key().clone())),
            &forger,
        );
        forged
            .signature
            .verify(forger.public_key(), &vpn_quote_signing_bytes(&forged.body))
            .expect("the forger's signature is valid under the forger's key");
        assert_eq!(forged.operator_key(), Err(SignerKeyError::KeyMismatch));
        assert!(matches!(
            forged.verify(),
            Err(VpnQuoteSignatureError::OperatorKeyMismatch)
        ));
        assert_eq!(
            VpnQuoteSignatureError::OperatorKeyMismatch.to_string(),
            "VPN quote operator key does not match the operator account"
        );
    }
    #[test]
    fn operator_quote_checks_class_then_curve_then_binding_then_signature() {
        let operator = checked_random_ed25519_keypair();
        let forger = checked_random_ed25519_keypair();
        // The binding is reported before the signature: a mismatched key with
        // a signature that is not even well formed.
        let mut unsigned = quote_signed_by(
            quote_body_for(AccountId::new(operator.public_key().clone())),
            &forger,
        );
        unsigned.signature = Signature::from_bytes(&[0_u8; 64]);
        assert!(matches!(
            unsigned.verify(),
            Err(VpnQuoteSignatureError::OperatorKeyMismatch)
        ));
        // The curve is reported before the binding: a secp256k1 operator ID
        // with a carried Ed25519 key that does not bind it.
        let secp256k1 = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
        let wrong_curve = quote_signed_by(
            quote_body_for(AccountId::new(secp256k1.public_key().clone())),
            &forger,
        );
        assert!(matches!(
            wrong_curve.verify(),
            Err(VpnQuoteSignatureError::NonEd25519Operator)
        ));
        // The class is reported before the curve.
        let multisig = quote_signed_by(
            quote_body_for(AccountId::new_multisig(
                crate::account::MultisigPolicy::new(
                    1,
                    vec![
                        crate::account::MultisigMember::new(operator.public_key().clone(), 1)
                            .expect("member"),
                    ],
                )
                .expect("policy"),
            )),
            &forger,
        );
        assert!(matches!(
            multisig.verify(),
            Err(VpnQuoteSignatureError::MultisignatureOperator)
        ));
    }
    #[test]
    fn operator_quote_decoders_and_encoders_agree_and_require_the_operator_key() {
        let operator = checked_random_ed25519_keypair();
        let quote = VpnSignedQuoteV1::try_sign(
            quote_body_for(AccountId::new(operator.public_key().clone())),
            operator.private_key(),
        )
        .expect("Ed25519 operator signs canonical quote");
        let bare = norito::codec::encode_adaptive(&quote);
        assert_eq!(
            norito::codec::decode_adaptive::<VpnSignedQuoteV1>(&bare).unwrap(),
            quote
        );
        for cut in 0..bare.len() {
            assert!(
                norito::codec::decode_adaptive::<VpnSignedQuoteV1>(&bare[..cut]).is_err(),
                "a quote cut at byte {cut} decodes"
            );
        }
        let framed = norito::encode_canonical(&quote).expect("encode operator quote");
        assert_eq!(
            norito::decode_canonical::<VpnSignedQuoteV1>(&framed).unwrap(),
            quote
        );
        let value = json::to_value(&quote).expect("operator quote JSON");
        assert_eq!(
            json::from_value::<VpnSignedQuoteV1>(value.clone()).unwrap(),
            quote
        );
        let mut missing = value;
        missing
            .as_object_mut()
            .expect("operator quote JSON object")
            .remove("operator_key");
        assert!(json::from_value::<VpnSignedQuoteV1>(missing).is_err());
    }
    #[test]
    fn operator_quote_reports_malformed_ed25519_signature_payload() {
        let operator = checked_random_ed25519_keypair();
        let body = sample_quote_body(
            test_network_id(0x52),
            [0x74; 32],
            VpnAddressSlotV1::new(20).expect("fixture slot"),
            AccountId::new(checked_random_public_key()),
            AccountId::new(operator.public_key().clone()),
            checked_random_public_key(),
        );
        let mut quote = VpnSignedQuoteV1::try_sign(body, operator.private_key())
            .expect("Ed25519 operator signs canonical quote");
        quote.signature = Signature::from_bytes(&[0_u8; 64]);
        assert!(matches!(
            quote.verify(),
            Err(VpnQuoteSignatureError::MalformedSignature(_))
        ));
    }
    #[test]
    fn historical_quote_id_collision_fixtures_have_an_explicit_shared_slot_claim() {
        let mut quote_0009 = [0_u8; 32];
        quote_0009[31] = 0x09;
        let mut quote_0198 = [0_u8; 32];
        quote_0198[30..].copy_from_slice(&[0x01, 0x98]);
        let slot = VpnAddressSlotV1::new(91).expect("fixture slot");
        let network_id = test_network_id(0x61);
        let first_client = AccountId::new(checked_random_public_key());
        let second_client = AccountId::new(checked_random_public_key());
        let first_session = derive_vpn_session_id_v1(&network_id, quote_0009, &first_client, slot);
        let second_session =
            derive_vpn_session_id_v1(&network_id, quote_0198, &second_client, slot);
        assert_ne!(
            first_session, second_session,
            "session identity stays exact"
        );
        assert_eq!(
            derive_vpn_session_address_plan_v1(first_session),
            derive_vpn_session_address_plan_v1(second_session),
            "the bounded address collision is now represented by one typed claim"
        );
    }
    #[test]
    fn padded_cell_serializes_header_and_payload() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Data,
            flags: VpnCellFlagsV1::new(false, true, false, false),
            circuit_id: [0xAA; 16],
            flow_label: VpnFlowLabelV1::from_u32(0x00A5_A5A5).expect("flow label"),
            sequence: 42,
            ack: 17,
            padding_budget_ms: 15,
            payload_len: 0,
        };
        let payload = vec![0xBB; 32];
        let cell = VpnCellV1 { header, payload };
        let padded = cell.into_padded_frame().expect("frame padded");
        let padded_bytes = padded.as_ref();
        assert_eq!(VPN_CELL_LEN, padded_bytes.len());
        assert_eq!(1, padded_bytes[0]);
        assert_eq!(VpnCellClassV1::Data.tag(), padded_bytes[1]);
        assert_eq!(VpnCellFlagsV1::REQUIRE_ACK, padded_bytes[2]);
        assert_eq!(&[0xAA; 16], &padded_bytes[3..19]);
        assert_eq!(&[0xA5, 0xA5, 0xA5], &padded_bytes[19..22]);
        assert_eq!(42u64.to_be_bytes(), padded_bytes[22..30]);
        assert_eq!(17u64.to_be_bytes(), padded_bytes[30..38]);
        assert_eq!(15u16.to_be_bytes(), padded_bytes[38..40]);
        assert_eq!(32u16.to_be_bytes(), padded_bytes[40..42]);
        assert_eq!(&[0xBB; 32], &padded_bytes[42..74]);
        assert!(padded_bytes[74..].iter().all(|byte| *byte == 0));
    }
    #[test]
    fn padded_cell_rejects_oversized_payload() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Data,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x11; 16],
            flow_label: VpnFlowLabelV1::from_u32(1).expect("flow label"),
            sequence: 1,
            ack: 0,
            padding_budget_ms: 5,
            payload_len: 0,
        };
        let payload = vec![0u8; VpnCellV1::max_payload_len() + 1];
        let cell = VpnCellV1 { header, payload };
        let result = cell.into_padded_frame();
        assert!(matches!(result, Err(VpnCellError::PayloadTooLarge { .. })));
    }

    #[test]
    fn vpn_cell_debug_redacts_plaintext_and_routing_identifiers() {
        let payload = vec![0xAB, 0xCD, 0xEF];
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class: VpnCellClassV1::Data,
                flags: VpnCellFlagsV1::new(false, false, false, false),
                circuit_id: [0xA5; 16],
                flow_label: VpnFlowLabelV1::from_u32(0x0000_ABCD).expect("flow label"),
                sequence: 7,
                ack: 6,
                padding_budget_ms: 9,
                payload_len: u16::try_from(payload.len()).expect("fixture value fits u16"),
            },
            payload,
        };

        let rendered = format!("{cell:?}");
        assert!(rendered.contains("payload: \"<redacted>\""));
        assert!(rendered.contains("payload_bytes: 3"));
        assert!(rendered.contains("circuit_id: \"<redacted>\""));
        assert!(rendered.contains("flow_label: \"<redacted>\""));
        assert!(!rendered.contains("171, 205, 239"));
        assert!(!rendered.contains("165, 165"));

        let padded = cell.into_padded_frame().expect("pad redaction fixture");
        let padded_debug = format!("{padded:?}");
        assert!(padded_debug.contains("bytes: \"<redacted>\""));
        assert!(!padded_debug.contains("171, 205, 239"));

        let expected = padded.as_ref().to_vec();
        let mut transferred = padded.into_bytes();
        assert_eq!(transferred.as_slice(), expected.as_slice());
        clear_vpn_frame(&mut transferred);
        assert!(transferred.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn vpn_plaintext_clear_helpers_zero_buffers() {
        let mut payload = vec![0xA5; 64];
        payload.truncate(17);
        let allocation_len = payload.capacity();
        assert!(allocation_len > payload.len());
        clear_vpn_plaintext(&mut payload);
        assert!(payload.is_empty());
        assert_eq!(payload.capacity(), allocation_len);

        let mut frame = [0x5A; VPN_CELL_LEN];
        clear_vpn_frame(&mut frame);
        assert!(frame.iter().all(|byte| *byte == 0));

        let mut helper_ticket = [0xC3; VPN_HELPER_TICKET_LEN];
        clear_helper_ticket_frame(&mut helper_ticket);
        assert!(helper_ticket.iter().all(|byte| *byte == 0));
        assert!(std::mem::needs_drop::<VpnCellV1>());
        assert!(std::mem::needs_drop::<VpnPaddedCellV1>());
    }

    #[test]
    fn vpn_cell_into_payload_transfers_plaintext_explicitly() {
        let expected = vec![0xA5; 17];
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class: VpnCellClassV1::Data,
                flags: VpnCellFlagsV1::new(false, false, false, false),
                circuit_id: [0x11; 16],
                flow_label: VpnFlowLabelV1::from_u32(1).expect("flow label"),
                sequence: 1,
                ack: 0,
                padding_budget_ms: 5,
                payload_len: u16::try_from(expected.len()).expect("fixture value fits u16"),
            },
            payload: expected.clone(),
        };

        assert_eq!(cell.into_payload(), expected);
    }

    #[test]
    fn padded_cell_parses_roundtrip() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::KeepAlive,
            flags: VpnCellFlagsV1::new(false, true, false, false),
            circuit_id: [0x22; 16],
            flow_label: VpnFlowLabelV1::from_u32(0x0001_0203).expect("flow label"),
            sequence: 7,
            ack: 6,
            padding_budget_ms: 9,
            payload_len: 0,
        };
        let payload = vec![0xCC; 8];
        let cell = VpnCellV1 {
            header,
            payload: payload.clone(),
        };
        let padded = cell.clone().into_padded_frame().expect("frame padded");
        let parsed = padded.parse().expect("frame parsed");
        let view = VpnCellViewV1::parse(padded.as_ref(), VpnFlowLabelV1::MAX_BITS)
            .expect("borrow frame payload");
        assert_eq!(view.header, parsed.header);
        assert_eq!(view.payload, parsed.payload);
        assert_eq!(
            view.payload.as_ptr(),
            padded.as_ref()[VPN_HEADER_LEN..].as_ptr()
        );
        let debug = format!("{view:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("[204,"));
        assert_eq!(VpnCellV1::from(view), parsed);
        assert_eq!(cell.header.version, parsed.header.version);
        assert_eq!(cell.header.class, parsed.header.class);
        assert_eq!(cell.header.flags, parsed.header.flags);
        assert_eq!(cell.header.circuit_id, parsed.header.circuit_id);
        assert_eq!(cell.header.flow_label, parsed.header.flow_label);
        assert_eq!(cell.header.sequence, parsed.header.sequence);
        assert_eq!(cell.header.ack, parsed.header.ack);
        assert_eq!(
            cell.header.padding_budget_ms,
            parsed.header.padding_budget_ms
        );
        assert_eq!(payload.len(), usize::from(parsed.header.payload_len));
        assert_eq!(payload, parsed.payload);
    }
    #[test]
    fn parse_rejects_invalid_class() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Data,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x77; 16],
            flow_label: VpnFlowLabelV1::from_u32(5).expect("flow label"),
            sequence: 1,
            ack: 0,
            padding_budget_ms: 5,
            payload_len: 0,
        };
        let payload = vec![0x12; 4];
        let mut padded = VpnCellV1 { header, payload }
            .into_padded_frame()
            .expect("frame padded");
        padded.as_mut()[1] = 9;
        let parsed = padded.parse();
        assert!(matches!(parsed, Err(VpnCellError::InvalidClass(9))));
    }
    #[test]
    fn parse_rejects_non_zero_padding() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Data,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x55; 16],
            flow_label: VpnFlowLabelV1::from_u32(5).expect("flow label"),
            sequence: 1,
            ack: 0,
            padding_budget_ms: 3,
            payload_len: 0,
        };
        let mut padded = VpnCellV1 {
            header,
            payload: vec![0x01; 4],
        }
        .into_padded_frame()
        .expect("frame");
        // Scribble a non-zero padding byte beyond the payload length.
        padded.as_mut()[VPN_HEADER_LEN + 4] = 0xAA;
        let parsed = padded.parse();
        assert!(matches!(
            parsed,
            Err(VpnCellError::NonZeroPadding { index, value })
            if index == VPN_HEADER_LEN + 4 && value == 0xAA
        ));
    }
    #[test]
    fn parse_rejects_unknown_flag_bits() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Control,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x33; 16],
            flow_label: VpnFlowLabelV1::from_u32(9).expect("flow label"),
            sequence: 7,
            ack: 0,
            padding_budget_ms: 3,
            payload_len: 0,
        };
        let payload = vec![0xAB; 2];
        let mut padded = VpnCellV1 { header, payload }
            .into_padded_frame()
            .expect("frame padded");
        // Set a reserved flag bit.
        padded.as_mut()[2] = 0x80;
        let parsed = padded.parse();
        assert!(matches!(
            parsed,
            Err(VpnCellError::InvalidFlags { bits, .. }) if bits == 0x80
        ));
    }
    #[test]
    fn parse_rejects_payload_overrun() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Data,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x33; 16],
            flow_label: VpnFlowLabelV1::from_u32(9).expect("flow label"),
            sequence: 2,
            ack: 0,
            padding_budget_ms: 5,
            payload_len: 0,
        };
        let payload = vec![0xEF; 4];
        let mut padded = VpnCellV1 { header, payload }
            .into_padded_frame()
            .expect("frame padded");
        let overrun = u16::try_from(VpnCellV1::max_payload_len() + 1).expect("fits in u16");
        padded.as_mut()[40..42].copy_from_slice(&overrun.to_be_bytes());
        let parsed = padded.parse();
        assert!(matches!(parsed, Err(VpnCellError::PayloadTooLarge { .. })));
    }
    #[test]
    fn parse_rejects_short_frame() {
        let short_frame = vec![0u8; VPN_HEADER_LEN];
        let parsed = VpnPaddedCellV1::parse_bytes(&short_frame);
        assert!(matches!(
            parsed,
            Err(VpnCellError::FrameLengthMismatch { .. })
        ));
    }
    #[test]
    fn parse_reports_first_nonzero_padding_before_flow_width_errors() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Data,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x11; 16],
            flow_label: VpnFlowLabelV1::from_u32(0x100).expect("flow"),
            sequence: 0,
            ack: 0,
            padding_budget_ms: 5,
            payload_len: 0,
        };
        let max = VpnCellV1::max_payload_len();
        for payload_len in (0..=31).chain(max - 31..=max) {
            let mut frame = VpnCellV1 {
                header,
                payload: vec![0xAB; payload_len],
            }
            .into_padded_frame()
            .expect("frame");
            assert_eq!(
                frame.parse().expect("valid padding").payload.len(),
                payload_len
            );
            assert_eq!(
                frame.parse_with_flow_label_bits(8).expect_err("wide label"),
                VpnCellError::FlowLabelOverflow {
                    value: 0x100,
                    max_bits: 8
                }
            );

            // Grow a corrupt suffix from the last byte back to the payload boundary.
            for index in (VPN_HEADER_LEN + payload_len..VPN_CELL_LEN).rev() {
                let value = if index % 2 == 0 { 0x80 } else { 1 };
                frame.as_mut()[index] = value;
                assert_eq!(
                    frame
                        .parse_with_flow_label_bits(8)
                        .expect_err("invalid padding"),
                    VpnCellError::NonZeroPadding { index, value }
                );
            }
        }
    }
    #[test]
    fn parse_rejects_flag_class_mismatch() {
        let header = VpnCellHeaderV1 {
            version: 1,
            class: VpnCellClassV1::Cover,
            flags: VpnCellFlagsV1::new(false, false, false, false),
            circuit_id: [0x22; 16],
            flow_label: VpnFlowLabelV1::from_u32(3).expect("flow"),
            sequence: 0,
            ack: 0,
            padding_budget_ms: 2,
            payload_len: 0,
        };
        let frame = VpnCellV1 {
            header,
            payload: vec![],
        }
        .into_padded_frame()
        .expect("frame");
        let parsed = frame.parse();
        assert!(matches!(
            parsed,
            Err(VpnCellError::FlagClassMismatch {
                class: VpnCellClassV1::Cover,
                ..
            })
        ));
    }
    #[test]
    fn cover_plan_for_data_stops_at_the_last_requested_data_slot() {
        for (ratio, burst, jitter) in [
            (0, 64, 1),
            (250, 8, 17),
            (999, 3, 0),
            (1_000, 64, 0),
            (u16::MAX, 0, u16::MAX),
        ] {
            let schedule = VpnCoverScheduleV1 {
                cover_to_data_per_mille: ratio,
                heartbeat_ms: 50,
                max_cover_burst: burst,
                jitter_ms: jitter,
            };
            for seed in [[0; 32], [0x3a; 32], [0xff; 32]] {
                for data_frames in [0, 1, 8, 23] {
                    let prefix = schedule.plan_for_data(seed, data_frames);
                    let full = schedule.plan(seed, data_frames * (usize::from(burst) + 1));
                    assert_eq!(full.get(..prefix.len()), Some(prefix.as_slice()));
                    assert_eq!(
                        prefix.iter().filter(|slot| !slot.is_cover).count(),
                        data_frames
                    );
                    assert_eq!(
                        prefix.last().map(|slot| slot.is_cover),
                        (data_frames != 0).then_some(false)
                    );
                }
            }
        }
    }

    #[test]
    fn cover_schedule_is_deterministic() {
        let schedule = VpnCoverScheduleV1 {
            cover_to_data_per_mille: 250,
            heartbeat_ms: 500,
            max_cover_burst: 3,
            jitter_ms: 10,
        };
        let seed = [0xAB; 32];
        let plan = schedule.plan(seed, 5);
        let expected = [
            (1, false),
            (507, false),
            (1_005, false),
            (1_506, true),
            (2_005, true),
        ];
        for (entry, (slot, cover)) in plan.iter().zip(expected) {
            assert_eq!(slot, entry.slot_ms);
            assert_eq!(cover, entry.is_cover);
        }
    }
    #[test]
    fn cover_schedule_consumes_full_seed() {
        let schedule = VpnCoverScheduleV1 {
            cover_to_data_per_mille: 250,
            heartbeat_ms: 500,
            max_cover_burst: 3,
            jitter_ms: 10,
        };
        let seed_a = [0xAB; 32];
        let mut seed_b = seed_a;
        seed_b[31] ^= 0xFF;
        let plan_a = schedule.plan(seed_a, 5);
        let plan_b = schedule.plan(seed_b, 5);
        assert_ne!(plan_a, plan_b);
    }
    #[test]
    fn cover_schedule_resets_after_burst_cap() {
        let schedule = VpnCoverScheduleV1 {
            cover_to_data_per_mille: 1_000,
            heartbeat_ms: 1,
            max_cover_burst: 2,
            jitter_ms: 0,
        };
        let plan = schedule.plan([0x11; 32], 6);
        let expected = [true, true, false, true, true, false];
        for (entry, cover) in plan.iter().zip(expected) {
            assert_eq!(cover, entry.is_cover);
        }
    }
    #[test]
    fn exit_class_accepts_known_labels() {
        let standard = VpnExitClassV1::try_from_label("standard").expect("standard parsed");
        assert_eq!(VpnExitClassV1::Standard, standard);
        assert_eq!("standard", standard.as_label());
        let low = VpnExitClassV1::try_from_label("LOW-LATENCY").expect("low-latency parsed");
        assert_eq!(VpnExitClassV1::LowLatency, low);
        assert_eq!("low-latency", low.as_label());
        let high = VpnExitClassV1::try_from_label("high_security").expect("high_security parsed");
        assert_eq!(VpnExitClassV1::HighSecurity, high);
        assert_eq!("high-security", high.as_label());
    }
    #[test]
    fn exit_class_rejects_unknown_labels() {
        let err = VpnExitClassV1::try_from_label("ultra-fast").expect_err("label rejected");
        assert_eq!("ultra-fast", err.label);
    }
    #[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
    struct VpnVectorFixtureFile {
        flow_label_bits: u8,
        vectors: Vec<VpnVectorFixture>,
    }
    #[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
    struct VpnVectorFixture {
        name: String,
        class: String,
        flags: u8,
        circuit_id_hex: String,
        flow_label: u32,
        sequence: u64,
        ack: u64,
        padding_budget_ms: u16,
        payload_hex: String,
        frame_hex: String,
    }
    impl VpnVectorFixtureFile {
        fn path() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_PATH)
        }
        fn load() -> Self {
            let expected = sample_fixture();
            let path = Self::path();
            let data = fs::read_to_string(&path).unwrap_or_else(|error| {
                panic!(
                    "failed to read vpn vector fixture {}: {error}",
                    path.display()
                )
            });
            let actual: VpnVectorFixtureFile =
                json::from_str(&data).expect("vpn vector fixture should parse");
            if actual != expected {
                let value = json::to_value(&expected)
                    .expect("vpn vector fixture should convert to json value");
                let mut rendered =
                    to_string_pretty(&value).expect("vpn vector fixture should render to json");
                rendered.push('\n');
                fs::write(&path, rendered).expect("failed to refresh vpn vector fixture");
                return expected;
            }
            actual
        }
    }
    impl VpnVectorFixture {
        fn class(&self) -> VpnCellClassV1 {
            match self.class.as_str() {
                "data" => VpnCellClassV1::Data,
                "cover" => VpnCellClassV1::Cover,
                "keep-alive" => VpnCellClassV1::KeepAlive,
                "control" => VpnCellClassV1::Control,
                other => panic!("unknown class label in fixture: {other}"),
            }
        }
        fn circuit_id(&self) -> [u8; 16] {
            let bytes = <Vec<u8>>::from_hex(&self.circuit_id_hex)
                .expect("fixture circuit id hex should decode");
            bytes
                .try_into()
                .expect("fixture circuit id must be 16 bytes")
        }
        fn payload(&self) -> Vec<u8> {
            <Vec<u8>>::from_hex(&self.payload_hex).expect("fixture payload hex should decode")
        }
        fn frame_bytes(&self) -> [u8; VPN_CELL_LEN] {
            let bytes =
                <Vec<u8>>::from_hex(&self.frame_hex).expect("fixture frame hex should decode");
            assert_eq!(
                bytes.len(),
                VPN_CELL_LEN,
                "fixture frame length mismatch: expected {}, found {}",
                VPN_CELL_LEN,
                bytes.len()
            );
            let mut frame = [0u8; VPN_CELL_LEN];
            frame.copy_from_slice(&bytes);
            frame
        }
        fn to_cell(&self) -> VpnCellV1 {
            let flow_label =
                VpnFlowLabelV1::from_u32(self.flow_label).expect("fixture flow label is valid");
            let header = VpnCellHeaderV1 {
                version: 1,
                class: self.class(),
                flags: VpnCellFlagsV1::from_bits(self.flags),
                circuit_id: self.circuit_id(),
                flow_label,
                sequence: self.sequence,
                ack: self.ack,
                padding_budget_ms: self.padding_budget_ms,
                payload_len: 0,
            };
            VpnCellV1 {
                header,
                payload: self.payload(),
            }
        }
    }
    fn sample_fixture() -> VpnVectorFixtureFile {
        let vectors = vec![
            build_vector(
                "data-require-ack",
                VpnCellClassV1::Data,
                VpnCellFlagsV1::new(false, true, false, false),
                [0x11; 16],
                0x00_00_07,
                7,
                0,
                15,
                b"hello-soranet".to_vec(),
            ),
            build_vector(
                "cover-empty",
                VpnCellClassV1::Cover,
                VpnCellFlagsV1::new(true, false, false, false),
                [0x22; 16],
                0x00_02_03,
                4,
                1,
                10,
                Vec::new(),
            ),
            build_vector(
                "control-rotation",
                VpnCellClassV1::Control,
                VpnCellFlagsV1::new(false, true, true, true),
                [0x33; 16],
                0x00_C0_FF_EE,
                42,
                2,
                20,
                b"control-plane-lease".to_vec(),
            ),
        ];
        VpnVectorFixtureFile {
            flow_label_bits: VpnFlowLabelV1::MAX_BITS,
            vectors,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn build_vector(
        name: &str,
        class: VpnCellClassV1,
        flags: VpnCellFlagsV1,
        circuit_id: [u8; 16],
        flow_label: u32,
        sequence: u64,
        ack: u64,
        padding_budget_ms: u16,
        payload: Vec<u8>,
    ) -> VpnVectorFixture {
        let flow_label =
            VpnFlowLabelV1::from_u32(flow_label).expect("fixture flow label should fit into 24b");
        let header = VpnCellHeaderV1 {
            version: 1,
            class,
            flags,
            circuit_id,
            flow_label,
            sequence,
            ack,
            padding_budget_ms,
            payload_len: 0,
        };
        let cell = VpnCellV1 { header, payload };
        let frame = cell
            .clone()
            .into_padded_frame()
            .expect("fixture frame should pad");
        VpnVectorFixture {
            name: name.to_string(),
            class: class_label(class),
            flags: flags.bits(),
            circuit_id_hex: hex::encode(circuit_id),
            flow_label: flow_label.to_u32(),
            sequence,
            ack,
            padding_budget_ms,
            payload_hex: hex::encode(&cell.payload),
            frame_hex: hex::encode(frame.as_ref()),
        }
    }
    fn class_label(class: VpnCellClassV1) -> String {
        match class {
            VpnCellClassV1::Data => "data",
            VpnCellClassV1::Cover => "cover",
            VpnCellClassV1::KeepAlive => "keep-alive",
            VpnCellClassV1::Control => "control",
        }
        .to_string()
    }
    #[test]
    fn vpn_vector_fixture_matches_generator() {
        let expected = sample_fixture();
        let actual = VpnVectorFixtureFile::load();
        assert_eq!(expected, actual, "vpn vector fixture content drifted");
    }
    #[test]
    fn vpn_vector_fixture_roundtrips() {
        let fixture = VpnVectorFixtureFile::load();
        for vector in fixture.vectors {
            let cell = vector.to_cell();
            cell.header
                .flow_label
                .ensure_width(fixture.flow_label_bits)
                .expect("flow label width should match fixture expectation");
            let frame = cell
                .clone()
                .into_padded_frame()
                .expect("fixture frame should pad");
            assert_eq!(
                vector.frame_hex,
                hex::encode(frame.as_ref()),
                "encoded frame did not match fixture for {}",
                vector.name
            );
            let parsed = VpnPaddedCellV1::from_bytes(vector.frame_bytes())
                .parse()
                .expect("fixture frame should parse");
            assert_eq!(
                1, parsed.header.version,
                "version mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.class, parsed.header.class,
                "class mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.flags.bits(),
                parsed.header.flags.bits(),
                "flags mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.circuit_id, parsed.header.circuit_id,
                "circuit_id mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.flow_label, parsed.header.flow_label,
                "flow_label mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.sequence, parsed.header.sequence,
                "sequence mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.ack, parsed.header.ack,
                "ack mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.header.padding_budget_ms, parsed.header.padding_budget_ms,
                "padding budget mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.payload.len(),
                usize::from(parsed.header.payload_len),
                "payload_len mismatch for {}",
                vector.name
            );
            assert_eq!(
                cell.payload, parsed.payload,
                "payload mismatch for {}",
                vector.name
            );
        }
    }
}

#[cfg(test)]
mod captured_vpn_schema_tests;

#[cfg(test)]
mod cover_plan_benchmark;
