//! The committed rows of one call, and what its host and members bring to it.
use crate::network::{Network, now_ms};
use iroha::kaigi::{
    KaigiMediaIdentity,
    route::{KaigiRouteIssuer, KaigiRouteLimits},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    kaigi::{
        KaigiId, KaigiPrivacyMode, KaigiRoomPolicy, KaigiStatus,
        session::{
            KaigiCallV1, KaigiLiveSeatV1, KaigiMediaKeyIdV1, KaigiRosterPageV1, kaigi_instance_v1,
        },
    },
    metadata::Metadata,
    soranet::kaigi_route::route_public_key,
};
use iroha_kaigi_route::{
    client::{RelayTarget, Retry, RouteLimits, SessionConfig},
    hub::GrantTerms,
};
use iroha_model_base::domain::DomainId;
use std::time::Duration;

pub(crate) fn random_key() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("the system's randomness")
}

pub(crate) fn secret(key: &KeyPair) -> Vec<u8> {
    key.private_key().to_bytes().1
}

/// A call without members. All its seats fit one page.
pub(crate) struct Ledger {
    pub(crate) call: KaigiCallV1,
    pub(crate) page: KaigiRosterPageV1,
    /// Who had a seat when the call ended. They can read that it is over.
    pub(crate) former: Vec<AccountId>,
}

impl Ledger {
    pub(crate) fn new(network: &NetworkId, created_at_ms: u64, host: &KaigiMediaIdentity) -> Self {
        let id = KaigiId::new(
            DomainId::try_new("kaigi", "universal").expect("domain"),
            "meeting".parse().expect("name"),
        );
        Self {
            call: KaigiCallV1 {
                instance: kaigi_instance_v1(network, &id, host.owner(), created_at_ms),
                id,
                host: host.owner().clone(),
                host_media_key: Some(KaigiMediaKeyIdV1::new(host.media_key())),
                host_commitment: None,
                title: None,
                description: None,
                metadata: Metadata::default(),
                scheduled_start_ms: None,
                max_participants: 16,
                gas_rate_per_minute: 0,
                privacy_mode: KaigiPrivacyMode::Transparent,
                room_policy: KaigiRoomPolicy::Authenticated,
                relay_route: None,
                status: KaigiStatus::Active,
                created_at_ms,
                ended_at_ms: None,
                epoch: 0,
                pages: Vec::new(),
                retained_seats: 0,
                total_duration_ms: 0,
                total_billed_gas: 0,
                segments_recorded: 0,
                tariff: None,
                next_deposit: 0,
                open_deposits: 0,
            },
            page: KaigiRosterPageV1::default(),
            former: Vec::new(),
        }
    }

    pub(crate) fn join(&mut self, member: &KaigiMediaIdentity) {
        self.call.epoch += 1;
        self.page
            .insert(KaigiLiveSeatV1 {
                owner: member.owner().clone(),
                media_key: Some(KaigiMediaKeyIdV1::new(member.media_key())),
                commitment: None,
                sequence: 1,
                epoch: self.call.epoch,
            })
            .expect("a free seat");
        self.call.retained_seats += 1;
        self.count();
    }

    pub(crate) fn remove(&mut self, owner: &AccountId) {
        self.call.epoch += 1;
        self.page.remove(owner).expect("a seat");
        self.count();
    }

    /// End the call. A closed call keeps no roster.
    pub(crate) fn end(&mut self) {
        let page = std::mem::take(&mut self.page);
        self.former = page.seats.into_iter().map(|seat| seat.owner).collect();
        self.call.epoch += 1;
        self.call.pages = Vec::new();
        self.call.status = KaigiStatus::Ended;
        self.call.ended_at_ms = Some(now_ms());
    }

    fn count(&mut self) {
        let seats = u16::try_from(self.page.seats.len()).expect("one page");
        self.call.pages = vec![seats];
    }
}

/// The host's issuer under a fresh grant of the hub, and the issuer's private key.
pub(crate) fn issuer(network: &Network) -> (KaigiRouteIssuer, Vec<u8>) {
    let key = random_key();
    let limits = KaigiRouteLimits::default();
    let grant = network
        .identity
        .grant(
            &route_public_key(key.private_key()).expect("Ed25519 key"),
            GrantTerms {
                max_sessions: 16,
                max_session_bytes: limits.max_bytes,
                lifetime: Duration::from_secs(3_600),
            },
            now_ms(),
        )
        .expect("grant");
    let secret = secret(&key);
    let issuer = KaigiRouteIssuer::new(grant, key, limits, now_ms()).expect("issuer");
    (issuer, secret)
}

pub(crate) fn session_config(network: &Network, relays: &[RelayTarget]) -> SessionConfig {
    SessionConfig {
        hub_public_key: *network.identity.public_key(),
        relays: relays.to_vec(),
        limits: RouteLimits::default(),
        retry: Retry {
            first_delay: Duration::from_millis(50),
            longest_delay: Duration::from_secs(1),
            ..Retry::default()
        },
        event_queue: 64,
    }
}
