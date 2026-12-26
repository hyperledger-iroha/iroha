//! Durable copy of the latest revocation of each channel.
//!
//! One private file per channel, named by the channel ID, holds the grant and the revocation. A
//! restarted hub therefore still refuses the sessions an issuer ended.
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1, KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1,
        KaigiRouteGrantV1, KaigiRouteRevocationV1,
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use norito::codec::{Decode, Encode};
use std::{io, path::Path};

const MAX_FILE_BYTES: usize =
    KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1 + KAIGI_ROUTE_REVOCATION_MAX_BYTES_V1;
// An interrupted write leaves one staged file, and the hub writes one at a time.
const MAX_STAGED: usize = 16;

/// A revocation with the grant that proves its issuer.
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_kaigi_route::hub::revocations::StoredRevocationV1")]
pub(super) struct StoredRevocationV1 {
    pub(super) grant: KaigiRouteGrantV1,
    pub(super) revocation: KaigiRouteRevocationV1,
}

/// The directory of stored revocations.
#[derive(Debug)]
pub(super) struct Revocations {
    directory: PrivateDirectory,
}

impl Revocations {
    /// Open the store and return every revocation whose channel is still granted by this hub.
    ///
    /// # Errors
    /// Refuses unsafe custody, more than `max_channels` live channels, and any file that is not
    /// a revocation under a grant of this hub. An operator who changed the hub's identity must
    /// use a new state directory.
    pub(super) fn open(
        path: &Path,
        hub_public_key: &[u8; 32],
        max_channels: usize,
        now_ms: u64,
    ) -> io::Result<(Self, Vec<StoredRevocationV1>)> {
        let directory = PrivateDirectory::open_or_create(path)?;
        let mut live = Vec::new();
        // The files of forgotten channels are removed after their places are free again. A crash
        // in between leaves both sets.
        let most = max_channels.saturating_mul(2).saturating_add(MAX_STAGED);
        for name in directory.entries(most)? {
            let name = name
                .into_string()
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            if name.starts_with(".iroha-fs-") {
                directory.remove_private(&name)?;
                continue;
            }
            let bytes = directory.read(&name, MAX_FILE_BYTES)?;
            let stored: StoredRevocationV1 = norito::decode_canonical(&bytes)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            let grant = &stored.grant.body;
            // A grant is checked at the first instant it holds, so that expiry is told apart
            // from a bad signature.
            stored
                .grant
                .verify(hub_public_key, grant.valid_after_ms)
                .and_then(|()| stored.revocation.verify(grant))
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if name != hex::encode(grant.channel_id) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if now_ms >= grant.expires_at_ms {
                directory.remove_private(&name)?;
            } else {
                live.push(stored);
            }
        }
        if live.len() > max_channels {
            return Err(io::Error::other(
                "there are more revoked channels than `max_channels`",
            ));
        }
        Ok((Self { directory }, live))
    }

    /// Replace the stored revocation of one channel. Returns once it is durable.
    ///
    /// # Errors
    /// Returns an encoding or native I/O failure. The previous revocation may then remain.
    pub(super) fn store(&self, stored: &StoredRevocationV1) -> io::Result<()> {
        let bytes = norito::encode_canonical(stored).map_err(io::Error::other)?;
        self.directory.write_atomic(
            hex::encode(stored.grant.body.channel_id),
            &bytes,
            PublishMode::Replace,
        )
    }

    /// Forget a channel whose grant has expired.
    ///
    /// # Errors
    /// Returns a native I/O failure.
    pub(super) fn remove(&self, channel_id: &Digest32) -> io::Result<()> {
        self.directory
            .remove_private(hex::encode(channel_id))
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Issuer, NOW, hub_identity, private_directory};

    #[test]
    fn a_stored_revocation_survives_until_its_grant_expires() {
        let directory = private_directory();
        let path = directory.path().join("revocations");
        let hub = hub_identity();
        let issuer = Issuer::new(&hub, 4);
        let stored = |sequence| StoredRevocationV1 {
            grant: issuer.grant.clone(),
            revocation: issuer.revocation(sequence, 0, &[]),
        };
        let open = |now| Revocations::open(&path, hub.public_key(), 1, now);

        let (store, live) = open(NOW).expect("empty store");
        assert!(live.is_empty());
        store.store(&stored(1)).expect("first");
        store.store(&stored(2)).expect("replacement");
        drop(store);
        let (_, live) = open(NOW).expect("reopen");
        assert_eq!(live, [stored(2)]);
        let (_, live) = open(issuer.grant.body.expires_at_ms).expect("after expiry");
        assert!(live.is_empty());
        let (_, live) = open(NOW).expect("already forgotten");
        assert!(live.is_empty());
    }

    #[test]
    fn a_damaged_foreign_or_misnamed_file_stops_the_hub() {
        let hub = hub_identity();
        let issuer = Issuer::new(&hub, 4);
        let stored = StoredRevocationV1 {
            grant: issuer.grant.clone(),
            revocation: issuer.revocation(1, 0, &[]),
        };
        let name = hex::encode(issuer.grant.body.channel_id);
        let valid = norito::encode_canonical(&stored).expect("encode");
        let mut damaged = valid.clone();
        *damaged.last_mut().expect("byte") ^= 1;
        let foreign = Issuer::new(&hub_identity(), 4);
        let foreign = norito::encode_canonical(&StoredRevocationV1 {
            grant: foreign.grant.clone(),
            revocation: foreign.revocation(1, 0, &[]),
        })
        .expect("encode");
        for (name, bytes) in [
            (name.clone(), damaged),
            (name, foreign),
            ("00".repeat(32), valid),
        ] {
            let directory = private_directory();
            PrivateDirectory::open(directory.path())
                .and_then(|directory| directory.write_atomic(name, &bytes, PublishMode::CreateNew))
                .expect("write");
            Revocations::open(directory.path(), hub.public_key(), 4, NOW)
                .expect_err("refused at startup");
        }
    }

    #[test]
    fn forgotten_channels_may_remain_but_live_ones_are_bounded() {
        let directory = private_directory();
        let hub = hub_identity();
        let open = |max_channels, now| {
            Revocations::open(directory.path(), hub.public_key(), max_channels, now)
        };
        let (store, _) = open(1, NOW).expect("open");
        for _ in 0..2 {
            let issuer = Issuer::new(&hub, 4);
            store
                .store(&StoredRevocationV1 {
                    grant: issuer.grant.clone(),
                    revocation: issuer.revocation(1, 0, &[]),
                })
                .expect("store");
        }
        drop(store);
        open(1, NOW).expect_err("two live channels");
        assert_eq!(open(2, NOW).expect("room for both").1.len(), 2);
        let expired = NOW + iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_GRANT_MAX_MS_V1;
        assert!(open(1, expired).expect("both expired").1.is_empty());
    }

    #[test]
    fn a_removed_channel_is_gone_and_removal_repeats() {
        let directory = private_directory();
        let hub = hub_identity();
        let issuer = Issuer::new(&hub, 4);
        let (store, _) =
            Revocations::open(directory.path(), hub.public_key(), 4, NOW).expect("open");
        let channel_id = issuer.grant.body.channel_id;
        store
            .store(&StoredRevocationV1 {
                grant: issuer.grant.clone(),
                revocation: issuer.revocation(1, 0, &[]),
            })
            .expect("store");
        store.remove(&channel_id).expect("remove");
        store.remove(&channel_id).expect("already absent");
        drop(store);
        let (_, live) =
            Revocations::open(directory.path(), hub.public_key(), 4, NOW).expect("reopen");
        assert!(live.is_empty());
    }
}
