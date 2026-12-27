//! Iroha Connect protocol wire types (scaffold).
#![allow(clippy::size_of_ref)]
//!
//! Minimal, versioned Norito types for a WalletConnect‑style pairing and message exchange between a
//! dApp and a wallet over Torii WebSockets and the Iroha P2P network. This module defines data
//! only; transport/handlers live in server/client crates.
use iroha_crypto::{Algorithm, PublicKey, Signature};
use iroha_data_model::NetworkId;
use norito::{
    codec::{Decode, Encode},
    core::{DecodeFlagsGuard, Error, Header},
};
/// ML-KEM-768 encapsulation key sent by the application.
pub type AppPublicKey = [u8; soranet_pq::MlKemSuite::MlKem768.public_key_len()];
/// ML-KEM-768 ciphertext returned by the wallet.
pub type WalletCiphertext = [u8; soranet_pq::MlKemSuite::MlKem768.ciphertext_len()];
/// Wallet signature used across Connect control and payload messages.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::WalletSignatureV1")]
pub struct WalletSignatureV1 {
    /// Signature scheme used to produce the signature bytes.
    pub algorithm: Algorithm,
    /// Raw signature payload.
    pub signature: Signature,
}
impl WalletSignatureV1 {
    /// Construct a new wallet signature from the given parts.
    #[must_use]
    pub fn new(algorithm: Algorithm, signature: Signature) -> Self {
        Self {
            algorithm,
            signature,
        }
    }
    /// Borrow the raw signature bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.signature.payload()
    }
    /// Decompose the signature into its parts.
    #[must_use]
    pub fn into_parts(self) -> (Algorithm, Signature) {
        (self.algorithm, self.signature)
    }
    /// Admit raw signature bytes of the account’s declared algorithm.
    /// Verification of the signed transcript requires the account public key.
    #[must_use]
    pub fn from_algorithm_bytes(algorithm: Algorithm, bytes: &[u8]) -> Option<Self> {
        let signature = iroha_crypto::parse_account_signature(algorithm, bytes).ok()?;
        Some(Self::new(algorithm, signature))
    }
}
fn ensure_connect_layout(flags: u8) -> Result<(), Error> {
    if flags == CONNECT_LAYOUT_FLAGS {
        Ok(())
    } else {
        Err(Error::Message(format!(
            "connect layout flags mismatch: expected 0x{CONNECT_LAYOUT_FLAGS:02x}, got 0x{flags:02x}"
        )))
    }
}
fn encode_field<T: Encode>(value: &T) -> Result<Vec<u8>, Error> {
    let _flags = DecodeFlagsGuard::enter(CONNECT_LAYOUT_FLAGS);
    let (payload, flags) = norito::codec::encode_with_header_flags(value);
    ensure_connect_layout(flags)?;
    Ok(payload)
}
/// The Approve control body's `account_public_key` field bytes: the key in
/// Connect's zero-flag layout.
#[cfg(test)]
pub(crate) fn approve_key_field_for_tests(key: &PublicKey) -> Vec<u8> {
    encode_field(key).expect("encode key field")
}
#[allow(clippy::too_many_lines)]
fn encode_connect_control_payload(control: &ConnectControlV1) -> Result<Vec<u8>, Error> {
    let (tag, body) = match control {
        ConnectControlV1::Open {
            app_pk,
            app_meta,
            constraints,
            permissions,
        } => {
            let mut body = Vec::new();
            soranet_pq::MlKemSuite::MlKem768
                .validate_public_key(app_pk)
                .map_err(|error| Error::Message(error.to_string()))?;
            body.extend(&(app_pk.len() as u64).to_le_bytes());
            body.extend(app_pk);
            let app_meta = encode_field(app_meta)?;
            body.extend(&(app_meta.len() as u64).to_le_bytes());
            body.extend(app_meta);
            let constraints = encode_field(constraints)?;
            body.extend(&(constraints.len() as u64).to_le_bytes());
            body.extend(constraints);
            let permissions = encode_field(permissions)?;
            body.extend(&(permissions.len() as u64).to_le_bytes());
            body.extend(permissions);
            (0u32, body)
        }
        ConnectControlV1::Approve {
            wallet_ct,
            account_id,
            account_public_key,
            permissions,
            proof,
            sig_wallet,
        } => {
            let mut body = Vec::new();
            soranet_pq::MlKemSuite::MlKem768
                .validate_ciphertext(wallet_ct)
                .map_err(|error| Error::Message(error.to_string()))?;
            body.extend(&(wallet_ct.len() as u64).to_le_bytes());
            body.extend(wallet_ct);
            let account_id = encode_field(account_id)?;
            body.extend(&(account_id.len() as u64).to_le_bytes());
            body.extend(account_id);
            let account_public_key = encode_field(account_public_key)?;
            body.extend(&(account_public_key.len() as u64).to_le_bytes());
            body.extend(account_public_key);
            let permissions = encode_field(permissions)?;
            body.extend(&(permissions.len() as u64).to_le_bytes());
            body.extend(permissions);
            let proof = encode_field(proof)?;
            body.extend(&(proof.len() as u64).to_le_bytes());
            body.extend(proof);
            let sig_wallet = encode_field(sig_wallet)?;
            body.extend(&(sig_wallet.len() as u64).to_le_bytes());
            body.extend(sig_wallet);
            (1u32, body)
        }
        ConnectControlV1::Reject {
            code,
            code_id,
            reason,
        } => {
            let mut body = Vec::new();
            let code = encode_field(code)?;
            body.extend(&(code.len() as u64).to_le_bytes());
            body.extend(code);
            let code_id = encode_field(code_id)?;
            body.extend(&(code_id.len() as u64).to_le_bytes());
            body.extend(code_id);
            let reason = encode_field(reason)?;
            body.extend(&(reason.len() as u64).to_le_bytes());
            body.extend(reason);
            (2u32, body)
        }
        ConnectControlV1::Close {
            who,
            code,
            reason,
            retryable,
        } => {
            let mut body = Vec::new();
            let who = encode_field(who)?;
            body.extend(&(who.len() as u64).to_le_bytes());
            body.extend(who);
            let code = encode_field(code)?;
            body.extend(&(code.len() as u64).to_le_bytes());
            body.extend(code);
            let reason = encode_field(reason)?;
            body.extend(&(reason.len() as u64).to_le_bytes());
            body.extend(reason);
            let retryable = encode_field(retryable)?;
            body.extend(&(retryable.len() as u64).to_le_bytes());
            body.extend(retryable);
            (3u32, body)
        }
        ConnectControlV1::Ping { nonce } => {
            let mut body = Vec::new();
            let nonce = encode_field(nonce)?;
            body.extend(&(nonce.len() as u64).to_le_bytes());
            body.extend(nonce);
            (4u32, body)
        }
        ConnectControlV1::Pong { nonce } => {
            let mut body = Vec::new();
            let nonce = encode_field(nonce)?;
            body.extend(&(nonce.len() as u64).to_le_bytes());
            body.extend(nonce);
            (5u32, body)
        }
        ConnectControlV1::ServerEvent { event } => {
            let mut body = Vec::new();
            let event = encode_field(event)?;
            body.extend(&(event.len() as u64).to_le_bytes());
            body.extend(event);
            (6u32, body)
        }
    };
    let mut out = Vec::with_capacity(4 + 8 + body.len());
    out.extend(&tag.to_le_bytes());
    out.extend(&(body.len() as u64).to_le_bytes());
    out.extend(body);
    Ok(out)
}
fn encode_frame_kind_payload(kind: &FrameKind) -> Result<Vec<u8>, Error> {
    match kind {
        FrameKind::Control(ctrl) => {
            let control = encode_connect_control_payload(ctrl)?;
            let mut out = Vec::with_capacity(4 + 8 + control.len());
            out.extend(&0u32.to_le_bytes());
            out.extend(&(control.len() as u64).to_le_bytes());
            out.extend(control);
            Ok(out)
        }
        FrameKind::Ciphertext(ct) => {
            let cipher = encode_connect_ciphertext_payload(ct)?;
            let mut out = Vec::with_capacity(4 + 8 + cipher.len());
            out.extend(&1u32.to_le_bytes());
            out.extend(&(cipher.len() as u64).to_le_bytes());
            out.extend(cipher);
            Ok(out)
        }
    }
}
fn encode_raw_bytes_field(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let len = u64::try_from(bytes.len()).map_err(|_| Error::LengthMismatch)?;
    let _flags = DecodeFlagsGuard::enter(CONNECT_LAYOUT_FLAGS);
    let mut out = Vec::with_capacity(norito::core::len_prefix_len(bytes.len()) + bytes.len());
    norito::core::write_len_to_vec(&mut out, len);
    out.extend_from_slice(bytes);
    Ok(out)
}
fn encode_connect_ciphertext_payload(ciphertext: &ConnectCiphertextV1) -> Result<Vec<u8>, Error> {
    let mut body = Vec::new();
    let dir = encode_field(&ciphertext.dir)
        .map_err(|err| Error::Message(format!("ciphertext.dir: {err}")))?;
    body.extend(&(dir.len() as u64).to_le_bytes());
    body.extend(dir);
    let aead = encode_raw_bytes_field(&ciphertext.aead)
        .map_err(|err| Error::Message(format!("ciphertext.aead: {err}")))?;
    body.extend(&(aead.len() as u64).to_le_bytes());
    body.extend(aead);
    Ok(body)
}
fn encode_connect_frame_payload(frame: &ConnectFrameV1) -> Result<Vec<u8>, Error> {
    let mut payload = Vec::new();
    let sid = encode_field(&frame.sid).map_err(|err| Error::Message(format!("sid: {err}")))?;
    payload.extend(&(sid.len() as u64).to_le_bytes());
    payload.extend(sid);
    let dir = encode_field(&frame.dir).map_err(|err| Error::Message(format!("dir: {err}")))?;
    payload.extend(&(dir.len() as u64).to_le_bytes());
    payload.extend(dir);
    let seq = encode_field(&frame.seq).map_err(|err| Error::Message(format!("seq: {err}")))?;
    payload.extend(&(seq.len() as u64).to_le_bytes());
    payload.extend(seq);
    let kind = encode_frame_kind_payload(&frame.kind)
        .map_err(|err| Error::Message(format!("kind: {err}")))?;
    payload.extend(&(kind.len() as u64).to_le_bytes());
    payload.extend(kind);
    Ok(payload)
}
/// Encode a Connect frame without a Norito header using the canonical layout flags.
///
/// # Errors
/// Returns [`Error`] if serialization fails or the layout flags are invalid.
pub fn encode_connect_frame_bare(frame: &ConnectFrameV1) -> Result<Vec<u8>, Error> {
    encode_connect_frame_payload(frame)
}
/// Encode a Connect frame with a Norito header using the canonical layout flags.
///
/// # Errors
/// Returns [`Error`] if serialization fails or header framing cannot be generated.
pub fn encode_connect_frame_framed(frame: &ConnectFrameV1) -> Result<Vec<u8>, Error> {
    let payload = encode_connect_frame_payload(frame)?;
    norito::core::frame_bare_with_header_flags::<ConnectFrameV1>(&payload, CONNECT_LAYOUT_FLAGS)
}
/// Decode a bare (headerless) Connect frame using the canonical layout flags.
///
/// # Errors
/// Returns [`Error`] if decoding fails or the flags do not match the canonical layout.
pub fn decode_connect_frame_bare(bytes: &[u8]) -> Result<ConnectFrameV1, Error> {
    let _flags = DecodeFlagsGuard::enter(CONNECT_LAYOUT_FLAGS);
    decode_connect_frame_payload(bytes)
}
/// Decode a header-framed Connect frame using the canonical layout flags.
///
/// # Errors
/// Returns [`Error`] if decoding fails or the length prefix is inconsistent.
pub fn decode_connect_frame_framed(bytes: &[u8]) -> Result<ConnectFrameV1, Error> {
    let header_flags = *bytes.get(Header::SIZE - 1).ok_or(Error::LengthMismatch)?;
    ensure_connect_layout(header_flags)?;
    let view = norito::core::from_bytes_view(bytes)?;
    view.decode_exact_with::<ConnectFrameV1, _, _>(|payload| {
        let frame = decode_connect_frame_payload(payload)?;
        Ok((frame, payload.len()))
    })
}
/// Encode an encrypted Connect envelope with the canonical v1 Norito header.
///
/// # Errors
/// Returns [`Error`] if serialization fails or produces non-Connect layout flags.
pub fn encode_connect_envelope_framed(envelope: &EnvelopeV1) -> Result<Vec<u8>, Error> {
    let _flags = DecodeFlagsGuard::enter(CONNECT_LAYOUT_FLAGS);
    let (payload, flags) = norito::codec::encode_with_header_flags(envelope);
    ensure_connect_layout(flags)?;
    norito::core::frame_bare_with_header_flags::<EnvelopeV1>(&payload, CONNECT_LAYOUT_FLAGS)
}
/// Decode an encrypted Connect envelope with the canonical v1 Norito header.
///
/// # Errors
/// Returns [`Error`] if the header is missing, advertises non-Connect layout
/// flags, or the payload does not decode as [`EnvelopeV1`].
pub fn decode_connect_envelope_framed(bytes: &[u8]) -> Result<EnvelopeV1, Error> {
    let header_flags = *bytes.get(Header::SIZE - 1).ok_or(Error::LengthMismatch)?;
    ensure_connect_layout(header_flags)?;
    norito::core::decode_from_bytes::<EnvelopeV1>(bytes)
}
/// Authenticated P2P relay envelope for Connect frames.
///
/// The inner frame remains the canonical Connect frame; `ttl` bounds P2P
/// rebroadcast, and `mac` authenticates `frame` plus `ttl` with the session
/// relay key before Torii applies dedupe or sequence checks.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectRelayEnvelopeV1")]
pub struct ConnectRelayEnvelopeV1 {
    /// Connect frame being relayed.
    pub frame: ConnectFrameV1,
    /// Remaining relay hops.
    pub ttl: u8,
    /// HMAC-SHA256 tag over the canonical relay transcript.
    pub mac: [u8; 32],
}
/// Session metadata gossiped between Torii peers for Connect rendezvous.
///
/// The claim intentionally carries token authentication hashes, not raw role
/// or management tokens. The relay MAC key is shared with authenticated Iroha
/// P2P peers so they can verify and forward relay envelopes for this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectSessionClaimV1")]
pub struct ConnectSessionClaimV1 {
    /// Connect session identifier.
    pub sid: [u8; 32],
    /// Exact deployment identity for this session.
    pub network_id: NetworkId,
    /// ML-KEM-768 application encapsulation key committed by the canonical session id.
    pub app_pk: [u8; soranet_pq::MlKemSuite::MlKem768.public_key_len()],
    /// Fresh nonce committed by the canonical session id.
    pub nonce: [u8; 16],
    /// Hash authorizing the application role's one-time token.
    pub token_app_hash: [u8; 32],
    /// Hash authorizing the wallet role's one-time token.
    pub token_wallet_hash: [u8; 32],
    /// Hash authorizing the stable management token.
    pub token_management_hash: [u8; 32],
    /// Relay MAC key used to authenticate P2P relay envelopes.
    pub relay_mac_key: [u8; 32],
    /// Canonical approval-preimage binding for the session relay token.
    pub relay_auth_hash: [u8; 32],
    /// Wall-clock expiry timestamp in Unix milliseconds.
    pub expires_at_ms: u64,
}
/// Notification that a one-time Connect role token was consumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectSessionRoleConsumedV1")]
pub struct ConnectSessionRoleConsumedV1 {
    /// Connect session identifier.
    pub sid: [u8; 32],
    /// Role whose one-time token was consumed.
    pub role: Role,
}
/// Notification that a Connect session was terminated on a Torii peer.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectSessionTerminatedV1")]
pub struct ConnectSessionTerminatedV1 {
    /// Connect session identifier.
    pub sid: [u8; 32],
    /// Stable machine-readable termination reason.
    pub reason: String,
}
/// Versioned Connect control-plane message carried over Iroha P2P.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref, clippy::large_enum_variant)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectP2pMessageV1")]
pub enum ConnectP2pMessageV1 {
    /// Authenticated frame relay envelope.
    RelayEnvelope(ConnectRelayEnvelopeV1),
    /// Session claim enabling multi-Torii rendezvous.
    SessionClaim(ConnectSessionClaimV1),
    /// Consumed one-time role token notification.
    RoleConsumed(ConnectSessionRoleConsumedV1),
    /// Session termination notification.
    SessionTerminated(ConnectSessionTerminatedV1),
}
#[cfg(test)]
mod signature_tests {
    use super::*;
    use iroha_crypto::KeyPair;
    const SMALL_ORDER_R: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_R: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    #[test]
    fn ed25519_helper_maps_bytes() {
        let key_pair = KeyPair::try_from_seed(vec![0x44; 32], Algorithm::Ed25519)
            .expect("Connect signature fixture keypair");
        let signature =
            Signature::try_new(key_pair.private_key(), b"iroha-connect-wallet-signature")
                .expect("Connect signature fixture signs");
        let sig = WalletSignatureV1::from_algorithm_bytes(Algorithm::Ed25519, signature.payload())
            .expect("ed25519 helper");
        assert_eq!(sig.algorithm, Algorithm::Ed25519);
        assert_eq!(sig.bytes(), signature.payload());
    }
    #[test]
    fn ed25519_helper_rejects_malformed_signature_r() {
        let key_pair = KeyPair::try_from_seed(vec![0x45; 32], Algorithm::Ed25519)
            .expect("Connect malformed signature fixture keypair");
        let signature =
            Signature::try_new(key_pair.private_key(), b"iroha-connect-wallet-signature")
                .expect("Connect malformed signature fixture signs");
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_R),
            ("noncanonical", NONCANONICAL_R),
        ] {
            let mut malformed = signature.payload().to_vec();
            malformed[..32].copy_from_slice(&replacement_r);
            assert!(
                WalletSignatureV1::from_algorithm_bytes(Algorithm::Ed25519, &malformed).is_none(),
                "{label} Ed25519 signature R must fail at the Connect boundary"
            );
        }
    }
}
/// Message direction between roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, Hash)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::Dir")]
pub enum Dir {
    /// From application to wallet.
    AppToWallet,
    /// From wallet to application.
    WalletToApp,
}
/// Role of a WebSocket endpoint in a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::Role")]
pub enum Role {
    /// Decentralized application (dApp) role.
    App,
    /// Wallet role.
    Wallet,
}
/// Canonical layout flags for Connect Norito payloads.
///
/// Connect sticks to the AoS/default Norito layout (no packed structs, packed sequences, or compact
/// lengths). Enum tags stay on the default 32‑bit little‑endian discriminant emitted by
/// `norito::derive` (see `Dir`/`Role` optimisations in the derive helper).
pub const CONNECT_LAYOUT_FLAGS: u8 = 0;
fn read_len(body: &[u8], offset: &mut usize) -> Result<usize, Error> {
    let start = *offset;
    let end = start.checked_add(8).ok_or(Error::LengthMismatch)?;
    if end > body.len() {
        return Err(Error::LengthMismatch);
    }
    let len = usize::try_from(u64::from_le_bytes(body[start..end].try_into().unwrap()))
        .expect("connect frame length fits in usize");
    *offset = end;
    Ok(len)
}
fn read_slice(body: &[u8], offset: usize, len: usize) -> Result<&[u8], Error> {
    let end = offset.checked_add(len).ok_or(Error::LengthMismatch)?;
    if end > body.len() {
        return Err(Error::LengthMismatch);
    }
    Ok(&body[offset..end])
}
fn decode_field_with_len<T: Decode + Encode>(
    body: &[u8],
    offset: &mut usize,
    len: usize,
    label: &'static str,
) -> Result<T, Error> {
    let slice = read_slice(body, *offset, len)?;
    let _flags = DecodeFlagsGuard::enter(CONNECT_LAYOUT_FLAGS);
    let (value, used) = norito::core::decode_field_canonical::<T>(slice)
        .map_err(|err| Error::Message(format!("{label} decode failed: {err}")))?;
    if used != len {
        return Err(Error::Message(format!(
            "{label} length mismatch: expected {len} used {used}"
        )));
    }
    *offset = offset.checked_add(used).ok_or(Error::LengthMismatch)?;
    Ok(value)
}
#[allow(clippy::too_many_lines)]
fn decode_connect_control_payload(bytes: &[u8]) -> Result<(ConnectControlV1, usize), Error> {
    if bytes.len() < 12 {
        return Err(Error::LengthMismatch);
    }
    let tag = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    let payload_len = usize::try_from(u64::from_le_bytes(bytes[4..12].try_into().unwrap()))
        .expect("connect payload length fits in usize");
    let body_start = 12usize;
    let body_end = body_start
        .checked_add(payload_len)
        .ok_or(Error::LengthMismatch)?;
    if body_end > bytes.len() {
        return Err(Error::LengthMismatch);
    }
    let body = &bytes[body_start..body_end];
    let mut offset = 0usize;
    let control = match tag {
        0 => {
            let app_pk_len = read_len(body, &mut offset)?;
            let app_pk: AppPublicKey = read_slice(body, offset, app_pk_len)?
                .try_into()
                .map_err(|_| Error::LengthMismatch)?;
            offset += app_pk_len;
            soranet_pq::MlKemSuite::MlKem768
                .validate_public_key(&app_pk)
                .map_err(|error| Error::Message(error.to_string()))?;
            let app_meta_len = read_len(body, &mut offset)?;
            let app_meta = decode_field_with_len::<Option<AppMeta>>(
                body,
                &mut offset,
                app_meta_len,
                "app_meta",
            )?;
            let constraints_len = read_len(body, &mut offset)?;
            let constraints = decode_field_with_len::<Constraints>(
                body,
                &mut offset,
                constraints_len,
                "constraints",
            )?;
            let permissions_len = read_len(body, &mut offset)?;
            let permissions = decode_field_with_len::<Option<PermissionsV1>>(
                body,
                &mut offset,
                permissions_len,
                "permissions",
            )?;
            ConnectControlV1::Open {
                app_pk,
                app_meta,
                constraints,
                permissions,
            }
        }
        1 => {
            let wallet_ct_len = read_len(body, &mut offset)?;
            let wallet_ct: WalletCiphertext = read_slice(body, offset, wallet_ct_len)?
                .try_into()
                .map_err(|_| Error::LengthMismatch)?;
            offset += wallet_ct_len;
            soranet_pq::MlKemSuite::MlKem768
                .validate_ciphertext(&wallet_ct)
                .map_err(|error| Error::Message(error.to_string()))?;
            let account_id_len = read_len(body, &mut offset)?;
            let account_id =
                decode_field_with_len::<String>(body, &mut offset, account_id_len, "account_id")?;
            let account_public_key_len = read_len(body, &mut offset)?;
            let account_public_key = decode_field_with_len::<PublicKey>(
                body,
                &mut offset,
                account_public_key_len,
                "account_public_key",
            )?;
            let permissions_len = read_len(body, &mut offset)?;
            let permissions = decode_field_with_len::<Option<PermissionsV1>>(
                body,
                &mut offset,
                permissions_len,
                "permissions",
            )?;
            let proof_len = read_len(body, &mut offset)?;
            let proof = decode_field_with_len::<Option<SignInProofV1>>(
                body,
                &mut offset,
                proof_len,
                "proof",
            )?;
            let sig_wallet_len = read_len(body, &mut offset)?;
            let sig_wallet = decode_field_with_len::<WalletSignatureV1>(
                body,
                &mut offset,
                sig_wallet_len,
                "sig_wallet",
            )?;
            ConnectControlV1::Approve {
                wallet_ct,
                account_id,
                account_public_key,
                permissions,
                proof,
                sig_wallet,
            }
        }
        2 => {
            let code_len = read_len(body, &mut offset)?;
            let code = decode_field_with_len::<u16>(body, &mut offset, code_len, "code")?;
            let code_id_len = read_len(body, &mut offset)?;
            let code_id =
                decode_field_with_len::<String>(body, &mut offset, code_id_len, "code_id")?;
            let reason_len = read_len(body, &mut offset)?;
            let reason = decode_field_with_len::<String>(body, &mut offset, reason_len, "reason")?;
            ConnectControlV1::Reject {
                code,
                code_id,
                reason,
            }
        }
        3 => {
            let who_len = read_len(body, &mut offset)?;
            let who = decode_field_with_len::<Role>(body, &mut offset, who_len, "who")?;
            let code_len = read_len(body, &mut offset)?;
            let code = decode_field_with_len::<u16>(body, &mut offset, code_len, "code")?;
            let reason_len = read_len(body, &mut offset)?;
            let reason = decode_field_with_len::<String>(body, &mut offset, reason_len, "reason")?;
            let retryable_len = read_len(body, &mut offset)?;
            let retryable =
                decode_field_with_len::<bool>(body, &mut offset, retryable_len, "retryable")?;
            ConnectControlV1::Close {
                who,
                code,
                reason,
                retryable,
            }
        }
        4 => {
            let nonce_len = read_len(body, &mut offset)?;
            let nonce = decode_field_with_len::<u64>(body, &mut offset, nonce_len, "nonce")?;
            ConnectControlV1::Ping { nonce }
        }
        5 => {
            let nonce_len = read_len(body, &mut offset)?;
            let nonce = decode_field_with_len::<u64>(body, &mut offset, nonce_len, "nonce")?;
            ConnectControlV1::Pong { nonce }
        }
        6 => {
            let event_len = read_len(body, &mut offset)?;
            let event =
                decode_field_with_len::<ServerEventV1>(body, &mut offset, event_len, "event")?;
            ConnectControlV1::ServerEvent { event }
        }
        _ => {
            let tag_u8 = u8::try_from(tag).unwrap_or(u8::MAX);
            return Err(Error::invalid_tag("ConnectControlV1", tag_u8));
        }
    };
    if offset != payload_len {
        return Err(Error::Message(format!(
            "ConnectControlV1 length mismatch: expected {payload_len} used {offset}"
        )));
    }
    Ok((control, body_end))
}
fn decode_frame_kind_payload(bytes: &[u8]) -> Result<(FrameKind, usize), Error> {
    if bytes.len() < 4 {
        return Err(Error::LengthMismatch);
    }
    let tag = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if tag == 0 {
        if bytes.len() < 12 {
            return Err(Error::LengthMismatch);
        }
        let len = usize::try_from(u64::from_le_bytes(bytes[4..12].try_into().unwrap()))
            .expect("connect payload length fits in usize");
        let body_start = 12usize;
        let body_end = body_start.checked_add(len).ok_or(Error::LengthMismatch)?;
        if body_end > bytes.len() {
            return Err(Error::LengthMismatch);
        }
        let (ctrl, used) = decode_connect_control_payload(&bytes[body_start..body_end])?;
        if used != len {
            return Err(Error::Message(format!(
                "FrameKind::Control length mismatch: expected {len} used {used}"
            )));
        }
        return Ok((FrameKind::Control(ctrl), body_end));
    } else if tag == 1 {
        if bytes.len() < 12 {
            return Err(Error::LengthMismatch);
        }
        let len = usize::try_from(u64::from_le_bytes(bytes[4..12].try_into().unwrap()))
            .expect("connect payload length fits in usize");
        let body_start = 12usize;
        let body_end = body_start.checked_add(len).ok_or(Error::LengthMismatch)?;
        if body_end > bytes.len() {
            return Err(Error::LengthMismatch);
        }
        let (cipher, used) = decode_connect_ciphertext_payload(&bytes[body_start..body_end])?;
        if used != len {
            return Err(Error::Message(format!(
                "FrameKind::Ciphertext length mismatch: expected {len} used {used}"
            )));
        }
        return Ok((FrameKind::Ciphertext(cipher), body_end));
    }
    let tag_u8 = u8::try_from(tag).unwrap_or(u8::MAX);
    Err(Error::invalid_tag("FrameKind", tag_u8))
}
fn decode_raw_bytes_field(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let _flags = DecodeFlagsGuard::enter(CONNECT_LAYOUT_FLAGS);
    let (len, used) = norito::core::read_len_from_slice(bytes)?;
    let end = used.checked_add(len).ok_or(Error::LengthMismatch)?;
    if end != bytes.len() {
        return Err(Error::Message(format!(
            "raw bytes length mismatch: expected {end} available={}",
            bytes.len()
        )));
    }
    Ok(bytes[used..end].to_vec())
}
fn decode_connect_ciphertext_payload(bytes: &[u8]) -> Result<(ConnectCiphertextV1, usize), Error> {
    let mut offset = 0usize;
    let dir_len = read_len(bytes, &mut offset)?;
    let dir = decode_field_with_len::<Dir>(bytes, &mut offset, dir_len, "ciphertext.dir")?;
    let aead_len = read_len(bytes, &mut offset)?;
    let aead_slice = read_slice(bytes, offset, aead_len)?;
    let aead = decode_raw_bytes_field(aead_slice)?;
    offset = offset.checked_add(aead_len).ok_or(Error::LengthMismatch)?;
    if offset != bytes.len() {
        return Err(Error::Message(format!(
            "ConnectCiphertextV1 length mismatch: used={offset} available={}",
            bytes.len()
        )));
    }
    Ok((ConnectCiphertextV1 { dir, aead }, offset))
}
fn decode_connect_frame_payload(bytes: &[u8]) -> Result<ConnectFrameV1, Error> {
    let mut offset = 0usize;
    let sid_len = read_len(bytes, &mut offset)?;
    let sid = decode_field_with_len::<[u8; 32]>(bytes, &mut offset, sid_len, "sid")?;
    let dir_len = read_len(bytes, &mut offset)?;
    let dir = decode_field_with_len::<Dir>(bytes, &mut offset, dir_len, "dir")?;
    let seq_len = read_len(bytes, &mut offset)?;
    let seq = decode_field_with_len::<u64>(bytes, &mut offset, seq_len, "seq")?;
    let kind_len = read_len(bytes, &mut offset)?;
    let kind_slice = read_slice(bytes, offset, kind_len)?;
    let (kind, used_kind) = decode_frame_kind_payload(kind_slice)?;
    if used_kind != kind_len {
        return Err(Error::Message(format!(
            "FrameKind length mismatch: expected {kind_len} used {used_kind}"
        )));
    }
    offset = offset.checked_add(used_kind).ok_or(Error::LengthMismatch)?;
    if offset != bytes.len() {
        return Err(Error::Message(format!(
            "ConnectFrameV1 length mismatch: used={offset} available={}",
            bytes.len()
        )));
    }
    Ok(ConnectFrameV1 {
        sid,
        dir,
        seq,
        kind,
    })
}
/// Top‑level frame routed over P2P and delivered over WS.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectFrameV1")]
pub struct ConnectFrameV1 {
    /// 32‑byte session identifier.
    pub sid: [u8; 32],
    /// Logical direction of the message.
    pub dir: Dir,
    /// Monotonic per‑direction sequence number starting from 1 for each sender. Server events use a
    /// separate server-side sequence and do not advance app/wallet ciphertext sequencing.
    pub seq: u64,
    /// Frame payload: control or encrypted content.
    pub kind: FrameKind,
}
/// Payload of a [`ConnectFrameV1`].
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::large_enum_variant)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::FrameKind")]
pub enum FrameKind {
    /// Unencrypted control messages needed to establish a secure channel.
    Control(ConnectControlV1),
    /// Encrypted application payload.
    Ciphertext(ConnectCiphertextV1),
}
/// Unencrypted control messages exchanged during session setup and lifecycle.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectControlV1")]
pub enum ConnectControlV1 {
    /// Open a session from the application side (minimal plaintext).
    Open {
        /// Application ephemeral ML-KEM-768 encapsulation key.
        app_pk: [u8; soranet_pq::MlKemSuite::MlKem768.public_key_len()],
        /// Optional application metadata for display.
        app_meta: Option<AppMeta>,
        /// Exact deployment constraints enforced before approval.
        constraints: Constraints,
        /// Requested permissions/namespaces. Wallet may narrow in Approve.
        permissions: Option<PermissionsV1>,
    },
    /// Approve the session from the wallet side.
    Approve {
        /// Wallet ML-KEM-768 encapsulation ciphertext.
        wallet_ct: [u8; soranet_pq::MlKemSuite::MlKem768.ciphertext_len()],
        /// Wallet account identifier (canonical I105 string).
        account_id: String,
        /// The single-key account's public key. `AccountId::new` of it must be
        /// `account_id`, and its algorithm must be `sig_wallet`'s
        /// (`specs/account_id_commitment.md` section 6.4). The approval
        /// preimage carries its canonical Norito frame, never these field
        /// bytes.
        account_public_key: PublicKey,
        /// Accepted (possibly narrowed) permissions/namespaces.
        permissions: Option<PermissionsV1>,
        /// Optional sign‑in proof fields (SIWE‑like) bound into the signature.
        proof: Option<SignInProofV1>,
        /// Detached signature by the wallet's account key over the approval message.
        /// Carries the algorithm so verifiers can interpret the payload.
        sig_wallet: WalletSignatureV1,
    },
    /// Reject the session from the wallet side.
    Reject {
        /// Stable numeric code.
        code: u16,
        /// Stable identifier (`UPPER_SNAKE`); e.g., "UNAUTHORIZED", "`USER_DENIED`".
        code_id: String,
        /// Human‑readable reason string.
        reason: String,
    },
    /// Close the session (either side).
    Close {
        /// Who initiated the close.
        who: Role,
        /// Implementation‑defined close code.
        code: u16,
        /// Human‑readable reason string.
        reason: String,
        /// Whether the client may retry automatically.
        retryable: bool,
    },
    /// Liveness probe.
    Ping {
        /// Opaque nonce used to correlate Ping/Pong pairs.
        nonce: u64,
    },
    /// Liveness reply.
    Pong {
        /// Opaque nonce echoed back from the corresponding Ping.
        nonce: u64,
    },
    /// Server-initiated event delivered over the plaintext control channel.
    ServerEvent {
        /// Event payload carrying ledger updates or diagnostics.
        event: ServerEventV1,
    },
}
/// AEAD ciphertext envelope (end‑to‑end encrypted between app and wallet).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectCiphertextV1")]
pub struct ConnectCiphertextV1 {
    /// Direction this ciphertext is intended for (binds to per‑direction key/nonce).
    pub dir: Dir,
    /// AEAD payload (ciphertext + tag), format defined by the chosen cipher.
    ///
    /// The current format enforces `Envelope.seq == frame.seq`; nonces are derived
    /// from the same contiguous sequence (direction-specific). Implementations must
    /// require this direction to equal the outer frame direction and bind the outer
    /// header (version, sid, dir, seq, kind) via AEAD AAD.
    pub aead: Vec<u8>,
}
/// Plaintext envelope carried inside the AEAD for replay protection and routing.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::EnvelopeV1")]
pub struct EnvelopeV1 {
    /// Monotonic sequence matching the outer frame `seq`.
    pub seq: u64,
    /// Application payload.
    pub payload: ConnectPayloadV1,
}
// Strict bare decode is provided by norito_derive when annotated with
// `#[norito(decode_from_slice)]` on the container types above.
/// Minimal encrypted payload set for v1.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ConnectPayloadV1")]
pub enum ConnectPayloadV1 {
    /// Encrypted control messages post-approval (e.g., Close/Reject).
    Control(ControlAfterKeyV1),
    /// Request the wallet to sign opaque bytes under a domain separation tag.
    ///
    /// The wallet signs the off-chain envelope of `domain_tag` and `bytes`
    /// (`iroha_data_model::account::signing_key`) with the account's off-chain signing key,
    /// never the bare bytes with its transaction key (`connect_sdk::sign_raw_request`).
    SignRequestRaw {
        /// Domain separation tag, shown in the prompt and bound into the signed envelope.
        domain_tag: String,
        /// Opaque bytes to sign inside the envelope.
        bytes: Vec<u8>,
    },
    /// Request the wallet to sign a canonical Iroha transaction payload.
    SignRequestTx {
        /// Canonical transaction payload bytes to be signed by the wallet.
        tx_bytes: Vec<u8>,
    },
    /// Successful signing result.
    SignResultOk {
        /// Detached signature along with its algorithm identifier.
        signature: WalletSignatureV1,
    },
    /// Error during signing or user rejection.
    SignResultErr {
        /// Stable error code string.
        code: String,
        /// Human‑readable message.
        message: String,
    },
    /// Optional UX prompt for display on the wallet.
    DisplayRequest {
        /// Title text.
        title: String,
        /// Body/description text.
        body: String,
    },
}
/// Control messages that must be encrypted after key establishment.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ControlAfterKeyV1")]
pub enum ControlAfterKeyV1 {
    /// Close the established session (encrypted control).
    ///
    /// Mirrors [`ConnectControlV1::Close`] but must be sent over the encrypted channel
    /// after key establishment to avoid leaking metadata over plaintext.
    Close {
        /// Who initiated the close (app or wallet).
        who: Role,
        /// Implementation‑defined close code for diagnostics/analytics.
        code: u16,
        /// Human‑readable reason string suitable for logs or UI.
        reason: String,
        /// Whether the client may attempt an automatic retry/reconnect.
        retryable: bool,
    },
    /// Reject a request or abort a session (encrypted control).
    ///
    /// Used for post‑approval errors, policy violations, or user actions that
    /// should be communicated securely after the channel is established.
    Reject {
        /// Stable numeric code describing the class of rejection.
        code: u16,
        /// Stable identifier (`UPPER_SNAKE`), e.g., "UNAUTHORIZED", "`USER_DENIED`".
        code_id: String,
        /// Human‑readable reason text for display or logs.
        reason: String,
    },
}
/// Optional application metadata for display.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::AppMeta")]
pub struct AppMeta {
    /// Application display name.
    pub name: String,
    /// Optional homepage URL.
    pub url: Option<String>,
    /// Optional icon hash (algorithm‑qualified, e.g., blake2b:... ).
    pub icon_hash: Option<String>,
}
/// Server-to-client events that do not require encryption.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::ServerEventV1")]
pub enum ServerEventV1 {
    /// Deterministic block proof payload for light clients.
    BlockProofs {
        /// Block height.
        height: u64,
        /// Hex-encoded transaction entry hash.
        entry_hash: String,
        /// Norito JSON representation of `BlockProofs`.
        proofs_json: String,
    },
}
/// Session constraints advertised by the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::Constraints")]
pub struct Constraints {
    /// Exact target deployment identity derived from its genesis block.
    pub network_id: NetworkId,
}
/// Requested/accepted permissions (WalletConnect‑style namespaces).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::PermissionsV1")]
pub struct PermissionsV1 {
    /// Allowed methods/payload kinds (upper‑snake or dotted paths).
    /// Examples: `SIGN_REQUEST_RAW`, `SIGN_REQUEST_TX`, `DISPLAY_REQUEST`.
    pub methods: Vec<String>,
    /// Allowed unsolicited events the app may emit for display.
    pub events: Vec<String>,
    /// Optional resource identifiers for scoping (e.g., accounts, domains).
    pub resources: Option<Vec<String>>,
}
/// Optional sign‑in proof (akin to SIWE), carried in Approve.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(decode_from_slice)]
#[allow(clippy::size_of_ref)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::connect::SignInProofV1")]
pub struct SignInProofV1 {
    /// App domain (host) expected by the wallet.
    pub domain: String,
    /// URI of the requesting dApp.
    pub uri: String,
    /// Human‑readable statement/purpose.
    pub statement: String,
    /// RFC 3339/ISO‑8601 issued‑at timestamp.
    pub issued_at: String,
    /// Unique nonce provided by the dApp to prevent replay.
    pub nonce: String,
}
/// Top-level Connect P2P control-plane message.
pub type ConnectP2pMessage = ConnectP2pMessageV1;
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf, PublicKey};
    use iroha_data_model::{account::AccountId, block::BlockHeader};
    use iroha_model_base::domain::DomainId;
    use norito::core::Error;
    use rand::{RngExt, SeedableRng};
    fn test_network_id(label: &[u8]) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            label,
        )))
    }
    fn sample_open_frame() -> ConnectFrameV1 {
        let sid = [0xAB; 32];
        ConnectFrameV1 {
            sid,
            dir: Dir::AppToWallet,
            seq: 1,
            kind: FrameKind::Control(ConnectControlV1::Open {
                app_pk: [1; 1184],
                app_meta: Some(AppMeta {
                    name: "DemoApp".into(),
                    url: Some("https://example.org".into()),
                    icon_hash: None,
                }),
                constraints: Constraints {
                    network_id: test_network_id(b"connect-testnet-genesis"),
                },
                permissions: Some(PermissionsV1 {
                    methods: vec!["SIGN_REQUEST_RAW".into(), "SIGN_REQUEST_TX".into()],
                    events: vec!["DISPLAY_REQUEST".into()],
                    resources: None,
                }),
            }),
        }
    }
    fn sample_approve_frame() -> ConnectFrameV1 {
        let sid = [0xCD; 32];
        ConnectFrameV1 {
            sid,
            dir: Dir::WalletToApp,
            seq: 2,
            kind: FrameKind::Control(sample_approve_control()),
        }
    }
    #[test]
    fn read_slice_bounds_check() {
        let body = [10u8, 20, 30, 40];
        let slice = read_slice(&body, 1, 2).expect("slice");
        assert_eq!(slice, &[20, 30]);
        assert!(matches!(
            read_slice(&body, 3, 2),
            Err(Error::LengthMismatch)
        ));
    }
    fn sample_reject_frame() -> ConnectFrameV1 {
        let sid = [0xEF; 32];
        ConnectFrameV1 {
            sid,
            dir: Dir::AppToWallet,
            seq: 3,
            kind: FrameKind::Control(ConnectControlV1::Reject {
                code: 401,
                code_id: "UNAUTHORIZED".into(),
                reason: "bad key".into(),
            }),
        }
    }
    fn sample_approve_control() -> ConnectControlV1 {
        let domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain parses");
        let public_key: PublicKey =
            "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
                .parse()
                .expect("public key parses");
        let _ = domain;
        let account_id = AccountId::new(public_key.clone()).to_string();
        ConnectControlV1::Approve {
            wallet_ct: [0x42; 1088],
            account_id,
            account_public_key: public_key,
            permissions: None,
            proof: Some(SignInProofV1 {
                domain: "example.org".into(),
                uri: "https://example.org".into(),
                statement: "Sign in".into(),
                issued_at: "2025-01-01T00:00:00Z".into(),
                nonce: "abc".into(),
            }),
            sig_wallet: WalletSignatureV1::new(
                Algorithm::Ed25519,
                Signature::try_from_bytes(&[9u8; 64])
                    .expect("Connect approve fixture signature is non-empty and nonzero"),
            ),
        }
    }
    #[test]
    fn wallet_signature_from_ed25519_bytes_rejects_inert_payload() {
        assert!(
            WalletSignatureV1::from_algorithm_bytes(Algorithm::Ed25519, &[0u8; 64]).is_none(),
            "all-zero wallet signatures must fail at the Connect boundary"
        );
        assert!(
            WalletSignatureV1::from_algorithm_bytes(Algorithm::Ed25519, &[]).is_none(),
            "empty wallet signatures must fail at the Connect boundary"
        );
    }
    #[test]
    fn archived_alignments_are_natural() {
        assert!(norito::core::archived_payload_align::<ConnectFrameV1>() >= 8);
        assert!(norito::core::archived_payload_align::<FrameKind>() >= 4);
        assert!(norito::core::archived_payload_align::<ConnectControlV1>() >= 4);
    }
    #[test]
    fn frame_kind_roundtrip_header_framed() -> Result<(), Error> {
        let fk = FrameKind::Control(sample_approve_control());
        let payload = encode_frame_kind_payload(&fk)?;
        let framed = norito::core::frame_bare_with_header_flags::<FrameKind>(
            &payload,
            CONNECT_LAYOUT_FLAGS,
        )?;
        let view = norito::core::from_bytes_view(&framed)?;
        let decoded = view.decode_exact_with::<FrameKind, _, _>(decode_frame_kind_payload)?;
        assert_eq!(decoded, fk);
        Ok(())
    }
    #[test]
    fn frame_kind_roundtrip_payload_decode() {
        let fk = FrameKind::Control(ConnectControlV1::Ping { nonce: 7 });
        let payload = encode_frame_kind_payload(&fk).expect("encode");
        let framed =
            norito::core::frame_bare_with_header_flags::<FrameKind>(&payload, CONNECT_LAYOUT_FLAGS)
                .expect("frame payload");
        assert_eq!(framed[Header::SIZE - 1], CONNECT_LAYOUT_FLAGS);
        let (decoded, used) = decode_frame_kind_payload(&payload).expect("decode payload");
        assert_eq!(used, payload.len());
        assert_eq!(decoded, fk);
    }
    #[test]
    fn connect_control_roundtrip_header() {
        let ctrl = sample_approve_control();
        let payload = encode_connect_control_payload(&ctrl).expect("encode control");
        let framed = norito::core::frame_bare_with_header_flags::<ConnectControlV1>(
            &payload,
            CONNECT_LAYOUT_FLAGS,
        )
        .expect("frame control");
        let view = norito::core::from_bytes_view(&framed).expect("view");
        let decoded = view
            .decode_exact_with::<ConnectControlV1, _, _>(decode_connect_control_payload)
            .expect("decode control");
        assert_eq!(decoded, ctrl);
    }
    #[test]
    fn array_encoding_layout() {
        let arr = [0xABu8; 32];
        let framed = norito::to_bytes(&arr).expect("encode array");
        let view = norito::core::from_bytes_view(&framed).expect("view");
        let decoded_field = view
            .decode_exact_with::<[u8; 32], _, _>(norito::core::decode_field_canonical::<[u8; 32]>)
            .expect("field decode");
        assert_eq!(decoded_field, arr);
        let decoded: [u8; 32] = norito::decode_from_bytes(&framed).expect("decode");
        assert_eq!(decoded, arr);
    }
    #[test]
    fn open_frame_roundtrip_framed() {
        let frame = sample_open_frame();
        let bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        assert_eq!(bytes[Header::SIZE - 1], CONNECT_LAYOUT_FLAGS);
        let decoded = decode_connect_frame_framed(&bytes).expect("decode framed");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn ciphertext_envelope_roundtrip() {
        let env = EnvelopeV1 {
            seq: 42,
            payload: ConnectPayloadV1::SignRequestRaw {
                domain_tag: "iroha-connect|test".into(),
                bytes: vec![1, 2, 3, 4],
            },
        };
        let buf = encode_connect_envelope_framed(&env).expect("encode");
        assert_eq!(buf[Header::SIZE - 1], CONNECT_LAYOUT_FLAGS);
        let back = decode_connect_envelope_framed(&buf).expect("decode framed");
        assert_eq!(env, back);
    }
    #[test]
    fn framed_decoders_restore_the_callers_layout_context() {
        let frame = sample_open_frame();
        let frame_bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        let envelope = EnvelopeV1 {
            seq: 42,
            payload: ConnectPayloadV1::SignRequestRaw {
                domain_tag: "iroha-connect|state-restoration".into(),
                bytes: vec![1, 2, 3, 4],
            },
        };
        let envelope_bytes = encode_connect_envelope_framed(&envelope).expect("encode envelope");
        // Any supported ambient layout other than Connect's own exposes a leaked guard.
        let ambient_flags = norito::core::header_flags::COMPACT_LEN;
        let _ambient = DecodeFlagsGuard::enter(ambient_flags);
        let before = norito::core::effective_decode_flags();
        assert_eq!(before, Some(ambient_flags));
        assert_eq!(
            decode_connect_frame_framed(&frame_bytes).expect("decode framed"),
            frame
        );
        assert_eq!(norito::core::effective_decode_flags(), before);
        assert_eq!(
            decode_connect_envelope_framed(&envelope_bytes).expect("decode envelope"),
            envelope
        );
        assert_eq!(
            norito::core::effective_decode_flags(),
            before,
            "Connect decoders must not leak their layout into the next protocol decode"
        );
    }
    #[test]
    fn ciphertext_envelope_rejects_non_connect_flags() {
        let env = EnvelopeV1 {
            seq: 42,
            payload: ConnectPayloadV1::SignRequestRaw {
                domain_tag: "iroha-connect|test".into(),
                bytes: vec![1, 2, 3, 4],
            },
        };
        let mut buf = encode_connect_envelope_framed(&env).expect("encode");
        buf[Header::SIZE - 1] = norito::core::header_flags::COMPACT_LEN;
        assert!(decode_connect_envelope_framed(&buf).is_err());
    }
    /// The Approve body, split into its length-prefixed fields.
    fn approve_body_fields(control: &ConnectControlV1) -> Vec<Vec<u8>> {
        let payload = encode_connect_control_payload(control).expect("encode control");
        assert_eq!(u32::from_le_bytes(payload[0..4].try_into().unwrap()), 1);
        let body = &payload[12..];
        let mut fields = Vec::new();
        let mut offset = 0;
        while offset < body.len() {
            let len = usize::try_from(u64::from_le_bytes(
                body[offset..offset + 8].try_into().unwrap(),
            ))
            .unwrap();
            fields.push(body[offset + 8..offset + 8 + len].to_vec());
            offset += 8 + len;
        }
        fields
    }
    /// Rebuilds an Approve control payload from its fields.
    fn approve_payload_from_fields(fields: &[Vec<u8>]) -> Vec<u8> {
        let mut body: Vec<u8> = Vec::new();
        for field in fields {
            body.extend(&(field.len() as u64).to_le_bytes());
            body.extend(field);
        }
        let mut payload = 1u32.to_le_bytes().to_vec();
        payload.extend(&(body.len() as u64).to_le_bytes());
        payload.extend(body);
        payload
    }
    #[test]
    fn approve_carries_the_account_public_key_after_the_account_id() {
        let ctrl = sample_approve_control();
        let ConnectControlV1::Approve {
            account_id,
            account_public_key,
            ..
        } = &ctrl
        else {
            unreachable!("sample is Approve")
        };
        let fields = approve_body_fields(&ctrl);
        // wallet_ct, account_id, account_public_key, permissions, proof, sig_wallet.
        assert_eq!(fields.len(), 6);
        assert_eq!(fields[1], encode_field(account_id).expect("account field"));
        assert_eq!(
            fields[2],
            encode_field(account_public_key).expect("key field")
        );
        // An Ed25519 key in Connect's zero-flag layout: the 8-byte element
        // count, then 33 elements (algorithm tag and 32 key bytes), each
        // behind its own 8-byte length (section 2.3).
        assert_eq!(fields[2].len(), 305);
        assert_eq!(fields[2].len(), 8 + 33 * (8 + 1));
        let (decoded, used) = decode_connect_control_payload(&approve_payload_from_fields(&fields))
            .expect("decode control");
        assert_eq!(
            used,
            12 + fields.iter().map(|field| 8 + field.len()).sum::<usize>()
        );
        assert_eq!(decoded, ctrl);
    }
    #[test]
    fn approve_with_a_key_that_is_not_canonical_does_not_decode() {
        let fields = approve_body_fields(&sample_approve_control());
        let key_field = &fields[2];
        let elements =
            |field: &[u8]| -> Vec<u8> { field[8..].chunks(9).map(|element| element[8]).collect() };
        let element_field = |elements: &[u8]| -> Vec<u8> {
            let mut field = (elements.len() as u64).to_le_bytes().to_vec();
            for byte in elements {
                field.extend(1u64.to_le_bytes());
                field.push(*byte);
            }
            field
        };
        let key = elements(key_field);
        assert_eq!(element_field(&key), *key_field, "the layout is understood");
        let refused = |key_bytes: &[u8]| {
            let mut tampered = fields.clone();
            tampered[2] = element_field(key_bytes);
            decode_connect_control_payload(&approve_payload_from_fields(&tampered))
                .expect_err("a non-canonical key never decodes")
        };
        // One Ed25519 key byte short, and one too many.
        refused(&key[..key.len() - 1]);
        let mut long = key.clone();
        long.push(0);
        refused(&long);
        // An algorithm tag that names no algorithm.
        let mut unknown = key.clone();
        unknown[0] = 0xff;
        refused(&unknown);
    }
    #[test]
    fn approve_frame_roundtrip_bare() {
        let frame = sample_approve_frame();
        let bytes = encode_connect_frame_bare(&frame).expect("encode bare");
        let decoded = decode_connect_frame_bare(&bytes).expect("decode bare");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn reject_frame_roundtrip_bare() {
        let frame = sample_reject_frame();
        let bytes = encode_connect_frame_bare(&frame).expect("encode bare");
        let decoded = decode_connect_frame_bare(&bytes).expect("decode bare");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn ping_frame_roundtrip_bare() {
        let frame = ConnectFrameV1 {
            sid: [0x33; 32],
            dir: Dir::WalletToApp,
            seq: 2,
            kind: FrameKind::Control(ConnectControlV1::Ping { nonce: 7 }),
        };
        let bytes = encode_connect_frame_bare(&frame).expect("encode bare");
        let decoded = decode_connect_frame_bare(&bytes).expect("decode bare");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn ciphertext_frame_roundtrip_bare() {
        let frame = ConnectFrameV1 {
            sid: [0x55; 32],
            dir: Dir::WalletToApp,
            seq: 9,
            kind: FrameKind::Ciphertext(ConnectCiphertextV1 {
                dir: Dir::WalletToApp,
                aead: (0u8..96).collect(),
            }),
        };
        let bytes = encode_connect_frame_bare(&frame).expect("encode bare");
        let decoded = decode_connect_frame_bare(&bytes).expect("decode bare");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn ciphertext_payload_uses_raw_aead_bytes() {
        let ciphertext = ConnectCiphertextV1 {
            dir: Dir::AppToWallet,
            aead: (0u8..96).collect(),
        };
        let payload = encode_connect_ciphertext_payload(&ciphertext).expect("encode ciphertext");
        let (decoded, used) =
            decode_connect_ciphertext_payload(&payload).expect("decode ciphertext");
        assert_eq!(used, payload.len());
        assert_eq!(decoded, ciphertext);
    }
    #[test]
    fn server_event_block_proof_roundtrip() {
        let frame = ConnectFrameV1 {
            sid: [9u8; 32],
            dir: Dir::AppToWallet,
            seq: 7,
            kind: FrameKind::Control(ConnectControlV1::ServerEvent {
                event: ServerEventV1::BlockProofs {
                    height: 5,
                    entry_hash: "ab12".into(),
                    proofs_json: r#"{"foo":"bar"}"#.into(),
                },
            }),
        };
        let bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        let decoded = decode_connect_frame_framed(&bytes).expect("decode framed");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn server_event_block_proof_roundtrip_bare() {
        let frame = ConnectFrameV1 {
            sid: [0x44; 32],
            dir: Dir::AppToWallet,
            seq: 8,
            kind: FrameKind::Control(ConnectControlV1::ServerEvent {
                event: ServerEventV1::BlockProofs {
                    height: 6,
                    entry_hash: "cd34".into(),
                    proofs_json: r#"{"baz":"qux"}"#.into(),
                },
            }),
        };
        let bytes = encode_connect_frame_bare(&frame).expect("encode bare");
        let decoded = decode_connect_frame_bare(&bytes).expect("decode bare");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn connect_frame_truncated_payload_returns_err() {
        let frame = sample_open_frame();
        let mut payload = encode_connect_frame_framed(&frame).expect("encode framed");
        payload.pop();
        let result = decode_connect_frame_framed(&payload);
        assert!(matches!(result, Err(Error::LengthMismatch)));
    }
    #[test]
    fn connect_frame_bare_invalid_field_length_returns_err() {
        let mut payload = Vec::new();
        payload.extend(&300u64.to_le_bytes());
        let result = decode_connect_frame_bare(&payload);
        assert!(matches!(result, Err(Error::LengthMismatch)));
    }
    #[test]
    fn frame_kind_invalid_tag_returns_err() {
        let mut payload = encode_frame_kind_payload(&FrameKind::Control(ConnectControlV1::Close {
            who: Role::Wallet,
            code: 900,
            reason: "shutdown".into(),
            retryable: true,
        }))
        .expect("encode");
        if let Some(byte) = payload.first_mut() {
            *byte = 0xFF;
        }
        let result = decode_frame_kind_payload(&payload);
        assert!(matches!(result, Err(Error::InvalidTag { .. })));
    }
    #[test]
    fn connect_control_invalid_tag_returns_err() {
        let mut payload =
            encode_connect_control_payload(&ConnectControlV1::Ping { nonce: 7 }).expect("encode");
        if let Some(byte) = payload.first_mut() {
            *byte = 0xFF;
        }
        let result = decode_connect_control_payload(&payload);
        assert!(matches!(result, Err(Error::InvalidTag { .. })));
    }
    #[test]
    fn framed_checksum_mismatch_returns_err() {
        let frame = ConnectFrameV1 {
            sid: [0x11; 32],
            dir: Dir::AppToWallet,
            seq: 9,
            kind: FrameKind::Control(ConnectControlV1::Ping { nonce: 7 }),
        };
        let mut bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        if let Some(last) = bytes.last_mut() {
            *last ^= 0xFF;
        }
        let result = decode_connect_frame_framed(&bytes);
        assert!(result.is_err());
    }
    #[test]
    fn framed_invalid_flags_rejected() {
        let frame = sample_open_frame();
        let mut bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        let idx = Header::SIZE - 1;
        bytes[idx] = 0x01; // retired PACKED_SEQ bit
        let result = decode_connect_frame_framed(&bytes);
        assert!(matches!(result, Err(Error::Message(_))));
    }
    #[test]
    fn truncated_headers_and_noise_fail_cleanly() {
        let frame = sample_open_frame();
        let bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        for cut in 0..Header::SIZE {
            assert!(decode_connect_frame_framed(&bytes[..cut]).is_err());
        }
        let mut rng = rand::rngs::StdRng::seed_from_u64(0xC0DE_C0DE);
        for _ in 0..32 {
            let len = rng.random_range(0..Header::SIZE + 8);
            let mut buf = vec![0u8; len];
            rng.fill(buf.as_mut_slice());
            let _ = decode_connect_frame_framed(&buf);
        }
    }
    #[test]
    fn framed_oversized_length_rejected() {
        const LENGTH_OFFSET: usize = 4 + 1 + 1 + 16 + 1;
        let frame = sample_open_frame();
        let mut bytes = encode_connect_frame_framed(&frame).expect("encode framed");
        bytes[LENGTH_OFFSET..LENGTH_OFFSET + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        let err = decode_connect_frame_framed(&bytes).expect_err("should reject oversize len");
        assert!(matches!(
            err,
            Error::ArchiveLengthExceeded { .. } | Error::LengthMismatch
        ));
    }
}

#[cfg(test)]
mod captured_frame_identity_tests {
    #[test]
    fn observed_declared_identities() {
        crate::captured_identity_tests::assert_bidirectional::<super::AppMeta>(
            "iroha_torii_shared::connect::AppMeta",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectCiphertextV1>(
            "iroha_torii_shared::connect::ConnectCiphertextV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectControlV1>(
            "iroha_torii_shared::connect::ConnectControlV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectFrameV1>(
            "iroha_torii_shared::connect::ConnectFrameV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectP2pMessageV1>(
            "iroha_torii_shared::connect::ConnectP2pMessageV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectPayloadV1>(
            "iroha_torii_shared::connect::ConnectPayloadV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectRelayEnvelopeV1>(
            "iroha_torii_shared::connect::ConnectRelayEnvelopeV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectSessionClaimV1>(
            "iroha_torii_shared::connect::ConnectSessionClaimV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectSessionRoleConsumedV1>(
            "iroha_torii_shared::connect::ConnectSessionRoleConsumedV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ConnectSessionTerminatedV1>(
            "iroha_torii_shared::connect::ConnectSessionTerminatedV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::Constraints>(
            "iroha_torii_shared::connect::Constraints",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ControlAfterKeyV1>(
            "iroha_torii_shared::connect::ControlAfterKeyV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::Dir>(
            "iroha_torii_shared::connect::Dir",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::EnvelopeV1>(
            "iroha_torii_shared::connect::EnvelopeV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::FrameKind>(
            "iroha_torii_shared::connect::FrameKind",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::PermissionsV1>(
            "iroha_torii_shared::connect::PermissionsV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::Role>(
            "iroha_torii_shared::connect::Role",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::ServerEventV1>(
            "iroha_torii_shared::connect::ServerEventV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SignInProofV1>(
            "iroha_torii_shared::connect::SignInProofV1",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::WalletSignatureV1>(
            "iroha_torii_shared::connect::WalletSignatureV1",
        );
    }
}
