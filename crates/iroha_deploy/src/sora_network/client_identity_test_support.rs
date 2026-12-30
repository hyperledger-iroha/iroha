//! Private temporary artifacts and canonical test client identities.

use super::*;

pub(super) use crate::custody::test_support::{PrivateTempDir, private_tempdir};

pub(super) fn localnet_client_identity(
    base_seed: Option<&[u8]>,
    derive_from_seed: bool,
) -> Result<LocalnetClientIdentity> {
    if derive_from_seed {
        let seed = base_seed
            .ok_or_else(|| eyre!("derived localnet client fixture requires seed material"))?;
        return localnet_ephemeral_identity(Some(seed), b"client-root");
    }
    let public_key = CLIENT_ACCOUNT_PUBLIC
        .parse::<iroha_crypto::PublicKey>()
        .expect("localnet client public key must parse");
    Ok(LocalnetClientIdentity {
        account_id: AccountId::new(public_key.clone()),
        public_key,
        private_key: Zeroizing::new(CLIENT_ACCOUNT_PRIVATE.to_owned()),
    })
}
