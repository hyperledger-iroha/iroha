//! Fixtures shared by the crate's tests, and tests over real sockets.
use crate::{hub::HubIdentity, random};
use iroha_crypto::{Algorithm, KeyPair, PrivateKey};
use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KAIGI_ROUTE_GRANT_MAX_MS_V1, KaigiRouteGrantBodyV1, KaigiRouteGrantV1,
        KaigiRouteRevocationBodyV1, KaigiRouteRevocationV1, KaigiRouteTicketBodyV1,
        KaigiRouteTicketV1, route_public_key,
    },
};
use std::{env, fs, time::Duration};
use tempfile::TempDir;

pub(crate) mod hub;

/// The time a test starts at.
pub(crate) const NOW: u64 = 1_800_000_000_000;

/// Longest time a test waits for an event before it fails. Nothing waits this long on success.
const PATIENCE: Duration = Duration::from_secs(60);

/// An owner-private directory without symbolic links on its path.
pub(crate) fn private_directory() -> TempDir {
    let parent = fs::canonicalize(env::temp_dir()).expect("temporary directory");
    let mut builder = tempfile::Builder::new();
    builder.prefix("kaigi-route-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent).expect("private directory")
}

pub(crate) fn random_key() -> PrivateKey {
    KeyPair::random_with_algorithm(Algorithm::Ed25519)
        .into_parts()
        .1
}

pub(crate) fn public(key: &PrivateKey) -> [u8; 32] {
    route_public_key(key).expect("Ed25519 key")
}

pub(crate) fn hub_identity() -> HubIdentity {
    HubIdentity::new(random_key()).expect("Ed25519 identity")
}

/// A call host with one granted channel.
#[derive(Clone)]
pub(crate) struct Issuer {
    key: PrivateKey,
    pub(crate) grant: KaigiRouteGrantV1,
}

impl Issuer {
    pub(crate) fn new(hub: &HubIdentity, max_sessions: u32) -> Self {
        let key = random_key();
        let grant = KaigiRouteGrantV1::sign(
            KaigiRouteGrantBodyV1 {
                hub_public_key: *hub.public_key(),
                channel_id: random::digest().expect("randomness"),
                issuer_public_key: public(&key),
                max_sessions,
                max_session_bytes: 1 << 30,
                valid_after_ms: NOW,
                expires_at_ms: NOW + KAIGI_ROUTE_GRANT_MAX_MS_V1,
            },
            hub.key(),
        )
        .expect("grant");
        Self { key, grant }
    }

    /// A ticket for `holder` at `relay` that opens within a minute and lasts ten.
    pub(crate) fn ticket(
        &self,
        relay_id: &RelayId,
        holder: &PrivateKey,
        edit: impl FnOnce(&mut KaigiRouteTicketBodyV1),
    ) -> KaigiRouteTicketV1 {
        let mut body = KaigiRouteTicketBodyV1 {
            channel_id: self.grant.body.channel_id,
            relay_id: *relay_id,
            route_id: self.grant.route_id(relay_id).expect("route"),
            session_id: random::digest().expect("randomness"),
            renews: None,
            holder_public_key: public(holder),
            generation: 1,
            may_broadcast: true,
            max_bytes: 1 << 30,
            valid_after_ms: NOW,
            open_before_ms: NOW + 60_000,
            expires_at_ms: NOW + 600_000,
        };
        edit(&mut body);
        KaigiRouteTicketV1::sign(body, &self.grant, &self.key).expect("ticket")
    }

    pub(crate) fn revocation(
        &self,
        sequence: u64,
        min_generation: u64,
        revoked_sessions: &[Digest32],
    ) -> KaigiRouteRevocationV1 {
        let mut revoked_sessions = revoked_sessions.to_vec();
        revoked_sessions.sort_unstable();
        KaigiRouteRevocationV1::sign(
            KaigiRouteRevocationBodyV1 {
                channel_id: self.grant.body.channel_id,
                sequence,
                min_generation,
                revoked_sessions,
                issued_at_ms: NOW,
            },
            &self.key,
        )
        .expect("revocation")
    }
}

/// Fail a test whose event does not come, instead of blocking the suite.
pub(crate) async fn soon<T>(event: impl Future<Output = T>) -> T {
    tokio::time::timeout(PATIENCE, event)
        .await
        .expect("the awaited event did not happen")
}
