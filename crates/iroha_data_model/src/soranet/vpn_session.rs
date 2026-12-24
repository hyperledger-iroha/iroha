//! Messages that open, resume and continue a paid SoraNet VPN session.
//!
//! One signed [`VpnSessionOpenV1`] frame serves both the first admission of a helper ticket and
//! every later resumption. The ticket alone admits nothing: the frame also carries a signature by
//! the ticket's metering key over the client hello of the circuit being opened. After the circuit
//! is established the client sends an empty attach cell, which proves that it derived the record
//! keys, and the relay answers with [`VpnSessionTermsV1`] so that metering continues from the
//! usage the relay has already recorded.
use super::vpn::{VPN_HELPER_TICKET_LEN, VpnHelperTicketV1, VpnUsageVoucherV1};
use core::fmt;
use iroha_crypto::{PrivateKey, PublicKey, Signature};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use zeroize::Zeroizing;

/// Magic prefix of the first handshake frame of a paid VPN circuit.
pub const VPN_SESSION_OPEN_MAGIC: &[u8; 8] = b"SVPNOP1\0";
/// Largest accepted session-open frame, including its magic prefix.
pub const VPN_SESSION_OPEN_MAX_BYTES: usize = 1_200;
/// Complete payload of the control cell that a client sends first on its tunnel stream.
pub const VPN_SESSION_ATTACH_CONTROL_MAGIC: &[u8; 8] = b"SVPNAT1\0";
/// Complete payload of the control cell with which a client ends its session for good.
///
/// A stream that ends without this cell only ends the circuit, and the session stays resumable.
/// The distinction is explicit because an abandoned QUIC stream also delivers a normal end.
pub const VPN_SESSION_CLOSE_CONTROL_MAGIC: &[u8; 8] = b"SVPNCL1\0";
/// Prefix of the control cell with which the relay answers an attach cell.
pub const VPN_SESSION_TERMS_CONTROL_MAGIC: &[u8; 8] = b"SVPNTM1\0";

const VPN_SESSION_OPEN_SIGNATURE_DOMAIN_V1: &[u8] = b"iroha.soranet.vpn.session-open.v1";

/// Domain-separated hash that identifies one complete helper-ticket frame.
#[must_use]
pub fn vpn_helper_ticket_hash_v1(ticket_frame: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("iroha.soranet.vpn.helper-ticket-hash.v1");
    hasher.update(ticket_frame);
    *hasher.finalize().as_bytes()
}

/// What a client pins about the relay that it connects to.
#[derive(Debug, Clone, Copy)]
pub struct VpnRelayPinsV1<'a> {
    /// Signed QUIC multiaddress.
    pub endpoint: &'a str,
    /// Ed25519 identity.
    pub relay_id: &'a [u8; 32],
    /// ML-DSA-65 identity.
    pub mldsa65_public_key: &'a [u8],
    /// Commitment to the relay descriptor.
    pub descriptor_commit: &'a [u8],
    /// SHA-256 of the TLS subject public key info.
    pub tls_spki_sha256: &'a [u8; 32],
    /// SHA-256 of the relay certificate bundle.
    pub certificate_sha256: &'a [u8; 32],
    /// Digest of the directory snapshot that lists the relay.
    pub directory_snapshot_digest: &'a [u8; 32],
    /// TLS server name.
    pub tls_server_name: &'a str,
    /// Application protocol of the QUIC connection.
    pub alpn: &'a [u8],
}

impl VpnRelayPinsV1<'_> {
    /// Hash that binds a helper ticket and these pins into the circuit handshake.
    ///
    /// Both ends use it as the resume hash of the handshake, so a handshake for another ticket or
    /// another view of the relay fails.
    #[must_use]
    pub fn handshake_binding(&self, ticket_frame: &[u8]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        for value in [
            b"iroha.soranet.vpn.helper-handshake-dual-auth.v1".as_slice(),
            ticket_frame,
            self.endpoint.as_bytes(),
            self.relay_id,
            self.mldsa65_public_key,
            self.descriptor_commit,
            self.tls_spki_sha256,
            self.certificate_sha256,
            self.directory_snapshot_digest,
            self.tls_server_name.as_bytes(),
            self.alpn,
        ] {
            hasher.update(&(value.len() as u64).to_be_bytes());
            hasher.update(value);
        }
        *hasher.finalize().as_bytes()
    }
}

/// Request to admit a helper ticket, or to resume the session that it already opened.
#[derive(Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn_session::VpnSessionOpenV1")]
pub struct VpnSessionOpenV1 {
    /// Complete issuer-signed helper-ticket frame.
    pub ticket: Vec<u8>,
    /// Orders the circuits of one session. Only a larger value can replace a circuit.
    pub attempt: u64,
    /// Client clock in milliseconds since the Unix epoch.
    pub issued_at_ms: u64,
    /// Signature by the ticket's metering key.
    pub signature: Signature,
}

impl fmt::Debug for VpnSessionOpenV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VpnSessionOpenV1")
            .field("ticket", &"[REDACTED]")
            .field("attempt", &self.attempt)
            .field("issued_at_ms", &self.issued_at_ms)
            .field("signature", &"[REDACTED]")
            .finish()
    }
}

impl VpnSessionOpenV1 {
    /// Sign a request bound to one client hello.
    ///
    /// `client_hello_hash` is the admission transcript of the exact client hello that follows on
    /// the same handshake stream.
    ///
    /// # Errors
    /// Returns an error when the ticket frame has the wrong length or signing fails.
    pub fn try_sign(
        ticket_frame: &[u8],
        attempt: u64,
        issued_at_ms: u64,
        client_hello_hash: &[u8; 32],
        metering_private_key: &PrivateKey,
    ) -> Result<Self, VpnSessionMessageError> {
        if ticket_frame.len() != VPN_HELPER_TICKET_LEN {
            return Err(VpnSessionMessageError::Malformed("helper ticket length"));
        }
        let bytes = signing_bytes(ticket_frame, attempt, issued_at_ms, client_hello_hash);
        let signature = Signature::try_new(metering_private_key, &bytes)
            .map_err(|_| VpnSessionMessageError::Signature)?;
        Ok(Self {
            ticket: ticket_frame.to_vec(),
            attempt,
            issued_at_ms,
            signature,
        })
    }

    /// Verify that the ticket's metering key signed this request for one client hello.
    ///
    /// # Errors
    /// Returns an error when the signature does not cover this ticket, attempt, time and hello.
    pub fn verify(
        &self,
        metering_public_key: &PublicKey,
        client_hello_hash: &[u8; 32],
    ) -> Result<(), VpnSessionMessageError> {
        let bytes = signing_bytes(
            &self.ticket,
            self.attempt,
            self.issued_at_ms,
            client_hello_hash,
        );
        iroha_crypto::ed25519_parse_signature(self.signature.payload())
            .map_err(|_| VpnSessionMessageError::Signature)?
            .verify(metering_public_key, &bytes)
            .map_err(|_| VpnSessionMessageError::Signature)
    }

    /// Return whether a first handshake frame claims to open a paid VPN session.
    #[must_use]
    pub fn looks_like(frame: &[u8]) -> bool {
        frame.starts_with(VPN_SESSION_OPEN_MAGIC)
    }

    /// Encode the request as the first handshake frame.
    #[must_use]
    pub fn to_frame(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(prefixed(VPN_SESSION_OPEN_MAGIC, self))
    }

    /// Decode a bounded, canonical first handshake frame. The signature is not verified here.
    ///
    /// # Errors
    /// Returns an error when the frame is oversized, truncated, non-canonical or has a ticket of
    /// the wrong length.
    pub fn from_frame(frame: &[u8]) -> Result<Self, VpnSessionMessageError> {
        if frame.len() > VPN_SESSION_OPEN_MAX_BYTES {
            return Err(VpnSessionMessageError::Malformed("session-open length"));
        }
        let open: Self = decode_prefixed(VPN_SESSION_OPEN_MAGIC, frame)?;
        if open.ticket.len() != VPN_HELPER_TICKET_LEN {
            return Err(VpnSessionMessageError::Malformed("helper ticket length"));
        }
        Ok(open)
    }
}

fn signing_bytes(
    ticket_frame: &[u8],
    attempt: u64,
    issued_at_ms: u64,
    client_hello_hash: &[u8; 32],
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(VPN_SESSION_OPEN_SIGNATURE_DOMAIN_V1.len() + 80);
    bytes.extend_from_slice(VPN_SESSION_OPEN_SIGNATURE_DOMAIN_V1);
    bytes.extend_from_slice(&vpn_helper_ticket_hash_v1(ticket_frame));
    bytes.extend_from_slice(&attempt.to_be_bytes());
    bytes.extend_from_slice(&issued_at_ms.to_be_bytes());
    bytes.extend_from_slice(client_hello_hash);
    bytes
}

/// Metering state from which a client continues after its circuit was attached.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::vpn_session::VpnSessionTermsV1")]
pub struct VpnSessionTermsV1 {
    /// Payload bytes per direction that a voucher may authorize ahead of recorded usage.
    pub credit_bytes: u64,
    /// Service time in milliseconds that a voucher may authorize ahead of recorded usage.
    pub credit_active_ms: u64,
    /// Client-to-relay payload bytes recorded for this session so far.
    pub used_ingress_bytes: u64,
    /// Relay-to-client payload bytes recorded for this session so far.
    pub used_egress_bytes: u64,
    /// Service time in milliseconds recorded for this session so far.
    pub used_active_ms: u64,
    /// Newest voucher that the relay holds. It is absent until the first one is accepted.
    pub newest_voucher: Option<VpnUsageVoucherV1>,
}

impl VpnSessionTermsV1 {
    /// Encode the terms as the payload of a control cell.
    #[must_use]
    pub fn to_control_payload(&self) -> Vec<u8> {
        prefixed(VPN_SESSION_TERMS_CONTROL_MAGIC, self)
    }

    /// Decode a canonical terms payload.
    ///
    /// # Errors
    /// Returns an error when the payload has another prefix or is not canonical.
    pub fn from_control_payload(payload: &[u8]) -> Result<Self, VpnSessionMessageError> {
        decode_prefixed(VPN_SESSION_TERMS_CONTROL_MAGIC, payload)
    }

    /// Check that the client itself authorized all usage that the relay claims.
    ///
    /// # Errors
    /// Returns an error when the voucher belongs to another session, its signature is invalid, or
    /// the claimed usage exceeds its ceilings.
    pub fn verify(&self, ticket: &VpnHelperTicketV1) -> Result<(), VpnSessionMessageError> {
        let used = (
            self.used_ingress_bytes,
            self.used_egress_bytes,
            self.used_active_ms,
        );
        let Some(voucher) = self.newest_voucher.as_ref() else {
            return if used == (0, 0, 0) {
                Ok(())
            } else {
                Err(VpnSessionMessageError::UnauthorizedUsage)
            };
        };
        let body = &voucher.body;
        if body.session_id != ticket.session_id
            || body.quote_id != ticket.quote_id
            || body.relay_id != ticket.relay_id
        {
            return Err(VpnSessionMessageError::Signature);
        }
        // The relay sends the voucher together with the key that verifies it. Only the metering
        // key of the ticket may authorize usage, so a valid signature alone proves nothing.
        let authorized_key = &ticket.metering_public_key;
        if voucher.client_public_key != *authorized_key || voucher.verify().is_err() {
            return Err(VpnSessionMessageError::Signature);
        }
        if !body.authorizes(used.0, used.1, used.2) {
            return Err(VpnSessionMessageError::UnauthorizedUsage);
        }
        Ok(())
    }
}

macro_rules! circuit_ends {
    ($($(#[$doc:meta])* $name:ident = $reason:literal, $over:literal;)+) => {
        /// Why a relay ended a circuit. The text of the value is the reason in its close frame.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum VpnCircuitEndV1 {
            $($(#[$doc])* $name,)+
        }

        impl VpnCircuitEndV1 {
            /// Every end that a relay can report.
            pub const ALL: &'static [Self] = &[$(Self::$name),+];

            /// Text that the relay sends.
            #[must_use]
            pub const fn reason(self) -> &'static str {
                match self {
                    $(Self::$name => $reason,)+
                }
            }

            /// Whether the same helper cannot continue the session on another circuit.
            #[must_use]
            pub const fn is_final(self) -> bool {
                match self {
                    $(Self::$name => $over,)+
                }
            }
        }
    };
}

circuit_ends! {
    /// The client closed its session.
    Closed = "vpn session closed", true;
    /// The helper ticket expired.
    Expired = "vpn helper ticket expired", true;
    /// The helper ticket is invalid here, or its session has already been settled.
    TicketRefused = "vpn helper ticket refused", true;
    /// A newer circuit continues the session. The same helper never sees this end, because it
    /// abandons a circuit before it opens the next one.
    Superseded = "vpn session resumed on another circuit", true;
    /// The client clock, or the start of the ticket, is too far from the relay clock.
    ClockRefused = "vpn client clock refused", false;
    /// The relay already knows this attempt or a newer one.
    StaleAttempt = "vpn attempt is not newer", false;
    /// The client did not prove in time that it holds the keys of its circuit.
    NotAttached = "vpn circuit was not attached", false;
    /// The previous circuit of the session has not stopped yet.
    Busy = "vpn session is busy", false;
    /// A usage voucher was missing or invalid.
    VoucherRefused = "vpn usage voucher refused", false;
    /// The client did not renew its prepaid credit in time.
    CreditExhausted = "vpn prepaid credit exhausted", false;
    /// The exit of the relay is not available or ended the session.
    BackendUnavailable = "vpn backend unavailable", false;
    /// The client or the backend broke the tunnel protocol.
    ProtocolViolation = "vpn protocol violation", false;
    /// The tunnel stream ended or failed.
    StreamEnded = "vpn tunnel stream ended", false;
    /// The relay cannot keep durable records.
    StorageUnavailable = "vpn settlement storage unavailable", false;
}

impl VpnCircuitEndV1 {
    /// Read the reason of a close frame. A relay that ends a circuit for a reason outside the VPN
    /// service sends another text.
    #[must_use]
    pub fn from_reason(reason: &[u8]) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|end| end.reason().as_bytes() == reason)
    }
}

impl fmt::Display for VpnCircuitEndV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason())
    }
}

fn prefixed(magic: &[u8; 8], value: &impl Encode) -> Vec<u8> {
    let body = Zeroizing::new(value.encode());
    let mut bytes = Vec::with_capacity(magic.len() + body.len());
    bytes.extend_from_slice(magic);
    bytes.extend_from_slice(&body);
    bytes
}

fn decode_prefixed<T: Decode + Encode>(
    magic: &[u8; 8],
    bytes: &[u8],
) -> Result<T, VpnSessionMessageError> {
    let body = bytes
        .strip_prefix(magic)
        .ok_or(VpnSessionMessageError::Malformed("message prefix"))?;
    let mut remaining = body;
    let value =
        T::decode(&mut remaining).map_err(|_| VpnSessionMessageError::Malformed("encoding"))?;
    if !remaining.is_empty() || Zeroizing::new(value.encode()).as_slice() != body {
        return Err(VpnSessionMessageError::Malformed("non-canonical encoding"));
    }
    Ok(value)
}

/// Reasons for refusing a session message. None of them contains session data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VpnSessionMessageError {
    /// The bytes are not a canonical message.
    #[error("VPN session message is malformed: {0}")]
    Malformed(&'static str),
    /// The metering key of the helper ticket did not sign this message.
    #[error("VPN session message is not signed by the metering key of its helper ticket")]
    Signature,
    /// The relay claims usage that the client never authorized.
    #[error("the relay reports VPN usage above the client's signed ceilings")]
    UnauthorizedUsage,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soranet::vpn::{
        VPN_USAGE_VOUCHER_CONTROL_MAGIC, VpnCellV1, VpnExitClassV1, VpnFlowLabelV1, VpnTariffV1,
        VpnUsageVoucherBodyV1, VpnUsageVoucherEnvelopeV1, derive_vpn_session_address_plan_v1,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_primitives::numeric::Quantity;

    const HELLO: [u8; 32] = [0x5a; 32];

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
    }

    fn ticket() -> VpnHelperTicketV1 {
        let addresses = derive_vpn_session_address_plan_v1([0x11; 16]);
        VpnHelperTicketV1 {
            session_id: [0x11; 16],
            quote_id: [0x22; 32],
            lease_id: [0x33; 32],
            account_hash: [0x44; 32],
            relay_id: [0x55; 32],
            payment_tx_hash: [0x66; 32],
            metering_public_key: key(7).public_key().clone(),
            tariff: VpnTariffV1 {
                lease_fee: Quantity::zero(),
                active_fee_per_minute: Quantity::zero(),
                ingress_fee_per_mib: Quantity::zero(),
                egress_fee_per_mib: Quantity::zero(),
            },
            client_ipv4_address: addresses.client_ipv4_address,
            client_ipv6_address: addresses.client_ipv6_address,
            network_policy_hash: [0x77; 32],
            exit_class: VpnExitClassV1::Standard,
            valid_after_ms: 1_000,
            expires_at_ms: 601_000,
        }
    }

    fn open() -> VpnSessionOpenV1 {
        let frame = ticket().to_bytes(key(9).private_key());
        VpnSessionOpenV1::try_sign(frame.as_ref(), 2_040, 2_000, &HELLO, key(7).private_key())
            .expect("fixture open")
    }

    fn pins() -> VpnRelayPinsV1<'static> {
        VpnRelayPinsV1 {
            endpoint: "/ip4/1.1.1.1/udp/443/quic",
            relay_id: &[0x55; 32],
            mldsa65_public_key: &[2; 1_952],
            descriptor_commit: &[3; 32],
            tls_spki_sha256: &[4; 32],
            certificate_sha256: &[5; 32],
            directory_snapshot_digest: &[6; 32],
            tls_server_name: "relay.example",
            alpn: b"soranet/1",
        }
    }

    /// The relay, the backend and the helper read the same file.
    #[test]
    fn wire_vectors_are_reproduced() {
        let ticket = ticket();
        let ticket_frame = ticket.to_bytes(key(9).private_key());
        let voucher = voucher(100, 200, 300, 7);
        let envelope = VpnUsageVoucherEnvelopeV1 {
            fee_ceiling: ticket.tariff.fee_ceiling(&voucher.body).expect("fee"),
            voucher: voucher.clone(),
        };
        let mut packet = [&[0; 2][..], &(0..20).collect::<Vec<u8>>()].concat();
        let packet = super::super::vpn_packet::frame_vpn_packet(&mut packet, 20).expect("packet");
        let vectors = [
            ("ticket", ticket_frame.as_ref().to_vec()),
            ("client_hello_hash", HELLO.to_vec()),
            // The hash is part of the client hello that the open frame signs. If it covered the
            // open frame, neither line could be produced from the other.
            (
                "handshake_binding",
                pins().handshake_binding(ticket_frame.as_ref()).to_vec(),
            ),
            ("session_open_frame", open().to_frame().to_vec()),
            (
                "session_attach_payload",
                VPN_SESSION_ATTACH_CONTROL_MAGIC.to_vec(),
            ),
            (
                "session_terms_payload",
                terms(Some(voucher), (1, 2, 3)).to_control_payload(),
            ),
            (
                "usage_voucher_payload",
                [
                    VPN_USAGE_VOUCHER_CONTROL_MAGIC.as_slice(),
                    &envelope.encode(),
                ]
                .concat(),
            ),
            (
                "session_close_payload",
                VPN_SESSION_CLOSE_CONTROL_MAGIC.to_vec(),
            ),
            (
                "flow_label",
                VpnFlowLabelV1::for_session(&ticket.session_id)
                    .bytes
                    .to_vec(),
            ),
            ("packet_frame", packet.framed().to_vec()),
        ];
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/soranet_vpn/wire_v1.txt"
        );
        let fixture = std::fs::read_to_string(path).expect("wire vectors");
        let missing: Vec<_> = vectors
            .into_iter()
            .map(|(name, bytes)| format!("{name} = {}", hex::encode(bytes)))
            .filter(|expected| !fixture.lines().any(|line| line == expected))
            .collect();
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    fn voucher(ingress: u64, egress: u64, active_ms: u64, signer: u8) -> VpnUsageVoucherV1 {
        let ticket = ticket();
        VpnUsageVoucherV1::try_sign(
            VpnUsageVoucherBodyV1 {
                session_id: ticket.session_id,
                quote_id: ticket.quote_id,
                relay_id: ticket.relay_id,
                sequence: 3,
                ingress_bytes: ingress,
                egress_bytes: egress,
                active_ms,
                issued_at_ms: 2_000,
            },
            key(signer).private_key(),
        )
        .expect("fixture voucher")
    }

    #[test]
    fn handshake_binding_covers_the_ticket_and_every_pin() {
        let pins = pins();
        let binding = pins.handshake_binding(b"ticket");
        let mut bindings = vec![binding, pins.handshake_binding(b"other ticket")];
        for changed in [
            VpnRelayPinsV1 {
                endpoint: "/ip4/1.1.1.2/udp/443/quic",
                ..pins
            },
            VpnRelayPinsV1 {
                relay_id: &[9; 32],
                ..pins
            },
            VpnRelayPinsV1 {
                mldsa65_public_key: &[9; 1_952],
                ..pins
            },
            VpnRelayPinsV1 {
                descriptor_commit: &[9; 32],
                ..pins
            },
            VpnRelayPinsV1 {
                tls_spki_sha256: &[9; 32],
                ..pins
            },
            VpnRelayPinsV1 {
                certificate_sha256: &[9; 32],
                ..pins
            },
            VpnRelayPinsV1 {
                directory_snapshot_digest: &[9; 32],
                ..pins
            },
            VpnRelayPinsV1 {
                tls_server_name: "other.example",
                ..pins
            },
            VpnRelayPinsV1 {
                alpn: b"other",
                ..pins
            },
        ] {
            bindings.push(changed.handshake_binding(b"ticket"));
        }
        let distinct: std::collections::BTreeSet<_> = bindings.iter().collect();
        assert_eq!(distinct.len(), bindings.len());
    }

    #[test]
    fn circuit_ends_have_distinct_texts_that_roundtrip() {
        for end in VpnCircuitEndV1::ALL {
            assert_eq!(
                VpnCircuitEndV1::from_reason(end.reason().as_bytes()),
                Some(*end)
            );
            assert_eq!(end.to_string(), end.reason());
        }
        assert_eq!(VpnCircuitEndV1::from_reason(b"throttled"), None);
        assert!(VpnCircuitEndV1::Closed.is_final() && !VpnCircuitEndV1::Busy.is_final());
    }

    #[test]
    fn open_frame_roundtrips_and_is_bounded() {
        let open = open();
        let frame = open.to_frame();
        assert!(VpnSessionOpenV1::looks_like(&frame));
        assert!(frame.len() <= VPN_SESSION_OPEN_MAX_BYTES);
        let decoded = VpnSessionOpenV1::from_frame(&frame).expect("canonical frame");
        assert_eq!(decoded, open);
        decoded
            .verify(&ticket().metering_public_key, &HELLO)
            .expect("fixture signature");
        assert!(!VpnSessionOpenV1::looks_like(&open.ticket));
    }

    #[test]
    fn open_signature_covers_the_key_ticket_attempt_time_and_hello() {
        let metering = ticket().metering_public_key;
        let refused = |open: &VpnSessionOpenV1, key: &PublicKey, hello: &[u8; 32]| {
            assert_eq!(
                open.verify(key, hello),
                Err(VpnSessionMessageError::Signature)
            );
        };
        refused(&open(), key(8).public_key(), &HELLO);
        refused(&open(), &metering, &[0x5b; 32]);
        let mut changed = open();
        changed.attempt += 1;
        refused(&changed, &metering, &HELLO);
        let mut changed = open();
        changed.issued_at_ms += 1;
        refused(&changed, &metering, &HELLO);
        let mut changed = open();
        changed.ticket[20] ^= 1;
        refused(&changed, &metering, &HELLO);
    }

    #[test]
    fn open_frame_rejects_truncation_trailing_bytes_and_wrong_ticket_length() {
        let frame = open().to_frame();
        for length in 0..frame.len() {
            assert!(VpnSessionOpenV1::from_frame(&frame[..length]).is_err());
        }
        let mut trailing = frame.to_vec();
        trailing.push(0);
        assert!(VpnSessionOpenV1::from_frame(&trailing).is_err());
        assert!(VpnSessionOpenV1::from_frame(&[0x53; VPN_SESSION_OPEN_MAX_BYTES + 1]).is_err());
        let mut short = open();
        short.ticket.pop();
        assert_eq!(
            VpnSessionOpenV1::from_frame(&short.to_frame()),
            Err(VpnSessionMessageError::Malformed("helper ticket length"))
        );
        assert!(
            VpnSessionOpenV1::try_sign(&short.ticket, 1, 1, &HELLO, key(7).private_key()).is_err()
        );
    }

    #[test]
    fn open_debug_output_hides_the_ticket_and_signature() {
        let open = open();
        let debug = format!("{open:?}");
        assert_eq!(debug.matches("[REDACTED]").count(), 2);
        assert!(!debug.contains(&format!("{:?}", open.ticket)));
        assert!(!debug.contains(&format!("{:?}", open.signature)));
    }

    fn terms(
        newest_voucher: Option<VpnUsageVoucherV1>,
        used: (u64, u64, u64),
    ) -> VpnSessionTermsV1 {
        VpnSessionTermsV1 {
            credit_bytes: 1 << 20,
            credit_active_ms: 15_000,
            used_ingress_bytes: used.0,
            used_egress_bytes: used.1,
            used_active_ms: used.2,
            newest_voucher,
        }
    }

    #[test]
    fn terms_roundtrip_in_one_cell_and_reject_other_prefixes() {
        let terms = terms(Some(voucher(100, 200, 300, 7)), (1, 2, 3));
        let payload = terms.to_control_payload();
        assert!(payload.len() <= VpnCellV1::max_payload_len());
        assert_eq!(VpnSessionTermsV1::from_control_payload(&payload), Ok(terms));
        assert!(VpnSessionTermsV1::from_control_payload(&payload[..payload.len() - 1]).is_err());
        assert!(VpnSessionTermsV1::from_control_payload(VPN_SESSION_ATTACH_CONTROL_MAGIC).is_err());
    }

    #[test]
    fn terms_only_accept_usage_the_client_signed_for() {
        let ticket = ticket();
        terms(None, (0, 0, 0)).verify(&ticket).expect("new session");
        let signed = Some(voucher(100, 200, 300, 7));
        terms(signed.clone(), (100, 200, 300))
            .verify(&ticket)
            .expect("usage at the ceilings");
        for used in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
            assert_eq!(
                terms(None, used).verify(&ticket),
                Err(VpnSessionMessageError::UnauthorizedUsage)
            );
        }
        for used in [(101, 0, 0), (0, 201, 0), (0, 0, 301)] {
            assert_eq!(
                terms(signed.clone(), used).verify(&ticket),
                Err(VpnSessionMessageError::UnauthorizedUsage)
            );
        }
        assert_eq!(
            terms(Some(voucher(100, 200, 300, 8)), (0, 0, 0)).verify(&ticket),
            Err(VpnSessionMessageError::Signature)
        );
        let mut other = voucher(100, 200, 300, 7);
        other.body.session_id = [0x12; 16];
        assert_eq!(
            terms(Some(other), (0, 0, 0)).verify(&ticket),
            Err(VpnSessionMessageError::Signature)
        );
    }

    /// Every voucher here has a valid signature, so only its binding to the ticket can refuse it.
    #[test]
    fn terms_refuse_a_validly_signed_voucher_of_another_session_or_key() {
        const METERING: u8 = 7;
        const TICKET_ISSUER: u8 = 9;
        let verify = |signer: u8, change: fn(&mut VpnUsageVoucherBodyV1)| {
            let mut body = voucher(100, 200, 300, METERING).body;
            change(&mut body);
            let voucher = VpnUsageVoucherV1::try_sign(body, key(signer).private_key())
                .expect("fixture voucher");
            voucher.verify().expect("valid signature");
            terms(Some(voucher), (100, 200, 300)).verify(&ticket())
        };
        assert_eq!(verify(METERING, |_| {}), Ok(()));
        for refused in [
            verify(TICKET_ISSUER, |_| {}),
            verify(METERING, |body| body.session_id = [0x12; 16]),
            verify(METERING, |body| body.quote_id = [0x23; 32]),
            verify(METERING, |body| body.relay_id = [0x56; 32]),
        ] {
            assert_eq!(refused, Err(VpnSessionMessageError::Signature));
        }
    }
}
