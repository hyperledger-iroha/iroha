//! Claim publication, signature binding, finality checks and crash recovery.

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::{AccountClass, AccountIdBytes, MultisigMember},
    asset::{AssetDefinitionId, AssetId},
    isi::mint_burn::{Burn, Mint, MintBox},
    transaction::{
        Executable, ExecutableBatchItem, FeePaymentIntent, IvmBytecode, SignedTransaction,
        TransactionBuilder,
    },
};

use super::*;
const H: u64 = 101;
const CUT: u64 = RESERVATION_START_BLOCK + 100;

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"claim test")))
}

fn keys() -> KeyPair {
    KeyPair::try_from_seed(vec![0x30; 32], Algorithm::Ed25519).unwrap()
}

fn issuer() -> AccountId {
    AccountId::new(keys().public_key().clone())
}

fn definition() -> AssetDefinitionId {
    let mut bytes = [0; 16];
    bytes[6] = 0x40;
    bytes[8] = 0x80;
    bytes[15] = 1;
    AssetDefinitionId::from_uuid_bytes(bytes).unwrap()
}

/// An asset any account could have defined.
fn other_definition() -> AssetDefinitionId {
    let mut bytes = definition().aid_bytes();
    bytes[15] = 2;
    AssetDefinitionId::from_uuid_bytes(bytes).unwrap()
}

fn hash(number: u8) -> Sora2TxHash {
    Sora2TxHash::from_bytes([number; 32])
}

fn remark(version: u64, recipient: impl Into<String>) -> Arc<Remark> {
    Arc::new(Remark::Claim {
        version,
        recipient: recipient.into(),
    })
}

fn current_recipient() -> String {
    let keys = KeyPair::try_from_seed(vec![0x31; 32], Algorithm::Ed25519).unwrap();
    AccountId::new(keys.public_key().clone())
        .id_bytes()
        .to_i105(CLAIM_CHAIN_DISCRIMINANT)
}

fn freeze() -> FrozenRecipients {
    let anchor = FreezeAnchor {
        network: *network().as_bytes(),
        checkpoint: H,
        checkpoint_hash: [3; 32],
        cutoff: CUT,
        cutoff_hash: [4; 32],
    };
    let rows = [0, 1, 2, 3].map(|number| {
        let mut literal = current_recipient();
        if number == 3 {
            literal.push(' ');
        }
        PublicationRow {
            recipient: resolve_v2(&literal).map_err(|error| error.to_string()),
            burn: BurnRemark {
                sora2_tx_hash: hash(number),
                burn_index: 0,
                sora2_block: CUT,
                amount: "6.000000001".parse().unwrap(),
                remark: remark(2, literal),
            },
        }
    });
    FrozenRecipients::prepare(anchor, rows, [hash(0)], [hash(1)]).unwrap()
}

struct Fixture {
    _owner: tempfile::TempDir,
    path: PathBuf,
    table: FrozenRecipients,
}

impl Fixture {
    fn new() -> Self {
        let owner = tempfile::tempdir().unwrap();
        let path = owner.path().canonicalize().unwrap().join("issuer");
        let fixture = Self {
            _owner: owner,
            path,
            table: freeze(),
        };
        ClaimService::initialize(
            &fixture.path,
            fixture.reopen(),
            fixture.table.digest(),
            definition(),
            issuer(),
        )
        .unwrap();
        fixture
    }
    fn reopen(&self) -> FrozenRecipients {
        FrozenRecipients::open(self.table.as_bytes(), self.table.digest()).unwrap()
    }
    fn service(&self) -> ClaimService {
        ClaimService::open(&self.path, self.table.digest(), definition(), issuer()).unwrap()
    }
}

#[derive(Default)]
struct SharedStore {
    approval: Option<[u8; 32]>,
    pending: BTreeMap<([u8; 32], Sora2TxHash), Vec<u8>>,
    access_checks: Vec<(AssetId, XorQuantity)>,
    writes: usize,
    fail_before: bool,
    fail_after: bool,
    wrong_response: bool,
    reservation_at_write: Option<Reservation>,
    supersessions: Vec<Supersession>,
}

#[derive(Clone)]
struct Certified {
    heads: FinalizedHeads,
    subsequent_burns: Vec<BurnRemark>,
    receipts: Vec<MintReceipt>,
    reservation: Reservation,
    active_issuer: AccountId,
    prior_issuer_envelopes: std::collections::BTreeSet<[u8; 32]>,
    access: Option<IssuanceAccess>,
    store: Arc<Mutex<SharedStore>>,
}

impl Default for Certified {
    fn default() -> Self {
        Self {
            heads: FinalizedHeads {
                minamoto: H + 1,
                minamoto_hash: [8; 32],
                sora2: CUT + 1,
                sora2_hash: [9; 32],
            },
            subsequent_burns: vec![],
            receipts: vec![],
            reservation: Reservation::Free,
            active_issuer: issuer(),
            prior_issuer_envelopes: Default::default(),
            access: Some(IssuanceAccess {
                crypto: CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap(),
                registered_multisig: None,
            }),
            store: Arc::default(),
        }
    }
}

impl CertifiedHistory for Certified {
    fn verify_extension(
        &self,
        anchor: FreezeAnchor,
        _: FinalizedHeads,
        burn: Sora2TxHash,
    ) -> Result<HistoryView, ServiceError> {
        assert_eq!(anchor.network, *network().as_bytes());
        Ok(HistoryView {
            heads: self.heads,
            subsequent_burns: self.subsequent_burns.clone(),
            receipts: self.receipts.clone(),
            prior_issuer_envelopes: self.prior_issuer_envelopes.clone(),
            reservation: self.reservation,
            pending_submission: self
                .store
                .lock()
                .unwrap()
                .pending
                .get(&(anchor.network, burn))
                .cloned(),
        })
    }

    fn verify_issuance(
        &self,
        heads: FinalizedHeads,
        authority: &AccountId,
        destination: &AssetId,
        amount: &XorQuantity,
    ) -> Result<IssuanceAccess, ServiceError> {
        assert_eq!(heads, self.heads);
        assert_eq!(authority, &self.active_issuer);
        self.store
            .lock()
            .unwrap()
            .access_checks
            .push((destination.clone(), amount.clone()));
        self.access.clone().ok_or(ServiceError::Evidence)
    }

    fn reserve_submission(&self, request: SubmissionRequest<'_>) -> Result<Vec<u8>, ServiceError> {
        let mut store = self.store.lock().unwrap();
        store.writes += 1;
        if std::mem::take(&mut store.fail_before) {
            return Err(ServiceError::Evidence);
        }
        let key = (request.anchor.network, request.burn);
        let current = store.reservation_at_write.unwrap_or(self.reservation);
        let existing = store.pending.get(&key).map(Vec::as_slice);
        if request.heads != self.heads
            || request.anchor.network != *network().as_bytes()
            || request.reservation != current
            || matches!(
                current,
                Reservation::Recorded {
                    release_proof: None,
                    ..
                }
            )
            || self.receipts.iter().any(|receipt| {
                receipt.applied
                    && receipt
                        .mints
                        .iter()
                        .any(|(asset, _)| asset.definition() == &definition())
            })
            || store
                .approval
                .is_some_and(|approval| approval != request.approval)
            || request.expected != existing
        {
            return Err(ServiceError::Evidence);
        }
        if let Some(old) = existing.filter(|bytes| *bytes != request.signed) {
            let proof = request.supersession.ok_or(ServiceError::Evidence)?;
            match proof {
                Supersession::Rejected(height) => assert!(self.receipts.iter().any(|r| {
                    !r.applied
                        && r.height == height
                        && norito::encode_canonical(&r.transaction).unwrap() == old
                })),
                Supersession::Expired(deadline) => {
                    let prior: SignedTransaction = norito::decode_canonical(old)?;
                    assert_eq!(prior.expires_at_height()?, Some(deadline));
                    assert!(self.heads.minamoto.saturating_add(1) >= deadline);
                }
            }
            store.supersessions.push(proof);
        } else {
            assert!(request.supersession.is_none());
        }
        store.approval = Some(request.approval);
        store.pending.insert(key, request.signed.to_owned());
        if std::mem::take(&mut store.fail_after) {
            return Err(ServiceError::Evidence);
        }
        if std::mem::take(&mut store.wrong_response) {
            return Ok(vec![0]);
        }
        Ok(request.signed.to_owned())
    }
}

fn sign(payment: &Entitlement, nonce: u32) -> Result<SignedTransaction, ServiceError> {
    sign_as(payment, nonce, &keys())
}

fn sign_as(
    payment: &Entitlement,
    nonce: u32,
    signer: &KeyPair,
) -> Result<SignedTransaction, ServiceError> {
    Ok(draft(
        payment,
        nonce,
        network(),
        AccountId::new(signer.public_key().clone()),
        &payment.hash.to_hex(),
    )
    .sign(signer.private_key()))
}

fn draft(
    payment: &Entitlement,
    nonce: u32,
    network: NetworkId,
    issuer: AccountId,
    claim: &str,
) -> TransactionBuilder {
    let destination = AssetId::new(
        definition(),
        AccountId::from_id_bytes(payment.recipient.id()),
    );
    let mut builder =
        TransactionBuilder::new(network, issuer, FeePaymentIntent::authority(vec![], None))
            .with_instructions([Mint::asset_quantity(
                payment.amount.as_quantity().clone(),
                destination,
            )]);
    builder.set_nonce(nonce.try_into().unwrap());
    let metadata = norito::json::from_value(norito::json!({
        "expires_at_height": (H + 10 + u64::from(nonce)),
        "sora_v2_claim_tx_hash": (claim),
        "sora_nexus_claim_recipient": (payment.recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT))
    }))
    .unwrap();
    builder.with_metadata(metadata)
}

fn no_sign(_: &Entitlement) -> Result<SignedTransaction, ServiceError> {
    panic!("a held, paid or replayed claim cannot sign")
}

fn request(literal: &str) -> ClaimRequest<'_> {
    ClaimRequest {
        sora2_tx_hash: literal,
        stated_recipient: None,
    }
}

fn receipt(bytes: &[u8], applied: bool) -> MintReceipt {
    executed(norito::decode_canonical(bytes).unwrap(), H + 2, applied)
}

/// The certified outcome of an envelope whose only mints are its own
/// instructions.
fn executed(transaction: SignedTransaction, height: u64, applied: bool) -> MintReceipt {
    let mints = match transaction.instructions() {
        Executable::Instructions(instructions) if applied => instructions
            .iter()
            .filter_map(|instruction| instruction.as_any().downcast_ref::<MintBox>())
            .filter_map(|mint| match mint {
                MintBox::Asset(mint) => Some((mint.destination().clone(), mint.object().clone())),
                MintBox::TriggerRepetitions(_) => None,
            })
            .collect(),
        _ => vec![],
    };
    MintReceipt {
        height,
        transaction_id: *transaction.hash_as_entrypoint().as_ref(),
        transaction,
        applied,
        mints,
    }
}

/// A transaction of an unrelated account that carries `claim` as its burn hash.
fn stranger_transaction(claim: Sora2TxHash, executable: Executable) -> SignedTransaction {
    let stranger = KeyPair::try_from_seed(vec![0x66; 32], Algorithm::Ed25519).unwrap();
    let metadata = norito::json::from_value(norito::json!({
        "sora_v2_claim_tx_hash": (claim.to_hex()),
        "sora_nexus_claim_recipient": (current_recipient())
    }))
    .unwrap();
    TransactionBuilder::new(
        network(),
        AccountId::new(stranger.public_key().clone()),
        FeePaymentIntent::authority(vec![], None),
    )
    .with_executable(executable)
    .with_metadata(metadata)
    .sign(stranger.private_key())
}

/// Everything an unrelated account can attach a burn hash to without minting
/// network XOR: a mint of its own asset to the burn's recipient for the exact
/// amount or another one, a transaction without any mint, a batch and code.
fn unrelated_executables(payment: &Entitlement) -> [Executable; 5] {
    let recipient = AccountId::from_id_bytes(payment.recipient.id());
    let own = AssetId::new(other_definition(), recipient);
    let exact = Mint::asset_quantity(payment.amount.as_quantity().clone(), own.clone());
    [
        [exact.clone()].into(),
        [Mint::asset_quantity(1_u32, own.clone())].into(),
        [Burn::asset_quantity(1_u32, own)].into(),
        Executable::Batch(vec![ExecutableBatchItem::Instruction(exact.into())].into()),
        IvmBytecode::from_compiled(vec![1, 2, 3]).into(),
    ]
}

#[test]
fn restart_requires_the_authenticated_inventory_even_for_a_new_issuer_process() {
    let fixture = Fixture::new();
    let reopen = |digest| ClaimService::open(&fixture.path, digest, definition(), issuer());
    let approved = fixture.table.digest();
    let path = fixture.path.join("recipients.nrt");
    let mut bytes = fs::read(&path).unwrap();
    assert_eq!(bytes, fixture.table.as_bytes());
    assert!(matches!(reopen([0; 32]), Err(ServiceError::Freeze)));
    assert!(reopen(approved).is_ok());
    bytes[0] ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(matches!(reopen(approved), Err(ServiceError::Freeze)));
    fs::remove_file(path).unwrap();
    assert!(matches!(reopen(approved), Err(ServiceError::Storage(_))));
}

#[test]
fn stated_recipient_must_match_the_current_minamoto_literal_exactly() {
    let recipient = current_recipient();
    let verified = resolve_v2(&recipient).unwrap();
    let foreign = verified.id().to_i105(369);
    let padded = format!(" {recipient}");
    let spelling = hash(1).to_hex();
    let mut claim = request(&spelling);
    for stated in [None, Some(recipient.as_str())] {
        claim.stated_recipient = stated;
        assert_eq!(claim.mismatched_recipient(&verified), None);
    }
    for stated in [foreign.as_str(), padded.as_str(), ""] {
        claim.stated_recipient = Some(stated);
        assert_eq!(claim.mismatched_recipient(&verified), Some(stated));
    }
}

#[test]
fn current_commitments_have_one_canonical_spelling() {
    let literal = current_recipient();
    let recipient = resolve_v2(&literal).unwrap();
    assert_eq!(recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT), literal);
    for bad in [format!(" {literal}"), format!("{literal}\u{feff}")] {
        assert!(matches!(
            resolve_v2(&bad),
            Err(LiteralReview::SurroundingWhitespace)
        ));
    }
    assert!(resolve_v2(&recipient.id().to_i105(0x0171)).is_err());
    assert_eq!(Sora2TxHash::from_hex(&hash(171).to_hex()), Some(hash(171)));
    assert!(Sora2TxHash::from_hex(&hash(171).to_hex().to_uppercase()).is_none());
    assert_eq!(
        Sora2TxHash::normalize(&format!(" 0x{} ", hash(171).to_hex().to_uppercase())),
        Some(hash(171))
    );
}

#[test]
fn cutoff_exclusions_and_current_burn_history_precede_signing() {
    let fixture = Fixture::new();
    let service = fixture.service();
    let mut view = Certified::default();
    for (i, expected) in [
        (0, Outcome::Paid),
        (1, Outcome::Held),
        (3, Outcome::Review),
        (4, Outcome::Missing),
    ] {
        assert_eq!(
            service
                .process(request(&hash(i).to_hex()), &view, no_sign)
                .unwrap(),
            expected
        );
    }
    assert!(view.store.lock().unwrap().access_checks.is_empty());
    let key = hash(4).to_hex();
    let recipient = current_recipient();
    view.subsequent_burns.push(BurnRemark {
        sora2_tx_hash: hash(4),
        burn_index: 0,
        sora2_block: CUT + 1,
        amount: 1u32.into(),
        remark: remark(1, recipient.clone()),
    });
    assert_eq!(
        service.process(request(&key), &view, no_sign).unwrap(),
        Outcome::Review
    );
    view.subsequent_burns[0].remark = remark(2, format!(" {recipient}"));
    assert_eq!(
        service.process(request(&key), &view, no_sign).unwrap(),
        Outcome::Review
    );
    view.subsequent_burns[0].remark = remark(2, recipient);
    assert!(matches!(
        service
            .process(request(&key), &view, |payment| sign(payment, 1))
            .unwrap(),
        Outcome::Submit(_)
    ));
    view.subsequent_burns[0].burn_index = 1;
    assert!(service.process(request(&key), &view, no_sign).is_err());
    view.subsequent_burns.clear();
    assert!(service.process(request(&key), &view, no_sign).is_err());
    view.reservation = Reservation::Recorded {
        generation: 1,
        release_proof: Some([9; 32]),
    };
    assert!(matches!(
        service
            .process(request(&hash(1).to_hex()), &view, |payment| sign(
                payment, 2
            ))
            .unwrap(),
        Outcome::Submit(_)
    ));
}

#[test]
fn restart_resends_exact_signed_intent_and_replaces_it_on_final_rejection() {
    let fixture = Fixture::new();
    let mut view = Certified::default();
    let key = hash(2).to_hex();
    let req = request(&key);
    assert!(
        fixture
            .service()
            .process(req, &view, |_| Err(ServiceError::Transaction))
            .is_err()
    );
    let Outcome::Submit(bytes) = fixture
        .service()
        .process(req, &view, |payment| sign(payment, 1))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(fixture.service().pending().unwrap(), vec![hash(2)]);
    // A crash before publication must leave the last committed journal authoritative.
    fs::write(
        fixture.path.join(".iroha-fs-interrupted.tmp"),
        b"interrupted",
    )
    .unwrap();
    let alias = format!(" 0x{key} ");
    assert_eq!(
        fixture
            .service()
            .process(request(&alias), &view, no_sign)
            .unwrap(),
        Outcome::Submit(bytes.clone())
    );
    view.heads.minamoto_hash = [0x42; 32];
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    view.heads.minamoto += 1;
    view.receipts.push(receipt(&bytes, false));
    let Outcome::Submit(second) = fixture
        .service()
        .process(req, &view, |payment| sign(payment, 2))
        .unwrap()
    else {
        panic!()
    };
    assert_ne!(bytes, second);
    view.heads.minamoto += 1;
    view.heads.minamoto_hash = [0x43; 32];
    let mut applied = receipt(&second, true);
    applied.height += 1;
    view.receipts.push(applied.clone());
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Paid
    );
    assert!(fixture.service().pending().unwrap().is_empty());
    let Lookup::Resolved(payment) = fixture.table.lookup(hash(2)) else {
        panic!()
    };
    let mut changed = payment.clone();
    changed.amount = "6".parse().unwrap();
    view.receipts[1] = executed(sign(&changed, 3).unwrap(), applied.height, true);
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    view.receipts[1] = applied.clone();
    view.receipts
        .push(executed(sign(&payment, 4).unwrap(), applied.height, true));
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    view.receipts.clear();
    assert!(fixture.service().process(req, &view, no_sign).is_err());
}

#[test]
fn concurrent_retries_sign_once_and_corruption_never_reinitializes() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let service = fixture.service();
    let signs = AtomicU64::new(0);
    let view = Certified::default();
    let issue = || {
        service
            .process(request(&key), &view, |payment| {
                signs.fetch_add(1, Ordering::Relaxed);
                sign(payment, 1)
            })
            .unwrap()
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(issue);
        let second = issue();
        assert_eq!(first.join().unwrap(), second);
    });
    assert_eq!(signs.load(Ordering::Relaxed), 1);
    let state = fixture.path.join("journal.nrt");
    fs::write(&state, b"interrupted").unwrap();
    assert!(
        service
            .process(request(&key), &Certified::default(), no_sign)
            .is_err()
    );
    fs::remove_file(state).unwrap();
    assert!(
        ClaimService::initialize(
            &fixture.path,
            fixture.reopen(),
            fixture.table.digest(),
            definition(),
            issuer()
        )
        .is_err()
    );
    assert!(
        ClaimService::open(
            &fixture.path,
            fixture.table.digest(),
            definition(),
            issuer()
        )
        .is_err()
    );
}

#[test]
fn uncertain_holds_cannot_disappear_and_expiry_needs_the_complete_finalized_prefix() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let mut view = Certified {
        reservation: Reservation::Recorded {
            generation: 1,
            release_proof: None,
        },
        ..Certified::default()
    };
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Held
    );
    view.reservation = Reservation::Free;
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Held
    );
    view.reservation = Reservation::Recorded {
        generation: 1,
        release_proof: Some([11; 32]),
    };
    let submitted = fixture
        .service()
        .process(req, &view, |payment| sign(payment, 1))
        .unwrap();
    view.heads.minamoto = H + 9;
    view.heads.minamoto_hash = [3; 32];
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        submitted
    );
    view.heads.minamoto = H + 10;
    view.heads.minamoto_hash = [4; 32];
    assert!(
        fixture
            .service()
            .process(req, &view, |payment| sign(payment, 1))
            .is_err()
    );
    let renewed = fixture
        .service()
        .process(req, &view, |payment| sign(payment, 2))
        .unwrap();
    assert_ne!(submitted, renewed);
}

#[test]
fn missed_hold_and_release_require_a_fresh_shared_read_after_signing() {
    let a = Fixture::new();
    let b = Fixture::new();
    let key = hash(1).to_hex();
    let req = request(&key);
    let first = Reservation::Recorded {
        generation: 1,
        release_proof: Some([11; 32]),
    };
    let second = Reservation::Recorded {
        generation: 2,
        release_proof: Some([12; 32]),
    };
    let mut view = Certified {
        reservation: first,
        ..Certified::default()
    };
    // Both tips can stay unchanged while the operator records a new hold
    // and release. Even the first submission must compare that generation.
    let stale = a.service().process(req, &view, |payment| {
        view.store.lock().unwrap().reservation_at_write = Some(second);
        sign(payment, 1)
    });
    assert!(matches!(stale, Err(ServiceError::Evidence)));
    assert!(view.store.lock().unwrap().pending.is_empty());
    view.reservation = second;
    let result = b.service().process(req, &view, |p| sign(p, 2)).unwrap();
    assert!(matches!(result, Outcome::Submit(_)));
    // A never observed Held(2). Its restart must still recover B's exact
    // envelope and reject a local rollback to the previous valid release.
    assert_eq!(a.service().process(req, &view, no_sign).unwrap(), result);
    view.reservation = first;
    let writes = view.store.lock().unwrap().writes;
    assert!(matches!(
        a.service().process(req, &view, no_sign),
        Err(ServiceError::Evidence)
    ));
    assert_eq!(view.store.lock().unwrap().writes, writes);
    view.reservation = second;
    assert_eq!(a.service().process(req, &view, no_sign).unwrap(), result);
}

#[test]
fn holds_require_monotonic_generations_and_distinct_stable_release_proofs() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let mut view = Certified::default();
    let release = |generation, byte| Reservation::Recorded {
        generation,
        release_proof: Some([byte; 32]),
    };
    let held = |generation| Reservation::Recorded {
        generation,
        release_proof: None,
    };
    let check = |view: &Certified| fixture.service().process(req, view, no_sign);
    for invalid in [held(0), release(0, 1), release(1, 0)] {
        view.reservation = invalid;
        assert!(matches!(check(&view), Err(ServiceError::Evidence)));
    }
    view.reservation = held(1);
    assert_eq!(check(&view).unwrap(), Outcome::Held);
    view.reservation = release(1, 11);
    let first = fixture
        .service()
        .process(req, &view, |p| sign(p, 1))
        .unwrap();
    assert_eq!(check(&view).unwrap(), first);
    for invalid in [held(1), release(1, 12)] {
        view.reservation = invalid;
        assert!(matches!(check(&view), Err(ServiceError::Evidence)));
    }
    view.reservation = held(2);
    assert_eq!(check(&view).unwrap(), Outcome::Held);
    assert_eq!(check(&view).unwrap(), Outcome::Held);
    for invalid in [release(1, 11), release(2, 11), held(1)] {
        view.reservation = invalid;
        assert!(matches!(check(&view), Err(ServiceError::Evidence)));
    }
    view.reservation = release(2, 12);
    assert_eq!(check(&view).unwrap(), first);
    view.reservation = release(3, 11);
    assert!(matches!(check(&view), Err(ServiceError::Evidence)));
    view.reservation = release(3, 13);
    assert_eq!(check(&view).unwrap(), first);
}

#[test]
fn refusal_before_submission_preserves_entitlement() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let mut req = request(&key);
    req.stated_recipient = Some("a different account");
    let view = Certified::default();
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Review
    );
    req.stated_recipient = None;
    assert!(
        fixture
            .service()
            .process(req, &view, |payment| {
                let mut other = payment.clone();
                other.amount = "6".parse().unwrap();
                sign(&other, 1)
            })
            .is_err()
    );
    assert!(matches!(
        fixture
            .service()
            .process(req, &view, |payment| sign(payment, 1))
            .unwrap(),
        Outcome::Submit(_)
    ));
}

#[test]
fn authenticated_tips_cannot_go_back_after_a_lookup_or_gain_an_earlier_receipt() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let mut view = Certified::default();
    let Outcome::Submit(bytes) = fixture
        .service()
        .process(req, &view, |payment| sign(payment, 1))
        .unwrap()
    else {
        panic!()
    };
    view.heads.minamoto += 2;
    view.heads.minamoto_hash = [19; 32];
    let wrong = request("0000000000000000000000000000000000000000000000000000000000000000");
    assert_eq!(
        fixture.service().process(wrong, &view, no_sign).unwrap(),
        Outcome::Paid
    );
    assert!(
        fixture
            .service()
            .process(req, &Certified::default(), no_sign)
            .is_err()
    );
    assert!(matches!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Submit(_)
    ));
    view.receipts.push(receipt(&bytes, true));
    assert!(fixture.service().process(req, &view, no_sign).is_err());
}

#[test]
fn payment_receipts_need_correct_issuer_and_cannot_apply_at_signed_expiry() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let Lookup::Resolved(payment) = fixture.table.lookup(hash(2)) else {
        panic!()
    };
    let mut view = Certified::default();
    view.heads.minamoto = H + 11;
    view.receipts
        .push(executed(sign(&payment, 1).unwrap(), H + 11, true));
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    let other = KeyPair::try_from_seed(vec![77; 32], Algorithm::Ed25519).unwrap();
    view.receipts[0] = executed(sign_as(&payment, 1, &other).unwrap(), H + 10, true);
    assert!(fixture.service().process(req, &view, no_sign).is_err());
}

/// Any account may attach a burn hash to any transaction. An applied one that
/// mints no network XOR paid nobody, so it neither consumes the burn, stops its
/// payment, replaces a pending envelope nor disputes a burn paid by H.
#[test]
fn applied_transactions_without_an_xor_mint_are_ignored() {
    let table = freeze();
    let Lookup::Resolved(payment) = table.lookup(hash(2)) else {
        panic!()
    };
    for (index, executable) in unrelated_executables(&payment).into_iter().enumerate() {
        let fixture = Fixture::new();
        let key = hash(2).to_hex();
        let req = request(&key);
        let mut view = Certified::default();
        let unrelated = |claim, height| {
            executed(
                stranger_transaction(claim, executable.clone()),
                height,
                true,
            )
        };
        // Before anything is signed.
        view.receipts.push(unrelated(hash(2), H + 1));
        let submitted = fixture
            .service()
            .process(req, &view, |payment| sign(payment, 1))
            .unwrap_or_else(|error| panic!("executable {index}: {error}"));
        let Outcome::Submit(bytes) = &submitted else {
            panic!("executable {index}: {submitted:?}")
        };
        // While the signed envelope is pending. An ignored transaction leaves
        // no trace in the journal, so a view without it is not a contradiction.
        view.heads.minamoto += 1;
        view.heads.minamoto_hash = [31; 32];
        view.receipts = vec![unrelated(hash(2), H + 2)];
        assert_eq!(
            fixture.service().process(req, &view, no_sign).unwrap(),
            submitted
        );
        // The real payment is still recognized beside it.
        view.heads.minamoto += 1;
        view.heads.minamoto_hash = [32; 32];
        view.receipts.push(executed(
            norito::decode_canonical(bytes).unwrap(),
            H + 3,
            true,
        ));
        assert_eq!(
            fixture.service().process(req, &view, no_sign).unwrap(),
            Outcome::Paid
        );
        // A burn paid by H stays paid.
        view.receipts = vec![unrelated(hash(0), H + 1)];
        assert_eq!(
            fixture
                .service()
                .process(request(&hash(0).to_hex()), &view, no_sign)
                .unwrap(),
            Outcome::Paid
        );
    }
}

/// A contract or trigger can mint network XOR without the envelope showing it.
/// The certified execution counts it as a payment that is not the issuer's, so
/// the claim stops: paying twice is worse.
#[test]
fn an_xor_mint_the_envelope_does_not_show_stops_the_claim() {
    let fixture = Fixture::new();
    let Lookup::Resolved(payment) = fixture.table.lookup(hash(2)) else {
        panic!()
    };
    let paid = (
        AssetId::new(
            definition(),
            AccountId::from_id_bytes(payment.recipient.id()),
        ),
        payment.amount.as_quantity().clone(),
    );
    for number in [0, 2] {
        for executable in unrelated_executables(&payment) {
            let mut minted = executed(stranger_transaction(hash(number), executable), H + 1, true);
            minted.mints.push(paid.clone());
            let view = Certified {
                receipts: vec![minted],
                ..Certified::default()
            };
            assert!(matches!(
                fixture
                    .service()
                    .process(request(&hash(number).to_hex()), &view, no_sign),
                Err(ServiceError::Evidence)
            ));
        }
    }
}

/// The reported mints and the envelope must describe one execution. Otherwise a
/// reader that loses the issuer's own payment would let the burn be paid again.
#[test]
fn executed_mints_must_agree_with_the_envelope() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let Lookup::Resolved(payment) = fixture.table.lookup(hash(2)) else {
        panic!()
    };
    let exact = executed(sign(&payment, 1).unwrap(), H + 1, true);
    let own = (exact.mints[0].0.clone(), exact.mints[0].1.clone());
    let elsewhere = AssetId::new(definition(), issuer());
    let foreign = AssetId::new(other_definition(), issuer());
    let process = |mints: Vec<_>, applied| {
        let view = Certified {
            receipts: vec![MintReceipt {
                mints,
                applied,
                ..exact.clone()
            }],
            ..Certified::default()
        };
        Fixture::new()
            .service()
            .process(request(&key), &view, no_sign)
    };
    for mints in [
        vec![],
        vec![(foreign.clone(), own.1.clone())],
        vec![(own.0.clone(), 1_u32.into())],
        vec![(elsewhere, own.1.clone())],
        vec![own.clone(), own.clone()],
    ] {
        assert!(
            matches!(process(mints.clone(), true), Err(ServiceError::Evidence)),
            "{mints:?}"
        );
    }
    // A rejected transaction executed nothing.
    assert!(matches!(
        process(vec![own.clone()], false),
        Err(ServiceError::Evidence)
    ));
    // Another asset minted beside the payment changes nothing.
    assert_eq!(
        process(vec![(foreign, 1_u32.into()), own], true).unwrap(),
        Outcome::Paid
    );
}

/// Bytes of remarks that name no recipient: not JSON, not UTF-8, none at all.
const UNREADABLE: [&[u8]; 3] = [b"not json", b"\xff\x00", b""];

#[test]
fn a_late_burn_with_an_unreadable_remark_is_reviewed_not_missing() {
    let fixture = Fixture::new();
    for bytes in UNREADABLE {
        let view = Certified {
            subsequent_burns: vec![BurnRemark {
                sora2_tx_hash: hash(4),
                burn_index: 0,
                sora2_block: CUT + 1,
                amount: 1u32.into(),
                remark: Arc::new(Remark::Unreadable(bytes.to_vec())),
            }],
            ..Certified::default()
        };
        assert_eq!(
            fixture
                .service()
                .process(request(&hash(4).to_hex()), &view, no_sign)
                .unwrap(),
            Outcome::Review
        );
        assert_eq!(view.store.lock().unwrap().writes, 0);
    }
}

/// The frozen table keeps the original bytes of an unreadable remark in a
/// review row, and refuses a recipient for it.
#[test]
fn an_unreadable_remark_can_only_be_a_review_row() {
    let anchor = freeze().anchor();
    for bytes in UNREADABLE {
        let row = |recipient| PublicationRow {
            burn: BurnRemark {
                sora2_tx_hash: hash(4),
                burn_index: 0,
                sora2_block: CUT,
                amount: 1u32.into(),
                remark: Arc::new(Remark::Unreadable(bytes.to_vec())),
            },
            recipient,
        };
        let table =
            FrozenRecipients::prepare(anchor, [row(Err("remark".to_owned()))], [], []).unwrap();
        assert_eq!(table.lookup(hash(4)), Lookup::Review);
        let found = table.rows().next().unwrap();
        assert_eq!(found.remark, &Remark::Unreadable(bytes.to_vec()));
        assert_eq!(found.review, Some("remark"));
        let paid = resolve_v2(&current_recipient()).unwrap();
        assert!(matches!(
            FrozenRecipients::prepare(anchor, [row(Ok(paid))], [], []),
            Err(ServiceError::Freeze)
        ));
    }
}

#[test]
fn unrelated_rejections_neither_consume_a_burn_nor_retire_a_pending_payment() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let Lookup::Resolved(payment) = fixture.table.lookup(hash(2)) else {
        panic!()
    };
    let other = KeyPair::try_from_seed(vec![77; 32], Algorithm::Ed25519).unwrap();
    let mut invalid = payment.clone();
    invalid.amount = "6".parse().unwrap();
    invalid.recipient = ClaimRecipient::SingleKey(*issuer().id_bytes());
    let attempted = draft(
        &invalid,
        1,
        network(),
        AccountId::new(other.public_key().clone()),
        &format!(" 0x{key} "),
    )
    .sign(other.private_key());
    let mut view = Certified::default();
    view.receipts.push(executed(attempted, H + 1, false));
    let pending = fixture
        .service()
        .process(req, &view, |actual| {
            assert_eq!(actual, payment.as_ref());
            sign(actual, 2)
        })
        .unwrap();
    assert!(matches!(pending, Outcome::Submit(_)));
    view.heads.minamoto += 1;
    view.heads.minamoto_hash = [23; 32];
    view.receipts
        .push(executed(sign(&invalid, 3).unwrap(), H + 2, false));
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        pending
    );
    // Rejected attempts stay in the audit after restart. Omitting one or
    // claiming that one applied cannot authorize submission or mark it paid.
    let omitted = view.receipts.remove(0);
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    view.receipts.insert(0, omitted);
    let rejected = view.receipts[1].clone();
    view.receipts[1] = executed(rejected.transaction.clone(), rejected.height, true);
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    view.receipts[1] = rejected;
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        pending
    );
}

#[test]
fn rejected_receipts_still_require_identity_network_authorization_and_finalized_height() {
    use iroha_data_model::transaction::signed::MultisigSignatures;

    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let Lookup::Resolved(payment) = fixture.table.lookup(hash(2)) else {
        panic!()
    };
    let valid = sign(&payment, 1).unwrap();
    let mut wrong_id = executed(valid.clone(), H + 1, false);
    wrong_id.transaction_id[0] ^= 1;
    let mut invalid_signature = valid.clone();
    invalid_signature.set_multisig_signatures(MultisigSignatures::new(vec![]));
    let foreign =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"foreign")));
    let bad_network = draft(&payment, 1, foreign, issuer(), &key).sign(keys().private_key());
    let bad_burn =
        draft(&payment, 1, network(), issuer(), &hash(3).to_hex()).sign(keys().private_key());
    let valid_receipt = executed(valid, H + 1, false);
    for receipts in [
        vec![wrong_id],
        vec![executed(bad_network, H + 1, false)],
        vec![executed(bad_burn, H + 1, false)],
        vec![executed(invalid_signature, H + 1, false)],
        vec![MintReceipt {
            height: H,
            ..valid_receipt.clone()
        }],
        vec![MintReceipt {
            height: H + 2,
            ..valid_receipt.clone()
        }],
        vec![valid_receipt.clone(), valid_receipt],
    ] {
        let view = Certified {
            receipts,
            ..Certified::default()
        };
        assert!(matches!(
            fixture.service().process(req, &view, no_sign),
            Err(ServiceError::Evidence)
        ));
    }
    assert!(fixture.service().pending().unwrap().is_empty());
}

#[test]
fn every_member_needs_admission_even_when_one_key_can_reach_quorum() {
    let second = KeyPair::try_from_seed(vec![77; 32], Algorithm::Secp256k1).unwrap();
    let policy = MultisigPolicy::new(
        1,
        [keys(), second]
            .into_iter()
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let multisig = AccountId::new_multisig(policy.clone());
    let one = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
    let both =
        CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::Secp256k1]).unwrap();
    validate_signing_account(&both, &multisig, Some(&policy)).unwrap();
    validate_signing_account(&one, &issuer(), None).unwrap();
    assert!(validate_signing_account(&one, &multisig, Some(&policy)).is_err());
    assert!(validate_signing_account(&both, &issuer(), Some(&policy)).is_err());
}

#[test]
fn mint_access_and_both_algorithms_are_rechecked_before_submission_only() {
    let fixture = Fixture::new();
    let key = hash(4).to_hex();
    let req = request(&key);
    let recipient = AccountId::new(
        KeyPair::try_from_seed(vec![55; 32], Algorithm::Secp256k1)
            .unwrap()
            .public_key()
            .clone(),
    );
    let mut view = Certified {
        subsequent_burns: vec![BurnRemark {
            sora2_tx_hash: hash(4),
            burn_index: 0,
            sora2_block: CUT + 1,
            amount: "1.000000007".parse().unwrap(),
            remark: remark(2, recipient.id_bytes().to_i105(CLAIM_CHAIN_DISCRIMINANT)),
        }],
        ..Certified::default()
    };
    let access = |algorithms| {
        Some(IssuanceAccess {
            crypto: CryptoAdmissionPolicyV1::new(algorithms).unwrap(),
            registered_multisig: None,
        })
    };
    let advance = |view: &mut Certified| {
        view.heads.minamoto += 1;
        view.heads.minamoto_hash[0] += 1;
    };
    // Denied mint permission, prohibited destination, prohibited issuer.
    for denied in [
        None,
        access(vec![Algorithm::Ed25519]),
        access(vec![Algorithm::Secp256k1]),
    ] {
        view.access = denied;
        assert!(matches!(
            fixture.service().process(req, &view, no_sign),
            Err(ServiceError::Evidence)
        ));
        assert_eq!(fixture.service().pending().unwrap(), [hash(4)]);
        advance(&mut view);
    }
    {
        let store = view.store.lock().unwrap();
        assert_eq!(store.writes, 0);
        let exact = (
            AssetId::new(definition(), recipient),
            "1.000000007".parse().unwrap(),
        );
        assert_eq!(store.access_checks, vec![exact; 3]);
    }
    let allowed = access(vec![Algorithm::Ed25519, Algorithm::Secp256k1]);
    view.access.clone_from(&allowed);
    let Outcome::Submit(signed) = fixture
        .service()
        .process(req, &view, |p| sign(p, 1))
        .unwrap()
    else {
        panic!("restoring access must preserve the claim");
    };
    advance(&mut view);
    view.access = None;
    assert!(matches!(
        fixture.service().process(req, &view, no_sign),
        Err(ServiceError::Evidence)
    ));
    assert_eq!(view.store.lock().unwrap().writes, 1);
    advance(&mut view);
    view.access = allowed;
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Submit(signed.clone())
    );
    // A later policy change cannot undo a certified payment.
    advance(&mut view);
    view.access = access(vec![Algorithm::Secp256k1]);
    view.receipts.push(executed(
        norito::decode_canonical(&signed).unwrap(),
        view.heads.minamoto,
        true,
    ));
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Paid
    );
    assert!(fixture.service().pending().unwrap().is_empty());
    assert_eq!(view.store.lock().unwrap().access_checks.len(), 6);
}

#[test]
fn ordinary_mint_issuer_requires_an_assigned_single_key_but_recipients_can_be_multisig() {
    let fixture = Fixture::new();
    let key = keys();
    let second = KeyPair::try_from_seed(vec![77; 32], Algorithm::Ed25519).unwrap();
    let policy = MultisigPolicy::new(
        1,
        [&key, &second]
            .into_iter()
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let multisig = AccountId::new_multisig(policy.clone());
    let mut unassigned = issuer().id_bytes().to_array();
    unassigned[1] = 0x06;
    let mut protocol = unassigned;
    protocol[..2].copy_from_slice(&[AccountClass::Protocol.header(), 0]);
    let path = fixture.path.join("unsupported");
    let digest = fixture.table.digest();
    for authority in [
        multisig.clone(),
        AccountId::from_id_bytes(AccountIdBytes::parse(&unassigned).unwrap()),
        AccountId::from_id_bytes(AccountIdBytes::parse(&protocol).unwrap()),
    ] {
        let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        assert!(validate_signing_account(&crypto, &authority, None).is_err());
        assert!(matches!(
            ClaimService::initialize(
                &path,
                fixture.reopen(),
                digest,
                definition(),
                authority.clone()
            ),
            Err(ServiceError::Transaction)
        ));
        assert!(!path.exists());
        assert!(matches!(
            ClaimService::open(&fixture.path, digest, definition(), authority),
            Err(ServiceError::Transaction)
        ));
    }

    let mut view = Certified {
        subsequent_burns: vec![BurnRemark {
            sora2_tx_hash: hash(4),
            burn_index: 0,
            sora2_block: CUT + 1,
            amount: 1u32.into(),
            remark: remark(2, multisig.id_bytes().to_i105(CLAIM_CHAIN_DISCRIMINANT)),
        }],
        ..Certified::default()
    };
    let other = MultisigPolicy::new(2, policy.members().to_vec()).unwrap();
    for unavailable in [None, Some(other)] {
        view.access.as_mut().unwrap().registered_multisig = unavailable;
        assert!(matches!(
            fixture
                .service()
                .process(request(&hash(4).to_hex()), &view, no_sign),
            Err(ServiceError::Evidence)
        ));
    }
    assert_eq!(view.store.lock().unwrap().writes, 0);
    view.access.as_mut().unwrap().registered_multisig = Some(policy);
    let result = fixture
        .service()
        .process(request(&hash(4).to_hex()), &view, |payment| {
            assert_eq!(&payment.recipient.id(), multisig.id_bytes());
            sign(payment, 1)
        })
        .unwrap();
    assert!(matches!(result, Outcome::Submit(_)));
}

#[test]
fn zero_amount_after_cutoff_is_reviewed_without_a_reservation() {
    let fixture = Fixture::new();
    let view = Certified {
        subsequent_burns: vec![BurnRemark {
            sora2_tx_hash: hash(4),
            burn_index: 0,
            sora2_block: CUT + 1,
            amount: 0u32.into(),
            remark: remark(2, current_recipient()),
        }],
        ..Certified::default()
    };
    assert_eq!(
        fixture
            .service()
            .process(request(&hash(4).to_hex()), &view, no_sign)
            .unwrap(),
        Outcome::Review
    );
    assert!(fixture.service().pending().unwrap().is_empty());
    assert_eq!(view.store.lock().unwrap().writes, 0);
}

#[test]
fn independent_directories_racing_to_pay_one_burn_converge_on_one_envelope() {
    let a = Fixture::new();
    let b = Fixture::new();
    let view = Certified::default();
    let key = hash(2).to_hex();
    let barrier = Barrier::new(2);
    let issue = |fixture: &Fixture, nonce| {
        fixture.service().process(request(&key), &view, |payment| {
            // Both directories observed absence before either tries to reserve.
            barrier.wait();
            sign(payment, nonce)
        })
    };
    let (left, right) = std::thread::scope(|scope| {
        let first = scope.spawn(|| issue(&a, 1));
        let second = issue(&b, 2);
        (first.join().unwrap(), second)
    });
    let winner = match (left, right) {
        (Ok(Outcome::Submit(bytes)), Err(ServiceError::Evidence))
        | (Err(ServiceError::Evidence), Ok(Outcome::Submit(bytes))) => bytes,
        _ => panic!("exactly one compare-and-set must win"),
    };
    for fixture in [&a, &b, &Fixture::new()] {
        assert_eq!(
            fixture
                .service()
                .process(request(&key), &view, no_sign)
                .unwrap(),
            Outcome::Submit(winner.clone())
        );
    }
    let store = view.store.lock().unwrap();
    assert_eq!(store.pending.len(), 1);
    assert_eq!(store.pending[&(*network().as_bytes(), hash(2))], winner);
    assert_eq!(store.writes, 5);
    assert!(store.supersessions.is_empty());
}

#[test]
fn interrupted_shared_reservation_and_failed_acknowledgement_are_recoverable() {
    let fixture = Fixture::new();
    let view = Certified::default();
    let key = hash(2).to_hex();
    let req = request(&key);
    view.store.lock().unwrap().fail_before = true;
    let mut draft = Vec::new();
    assert!(
        fixture
            .service()
            .process(req, &view, |payment| {
                let tx = sign(payment, 1)?;
                draft = norito::encode_canonical(&tx)?;
                Ok(tx)
            })
            .is_err()
    );
    assert!(view.store.lock().unwrap().pending.is_empty());
    view.store.lock().unwrap().fail_after = true;
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    assert_eq!(view.store.lock().unwrap().pending.len(), 1);
    view.store.lock().unwrap().wrong_response = true;
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Submit(draft.clone())
    );
    // A retry cannot bypass an unavailable shared authority even when the
    // previous call already confirmed the exact same bytes.
    view.store.lock().unwrap().fail_before = true;
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    assert_eq!(
        Fixture::new()
            .service()
            .process(req, &view, no_sign)
            .unwrap(),
        Outcome::Submit(draft)
    );
    view.store.lock().unwrap().pending.clear();
    assert!(fixture.service().process(req, &view, no_sign).is_err());
}

#[test]
fn shared_replacement_requires_exact_rejection_or_expiry_across_restarts() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut view = Certified::default();
    let key = hash(2).to_hex();
    let req = request(&key);
    let Outcome::Submit(original) = a.service().process(req, &view, |p| sign(p, 1)).unwrap() else {
        panic!()
    };
    view.heads.minamoto = H + 2;
    view.heads.minamoto_hash = [31; 32];
    view.receipts.push(receipt(&original, false));
    let Outcome::Submit(second) = b.service().process(req, &view, |p| sign(p, 2)).unwrap() else {
        panic!()
    };
    assert_ne!(original, second);
    assert_eq!(
        a.service().process(req, &view, no_sign).unwrap(),
        Outcome::Submit(second.clone())
    );
    view.heads.minamoto = H + 11;
    view.heads.minamoto_hash = [32; 32];
    view.store.lock().unwrap().fail_after = true;
    assert!(a.service().process(req, &view, |p| sign(p, 3)).is_err());
    let Outcome::Submit(third) = b.service().process(req, &view, no_sign).unwrap() else {
        panic!()
    };
    assert_ne!(second, third);
    assert_eq!(
        a.service().process(req, &view, no_sign).unwrap(),
        Outcome::Submit(third)
    );
    assert_eq!(
        view.store.lock().unwrap().supersessions,
        vec![Supersession::Rejected(H + 2), Supersession::Expired(H + 12)]
    );
}

#[test]
fn successor_issuer_preserves_payments_and_waits_for_the_previous_reservation() {
    let new_keys = KeyPair::from_seed(vec![0x44; 32], Algorithm::Ed25519);
    let key = hash(2).to_hex();
    let req = request(&key);
    for resolution in ["paid", "rejected", "expired"] {
        let fixture = Fixture::new();
        let mut history = Certified::default();
        let Outcome::Submit(signed) = fixture
            .service()
            .process(req, &history, |p| sign(p, 1))
            .unwrap()
        else {
            panic!("the first issuer must reserve one envelope");
        };
        history.active_issuer = AccountId::new(new_keys.public_key().clone());
        let directory = fixture.path.with_file_name("successor");
        ClaimService::initialize(
            &directory,
            fixture.reopen(),
            fixture.table.digest(),
            definition(),
            history.active_issuer.clone(),
        )
        .unwrap();
        let successor = || {
            ClaimService::open(
                &directory,
                fixture.table.digest(),
                definition(),
                AccountId::new(new_keys.public_key().clone()),
            )
            .unwrap()
        };

        // A shared envelope with a different signer is not its own authorization.
        assert!(matches!(
            successor().process(req, &history, no_sign),
            Err(ServiceError::Transaction)
        ));
        let tx: SignedTransaction = norito::decode_canonical(&signed).unwrap();
        let envelope = *tx.canonical_identities().unwrap().envelope_hash.as_ref();
        history.prior_issuer_envelopes.insert(envelope);
        assert_eq!(
            successor().process(req, &history, no_sign).unwrap(),
            Outcome::Held
        );
        assert_eq!(history.store.lock().unwrap().writes, 1);
        history.heads.minamoto_hash = [77; 32];
        history.heads.minamoto = H + 2;
        let expected = match resolution {
            "paid" => {
                history.receipts.push(receipt(&signed, true));
                history.prior_issuer_envelopes.clear();
                assert!(matches!(
                    successor().process(req, &history, no_sign),
                    Err(ServiceError::Evidence)
                ));
                history.prior_issuer_envelopes.insert(envelope);
                for _ in 0..2 {
                    assert_eq!(
                        successor().process(req, &history, no_sign).unwrap(),
                        Outcome::Paid
                    );
                }
                assert_eq!(history.store.lock().unwrap().writes, 1);
                continue;
            }
            "rejected" => {
                history.receipts.push(receipt(&signed, false));
                Supersession::Rejected(H + 2)
            }
            "expired" => {
                let expiry = tx.expires_at_height().unwrap().unwrap();
                history.heads.minamoto = expiry - 2;
                assert_eq!(
                    successor().process(req, &history, no_sign).unwrap(),
                    Outcome::Held
                );
                history.heads.minamoto += 1;
                history.heads.minamoto_hash = [78; 32];
                Supersession::Expired(expiry)
            }
            _ => unreachable!(),
        };
        // Prior authorization never grants authority to sign a new submission.
        assert!(matches!(
            successor().process(req, &history, |p| sign(p, 3)),
            Err(ServiceError::Transaction)
        ));
        let Outcome::Submit(replacement) = successor()
            .process(req, &history, |p| sign_as(p, 3, &new_keys))
            .unwrap()
        else {
            panic!("the successor must be able to replace the retired envelope");
        };
        let transaction: SignedTransaction = norito::decode_canonical(&replacement).unwrap();
        assert_eq!(transaction.authority(), &history.active_issuer);
        assert_eq!(
            successor().process(req, &history, no_sign).unwrap(),
            Outcome::Submit(replacement)
        );
        assert_eq!(history.store.lock().unwrap().supersessions, [expected]);
    }
}

#[test]
fn frozen_table_rejects_inconsistent_rows_even_with_a_matching_digest() {
    let table = freeze();
    let refuses = |edit: fn(&mut Table)| {
        let mut changed: Table = norito::decode_canonical(table.as_bytes()).unwrap();
        edit(&mut changed);
        let bytes = norito::encode_canonical(&changed).unwrap();
        assert!(matches!(
            FrozenRecipients::open(&bytes, freeze_digest(&bytes)),
            Err(ServiceError::Freeze)
        ));
    };
    refuses(|t| t.rows.swap(0, 1));
    refuses(|t| t.rows[0].review = Some("ambiguous".into()));
    refuses(|t| t.rows[3].review = None);
    refuses(|t| t.rows[2].remark = Remark::Unreadable(vec![0xff]));
    refuses(|t| t.consumed.push([9; 32]));
    refuses(|t| t.reserved.insert(0, t.consumed[0]));
    refuses(|t| t.consumed.push([3; 32]));
    refuses(|t| t.reserved.push(t.reserved[0]));
}

#[test]
fn new_and_reserved_claims_require_the_issuers_current_access() {
    let fixture = Fixture::new();
    let key = hash(2).to_hex();
    let req = request(&key);
    let mut view = Certified::default();
    let access = view.access.take();
    assert!(matches!(
        fixture.service().process(req, &view, no_sign),
        Err(ServiceError::Evidence)
    ));
    view.access = access;
    let stranger = KeyPair::try_from_seed(vec![0x55; 32], Algorithm::Ed25519).unwrap();
    assert!(matches!(
        fixture
            .service()
            .process(req, &view, |p| sign_as(p, 1, &stranger)),
        Err(ServiceError::Transaction)
    ));
    assert_eq!(view.store.lock().unwrap().writes, 0);
    let Outcome::Submit(original) = fixture
        .service()
        .process(req, &view, |p| sign(p, 1))
        .unwrap()
    else {
        panic!("an authorized issuer must be able to submit");
    };
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Submit(original.clone())
    );
    view.access = None;
    view.heads.minamoto += 1;
    view.heads.minamoto_hash[0] += 1;
    assert!(matches!(
        fixture.service().process(req, &view, no_sign),
        Err(ServiceError::Evidence)
    ));
    assert_eq!(view.store.lock().unwrap().writes, 2);
    // A certified payment persists even after the issuer loses access.
    view.heads.minamoto += 1;
    view.heads.minamoto_hash[0] += 1;
    view.receipts.push(executed(
        norito::decode_canonical(&original).unwrap(),
        view.heads.minamoto,
        true,
    ));
    assert_eq!(
        fixture.service().process(req, &view, no_sign).unwrap(),
        Outcome::Paid
    );
}
