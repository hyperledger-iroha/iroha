use super::*;
use iroha_crypto::{Algorithm, PublicKey};

fn payer() -> AccountController {
    let point =
        hex::decode("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a").unwrap();
    AccountController::single(PublicKey::from_bytes(Algorithm::Ed25519, &point).unwrap())
}

fn load() -> (Key, Issuance) {
    let scheme = [1; 32];
    let wallet = [2; 32];
    let asset = [3; 32];
    let request_id = [4; 32];
    let controller = payer();
    let frame = norito::encode_canonical(&SignedAccountTranscript(controller.clone())).unwrap();
    let payer_account_digest =
        kagemusha_wallet_digest_v1(KagemushaWalletDigestRoleV1::Account, &frame);
    let command = LoadCommand {
        scheme,
        wallet,
        asset,
        ordinal: 0,
        request_id,
        amount: 9,
        charge: None,
    };
    let body = KagemushaWalletLoadReceiptV1 {
        version: 1,
        scheme_id: scheme,
        wallet_id: wallet,
        asset_digest: asset,
        request_id,
        ordinal: 0,
        amount: 9,
        online_charge: 0,
        charge_quote: [0; 32],
        transaction_hash: [5; 32],
        block_height: 2,
        payer_account_digest,
    };
    let row = Issuance {
        command,
        payer: controller.account_id().unwrap(),
        body,
    };
    (storage::issuance_key(scheme, wallet, request_id), row)
}

#[test]
fn standalone_opening_has_no_admission_and_cannot_reclassify_native_receipts() {
    let (id, mut row) = load();
    let (evidence_key, evidence) =
        stage_adopted_load([1; 32], 2, b"row", &id, &row, payer(), None).unwrap();
    assert_eq!(evidence_key, key(&id));
    assert!(validate_row(&evidence_key, &evidence).is_err());
    assert!(validate_row(&id, &storage::encode(&row).unwrap()).is_err());
    assert!(validate_pair(&id, &row, &evidence, &|_| None).is_err());
    row.body.payer_account_digest = kagemusha_wallet_account_digest_v1(&row.payer).unwrap();
    validate_row(&id, &storage::encode(&row).unwrap()).unwrap();
    assert!(stage_adopted_load([1; 32], 2, b"row", &id, &row, payer(), None).is_err());
}

#[test]
fn opening_requires_exact_scope_source_and_both_account_commitments() {
    let (id, row) = load();
    let (_, bytes) = stage_adopted_load([1; 32], 2, b"row", &id, &row, payer(), None).unwrap();
    let proof: Opening = storage::decode(&bytes, bytes.len()).unwrap();
    proof.check(&id, &row).unwrap();
    assert!(proof.check(&key(&id), &row).is_err());
    assert!(stage_adopted_load([0; 32], 2, b"row", &id, &row, payer(), None).is_err());
    assert!(stage_adopted_load([1; 32], 1, b"row", &id, &row, payer(), None).is_err());
    assert!(stage_adopted_load([1; 32], 2, b"", &id, &row, payer(), None).is_err());
    assert!(stage_adopted_load([1; 32], 2, b"row", &id, &row, payer(), Some(payer())).is_err());
    let mut changed = row.clone();
    changed.body.amount += 1;
    assert!(proof.check(&id, &changed).is_err());
    let mut changed = row.clone();
    changed.body.payer_account_digest[0] ^= 1;
    assert!(proof.check(&id, &changed).is_err());
    let mut changed = row;
    let point =
        hex::decode("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c").unwrap();
    changed.payer = AccountId::new(PublicKey::from_bytes(Algorithm::Ed25519, &point).unwrap());
    assert!(proof.check(&id, &changed).is_err());
}
