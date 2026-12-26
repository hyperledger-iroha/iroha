use super::*;
use iroha_crypto::{Algorithm, PublicKey};

fn boundary() -> TairaEncodingBoundaryV1 {
    let block = |value| HashOf::from_untyped_unchecked(Hash::new([value]));
    TairaEncodingBoundaryV1 {
        network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
            TAIRA_NETWORK_ID_V1,
        ))),
        foundation_height: 2,
        foundation_block: block(2),
        last_archived: 3,
        archived_block: block(3),
        archived_result: [3; 32],
        current_block: block(4),
        current_result: [4; 32],
    }
}

#[test]
fn adopted_reads_require_the_original_global_chain() {
    let pins = boundary();
    let genesis = HashOf::from_untyped_unchecked(Hash::prehashed(TAIRA_NETWORK_ID_V1));
    let second = HashOf::from_untyped_unchecked(Hash::new(b"second"));
    let hashes = [
        genesis,
        pins.foundation_block,
        pins.archived_block,
        pins.current_block,
        second,
    ];
    let check = |network, chain: &str, scope| {
        require_published_cut(network, chain, scope, &hashes, &pins, second)
    };
    let global = Some(SumeragiRootScope::Global);
    check(pins.network, TAIRA_CHAIN_ID_V1, global).unwrap();
    let other = NetworkId::from_genesis_hash(pins.current_block);
    assert!(check(other, TAIRA_CHAIN_ID_V1, global).is_err());
    assert!(check(pins.network, "another-chain", global).is_err());
    assert!(check(pins.network, TAIRA_CHAIN_ID_V1, None).is_err());
    let private = SumeragiRootScope::Dataspace {
        parent_network_id: pins.network,
        dataspace_id: iroha_model_base::topology::DataSpaceId::new(7),
    };
    assert!(check(pins.network, TAIRA_CHAIN_ID_V1, Some(private)).is_err());
}

#[test]
fn only_the_first_current_cut_may_leave_the_verified_successor_outside_the_view() {
    let pins = boundary();
    let genesis = HashOf::from_untyped_unchecked(Hash::prehashed(TAIRA_NETWORK_ID_V1));
    let second = HashOf::from_untyped_unchecked(Hash::new(b"second"));
    let check = |hashes: &dyn BlockHashRead| {
        require_published_cut(
            pins.network,
            TAIRA_CHAIN_ID_V1,
            Some(SumeragiRootScope::Global),
            hashes,
            &pins,
            second,
        )
    };
    let mut hashes = vec![genesis, pins.foundation_block, pins.archived_block];
    assert!(check(&hashes).is_err());
    hashes.push(pins.current_block);
    check(&hashes).unwrap();
    hashes.push(second);
    check(&hashes).unwrap();
    hashes.push(HashOf::from_untyped_unchecked(Hash::new(b"third")));
    check(&hashes).unwrap();
    for index in [2, 3, 4] {
        let mut changed = hashes.clone();
        changed[index] = genesis;
        assert!(check(&changed).is_err());
    }
    // A missing interior slot must not get the first-snapshot exception.
    struct MissingSecond(Vec<HashOf<BlockHeader>>);
    impl BlockHashRead for MissingSecond {
        fn hash_count(&self) -> usize {
            self.0.len()
        }
        fn hash_at(&self, index: usize) -> Option<&HashOf<BlockHeader>> {
            self.0.get(index).filter(|_| index != 4)
        }
        fn hash_range(&self, start: usize, end: usize) -> crate::state::BlockHashIter<'_> {
            self.0.hash_range(start, end)
        }
    }
    assert!(check(&MissingSecond(hashes)).is_err());
}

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
