//! Ledger-observed incarnation retention, not complete issuer inventory or financial closure.
//! Closed loads do not settle offline value or late claims. Only a genuinely unused,
//! permanently abandoned incarnation releases this particular account-teardown guard.

use super::{storage, *};
use crate::state::WorldReadOnly;
use mv::storage::StorageReadOnly as _;

pub(super) const BINDING: u8 = 16;
pub(super) const ACCOUNT_REFERENCE: u8 = 17;
pub(super) const CAP: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::AccountWalletBinding")]
pub(super) struct Binding {
    scheme: Digest,
    asset: Digest,
    wallet: Digest,
    account: Digest,
    enrollment: Digest,
    payment_key: KagemushaDevicePublicKeyV1,
    // First ledger-observed credential, never replaced by a renewal.
    credential: Digest,
}
impl Binding {
    pub(super) fn from_credential(credential: &KagemushaWalletCredentialV1) -> Result<Self> {
        credential.validate()?;
        let body = &credential.body;
        Ok(Self {
            scheme: body.scheme_id,
            asset: body.asset_digest,
            wallet: body.wallet_id,
            account: body.account_digest,
            enrollment: body.enrollment_id,
            payment_key: body.payment_key,
            credential: credential.credential_digest(),
        })
    }
    pub(super) fn matches_credential(
        &self,
        credential: &KagemushaWalletCredentialV1,
    ) -> Result<()> {
        let mut expected = Self::from_credential(credential)?;
        expected.credential = self.credential;
        if *self != expected {
            return Err(Error::Binding);
        }
        Ok(())
    }
    pub(super) fn key(&self) -> KagemushaWalletLedgerKeyV1 {
        binding_key(self.scheme, self.wallet)
    }
    pub(super) fn reference_key(&self) -> KagemushaWalletLedgerKeyV1 {
        let entry = *iroha_crypto::Hash::new_from_chunks(&[
            b"iroha:kagemusha:account-wallet-reference:v1\0",
            &self.scheme,
            &self.wallet,
        ])
        .as_ref();
        storage::entry_key(ACCOUNT_REFERENCE, namespace(), self.account, entry)
    }
    pub(super) fn validate(&self, key: &KagemushaWalletLedgerKeyV1) -> Result<()> {
        self.payment_key.validate()?;
        if [
            self.scheme,
            self.asset,
            self.wallet,
            self.account,
            self.enrollment,
            self.credential,
        ]
        .contains(&[0; 32])
            || kagemusha_wallet_id_v1(
                &self.scheme,
                &self.asset,
                &self.payment_key,
                &self.enrollment,
            ) != self.wallet
            || (*key != self.key() && *key != self.reference_key())
        {
            return Err(Error::Binding);
        }
        Ok(())
    }
    pub(super) fn require_sources<'a>(
        &self,
        lookup: impl Fn(&KagemushaWalletLedgerKeyV1) -> Option<&'a [u8]>,
    ) -> Result<()> {
        for key in [self.key(), self.reference_key()] {
            let bytes = lookup(&key).ok_or(Error::Unavailable)?;
            let value: Self = storage::decode(bytes, CAP)?;
            value.validate(&key)?;
            if value != *self {
                return Err(Error::Binding);
            }
        }
        let key = storage::key(storage::CREDENTIAL, self.scheme, self.credential);
        let bytes = lookup(&key).ok_or(Error::Unavailable)?;
        validate_row(&key, bytes)?;
        let original: CredentialRecord = storage::decode(bytes, storage::CREDENTIAL_CAP)?;
        self.matches_credential(&original.credential)
    }
    pub(super) fn require_asset(&self, asset: Digest) -> Result<()> {
        if self.asset != asset {
            return Err(Error::Binding);
        }
        Ok(())
    }
}
pub(super) fn binding_key(scheme: Digest, wallet: Digest) -> KagemushaWalletLedgerKeyV1 {
    storage::key(BINDING, scheme, wallet)
}
fn namespace() -> Digest {
    *iroha_crypto::Hash::new(b"iroha:kagemusha:account-wallet-index:v1\0").as_ref()
}
pub(super) fn require_wallet_binding(
    world: &impl WorldReadOnly,
    scheme: Digest,
    wallet: Digest,
    record: &WalletRecord,
) -> Result<()> {
    let key = binding_key(scheme, wallet);
    let Some(bytes) = world.kagemusha_wallet_ledger().get(&key) else {
        return if record.phase == Phase::Abandoned {
            Ok(())
        } else {
            Err(Error::Unavailable)
        };
    };
    validate_row(&key, bytes)?;
    let binding: Binding = storage::decode(bytes, CAP)?;
    binding.require_asset(record.asset)?;
    binding.require_sources(|key| world.kagemusha_wallet_ledger().get(key).map(Vec::as_slice))
}

/// Check ledger-observed references before generic identity teardown.
/// Absence says nothing about credentials held by an issuer or device and grants no closure.
/// # Errors
/// Refuses malformed or missing cross-references rather than treating them as settled.
pub(crate) fn account_has_unresolved_wallet(
    world: &impl WorldReadOnly,
    account: &AccountId,
) -> Result<bool> {
    let account = kagemusha_wallet_account_digest_v1(account)?;
    let lower = storage::entry_key(ACCOUNT_REFERENCE, namespace(), account, [0; 32]);
    let upper = storage::entry_key(ACCOUNT_REFERENCE, namespace(), account, [u8::MAX; 32]);
    for (key, bytes) in world.kagemusha_wallet_ledger().range(lower..=upper) {
        validate_row(key, bytes)?;
        let binding: Binding = storage::decode(bytes, CAP)?;
        binding
            .require_sources(|key| world.kagemusha_wallet_ledger().get(key).map(Vec::as_slice))?;
        let wallet_key = storage::key(storage::WALLET, binding.scheme, binding.wallet);
        let Some(bytes) = world.kagemusha_wallet_ledger().get(&wallet_key) else {
            return Ok(true); // Retained credential may still activate later.
        };
        validate_row(&wallet_key, bytes)?;
        let wallet: WalletRecord = storage::decode(bytes, storage::WALLET_CAP)?;
        binding.require_asset(wallet.asset)?;
        if wallet.phase != Phase::Abandoned {
            return Ok(true);
        }
    }
    Ok(false)
}
