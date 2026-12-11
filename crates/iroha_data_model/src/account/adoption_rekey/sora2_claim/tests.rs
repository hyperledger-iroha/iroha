//! SORA 2 claim mapping against the re-keying vectors (section 9.3.5).

use iroha_primitives::numeric::Numeric;
use norito::json::Value;

use super::*;
use crate::account::{
    AccountController,
    adoption_rekey::{
        commitment_of_controller, retired_controller, retired_literal,
        tests::{SORA, bytes, list, nested, rekey_with_derived, text, vectors},
    },
};

/// The `test` chain's discriminant.
const TEST: u16 = 0x0171;
const HASH_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const OTHER_HEX: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const THIRD_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn request<'a>(hash: &'a str, version: ClaimRemarkVersion, recipient: &'a str) -> ClaimRequest<'a> {
    ClaimRequest {
        sora2_tx_hash: hash,
        burns_in_transaction: 1,
        version,
        recipient,
    }
}

fn committed(height: u64, applied: bool, hash: &str, entry: &Value) -> CommittedClaim {
    CommittedClaim {
        height,
        applied,
        sora2_tx_hash: hash.to_owned(),
        recipient_literal: nested(entry, "retired_i105", "sora").to_owned(),
        destination: bytes(entry, "retired_id_hex"),
        amount: Numeric::from(5_u32),
    }
}

#[test]
fn remark_versions_are_explicit() {
    assert_eq!(
        ClaimRemarkVersion::from_number(1),
        Some(ClaimRemarkVersion::V1)
    );
    assert_eq!(
        ClaimRemarkVersion::from_number(2),
        Some(ClaimRemarkVersion::V2)
    );
    for other in [0, 3, u64::MAX] {
        assert_eq!(ClaimRemarkVersion::from_number(other), None);
    }
    assert_eq!(CLAIM_REMARK_TYPE, "soraNexusXorClaim");
    assert_eq!(CLAIM_CHAIN_DISCRIMINANT, SORA);
}

/// (a) Every version 1 recipient shape maps to the ID the import gives that
/// account's State, and the version 2 remark naming that ID pays the same
/// account.
#[test]
fn version_1_recipients_map_to_the_ids_the_import_gives_their_accounts() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let table = rekey
        .account_table(
            positives.iter().map(|entry| bytes(entry, "retired_id_hex")),
            SORA,
        )
        .expect("the import maps every positive account");
    let none = ConsumedBurns::default();
    let mut shapes = BTreeMap::new();
    for entry in positives {
        let case = text(entry, "case_id");
        let literal = nested(entry, "retired_i105", "sora");
        let retired = bytes(entry, "retired_id_hex");
        let resolved = resolve_recipient(ClaimRemarkVersion::V1, literal, &rekey)
            .unwrap_or_else(|review| panic!("{case}: {review}"));
        assert_eq!(
            resolved.retired.as_deref(),
            Some(retired.as_slice()),
            "{case}"
        );
        let row = table.iter().find(|row| row.retired == retired).expect(case);
        assert_eq!(resolved.recipient.id(), row.new_id, "{case}");
        assert_eq!(
            resolved.recipient.id().to_i105(SORA),
            nested(entry, "new_i105", "sora"),
            "{case}"
        );
        match (
            &resolved.recipient,
            retired_controller(&retired).expect(case),
        ) {
            (ClaimRecipient::SingleKey(_), AccountController::Single(key)) => {
                assert_eq!(text(entry, "class"), "single", "{case}");
                *shapes
                    .entry(format!("single {:?}", key.algorithm()))
                    .or_insert(0) += 1;
            }
            (
                ClaimRecipient::Multisig {
                    policy: Some(policy),
                    ..
                },
                AccountController::Multisig(expected),
            ) => {
                assert_eq!(*policy, expected, "{case}");
                assert_eq!(text(entry, "class"), "multisig", "{case}");
                *shapes.entry("multisig".to_owned()).or_insert(0) += 1;
            }
            other => panic!("{case}: {other:?}"),
        }

        match decide_claim(
            &request(HASH_HEX, ClaimRemarkVersion::V1, literal),
            &none,
            &rekey,
        ) {
            ClaimDecision::Pay(paid) => assert_eq!(paid, resolved, "{case}"),
            other => panic!("{case}: {other:?}"),
        }
        let v2 = resolve_recipient(ClaimRemarkVersion::V2, &row.new_i105, &rekey)
            .unwrap_or_else(|review| panic!("{case}: {review}"));
        assert_eq!(v2.recipient.id(), row.new_id, "{case}");
        assert_eq!(v2.retired, None, "{case}");
    }
    // Single keys of every algorithm the vectors carry, and multisig.
    assert!(shapes.len() >= 8, "{shapes:?}");
}

/// (b) A consumed burn is refused before and after re-keying, whatever the
/// recipient literal and its layout.
#[test]
fn consumed_burns_stay_refused_across_re_keying() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let first = &positives[0];
    let multisig = positives
        .iter()
        .find(|entry| text(entry, "class") == "multisig")
        .expect("a multisig vector");
    let upper = format!("  0x{}\n", HASH_HEX.to_ascii_uppercase());
    let claims = vec![
        committed(10, true, &upper, first),
        committed(11, false, OTHER_HEX, first),
        committed(12, true, &format!("0X{THIRD_HEX}"), first),
        committed(50, true, THIRD_HEX, first),
    ];
    let consumed = ConsumedBurns::at_checkpoint(&claims, 40);
    assert_eq!(consumed.len(), 1);
    assert!(!consumed.is_empty());
    let hash = Sora2TxHash::normalize(HASH_HEX).expect("a hash");
    assert_eq!(consumed.hashes().collect::<Vec<_>>(), [hash]);
    assert_eq!(consumed.claims(&hash).len(), 1);
    assert_eq!(
        consumed.claims(&hash)[0].destination,
        bytes(first, "retired_id_hex")
    );
    // `0X` is not the executor's prefix: listed, not keyed, not dropped.
    assert_eq!(consumed.unreadable_claims().len(), 1);
    assert_eq!(consumed.unreadable_claims()[0].height, 12);

    for spelling in [
        HASH_HEX.to_owned(),
        format!("0x{HASH_HEX}"),
        HASH_HEX.to_ascii_uppercase(),
        format!("\t0x{HASH_HEX} "),
    ] {
        assert_eq!(
            claim_refusal(&spelling, &consumed),
            Some(ClaimRefusal::AlreadyClaimed),
            "{spelling}"
        );
    }
    // Unapplied claims and claims above the checkpoint consume nothing.
    assert_eq!(claim_refusal(OTHER_HEX, &consumed), None);
    assert_eq!(claim_refusal(THIRD_HEX, &consumed), None);

    let before = [
        request(
            HASH_HEX,
            ClaimRemarkVersion::V1,
            nested(first, "retired_i105", "sora"),
        ),
        request(
            HASH_HEX,
            ClaimRemarkVersion::V1,
            nested(multisig, "retired_i105", "sora"),
        ),
    ];
    for claim in &before {
        assert!(matches!(
            decide_claim(claim, &consumed, &rekey),
            ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed)
        ));
    }

    let carried = consumed.carry(&rekey).expect("every destination maps");
    assert_eq!(
        carried.claims(&hash)[0].carried_destination,
        Some(rekey.rekey(&bytes(first, "retired_id_hex")).expect("maps"))
    );
    let after = [
        request(
            HASH_HEX,
            ClaimRemarkVersion::V1,
            nested(first, "retired_i105", "sora"),
        ),
        request(
            HASH_HEX,
            ClaimRemarkVersion::V1,
            nested(multisig, "retired_i105", "sora"),
        ),
        request(
            HASH_HEX,
            ClaimRemarkVersion::V2,
            nested(first, "new_i105", "sora"),
        ),
        request(
            HASH_HEX,
            ClaimRemarkVersion::V2,
            nested(multisig, "new_i105", "sora"),
        ),
    ];
    for claim in &after {
        assert!(matches!(
            decide_claim(claim, &carried, &rekey),
            ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed)
        ));
    }

    // A claim made after H is consumed too; a second claim of one hash is
    // listed for reconciliation.
    let mut later = carried.clone();
    let other = Sora2TxHash::normalize(OTHER_HEX).expect("a hash");
    let new_claim = ConsumedClaim {
        height: 60,
        recipient_literal: nested(multisig, "new_i105", "sora").to_owned(),
        destination: Vec::new(),
        carried_destination: Some(
            rekey
                .rekey(&bytes(multisig, "retired_id_hex"))
                .expect("maps"),
        ),
        amount: Numeric::from(1_u32),
    };
    later.record(other, new_claim.clone());
    assert_eq!(
        claim_refusal(OTHER_HEX, &later),
        Some(ClaimRefusal::AlreadyClaimed)
    );
    assert!(later.claimed_more_than_once().is_empty());
    later.record(other, new_claim);
    assert_eq!(later.claimed_more_than_once(), [other]);
}

#[test]
fn carrying_lists_destinations_that_r_refuses_and_alias_claims() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let invalid = list(&root, "negative")
        .iter()
        .find(|entry| text(entry, "refusal") == "invalid_key")
        .expect("an invalid-key vector");
    let mut consumed = ConsumedBurns::default();
    consumed.record(
        Sora2TxHash::normalize(HASH_HEX).expect("a hash"),
        ConsumedClaim {
            height: 1,
            recipient_literal: "merchant@sora".to_owned(),
            destination: bytes(invalid, "input_hex"),
            carried_destination: None,
            amount: Numeric::from(1_u32),
        },
    );
    assert_eq!(
        consumed.alias_recipients(),
        [Sora2TxHash::normalize(HASH_HEX).expect("a hash")]
    );
    let refusals = consumed.carry(&rekey).expect_err("refused");
    assert!(matches!(
        refusals.as_slice(),
        [RekeyRefusal::Controller { error, .. }] if error.code_str() == "ERR_INVALID_PUBLIC_KEY"
    ));
}

#[test]
fn claim_hashes_are_read_as_the_executor_reads_them() {
    let hash =
        Sora2TxHash::normalize(&format!(" 0x{} ", HASH_HEX.to_ascii_uppercase())).expect("a hash");
    assert_eq!(hash.to_hex(), HASH_HEX);
    assert_eq!(hash.as_bytes()[..2], [0x01, 0x23]);
    let none = ConsumedBurns::default();
    for refused in [
        String::new(),
        format!("0X{HASH_HEX}"),
        HASH_HEX[1..].to_owned(),
        format!("{HASH_HEX}0"),
        format!("g{}", &HASH_HEX[1..]),
        format!("0x0x{}", &HASH_HEX[2..]),
    ] {
        assert_eq!(Sora2TxHash::normalize(&refused), None, "{refused}");
        assert_eq!(
            claim_refusal(&refused, &none),
            Some(ClaimRefusal::NotAClaimHash),
            "{refused}"
        );
    }
}

/// (c) Malformed, wrong-network and non-canonical literals go to review with
/// the spec's errors, and a version never falls back to the other parser.
#[test]
fn refused_recipients_go_to_review_with_their_errors() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let none = ConsumedBurns::default();
    for entry in list(&root, "negative") {
        let case = text(entry, "case_id");
        let literal = text(entry, "i105");
        match decide_claim(
            &request(HASH_HEX, ClaimRemarkVersion::V1, literal),
            &none,
            &rekey,
        ) {
            ClaimDecision::ReviewRecipient(RecipientReview::RetiredLiteral(error)) => {
                assert_eq!(
                    error.code_str(),
                    text(entry, "retired_decoder_error"),
                    "{case}"
                );
                assert_eq!(
                    RetiredRefusalCategory::of(&error).as_str(),
                    text(entry, "refusal"),
                    "{case}"
                );
            }
            other => panic!("{case}: {other:?}"),
        }
    }

    let entry = &list(&root, "positive")[0];
    let retired = bytes(entry, "retired_id_hex");
    let v1_other_chain = retired_literal(&retired, TEST).expect("encodes");
    assert!(matches!(
        resolve_recipient(ClaimRemarkVersion::V1, &v1_other_chain, &rekey),
        Err(RecipientReview::RetiredLiteral(error))
            if RetiredRefusalCategory::of(&error) == RetiredRefusalCategory::WrongNetwork
    ));
    let padded = format!(" {} ", nested(entry, "retired_i105", "sora"));
    for version in [ClaimRemarkVersion::V1, ClaimRemarkVersion::V2] {
        assert!(matches!(
            resolve_recipient(version, &padded, &rekey),
            Err(RecipientReview::SurroundingWhitespace)
        ));
    }

    // Each version reads only its own layout.
    for entry in list(&root, "positive") {
        let case = text(entry, "case_id");
        assert!(
            matches!(
                resolve_recipient(ClaimRemarkVersion::V1, nested(entry, "new_i105", "sora"), &rekey),
                Err(RecipientReview::RetiredLiteral(error))
                    if RetiredRefusalCategory::of(&error)
                        == RetiredRefusalCategory::CommitmentFormLiteral
            ),
            "{case}"
        );
        assert!(
            matches!(
                resolve_recipient(
                    ClaimRemarkVersion::V2,
                    nested(entry, "retired_i105", "sora"),
                    &rekey
                ),
                Err(RecipientReview::CommitmentLiteral(_))
            ),
            "{case}"
        );
        assert!(
            matches!(
                resolve_recipient(
                    ClaimRemarkVersion::V2,
                    nested(entry, "new_i105", "test"),
                    &rekey
                ),
                Err(RecipientReview::CommitmentLiteral(
                    AccountIdBytesError::UnexpectedNetworkPrefix { .. }
                ))
            ),
            "{case}"
        );
    }
    for malformed in ["", "sora", "xyz", "sora!!!"] {
        assert!(
            matches!(
                resolve_recipient(ClaimRemarkVersion::V2, malformed, &rekey),
                Err(RecipientReview::CommitmentLiteral(_))
            ),
            "{malformed}"
        );
    }

    // Version 2 refuses a single-key ID whose curve names no algorithm.
    let mut raw = [0_u8; 50];
    raw[0] = AccountClass::SingleKey.header();
    raw[1] = 0xEE;
    let unassigned = AccountIdBytes::parse(&raw).expect("the curve byte is clear");
    assert!(matches!(
        resolve_recipient(ClaimRemarkVersion::V2, &unassigned.to_i105(SORA), &rekey),
        Err(RecipientReview::UnassignedCurve(0xEE))
    ));

    // Several burns in one SORA 2 transaction go to review; the hash is read
    // first.
    let literal = nested(entry, "retired_i105", "sora");
    let mut several = request(HASH_HEX, ClaimRemarkVersion::V1, literal);
    several.burns_in_transaction = 2;
    assert!(matches!(
        decide_claim(&several, &none, &rekey),
        ClaimDecision::ReviewSeveralBurns
    ));
    assert!(matches!(
        decide_claim(
            &request("0xnot-a-hash", ClaimRemarkVersion::V1, "garbage"),
            &none,
            &rekey
        ),
        ClaimDecision::Refuse(ClaimRefusal::NotAClaimHash)
    ));
}

#[test]
fn version_2_requires_the_canonical_spelling() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let entry = &list(&root, "positive")[0];
    let canonical = nested(entry, "new_i105", "sora");
    let payload = canonical.strip_prefix("sora").expect("the sora sentinel");
    // A named chain spelled as a number is not a sentinel of section 2.4: its
    // other readings fail their checksum. The parser gives no second
    // spelling, and the canonical check in `resolve_v2` guards the rule
    // should it ever accept one. The retired parser refuses it the same way.
    let respelled = format!("n{SORA}{payload}");
    let refused = AccountIdBytes::from_i105_for_discriminant(&respelled, SORA)
        .expect_err("a named chain spelled as a number is not canonical");
    assert!(matches!(
        resolve_recipient(ClaimRemarkVersion::V2, &respelled, &rekey),
        Err(RecipientReview::CommitmentLiteral(error)) if error == refused
    ));
    let retired = nested(entry, "retired_i105", "sora");
    let retired_respelled = format!(
        "n{SORA}{}",
        retired.strip_prefix("sora").expect("the sora sentinel")
    );
    match resolve_recipient(ClaimRemarkVersion::V1, &retired_respelled, &rekey) {
        Err(RecipientReview::RetiredLiteral(error)) => {
            assert_eq!(refused, AccountIdBytesError::ChecksumMismatch);
            assert_eq!(
                RetiredRefusalCategory::of(&error),
                RetiredRefusalCategory::BadChecksum
            );
        }
        other => panic!("{other:?}"),
    }
}

/// (d) A version 1 literal naming a multisig account pays its ID with the
/// policy to register; one naming a derived account goes to review with the
/// protocol ID it maps to; a protocol-class literal is a commitment-form
/// literal, which version 1 never reads; version 2 refuses the protocol
/// class.
#[test]
fn multisig_and_protocol_recipients_follow_the_spec_rule() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let none = ConsumedBurns::default();
    for entry in list(&root, "positive")
        .iter()
        .filter(|entry| text(entry, "class") == "multisig")
    {
        let case = text(entry, "case_id");
        let literal = nested(entry, "retired_i105", "sora");
        match decide_claim(
            &request(HASH_HEX, ClaimRemarkVersion::V1, literal),
            &none,
            &rekey,
        ) {
            ClaimDecision::Pay(ResolvedRecipient {
                recipient:
                    ClaimRecipient::Multisig {
                        id,
                        policy: Some(policy),
                    },
                ..
            }) => {
                assert_eq!(id.class(), AccountClass::Multisig, "{case}");
                assert_eq!(
                    commitment_of_controller(&AccountController::Multisig(policy)),
                    Ok(id),
                    "{case}"
                );
            }
            other => panic!("{case}: {other:?}"),
        }
        assert!(matches!(
            resolve_recipient(
                ClaimRemarkVersion::V2,
                nested(entry, "new_i105", "sora"),
                &rekey
            ),
            Ok(ResolvedRecipient {
                recipient: ClaimRecipient::Multisig { policy: None, .. },
                ..
            })
        ));
    }

    for entry in list(&root, "derived") {
        let case = text(entry, "case_id");
        let expected = AccountIdBytes::parse(&bytes(entry, "new_id_hex")).expect(case);
        match decide_claim(
            &request(
                HASH_HEX,
                ClaimRemarkVersion::V1,
                nested(entry, "retired_i105", "sora"),
            ),
            &none,
            &rekey,
        ) {
            ClaimDecision::ReviewRecipient(RecipientReview::DerivedAccount {
                domain,
                protocol_id,
            }) => {
                assert_eq!(
                    domain.as_bytes(),
                    text(entry, "domain_ascii").as_bytes(),
                    "{case}"
                );
                assert_eq!(protocol_id, expected, "{case}");
            }
            other => panic!("{case}: {other:?}"),
        }
        // Without D the same literal would pay a single-key ID nobody holds.
        assert!(matches!(
            resolve_recipient(
                ClaimRemarkVersion::V1,
                nested(entry, "retired_i105", "sora"),
                &AdoptionRekey::new()
            ),
            Ok(ResolvedRecipient {
                recipient: ClaimRecipient::SingleKey(_),
                ..
            })
        ));
        let protocol_literal = expected.to_i105(SORA);
        assert!(matches!(
            resolve_recipient(ClaimRemarkVersion::V1, &protocol_literal, &rekey),
            Err(RecipientReview::RetiredLiteral(error))
                if RetiredRefusalCategory::of(&error)
                    == RetiredRefusalCategory::CommitmentFormLiteral
        ));
        assert!(matches!(
            resolve_recipient(ClaimRemarkVersion::V2, &protocol_literal, &rekey),
            Err(RecipientReview::ProtocolAccount)
        ));
    }
}

fn burn(hash: &str, block: u64, version: u64, recipient: &str) -> BurnRemark {
    BurnRemark {
        sora2_tx_hash: hash.to_owned(),
        sora2_block: block,
        amount: Numeric::from(block),
        version,
        recipient: recipient.to_owned(),
    }
}

/// A distinct 64-digit hash for burn `index`.
fn nth_hash(index: usize) -> String {
    format!("0x{index:064x}")
}

/// The unpaid version 1 recipients of every vector map, in the recipient
/// table, to the commitment of the controller their retired literal carries:
/// the section 3 function, never an `AccountId`.
#[test]
fn the_recipient_table_maps_unpaid_version_1_recipients_to_their_commitments() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let burns: Vec<BurnRemark> = positives
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            burn(
                &nth_hash(index + 1),
                1_000 + index as u64,
                1,
                nested(entry, "retired_i105", "sora"),
            )
        })
        .collect();
    let table = recipient_table(&burns, &ConsumedBurns::default(), &rekey);
    assert_eq!(table.len(), positives.len());
    for (entry, row) in positives.iter().zip(&table) {
        let case = text(entry, "case_id");
        assert!(!row.consumed, "{case}");
        let paid = row.payable().unwrap_or_else(|| panic!("{case}: {row:?}"));
        let retired = bytes(entry, "retired_id_hex");
        assert_eq!(paid.retired.as_deref(), Some(retired.as_slice()), "{case}");
        let controller = retired_controller(&retired).expect(case);
        assert_eq!(
            commitment_of_controller(&controller),
            Ok(paid.recipient.id()),
            "{case}"
        );
        assert_eq!(
            hex::encode(paid.recipient.id().as_bytes()),
            text(entry, "new_id_hex"),
            "{case}"
        );
    }
    // The order is the table's own, not the input's.
    let mut reversed = burns.clone();
    reversed.reverse();
    let again = recipient_table(&reversed, &ConsumedBurns::default(), &rekey);
    let ids = |rows: &[RecipientTableEntry]| -> Vec<(u64, Option<AccountIdBytes>)> {
        rows.iter()
            .map(|row| {
                (
                    row.burn.sora2_block,
                    row.payable().map(|paid| paid.recipient.id()),
                )
            })
            .collect()
    };
    assert_eq!(ids(&again), ids(&table));
}

/// A consumed burn is marked consumed and never payable, before and after
/// re-keying, under any spelling of its hash and whatever recipient its
/// remark or a later claim names.
#[test]
fn the_recipient_table_never_pays_a_consumed_burn() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let first = &positives[0];
    let other = &positives[3];
    let consumed = ConsumedBurns::at_checkpoint(
        &[committed(
            7,
            true,
            &format!("0x{}", HASH_HEX.to_ascii_uppercase()),
            first,
        )],
        10,
    );
    let carried = consumed.carry(&rekey).expect("maps");
    let burns = [
        burn(HASH_HEX, 5, 1, nested(first, "retired_i105", "sora")),
        burn(OTHER_HEX, 6, 1, nested(other, "retired_i105", "sora")),
    ];
    for set in [&consumed, &carried] {
        let table = recipient_table(&burns, set, &rekey);
        let spent = table
            .iter()
            .find(|row| row.burn.sora2_tx_hash == HASH_HEX)
            .expect("the consumed burn is listed");
        assert!(spent.consumed);
        assert!(spent.payable().is_none());
        // Its resolution still shows the account it maps to.
        assert_eq!(
            spent
                .resolution
                .as_ref()
                .map(|paid| paid.recipient.id())
                .ok(),
            Some(rekey.rekey(&bytes(first, "retired_id_hex")).expect("maps"))
        );
        let open = table
            .iter()
            .find(|row| row.burn.sora2_tx_hash == OTHER_HEX)
            .expect("the open burn is listed");
        assert!(!open.consumed);
        assert!(open.payable().is_some());

        for recipient in [
            (
                ClaimRemarkVersion::V1,
                nested(first, "retired_i105", "sora"),
            ),
            (
                ClaimRemarkVersion::V1,
                nested(other, "retired_i105", "sora"),
            ),
            (ClaimRemarkVersion::V2, nested(first, "new_i105", "sora")),
            (ClaimRemarkVersion::V2, nested(other, "new_i105", "sora")),
        ] {
            for spelling in [HASH_HEX.to_owned(), format!(" 0x{HASH_HEX}")] {
                assert!(matches!(
                    decide_claim(&request(&spelling, recipient.0, recipient.1), set, &rekey),
                    ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed)
                ));
            }
        }
    }
}

#[test]
fn the_recipient_table_lists_what_it_cannot_pay() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positive = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let derived = nested(&list(&root, "derived")[0], "retired_i105", "sora");
    let burns = [
        burn(&nth_hash(1), 1, 1, positive),
        burn(&nth_hash(1), 1, 1, positive),
        burn(&nth_hash(2), 2, 3, positive),
        burn(&format!("0X{}", &nth_hash(3)[2..]), 3, 1, positive),
        burn(&nth_hash(4), 4, 1, derived),
        burn(&nth_hash(5), 5, 1, "garbage"),
        burn(&nth_hash(6), 6, 2, positive),
    ];
    let table = recipient_table(&burns, &ConsumedBurns::default(), &rekey);
    assert_eq!(table.len(), burns.len());
    let reason = |block: u64| -> Vec<String> {
        table
            .iter()
            .filter(|row| row.burn.sora2_block == block)
            .map(|row| match &row.resolution {
                Ok(_) => "pay".to_owned(),
                Err(TableReview::SeveralBurns(count)) => format!("several {count}"),
                Err(TableReview::UnknownVersion(version)) => format!("version {version}"),
                Err(TableReview::NotAClaimHash) => "hash".to_owned(),
                Err(TableReview::Recipient(RecipientReview::DerivedAccount { .. })) => {
                    "derived".to_owned()
                }
                Err(TableReview::Recipient(RecipientReview::RetiredLiteral(_))) => {
                    "retired literal".to_owned()
                }
                Err(TableReview::Recipient(RecipientReview::CommitmentLiteral(_))) => {
                    "commitment literal".to_owned()
                }
                Err(other) => format!("{other}"),
            })
            .collect()
    };
    assert_eq!(reason(1), ["several 2", "several 2"]);
    assert_eq!(reason(2), ["version 3"]);
    assert_eq!(reason(3), ["hash"]);
    assert_eq!(reason(4), ["derived"]);
    assert_eq!(reason(5), ["retired literal"]);
    // A version 2 remark is read with the commitment parser only.
    assert_eq!(reason(6), ["commitment literal"]);
    assert!(table.iter().all(|row| row.payable().is_none()));
    assert!(table[0].sora2_tx_hash.is_some());
    assert!(
        table
            .iter()
            .find(|row| row.burn.sora2_block == 3)
            .expect("listed")
            .sora2_tx_hash
            .is_none()
    );
}
