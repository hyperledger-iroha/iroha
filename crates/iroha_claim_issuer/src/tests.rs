//! Claim publication, signature binding, finality checks and crash recovery.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    asset::{AssetDefinitionId, AssetId},
    isi::mint_burn::Mint,
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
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

fn hash(number: u8) -> Sora2TxHash {
    Sora2TxHash::from_bytes([number; 32])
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
                version: 2,
                recipient: literal.into(),
            },
        }
    });
    FrozenRecipients::prepare(anchor, rows, [hash(0)], [hash(1)]).unwrap()
}

struct Fixture {
    path: PathBuf,
    table: FrozenRecipients,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "iroha-claim-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let table = freeze();
        let fixture = Self { path, table };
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
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

#[derive(Clone)]
struct Certified {
    heads: FinalizedHeads,
    subsequent_burns: Vec<BurnRemark>,
    receipts: Vec<MintReceipt>,
    reservation: Reservation,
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
        }
    }
}

impl CertifiedHistory for Certified {
    fn verify_extension(
        &self,
        anchor: FreezeAnchor,
        _: FinalizedHeads,
        _: Sora2TxHash,
    ) -> Result<HistoryView, ServiceError> {
        assert_eq!(anchor.network, *network().as_bytes());
        Ok(HistoryView {
            heads: self.heads,
            subsequent_burns: self.subsequent_burns.clone(),
            receipts: self.receipts.clone(),
            reservation: self.reservation,
        })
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
    let destination = AssetId::new(
        definition(),
        AccountId::from_id_bytes(payment.recipient.id()),
    );
    let mut builder = TransactionBuilder::new(
        network(),
        AccountId::new(signer.public_key().clone()),
        FeePaymentIntent::authority(vec![], None),
    )
    .with_instructions([Mint::asset_quantity(
        payment.amount.as_quantity().clone(),
        destination,
    )]);
    builder.set_nonce(nonce.try_into().unwrap());
    let metadata = norito::json::from_value(norito::json!({
        "expires_at_height": (H + 10 + u64::from(nonce)),
        "sora_v2_claim_tx_hash": (payment.hash.to_hex()),
        "sora_nexus_claim_recipient": (payment.recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT))
    }))
    .unwrap();
    Ok(builder.with_metadata(metadata).sign(signer.private_key()))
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
    MintReceipt {
        height: H + 2,
        transaction: norito::decode_canonical(bytes).unwrap(),
        applied,
    }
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
    let key = hash(4).to_hex();
    let recipient = current_recipient();
    view.subsequent_burns.push(BurnRemark {
        sora2_tx_hash: hash(4),
        burn_index: 0,
        sora2_block: CUT + 1,
        amount: 1u32.into(),
        version: 1,
        recipient: recipient.clone().into(),
    });
    assert_eq!(
        service.process(request(&key), &view, no_sign).unwrap(),
        Outcome::Review
    );
    view.subsequent_burns[0].version = 2;
    view.subsequent_burns[0].recipient = format!(" {recipient}").into();
    assert_eq!(
        service.process(request(&key), &view, no_sign).unwrap(),
        Outcome::Review
    );
    view.subsequent_burns[0].recipient = recipient.into();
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
    view.reservation = Reservation::Released([9; 32]);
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
    // A crash before rename cannot expose a partially staged transaction.
    fs::write(fixture.path.join("journal.next"), b"interrupted").unwrap();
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
    view.receipts[1].transaction = sign(&changed, 3).unwrap();
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    view.receipts[1] = applied.clone();
    view.receipts.push(MintReceipt {
        transaction: sign(&payment, 4).unwrap(),
        ..applied
    });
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
    let issue = || {
        service
            .process(request(&key), &Certified::default(), |payment| {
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
        reservation: Reservation::Held,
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
    view.reservation = Reservation::Released([11; 32]);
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
    view.receipts.push(MintReceipt {
        height: H + 11,
        transaction: sign(&payment, 1).unwrap(),
        applied: true,
    });
    assert!(fixture.service().process(req, &view, no_sign).is_err());
    let other = KeyPair::try_from_seed(vec![77; 32], Algorithm::Ed25519).unwrap();
    view.receipts[0].height = H + 10;
    view.receipts[0].transaction = sign_as(&payment, 1, &other).unwrap();
    assert!(fixture.service().process(req, &view, no_sign).is_err());
}
