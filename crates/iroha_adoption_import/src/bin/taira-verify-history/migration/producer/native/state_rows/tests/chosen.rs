//! What a caller of the original network chose never stops the conversion, and an account that a
//! rule forgot always does.
use super::*;
use iroha_crypto::numeric::XorQuantity;
use iroha_data_model::{
    asset::{
        RetailMonetaryPurposeV1,
        retail_daily_limit::{RetailDailyUsageKeyV1, RetailIdentityCommitmentV1},
    },
    isi::retail_daily_limit::RetailMonetaryMovementV1,
    sorafs::{
        capacity::ProviderId,
        pin_registry::StorageClass,
        provider_admission::history::AdmissionHistoryRecordV1,
        reserve::{
            ReserveAppealRecordV1, ReserveAppealStatusV1, ReserveDuration, ReserveLifecycleStage,
            ReserveMovementKindV1, ReserveMovementRecordV1, ReserveMovementStatusV1,
            ReserveProviderAccountV1, ReserveTier,
        },
    },
};
use iroha_primitives::numeric::Quantity;

/// The three digests of each of the four forms of an account. Anybody can compute them.
fn digests(old: &AccountController) -> Vec<[u8; 32]> {
    let forms = [
        old.encode(),
        predecessor_id_bytes(old).unwrap(),
        text(old).into_bytes(),
        norito::encode_canonical(&Embedded(old.clone())).unwrap(),
    ];
    let digests = forms.iter().flat_map(|form| {
        [
            <[u8; 32]>::from(Hash::new(form)),
            sha256(form),
            blake3_256(form),
        ]
    });
    digests.collect()
}

fn xor(micro: u128) -> Vec<u8> {
    XorQuantity::try_from_micro(micro).unwrap().encode()
}

/// A movement of a reserve that `account` asked for and `judge` decided.
fn movement(account: &[u8], judge: &[u8], id: [u8; 32], words: &str) -> Vec<u8> {
    members::<ReserveMovementRecordV1>(&[
        id.to_vec(),
        ProviderId::new(id).encode(),
        ReserveMovementKindV1::TopUp.encode(),
        xor(3),
        account.to_vec(),
        1_u64.encode(),
        [5_u8; 32].to_vec(),
        ReserveMovementStatusV1::Approved.encode(),
        1_u64.encode(),
        some(judge.to_vec()),
        some(2_u64.encode()),
        some(words.to_owned().encode()),
    ])
}

/// One original row of each kind of this file in which a caller chooses something. `id` stands in
/// every place of 32 bytes, and `words` in every place of any length. `asset_state` has the rows
/// of the assets.
fn rows(account: &AccountController, id: [u8; 32], words: &str) -> Vec<(StatePath, Vec<u8>)> {
    let own = account.encode();
    let digits = hex::encode(id);
    let provider = ProviderId::new(id);
    let claim = OldClaim {
        marker_version: 1,
        authority: account.clone(),
        semantic_hash: id,
        first_transaction_hash: HashOf::from_untyped_unchecked(Hash::new(b"tx")),
    };
    let reserve = members::<ReserveProviderAccountV1>(&[
        sorafs::join(&[
            provider.encode(),
            own.clone(),
            ReserveTier::TierA.encode(),
            StorageClass::Hot.encode(),
            ReserveDuration::Monthly.encode(),
            4_u64.encode(),
        ]),
        [5_u8; 32].to_vec(),
        1_u64.encode(),
        xor(0),
        xor(0),
        xor(0),
        xor(0),
        ReserveLifecycleStage::Active.encode(),
        0_u16.encode(),
        0_u32.encode(),
        0_u32.encode(),
        1_u64.encode(),
        1_u64.encode(),
        1_u64.encode(),
    ]);
    let event = OldEvent {
        sequence: 3,
        target_block_height: 40,
        event_index: 1,
        event: OldLedgerEvent {
            kind: SorafsReserveLedgerEventKind::MovementApproved,
            provider_id: Some(provider),
            operation_id: Some(id),
            policy_digest: [5; 32],
            provider_revision: 1,
            resulting_lifecycle_stage: None,
            authority: account.clone(),
            occurred_at_unix_ms: 77,
        },
    };
    let appeal = members::<ReserveAppealRecordV1>(&[
        id.to_vec(),
        provider.encode(),
        own.clone(),
        ReserveLifecycleStage::Active.encode(),
        words.to_owned().encode(),
        some(id.encode()),
        3_u64.encode(),
        ReserveAppealStatusV1::Pending.encode(),
        10_u64.encode(),
        some(own.clone()),
        some(11_u64.encode()),
        some(words.to_owned().encode()),
    ]);
    // The council signed bytes that a provider wrote. The account can be there in every form.
    let signed = [
        id.to_vec(),
        words.as_bytes().to_vec(),
        own.clone(),
        predecessor_id_bytes(account).unwrap(),
    ];
    let admission = members::<AdmissionHistoryRecordV1>(&[
        [2_u8; 32].to_vec(),
        none(),
        1_u64.encode(),
        none(),
        5_u64.encode(),
        6_u64.encode(),
        some(own.clone()),
        false.encode(),
        signed.concat().encode(),
    ]);
    let order = members::<RetailMonetaryMovementV1>(&[
        balance(0).0.encode(),
        RetailMonetaryPurposeV1::MintToReserve.encode(),
        none(),
        Quantity::from(100_u32).encode(),
        id.to_vec(),
    ]);
    let spent = norito::encode_canonical(&(
        RetailDailyUsageKeyV1 {
            asset_definition_id: balance(0).0,
            physical_dataspace: iroha_model_base::topology::DataSpaceId::new(7),
            identity: RetailIdentityCommitmentV1 { digest: id },
            utc_day_start_ms: 0,
        },
        Quantity::from(9_u32),
    ))
    .unwrap();
    let rows = [
        (claim_path(&own, &id), claim.encode()),
        (format!("sorafs_reserve_provider_v1_{digits}"), reserve),
        (
            format!("sorafs_reserve_movement_v1_{digits}"),
            movement(&own, &own, id, words),
        ),
        (
            "sorafs_reserve_event_v1_0000000000000003".to_owned(),
            norito::encode_canonical(&event).unwrap(),
        ),
        (format!("sorafs_reserve_appeal_v1_{digits}"), appeal),
        (
            format!("sorafs/provider_admission/{digits}/head"),
            admission.clone(),
        ),
        (
            format!("sorafs/provider_admission/{digits}/history/1"),
            admission,
        ),
        (
            format!("retail_day_monetary_operation_v1/aa/{digits}"),
            order,
        ),
        (format!("retail_day_usage_v1/aa/7/{digits}/0"), spent),
        (
            format!("sorafs_pin_accounting_v1/lineage/{digits}"),
            vec![1],
        ),
        (
            format!("sorafs_pin_accounting_v1/expiry/{:016x}/{digits}", 9),
            vec![],
        ),
        (
            format!("sorafs_pin_accounting_v1/status/retired/{digits}"),
            vec![],
        ),
    ];
    rows.map(|(at, raw)| (path(&at), raw)).into()
}

fn inside(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|at| at == part)
}

/// Every digest in every place of 32 bytes, and a whole address in every text.
#[test]
fn a_digest_or_an_address_that_a_caller_chose_stops_nothing() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (account, other) = (who(1), who(2));
    let addresses = table(&[&account, &other]);
    let traces = start(&addresses).traces().unwrap();
    let words = format!("for {}, as agreed", text(&other));
    for id in digests(&other) {
        for (at, raw) in rows(&account, id, &words) {
            let (key, value) = start(&addresses).row(at.clone(), raw).unwrap();
            assert!(!traces.holds(&key, Some(&value)), "{at}");
            // Not even with the digests: every place that he chose is in the list.
            assert!(!traces.mentions(&key, Some(&value)), "{at}");
            // His value goes on as it is.
            let there = key.as_ref().contains(&hex::encode(id)) || inside(&value, &id);
            assert!(there, "{at}");
            let texts = ["movement_v1_", "appeal_v1_", "provider_admission/"];
            if texts.iter().any(|kind| at.as_ref().contains(kind)) {
                assert!(inside(&value, words.as_bytes()), "{at}");
            }
        }
    }
}

/// The places of the list are the fields that a caller chooses, and nothing beside them: the rest
/// of a row does not depend on his choice, and it still names the account.
#[test]
fn the_rest_of_a_row_is_all_that_the_caller_did_not_choose() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (account, other) = (who(1), who(2));
    let row = |account: &AccountController, id: u8, words: &str| rows(account, [id; 32], words);
    let (one, two) = (row(&account, 7, "one"), row(&account, 8, "two"));
    let moved = row(&other, 7, "one");
    for (((at, one), (second, two)), (_, moved)) in one.iter().zip(&two).zip(&moved) {
        // A frame checksum covers even the chosen fields. Check it against the original
        // bytes, then compare all other header bytes and all unmasked payload bytes.
        let rest = |path: &StatePath, raw: &[u8]| {
            let (place, value) = chosen::rest(path, Some(raw));
            let mut bytes = value.unwrap().into_owned();
            if raw.starts_with(b"NRT0") {
                use norito::core::{Header, hardware_crc64};
                norito::core::from_bytes_view(raw).unwrap();
                let header = Header::read(raw).unwrap();
                let payload = &raw[raw.len() - usize::try_from(header.length).unwrap()..];
                assert_eq!(header.checksum, hardware_crc64(payload));
                // The checksum immediately precedes the final flags byte.
                let flags = Header::SIZE - 1;
                let checksum = &mut bytes[flags - size_of::<u64>()..flags];
                assert_eq!(checksum, header.checksum.to_le_bytes());
                checksum.fill(0);
            }
            (place.into_owned(), bytes)
        };
        let (place, value) = rest(at, one);
        let (next, same) = rest(second, two);
        assert_eq!(value, same, "{at}");
        // The path of a claim is a digest over the account and the choice.
        if !at.as_ref().starts_with(CLAIM) {
            assert_eq!(place, next, "{at}");
        }
        let named = inside(&value, &account.encode());
        let (_, moved) = rest(at, moved);
        assert_eq!(named, value != moved, "{at}");
        let kinds = [CLAIM, "sorafs_reserve_", "sorafs/provider_admission/"];
        let expected = kinds.iter().any(|kind| at.as_ref().starts_with(kind));
        assert_eq!(named, expected, "{at}");
    }
}

/// The original rows, as if no rule had touched them, and one with a single account left.
#[test]
fn an_account_that_a_rule_forgot_still_stops_the_conversion() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (account, judge) = (who(1), who(2));
    let addresses = table(&[&account, &judge]);
    let traces = start(&addresses).traces().unwrap();
    let id = digests(&account)[0];
    let mut stopped = 0;
    for (at, raw) in rows(&account, id, "words") {
        let forgotten = inside(&chosen::rest(&at, Some(&raw)).1.unwrap(), &account.encode());
        assert_eq!(traces.holds(&at, Some(&raw)), forgotten, "{at}");
        stopped += usize::from(forgotten);
    }
    assert_eq!(stopped, 7);
    let at = path(&format!("sorafs_reserve_movement_v1_{}", hex::encode(id)));
    let [new, second] = [&account, &judge].map(|old| old.account_id().unwrap().encode());
    let look = |by: &[u8], decided: &[u8]| {
        let raw = movement(by, decided, id, "words");
        traces.holds(&at, Some(&raw))
    };
    assert!(!look(&new, &second));
    assert!(look(&account.encode(), &second));
    assert!(look(&new, &judge.encode()));
    // A name whose owner moved, and the address of its controller did not.
    let old = name(&account, &judge);
    let key = record_storage_key(&old.selector);
    let (_, raw) = start(&addresses).row(key.clone(), old.encode()).unwrap();
    assert!(!traces.holds(&key, Some(&raw)));
    let address = predecessor_id_bytes(&judge).unwrap();
    assert!(traces.holds(&key, Some(&[raw, address].concat())));
    // Nobody decided about this kind, so a digest counts there as well.
    let unknown = path(&format!("future/{}", hex::encode(id)));
    assert!(traces.holds(&unknown, None) && traces.holds(&path("future/row"), Some(&id)));
    // The same in the storage of a contract: its row goes on byte for byte.
    assert!(traces.holds(&path("sc/aa/Note"), Some(&id)));
}
