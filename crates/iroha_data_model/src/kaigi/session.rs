//! Typed, bounded ledger state of a Kaigi call.
//!
//! The first Kaigi module keeps a whole call as one JSON value in its domain's metadata. The
//! `iroha.kaigi.sessions.v1` addition stores a call in four typed tables instead:
//!
//! - `world.kaigi_calls` holds one bounded [`KaigiCallV1`] header per call.
//! - `world.kaigi_roster_pages` holds the live seats, at most [`KAIGI_ROSTER_PAGE_SEATS_V1`] on
//!   each page. The header counts the seats of every page, so a reader that verified the header
//!   knows which pages to read and detects a page that is missing or cut short.
//! - `world.kaigi_seats` holds what outlives a departure: the participation sequence and the
//!   host's admission decision.
//! - `world.kaigi_deposits` holds the money a member set aside to pay for the call.
//!
//! A join or leave rewrites one header and one page, whatever the size of the room.
//!
//! # Three identities
//!
//! A seat belongs to its *owner*, the account that first took it. The owner never changes. The
//! *signing authority* is the owner's active account-ID rekey successor, which the ledger
//! resolves when it executes an instruction. The *media key* signs media handshakes off the
//! ledger. Each member names its own, for one call, so an account key never has to be online for
//! media and a multisig account can take part.
//!
//! # Replay
//!
//! No list of used nullifiers is kept. An authorization proof binds the network, the call, the
//! host, the owner, the action and the participation sequence, and its nullifier is a function
//! of exactly those values. The ledger owns the sequence and advances it at every departure, so
//! a proof fits one state of one seat. A usage statement binds the segment counter the same way.

use std::num::NonZeroU64;

use iroha_crypto::{
    Algorithm, Hash, HashOf, PrivateKey, PublicKey, Signature, ed25519_parse_signature,
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::{Numeric, Quantity, RoundingMode};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{
    KAIGI_CALL_LIFETIME_MS_V1, KAIGI_MAX_PARTICIPANTS_V1, KAIGI_RELAY_MANIFEST_MAX_HOPS_V1,
    KAIGI_RELAY_MANIFEST_MIN_HOPS_V1, KaigiId, KaigiParticipantCommitment, KaigiPrivacyMode,
    KaigiRelayManifest, KaigiRoomPolicy, KaigiStatus, kaigi_cumulative_gas_v1,
    scalar::KaigiAuthorizationScalarV1,
};
use crate::{NetworkId, account::AccountId, asset::AssetDefinitionId};

/// Most live seats on one roster page.
pub const KAIGI_ROSTER_PAGE_SEATS_V1: usize = 256;
/// Most roster pages of one call. A header and all its pages fit one certified State read.
pub const KAIGI_ROSTER_MAX_PAGES_V1: usize = KAIGI_MAX_PARTICIPANTS_V1 / KAIGI_ROSTER_PAGE_SEATS_V1;
/// Most seat rows one call retains: live members, past private members, invitations and bans.
pub const KAIGI_RETAINED_SEATS_MAX_V1: u32 = 65_536;
/// Most deposits one call has open at a time.
pub const KAIGI_OPEN_DEPOSITS_MAX_V1: u32 = 65_536;
/// Most canonical bytes of a call's title, description and metadata together.
pub const KAIGI_CALL_PROFILE_MAX_BYTES_V1: usize = 8 * 1_024;
/// Most seat rows one instruction removes from a closed call.
pub const KAIGI_PRUNE_SEATS_V1: usize = 256;
/// How long a closed call stays readable before anyone can remove it.
pub const KAIGI_CLOSED_RETENTION_MS_V1: u64 = 7 * 24 * 60 * 60 * 1_000;
/// Shortest time a host has to claim after a member leaves or the call closes.
pub const KAIGI_CLAIM_WINDOW_MIN_MS_V1: u64 = 10 * 60 * 1_000;
/// Longest time a host can hold a departed member's unclaimed deposit.
pub const KAIGI_CLAIM_WINDOW_MAX_MS_V1: u64 = 24 * 60 * 60 * 1_000;

const INSTANCE_TAG: &[u8] = b"iroha:kaigi:instance:v1\0";
const VOUCHER_TAG: &[u8] = b"iroha:kaigi:usage-voucher:v1\0";
const MS_PER_MINUTE: u32 = 60_000;

/// Identity of a member's media key: the hash of the complete public key.
///
/// The ledger never verifies a signature with this key. It records which key the seat's owner
/// vouched for. Peers compare it with the key a handshake presents.
pub type KaigiMediaKeyIdV1 = HashOf<PublicKey>;

/// Why a Kaigi session value was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KaigiSessionError {
    /// A stored header breaks one of its own bounds.
    #[error("Kaigi call state is inconsistent: {0}")]
    Call(&'static str),
    /// A roster page is unsorted, too long, or disagrees with its header.
    #[error("Kaigi roster page is inconsistent: {0}")]
    Page(&'static str),
    /// A tariff names an empty price or a claim window outside its bounds.
    #[error("Kaigi tariff is invalid: {0}")]
    Tariff(&'static str),
    /// A charge does not fit the asset's numeric domain.
    #[error("Kaigi usage charge is not representable")]
    Charge,
    /// A voucher key is not a strict Ed25519 key, or the signature does not verify.
    #[error("Kaigi usage voucher is not authentic")]
    Voucher,
}

type Result<T> = core::result::Result<T, KaigiSessionError>;

/// One hop of the relay route a host advertises.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiRelayRouteHopV1")]
pub struct KaigiRelayRouteHopV1 {
    /// Registered relay account.
    pub relay_id: AccountId,
    /// Hash of the HPKE key in the relay's registration, which a client reads there.
    pub hpke_key: Hash,
    /// Relative weight for path selection.
    pub weight: u8,
}

/// The relay route a host advertises, without the relays' long HPKE keys.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiRelayRouteV1")]
pub struct KaigiRelayRouteV1 {
    /// Hops in path order.
    pub hops: Vec<KaigiRelayRouteHopV1>,
    /// First millisecond at which the route no longer holds.
    pub expiry_ms: u64,
}

impl From<&KaigiRelayManifest> for KaigiRelayRouteV1 {
    fn from(manifest: &KaigiRelayManifest) -> Self {
        Self {
            hops: manifest
                .hops
                .iter()
                .map(|hop| KaigiRelayRouteHopV1 {
                    relay_id: hop.relay_id.clone(),
                    hpke_key: Hash::new(&hop.hpke_public_key),
                    weight: hop.weight,
                })
                .collect(),
            expiry_ms: manifest.expiry_ms,
        }
    }
}

/// What a host charges, fixed for the life of the call.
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
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiTariffV1")]
pub struct KaigiTariffV1 {
    /// Asset in which members pay.
    pub asset: AssetDefinitionId,
    /// Price of one minute of acknowledged service.
    pub price_per_minute: Quantity,
    /// Time the host has to claim after a member leaves or the call closes.
    pub claim_window_ms: u64,
}

impl KaigiTariffV1 {
    /// Check the bounds that do not depend on the asset.
    ///
    /// # Errors
    /// Rejects a zero price and a claim window outside its bounds.
    pub fn check(&self) -> Result<()> {
        if self.price_per_minute.is_zero() {
            return Err(KaigiSessionError::Tariff("price must be positive"));
        }
        if !(KAIGI_CLAIM_WINDOW_MIN_MS_V1..=KAIGI_CLAIM_WINDOW_MAX_MS_V1)
            .contains(&self.claim_window_ms)
        {
            return Err(KaigiSessionError::Tariff("claim window is out of bounds"));
        }
        Ok(())
    }

    /// Check that every charge for time within one call fits an asset with `scale` decimal places.
    ///
    /// Pricing the longest call alone does not show this: a whole number of minutes can need fewer
    /// digits than a shorter time with a fraction.
    ///
    /// # Errors
    /// Refuses a price for which some charge could leave the asset's numeric domain.
    pub fn check_charges(&self, scale: u32) -> Result<()> {
        let unit = Numeric::try_new(1_u32, scale).map_err(|_| KaigiSessionError::Charge)?;
        // Counted in the asset's smallest unit, no charge exceeds the price times the milliseconds.
        self.price_per_minute
            .try_mul_div_decimal_round(
                &Numeric::from(KAIGI_CALL_LIFETIME_MS_V1),
                &unit,
                0,
                RoundingMode::TowardZero,
            )
            .map(drop)
            .map_err(|_| KaigiSessionError::Charge)
    }

    /// Price of `duration_ms` of cumulative service, rounded down to `scale` decimal places.
    ///
    /// Always price the cumulative time and pay the difference to what was already paid.
    /// Rounding then happens once and cannot add up over many claims.
    ///
    /// # Errors
    /// Fails when the exact product leaves the asset's numeric domain.
    pub fn charge(&self, duration_ms: u64, scale: u32) -> Result<Quantity> {
        self.price_per_minute
            .try_mul_div_decimal_round(
                &Numeric::from(duration_ms),
                &Numeric::from(MS_PER_MINUTE),
                scale,
                RoundingMode::TowardZero,
            )
            .map_err(|_| KaigiSessionError::Charge)
    }
}

#[derive(Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiInstancePreimageV1")]
struct InstancePreimage {
    network: NetworkId,
    call: KaigiId,
    host: AccountId,
    created_at_ms: u64,
}

/// Identity of one run of a call name.
///
/// A name can serve again after its closed call was removed. Everything that must not carry over
/// from one run to the next (vouchers, deposits, media sessions, the host's end proof) binds this
/// value instead of the name.
///
/// # Panics
/// Never in practice: the preimage has a fixed, encodable shape.
#[must_use]
pub fn kaigi_instance_v1(
    network: &NetworkId,
    call: &KaigiId,
    host: &AccountId,
    created_at_ms: u64,
) -> Hash {
    let mut preimage = INSTANCE_TAG.to_vec();
    preimage.extend(
        norito::encode_canonical(&InstancePreimage {
            network: *network,
            call: call.clone(),
            host: host.clone(),
            created_at_ms,
        })
        .expect("a Kaigi instance preimage always encodes"),
    );
    Hash::new(preimage)
}

/// Bounded header of one call.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiCallV1")]
pub struct KaigiCallV1 {
    /// Name of the call. It equals the row's key.
    pub id: KaigiId,
    /// Identity of this run of the name ([`kaigi_instance_v1`]).
    pub instance: Hash,
    /// Account that created the call. It never changes, also after an account-ID rekey.
    pub host: AccountId,
    /// The host's media key, absent until the host names one.
    pub host_media_key: Option<KaigiMediaKeyIdV1>,
    /// The host's private opening commitment. Present exactly in private calls.
    pub host_commitment: Option<KaigiParticipantCommitment>,
    /// Human-readable title.
    pub title: Option<String>,
    /// Longer description.
    pub description: Option<String>,
    /// Application data the host supplied.
    pub metadata: Metadata,
    /// Advertised start time.
    pub scheduled_start_ms: Option<u64>,
    /// Most members at one time, not counting the host.
    pub max_participants: u32,
    /// Reporting units per minute for the host's own usage statistic. Not a price.
    pub gas_rate_per_minute: u64,
    /// Whether members prove knowledge of a private opening.
    pub privacy_mode: KaigiPrivacyMode,
    /// Whether joining needs an invitation.
    pub room_policy: KaigiRoomPolicy,
    /// Relay route the host advertises.
    pub relay_route: Option<KaigiRelayRouteV1>,
    /// Whether the call is open.
    pub status: KaigiStatus,
    /// Block time at which the call was created.
    pub created_at_ms: u64,
    /// Block time at which the call closed.
    pub ended_at_ms: Option<u64>,
    /// Number of changes to who is in the call or to a media key.
    ///
    /// Within one instance an epoch names one exact roster, in both privacy modes.
    pub epoch: u64,
    /// Live seats on every page, without empty pages at the end.
    pub pages: Vec<u16>,
    /// Seat rows the call still retains.
    pub retained_seats: u32,
    /// Milliseconds the host reported.
    pub total_duration_ms: u64,
    /// Reporting units the host reported.
    pub total_billed_gas: u64,
    /// Number of host reports.
    pub segments_recorded: u32,
    /// What the host charges. Set at most once.
    pub tariff: Option<KaigiTariffV1>,
    /// Serial number of the next deposit.
    pub next_deposit: u64,
    /// Deposits that still hold money.
    pub open_deposits: u32,
}

impl KaigiCallV1 {
    /// Exclusive cutoff of every action except finalization, in committed block time.
    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.created_at_ms.saturating_add(KAIGI_CALL_LIFETIME_MS_V1)
    }

    /// Time at which the call closed or closes at the latest.
    #[must_use]
    pub fn closes_at_ms(&self) -> u64 {
        self.ended_at_ms.unwrap_or_else(|| self.expires_at_ms())
    }

    /// Whether members can act in the call at `now_ms`.
    #[must_use]
    pub fn is_open_at(&self, now_ms: u64) -> bool {
        self.status == KaigiStatus::Active
            && self.ended_at_ms.is_none()
            && (self.created_at_ms..self.expires_at_ms()).contains(&now_ms)
    }

    /// Number of members now in the call, not counting the host.
    #[must_use]
    pub fn live_seats(&self) -> u32 {
        self.pages.iter().map(|seats| u32::from(*seats)).sum()
    }

    /// Pre-state digest that the host's end proof and usage statements bind.
    ///
    /// It is the call instance and not a roster root. Members who come and go therefore cannot
    /// invalidate the host's proof and hold a call open.
    #[must_use]
    pub const fn authorization_root(&self) -> Hash {
        self.instance
    }

    /// Count a new deposit, whose serial number is the present [`Self::next_deposit`].
    ///
    /// # Errors
    /// Refuses more open deposits than a call can have.
    pub fn count_deposit(&mut self) -> Result<()> {
        if self.open_deposits >= KAIGI_OPEN_DEPOSITS_MAX_V1 {
            return Err(KaigiSessionError::Call("too many open deposits"));
        }
        self.next_deposit = self
            .next_deposit
            .checked_add(1)
            .ok_or(KaigiSessionError::Call("no deposit serial number is left"))?;
        self.open_deposits += 1;
        Ok(())
    }

    /// Quote a cumulative host report. Returns `None` on overflow.
    #[must_use]
    pub fn cumulative_usage_gas(&self, duration_ms: u64) -> Option<u64> {
        kaigi_cumulative_gas_v1(self.gas_rate_per_minute, duration_ms)
    }

    /// Canonical bytes of the parts an application chooses freely.
    #[must_use]
    pub fn profile_bytes(&self) -> usize {
        self.title.as_deref().map_or(0, str::len)
            + self.description.as_deref().map_or(0, str::len)
            + self.metadata.encode().len()
    }

    /// Check every bound that this row and its network determine.
    ///
    /// # Errors
    /// Names the first broken invariant.
    pub fn check(&self, network: &NetworkId) -> Result<()> {
        if self.instance != kaigi_instance_v1(network, &self.id, &self.host, self.created_at_ms) {
            return Err(KaigiSessionError::Call("instance does not match the call"));
        }
        self.check_bounds()
    }

    /// Check every bound that this row alone determines, without its network.
    ///
    /// # Errors
    /// Names the first broken invariant.
    pub fn check_bounds(&self) -> Result<()> {
        let refuse = |reason| Err(KaigiSessionError::Call(reason));
        if self.max_participants == 0
            || usize::try_from(self.max_participants).unwrap_or(usize::MAX)
                > KAIGI_MAX_PARTICIPANTS_V1
        {
            return refuse("member limit is out of bounds");
        }
        if self.profile_bytes() > KAIGI_CALL_PROFILE_MAX_BYTES_V1 {
            return refuse("title, description and metadata are too large");
        }
        if self.host_commitment.is_some() != (self.privacy_mode == KaigiPrivacyMode::ZkRosterV1) {
            return refuse("host commitment does not match the privacy mode");
        }
        if self.pages.len() > KAIGI_ROSTER_MAX_PAGES_V1
            || self.pages.last() == Some(&0)
            || self
                .pages
                .iter()
                .any(|seats| usize::from(*seats) > KAIGI_ROSTER_PAGE_SEATS_V1)
            || self.live_seats() > self.max_participants
        {
            return refuse("page counts are out of bounds");
        }
        if self.retained_seats > KAIGI_RETAINED_SEATS_MAX_V1 {
            return refuse("too many retained seats");
        }
        if self.open_deposits > KAIGI_OPEN_DEPOSITS_MAX_V1 {
            return refuse("too many open deposits");
        }
        match (self.status, self.ended_at_ms) {
            (KaigiStatus::Active, None) => {
                if self.live_seats() > self.retained_seats {
                    return refuse("a live seat has no retained row");
                }
            }
            (KaigiStatus::Ended, Some(ended)) => {
                if !(self.created_at_ms..=self.expires_at_ms()).contains(&ended) {
                    return refuse("end time is outside the call's lifetime");
                }
                if !self.pages.is_empty() || self.relay_route.is_some() {
                    return refuse("a closed call keeps a roster or a route");
                }
            }
            _ => return refuse("status and end time disagree"),
        }
        if self.total_duration_ms > self.closes_at_ms().saturating_sub(self.created_at_ms)
            || self.cumulative_usage_gas(self.total_duration_ms) != Some(self.total_billed_gas)
        {
            return refuse("reported usage exceeds the call or its rate");
        }
        if let Some(route) = &self.relay_route
            && !(KAIGI_RELAY_MANIFEST_MIN_HOPS_V1..=KAIGI_RELAY_MANIFEST_MAX_HOPS_V1)
                .contains(&route.hops.len())
        {
            return refuse("relay route length is out of bounds");
        }
        match &self.tariff {
            Some(tariff) => tariff.check()?,
            None if self.next_deposit != 0 || self.open_deposits != 0 => {
                return refuse("a call without a tariff has deposits");
            }
            None => {}
        }
        if u64::from(self.open_deposits) > self.next_deposit {
            return refuse("more open deposits than were ever made");
        }
        Ok(())
    }
}

/// One member who is in the call now.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiLiveSeatV1")]
pub struct KaigiLiveSeatV1 {
    /// Account that first took the seat. It never changes.
    pub owner: AccountId,
    /// Media key the owner vouched for. Peers leave a member without one out of media.
    pub media_key: Option<KaigiMediaKeyIdV1>,
    /// Private opening commitment. Present exactly in private calls.
    pub commitment: Option<KaigiAuthorizationScalarV1>,
    /// Participation sequence this presence uses up.
    pub sequence: u64,
    /// Roster epoch that this seat's last change created.
    pub epoch: u64,
}

/// Up to [`KAIGI_ROSTER_PAGE_SEATS_V1`] live seats, sorted by owner.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiRosterPageV1")]
pub struct KaigiRosterPageV1 {
    /// Seats in strictly increasing owner order.
    pub seats: Vec<KaigiLiveSeatV1>,
}

impl KaigiRosterPageV1 {
    /// Find a live seat by its owner.
    #[must_use]
    pub fn seat(&self, owner: &AccountId) -> Option<&KaigiLiveSeatV1> {
        self.seats
            .binary_search_by(|seat| seat.owner.cmp(owner))
            .ok()
            .map(|index| &self.seats[index])
    }

    /// Change a live seat in place.
    pub fn seat_mut(&mut self, owner: &AccountId) -> Option<&mut KaigiLiveSeatV1> {
        self.seats
            .binary_search_by(|seat| seat.owner.cmp(owner))
            .ok()
            .map(|index| &mut self.seats[index])
    }

    /// Add a seat at its sorted position.
    ///
    /// # Errors
    /// Refuses a full page and an owner that already has a seat here.
    pub fn insert(&mut self, seat: KaigiLiveSeatV1) -> Result<()> {
        if self.seats.len() >= KAIGI_ROSTER_PAGE_SEATS_V1 {
            return Err(KaigiSessionError::Page("the page is full"));
        }
        match self
            .seats
            .binary_search_by(|existing| existing.owner.cmp(&seat.owner))
        {
            Ok(_) => Err(KaigiSessionError::Page("the owner already has a seat")),
            Err(index) => {
                self.seats.insert(index, seat);
                Ok(())
            }
        }
    }

    /// Remove and return an owner's seat.
    pub fn remove(&mut self, owner: &AccountId) -> Option<KaigiLiveSeatV1> {
        self.seats
            .binary_search_by(|seat| seat.owner.cmp(owner))
            .ok()
            .map(|index| self.seats.remove(index))
    }

    /// Check this page against the header that counts it.
    ///
    /// # Errors
    /// Rejects a page whose length differs from the header, whose seats are not strictly sorted,
    /// or whose seats do not fit the call's privacy mode, host or epoch.
    pub fn check(&self, call: &KaigiCallV1, page: u16) -> Result<()> {
        let refuse = |reason| Err(KaigiSessionError::Page(reason));
        let counted = call
            .pages
            .get(usize::from(page))
            .ok_or(KaigiSessionError::Page("the header does not list the page"))?;
        if self.seats.is_empty() || self.seats.len() != usize::from(*counted) {
            return refuse("the seat count differs from the header");
        }
        if self
            .seats
            .windows(2)
            .any(|pair| pair[0].owner >= pair[1].owner)
        {
            return refuse("seats are not strictly sorted");
        }
        let private = call.privacy_mode == KaigiPrivacyMode::ZkRosterV1;
        if self.seats.iter().any(|seat| {
            seat.owner == call.host
                || seat.commitment.is_some() != private
                || seat.sequence == 0
                || seat.epoch == 0
                || seat.epoch > call.epoch
        }) {
            return refuse("a seat does not fit the call");
        }
        Ok(())
    }
}

/// The host's standing decision about one account.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(tag = "decision", content = "state")]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiAdmissionV1")]
pub enum KaigiAdmissionV1 {
    /// No decision. The room policy alone applies.
    #[default]
    Undecided,
    /// One admission to an authenticated room. Joining uses it up.
    Invited,
    /// No entry to a public room until the host lifts the ban.
    Banned,
}

/// What the ledger retains about one account in one call.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiSeatV1")]
pub struct KaigiSeatV1 {
    /// Sequence of the live presence, or the only one the next join can use. Starts at one.
    pub sequence: u64,
    /// Roster page that holds the live seat. Absent while the account is not in the call.
    pub page: Option<u16>,
    /// The host's decision about the account.
    pub admission: KaigiAdmissionV1,
}

impl Default for KaigiSeatV1 {
    fn default() -> Self {
        Self {
            sequence: 1,
            page: None,
            admission: KaigiAdmissionV1::Undecided,
        }
    }
}

impl KaigiSeatV1 {
    /// Whether the row says nothing a missing row would not also say.
    #[must_use]
    pub fn is_vacant(&self, privacy_mode: KaigiPrivacyMode) -> bool {
        self.page.is_none()
            && self.admission == KaigiAdmissionV1::Undecided
            // Only a private proof depends on the sequence of an absent member.
            && (self.sequence == 1 || privacy_mode == KaigiPrivacyMode::Transparent)
    }
}

/// Money one member set aside for one call.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiDepositV1")]
pub struct KaigiDepositV1 {
    /// Serial number within the call. A voucher names it, so it cannot spend a later deposit.
    pub serial: u64,
    /// Ed25519 key that signs vouchers against this deposit.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub voucher_key: [u8; 32],
    /// Everything the member paid in.
    pub funded: Quantity,
    /// Everything the host was paid out.
    pub paid: Quantity,
    /// Cumulative service the host was paid for.
    pub claimed_ms: u64,
    /// Time in the call before the current presence, counted from the deposit.
    pub metered_ms: u64,
    /// Start of the metered presence. Absent while the member is not in the call.
    pub present_since_ms: Option<u64>,
    /// Block time of the member's last departure.
    pub departed_at_ms: Option<u64>,
}

impl KaigiDepositV1 {
    /// Money the deposit still holds.
    ///
    /// # Errors
    /// Fails on a row that paid out more than it took in.
    pub fn held(&self) -> Result<Quantity> {
        self.funded
            .checked_sub(&self.paid)
            .map_err(|_| KaigiSessionError::Charge)
    }

    /// Time the ledger saw the member in the call since the deposit was made.
    #[must_use]
    pub fn metered_until(&self, call: &KaigiCallV1, now_ms: u64) -> u64 {
        let present = self.present_since_ms.map_or(0, |since| {
            now_ms.min(call.closes_at_ms()).saturating_sub(since)
        });
        self.metered_ms.saturating_add(present)
    }

    /// Time the host is credited with, and the most it has earned, once the member acknowledged
    /// `cumulative_ms`.
    ///
    /// Nobody can acknowledge or claim more time than the ledger saw the member in the call, and
    /// the host never earns more than the member paid in.
    ///
    /// # Errors
    /// Fails when the price leaves the asset's numeric domain.
    pub fn earned(
        &self,
        call: &KaigiCallV1,
        tariff: &KaigiTariffV1,
        cumulative_ms: u64,
        now_ms: u64,
        scale: u32,
    ) -> Result<(u64, Quantity)> {
        let credited = cumulative_ms.min(self.metered_until(call, now_ms));
        let earned = tariff.charge(credited, scale)?.min(self.funded.clone());
        Ok((credited, earned))
    }

    /// Record a departure, or the end of the call.
    pub fn depart(&mut self, call: &KaigiCallV1, now_ms: u64) {
        self.metered_ms = self.metered_until(call, now_ms);
        self.present_since_ms = None;
        self.departed_at_ms = Some(now_ms.min(call.closes_at_ms()));
    }

    /// Record that the member came back.
    pub fn resume(&mut self, now_ms: u64) {
        self.present_since_ms = Some(now_ms);
        self.departed_at_ms = None;
    }

    /// First millisecond at which anyone can send the rest back to the member.
    #[must_use]
    pub fn refundable_at_ms(&self, call: &KaigiCallV1) -> u64 {
        let window = call
            .tariff
            .as_ref()
            .map_or(KAIGI_CLAIM_WINDOW_MAX_MS_V1, |tariff| {
                tariff.claim_window_ms
            });
        self.departed_at_ms
            .unwrap_or_else(|| call.closes_at_ms())
            .min(call.closes_at_ms())
            .saturating_add(window)
    }
}

/// Key of a roster page row.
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
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiRosterPageKeyV1")]
pub struct KaigiRosterPageKeyV1 {
    /// Call that owns the page.
    pub call: KaigiId,
    /// Page number, from zero.
    pub page: u16,
}

/// Key of a row that belongs to one account in one call.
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
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiSeatKeyV1")]
pub struct KaigiSeatKeyV1 {
    /// Call that owns the row.
    pub call: KaigiId,
    /// Original account of the member.
    pub owner: AccountId,
}

macro_rules! kaigi_json_key {
    ($($key:ty),+ $(,)?) => { $(
        impl norito::json::JsonKeyCodec for $key {
            fn encode_json_key(&self, out: &mut String) {
                crate::nexus::encode_private_settlement_storage_key_v1(self, out);
            }
            fn encode_json_key_to(
                &self,
                out: &mut dyn norito::json::JsonWriteSink,
            ) -> core::result::Result<(), norito::json::BoundedJsonError> {
                crate::nexus::encode_private_settlement_storage_key_v1_to(self, out)
            }
            fn decode_json_key(encoded: &str) -> core::result::Result<Self, norito::json::Error> {
                crate::nexus::decode_private_settlement_storage_key_v1(encoded)
            }
        }
    )+ };
}
kaigi_json_key!(KaigiId, KaigiRosterPageKeyV1, KaigiSeatKeyV1);

/// What a member acknowledges to the host.
///
/// The member's deposit, signed by the member's account, is the payment authorization. A voucher
/// only says how much of the service the member received. It is cumulative, so the host keeps the
/// newest one and claims once. Losing every voucher but the last costs nothing, and presenting
/// one twice pays nothing.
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
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiUsageVoucherBodyV1")]
pub struct KaigiUsageVoucherBodyV1 {
    /// Network that holds the deposit.
    pub network: NetworkId,
    /// Run of the call ([`KaigiCallV1::instance`]).
    pub instance: Hash,
    /// Original account of the member who pays.
    pub payer: AccountId,
    /// Deposit the voucher draws on.
    pub serial: u64,
    /// Milliseconds of service received since the deposit, in total.
    pub cumulative_ms: NonZeroU64,
}

/// A member's signed acknowledgement of service received.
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
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::kaigi::session::KaigiUsageVoucherV1")]
pub struct KaigiUsageVoucherV1 {
    /// What the member acknowledges.
    pub body: KaigiUsageVoucherBodyV1,
    /// Ed25519 signature by the deposit's voucher key.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub signature: [u8; 64],
}

impl KaigiUsageVoucherBodyV1 {
    /// Digest that the deposit's voucher key signs.
    ///
    /// # Errors
    /// Reports a body that has no canonical encoding.
    pub fn signing_digest(&self) -> Result<Hash> {
        let mut preimage = VOUCHER_TAG.to_vec();
        preimage.extend(norito::encode_canonical(self).map_err(|_| KaigiSessionError::Voucher)?);
        Ok(Hash::new(preimage))
    }

    /// Sign the acknowledgement with the deposit's voucher key.
    ///
    /// # Errors
    /// Refuses a key that is not Ed25519.
    pub fn sign(self, key: &PrivateKey) -> Result<KaigiUsageVoucherV1> {
        if key.algorithm() != Algorithm::Ed25519 {
            return Err(KaigiSessionError::Voucher);
        }
        let signature = Signature::try_new(key, self.signing_digest()?.as_ref())
            .ok()
            .and_then(|signature| signature.payload().try_into().ok())
            .ok_or(KaigiSessionError::Voucher)?;
        Ok(KaigiUsageVoucherV1 {
            body: self,
            signature,
        })
    }
}

impl KaigiUsageVoucherV1 {
    /// Check the signature against the key the deposit names.
    ///
    /// # Errors
    /// Refuses a malformed key and a signature that does not verify.
    pub fn verify(&self, voucher_key: &[u8; 32]) -> Result<()> {
        let key = kaigi_voucher_key_v1(voucher_key)?;
        let message = self.body.signing_digest()?;
        ed25519_parse_signature(&self.signature)
            .and_then(|signature| signature.verify(&key, message.as_ref()))
            .map_err(|_| KaigiSessionError::Voucher)
    }
}

/// Parse a voucher key and refuse one that is not a strict Ed25519 point.
///
/// # Errors
/// Refuses small-order, non-canonical and malformed keys.
pub fn kaigi_voucher_key_v1(bytes: &[u8; 32]) -> Result<PublicKey> {
    if !iroha_crypto::ed25519_public_key_is_valid(bytes) {
        return Err(KaigiSessionError::Voucher);
    }
    PublicKey::from_bytes(Algorithm::Ed25519, bytes).map_err(|_| KaigiSessionError::Voucher)
}

#[cfg(test)]
mod tests;
