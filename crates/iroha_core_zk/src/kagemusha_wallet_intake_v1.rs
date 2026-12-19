//! Native admission of an existing account and its actual enrolled custody slot.
//!
//! The installation owner supplies an authenticated immutable verifier and the canonical
//! complete source-qualified wallet graph, including all sigma, receipt, Q, operation
//! and Omega owners whose originals were strictly imported.
//! Foreign inputs supply original credential, Enrollment `CertificateSet` and `AccountId`
//! frames, never slot/scheme/wallet/artifact identifiers or a replacement account vault. Native
//! enumerates real provider slots, reconciles their markers, checks the positive hardware key,
//! retained intent/request/current credential and selected capsule, then asks the existing
//! Ed25519 account key to sign one fresh, source-bound Native challenge. Failed or abandoned
//! admission never generates a key, selects a monetary head, signs a payment or erases custody.
//!
//! The account's 32-byte Ed25519 key is a foreign input of both begin and finish: an ID does
//! not yield its key (`specs/account_id_commitment.md` section 6.5). Each call checks it in
//! the section 6.5 order with [`bind_account_key_bytes`] before the key is retained or any
//! signature is verified, and finish also refuses a key other than the one begin retained.
//!
//! Successful original admission feeds the concrete native operation owner. The embedding
//! app must first provision the complete signed artifact graph under independently selected
//! native configuration and authenticated genesis; no foreign input can substitute authority.

use std::sync::Arc;

use iroha_crypto::{Algorithm, PublicKey, Signature};
use iroha_data_model::{
    account::{AccountClass, AccountId, curve::CurveId},
    kagemusha::kagemusha_wallet_v1::*,
};
use rand::rand_core::TryRng as _;

use crate::{
    kagemusha_wallet_advance_v1::{
        KagemushaWalletFsV1, KagemushaWalletMarkerRecordV1, KagemushaWalletPlatformV1,
        KagemushaWalletProbeV1, KagemushaWalletProviderErrorV1, KagemushaWalletSlotIdV1,
        KagemushaWalletSlotStatusV1, KagemushaWalletUnavailableV1,
        kagemusha_wallet_provider_digest_v1,
    },
    kagemusha_wallet_artifacts_v1::{
        InstalledVerifierPackV1, producer_inventory::QualifiedWalletSourcesV1,
    },
    kagemusha_wallet_preparation_v1::PreparationV1,
    kagemusha_wallet_state_v1::{NativeCapsuleV1, NativeProviderV1},
};

type AdmittedParts<F, P> = (
    NativeProviderV1<F, P>,
    Arc<InstalledVerifierPackV1>,
    Arc<QualifiedWalletSourcesV1>,
    KagemushaWalletSlotIdV1,
    KagemushaWalletCredentialV1,
    AccountId,
    KagemushaWalletAssetScopeV1,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
);

/// Bounded original single-key account frame, before canonical decoding.
pub const ACCOUNT_ORIGINAL_MAX_BYTES_V1: usize = 4096;
/// Bounded authoritative asset-scope original, before canonical decoding.
pub const ASSET_SCOPE_ORIGINAL_MAX_BYTES_V1: usize = 1024;

/// Native admission failure. Storage/key errors remain distinct from invalid ownership.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// Original unfinished canonical read, retaining its opaque resource origin.
    #[error("wallet original read unavailable: {0}")]
    DecodeResource(#[source] norito::core::DecodeLocalRefusal),
    /// Provider reconciliation, unknown storage or key availability, or custody loss.
    #[error(transparent)]
    Provider(#[from] KagemushaWalletProviderErrorV1),
    /// Noncanonical or unauthenticated original, wrong installed source or account binding.
    #[error("wallet original intake rejected: {0}")]
    Authority(&'static str),
    /// No exact durable enrolled slot exists; enrollment/recovery is a separate workflow.
    #[error("no enrolled custody slot for the issued wallet")]
    NotEnrolled,
    /// More than one durable slot purports to own this exact wallet/key incarnation.
    #[error("ambiguous enrolled custody slots")]
    Ambiguous,
    /// The exact selected source changed while account authorization was pending.
    #[error("wallet source changed during original intake")]
    SourceChanged,
}

impl Error {
    fn decode_attempt(error: norito::core::DecodeAttemptError, invalid: &'static str) -> Self {
        error
            .into_local_refusal()
            .map_or_else(|_| Self::Authority(invalid), Self::DecodeResource)
    }

    fn preparation(error: crate::kagemusha_wallet_proofs_v1::Error, invalid: &'static str) -> Self {
        match error {
            crate::kagemusha_wallet_proofs_v1::Error::DecodeResource(original) => {
                Self::DecodeResource(original)
            }
            _ => Self::Authority(invalid),
        }
    }

    fn operation(error: crate::kagemusha_wallet_state_v1::Error, invalid: &'static str) -> Self {
        use crate::kagemusha_wallet_state_v1::Error as StateError;
        match error {
            StateError::DecodeResource(original) => Self::DecodeResource(original),
            _ => Self::Authority(invalid),
        }
    }

    pub(crate) fn into_state_error(
        self,
        invalid: crate::kagemusha_wallet_state_v1::Error,
    ) -> crate::kagemusha_wallet_state_v1::Error {
        match self {
            Self::DecodeResource(original) => {
                crate::kagemusha_wallet_state_v1::Error::DecodeResource(original)
            }
            _ => invalid,
        }
    }
}

fn require_installation(
    installed: ([u8; 32], [u8; 32]),
    qualified: ([u8; 32], [u8; 32]),
    provider_scheme: [u8; 32],
) -> Result<(), Error> {
    if qualified != installed || provider_scheme != installed.0 {
        return Err(Error::Authority("installed producer/provider scope"));
    }
    Ok(())
}

// Shared original decoder for intake and an already authenticated Send destination.
// The caller must obtain expected_digest from authenticated Native originals.
pub(crate) fn account(original: &[u8], expected_digest: &[u8; 32]) -> Result<AccountId, Error> {
    if original.is_empty() || original.len() > ACCOUNT_ORIGINAL_MAX_BYTES_V1 {
        return Err(Error::Authority("account frame bound"));
    }
    let account: AccountId = norito::core::classify_decode_attempt(|| {
        norito::decode_canonical_with_limits(
            original,
            norito::canonical_decode_limits(original.len()),
        )
    })
    .map_err(|error| Error::decode_attempt(error, "canonical account frame"))?;
    if account.single_key_algorithm() != Ok(Algorithm::Ed25519) {
        return Err(Error::Authority("existing single Ed25519 account"));
    }
    if kagemusha_wallet_account_digest_v1(&account)
        .map_err(|_| Error::Authority("account digest"))?
        != *expected_digest
    {
        return Err(Error::Authority("enrolled account"));
    }
    Ok(account)
}

pub(crate) fn asset_scope(
    original: &[u8],
    expected: &[u8; 32],
) -> Result<KagemushaWalletAssetScopeV1, Error> {
    if original.is_empty() || original.len() > ASSET_SCOPE_ORIGINAL_MAX_BYTES_V1 {
        return Err(Error::Authority("asset scope original bound"));
    }
    let scope: KagemushaWalletAssetScopeV1 = norito::core::classify_decode_attempt(|| {
        norito::decode_canonical_with_limits(
            original,
            norito::canonical_decode_limits(original.len()),
        )
    })
    .map_err(|error| Error::decode_attempt(error, "canonical asset scope original"))?;
    scope
        .validate()
        .map_err(|_| Error::Authority("asset scope"))?;
    if scope.asset_digest() != *expected {
        return Err(Error::Authority("issuer-authenticated asset scope/scale"));
    }
    Ok(scope)
}

fn bind_challenge(
    challenge: &KagemushaWalletEnrollmentChallengeV1,
    marker: &KagemushaWalletMarkerV1,
    credential: &KagemushaWalletCredentialV1,
) -> Result<(), Error> {
    challenge
        .validate()
        .map_err(|_| Error::Authority("retained enrollment challenge"))?;
    marker
        .validate()
        .map_err(|_| Error::Authority("actual custody marker"))?;
    let body = &credential.body;
    if challenge.scheme_id != body.scheme_id
        || challenge.asset_digest != body.asset_digest
        || challenge.account_digest != body.account_digest
        || challenge.app_policy != body.app_policy
        || challenge.enrollment_id(&body.payment_key) != body.enrollment_id
        || challenge.wallet_id(&body.payment_key) != body.wallet_id
        || marker.scheme_id != body.scheme_id
        || marker.asset_digest != body.asset_digest
        || marker.wallet_id != body.wallet_id
        || marker.payment_key != body.payment_key
    {
        return Err(Error::Authority("retained owner/key/intent"));
    }
    Ok(())
}

/// The step of the account-key checks of `specs/account_id_commitment.md` section 6.5 that
/// refused a key. Callers report every step with their existing account error; the step only
/// fixes the order, which the checks run in exactly as listed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountKeyRefusalV1 {
    /// The account is not of the single-key class (multisig or protocol).
    Class,
    /// The account's clear curve byte is not Ed25519 (`0x01`).
    Curve,
    /// The key is not one canonical Ed25519 key.
    Key,
    /// `AccountId::new(key)` is not the account.
    Binding,
}

fn require_ed25519_account(account: &AccountId) -> Result<(), AccountKeyRefusalV1> {
    if account.class() != AccountClass::SingleKey {
        return Err(AccountKeyRefusalV1::Class);
    }
    if account.curve_id() != Some(CurveId::ED25519.as_u8()) {
        return Err(AccountKeyRefusalV1::Curve);
    }
    Ok(())
}

/// Check a decoded key an object carries against the account it names, in the section 6.5
/// order: account class single key, clear curve `0x01`, an Ed25519 key, then
/// `AccountId::new(key) == account`. A decoded `PublicKey` is canonical (it is validated as
/// it decodes). The returned key is the only key a caller may verify the account's signature
/// under; a refusal is never evidence of signer misbehaviour.
pub(crate) fn bind_account_public_key<'k>(
    account: &AccountId,
    key: &'k PublicKey,
) -> Result<&'k PublicKey, AccountKeyRefusalV1> {
    require_ed25519_account(account)?;
    if key.algorithm() != Algorithm::Ed25519 {
        return Err(AccountKeyRefusalV1::Key);
    }
    account
        .bind_signer_key(key)
        .map_err(|_| AccountKeyRefusalV1::Binding)
}

/// [`bind_account_public_key`] for the 32 raw key bytes a native export carries. The class
/// and the clear curve come first, so no key is decoded for a refused account; then the bytes
/// must be one canonical Ed25519 key (`PublicKey::from_bytes` refuses a non-canonical
/// encoding and a small-order or mixed-torsion point); then the binding.
pub(crate) fn bind_account_key_bytes(
    account: &AccountId,
    key: &[u8; 32],
) -> Result<PublicKey, AccountKeyRefusalV1> {
    require_ed25519_account(account)?;
    let key =
        PublicKey::from_bytes(Algorithm::Ed25519, key).map_err(|_| AccountKeyRefusalV1::Key)?;
    account
        .bind_signer_key(&key)
        .map_err(|_| AccountKeyRefusalV1::Binding)?;
    Ok(key)
}

/// Verify one existing-account authorization. `key` is the 32-byte key the caller supplies
/// with the signature and `retained` the key its pending challenge retained from begin: the
/// supplied key passes the section 6.5 checks against `account`, then it must be `retained`
/// (neither key is trusted alone), and only then is the 64-byte signature over `challenge`
/// verified under it. Every key refusal is the existing
/// `Error::Authority("existing single Ed25519 account")`.
pub(crate) fn authorize_account(
    account: &AccountId,
    retained: &PublicKey,
    key: &[u8; 32],
    challenge: &[u8],
    original: &[u8],
) -> Result<(), Error> {
    let key = bind_account_key_bytes(account, key)
        .ok()
        .filter(|key| key == retained)
        .ok_or(Error::Authority("existing single Ed25519 account"))?;
    if original.len() != 64 || challenge.len() != 32 {
        return Err(Error::Authority("original account authorization bound"));
    }
    Signature::from_bytes(original)
        .verify(&key, challenge)
        .map_err(|_| Error::Authority("existing account authorization"))
}

pub(crate) fn open_message(
    nonce: &[u8; 32],
    manifest: &[u8; 32],
    slot: &KagemushaWalletSlotIdV1,
    marker_file_digest: &[u8; 32],
    originals: [&[u8]; 4],
) -> Vec<u8> {
    // Provider-local SHA framing, not a monetary G1 signature domain. Length-delimited
    // originals prevent cross-role/cross-incarnation reuse of the existing account loan.
    let mut transcript = b"iroha:kagemusha:wallet:original-open:v1\0".to_vec();
    transcript.extend_from_slice(nonce);
    transcript.extend_from_slice(manifest);
    transcript.extend_from_slice(&slot.0);
    transcript.extend_from_slice(marker_file_digest);
    for original in originals {
        transcript.extend_from_slice(&(original.len() as u64).to_le_bytes());
        transcript.extend_from_slice(original);
    }
    kagemusha_wallet_provider_digest_v1("original-open-account", &transcript).to_vec()
}

// Bounded carrier retention only. No decoded identity, slot or installation is minted here.
fn retain_originals(originals: [&[u8]; 4]) -> Option<[Vec<u8>; 4]> {
    let bounds = [
        KAGEMUSHA_WALLET_CREDENTIAL_MAX_BYTES_V1,
        KAGEMUSHA_WALLET_MESSAGE_MAX_BYTES_V1,
        ACCOUNT_ORIGINAL_MAX_BYTES_V1,
        ASSET_SCOPE_ORIGINAL_MAX_BYTES_V1,
    ];
    if originals
        .iter()
        .zip(bounds)
        .any(|(original, bound)| original.len() > bound)
    {
        return None;
    }
    Some(originals.map(<[u8]>::to_vec))
}

// Move-only check boundary used by both genuine begin and finish. Checks may reconcile
// provider custody; their actual owner is returned on refusal rather than rolled back,
// fabricated or erased. It grants no authority independently of the supplied real checks.
fn retain_checked<O, T>(
    mut owner: O,
    check: impl FnOnce(&mut O) -> Result<T, Error>,
) -> Result<(O, T), (O, Error)> {
    match check(&mut owner) {
        Ok(value) => Ok((owner, value)),
        Err(error) => Err((owner, error)),
    }
}

fn same_originals(held: &[Vec<u8>; 4], proposed: [&[u8]; 4]) -> bool {
    held.iter()
        .zip(proposed)
        .all(|(before, after)| before.as_slice() == after)
}

fn pin_selected_source(
    retained: &mut Option<(KagemushaWalletSlotIdV1, [u8; 32])>,
    selected: (KagemushaWalletSlotIdV1, [u8; 32]),
) -> Result<(), Error> {
    match retained {
        Some(original) if *original != selected => Err(Error::SourceChanged),
        Some(_) => Ok(()),
        None => {
            *retained = Some(selected);
            Ok(())
        }
    }
}

// Native's existing begin is the only constructor. These private fields carry real
// exclusive provider ownership and original DATA; a failed check grants no admission.
struct WalletOpenIntakeV1<F: KagemushaWalletFsV1, P> {
    provider: NativeProviderV1<F, P>,
    installed: Arc<InstalledVerifierPackV1>,
    sources: Arc<QualifiedWalletSourcesV1>,
    originals: [Vec<u8>; 4],
    // The account key offered with the originals, checked against the decoded account by
    // every begin (section 6.5); a retry must offer the same bytes.
    account_public_key: [u8; 32],
    rejected_bound: bool,
    selected_source: Option<(KagemushaWalletSlotIdV1, [u8; 32])>,
}

/// Refused original intake retaining the SAME real provider and installed source owners.
/// There is no foreign/decoded constructor or serialized checkpoint. An oversized carrier
/// retains custody without copying its unbounded bytes and cannot become a different attempt.
pub struct WalletOpenBeginFailureV1<F: KagemushaWalletFsV1, P> {
    intake: WalletOpenIntakeV1<F, P>,
    error: Error,
}
impl<F: KagemushaWalletFsV1, P> WalletOpenBeginFailureV1<F, P> {
    /// Original refusal; reading it does not consume custody.
    #[must_use]
    pub fn error(&self) -> Error {
        self.error.clone()
    }

    /// Compare transport DATA with the four exact bounded originals and the account key
    /// already owned. A rejected oversized carrier never matches or permits replacement
    /// originals, and a different key is a different intake.
    #[must_use]
    pub fn matches_originals(&self, proposed: [&[u8]; 4], account_public_key: &[u8; 32]) -> bool {
        !self.intake.rejected_bound
            && same_originals(&self.intake.originals, proposed)
            && self.intake.account_public_key == *account_public_key
    }
}
impl<F: KagemushaWalletFsV1, P: KagemushaWalletPlatformV1> WalletOpenBeginFailureV1<F, P> {
    /// Recheck the SAME original intake against the SAME actual provider and source owners.
    /// A challenge is sampled only after all existing original/source checks succeed; no
    /// previous pending challenge is replaced and no enrollment side effect is dispatched.
    /// # Errors
    /// The new refusal retains this exact original custody again, including source/IO errors.
    #[expect(
        clippy::result_large_err,
        reason = "return the exact original custody owner on refusal without allocating a replacement"
    )]
    pub fn retry(self) -> Result<PendingWalletOpenV1<F, P>, Self> {
        PendingWalletOpenV1::begin_retained(self.intake)
    }
}

/// Refused account authorization retaining the SAME actual pending owner and challenge.
/// No failed signature, changed source or unavailable key creates a new challenge/slot.
pub struct WalletOpenFinishFailureV1<F: KagemushaWalletFsV1, P> {
    pending: PendingWalletOpenV1<F, P>,
    error: Error,
}
impl<F: KagemushaWalletFsV1, P> WalletOpenFinishFailureV1<F, P> {
    /// Return the actual pending owner and the original refusal without reconstructing either.
    #[must_use]
    pub fn into_parts(self) -> (PendingWalletOpenV1<F, P>, Error) {
        (self.pending, self.error)
    }
}

/// Move-only account authorization challenge retaining exclusive real provider custody.
/// It cannot be reconstructed from a foreign handle/identifier or serialized checkpoint.
pub struct PendingWalletOpenV1<F: KagemushaWalletFsV1, P> {
    provider: NativeProviderV1<F, P>,
    installed: Arc<InstalledVerifierPackV1>,
    sources: Arc<QualifiedWalletSourcesV1>,
    slot: KagemushaWalletSlotIdV1,
    marker_file_digest: [u8; 32],
    credential: KagemushaWalletCredentialV1,
    credential_original: Vec<u8>,
    certificate_set_original: Vec<u8>,
    account: AccountId,
    account_original: Vec<u8>,
    // Bound to `account` by begin (section 6.5); finish refuses any other key.
    account_public_key: PublicKey,
    asset_scope: KagemushaWalletAssetScopeV1,
    asset_scope_original: Vec<u8>,
    challenge: Vec<u8>,
}

/// Fully admitted original owner, awaiting the genuine native operation/folding owner.
/// Private fields confer no arbitrary signature, fabricated proof or replacement-key path.
pub struct AdmittedWalletV1<F: KagemushaWalletFsV1, P> {
    provider: NativeProviderV1<F, P>,
    installed: Arc<InstalledVerifierPackV1>,
    sources: Arc<QualifiedWalletSourcesV1>,
    slot: KagemushaWalletSlotIdV1,
    credential: KagemushaWalletCredentialV1,
    credential_original: Vec<u8>,
    certificate_set_original: Vec<u8>,
    account: AccountId,
    account_original: Vec<u8>,
    asset_scope: KagemushaWalletAssetScopeV1,
    asset_scope_original: Vec<u8>,
}

// Before selection, E6 is the only durable credential witness. After selection, the
// reconciled capsule is authoritative for both Pending and Released: Refresh already
// retained the successor credential in the source-selected custody transaction. A
// separate indexed renewal file would be a second, unsynchronized publication.
// `selected` comes only from provider.current_capsule(), never from caller DATA.
fn bind_source_credential(
    credential: &KagemushaWalletCredentialV1,
    credential_original: &[u8],
    selected: Option<(&KagemushaWalletStateV1, &KagemushaWalletStatementV1)>,
    enrollment_original: impl FnOnce() -> Result<Option<Vec<u8>>, KagemushaWalletProviderErrorV1>,
) -> Result<(), Error> {
    if let Some((state, statement)) = selected {
        state
            .validate_for_credential(credential)
            .map_err(|_| Error::Authority("source credential/state"))?;
        statement
            .validate_for_credential(credential)
            .map_err(|_| Error::Authority("source credential/statement"))?;
    } else {
        if credential.body.renewal_sequence != 0 {
            return Err(Error::Authority("renewal without selected source"));
        }
        if enrollment_original()?.as_deref() != Some(credential_original) {
            return Err(Error::Authority("retained enrollment/credential original"));
        }
    }
    Ok(())
}

fn source<F: KagemushaWalletFsV1, P: KagemushaWalletPlatformV1>(
    provider: &mut NativeProviderV1<F, P>,
    slot: &KagemushaWalletSlotIdV1,
    credential: &KagemushaWalletCredentialV1,
    credential_original: &[u8],
) -> Result<KagemushaWalletMarkerRecordV1, Error> {
    let status = provider.status(slot)?;
    let marker = match status {
        KagemushaWalletSlotStatusV1::Enrollment(record)
        | KagemushaWalletSlotStatusV1::Pending(record)
        | KagemushaWalletSlotStatusV1::Released(record) => record,
        KagemushaWalletSlotStatusV1::Terminal(_) => {
            return Err(KagemushaWalletProviderErrorV1::Terminal.into());
        }
        _ => return Err(Error::NotEnrolled),
    };
    let intent = provider
        .read_intent(slot)?
        .ok_or(Error::Authority("missing actual enrollment intent"))?;
    bind_challenge(&intent.challenge, marker.marker(), credential)?;
    let enrollment = provider
        .enrollment_record(slot)?
        .ok_or(Error::Authority("missing retained enrollment request"))?;
    let original_marker =
        KagemushaWalletMarkerV1::enrollment(&intent.challenge, credential.body.payment_key)
            .map_err(|_| Error::Authority("enrollment marker original"))?;
    if enrollment.request.is_empty()
        || enrollment.enrollment_marker_digest
            != original_marker
                .marker_digest()
                .map_err(|_| Error::Authority("enrollment marker digest"))?
    {
        return Err(Error::Authority("retained enrollment/credential original"));
    }
    // Reconciliation caches verified marker bytes. This fresh positive key read is needed
    // at both account-admission boundaries; null/error never becomes absence or freshness.
    match provider.probe_payment_key(slot)? {
        KagemushaWalletProbeV1::Present(key) if key == credential.body.payment_key => {}
        KagemushaWalletProbeV1::Present(_) | KagemushaWalletProbeV1::Absent => {
            return Err(KagemushaWalletProviderErrorV1::KeyLost.into());
        }
        KagemushaWalletProbeV1::Unavailable(reason) => {
            return Err(KagemushaWalletProviderErrorV1::Unavailable(reason).into());
        }
    }
    // A failed or unavailable selected-capsule read must not fall back to E6.
    let capsule = provider.current_capsule(slot)?;
    bind_source_credential(
        credential,
        credential_original,
        capsule.as_ref().map(|capsule| match capsule {
            NativeCapsuleV1::Ordinary(capsule) => {
                let body = capsule.body();
                (&body.successor_state, &body.statement)
            }
            NativeCapsuleV1::Suffix(capsule) => {
                let body = capsule.body();
                (&body.successor_state, &body.statement)
            }
        }),
        || provider.credential(slot, 0),
    )?;
    let after = provider.status(slot)?;
    if after
        .marker()
        .map(crate::kagemusha_wallet_advance_v1::KagemushaWalletMarkerRecordV1::marker_file_digest)
        != Some(marker.marker_file_digest())
    {
        return Err(Error::SourceChanged);
    }
    Ok(marker)
}

// Called only after issuer credential, account and asset authentication. A different
// positive orphan key cannot own that credential; all selected-source checks remain below.
// Kept crate-visible for provider-custody regression tests of this exact opening path.
pub(crate) fn select_enrolled_source<F: KagemushaWalletFsV1, P: KagemushaWalletPlatformV1>(
    provider: &mut NativeProviderV1<F, P>,
    credential: &KagemushaWalletCredentialV1,
    credential_original: &[u8],
    pinned: Option<(KagemushaWalletSlotIdV1, [u8; 32])>,
) -> Result<(KagemushaWalletSlotIdV1, [u8; 32]), Error> {
    let mut selected = None;
    for slot in provider.slots()? {
        // Enrollment originals can identify retained custody of another scheme without
        // reconciling it as this provider's wallet. A pinned source may never be excluded.
        let foreign = match provider.read_intent_for_enrollment_search(&slot)? {
            Some(intent) => &intent.challenge.scheme_id != provider.scheme_id(),
            None => provider.foreign_enrollment_without_intent(&slot)?,
        };
        if foreign {
            if pinned.is_some_and(|(selected, _)| selected == slot) {
                return Err(Error::SourceChanged);
            }
            continue;
        }
        let status = match provider.status(&slot) {
            Ok(status) => status,
            Err(error @ KagemushaWalletProviderErrorV1::LostCustody(
                crate::kagemusha_wallet_advance_v1::KagemushaWalletLostCustodyV1::KeyWithoutMarker,
            )) if pinned.is_none_or(|(selected, _)| selected != slot) => {
                if provider.key_only_orphan(&slot)?
                    .is_some_and(|key| key != credential.body.payment_key)
                {
                    continue;
                }
                return Err(error.into());
            }
            Err(error) => return Err(error.into()),
        };
        if status
            .marker()
            .is_some_and(|record| record.marker().wallet_id == credential.body.wallet_id)
        {
            let marker = source(provider, &slot, credential, credential_original)?;
            if selected.is_some() {
                return Err(Error::Ambiguous);
            }
            selected = Some((slot, *marker.marker_file_digest()));
        }
    }
    selected.ok_or(Error::NotEnrolled)
}

impl<F: KagemushaWalletFsV1, P: KagemushaWalletPlatformV1> PendingWalletOpenV1<F, P> {
    /// Admit authenticated originals against a real durable slot and positive hardware key.
    /// The immutable installation capabilities come from Native's authenticated loader.
    /// No slot/wallet/scheme/manifest identity is accepted from the foreign caller.
    /// `account_public_key` is the account's 32-byte Ed25519 key: it must pass the section
    /// 6.5 checks against the decoded account before any source is selected or a challenge
    /// is sampled, and it is retained for [`Self::finish`].
    /// # Errors
    /// Every invalid original, a key that fails the section 6.5 checks
    /// (`Error::Authority("existing single Ed25519 account")`), unknown storage/key, changed
    /// source or nonce refusal returns the SAME exclusive provider, installation and source
    /// owners in an opaque failure.
    #[expect(
        clippy::result_large_err,
        reason = "return the exact original custody owner on refusal without allocating a replacement"
    )]
    pub fn begin(
        provider: NativeProviderV1<F, P>,
        installed: Arc<InstalledVerifierPackV1>,
        sources: Arc<QualifiedWalletSourcesV1>,
        credential_original: &[u8],
        certificate_set_original: &[u8],
        account_original: &[u8],
        account_public_key: &[u8; 32],
        asset_scope_original: &[u8],
    ) -> Result<Self, WalletOpenBeginFailureV1<F, P>> {
        let (originals, rejected_bound) = retain_originals([
            credential_original,
            certificate_set_original,
            account_original,
            asset_scope_original,
        ])
        .map_or_else(
            || (std::array::from_fn(|_| Vec::new()), true),
            |originals| (originals, false),
        );
        Self::begin_retained(WalletOpenIntakeV1 {
            provider,
            installed,
            sources,
            originals,
            account_public_key: *account_public_key,
            rejected_bound,
            selected_source: None,
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "return the exact original custody owner on refusal without allocating a replacement"
    )]
    fn begin_retained(
        intake: WalletOpenIntakeV1<F, P>,
    ) -> Result<Self, WalletOpenBeginFailureV1<F, P>> {
        let prepared = retain_checked(intake, |intake| {
            if intake.rejected_bound {
                return Err(Error::Authority("original intake frame bound"));
            }
            let provider = &mut intake.provider;
            let installed = &intake.installed;
            let sources = &intake.sources;
            let [
                credential_original,
                certificate_set_original,
                account_original,
                asset_scope_original,
            ] = &intake.originals;
            require_installation(
                (
                    installed.verifier().scheme().scheme_id(),
                    installed.verifier().manifest_digest(),
                ),
                sources.installation(),
                *provider.scheme_id(),
            )?;
            let preparation = PreparationV1::new(installed)
                .map_err(|error| Error::preparation(error, "installed preparation source"))?;
            let authenticated = preparation
                .authenticate_credential_set(credential_original, certificate_set_original)
                .map_err(|error| Error::operation(error, "issuer-authenticated originals"))?;
            let credential = *authenticated.credential();
            let account = account(account_original, &credential.body.account_digest)?;
            // The account key is checked before any source is selected or nonce sampled.
            let account_public_key =
                bind_account_key_bytes(&account, &intake.account_public_key)
                    .map_err(|_| Error::Authority("existing single Ed25519 account"))?;
            let asset_scope = asset_scope(asset_scope_original, &credential.body.asset_digest)?;
            let (slot, marker_file_digest) = select_enrolled_source(
                provider,
                &credential,
                credential_original,
                intake.selected_source,
            )?;
            // Once actual source validation succeeds, even a later RNG/platform refusal
            // cannot silently reselect another marker/source on retry.
            pin_selected_source(&mut intake.selected_source, (slot, marker_file_digest))?;
            let mut nonce = [0; 32];
            rand::rngs::SysRng.try_fill_bytes(&mut nonce).map_err(|_| {
                KagemushaWalletProviderErrorV1::Unavailable(KagemushaWalletUnavailableV1::Platform(
                    0,
                ))
            })?;
            if nonce == [0; 32] {
                return Err(Error::Authority("zero Native nonce"));
            }
            let challenge = open_message(
                &nonce,
                &installed.verifier().manifest_digest(),
                &slot,
                &marker_file_digest,
                [
                    credential_original,
                    certificate_set_original,
                    account_original,
                    asset_scope_original,
                ],
            );
            Ok((
                slot,
                marker_file_digest,
                credential,
                account,
                account_public_key,
                asset_scope,
                challenge,
            ))
        });
        let (
            intake,
            (
                slot,
                marker_file_digest,
                credential,
                account,
                account_public_key,
                asset_scope,
                challenge,
            ),
        ) = match prepared {
            Ok(selected) => selected,
            Err((intake, error)) => return Err(WalletOpenBeginFailureV1 { intake, error }),
        };
        let [
            credential_original,
            certificate_set_original,
            account_original,
            asset_scope_original,
        ] = intake.originals;
        Ok(Self {
            provider: intake.provider,
            installed: intake.installed,
            sources: intake.sources,
            slot,
            marker_file_digest,
            credential,
            credential_original,
            certificate_set_original,
            account,
            account_original,
            account_public_key,
            asset_scope,
            asset_scope_original,
            challenge,
        })
    }

    /// The exact fresh Native message for the selected existing Ed25519 account loan.
    #[must_use]
    pub fn challenge(&self) -> &[u8] {
        &self.challenge
    }

    /// Explicitly abandon this account challenge while retaining the actual unadmitted provider.
    /// Ordinary validation/IO failures never invoke this deliberate cancellation path.
    #[must_use]
    pub fn abandon(self) -> NativeProviderV1<F, P> {
        self.provider
    }

    /// Compare transport DATA with the exact originals and account key bound by this pending
    /// challenge. This check does not reselect a slot, alter source authority or sample a nonce.
    #[must_use]
    pub fn matches_originals(&self, proposed: [&[u8]; 4], account_public_key: &[u8; 32]) -> bool {
        [
            self.credential_original.as_slice(),
            self.certificate_set_original.as_slice(),
            self.account_original.as_slice(),
            self.asset_scope_original.as_slice(),
        ] == proposed
            && self.account_public_key.to_bytes().1 == account_public_key.as_slice()
    }

    /// Run the section 6.5 checks on a key a caller presents again for this pending
    /// challenge, then require the key begin retained. Neither key is trusted alone.
    /// # Errors
    /// `Error::Authority("existing single Ed25519 account")` for any refused key.
    pub fn require_account_key(&self, account_public_key: &[u8; 32]) -> Result<(), Error> {
        bind_account_key_bytes(&self.account, account_public_key)
            .ok()
            .filter(|key| *key == self.account_public_key)
            .map(drop)
            .ok_or(Error::Authority("existing single Ed25519 account"))
    }

    /// Consume one authorization and recheck the exact source and actual payment key.
    /// `account_public_key` is checked in the section 6.5 order and must be the key begin
    /// retained before the signature is verified under it.
    /// Every refusal returns the SAME pending owner, preserving its exact original challenge.
    /// # Errors
    /// A key that fails the section 6.5 checks or differs from the retained one, wrong
    /// account signature, stale/changed source, unknown key/storage or lost custody.
    #[expect(
        clippy::result_large_err,
        reason = "return the exact original custody owner on refusal without allocating a replacement"
    )]
    pub fn finish(
        self,
        account_public_key: &[u8; 32],
        account_signature: &[u8],
    ) -> Result<AdmittedWalletV1<F, P>, WalletOpenFinishFailureV1<F, P>> {
        let checked = retain_checked(self, |pending| {
            authorize_account(
                &pending.account,
                &pending.account_public_key,
                account_public_key,
                &pending.challenge,
                account_signature,
            )?;
            let marker = source(
                &mut pending.provider,
                &pending.slot,
                &pending.credential,
                &pending.credential_original,
            )?;
            if marker.marker_file_digest() != &pending.marker_file_digest {
                return Err(Error::SourceChanged);
            }
            Ok(())
        });
        let (pending, ()) = match checked {
            Ok(checked) => checked,
            Err((pending, error)) => return Err(WalletOpenFinishFailureV1 { pending, error }),
        };
        Ok(AdmittedWalletV1 {
            provider: pending.provider,
            installed: pending.installed,
            sources: pending.sources,
            slot: pending.slot,
            credential: pending.credential,
            credential_original: pending.credential_original,
            certificate_set_original: pending.certificate_set_original,
            account: pending.account,
            account_original: pending.account_original,
            asset_scope: pending.asset_scope,
            asset_scope_original: pending.asset_scope_original,
        })
    }
}

impl<F: KagemushaWalletFsV1, P> AdmittedWalletV1<F, P> {
    /// Exact account identity admitted from its original and existing key authorization.
    #[must_use]
    pub const fn account(&self) -> &AccountId {
        &self.account
    }

    /// Exact issuer-authenticated credential of the actual selected source.
    #[must_use]
    pub const fn credential(&self) -> &KagemushaWalletCredentialV1 {
        &self.credential
    }

    /// Exact credential, Enrollment `CertificateSet`, account and asset-scope frames,
    /// retained for the authentic native operation owner.
    #[must_use]
    pub fn originals(&self) -> (&[u8], &[u8], &[u8], &[u8]) {
        (
            &self.credential_original,
            &self.certificate_set_original,
            &self.account_original,
            &self.asset_scope_original,
        )
    }

    /// Authoritative monetary asset and scale bound by the authenticated credential.
    /// Native immutable review metadata uses this original; the App never infers scope.
    #[must_use]
    pub const fn asset_scope(&self) -> &KagemushaWalletAssetScopeV1 {
        &self.asset_scope
    }

    /// Move the real admission into Native's operation owner, keeping exclusive custody
    /// and every exact owner original. This is crate-private and grants no foreign open.
    pub(crate) fn into_parts(self) -> AdmittedParts<F, P> {
        (
            self.provider,
            self.installed,
            self.sources,
            self.slot,
            self.credential,
            self.account,
            self.asset_scope,
            self.credential_original,
            self.certificate_set_original,
            self.account_original,
            self.asset_scope_original,
        )
    }
}

#[cfg(test)]
#[path = "kagemusha_wallet_intake_v1/tests.rs"]
mod tests;
