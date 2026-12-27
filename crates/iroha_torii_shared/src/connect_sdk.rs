//! Iroha Connect SDK helpers: key derivation, AAD, sealing/opening frames.
use crate::connect::{
    AppPublicKey, ConnectCiphertextV1, ConnectFrameV1, ConnectPayloadV1, ConnectRelayEnvelopeV1,
    Constraints, Dir, EnvelopeV1, FrameKind, PermissionsV1, Role, SignInProofV1, WalletCiphertext,
    WalletSignatureV1, decode_connect_envelope_framed, encode_connect_envelope_framed,
};
use hkdf::Hkdf;
use soranet_pq::{MlKemError, MlKemKeyPair, MlKemSharedSecret, MlKemSuite};
const KEM: MlKemSuite = MlKemSuite::MlKem768;
use iroha_crypto::{
    PublicKey,
    blake2::{Blake2b, digest::consts::U32},
    encryption::{ChaCha20Poly1305, SymmetricEncryptor},
};
use iroha_data_model::{
    NetworkId,
    account::{
        AccountId,
        signing_key::{
            AccountSigningKeyV1, OffchainSignaturePurposeV1, OffchainSigningContextV1,
            OffchainSigningError,
        },
    },
};
use norito::codec::Encode;
use sha2::{Digest, Sha256};
/// Derive the canonical Connect session identifier for one exact deployment.
#[must_use]
pub fn derive_session_id(
    network_id: &NetworkId,
    app_pk: &AppPublicKey,
    nonce: &[u8; 16],
) -> [u8; 32] {
    let mut b2 = Blake2b::<U32>::new();
    b2.update(b"iroha-connect|sid|ml-kem-768|");
    b2.update(network_id.as_bytes());
    b2.update(app_pk);
    b2.update(nonce);
    b2.finalize().into()
}
/// Connect bearer-token class used for domain-separated token hashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// One-time application role token.
    App,
    /// One-time wallet role token.
    Wallet,
    /// Stable session management token.
    Management,
}
impl TokenKind {
    const fn label(self) -> &'static [u8] {
        match self {
            Self::App => b"app",
            Self::Wallet => b"wallet",
            Self::Management => b"management",
        }
    }
}
/// Derive per-direction keys from the ML-KEM shared secret using HKDF-SHA256 with a session-bound salt.
pub fn derive_direction_keys(
    shared_secret: &MlKemSharedSecret,
    sid: &[u8; 32],
) -> ([u8; 32], [u8; 32]) {
    let mut b2 = Blake2b::<U32>::new();
    b2.update(b"iroha-connect|salt|ml-kem-768|");
    b2.update(sid);
    let salt = b2.finalize();
    let h = Hkdf::<Sha256>::new(Some(&salt), shared_secret.as_bytes());
    let mut k_app = [0u8; 32];
    let mut k_wallet = [0u8; 32];
    h.expand(b"iroha-connect|k_app", &mut k_app).expect("ok");
    h.expand(b"iroha-connect|k_wallet", &mut k_wallet)
        .expect("ok");
    (k_app, k_wallet)
}
/// Generate the application’s ephemeral ML-KEM-768 key pair from OS entropy.
///
/// # Errors
/// Returns an error if key generation or entropy acquisition fails.
pub fn mlkem_keypair() -> Result<MlKemKeyPair, MlKemError> {
    soranet_pq::generate_mlkem_keypair_from_os(KEM)
}

/// Validate an application encapsulation key before accepting a session.
///
/// # Errors
/// Returns an error for invalid length, inert material or noncanonical coefficients.
pub fn validate_app_public_key(app_pk: &[u8]) -> Result<(), MlKemError> {
    KEM.validate_public_key(app_pk)
}

/// Recover the public encapsulation key from a validated application decapsulation key.
///
/// # Errors
/// Returns an error if the decapsulation key is malformed.
pub fn mlkem_public_key(local_sk: &[u8]) -> Result<AppPublicKey, MlKemError> {
    Ok(KEM
        .public_key_from_secret_key(local_sk)?
        .try_into()
        .expect("validated ML-KEM-768 key width"))
}

/// Encapsulate to the app and return the ciphertext and both direction keys.
///
/// # Errors
/// Returns an error for invalid public key material or unavailable entropy.
pub fn mlkem_encapsulate_keys(
    app_pk: &[u8],
    sid: &[u8; 32],
) -> Result<(WalletCiphertext, [u8; 32], [u8; 32]), MlKemError> {
    let (shared, ciphertext) = soranet_pq::encapsulate_mlkem_from_os(KEM, app_pk)?;
    let (app, wallet) = derive_direction_keys(&shared, sid);
    Ok((
        ciphertext
            .as_bytes()
            .try_into()
            .expect("ML-KEM-768 ciphertext width"),
        app,
        wallet,
    ))
}

/// Decapsulate the wallet ciphertext and return both direction keys.
///
/// # Errors
/// Returns an error for malformed decapsulation keys or invalid ciphertext encodings.
pub fn mlkem_decapsulate_keys(
    local_sk: &[u8],
    wallet_ct: &[u8],
    sid: &[u8; 32],
) -> Result<([u8; 32], [u8; 32]), MlKemError> {
    let shared = soranet_pq::decapsulate_mlkem(KEM, local_sk, wallet_ct)?;
    Ok(derive_direction_keys(&shared, sid))
}
fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    const BLOCK_LEN: usize = 64;
    let mut key_block = [0u8; BLOCK_LEN];
    if key.len() > BLOCK_LEN {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_LEN];
    let mut opad = [0x5cu8; BLOCK_LEN];
    for idx in 0..BLOCK_LEN {
        ipad[idx] ^= key_block[idx];
        opad[idx] ^= key_block[idx];
    }
    let mut inner = Sha256::new();
    Digest::update(&mut inner, ipad);
    for part in parts {
        Digest::update(&mut inner, part);
    }
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    Digest::update(&mut outer, opad);
    Digest::update(&mut outer, inner_digest);
    outer.finalize().into()
}
/// Derive the Connect P2P relay MAC key from a session id and relay token.
#[must_use]
pub fn derive_relay_mac_key(sid: &[u8; 32], relay_token: &str) -> [u8; 32] {
    let mut salt_input = Vec::with_capacity(25 + sid.len());
    salt_input.extend_from_slice(b"iroha-connect|relay|salt|");
    salt_input.extend_from_slice(sid);
    let salt = Sha256::digest(&salt_input);
    let hkdf = Hkdf::<Sha256>::new(Some(&salt), relay_token.as_bytes());
    let mut out = [0u8; 32];
    hkdf.expand(b"iroha-connect|relay-mac-key|v1", &mut out)
        .expect("hkdf expansion to 32 bytes must succeed");
    out
}
/// Compute the relay auth hash bound into wallet approval signatures.
#[must_use]
pub fn relay_auth_hash(sid: &[u8; 32], relay_token: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    Digest::update(&mut hasher, b"iroha-connect|relay-auth|v1");
    Digest::update(&mut hasher, sid);
    Digest::update(&mut hasher, relay_token.as_bytes());
    hasher.finalize().into()
}
/// Compute a domain-separated authentication hash for a Connect bearer token.
#[must_use]
pub fn token_auth_hash(kind: TokenKind, sid: &[u8; 32], token: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    Digest::update(&mut hasher, b"iroha-connect|token-auth|v1");
    Digest::update(&mut hasher, kind.label());
    Digest::update(&mut hasher, sid);
    Digest::update(&mut hasher, token.as_bytes());
    hasher.finalize().into()
}
/// Compute the relay MAC for a Connect frame and remaining relay TTL.
///
/// # Errors
/// Returns [`norito::core::Error`] when the frame cannot be encoded using the
/// canonical Connect bare layout.
pub fn compute_relay_mac(
    relay_key: &[u8; 32],
    frame: &ConnectFrameV1,
    ttl: u8,
) -> Result<[u8; 32], norito::core::Error> {
    let frame_bytes = crate::connect::encode_connect_frame_bare(frame)?;
    let ttl_bytes = [ttl];
    Ok(hmac_sha256(
        relay_key,
        &[
            b"iroha-connect|relay-frame|v1",
            &frame.sid,
            &[frame.dir as u8],
            &frame.seq.to_le_bytes(),
            &ttl_bytes,
            &frame_bytes,
        ],
    ))
}
/// Build an authenticated relay envelope for P2P forwarding.
///
/// # Errors
/// Returns [`norito::core::Error`] if the frame cannot be encoded.
pub fn seal_relay_envelope(
    relay_key: &[u8; 32],
    frame: ConnectFrameV1,
    ttl: u8,
) -> Result<ConnectRelayEnvelopeV1, norito::core::Error> {
    let mac = compute_relay_mac(relay_key, &frame, ttl)?;
    Ok(ConnectRelayEnvelopeV1 { frame, ttl, mac })
}
/// Verify an authenticated relay envelope.
///
/// # Errors
/// Returns [`norito::core::Error`] if the inner frame cannot be encoded.
pub fn verify_relay_envelope(
    relay_key: &[u8; 32],
    envelope: &ConnectRelayEnvelopeV1,
) -> Result<bool, norito::core::Error> {
    let expected = compute_relay_mac(relay_key, &envelope.frame, envelope.ttl)?;
    Ok(constant_time_eq(&expected, &envelope.mac))
}
/// Compare two byte slices without data-dependent early exit.
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}
/// Build v1 AAD: "connect:v1" || sid || dir || seq || kind=1
pub fn aad_current(sid: &[u8; 32], dir: Dir, seq: u64) -> Vec<u8> {
    let mut aad = Vec::with_capacity(8 + 32 + 1 + 8 + 1);
    aad.extend_from_slice(b"connect:v1");
    aad.extend_from_slice(sid);
    aad.push(match dir {
        Dir::AppToWallet => 0u8,
        Dir::WalletToApp => 1u8,
    });
    aad.extend_from_slice(&seq.to_le_bytes());
    aad.push(1u8); // kind = Ciphertext
    aad
}
/// Build canonical AAD for the current Connect envelope format.
pub fn aad(sid: &[u8; 32], dir: Dir, seq: u64) -> Vec<u8> {
    aad_current(sid, dir, seq)
}
/// Derive a 96-bit ChaCha20-Poly1305 nonce from sequence: 0x00000000 || `seq_le`.
pub fn nonce_from_seq(seq: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&seq.to_le_bytes());
    n
}
/// Seal an envelope (payload+seq) into a ciphertext frame using the provided key bytes.
pub fn seal_envelope_current(
    key: &[u8; 32],
    sid: &[u8; 32],
    dir: Dir,
    seq: u64,
    payload: ConnectPayloadV1,
) -> ConnectFrameV1 {
    let env = EnvelopeV1 { seq, payload };
    let pt = encode_connect_envelope_framed(&env).expect("encode envelope");
    let aad = aad_current(sid, dir, seq);
    let nonce = nonce_from_seq(seq);
    let encryptor =
        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key).expect("valid key length");
    let ct_bytes = encryptor
        .encrypt(&nonce[..], aad.as_slice(), pt.as_slice())
        .expect("encrypt");
    ConnectFrameV1 {
        sid: *sid,
        dir,
        seq,
        kind: FrameKind::Ciphertext(ConnectCiphertextV1 {
            dir,
            aead: ct_bytes,
        }),
    }
}
/// Seal an envelope using the canonical Connect envelope format.
pub fn seal_envelope(
    key: &[u8; 32],
    sid: &[u8; 32],
    dir: Dir,
    seq: u64,
    payload: ConnectPayloadV1,
) -> ConnectFrameV1 {
    seal_envelope_current(key, sid, dir, seq, payload)
}
/// Open a ciphertext frame and return the decrypted envelope. Enforces Envelope.seq == frame.seq.
///
/// # Errors
///
/// Returns an error when the frame is not ciphertext, the redundant directions disagree, decryption
/// or decoding fails, or the decrypted envelope sequence does not match the frame sequence.
pub fn open_envelope_current(
    key: &[u8; 32],
    frame: &ConnectFrameV1,
) -> Result<EnvelopeV1, &'static str> {
    let FrameKind::Ciphertext(ct) = &frame.kind else {
        return Err("not ciphertext");
    };
    if ct.dir != frame.dir {
        return Err("dir_mismatch");
    }
    let aad = aad_current(&frame.sid, frame.dir, frame.seq);
    let nonce = nonce_from_seq(frame.seq);
    let encryptor =
        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key).map_err(|_| "decrypt")?;
    let pt = encryptor
        .decrypt(&nonce[..], aad.as_slice(), ct.aead.as_slice())
        .map_err(|_| "decrypt")?;
    let env = decode_connect_envelope_framed(&pt).map_err(|_| "decode")?;
    if env.seq != frame.seq {
        return Err("seq_mismatch");
    }
    Ok(env)
}
/// Open a ciphertext frame using the canonical Connect envelope format.
///
/// # Errors
///
/// Returns an error when the frame is not ciphertext, the redundant directions disagree, decryption
/// or decoding fails, or the decrypted envelope sequence does not match the frame sequence.
pub fn open_envelope(key: &[u8; 32], frame: &ConnectFrameV1) -> Result<EnvelopeV1, &'static str> {
    open_envelope_current(key, frame)
}

fn encode_connect_hash_input<T: Encode>(value: &T) -> Vec<u8> {
    let _flags = norito::core::DecodeFlagsGuard::enter(crate::connect::CONNECT_LAYOUT_FLAGS);
    let (payload, flags) = norito::codec::encode_with_header_flags(value);
    assert_eq!(
        flags,
        crate::connect::CONNECT_LAYOUT_FLAGS,
        "Connect signature-domain values must use the zero-flag wire layout"
    );
    payload
}

/// Deterministic BLAKE2b-256 hash of permissions encoded with Connect's pinned
/// zero-flag Norito layout.
pub fn hash_permissions_current(perms: &PermissionsV1) -> [u8; 32] {
    let buf = encode_connect_hash_input(perms);
    let mut b2 = Blake2b::<U32>::new();
    b2.update(&buf);
    b2.finalize().into()
}
/// Deterministic BLAKE2b-256 hash of a sign-in proof encoded with Connect's
/// pinned zero-flag Norito layout.
pub fn hash_signin_proof_current(proof: &SignInProofV1) -> [u8; 32] {
    let buf = encode_connect_hash_input(proof);
    let mut b2 = Blake2b::<U32>::new();
    b2.update(&buf);
    b2.finalize().into()
}
/// Deterministic BLAKE2b-256 hash of session constraints encoded with
/// Connect's pinned zero-flag Norito layout.
#[must_use]
pub fn hash_constraints_current(constraints: &Constraints) -> [u8; 32] {
    let buf = encode_connect_hash_input(constraints);
    let mut b2 = Blake2b::<U32>::new();
    b2.update(&buf);
    b2.finalize().into()
}
/// Build the canonical approval preimage for wallet signature.
///
/// The preimage binds the exact deployment, all application constraints, the
/// relay authorization established when the one-shot session was created, and
/// the account's public key as its canonical Norito frame
/// (`norito::encode_canonical`, 114 bytes for an Ed25519 key), tagged
/// `account_public_key` right after `account_id`. The frame is re-encoded from
/// the decoded key, never copied from the Approve control field, whose
/// zero-flag bytes differ (`specs/account_id_commitment.md` section 6.4).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the public shared Connect V1 helper keeps every signature-bound field explicit; grouping them would break SDK callers"
)]
pub fn build_approve_preimage(
    constraints: &Constraints,
    sid: &[u8; 32],
    app_pk: &AppPublicKey,
    wallet_ct: &WalletCiphertext,
    account_id: &str,
    account_public_key: &PublicKey,
    perms: Option<&PermissionsV1>,
    proof: Option<&SignInProofV1>,
    relay_auth: &[u8; 32],
) -> Vec<u8> {
    // A decoded `PublicKey` is structurally valid, so its canonical frame
    // fails only under an encode resource budget, which no Connect caller
    // enters. The verifier encodes the frame itself and maps that failure.
    let key_frame = norito::encode_canonical(account_public_key)
        .expect("a decoded public key always has a canonical Norito frame");
    approve_preimage_with_key_frame(
        constraints,
        sid,
        app_pk,
        wallet_ct,
        account_id,
        &key_frame,
        perms,
        proof,
        relay_auth,
    )
}
#[expect(
    clippy::too_many_arguments,
    reason = "every signature-bound Connect V1 field stays explicit"
)]
fn approve_preimage_with_key_frame(
    constraints: &Constraints,
    sid: &[u8; 32],
    app_pk: &AppPublicKey,
    wallet_ct: &WalletCiphertext,
    account_id: &str,
    account_public_key_frame: &[u8],
    perms: Option<&PermissionsV1>,
    proof: Option<&SignInProofV1>,
    relay_auth: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        app_pk.len() + wallet_ct.len() + 256 + account_id.len() + account_public_key_frame.len(),
    );
    push_tagged(&mut out, b"domain", b"iroha-connect|approve|v1");
    push_tagged(&mut out, b"kem", b"ml-kem-768");
    push_tagged(&mut out, b"network_id", constraints.network_id.as_bytes());
    push_tagged(
        &mut out,
        b"constraints",
        &hash_constraints_current(constraints),
    );
    push_tagged(&mut out, b"sid", sid);
    push_tagged(&mut out, b"app_pk", app_pk);
    push_tagged(&mut out, b"wallet_ct", wallet_ct);
    push_tagged(&mut out, b"account_id", account_id.as_bytes());
    push_tagged(&mut out, b"account_public_key", account_public_key_frame);
    if let Some(p) = perms {
        push_tagged(&mut out, b"permissions", &hash_permissions_current(p));
    }
    if let Some(pf) = proof {
        push_tagged(&mut out, b"proof", &hash_signin_proof_current(pf));
    }
    push_tagged(&mut out, b"relay_auth", relay_auth);
    out
}
/// Verify a wallet's approval signature against the canonical session preimage.
///
/// `account_public_key` is the Approve frame's decoded, canonical key. The
/// checks run in the order of `specs/account_id_commitment.md` section 6.4:
/// the application key and the wallet ciphertext; the signature algorithm
/// against the key's; `AccountId::new(account_public_key)` against
/// `account_id`; only then the signature over the preimage. The caller has
/// already refused an account literal that does not parse or is not single key.
///
/// # Errors
///
/// `connect_app_public_key_invalid`, `connect_wallet_ciphertext_invalid`,
/// `connect_wallet_account_key_invalid`,
/// `connect_wallet_signature_algorithm_mismatch`,
/// `connect_wallet_account_key_mismatch` or `connect_wallet_signature_invalid`.
#[expect(
    clippy::too_many_arguments,
    reason = "the public verifier mirrors all signature-bound Connect V1 fields plus the account key and signature; grouping them would break SDK callers"
)]
pub fn verify_wallet_approval_signature(
    account_public_key: &PublicKey,
    constraints: &Constraints,
    sid: &[u8; 32],
    app_pk: &AppPublicKey,
    wallet_ct: &WalletCiphertext,
    account_id: &str,
    perms: Option<&PermissionsV1>,
    proof: Option<&SignInProofV1>,
    relay_auth: &[u8; 32],
    signature: &WalletSignatureV1,
) -> Result<(), &'static str> {
    validate_app_public_key(app_pk).map_err(|_| "connect_app_public_key_invalid")?;
    KEM.validate_ciphertext(wallet_ct)
        .map_err(|_| "connect_wallet_ciphertext_invalid")?;
    if account_public_key
        .try_algorithm()
        .map_err(|_| "connect_wallet_account_key_invalid")?
        != signature.algorithm
    {
        return Err("connect_wallet_signature_algorithm_mismatch");
    }
    if AccountId::new(account_public_key.clone()).to_string() != account_id {
        return Err("connect_wallet_account_key_mismatch");
    }
    let key_frame = norito::encode_canonical(account_public_key)
        .map_err(|_| "connect_wallet_account_key_invalid")?;
    let preimage = approve_preimage_with_key_frame(
        constraints,
        sid,
        app_pk,
        wallet_ct,
        account_id,
        &key_frame,
        perms,
        proof,
        relay_auth,
    );
    signature
        .signature
        .verify(account_public_key, &preimage)
        .map_err(|_| "connect_wallet_signature_invalid")
}
/// The off-chain signing context of a Connect `SignRequestRaw` for `domain_tag`.
///
/// The wallet chooses the purpose from the tag
/// ([`OffchainSignaturePurposeV1::for_connect_raw_tag`]); the requesting dApp never does.
fn raw_request_context<'a>(
    network_id: &'a NetworkId,
    account: &'a AccountId,
    generation: u32,
    domain_tag: &'a str,
) -> OffchainSigningContextV1<'a> {
    OffchainSigningContextV1 {
        purpose: OffchainSignaturePurposeV1::for_connect_raw_tag(domain_tag),
        network_id,
        account,
        generation,
        domain_tag,
    }
}
/// Sign a Connect `SignRequestRaw` with the account's off-chain signing key.
///
/// A wallet never signs a raw request's bytes with the account's transaction key. It signs
/// the off-chain envelope (`iroha_data_model::account::signing_key`) of `domain_tag` and
/// `bytes` with the separate key registered for the account at `generation`, so no raw
/// request can yield a transaction or query signature. For
/// `iroha:torii:canonical-request:v1` the envelope is a Torii canonical-request signature: the
/// wallet must check that `bytes` are a canonical request and show it before calling this.
///
/// # Errors
/// The envelope cannot be built or the key cannot sign.
pub fn sign_raw_request(
    signing_key: &iroha_crypto::KeyPair,
    network_id: &NetworkId,
    account: &AccountId,
    generation: u32,
    domain_tag: &str,
    bytes: &[u8],
) -> Result<WalletSignatureV1, OffchainSigningError> {
    let algorithm = signing_key
        .public_key()
        .try_algorithm()
        .map_err(|error| OffchainSigningError::Signing(error.to_string()))?;
    let signature = raw_request_context(network_id, account, generation, domain_tag)
        .sign(signing_key.private_key(), bytes)?;
    Ok(WalletSignatureV1::new(algorithm, signature))
}
/// Verify a wallet's `SignRequestRaw` result against the account's registered signing key.
///
/// `signing_key` must come from committed state (Torii
/// `GET /v1/accounts/{account_id}/signing-key`), never from the wallet's reply. A signature
/// of the account's transaction key never verifies here.
///
/// # Errors
/// `connect_wallet_signature_algorithm_mismatch` when the reply names another algorithm,
/// `connect_wallet_signature_invalid` when the signature does not verify.
pub fn verify_raw_request_signature(
    signing_key: &AccountSigningKeyV1,
    network_id: &NetworkId,
    account: &AccountId,
    domain_tag: &str,
    bytes: &[u8],
    signature: &WalletSignatureV1,
) -> Result<(), &'static str> {
    if signing_key
        .public_key
        .try_algorithm()
        .map_err(|_| "connect_wallet_account_key_invalid")?
        != signature.algorithm
    {
        return Err("connect_wallet_signature_algorithm_mismatch");
    }
    raw_request_context(network_id, account, signing_key.generation, domain_tag)
        .verify(&signing_key.public_key, &signature.signature, bytes)
        .map_err(|_| "connect_wallet_signature_invalid")
}
fn push_tagged(out: &mut Vec<u8>, tag: &[u8], value: &[u8]) {
    let tag_len = u16::try_from(tag.len()).expect("connect SDK tags are bounded");
    out.extend_from_slice(&tag_len.to_le_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(value.len() as u64).to_le_bytes());
    out.extend_from_slice(value);
}
/// Convenience: encrypt a Close control as an encrypted payload.
#[allow(clippy::too_many_arguments)]
pub fn encrypt_close_current(
    key: &[u8; 32],
    sid: &[u8; 32],
    dir: Dir,
    seq: u64,
    who: Role,
    code: u16,
    reason: String,
    retryable: bool,
) -> ConnectFrameV1 {
    let payload = ConnectPayloadV1::Control(crate::connect::ControlAfterKeyV1::Close {
        who,
        code,
        reason,
        retryable,
    });
    seal_envelope_current(key, sid, dir, seq, payload)
}
/// Convenience: encrypt a Reject control as an encrypted payload.
pub fn encrypt_reject_current(
    key: &[u8; 32],
    sid: &[u8; 32],
    dir: Dir,
    seq: u64,
    code: u16,
    code_id: String,
    reason: String,
) -> ConnectFrameV1 {
    let payload = ConnectPayloadV1::Control(crate::connect::ControlAfterKeyV1::Reject {
        code,
        code_id,
        reason,
    });
    seal_envelope_current(key, sid, dir, seq, payload)
}

#[cfg(test)]
fn parse_canonical_network_id_literal(literal: &str) -> NetworkId {
    let body = norito::literal::parse("hash", literal)
        .expect("fixture NetworkId must be a checksummed hash literal");
    assert!(
        !body.bytes().any(|byte| byte.is_ascii_lowercase()),
        "fixture NetworkId hash body must use uppercase hexadecimal"
    );
    assert_eq!(
        norito::literal::format("hash", body),
        literal,
        "fixture NetworkId must use the exact canonical checksum rendering"
    );
    let genesis_hash = body
        .parse::<iroha_crypto::Hash>()
        .expect("fixture NetworkId must contain a valid genesis hash");
    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(genesis_hash))
}

#[cfg(test)]
mod raw_request_signing_tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
    }

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x5A; 32])))
    }

    #[test]
    fn raw_requests_verify_only_under_the_registered_signing_key() {
        let transaction_key = key(1);
        let signing_key = key(2);
        let account = AccountId::new(transaction_key.public_key().clone());
        let network_id = network();
        let registered = AccountSigningKeyV1 {
            public_key: signing_key.public_key().clone(),
            generation: 3,
        };
        let signature = sign_raw_request(
            &signing_key,
            &network_id,
            &account,
            3,
            "iroha-connect/v1/login",
            b"nonce",
        )
        .unwrap();
        verify_raw_request_signature(
            &registered,
            &network_id,
            &account,
            "iroha-connect/v1/login",
            b"nonce",
            &signature,
        )
        .unwrap();
        for (tag, bytes) in [
            ("iroha-connect/v1/other", &b"nonce"[..]),
            ("iroha-connect/v1/login", &b"other"[..]),
            (
                iroha_data_model::account::signing_key::TORII_CANONICAL_REQUEST_DOMAIN_TAG_V1,
                &b"nonce"[..],
            ),
        ] {
            assert_eq!(
                verify_raw_request_signature(
                    &registered,
                    &network_id,
                    &account,
                    tag,
                    bytes,
                    &signature
                ),
                Err("connect_wallet_signature_invalid")
            );
        }
        let rotated = AccountSigningKeyV1 {
            generation: 4,
            ..registered.clone()
        };
        assert_eq!(
            verify_raw_request_signature(
                &rotated,
                &network_id,
                &account,
                "iroha-connect/v1/login",
                b"nonce",
                &signature
            ),
            Err("connect_wallet_signature_invalid")
        );
    }

    #[test]
    fn a_raw_transaction_hash_is_signed_only_inside_the_envelope() {
        let transaction_key = key(1);
        let signing_key = key(2);
        let account = AccountId::new(transaction_key.public_key().clone());
        let network_id = network();
        let transaction_hash = Hash::new(b"a transaction payload");
        let signature = sign_raw_request(
            &signing_key,
            &network_id,
            &account,
            1,
            "iroha-connect/v1/verify",
            transaction_hash.as_ref(),
        )
        .unwrap();
        // The reply is neither the transaction key's signature nor a signature of the hash.
        assert!(
            signature
                .signature
                .verify(transaction_key.public_key(), transaction_hash.as_ref())
                .is_err()
        );
        assert!(
            signature
                .signature
                .verify(signing_key.public_key(), transaction_hash.as_ref())
                .is_err()
        );
    }

    #[test]
    fn a_reply_of_another_algorithm_is_refused() {
        let signing_key = key(2);
        let account = AccountId::new(key(1).public_key().clone());
        let network_id = network();
        let mut signature =
            sign_raw_request(&signing_key, &network_id, &account, 1, "tag", b"x").unwrap();
        signature.algorithm = Algorithm::Secp256k1;
        assert_eq!(
            verify_raw_request_signature(
                &AccountSigningKeyV1 {
                    public_key: signing_key.public_key().clone(),
                    generation: 1
                },
                &network_id,
                &account,
                "tag",
                b"x",
                &signature
            ),
            Err("connect_wallet_signature_algorithm_mismatch")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallet_encapsulation_and_app_decapsulation_agree_only_on_the_same_session() {
        let pair = mlkem_keypair().expect("OS application key");
        let app = mlkem_public_key(pair.secret_key()).unwrap();
        assert_eq!(app.as_slice(), pair.public_key());
        assert!(validate_app_public_key(&app).is_ok());
        assert!(validate_app_public_key(&[0xff; 1184]).is_err());
        assert!(mlkem_public_key(&[1; 32]).is_err());
        let sid = [8; 32];
        let (mut ct, app_dir, wallet_dir) = mlkem_encapsulate_keys(&app, &sid).unwrap();
        assert_ne!(app_dir, wallet_dir);
        let keys = (app_dir, wallet_dir);
        assert_eq!(
            mlkem_decapsulate_keys(pair.secret_key(), &ct, &sid).unwrap(),
            keys
        );
        assert_ne!(
            mlkem_decapsulate_keys(pair.secret_key(), &ct, &[9; 32]).unwrap(),
            keys
        );
        ct[17] ^= 1;
        assert_ne!(
            mlkem_decapsulate_keys(pair.secret_key(), &ct, &sid).unwrap(),
            keys
        );
        assert!(mlkem_decapsulate_keys(pair.secret_key(), &ct[..32], &sid).is_err());
        assert!(mlkem_encapsulate_keys(&app[..32], &sid).is_err());
    }
    #[test]
    fn aead_bind_header_and_seq() {
        let key = [7u8; 32];
        let sid = [9u8; 32];
        let dir = Dir::AppToWallet;
        let seq = 1u64;
        let frame = seal_envelope_current(
            &key,
            &sid,
            dir,
            seq,
            ConnectPayloadV1::SignRequestRaw {
                domain_tag: "iroha-connect/v1/test".into(),
                bytes: vec![1, 2, 3],
            },
        );
        let env = open_envelope_current(&key, &frame).expect("open");
        assert_eq!(env.seq, seq);
        // Tamper header: change seq → expect failure
        let tampered = ConnectFrameV1 {
            seq: 2,
            ..frame.clone()
        };
        assert_eq!(
            open_envelope_current(&key, &tampered).err(),
            Some("decrypt")
        );
        // Both redundant direction fields must agree, and the outer direction
        // is part of the authenticated header.
        let mut tampered_outer_dir = frame.clone();
        tampered_outer_dir.dir = Dir::WalletToApp;
        assert_eq!(
            open_envelope_current(&key, &tampered_outer_dir).err(),
            Some("dir_mismatch")
        );
        let mut tampered_ciphertext_dir = frame;
        let FrameKind::Ciphertext(ciphertext) = &mut tampered_ciphertext_dir.kind else {
            unreachable!("sealed envelope is ciphertext");
        };
        ciphertext.dir = Dir::WalletToApp;
        assert_eq!(
            open_envelope_current(&key, &tampered_ciphertext_dir).err(),
            Some("dir_mismatch")
        );
    }
    #[test]
    fn sealed_envelope_frame_encodes() {
        let key = [0x11_u8; 32];
        let sid = [0x22_u8; 32];
        let frame = seal_envelope_current(
            &key,
            &sid,
            Dir::AppToWallet,
            7,
            ConnectPayloadV1::Control(crate::connect::ControlAfterKeyV1::Close {
                who: Role::App,
                code: 1,
                reason: "bye".to_owned(),
                retryable: false,
            }),
        );
        let bytes =
            crate::connect::encode_connect_frame_bare(&frame).expect("sealed frame must encode");
        let decoded =
            crate::connect::decode_connect_frame_bare(&bytes).expect("sealed frame must decode");
        assert_eq!(decoded, frame);
    }
    #[test]
    fn relay_mac_authenticates_frame_and_ttl() {
        let sid = [0x22_u8; 32];
        let frame = ConnectFrameV1 {
            sid,
            dir: Dir::AppToWallet,
            seq: 1,
            kind: FrameKind::Control(crate::connect::ConnectControlV1::Ping { nonce: 9 }),
        };
        let key = derive_relay_mac_key(&sid, "relay-token");
        let envelope = seal_relay_envelope(&key, frame.clone(), 3).expect("relay envelope");
        assert!(verify_relay_envelope(&key, &envelope).expect("verify relay envelope"));
        let mut bad = envelope.clone();
        bad.ttl = 2;
        assert!(!verify_relay_envelope(&key, &bad).expect("verify relay envelope"));
        let wrong_key = derive_relay_mac_key(&sid, "wrong-token");
        assert!(!verify_relay_envelope(&wrong_key, &envelope).expect("verify relay envelope"));
    }
    #[test]
    fn token_auth_hash_is_domain_separated() {
        let sid = [0x33_u8; 32];
        let app = token_auth_hash(TokenKind::App, &sid, "token");
        let wallet = token_auth_hash(TokenKind::Wallet, &sid, "token");
        let management = token_auth_hash(TokenKind::Management, &sid, "token");
        assert_ne!(app, wallet);
        assert_ne!(app, management);
        assert!(constant_time_eq(
            &app,
            &token_auth_hash(TokenKind::App, &sid, "token")
        ));
        assert!(!constant_time_eq(
            &app,
            &token_auth_hash(TokenKind::App, &sid, "other-token")
        ));
    }
    #[test]
    fn connect_session_vectors_match_fixture() {
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../fixtures/connect/session_vectors.json"
        ))
        .expect("connect session vectors parse");
        let network_id_literal = fixture
            .get("network_id")
            .and_then(norito::json::Value::as_str)
            .expect("network_id");
        let network_id = parse_canonical_network_id_literal(network_id_literal);
        assert_eq!(
            hex::encode(network_id.as_bytes()),
            fixture
                .get("network_id_hex")
                .and_then(norito::json::Value::as_str)
                .expect("network_id_hex")
        );
        let app_pk: AppPublicKey = hex::decode(
            fixture
                .get("app_pk_hex")
                .and_then(norito::json::Value::as_str)
                .expect("app_pk_hex"),
        )
        .expect("app key hex")
        .try_into()
        .expect("app key length");
        let nonce: [u8; 16] = hex::decode(
            fixture
                .get("nonce_hex")
                .and_then(norito::json::Value::as_str)
                .expect("nonce_hex"),
        )
        .expect("nonce hex")
        .try_into()
        .expect("nonce length");
        let sid_hex = fixture
            .get("sid_hex")
            .and_then(norito::json::Value::as_str)
            .expect("sid_hex");
        let sid_vec = hex::decode(sid_hex).expect("sid hex");
        let sid: [u8; 32] = sid_vec.try_into().expect("sid length");
        assert_eq!(derive_session_id(&network_id, &app_pk, &nonce), sid);
        let bytes = |name: &str| hex::decode(fixture[name].as_str().unwrap()).unwrap();
        let sk = bytes("app_sk_hex");
        let ct = hex::decode(fixture["approval"]["wallet_ct_hex"].as_str().unwrap()).unwrap();
        assert_eq!(mlkem_public_key(&sk).unwrap(), app_pk);
        let shared = soranet_pq::decapsulate_mlkem(KEM, &sk, &ct).unwrap();
        assert_eq!(shared.as_bytes(), bytes("shared_secret_hex"));
        let (app, wallet) = mlkem_decapsulate_keys(&sk, &ct, &sid).unwrap();
        assert_eq!(app.as_slice(), bytes("k_app_hex"));
        assert_eq!(wallet.as_slice(), bytes("k_wallet_hex"));
        let tokens = fixture
            .get("tokens")
            .and_then(norito::json::Value::as_object)
            .expect("tokens");
        let hashes = fixture
            .get("token_hashes")
            .and_then(norito::json::Value::as_object)
            .expect("token_hashes");
        let token = |name: &str| {
            tokens
                .get(name)
                .and_then(norito::json::Value::as_str)
                .expect("token")
        };
        let hash = |name: &str| {
            hashes
                .get(name)
                .and_then(norito::json::Value::as_str)
                .expect("hash")
        };
        assert_eq!(
            hex::encode(token_auth_hash(TokenKind::App, &sid, token("app"))),
            hash("app")
        );
        assert_eq!(
            hex::encode(token_auth_hash(TokenKind::Wallet, &sid, token("wallet"))),
            hash("wallet")
        );
        assert_eq!(
            hex::encode(token_auth_hash(
                TokenKind::Management,
                &sid,
                token("management")
            )),
            hash("management")
        );
        assert_eq!(
            hex::encode(derive_relay_mac_key(&sid, token("relay"))),
            fixture
                .get("relay_mac_key_hex")
                .and_then(norito::json::Value::as_str)
                .expect("relay_mac_key_hex")
        );
        assert_eq!(
            hex::encode(relay_auth_hash(&sid, token("relay"))),
            fixture
                .get("relay_auth_hash_hex")
                .and_then(norito::json::Value::as_str)
                .expect("relay_auth_hash_hex")
        );
    }
}
#[cfg(test)]
mod approve_preimage_tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
    use iroha_data_model::{account::AccountId, block::BlockHeader};

    fn network_id(label: &[u8]) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            label,
        )))
    }
    #[test]
    fn signed_wallet_reply_matches_the_shared_rust_and_sdk_vector() {
        use crate::connect::{decode_connect_frame_bare, encode_connect_frame_bare};
        use base64::prelude::{BASE64_STANDARD, Engine as _};

        let session: norito::json::Value = norito::json::from_str(include_str!(
            "../../../fixtures/connect/session_vectors.json"
        ))
        .unwrap();
        let reply: norito::json::Value = norito::json::from_str(include_str!(
            "../../../fixtures/connect/sign_result_ok_v1.json"
        ))
        .unwrap();
        let frame_bytes = BASE64_STANDARD
            .decode(reply["frame_base64"].as_str().unwrap())
            .unwrap();
        let frame = decode_connect_frame_bare(&frame_bytes).unwrap();
        let sid: [u8; 32] = hex::decode(session["sid_hex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let key: [u8; 32] = hex::decode(session["k_wallet_hex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(frame.sid, sid);
        assert_eq!(frame.dir, Dir::WalletToApp);
        assert_eq!(frame.seq, 2);
        let envelope = open_envelope(&key, &frame).unwrap();
        let encoded = encode_connect_envelope_framed(&envelope).unwrap();
        assert_eq!(
            BASE64_STANDARD.encode(encoded),
            reply["envelope_base64"].as_str().unwrap()
        );
        let ConnectPayloadV1::SignResultOk { signature } = &envelope.payload else {
            panic!("expected a successful signing reply");
        };
        let signer = iroha_crypto::PublicKey::from_bytes(
            Algorithm::MlDsa,
            &hex::decode(
                session["approval"]["account_public_key_hex"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            signature.algorithm.as_static_str(),
            reply["algorithm"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(signature.bytes()),
            reply["signature_hex"].as_str().unwrap()
        );
        signature
            .signature
            .verify(
                &signer,
                &hex::decode(reply["message_hex"].as_str().unwrap()).unwrap(),
            )
            .unwrap();
        let sealed = seal_envelope(&key, &sid, Dir::WalletToApp, envelope.seq, envelope.payload);
        assert_eq!(encode_connect_frame_bare(&sealed).unwrap(), frame_bytes);
    }

    #[test]
    fn canonical_approval_fixture_verifies_end_to_end() {
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../fixtures/connect/session_vectors.json"
        ))
        .expect("connect session vectors parse");
        let approval = fixture
            .get("approval")
            .and_then(norito::json::Value::as_object)
            .expect("approval fixture");
        let decode = |object: &norito::json::Map, field: &str| {
            hex::decode(
                object
                    .get(field)
                    .and_then(norito::json::Value::as_str)
                    .unwrap_or_else(|| panic!("missing {field}")),
            )
            .unwrap_or_else(|_| panic!("invalid {field}"))
        };
        let network_id_literal = fixture
            .get("network_id")
            .and_then(norito::json::Value::as_str)
            .expect("network_id");
        let network_id = parse_canonical_network_id_literal(network_id_literal);
        let constraints = Constraints { network_id };
        assert_eq!(
            hex::encode(hash_constraints_current(&constraints)),
            approval
                .get("constraints_hash_hex")
                .and_then(norito::json::Value::as_str)
                .expect("constraints_hash_hex")
        );
        let sid: [u8; 32] = decode(fixture.as_object().expect("fixture object"), "sid_hex")
            .try_into()
            .expect("sid length");
        let app_pk: AppPublicKey =
            decode(fixture.as_object().expect("fixture object"), "app_pk_hex")
                .try_into()
                .expect("app key length");
        let wallet_ct: WalletCiphertext = decode(approval, "wallet_ct_hex")
            .try_into()
            .expect("wallet key length");
        let relay_auth: [u8; 32] = decode(
            fixture.as_object().expect("fixture object"),
            "relay_auth_hash_hex",
        )
        .try_into()
        .expect("relay auth length");
        let account_id = approval
            .get("account_id")
            .and_then(norito::json::Value::as_str)
            .expect("account_id");
        let key_pair = KeyPair::try_from_seed(
            decode(approval, "account_private_key_seed_hex"),
            Algorithm::MlDsa,
        )
        .expect("fixture approval keypair");
        let preimage = build_approve_preimage(
            &constraints,
            &sid,
            &app_pk,
            &wallet_ct,
            account_id,
            key_pair.public_key(),
            None,
            None,
            &relay_auth,
        );
        assert_eq!(
            hex::encode(&preimage),
            approval
                .get("approve_preimage_hex")
                .and_then(norito::json::Value::as_str)
                .expect("approve_preimage_hex")
        );
        assert_eq!(
            hex::encode(key_pair.public_key().to_bytes().1),
            approval
                .get("account_public_key_hex")
                .and_then(norito::json::Value::as_str)
                .expect("account_public_key_hex")
        );
        assert_eq!(
            AccountId::new(key_pair.public_key().clone()).to_string(),
            account_id
        );
        let signature = WalletSignatureV1::from_algorithm_bytes(
            Algorithm::MlDsa,
            &decode(approval, "signature_hex"),
        )
        .expect("canonical ML-DSA-65 signature");
        assert_eq!(
            approval["signature_algorithm"].as_str(),
            Some(signature.algorithm.as_static_str())
        );
        verify_wallet_approval_signature(
            key_pair.public_key(),
            &constraints,
            &sid,
            &app_pk,
            &wallet_ct,
            account_id,
            None,
            None,
            &relay_auth,
            &signature,
        )
        .expect("canonical fixture approval verifies");
    }
    #[test]
    fn approval_signature_uses_each_accounts_declared_algorithm() {
        let constraints = Constraints {
            network_id: network_id(b"connect-account-algorithms"),
        };
        let (sid, app, ct, relay) = ([1; 32], [2; 1184], [3; 1088], [4; 32]);
        for &algorithm in Algorithm::ALL {
            let key = KeyPair::try_from_seed(vec![7; 32], algorithm).expect("account key");
            let account = AccountId::new(key.public_key().clone()).to_string();
            let preimage = build_approve_preimage(
                &constraints,
                &sid,
                &app,
                &ct,
                &account,
                key.public_key(),
                None,
                None,
                &relay,
            );
            let signed =
                Signature::try_new(key.private_key(), &preimage).expect("approval signature");
            let signature =
                WalletSignatureV1::from_algorithm_bytes(algorithm, signed.payload()).unwrap();
            verify_wallet_approval_signature(
                key.public_key(),
                &constraints,
                &sid,
                &app,
                &ct,
                &account,
                None,
                None,
                &relay,
                &signature,
            )
            .unwrap();
        }
    }
    #[test]
    fn approval_signature_binds_exact_network_constraints_and_relay() {
        let sid = [1u8; 32];
        let app = [2; 1184];
        let wal = [3; 1088];
        let key_pair = KeyPair::try_from_seed(vec![0x44; 32], Algorithm::Ed25519)
            .expect("approval fixture keypair");
        let acc = AccountId::new(key_pair.public_key().clone()).to_string();
        let constraints = Constraints {
            network_id: network_id(b"connect-approval-genesis-a"),
        };
        let perms = PermissionsV1 {
            methods: vec!["SIGN_REQUEST_RAW".into()],
            events: vec![],
            resources: None,
        };
        let proof = SignInProofV1 {
            domain: "example.org".into(),
            uri: "https://example.org".into(),
            statement: "Sign in".into(),
            issued_at: "2025-01-01T00:00:00Z".into(),
            nonce: "abc".into(),
        };
        let relay = relay_auth_hash(&sid, "relay-token");
        let img = build_approve_preimage(
            &constraints,
            &sid,
            &app,
            &wal,
            &acc,
            key_pair.public_key(),
            Some(&perms),
            Some(&proof),
            &relay,
        );
        let signature = WalletSignatureV1::new(
            Algorithm::Ed25519,
            Signature::try_new(key_pair.private_key(), &img).expect("approval fixture signs"),
        );
        verify_wallet_approval_signature(
            key_pair.public_key(),
            &constraints,
            &sid,
            &app,
            &wal,
            &acc,
            Some(&perms),
            Some(&proof),
            &relay,
            &signature,
        )
        .expect("exact approval verifies");
        let mislabeled = WalletSignatureV1::new(Algorithm::MlDsa, signature.signature.clone());
        assert_eq!(
            verify_wallet_approval_signature(
                key_pair.public_key(),
                &constraints,
                &sid,
                &app,
                &wal,
                &acc,
                Some(&perms),
                Some(&proof),
                &relay,
                &mislabeled
            ),
            Err("connect_wallet_signature_algorithm_mismatch")
        );
        assert_eq!(
            verify_wallet_approval_signature(
                key_pair.public_key(),
                &constraints,
                &sid,
                &app,
                &wal,
                "different account",
                Some(&perms),
                Some(&proof),
                &relay,
                &signature
            ),
            Err("connect_wallet_account_key_mismatch")
        );
        let wrong_constraints = Constraints {
            network_id: network_id(b"connect-approval-genesis-b"),
        };
        assert_eq!(
            verify_wallet_approval_signature(
                key_pair.public_key(),
                &wrong_constraints,
                &sid,
                &app,
                &wal,
                &acc,
                Some(&perms),
                Some(&proof),
                &relay,
                &signature,
            ),
            Err("connect_wallet_signature_invalid")
        );
        let wrong_relay = relay_auth_hash(&sid, "other-relay-token");
        assert_eq!(
            verify_wallet_approval_signature(
                key_pair.public_key(),
                &constraints,
                &sid,
                &app,
                &wal,
                &acc,
                Some(&perms),
                Some(&proof),
                &wrong_relay,
                &signature,
            ),
            Err("connect_wallet_signature_invalid")
        );
        assert!(img.windows(24).any(|w| w == b"iroha-connect|approve|v1"));
        assert!(
            img.windows(32)
                .any(|w| w == constraints.network_id.as_bytes())
        );
        assert!(img.windows(32).any(|w| w == sid));
        assert!(img.windows(app.len()).any(|w| w == app));
        assert!(img.windows(wal.len()).any(|w| w == wal));
        assert!(img.windows(32).any(|w| w == relay));
        assert!(std::str::from_utf8(&img).is_err(), "binary tail included");
    }
    /// Inputs of one approval, signed by `signer` over the preimage that
    /// carries `presented` as the account key.
    struct ApprovalCase {
        constraints: Constraints,
        sid: [u8; 32],
        app: AppPublicKey,
        wallet_ct: WalletCiphertext,
        relay: [u8; 32],
    }
    impl ApprovalCase {
        fn new() -> Self {
            Self {
                constraints: Constraints {
                    network_id: network_id(b"connect-approval-key-binding"),
                },
                sid: [0x31; 32],
                app: [0x32; 1184],
                wallet_ct: [0x33; 1088],
                relay: [0x34; 32],
            }
        }
        fn preimage(&self, account_id: &str, presented: &PublicKey) -> Vec<u8> {
            build_approve_preimage(
                &self.constraints,
                &self.sid,
                &self.app,
                &self.wallet_ct,
                account_id,
                presented,
                None,
                None,
                &self.relay,
            )
        }
        fn sign(
            &self,
            account_id: &str,
            presented: &PublicKey,
            signer: &KeyPair,
        ) -> WalletSignatureV1 {
            let signed =
                Signature::try_new(signer.private_key(), &self.preimage(account_id, presented))
                    .expect("approval signature");
            WalletSignatureV1::from_algorithm_bytes(
                signer.public_key().try_algorithm().expect("algorithm"),
                signed.payload(),
            )
            .expect("canonical wallet signature")
        }
        fn verify(
            &self,
            presented: &PublicKey,
            account_id: &str,
            signature: &WalletSignatureV1,
        ) -> Result<(), &'static str> {
            verify_wallet_approval_signature(
                presented,
                &self.constraints,
                &self.sid,
                &self.app,
                &self.wallet_ct,
                account_id,
                None,
                None,
                &self.relay,
                signature,
            )
        }
    }
    /// The tagged `account_public_key` value inside a preimage.
    fn tagged_value<'a>(preimage: &'a [u8], tag: &[u8]) -> Option<&'a [u8]> {
        let mut offset = 0;
        while offset < preimage.len() {
            let tag_len = usize::from(u16::from_le_bytes(
                preimage[offset..offset + 2].try_into().ok()?,
            ));
            let found = &preimage[offset + 2..offset + 2 + tag_len];
            offset += 2 + tag_len;
            let value_len = usize::try_from(u64::from_le_bytes(
                preimage[offset..offset + 8].try_into().ok()?,
            ))
            .ok()?;
            let value = &preimage[offset + 8..offset + 8 + value_len];
            offset += 8 + value_len;
            if found == tag {
                return Some(value);
            }
        }
        None
    }
    /// The tags of a preimage, in order.
    fn tags(preimage: &[u8]) -> Vec<Vec<u8>> {
        let mut offset = 0;
        let mut out = Vec::new();
        while offset < preimage.len() {
            let tag_len = usize::from(u16::from_le_bytes(
                preimage[offset..offset + 2].try_into().unwrap(),
            ));
            out.push(preimage[offset + 2..offset + 2 + tag_len].to_vec());
            offset += 2 + tag_len;
            let value_len = usize::try_from(u64::from_le_bytes(
                preimage[offset..offset + 8].try_into().unwrap(),
            ))
            .unwrap();
            offset += 8 + value_len;
        }
        out
    }
    #[test]
    fn approval_preimage_carries_the_canonical_key_frame_after_the_account_id() {
        let case = ApprovalCase::new();
        let key = KeyPair::try_from_seed(vec![0x41; 32], Algorithm::Ed25519).expect("key");
        let account = AccountId::new(key.public_key().clone()).to_string();
        let preimage = case.preimage(&account, key.public_key());
        let tag_order = tags(&preimage);
        let account_tag = tag_order
            .iter()
            .position(|tag| tag == b"account_id")
            .expect("account_id tag");
        assert_eq!(tag_order[account_tag + 1], b"account_public_key".to_vec());
        let frame = tagged_value(&preimage, b"account_public_key").expect("key tag");
        assert_eq!(frame, norito::encode_canonical(key.public_key()).unwrap());
        // The 40-byte header, the 8-byte element count and 33 one-byte
        // elements behind one-byte prefixes (section 2.3).
        assert_eq!(frame.len(), 114);
        assert_eq!(frame.len(), 40 + 8 + 2 * 33);
        assert_eq!(
            norito::decode_canonical::<PublicKey>(frame).expect("frame decodes"),
            *key.public_key()
        );
        // The Approve control field's zero-flag bytes never enter the preimage.
        let control_field = crate::connect::approve_key_field_for_tests(key.public_key());
        assert_eq!(control_field.len(), 305);
        assert!(
            !preimage
                .windows(control_field.len())
                .any(|window| window == control_field.as_slice()),
            "the preimage carries the frame, not the control bytes"
        );
    }
    #[test]
    fn approval_key_that_does_not_bind_the_account_is_refused_before_the_signature() {
        let case = ApprovalCase::new();
        let wallet = KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519).expect("wallet");
        let other = KeyPair::try_from_seed(vec![0x52; 32], Algorithm::Ed25519).expect("other");
        let account = AccountId::new(wallet.public_key().clone()).to_string();
        // Positive control: the account's key, signed by it, verifies.
        let signature = case.sign(&account, wallet.public_key(), &wallet);
        assert_eq!(
            case.verify(wallet.public_key(), &account, &signature),
            Ok(())
        );
        // The other key with a signature it really made over the preimage
        // that names it: valid cryptographically, refused by the binding.
        let other_signature = case.sign(&account, other.public_key(), &other);
        assert_eq!(
            case.verify(other.public_key(), &account, &other_signature),
            Err("connect_wallet_account_key_mismatch")
        );
        // The binding is decided before any signature work: a signature that
        // would fail verification still reports the binding.
        let garbage = WalletSignatureV1::new(
            Algorithm::Ed25519,
            Signature::try_new(wallet.private_key(), b"not the approval preimage")
                .expect("signature over another message"),
        );
        assert_eq!(
            case.verify(other.public_key(), &account, &garbage),
            Err("connect_wallet_account_key_mismatch")
        );
        assert_eq!(
            case.verify(wallet.public_key(), &account, &garbage),
            Err("connect_wallet_signature_invalid"),
            "with a binding key the same signature reaches verification"
        );
    }
    #[test]
    fn approval_key_of_another_algorithm_is_refused_before_the_binding() {
        let case = ApprovalCase::new();
        let wallet = KeyPair::try_from_seed(vec![0x61; 32], Algorithm::Ed25519).expect("wallet");
        let ml_dsa = KeyPair::try_from_seed(vec![0x62; 32], Algorithm::MlDsa).expect("ml-dsa");
        let account = AccountId::new(wallet.public_key().clone()).to_string();
        let signature = case.sign(&account, wallet.public_key(), &wallet);
        // An ML-DSA-65 key under an Ed25519 signature: the algorithm check
        // fires first, although the key does not bind the account either.
        assert_eq!(
            case.verify(ml_dsa.public_key(), &account, &signature),
            Err("connect_wallet_signature_algorithm_mismatch")
        );
        // The account's own key with a signature labelled for another
        // algorithm.
        let relabelled = WalletSignatureV1::new(Algorithm::MlDsa, signature.signature.clone());
        assert_eq!(
            case.verify(wallet.public_key(), &account, &relabelled),
            Err("connect_wallet_signature_algorithm_mismatch")
        );
    }
    #[test]
    fn ml_dsa_approvals_round_trip_with_exact_key_frame_lengths() {
        let case = ApprovalCase::new();
        for (algorithm, key_bytes, frame_len, control_len) in [
            (Algorithm::MlDsa, 1_952, 3_954, 17_585),
            (Algorithm::MlDsa87, 2_592, 5_234, 23_345),
        ] {
            let key = KeyPair::try_from_seed(vec![0x71; 32], algorithm).expect("ML-DSA key");
            assert_eq!(key.public_key().to_bytes().1.len(), key_bytes);
            let account = AccountId::new(key.public_key().clone()).to_string();
            let preimage = case.preimage(&account, key.public_key());
            let frame = tagged_value(&preimage, b"account_public_key").expect("key tag");
            assert_eq!(frame.len(), frame_len, "{algorithm} key frame");
            assert_eq!(frame.len(), 40 + 8 + 2 * (1 + key_bytes));
            let control_field = crate::connect::approve_key_field_for_tests(key.public_key());
            assert_eq!(
                control_field.len(),
                control_len,
                "{algorithm} control field"
            );
            assert_eq!(control_field.len(), 8 + 9 * (1 + key_bytes));
            let signature = case.sign(&account, key.public_key(), &key);
            assert_eq!(case.verify(key.public_key(), &account, &signature), Ok(()));
        }
    }
    #[test]
    fn session_id_rejects_same_label_different_genesis() {
        let app = [7; 1184];
        let nonce = [8u8; 16];
        assert_ne!(
            derive_session_id(&network_id(b"same-label-genesis-a"), &app, &nonce),
            derive_session_id(&network_id(b"same-label-genesis-b"), &app, &nonce)
        );
    }
}
