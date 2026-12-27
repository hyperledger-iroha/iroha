//! Deterministic original input supplier over the production encrypted software wallet.
//!
//! Only explicit initial preparation reproduces the fixture's actually activated notes.
//! Production custody owns reservation, original-round reopen, input exclusion and atomic
//! verified-success cleanup. Recover never invokes the deterministic input supplier.
//! Fixture signing seeds are test-only, not a production deterministic-key recommendation.
use super::*;
use iroha::client::{PrivateSettlementRequest, VerifiedPrivateSettlementOutcome};
use iroha::workflow::Digest32;
use iroha_core_privacy::privacy_engines::atomic_private_settlement::{
    AtomicPrivateSettlementAuthorizedWalletLegV1, AtomicPrivateSettlementReservationInspectionV1,
    inspect_atomic_private_settlement_authorized_leg_v1,
};
use iroha_data_model::nexus::PrivateSettlementProofIntentV1;
use iroha_private_settlement::{
    FilePrivateSettlementWallet, MAX_PRIVATE_SETTLEMENT_WALLET_BYTES,
    OneCallPrivateSettlementError, PrivateSettlementBusinessTerms,
    PrivateSettlementRestrictedOpening, PrivateSettlementWallet,
    PrivateSettlementWalletStorageError, PrivateSettlementWithdrawal,
    PrivateSettlementWithdrawalReceipt,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(super) const MAX_WALLET_INDEX_BYTES: usize = MAX_PRIVATE_SETTLEMENT_WALLET_BYTES;
/// Exact parent-selected restricted openings, transported only through bounded runtime stdin.
/// Hybrid audit keys are generated once by the original pool owner, never regenerated on resume.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::OriginalOpening")]
pub(super) struct OriginalOpening {
    pub(super) governance: PrivateSettlementPoolGovernanceV1,
    pub(super) policy: PrivateSettlementAuditPolicyV1,
}
pub(super) fn original_openings(governed: &[GovernedLeg]) -> Vec<OriginalOpening> {
    governed
        .iter()
        .map(|leg| OriginalOpening {
            governance: leg.governance.clone(),
            policy: leg.policy.clone(),
        })
        .collect()
}
// Only fresh fixture inputs need an in-memory owner between sizing and reservation.
// The native authorization wipes its secrets on drop, including a later leg's refusal.
struct SizedOriginal {
    round: Digest32,
    bundle_id: Hash,
    authorized: AtomicPrivateSettlementAuthorizedWalletLegV1,
}
pub(super) struct OriginalWallet {
    originals: Vec<OriginalOpening>,
    custody: FilePrivateSettlementWallet,
    sized: std::sync::Mutex<[Option<SizedOriginal>; PARTICIPANT_COUNT]>,
    enabled: AtomicBool,
    pub(super) openings: AtomicUsize,
    pub(super) stages: AtomicUsize,
    pub(super) preflights: AtomicUsize,
    pub(super) reservations_called: AtomicUsize,
    pub(super) reconciliations: AtomicUsize,
    // Calls into the withdrawal forward, failed ones included (CX1ay section 5). It stays
    // child-local: no report field, log line or gate input carries it.
    pub(super) withdrawals: AtomicUsize,
}
impl OriginalWallet {
    pub(super) fn open(
        originals: Vec<OriginalOpening>,
        path: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<Self> {
        ensure!(
            originals.len() == PARTICIPANT_COUNT,
            "exact original wallet opening count required"
        );
        for opening in &originals {
            opening.governance.validate()?;
            opening.policy.validate()?;
        }
        Ok(Self {
            originals,
            custody: FilePrivateSettlementWallet::open(path, key, MAX_WALLET_INDEX_BYTES)?,
            sized: std::sync::Mutex::new(std::array::from_fn(|_| None)),
            enabled: AtomicBool::new(false),
            openings: AtomicUsize::new(0),
            stages: AtomicUsize::new(0),
            preflights: AtomicUsize::new(0),
            reservations_called: AtomicUsize::new(0),
            reconciliations: AtomicUsize::new(0),
            withdrawals: AtomicUsize::new(0),
        })
    }
    pub(super) fn enable_explicit_continuation(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }
    fn terms(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        (&OriginalOpening, PrivateSettlementLegPrivateData),
        OneCallPrivateSettlementError,
    > {
        if !self.enabled.load(Ordering::SeqCst) {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        let governed = self
            .originals
            .get(usize::from(ordinal))
            .ok_or(OneCallPrivateSettlementError::Binding)?;
        let leg = intent
            .legs
            .get(usize::from(ordinal))
            .ok_or(OneCallPrivateSettlementError::Binding)?;
        let body = &governed.governance.body;
        if intent.validate().is_err()
            || leg.route != body.route
            || leg.pool_id != body.pool_id
            || leg.asset_binding_commitment != body.asset_binding_commitment
            || leg.audit_policy_digest != governed.policy.policy_digest
            || [intent.authority_context_height, intent.expiry_height]
                .into_iter()
                .any(|height| {
                    governed
                        .governance
                        .validate_against_policy_at(&governed.policy, height)
                        .is_err()
                })
        {
            return Err(PrivateSettlementWalletStorageError::Binding.into());
        }
        let data = default_private_settlement_leg_data(usize::from(ordinal));
        let reimbursement = if ordinal == intent.reimbursement_leg_ordinal {
            5
        } else {
            0
        };
        if terms.asset != body.asset_definition_id
            || terms.payer != AccountId::new(data.payer.public_key().clone())
            || terms.recipient != AccountId::new(data.recipient.public_key().clone())
            || terms.amount != data.amount
            || terms.reimbursement != reimbursement
            || terms.memo != data.memo
        {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        Ok((governed, data))
    }
}
impl PrivateSettlementWallet for OriginalWallet {
    fn open_policy(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>
    {
        self.openings.fetch_add(1, Ordering::SeqCst);
        let (governed, _) = self.terms(intent, ordinal, terms)?;
        Ok(PrivateSettlementRestrictedOpening {
            governance: governed.governance.clone(),
            policy: governed.policy.clone(),
        })
    }
    fn preflight_authorized(
        &self,
        round: Digest32,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    > {
        self.preflights.fetch_add(1, Ordering::SeqCst);
        let (governed, data) = self.terms(intent, ordinal, terms)?;
        // Reopen through production custody first. Only a missing original permits
        // the explicit fixture supplier to reconstruct the funded authorization.
        match self
            .custody
            .preflight_authorized(round, intent, ordinal, terms)
        {
            Err(OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Missing,
            )) => {}
            result => return result,
        }
        let authorized = (|| -> Result<_> {
            let funding = private_settlement_funding(
                intent.network_id,
                &governed.governance,
                usize::from(ordinal),
                &data,
            )?;
            wallet_input::authorize_wallet_leg(
                intent,
                usize::from(ordinal),
                &governed.governance,
                &data,
                funding,
            )
        })()
        .map_err(OneCallPrivateSettlementError::Provider)?;
        let inspection =
            inspect_atomic_private_settlement_authorized_leg_v1(intent, ordinal, &authorized)?;
        let mut sized = self
            .sized
            .lock()
            .map_err(|_| OneCallPrivateSettlementError::Binding)?;
        sized[usize::from(ordinal)] = Some(SizedOriginal {
            round,
            bundle_id: intent.bundle_id,
            authorized,
        });
        Ok(inspection)
    }
    fn reserve_or_reopen(
        &self,
        round: Digest32,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    > {
        self.reservations_called.fetch_add(1, Ordering::SeqCst);
        let (governed, _) = self.terms(intent, ordinal, terms)?;
        let fresh = {
            let mut sized = self
                .sized
                .lock()
                .map_err(|_| OneCallPrivateSettlementError::Binding)?;
            let slot = &mut sized[usize::from(ordinal)];
            if slot
                .as_ref()
                .is_some_and(|leg| leg.round != round || leg.bundle_id != intent.bundle_id)
            {
                return Err(OneCallPrivateSettlementError::Binding);
            }
            slot.take()
        };
        if let Some(fresh) = fresh {
            let opening = PrivateSettlementRestrictedOpening {
                governance: governed.governance.clone(),
                policy: governed.policy.clone(),
            };
            self.custody
                .stage_authorized(intent, ordinal, terms, opening, fresh.authorized)?;
            self.stages.fetch_add(1, Ordering::SeqCst);
        }
        self.custody
            .reserve_or_reopen(round, intent, ordinal, terms)
    }
    fn reconcile_verified(
        &self,
        round: Digest32,
        prepared: &PrivateSettlementRequest,
        outcome: &VerifiedPrivateSettlementOutcome,
    ) -> std::result::Result<(), OneCallPrivateSettlementError> {
        PrivateSettlementWallet::reconcile_verified(&self.custody, round, prepared, outcome)?;
        self.reconciliations.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn withdraw_refused(
        &self,
        withdrawal: &PrivateSettlementWithdrawal<'_>,
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>
    {
        self.withdrawals.fetch_add(1, Ordering::SeqCst);
        PrivateSettlementWallet::withdraw_refused(&self.custody, withdrawal)
    }
}
const WALLET_CONTINUATION_INPUT_MAX: usize = 1024 * 1024;
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::WalletContinuationInput")]
struct WalletContinuationInput {
    originals: Vec<OriginalOpening>,
    intent: PrivateSettlementProofIntentV1,
    round: Digest32,
    path: String,
    original_authorization: Hash,
    key: [u8; 32],
}
impl Drop for WalletContinuationInput {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.key.zeroize();
    }
}

fn continue_wallet_in_fresh_process(input: &WalletContinuationInput) -> Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let (_, module) = module_path!()
        .split_once("::")
        .ok_or_else(|| eyre!("wallet child module must be nested in the test crate"))?;
    let filter = format!("{module}::cold_wallet_opening_continuity_child");
    let bytes = zeroize::Zeroizing::new(norito::encode_canonical(input)?);
    ensure!(bytes.len() <= WALLET_CONTINUATION_INPUT_MAX);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut child = tokio::process::Command::new(std::env::current_exe()?)
            .arg(&filter)
            .args(["--exact", "--ignored", "--test-threads=1", "--nocapture"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let pid = child.id().ok_or_else(|| eyre!("wallet child pid absent"))?;
        ensure!(pid != std::process::id());
        let outcome = tokio::time::timeout(Duration::from_secs(60), async {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| eyre!("wallet stdin absent"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| eyre!("wallet stdout absent"))?;
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| eyre!("wallet stderr absent"))?;
            let send = async {
                stdin.write_all(&bytes).await?;
                stdin.shutdown().await?;
                drop(stdin);
                let status = child.wait().await?;
                ensure!(status.success(), "original wallet child failed: {status}");
                Ok::<_, eyre::Report>(())
            };
            let read = |output: std::pin::Pin<Box<dyn tokio::io::AsyncRead>>| async move {
                let mut bytes = Vec::new();
                output.take(64 * 1024 + 1).read_to_end(&mut bytes).await?;
                ensure!(bytes.len() <= 64 * 1024, "wallet child log exceeds bound");
                Ok::<_, eyre::Report>(bytes)
            };
            let ((), stdout, _) =
                tokio::try_join!(send, read(Box::pin(stdout)), read(Box::pin(stderr)))?;
            let stdout = std::str::from_utf8(&stdout)?;
            ensure!(stdout.contains(&format!("test {filter} ... ")));
            ensure!(stdout.contains("1 passed; 0 failed; 0 ignored"));
            Ok::<_, eyre::Report>(())
        })
        .await;
        if !matches!(outcome, Ok(Ok(()))) {
            // Reap only the child created here; never target a node, compiler or agent process.
            let _ = child.start_kill();
            tokio::time::timeout(Duration::from_secs(5), child.wait()).await??;
        }
        outcome??;
        Ok(())
    })
}

#[test]
#[ignore = "bounded-stdin child of the original wallet opening continuity test"]
fn cold_wallet_opening_continuity_child() -> Result<()> {
    use iroha_core_privacy::privacy_engines::atomic_private_settlement::encode_atomic_private_settlement_reservation_v1;
    use std::io::Read as _;

    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(WALLET_CONTINUATION_INPUT_MAX as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(!bytes.is_empty() && bytes.len() <= WALLET_CONTINUATION_INPUT_MAX);
    let input: WalletContinuationInput =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    drop(bytes);
    ensure!(input.originals.len() == PARTICIPANT_COUNT);
    let data = default_private_settlement_leg_data(0);
    let terms = PrivateSettlementBusinessTerms {
        asset: input.originals[0]
            .governance
            .body
            .asset_definition_id
            .clone(),
        payer: AccountId::new(data.payer.public_key().clone()),
        recipient: AccountId::new(data.recipient.public_key().clone()),
        amount: data.amount,
        reimbursement: 5,
        memo: data.memo.clone(),
    };
    let wallet = OriginalWallet::open(
        input.originals.clone(),
        std::path::Path::new(&input.path),
        &input.key,
    )?;
    wallet.enable_explicit_continuation();
    // This explicit preparation continuation validates the supplied original openings again.
    // Read-only payment recovery never enters this supplier or restages inputs.
    wallet.open_policy(&input.intent, 0, &terms)?;
    let sized = wallet.preflight_authorized(input.round, &input.intent, 0, &terms)?;
    let original = wallet.reserve_or_reopen(input.round, &input.intent, 0, &terms)?;
    let (material, inspected) =
        encode_atomic_private_settlement_reservation_v1(&input.intent, 0, &original)?;
    ensure!(sized == inspected);
    ensure!(Hash::new(&material) == input.original_authorization);
    ensure!(wallet.openings.load(Ordering::SeqCst) == 1);
    ensure!(wallet.stages.load(Ordering::SeqCst) == 0);
    ensure!(wallet.preflights.load(Ordering::SeqCst) == 1);
    ensure!(wallet.reservations_called.load(Ordering::SeqCst) == 1);
    ensure!(wallet.reconciliations.load(Ordering::SeqCst) == 0);
    ensure!(wallet.withdrawals.load(Ordering::SeqCst) == 0);
    Ok(())
}

#[test]
fn cold_wallet_original_note_cas_reopens_only_the_original_round_and_intent() {
    use iroha_core_privacy::privacy_engines::atomic_private_settlement::encode_atomic_private_settlement_reservation_v1;
    let routes = (0..PARTICIPANT_COUNT)
        .map(|ordinal| PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(ordinal as u64 + 1),
            lane_id: LaneId::new(ordinal as u32 + 1),
            lane_incarnation: hash(0xE0 + ordinal as u8),
        })
        .collect::<Vec<_>>();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xF8)),
    );
    let governed = governed_legs(&routes, 301, 401).unwrap();
    let intent = super::intent(network, 301, 401, &governed).unwrap();
    let terms_for = |index: usize| {
        let data = default_private_settlement_leg_data(index);
        PrivateSettlementBusinessTerms {
            asset: governed[index].governance.body.asset_definition_id.clone(),
            payer: AccountId::new(data.payer.public_key().clone()),
            recipient: AccountId::new(data.recipient.public_key().clone()),
            amount: data.amount,
            reimbursement: if index == 0 { 5 } else { 0 },
            memo: data.memo,
        }
    };
    let terms = terms_for(0);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("original-wallet");
    let key = [73; 32];
    let replacement = governed_legs(&routes, 302, 401).unwrap();
    let last = PARTICIPANT_COUNT - 1;
    let mut mixed = original_openings(&governed);
    mixed[last].policy = replacement[last].policy.clone();
    let refused = OriginalWallet::open(mixed, &path, &key).unwrap();
    refused.enable_explicit_continuation();
    for i in 0..last {
        refused
            .open_policy(&intent, i as u8, &terms_for(i))
            .unwrap();
    }
    assert!(matches!(
        refused.open_policy(&intent, last as u8, &terms_for(last)),
        Err(OneCallPrivateSettlementError::WalletCustody(
            PrivateSettlementWalletStorageError::Binding
        ))
    ));
    assert_eq!(refused.stages.load(Ordering::SeqCst), 0);
    assert_eq!(refused.preflights.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    drop(refused);
    let wallet = OriginalWallet::open(original_openings(&governed), &path, &key).unwrap();
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    wallet.enable_explicit_continuation();
    wallet.open_policy(&intent, 0, &terms).unwrap();
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    let changed = super::intent(network, 302, 401, &governed).unwrap();
    let sized = wallet
        .preflight_authorized([23; 32], &intent, 0, &terms)
        .unwrap();
    assert!(
        wallet
            .reserve_or_reopen([24; 32], &intent, 0, &terms)
            .is_err()
    );
    assert!(
        wallet
            .reserve_or_reopen([23; 32], &changed, 0, &terms)
            .is_err()
    );
    assert_eq!(wallet.stages.load(Ordering::SeqCst), 0);
    // The file wallet may create its lock when checking for a prior reservation.
    assert!(!path.join("authorized-inputs.wallet").try_exists().unwrap());
    let original = wallet
        .reserve_or_reopen([23; 32], &intent, 0, &terms)
        .unwrap();
    let (original_bytes, inspected) =
        encode_atomic_private_settlement_reservation_v1(&intent, 0, &original).unwrap();
    assert_eq!(sized, inspected);
    drop(original);
    assert_eq!(wallet.stages.load(Ordering::SeqCst), 1);
    drop(wallet);
    let reopened = OriginalWallet::open(original_openings(&governed), &path, &key).unwrap();
    reopened.enable_explicit_continuation();
    let same = reopened
        .reserve_or_reopen([23; 32], &intent, 0, &terms)
        .unwrap();
    let (same_bytes, same_inspection) =
        encode_atomic_private_settlement_reservation_v1(&intent, 0, &same).unwrap();
    assert!(
        same_bytes.as_slice() == original_bytes.as_slice(),
        "original authorization changed"
    );
    assert_eq!(inspected, same_inspection);
    drop(same);
    assert!(
        reopened
            .reserve_or_reopen([24; 32], &intent, 0, &terms)
            .is_err()
    );
    assert!(
        reopened
            .preflight_authorized([24; 32], &intent, 0, &terms)
            .is_err()
    );
    assert!(
        reopened
            .reserve_or_reopen([23; 32], &changed, 0, &terms)
            .is_err()
    );
    let original_envelope = std::fs::read(path.join("authorized-inputs.wallet")).unwrap();
    continue_wallet_in_fresh_process(&WalletContinuationInput {
        originals: original_openings(&governed),
        intent: intent.clone(),
        round: [23; 32],
        path: path.to_str().unwrap().to_owned(),
        original_authorization: Hash::new(&original_bytes),
        key,
    })
    .unwrap();
    assert_eq!(
        std::fs::read(path.join("authorized-inputs.wallet")).unwrap(),
        original_envelope
    );
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 2);
    let wrong_path = root.path().join("wrong-original-openings");
    let wrong = OriginalWallet::open(original_openings(&replacement), &wrong_path, &key).unwrap();
    wrong.enable_explicit_continuation();
    assert!(matches!(
        wrong.open_policy(&intent, 0, &terms),
        Err(OneCallPrivateSettlementError::WalletCustody(
            PrivateSettlementWalletStorageError::Binding
        ))
    ));
    assert_eq!(wrong.stages.load(Ordering::SeqCst), 0);
    assert_eq!(wrong.reservations_called.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read_dir(&wrong_path).unwrap().count(), 0);
    // The changed intent can read the same authorized policy, but cannot acquire
    // the live input when it presents its independently sized authorization.
    reopened.open_policy(&changed, 0, &terms).unwrap();
    reopened
        .preflight_authorized([23; 32], &changed, 0, &terms)
        .unwrap();
    assert!(matches!(
        reopened.reserve_or_reopen([23; 32], &changed, 0, &terms),
        Err(OneCallPrivateSettlementError::WalletCustody(
            PrivateSettlementWalletStorageError::InputReserved
        ))
    ));
    assert_eq!(
        std::fs::read(path.join("authorized-inputs.wallet")).unwrap(),
        original_envelope
    );
    assert_eq!(
        reopened.stages.load(Ordering::SeqCst),
        0,
        "a new intent cannot stage an original active input"
    );
    assert_eq!(
        reopened.reconciliations.load(Ordering::SeqCst),
        0,
        "this original reservation test claims no successful settlement"
    );
    let foreign = OriginalWallet::open(original_openings(&governed), &path, &[74; 32]).unwrap();
    foreign.enable_explicit_continuation();
    assert!(
        foreign
            .preflight_authorized([23; 32], &intent, 0, &terms)
            .is_err()
    );
    assert!(
        foreign
            .reserve_or_reopen([23; 32], &intent, 0, &terms)
            .is_err()
    );
    assert_eq!(
        std::fs::read(path.join("authorized-inputs.wallet")).unwrap(),
        original_envelope
    );
}
