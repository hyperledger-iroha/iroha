//! Credentials for a Kaigi route through a `SoraNet` exit relay.
//!
//! Four parties appear here. The *hub* fans encrypted media out to a call's members and owns an
//! Ed25519 identity. The *issuer* is the call host's route key. The *holder* is one member's
//! ephemeral route key. The *relay* terminates the member's circuit and dials the hub.
//!
//! - The hub signs a [`KaigiRouteGrantV1`]. It opens one channel for one issuer and bounds it.
//!   A relay forwards only to hubs its operator configured, so the grant is what stops a relay
//!   from becoming an open proxy.
//! - The issuer signs a [`KaigiRouteTicketV1`] for each session. It names the relay, the channel
//!   (through the grant digest), the holder key, a one-use session and its validity window.
//! - The holder signs a [`KaigiRouteOpenV1`] over the transcript of its own circuit and the
//!   path it opens. A copied ticket is useless on another circuit, relay, stream or strict lane.
//! - The hub challenges the holder and the relay again, so a relay cannot act for a member.
//! - The issuer signs a [`KaigiRouteRevocationV1`] to end sessions before they expire.
//!
//! None of these objects names an account, a call or a network. They authorize transport only.
//! Media keys and membership come from the end-to-end handshake in the client SDK
//! (`specs/soranet/kaigi_over_soranet.md`).
use super::{Digest32, RelayId};
use iroha_crypto::{Algorithm, PrivateKey, PublicKey, Signature, ed25519_parse_signature};
use norito::codec::{Decode, Encode};

/// Longest interval in which a ticket can open its route.
pub const KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1: u64 = 2 * 60 * 1_000;
/// Longest lease of one session. A member renews with a fresh ticket.
pub const KAIGI_ROUTE_SESSION_MAX_MS_V1: u64 = 15 * 60 * 1_000;
/// Longest lifetime of a channel grant: the ledger call lifetime plus one hour to wind down.
pub const KAIGI_ROUTE_GRANT_MAX_MS_V1: u64 = 25 * 60 * 60 * 1_000;
/// Most concurrent sessions a grant can admit: a full room, its host and one replacement each.
pub const KAIGI_ROUTE_MAX_SESSIONS_V1: u32 = 2 * 4_097;
/// Most sessions one revocation can name. Raise the generation to end more.
pub const KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1: usize = 1_024;
/// Most encoded bytes of a grant, ticket, open or renewal message.
pub const KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1: usize = 4 * 1_024;
/// Most encoded bytes of a revocation. Norito takes two bytes for each byte of a session ID.
pub const KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1: usize = 72 * 1_024;
/// Most bytes of one opaque application payload, equal to the media wire bound.
pub const KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1: usize = 64 * 1_024;
/// Each hub frame occupies an integral number of these bytes on either link.
pub const KAIGI_ROUTE_FRAME_BLOCK_BYTES_V1: usize = 1_024;
/// Most encoded bytes of one hub frame, including its Norito envelope, length and zero fill.
pub const KAIGI_ROUTE_FRAME_MAX_BYTES_V1: usize = KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1 + 1_024;
/// Most bytes of one WebSocket message at a hub: a kind byte and the longest body of any kind.
pub const KAIGI_ROUTE_HUB_MESSAGE_MAX_BYTES_V1: usize =
    1 + if KAIGI_ROUTE_FRAME_MAX_BYTES_V1 > KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1 {
        KAIGI_ROUTE_FRAME_MAX_BYTES_V1
    } else {
        KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1
    };
/// Bytes that start every route record: a kind and a big-endian body length.
pub const KAIGI_ROUTE_RECORD_HEADER_BYTES_V1: usize = 5;

const GRANT_DOMAIN: &str = "iroha.soranet.kaigi.route.grant.v1";
const TICKET_DOMAIN: &str = "iroha.soranet.kaigi.route.ticket.v1";
const REVOCATION_DOMAIN: &str = "iroha.soranet.kaigi.route.revocation.v1";
const OPEN_DOMAIN: &str = "iroha.soranet.kaigi.route.open.v1";
const RENEW_DOMAIN: &str = "iroha.soranet.kaigi.route.renew.v1";
const HUB_HELLO_DOMAIN: &str = "iroha.soranet.kaigi.hub.hello.v1";
const HUB_RELAY_DOMAIN: &str = "iroha.soranet.kaigi.hub.relay.v1";
const HUB_HOLDER_DOMAIN: &str = "iroha.soranet.kaigi.hub.holder.v1";
const HUB_CLOSE_DOMAIN: &str = "iroha.soranet.kaigi.hub.close.v1";
const REPLAY_DOMAIN: &str = "iroha.soranet.kaigi.route.replay.v1";

/// Why a route credential was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KaigiRouteError {
    /// The message is not one bounded canonical Norito frame.
    #[error("Kaigi route message is malformed or not canonical")]
    Encoding,
    /// A key is not a strict Ed25519 key, or a signer is not the named key.
    #[error("Kaigi route key is invalid")]
    Key,
    /// A signature does not verify under the key the message names.
    #[error("Kaigi route signature is invalid")]
    Signature,
    /// An identifier is zero, a bound is outside its protocol range, or a list is not canonical.
    #[error("Kaigi route credential has an invalid field: {0}")]
    Field(&'static str),
    /// The validity window is empty, reversed or longer than the protocol allows.
    #[error("Kaigi route validity window is invalid")]
    Window,
    /// The credential is not valid yet.
    #[error("Kaigi route credential is not valid yet")]
    NotYetValid,
    /// The credential or its open window has expired.
    #[error("Kaigi route credential has expired")]
    Expired,
    /// The ticket names another channel, relay or issuer than the route it is presented for.
    #[error("Kaigi route credential is bound to another route")]
    Binding,
    /// The issuer revoked the session or its generation.
    #[error("Kaigi route session has been revoked")]
    Revoked,
}
type Result<T> = core::result::Result<T, KaigiRouteError>;

fn digest(domain: &str, parts: &[&[u8]]) -> Digest32 {
    let mut hasher = blake3::Hasher::new_derive_key(domain);
    for part in parts {
        hasher.update(&(part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    *hasher.finalize().as_bytes()
}

fn canonical<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>> {
    norito::encode_canonical(value).map_err(|_| KaigiRouteError::Encoding)
}

fn decode<T>(bytes: &[u8], limit: usize) -> Result<T>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    if bytes.is_empty() || bytes.len() > limit {
        return Err(KaigiRouteError::Encoding);
    }
    norito::decode_canonical(bytes).map_err(|_| KaigiRouteError::Encoding)
}

fn sign(key: &PrivateKey, message: &Digest32) -> Result<[u8; 64]> {
    if key.algorithm() != Algorithm::Ed25519 {
        return Err(KaigiRouteError::Key);
    }
    Signature::try_new(key, message)
        .ok()
        .and_then(|signature| signature.payload().try_into().ok())
        .ok_or(KaigiRouteError::Signature)
}

fn verify(key: &[u8; 32], message: &Digest32, signature: &[u8; 64]) -> Result<()> {
    let key = PublicKey::from_bytes(Algorithm::Ed25519, key).map_err(|_| KaigiRouteError::Key)?;
    ed25519_parse_signature(signature)
        .and_then(|signature| signature.verify(&key, message))
        .map_err(|_| KaigiRouteError::Signature)
}

fn strict_key(key: &[u8; 32]) -> Result<()> {
    iroha_crypto::ed25519_public_key_is_valid(key)
        .then_some(())
        .ok_or(KaigiRouteError::Key)
}

/// The raw bytes of an Ed25519 key pair's public half, as every route object names keys.
///
/// # Errors
/// Rejects any other algorithm.
pub fn route_public_key(key: &PrivateKey) -> Result<[u8; 32]> {
    let public = PublicKey::from(key.clone());
    let (algorithm, bytes) = public.try_to_bytes().map_err(|_| KaigiRouteError::Key)?;
    if algorithm != Algorithm::Ed25519 {
        return Err(KaigiRouteError::Key);
    }
    bytes.try_into().map_err(|_| KaigiRouteError::Key)
}

fn nonzero(name: &'static str, id: &Digest32) -> Result<()> {
    if id.iter().all(|byte| *byte == 0) {
        return Err(KaigiRouteError::Field(name));
    }
    Ok(())
}

/// What a hub admits on one channel.
// A credential of a few hundred bytes is copied only where the code says so.
#[allow(missing_copy_implementations)]
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteGrantBodyV1")]
pub struct KaigiRouteGrantBodyV1 {
    /// Ed25519 identity of the hub, which signs this grant.
    pub hub_public_key: [u8; 32],
    /// Random label of the call's fan-out group. It reveals nothing about the ledger call.
    pub channel_id: Digest32,
    /// Ed25519 key that issues tickets for the channel. Use a key made for this call only.
    pub issuer_public_key: [u8; 32],
    /// Concurrent sessions the hub admits.
    pub max_sessions: u32,
    /// Largest byte budget, both directions together, a ticket on this channel can carry.
    pub max_session_bytes: u64,
    /// First millisecond at which the grant holds.
    pub valid_after_ms: u64,
    /// First millisecond at which the grant no longer holds.
    pub expires_at_ms: u64,
}

/// A hub's signed admission of one channel and its issuer.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteGrantV1")]
pub struct KaigiRouteGrantV1 {
    /// What the hub admits.
    pub body: KaigiRouteGrantBodyV1,
    /// Hub signature over the domain-separated body.
    pub signature: [u8; 64],
}

impl KaigiRouteGrantV1 {
    /// Sign a grant with the hub identity named in its body.
    ///
    /// # Errors
    /// Rejects invalid fields, and a key other than the named hub identity.
    pub fn sign(body: KaigiRouteGrantBodyV1, hub: &PrivateKey) -> Result<Self> {
        Self::check(&body)?;
        if route_public_key(hub)? != body.hub_public_key {
            return Err(KaigiRouteError::Key);
        }
        let signature = sign(hub, &digest(GRANT_DOMAIN, &[&canonical(&body)?]))?;
        Ok(Self { body, signature })
    }

    fn check(body: &KaigiRouteGrantBodyV1) -> Result<()> {
        strict_key(&body.hub_public_key)?;
        strict_key(&body.issuer_public_key)?;
        nonzero("channel_id", &body.channel_id)?;
        if body.max_sessions == 0 || body.max_sessions > KAIGI_ROUTE_MAX_SESSIONS_V1 {
            return Err(KaigiRouteError::Field("max_sessions"));
        }
        if body.max_session_bytes == 0 {
            return Err(KaigiRouteError::Field("max_session_bytes"));
        }
        match body.expires_at_ms.checked_sub(body.valid_after_ms) {
            Some(1..=KAIGI_ROUTE_GRANT_MAX_MS_V1) => Ok(()),
            _ => Err(KaigiRouteError::Window),
        }
    }

    /// Verify the grant under the hub the verifier trusts, at `now_ms`.
    ///
    /// # Errors
    /// Rejects another hub, invalid fields, a bad signature and a time outside the window.
    pub fn verify(&self, hub_public_key: &[u8; 32], now_ms: u64) -> Result<()> {
        if &self.body.hub_public_key != hub_public_key {
            return Err(KaigiRouteError::Binding);
        }
        Self::check(&self.body)?;
        verify(
            hub_public_key,
            &digest(GRANT_DOMAIN, &[&canonical(&self.body)?]),
            &self.signature,
        )?;
        if now_ms < self.body.valid_after_ms {
            return Err(KaigiRouteError::NotYetValid);
        }
        if now_ms >= self.body.expires_at_ms {
            return Err(KaigiRouteError::Expired);
        }
        Ok(())
    }

    /// The route from `relay_id` to this channel. It commits to the hub, issuer, limits and
    /// lifetime in the grant, so a ticket for this route cannot be used under another grant.
    ///
    /// # Errors
    /// Propagates an encoding failure.
    pub fn route_id(&self, relay_id: &RelayId) -> Result<Digest32> {
        Ok(digest(
            "iroha.soranet.kaigi.route.id.v1",
            &[&canonical(&self.body)?, relay_id],
        ))
    }
}

/// Authority of one ephemeral key to hold one session of a route.
// A credential of a few hundred bytes is copied only where the code says so.
#[allow(missing_copy_implementations)]
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteTicketBodyV1")]
pub struct KaigiRouteTicketBodyV1 {
    /// Channel the session joins.
    pub channel_id: Digest32,
    /// Relay that may redeem the ticket. This is the relay's Ed25519 identity.
    pub relay_id: RelayId,
    /// Exact route from [`KaigiRouteGrantV1::route_id`].
    pub route_id: Digest32,
    /// Random one-use session identifier. It is the replay key at the relay and the hub.
    pub session_id: Digest32,
    /// Session this one continues, for an in-band renewal. An opening ticket has none.
    pub renews: Option<Digest32>,
    /// Ephemeral Ed25519 key the member made for this session.
    pub holder_public_key: [u8; 32],
    /// Issuer's membership generation. A revocation can end every earlier generation.
    pub generation: u64,
    /// Whether the hub accepts broadcast payloads from this session.
    pub may_broadcast: bool,
    /// Byte budget of the session, counting both directions.
    pub max_bytes: u64,
    /// First millisecond at which the ticket can open a route. Never later than the time of issue:
    /// a relay forgets the name of a revoked session once a ticket issued before that has ended.
    pub valid_after_ms: u64,
    /// First millisecond at which the ticket can no longer open a route.
    pub open_before_ms: u64,
    /// First millisecond at which the session ends unless it was renewed.
    pub expires_at_ms: u64,
}

/// An issuer-signed session ticket.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteTicketV1")]
pub struct KaigiRouteTicketV1 {
    /// What the issuer authorizes.
    pub body: KaigiRouteTicketBodyV1,
    /// Issuer signature over the domain-separated body.
    pub signature: [u8; 64],
}

impl KaigiRouteTicketV1 {
    /// Sign a ticket with the issuer key the grant names.
    ///
    /// # Errors
    /// Rejects invalid fields, a ticket outside its grant and any other signing key.
    pub fn sign(
        body: KaigiRouteTicketBodyV1,
        grant: &KaigiRouteGrantV1,
        issuer: &PrivateKey,
    ) -> Result<Self> {
        Self::check(&body, grant)?;
        if route_public_key(issuer)? != grant.body.issuer_public_key {
            return Err(KaigiRouteError::Key);
        }
        let signature = sign(issuer, &digest(TICKET_DOMAIN, &[&canonical(&body)?]))?;
        Ok(Self { body, signature })
    }

    fn check(body: &KaigiRouteTicketBodyV1, grant: &KaigiRouteGrantV1) -> Result<()> {
        nonzero("session_id", &body.session_id)?;
        strict_key(&body.relay_id)?;
        strict_key(&body.holder_public_key)?;
        if body.renews == Some(body.session_id) {
            return Err(KaigiRouteError::Field("renews"));
        }
        if body.max_bytes == 0 || body.max_bytes > grant.body.max_session_bytes {
            return Err(KaigiRouteError::Field("max_bytes"));
        }
        if body.channel_id != grant.body.channel_id
            || body.route_id != grant.route_id(&body.relay_id)?
        {
            return Err(KaigiRouteError::Binding);
        }
        let open = body.open_before_ms.checked_sub(body.valid_after_ms);
        let session = body.expires_at_ms.checked_sub(body.valid_after_ms);
        match (open, session) {
            (Some(open @ 1..=KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1), Some(session))
                if open <= session
                    && session <= KAIGI_ROUTE_SESSION_MAX_MS_V1
                    && body.valid_after_ms >= grant.body.valid_after_ms
                    && body.expires_at_ms <= grant.body.expires_at_ms =>
            {
                Ok(())
            }
            _ => Err(KaigiRouteError::Window),
        }
    }

    /// Verify the ticket under an already verified grant, for redemption at `relay_id`.
    ///
    /// This does not consume the ticket. Reserve [`Self::replay_id`] durably before acting.
    ///
    /// # Errors
    /// Rejects invalid fields, another relay, a bad signature and a time outside the open window.
    pub fn verify(&self, grant: &KaigiRouteGrantV1, relay_id: &RelayId, now_ms: u64) -> Result<()> {
        if &self.body.relay_id != relay_id {
            return Err(KaigiRouteError::Binding);
        }
        Self::check(&self.body, grant)?;
        verify(
            &grant.body.issuer_public_key,
            &digest(TICKET_DOMAIN, &[&canonical(&self.body)?]),
            &self.signature,
        )?;
        if now_ms < self.body.valid_after_ms {
            return Err(KaigiRouteError::NotYetValid);
        }
        if now_ms >= self.body.open_before_ms {
            return Err(KaigiRouteError::Expired);
        }
        Ok(())
    }

    /// Digest naming this exact ticket in every later proof of the session.
    ///
    /// # Errors
    /// Propagates an encoding failure.
    pub fn digest(&self) -> Result<Digest32> {
        Ok(digest(TICKET_DOMAIN, &[&canonical(&self.body)?]))
    }

    /// Key under which a verifier records the one use of this ticket.
    ///
    /// The issuer is part of the key, so one issuer cannot consume another's session IDs.
    #[must_use]
    pub fn replay_id(&self, issuer_public_key: &[u8; 32]) -> Digest32 {
        digest(REPLAY_DOMAIN, &[issuer_public_key, &self.body.session_id])
    }
}

/// The two disjoint path namespaces inside an authenticated circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KaigiRoutePathV1 {
    /// QUIC stream ID including its initiator and direction bits. Zero is reserved for admission.
    Stream(u64),
    /// Nonzero logical ID of an Exit / Bulk lane of the strict core profile.
    StrictExit(u64),
}

/// Where a holder presents its proof on one authenticated circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KaigiCircuitBindingV1 {
    /// Transcript hash both ends derived in the circuit handshake.
    pub transcript_hash: Digest32,
    /// Authenticated transport, service and identifier of this route.
    pub path: KaigiRoutePathV1,
}

/// First message on a Kaigi exit stream, after the fixed `RouteOpen` frame.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteOpenV1")]
pub struct KaigiRouteOpenV1 {
    /// The hub's admission of the channel.
    pub grant: KaigiRouteGrantV1,
    /// The issuer's admission of this holder.
    pub ticket: KaigiRouteTicketV1,
    /// Holder signature over the ticket, the circuit transcript and the exact transport path.
    pub proof: [u8; 64],
}

impl KaigiRouteOpenV1 {
    fn message(ticket: &KaigiRouteTicketV1, circuit: &KaigiCircuitBindingV1) -> Result<Digest32> {
        let domain = if ticket.body.renews.is_some() {
            RENEW_DOMAIN
        } else {
            OPEN_DOMAIN
        };
        let (profile, id): (&[u8], u64) = match circuit.path {
            KaigiRoutePathV1::Stream(id) if id != 0 && id < (1 << 62) && id % 4 == 0 => {
                (b"quic.stream.v1", id)
            }
            KaigiRoutePathV1::StrictExit(id) if id != 0 => (b"strict.core.exit.bulk.v1", id),
            _ => return Err(KaigiRouteError::Binding),
        };
        Ok(digest(
            domain,
            &[
                &ticket.digest()?,
                &circuit.transcript_hash,
                profile,
                &id.to_be_bytes(),
            ],
        ))
    }

    /// Prove possession of the holder key on one circuit path.
    ///
    /// # Errors
    /// Rejects a key other than the ticket's holder.
    pub fn sign(
        grant: KaigiRouteGrantV1,
        ticket: KaigiRouteTicketV1,
        circuit: &KaigiCircuitBindingV1,
        holder: &PrivateKey,
    ) -> Result<Self> {
        if route_public_key(holder)? != ticket.body.holder_public_key {
            return Err(KaigiRouteError::Key);
        }
        let proof = sign(holder, &Self::message(&ticket, circuit)?)?;
        Ok(Self {
            grant,
            ticket,
            proof,
        })
    }

    /// Verify the grant, the ticket and the holder's possession on this circuit path.
    ///
    /// `renews` is the live session a renewal must continue, and `None` for an opening.
    /// Consume the ticket's replay ID after this succeeds and before any forwarding.
    ///
    /// # Errors
    /// Rejects any part that is invalid, expired or bound elsewhere.
    pub fn verify(
        &self,
        hub_public_key: &[u8; 32],
        relay_id: &RelayId,
        circuit: &KaigiCircuitBindingV1,
        renews: Option<&Digest32>,
        now_ms: u64,
    ) -> Result<()> {
        if self.ticket.body.renews.as_ref() != renews {
            return Err(KaigiRouteError::Binding);
        }
        self.grant.verify(hub_public_key, now_ms)?;
        self.ticket.verify(&self.grant, relay_id, now_ms)?;
        verify(
            &self.ticket.body.holder_public_key,
            &Self::message(&self.ticket, circuit)?,
            &self.proof,
        )
    }

    /// Encode the bounded wire message.
    ///
    /// # Errors
    /// Propagates an encoding failure.
    pub fn encode_wire(&self) -> Result<Vec<u8>> {
        canonical(self)
    }

    /// Decode one bounded canonical message. This verifies no signature.
    ///
    /// # Errors
    /// Rejects oversized, trailing or noncanonical bytes.
    pub fn decode_wire(bytes: &[u8]) -> Result<Self> {
        decode(bytes, KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1)
    }
}

/// Sessions and generations an issuer has ended.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteRevocationBodyV1")]
pub struct KaigiRouteRevocationBodyV1 {
    /// Channel the revocation applies to.
    pub channel_id: Digest32,
    /// Position in the issuer's sequence for this channel, from one.
    pub sequence: u64,
    /// Lowest generation that remains admitted.
    pub min_generation: u64,
    /// Ended sessions in strictly ascending order. Each revocation repeats every session whose
    /// ticket has not expired, so a verifier needs only the latest one.
    pub revoked_sessions: Vec<Digest32>,
    /// Issue time.
    pub issued_at_ms: u64,
}

/// An issuer-signed revocation. The highest sequence for a channel replaces the others.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteRevocationV1")]
pub struct KaigiRouteRevocationV1 {
    /// What the issuer has ended.
    pub body: KaigiRouteRevocationBodyV1,
    /// Issuer signature over the domain-separated body.
    pub signature: [u8; 64],
}

impl KaigiRouteRevocationV1 {
    fn check(body: &KaigiRouteRevocationBodyV1) -> Result<()> {
        nonzero("channel_id", &body.channel_id)?;
        if body.sequence == 0 {
            return Err(KaigiRouteError::Field("sequence"));
        }
        if body.revoked_sessions.len() > KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1
            || !body
                .revoked_sessions
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        {
            return Err(KaigiRouteError::Field("revoked_sessions"));
        }
        Ok(())
    }

    /// Sign a revocation with the channel's issuer key.
    ///
    /// # Errors
    /// Rejects a zero channel or sequence and a list that is not strictly ascending and bounded.
    pub fn sign(body: KaigiRouteRevocationBodyV1, issuer: &PrivateKey) -> Result<Self> {
        Self::check(&body)?;
        let signature = sign(issuer, &digest(REVOCATION_DOMAIN, &[&canonical(&body)?]))?;
        Ok(Self { body, signature })
    }

    /// Verify the revocation for the channel of an already verified grant.
    ///
    /// # Errors
    /// Rejects another channel, invalid fields and a bad signature.
    pub fn verify(&self, grant: &KaigiRouteGrantBodyV1) -> Result<()> {
        if self.body.channel_id != grant.channel_id {
            return Err(KaigiRouteError::Binding);
        }
        Self::check(&self.body)?;
        verify(
            &grant.issuer_public_key,
            &digest(REVOCATION_DOMAIN, &[&canonical(&self.body)?]),
            &self.signature,
        )
    }

    /// Refuse a ticket this revocation ended.
    ///
    /// # Errors
    /// Returns [`KaigiRouteError::Revoked`] for an ended session or generation. A renewal
    /// cannot outlive the revocation of the session it continues.
    pub fn admit(&self, ticket: &KaigiRouteTicketBodyV1) -> Result<()> {
        let ended = |session: &Digest32| self.body.revoked_sessions.binary_search(session).is_ok();
        if ticket.generation < self.body.min_generation
            || ended(&ticket.session_id)
            || ticket.renews.as_ref().is_some_and(ended)
        {
            return Err(KaigiRouteError::Revoked);
        }
        Ok(())
    }

    /// Encode the bounded wire message.
    ///
    /// # Errors
    /// Propagates an encoding failure.
    pub fn encode_wire(&self) -> Result<Vec<u8>> {
        canonical(self)
    }

    /// Decode one bounded canonical message. This verifies no signature.
    ///
    /// # Errors
    /// Rejects oversized, trailing or noncanonical bytes.
    pub fn decode_wire(bytes: &[u8]) -> Result<Self> {
        decode(bytes, KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1)
    }
}

/// First message a relay sends a hub, in answer to the hub's nonce.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiHubOpenV1")]
pub struct KaigiHubOpenV1 {
    /// The hub's own admission of the channel.
    pub grant: KaigiRouteGrantV1,
    /// The ticket the relay has verified and consumed.
    pub ticket: KaigiRouteTicketV1,
    /// Relay signature over the ticket and the hub's nonce.
    pub relay_proof: [u8; 64],
}

impl KaigiHubOpenV1 {
    /// Sign the request with the relay identity the ticket names.
    ///
    /// # Errors
    /// Rejects any other relay key.
    pub fn sign(
        grant: KaigiRouteGrantV1,
        ticket: KaigiRouteTicketV1,
        hub_nonce: &Digest32,
        relay: &PrivateKey,
    ) -> Result<Self> {
        if route_public_key(relay)? != ticket.body.relay_id {
            return Err(KaigiRouteError::Key);
        }
        let relay_proof = sign(
            relay,
            &digest(HUB_RELAY_DOMAIN, &[&ticket.digest()?, hub_nonce]),
        )?;
        Ok(Self {
            grant,
            ticket,
            relay_proof,
        })
    }

    /// Verify the credentials and the relay's freshness at the hub that made `hub_nonce`.
    ///
    /// # Errors
    /// Rejects any part that is invalid, expired or bound elsewhere.
    pub fn verify(
        &self,
        hub_public_key: &[u8; 32],
        hub_nonce: &Digest32,
        now_ms: u64,
    ) -> Result<()> {
        self.grant.verify(hub_public_key, now_ms)?;
        let relay_id = self.ticket.body.relay_id;
        self.ticket.verify(&self.grant, &relay_id, now_ms)?;
        verify(
            &relay_id,
            &digest(HUB_RELAY_DOMAIN, &[&self.ticket.digest()?, hub_nonce]),
            &self.relay_proof,
        )
    }

    /// Encode the bounded wire message.
    ///
    /// # Errors
    /// Propagates an encoding failure.
    pub fn encode_wire(&self) -> Result<Vec<u8>> {
        canonical(self)
    }

    /// Decode one bounded canonical message. This verifies no signature.
    ///
    /// # Errors
    /// Rejects oversized, trailing or noncanonical bytes.
    pub fn decode_wire(bytes: &[u8]) -> Result<Self> {
        decode(bytes, KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1)
    }
}

/// How a hub treats a payload its receiver is too slow to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiRouteClassV1")]
pub enum KaigiRouteClassV1 {
    /// Handshakes, key packets and other payloads the call cannot lose. The hub never drops
    /// one: it ends the session of a receiver whose bounded queue is full.
    Control,
    /// Encrypted media. The hub drops the oldest one when the receiver's queue is full and
    /// reports the loss.
    Media,
}

/// One frame between a member and the hub. The relay forwards it without reading it, and the
/// hub cannot open the payloads.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiHubFrameV1")]
pub enum KaigiHubFrameV1 {
    /// Hub to member: prove the hub's identity and challenge the holder key.
    Hello {
        /// Fresh random challenge.
        nonce: Digest32,
        /// Hub signature over the ticket and the nonce.
        signature: [u8; 64],
    },
    /// Member to hub: prove possession of the holder key.
    Prove {
        /// Holder signature over the ticket, the hub identity and the nonce.
        signature: [u8; 64],
    },
    /// Hub to member: the session is live under this label.
    Joined {
        /// Label of this session, unique in the channel for the hub's lifetime.
        label: u32,
        /// Labels already live, in ascending order.
        peers: Vec<u32>,
    },
    /// Hub to member: another session became live.
    PeerJoined {
        /// Its label.
        label: u32,
    },
    /// Hub to member: another session ended.
    PeerLeft {
        /// Its label.
        label: u32,
    },
    /// Member to hub: deliver one payload.
    Send {
        /// Treatment under pressure.
        class: KaigiRouteClassV1,
        /// One receiver, or every other live session.
        to: Option<u32>,
        /// Opaque end-to-end encrypted or authenticated bytes.
        payload: Vec<u8>,
    },
    /// Hub to member: one payload from another session. The label is routing information. The
    /// end-to-end handshake alone authenticates its sender.
    Deliver {
        /// Treatment under pressure.
        class: KaigiRouteClassV1,
        /// Label of the sending session.
        from: u32,
        /// The exact bytes that were sent.
        payload: Vec<u8>,
    },
    /// Hub to member: media for this session was dropped since the last report.
    Dropped {
        /// Number of payloads dropped.
        count: u64,
    },
}

impl KaigiHubFrameV1 {
    /// Create the hub's opening challenge.
    ///
    /// # Errors
    /// Rejects a key other than an Ed25519 hub identity.
    pub fn hello(ticket: &KaigiRouteTicketV1, nonce: Digest32, hub: &PrivateKey) -> Result<Self> {
        let signature = sign(hub, &digest(HUB_HELLO_DOMAIN, &[&ticket.digest()?, &nonce]))?;
        Ok(Self::Hello { nonce, signature })
    }

    /// Verify the hub's identity and answer its challenge with the holder key.
    ///
    /// # Errors
    /// Rejects any other frame, another hub and another holder key.
    pub fn answer(
        &self,
        ticket: &KaigiRouteTicketV1,
        hub_public_key: &[u8; 32],
        holder: &PrivateKey,
    ) -> Result<Self> {
        let Self::Hello { nonce, signature } = self else {
            return Err(KaigiRouteError::Encoding);
        };
        if route_public_key(holder)? != ticket.body.holder_public_key {
            return Err(KaigiRouteError::Key);
        }
        let ticket = ticket.digest()?;
        verify(
            hub_public_key,
            &digest(HUB_HELLO_DOMAIN, &[&ticket, nonce]),
            signature,
        )?;
        let message = digest(HUB_HOLDER_DOMAIN, &[&ticket, hub_public_key, nonce]);
        Ok(Self::Prove {
            signature: sign(holder, &message)?,
        })
    }

    /// Verify a member's answer to `nonce`.
    ///
    /// # Errors
    /// Rejects any other frame and a signature by another key.
    pub fn verify_answer(
        &self,
        ticket: &KaigiRouteTicketV1,
        hub_public_key: &[u8; 32],
        nonce: &Digest32,
    ) -> Result<()> {
        let Self::Prove { signature } = self else {
            return Err(KaigiRouteError::Encoding);
        };
        verify(
            &ticket.body.holder_public_key,
            &digest(
                HUB_HOLDER_DOMAIN,
                &[&ticket.digest()?, hub_public_key, nonce],
            ),
            signature,
        )
    }

    /// Encode one canonical Norito frame with a big-endian length and minimal zero fill.
    ///
    /// # Errors
    /// Rejects an empty or oversized payload and an oversized peer list.
    pub fn encode_wire(&self) -> Result<Vec<u8>> {
        self.check()?;
        let encoded = canonical(self)?;
        let length = u32::try_from(encoded.len()).map_err(|_| KaigiRouteError::Encoding)?;
        let padded = Self::padded_size(encoded.len())?;
        let mut wire = Vec::with_capacity(padded);
        wire.extend_from_slice(&length.to_be_bytes());
        wire.extend_from_slice(&encoded);
        wire.resize(padded, 0);
        Ok(wire)
    }

    fn padded_size(length: usize) -> Result<usize> {
        length
            .checked_add(4)
            .and_then(|size| size.checked_next_multiple_of(KAIGI_ROUTE_FRAME_BLOCK_BYTES_V1))
            .filter(|size| *size <= KAIGI_ROUTE_FRAME_MAX_BYTES_V1)
            .ok_or(KaigiRouteError::Encoding)
    }

    /// Decode one bounded canonical frame.
    ///
    /// # Errors
    /// Rejects oversized, trailing or noncanonical bytes.
    pub fn decode_wire(bytes: &[u8]) -> Result<Self> {
        let (length, body) = bytes.split_first_chunk().ok_or(KaigiRouteError::Encoding)?;
        let length = u32::from_be_bytes(*length) as usize;
        if bytes.len() != Self::padded_size(length)? || body[length..].iter().any(|&b| b != 0) {
            return Err(KaigiRouteError::Encoding);
        }
        let frame: Self = decode(&body[..length], KAIGI_ROUTE_FRAME_MAX_BYTES_V1)?;
        frame.check()?;
        Ok(frame)
    }

    fn check(&self) -> Result<()> {
        match self {
            Self::Send { payload, .. } | Self::Deliver { payload, .. }
                if payload.is_empty() || payload.len() > KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1 =>
            {
                Err(KaigiRouteError::Field("payload"))
            }
            Self::Joined { label, peers }
                if peers.len() >= KAIGI_ROUTE_MAX_SESSIONS_V1 as usize
                    || peers.contains(label)
                    || !peers.windows(2).all(|pair| pair[0] < pair[1]) =>
            {
                Err(KaigiRouteError::Field("peers"))
            }
            _ => Ok(()),
        }
    }
}

/// Kind of one record on a route. The same kinds frame the exit stream and the hub socket.
///
/// On the exit stream a record is `kind:u8 · length:u32 (big endian) · body`. On the hub's
/// WebSocket one binary message is `kind:u8 · body`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KaigiRouteRecordKindV1 {
    /// A [`KaigiHubFrameV1`] between member and hub. The relay forwards it unread.
    Frame = 0,
    /// A [`KaigiRouteOpenV1`]: the opening message, or a renewal on the live stream. The relay
    /// verifies it, then passes the grant and ticket on as [`Self::HubOpen`].
    Open = 1,
    /// A [`KaigiRouteRevocationV1`], from the issuer to the hub and from the hub to every relay.
    Revocation = 2,
    /// One [`KaigiRouteCloseV1`] byte. A local ending or refusal, with no hub attribution.
    Close = 3,
    /// Relay to member: the hub admitted the opening or renewal. The body is the session ID.
    Accepted = 4,
    /// Hub to relay: 32 fresh random bytes for the next [`Self::HubOpen`].
    HubNonce = 5,
    /// Relay to hub: a [`KaigiHubOpenV1`].
    HubOpen = 6,
    /// Hub to member through the relay: the final [`KaigiHubCloseV1`] after a successful join.
    HubClose = 7,
}

impl KaigiRouteRecordKindV1 {
    /// Resolve a kind byte.
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Frame,
            1 => Self::Open,
            2 => Self::Revocation,
            3 => Self::Close,
            4 => Self::Accepted,
            5 => Self::HubNonce,
            6 => Self::HubOpen,
            7 => Self::HubClose,
            _ => return None,
        })
    }

    /// Longest body a receiver reads for this kind. Check it before allocating.
    #[must_use]
    pub const fn max_body_bytes(self) -> usize {
        match self {
            Self::Frame => KAIGI_ROUTE_FRAME_MAX_BYTES_V1,
            Self::Open | Self::HubOpen => KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1,
            Self::Revocation => KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1,
            Self::Close => 1,
            Self::HubClose => 512,
            Self::Accepted | Self::HubNonce => 32,
        }
    }

    /// Encode an exit-stream record header.
    ///
    /// # Errors
    /// Rejects an empty body and one longer than this kind admits.
    pub fn header(self, body_len: usize) -> Result<[u8; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1]> {
        if body_len == 0 || body_len > self.max_body_bytes() {
            return Err(KaigiRouteError::Encoding);
        }
        let length = u32::try_from(body_len).map_err(|_| KaigiRouteError::Encoding)?;
        let mut header = [self as u8; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1];
        header[1..].copy_from_slice(&length.to_be_bytes());
        Ok(header)
    }

    /// Parse an exit-stream record header into its kind and admitted body length.
    ///
    /// # Errors
    /// Rejects an unknown kind, an empty body and one longer than the kind admits.
    pub fn parse_header(header: [u8; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1]) -> Result<(Self, usize)> {
        let [kind, length @ ..] = header;
        let kind = Self::from_u8(kind).ok_or(KaigiRouteError::Encoding)?;
        let length =
            usize::try_from(u32::from_be_bytes(length)).map_err(|_| KaigiRouteError::Encoding)?;
        if length == 0 || length > kind.max_body_bytes() {
            return Err(KaigiRouteError::Encoding);
        }
        Ok((kind, length))
    }
}

/// Why a route ended or never opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KaigiRouteCloseV1 {
    /// The peer left in good order.
    Left = 0,
    /// The credential was refused. Retrying with it cannot succeed.
    Refused = 1,
    /// The lease expired without a renewal.
    Expired = 2,
    /// The issuer ended the session.
    Revoked = 3,
    /// The byte budget is spent.
    Budget = 4,
    /// The member read too slowly to keep its control queue bounded.
    Slow = 5,
    /// The relay or hub has no capacity. Try another relay.
    Busy = 6,
    /// The hub could not be reached or dropped the route. Try another relay.
    Unavailable = 7,
}

impl KaigiRouteCloseV1 {
    /// Resolve a close code.
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Left,
            1 => Self::Refused,
            2 => Self::Expired,
            3 => Self::Revoked,
            4 => Self::Budget,
            5 => Self::Slow,
            6 => Self::Busy,
            7 => Self::Unavailable,
            _ => return None,
        })
    }
}

/// A terminal hub statement for one joined connection. The initial holder challenge and ticket
/// identify that connection even if a renewal races with teardown. This never proves membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soranet::kaigi_route::KaigiHubCloseV1")]
pub struct KaigiHubCloseV1 {
    /// Nonce of the hub's signed holder challenge, unchanged across renewals.
    pub challenge: Digest32,
    /// Discriminant of [`KaigiRouteCloseV1`].
    pub code: u8,
    /// Hub signature over the opening ticket digest, challenge and code.
    pub signature: [u8; 64],
}

impl KaigiHubCloseV1 {
    fn message(opening: &Digest32, challenge: &Digest32, code: u8) -> Digest32 {
        digest(HUB_CLOSE_DOMAIN, &[opening, challenge, &[code]])
    }

    /// Sign an ending once the holder has answered its challenge.
    ///
    /// # Errors
    /// Rejects an invalid signing key.
    pub fn sign(
        opening: &Digest32,
        challenge: Digest32,
        code: KaigiRouteCloseV1,
        hub: &PrivateKey,
    ) -> Result<Self> {
        let code = code as u8;
        let signature = sign(hub, &Self::message(opening, &challenge, code))?;
        Ok(Self {
            challenge,
            code,
            signature,
        })
    }

    /// Authenticate an ending against the original ticket digest and the verified hub hello.
    ///
    /// # Errors
    /// Rejects an unknown code, another connection or a signature by another key.
    pub fn verify(
        &self,
        hub: &[u8; 32],
        opening: &Digest32,
        challenge: &Digest32,
    ) -> Result<KaigiRouteCloseV1> {
        if challenge != &self.challenge {
            return Err(KaigiRouteError::Binding);
        }
        let code = KaigiRouteCloseV1::from_u8(self.code).ok_or(KaigiRouteError::Field("code"))?;
        verify(
            hub,
            &Self::message(opening, challenge, self.code),
            &self.signature,
        )?;
        Ok(code)
    }

    /// Encode this close proof in canonical Norito.
    ///
    /// # Errors
    /// Rejects a malformed code or a serialization failure.
    pub fn encode_wire(&self) -> Result<Vec<u8>> {
        KaigiRouteCloseV1::from_u8(self.code).ok_or(KaigiRouteError::Field("code"))?;
        canonical(self)
    }

    /// Decode one close proof before verifying the signature and session binding.
    ///
    /// # Errors
    /// Rejects unknown codes and malformed, oversized or noncanonical messages.
    pub fn decode_wire(bytes: &[u8]) -> Result<Self> {
        let proof: Self = decode(bytes, KaigiRouteRecordKindV1::HubClose.max_body_bytes())?;
        KaigiRouteCloseV1::from_u8(proof.code).ok_or(KaigiRouteError::Field("code"))?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests;
