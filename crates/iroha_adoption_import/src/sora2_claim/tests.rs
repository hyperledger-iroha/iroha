//! SORA 2 claim mapping against the re-keying vectors (section 9.3.5).

use iroha_claim_issuer::CLAIM_REMARK_TYPE;
use iroha_data_model::account::{
    AccountController,
    commitment::{AccountClass, AccountIdBytesError},
};
use iroha_primitives::numeric::Numeric;
use norito::json::Value;

use super::*;
use crate::{
    DerivedRow, PredecessorDerivation, commitment_of_controller, retired_controller,
    retired_literal,
    tests::{SORA, bytes, domain_of, fields_of, list, nested, rekey_with_derived, text, vectors},
};

/// The `test` chain's discriminant.
const TEST: u16 = 0x0171;
const HASH_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const OTHER_HEX: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const THIRD_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
/// The checkpoint `H` the tests decide claims at.
const CHECKPOINT: u64 = 1_000;

/// A request for `hash` with no stated recipient, against `burns` verified
/// burns of that transaction, each a remark of `version` naming `recipient` at
/// the reservation start block.
#[derive(Clone, Copy, Debug)]
struct OneHash<'a> {
    hash: &'a str,
    version: ClaimRemarkVersion,
    recipient: &'a str,
    burns: usize,
}

fn request<'a>(hash: &'a str, version: ClaimRemarkVersion, recipient: &'a str) -> OneHash<'a> {
    OneHash {
        hash,
        version,
        recipient,
        burns: 1,
    }
}

fn version_number(version: ClaimRemarkVersion) -> u64 {
    match version {
        ClaimRemarkVersion::V1 => 1,
        ClaimRemarkVersion::V2 => 2,
    }
}

/// [`decide_claims`] on one [`OneHash`] request, against `consumed` alone and
/// `rekey` with the evidence for its `D`. A hash the executor does not read
/// has no burns: SORA 2's history spells every hash one way.
fn decide_one<'a>(
    one: &OneHash<'a>,
    consumed: &ConsumedBurns,
    rekey: &AdoptionRekey,
) -> ClaimDecision<'a> {
    let burns: Vec<BurnRemark> = if Sora2TxHash::normalize(one.hash).is_some() {
        (0..one.burns)
            .map(|index| {
                numbered(
                    burn(
                        one.hash,
                        RESERVATION_START_BLOCK,
                        version_number(one.version),
                        one.recipient,
                    ),
                    index,
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let request = ClaimRequest {
        sora2_tx_hash: one.hash,
        stated_recipient: None,
    };
    let mut decisions = decide_claims(
        &[request],
        &verified(&burns),
        &only(consumed),
        &attested_at(rekey, consumed.checkpoint),
    );
    assert_eq!(decisions.len(), 1);
    decisions.remove(0)
}

/// The payment exclusions of `consumed` alone: no claim after the checkpoint
/// and an empty store.
fn only(consumed: &ConsumedBurns) -> PaymentExclusions {
    PaymentExclusions::new(consumed.clone(), &[], &[])
}

/// `rekey` with the evidence for its `D` at [`CHECKPOINT`].
fn attested(rekey: &AdoptionRekey) -> ClaimRekey<'_> {
    attested_at(rekey, CHECKPOINT)
}

fn attested_at(rekey: &AdoptionRekey, height: u64) -> ClaimRekey<'_> {
    ClaimRekey::attested(rekey, &DerivedInventory::of(rekey, height), height)
        .expect("the evidence is the table's own")
}

/// The network XOR definition the tests pin.
fn xor() -> AssetDefinitionId {
    asset(1)
}

/// An asset definition any account could have registered, or XOR for 1.
fn asset(last: u8) -> AssetDefinitionId {
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = last;
    AssetDefinitionId::from_uuid_bytes(uuid).expect("a version 4 UUID")
}

/// The approved claim signer. An authority is evidence and is never decoded.
fn claim_signer() -> Vec<u8> {
    [&[0x02_u8, 0x00, 0x01, 0x20][..], &[0x33; 32]].concat()
}

/// The consumed set of `claims` at `checkpoint` with [`xor`] pinned.
fn consumed_at(claims: &[CommittedClaim], checkpoint: u64) -> ConsumedBurns {
    ConsumedBurns::at_checkpoint(claims, checkpoint, &xor())
}

/// [`VerifiedBurns::new`] on records that form a history.
fn verified(burns: &[BurnRemark]) -> VerifiedBurns {
    VerifiedBurns::new(burns).expect("a history")
}

/// The recipient table of `burns` against `consumed` alone and `rekey` with
/// the evidence for its `D`.
fn table_of(
    burns: &[BurnRemark],
    consumed: &ConsumedBurns,
    rekey: &AdoptionRekey,
) -> Vec<RecipientTableEntry> {
    recipient_table(
        &verified(burns),
        &only(consumed),
        &attested_at(rekey, consumed.checkpoint),
    )
}

fn committed(height: u64, applied: bool, hash: &str, entry: &Value) -> CommittedClaim {
    CommittedClaim {
        height,
        applied,
        sora2_tx_hash: hash.to_owned(),
        recipient_literal: nested(entry, "retired_i105", "sora").to_owned(),
        authority: claim_signer(),
        definition: xor(),
        destination: bytes(entry, "retired_id_hex"),
        amount: Numeric::from(5_u32),
    }
}

/// The post-adoption mint uses the new layout for both metadata and destination.
fn adopted_claim(height: u64, applied: bool, hash: &str, entry: &Value) -> CommittedClaim {
    CommittedClaim {
        recipient_literal: nested(entry, "new_i105", "sora").to_owned(),
        destination: bytes(entry, "new_id_hex"),
        ..committed(height, applied, hash, entry)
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
    let none = consumed_at(&[], CHECKPOINT);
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
        let row = table
            .rows()
            .iter()
            .find(|row| row.retired == retired)
            .expect(case);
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

        match decide_one(
            &request(HASH_HEX, ClaimRemarkVersion::V1, literal),
            &none,
            &rekey,
        ) {
            ClaimDecision::Pay(paid) => {
                assert_eq!(paid.recipient, resolved, "{case}");
                assert_eq!(paid.sora2_block, RESERVATION_START_BLOCK, "{case}");
                assert_eq!(
                    paid.sora2_tx_hash,
                    Sora2TxHash::normalize(HASH_HEX).expect("a hash"),
                    "{case}"
                );
            }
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
        adopted_claim(50, true, THIRD_HEX, first),
    ];
    let consumed = consumed_at(&claims, 40);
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
            claim_refusal(&spelling, &only(&consumed)),
            Some(ClaimRefusal::AlreadyClaimed),
            "{spelling}"
        );
    }
    // Unapplied claims and claims above the checkpoint consume nothing.
    for other in [OTHER_HEX, THIRD_HEX] {
        assert!(!consumed.contains(&Sora2TxHash::from_hex(other).expect("a hash")));
        // The unreadable applied mint at height 12 holds both until reconciled.
        assert_eq!(
            claim_refusal(other, &only(&consumed)),
            Some(ClaimRefusal::Held(PaymentHold::UnresolvedAppliedClaim))
        );
    }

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
            decide_one(claim, &consumed, &rekey),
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
            decide_one(claim, &carried, &rekey),
            ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed)
        ));
    }

    // A later payment holds the hash without rewriting the checkpoint.
    let later = PaymentExclusions::new(
        carried.clone(),
        &[adopted_claim(60, true, OTHER_HEX, multisig)],
        &[],
    );
    assert_eq!(
        claim_refusal(OTHER_HEX, &later),
        Some(ClaimRefusal::Held(PaymentHold::ClaimedAfterCheckpoint))
    );
    assert_eq!(later.consumed(), &carried);
}

#[test]
fn carrying_lists_destinations_that_r_refuses_and_alias_claims() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let invalid = list(&root, "negative")
        .iter()
        .find(|entry| text(entry, "refusal") == "invalid_key")
        .expect("an invalid-key vector");
    let mut consumed = consumed_at(&[], CHECKPOINT);
    consumed.record(
        Sora2TxHash::normalize(HASH_HEX).expect("a hash"),
        ConsumedClaim {
            height: 1,
            recipient_literal: "merchant@sora".to_owned(),
            authority: claim_signer(),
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
    let none = consumed_at(&[], CHECKPOINT);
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
            claim_refusal(&refused, &only(&none)),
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
    let none = consumed_at(&[], CHECKPOINT);
    for entry in list(&root, "negative") {
        let case = text(entry, "case_id");
        let literal = text(entry, "i105");
        match decide_one(
            &request(HASH_HEX, ClaimRemarkVersion::V1, literal),
            &none,
            &rekey,
        ) {
            ClaimDecision::ReviewBurn(TableReview::Recipient(RecipientReview::RetiredLiteral(
                error,
            ))) => {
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
            Err(RecipientReview::Literal(
                LiteralReview::SurroundingWhitespace
            ))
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
                Err(RecipientReview::Literal(LiteralReview::CommitmentLiteral(
                    _
                )))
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
                Err(RecipientReview::Literal(LiteralReview::CommitmentLiteral(
                    AccountIdBytesError::UnexpectedNetworkPrefix { .. }
                )))
            ),
            "{case}"
        );
    }
    for malformed in ["", "sora", "xyz", "sora!!!"] {
        assert!(
            matches!(
                resolve_recipient(ClaimRemarkVersion::V2, malformed, &rekey),
                Err(RecipientReview::Literal(LiteralReview::CommitmentLiteral(
                    _
                )))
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
        Err(RecipientReview::Literal(LiteralReview::UnassignedCurve(
            0xEE
        )))
    ));

    // Several burns in one SORA 2 transaction go to review; the hash is read
    // first.
    let literal = nested(entry, "retired_i105", "sora");
    let mut several = request(HASH_HEX, ClaimRemarkVersion::V1, literal);
    several.burns = 2;
    assert!(matches!(
        decide_one(&several, &none, &rekey),
        ClaimDecision::ReviewBurn(TableReview::SeveralBurns(2))
    ));
    assert!(matches!(
        decide_one(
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
        Err(RecipientReview::Literal(LiteralReview::CommitmentLiteral(error))) if error == refused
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
    let none = consumed_at(&[], CHECKPOINT);
    for entry in list(&root, "positive")
        .iter()
        .filter(|entry| text(entry, "class") == "multisig")
    {
        let case = text(entry, "case_id");
        let literal = nested(entry, "retired_i105", "sora");
        match decide_one(
            &request(HASH_HEX, ClaimRemarkVersion::V1, literal),
            &none,
            &rekey,
        ) {
            ClaimDecision::Pay(ClaimPayment {
                recipient:
                    ResolvedRecipient {
                        recipient:
                            ClaimRecipient::Multisig {
                                id,
                                policy: Some(policy),
                            },
                        ..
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
        match decide_one(
            &request(
                HASH_HEX,
                ClaimRemarkVersion::V1,
                nested(entry, "retired_i105", "sora"),
            ),
            &none,
            &rekey,
        ) {
            ClaimDecision::ReviewBurn(TableReview::Recipient(
                RecipientReview::DerivedAccount {
                    domain,
                    protocol_id,
                },
            )) => {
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
            Err(RecipientReview::Literal(LiteralReview::ProtocolAccount))
        ));
    }
}

/// Burn 0 of the SORA 2 transaction `hash`, written in any spelling the
/// executor reads (the history's own is [`Sora2TxHash::from_hex`]'s), with the
/// block number as its amount.
fn burn(hash: &str, block: u64, version: u64, recipient: &str) -> BurnRemark {
    BurnRemark {
        sora2_tx_hash: Sora2TxHash::normalize(hash).expect("a test hash the executor reads"),
        burn_index: 0,
        sora2_block: block,
        amount: Numeric::from(block),
        remark: Arc::new(Remark::Claim {
            version,
            recipient: recipient.to_owned(),
        }),
    }
}

/// `burn` with a remark of these original bytes instead of a claim object.
fn unreadable(mut burn: BurnRemark, remark: &[u8]) -> BurnRemark {
    burn.remark = Arc::new(Remark::Unreadable(remark.to_vec()));
    burn
}

/// The literal of a readable remark.
fn literal_of(remark: &Remark) -> &str {
    let Remark::Claim { recipient, .. } = remark else {
        panic!("a readable remark")
    };
    recipient
}

/// `burn` as burn `index` of its transaction.
fn numbered(mut burn: BurnRemark, index: usize) -> BurnRemark {
    burn.burn_index = u32::try_from(index).expect("a small index");
    burn
}

/// The SORA 2 block `blocks` after the reservation start block.
fn after(blocks: u64) -> u64 {
    RESERVATION_START_BLOCK + blocks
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
                after(1_000 + index as u64),
                1,
                nested(entry, "retired_i105", "sora"),
            )
        })
        .collect();
    let table = table_of(&burns, &consumed_at(&[], CHECKPOINT), &rekey);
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
    let again = table_of(&reversed, &consumed_at(&[], CHECKPOINT), &rekey);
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
    let consumed = consumed_at(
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
        burn(HASH_HEX, after(5), 1, nested(first, "retired_i105", "sora")),
        burn(
            OTHER_HEX,
            after(6),
            1,
            nested(other, "retired_i105", "sora"),
        ),
    ];
    for set in [&consumed, &carried] {
        let table = table_of(&burns, set, &rekey);
        let spent = table
            .iter()
            .find(|row| row.burn.sora2_tx_hash.to_hex() == HASH_HEX)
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
            .find(|row| row.burn.sora2_tx_hash.to_hex() == OTHER_HEX)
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
                    decide_one(&request(&spelling, recipient.0, recipient.1), set, &rekey),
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
    let mut tiny = burn(&nth_hash(3), after(3), 1, positive);
    tiny.amount = Numeric::try_new(1_u32, XOR_QUANTITY_SCALE + 1).expect("a decimal");
    let burns = [
        burn(&nth_hash(1), after(1), 1, positive),
        numbered(burn(&nth_hash(1), after(1), 1, positive), 1),
        burn(&nth_hash(2), after(2), 3, positive),
        tiny,
        burn(&nth_hash(4), after(4), 1, derived),
        burn(&nth_hash(5), after(5), 1, "garbage"),
        burn(&nth_hash(6), after(6), 2, positive),
        burn(&nth_hash(7), RESERVATION_START_BLOCK - 1, 1, positive),
        burn(&nth_hash(8), RESERVATION_START_BLOCK - 2, 3, "garbage"),
    ];
    let table = table_of(&burns, &consumed_at(&[], CHECKPOINT), &rekey);
    assert_eq!(table.len(), burns.len());
    let reason = |block: u64| -> Vec<String> {
        table
            .iter()
            .filter(|row| row.burn.sora2_block == after(block))
            .map(|row| match &row.resolution {
                Ok(_) => "pay".to_owned(),
                Err(TableReview::SeveralBurns(count)) => format!("several {count}"),
                Err(TableReview::UnknownVersion(version)) => format!("version {version}"),
                Err(TableReview::ZeroAmount) => "zero amount".to_owned(),
                Err(TableReview::AmountNotXorQuantity(scale)) => format!("amount scale {scale}"),
                Err(TableReview::BeforeReservationStart(_)) => "before".to_owned(),
                Err(TableReview::Recipient(RecipientReview::DerivedAccount { .. })) => {
                    "derived".to_owned()
                }
                Err(TableReview::Recipient(RecipientReview::RetiredLiteral(_))) => {
                    "retired literal".to_owned()
                }
                Err(TableReview::Recipient(RecipientReview::Literal(
                    LiteralReview::CommitmentLiteral(_),
                ))) => "commitment literal".to_owned(),
                Err(other) => format!("{other}"),
            })
            .collect()
    };
    assert_eq!(reason(1), ["several 2", "several 2"]);
    assert_eq!(reason(2), ["version 3"]);
    assert_eq!(reason(3), ["amount scale 10"]);
    assert_eq!(reason(4), ["derived"]);
    assert_eq!(reason(5), ["retired literal"]);
    // A version 2 remark is read with the commitment parser only.
    assert_eq!(reason(6), ["commitment literal"]);
    // A burn before the reservation start block goes to review whatever its
    // version and recipient.
    let before: Vec<u64> = table
        .iter()
        .filter_map(|row| match row.resolution {
            Err(TableReview::BeforeReservationStart(block)) => {
                assert_eq!(block, row.burn.sora2_block);
                Some(block)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        before,
        [RESERVATION_START_BLOCK - 2, RESERVATION_START_BLOCK - 1]
    );
    assert!(table.iter().all(|row| row.payable().is_none()));
}

/// The orders the determinism tests feed: as given, reversed, rotated, and
/// shuffled with a fixed xorshift sequence.
fn orders<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    let mut orders = vec![items.to_vec(), items.iter().rev().cloned().collect()];
    for shift in [1, items.len() / 2] {
        let mut rotated = items.to_vec();
        rotated.rotate_left(shift % items.len().max(1));
        orders.push(rotated);
    }
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    for _ in 0..4 {
        let mut shuffled = items.to_vec();
        for index in (1..shuffled.len()).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let bound = u64::try_from(index + 1).expect("a small index");
            let other = usize::try_from(state % bound).expect("below a small index");
            shuffled.swap(index, other);
        }
        orders.push(shuffled);
    }
    orders
}

/// Every vector account and derived account, in fixture order.
fn accounts(root: &Value) -> Vec<&Value> {
    list(root, "positive")
        .iter()
        .chain(list(root, "derived"))
        .collect()
}

/// Brief (a): after re-keying, a consumed burn is refused whatever the second
/// attempt presents: the version 1 literal, the commitment ID in a version 2
/// remark (or, wrongly, in a version 1 remark), another account, a malformed
/// recipient, any spelling of the hash the executor reads as the same burn,
/// and any burn count. The refusal comes from the hash alone: the same
/// recipient with an unclaimed hash is paid, or reviewed for a derived account.
#[test]
fn a_consumed_burn_is_refused_after_re_keying_whatever_the_recipient_form() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let accounts = accounts(&root);
    let claims: Vec<CommittedClaim> = accounts
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let height = u64::try_from(index).expect("a small index") + 1;
            committed(height, true, &nth_hash(index), entry)
        })
        .collect();
    let consumed = consumed_at(&claims, u64::MAX);
    assert_eq!(consumed.len(), accounts.len());
    let carried = consumed.carry(&rekey).expect("every destination maps");
    let other = nested(accounts[0], "retired_i105", "sora");
    let other_new = nested(accounts[1], "new_i105", "sora");
    for (index, entry) in accounts.iter().enumerate() {
        let case = text(entry, "case_id");
        let literal = nested(entry, "retired_i105", "sora");
        let new_id = rekey
            .rekey(&bytes(entry, "retired_id_hex"))
            .unwrap_or_else(|error| panic!("{case}: {error:?}"));
        assert_eq!(new_id.to_i105(SORA), nested(entry, "new_i105", "sora"));
        let forms = [
            (ClaimRemarkVersion::V1, literal.to_owned()),
            (ClaimRemarkVersion::V2, new_id.to_i105(SORA)),
            (ClaimRemarkVersion::V1, new_id.to_i105(SORA)),
            (ClaimRemarkVersion::V2, literal.to_owned()),
            (ClaimRemarkVersion::V1, other.to_owned()),
            (ClaimRemarkVersion::V2, other_new.to_owned()),
            (ClaimRemarkVersion::V1, format!(" {literal}")),
            (ClaimRemarkVersion::V2, String::new()),
            (ClaimRemarkVersion::V1, "merchant@sora".to_owned()),
        ];
        let hash = nth_hash(index);
        let digits = &hash[2..];
        let spellings = [
            digits.to_owned(),
            hash.clone(),
            digits.to_ascii_uppercase(),
            format!("0x{}", digits.to_ascii_uppercase()),
            format!("\u{3000}{hash}\n"),
        ];
        for spelling in &spellings {
            for (version, recipient) in &forms {
                for burns in [0, 1, 2] {
                    let request = OneHash {
                        hash: spelling,
                        burns,
                        version: *version,
                        recipient,
                    };
                    for set in [&consumed, &carried] {
                        assert!(
                            matches!(
                                decide_one(&request, set, &rekey),
                                ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed)
                            ),
                            "{case}: {spelling:?} {version:?} {recipient:?}"
                        );
                    }
                }
            }
        }
        let fresh = nth_hash(accounts.len() + index);
        for (version, recipient) in &forms[..2] {
            match decide_one(&request(&fresh, *version, recipient), &carried, &rekey) {
                ClaimDecision::Pay(paid) => {
                    assert_eq!(paid.recipient.recipient.id(), new_id, "{case}");
                }
                ClaimDecision::ReviewBurn(TableReview::Recipient(
                    RecipientReview::DerivedAccount { protocol_id, .. },
                )) => assert_eq!(protocol_id, new_id, "{case}"),
                ClaimDecision::ReviewBurn(TableReview::Recipient(RecipientReview::Literal(
                    LiteralReview::ProtocolAccount,
                ))) => {
                    assert_eq!(new_id.class(), AccountClass::Protocol, "{case}");
                }
                other => panic!("{case}: {other:?}"),
            }
        }
    }

    // The recipient table marks every consumed burn and pays none, under any
    // spelling of its hash.
    let burns: Vec<BurnRemark> = accounts
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let block = after(u64::try_from(index).expect("a small index"));
            let hash = nth_hash(index).to_ascii_uppercase().replacen("0X", "", 1);
            burn(&hash, block, 1, nested(entry, "retired_i105", "sora"))
        })
        .collect();
    let table = table_of(&burns, &carried, &rekey);
    assert_eq!(table.len(), accounts.len());
    assert!(table.iter().all(|entry| entry.consumed));
    assert!(table.iter().all(|entry| entry.payable().is_none()));
}

/// Brief (b): re-keying carries every consumed marker over. The carried set
/// has the same hashes, the same claims of each in the same order with their
/// heights, recipients, destinations and amounts, each destination's new ID,
/// the same unreadable claims, double claims and alias claims; nothing an
/// applied claim at or below `H` consumed is lost, carrying twice changes
/// nothing, and a destination `R` refuses fails the whole carry.
#[test]
fn re_keying_carries_every_consumed_marker() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let accounts = accounts(&root);
    let checkpoint = 1_000;
    let mut claims = Vec::new();
    for (index, entry) in accounts.iter().enumerate() {
        // Three claims share each height.
        let height = u64::try_from(index / 3).expect("a small index") + 1;
        claims.push(committed(height, true, &nth_hash(index), entry));
    }
    // A second claim of one burn, in the same block as the first and later.
    claims.push(committed(1, true, &nth_hash(0), accounts[5]));
    claims.push(committed(
        900,
        true,
        &nth_hash(0).to_ascii_uppercase()[2..],
        accounts[7],
    ));
    // A claim whose metadata recipient was an alias.
    let mut alias = committed(400, true, &nth_hash(500), accounts[2]);
    alias.recipient_literal = "merchant@sora".to_owned();
    claims.push(alias);
    // Claims the executor did not read as claims, did not apply, or that
    // come after `H`.
    claims.push(committed(
        3,
        true,
        &format!("0X{}", &nth_hash(501)[2..]),
        accounts[3],
    ));
    claims.push(committed(4, true, "not a hash", accounts[4]));
    claims.push(committed(5, false, &nth_hash(502), accounts[5]));
    claims.push(adopted_claim(
        checkpoint + 1,
        true,
        &nth_hash(503),
        accounts[6],
    ));

    let consumed = consumed_at(&claims, checkpoint);
    let carried = consumed.carry(&rekey).expect("every destination maps");

    let applied: Vec<&CommittedClaim> = claims
        .iter()
        .filter(|claim| claim.applied && claim.height <= checkpoint)
        .collect();
    let readable = applied
        .iter()
        .filter(|claim| Sora2TxHash::normalize(&claim.sora2_tx_hash).is_some())
        .count();
    let markers: usize = carried
        .hashes()
        .map(|hash| carried.claims(&hash).len())
        .sum();
    assert_eq!(markers, readable);
    assert_eq!(carried.unreadable_claims().len(), applied.len() - readable);
    assert_eq!(carried.unreadable_claims(), consumed.unreadable_claims());
    assert_eq!(carried.len(), accounts.len() + 1);
    assert_eq!(
        carried.hashes().collect::<Vec<_>>(),
        consumed.hashes().collect::<Vec<_>>()
    );
    for claim in &applied {
        let Some(hash) = Sora2TxHash::normalize(&claim.sora2_tx_hash) else {
            continue;
        };
        assert!(
            carried.claims(&hash).iter().any(|carried| {
                carried.height == claim.height
                    && carried.destination == claim.destination
                    && carried.recipient_literal == claim.recipient_literal
                    && carried.authority == claim.authority
                    && carried.amount == claim.amount
            }),
            "{claim:?}"
        );
    }
    for hash in consumed.hashes() {
        assert_eq!(
            claim_refusal(&hash.to_hex(), &only(&carried)),
            Some(ClaimRefusal::AlreadyClaimed)
        );
        let before = consumed.claims(&hash);
        let after = carried.claims(&hash);
        assert_eq!(before.len(), after.len());
        for (before, after) in before.iter().zip(after) {
            assert_eq!(before.carried_destination, None);
            assert_eq!(
                after.carried_destination,
                Some(rekey.rekey(&before.destination).expect("maps"))
            );
            let mut unchanged = after.clone();
            unchanged.carried_destination = None;
            assert_eq!(&unchanged, before);
        }
    }
    let twice = [Sora2TxHash::normalize(&nth_hash(0)).expect("a hash")];
    assert_eq!(consumed.claimed_more_than_once(), twice);
    assert_eq!(carried.claimed_more_than_once(), twice);
    let alias_hash = [Sora2TxHash::normalize(&nth_hash(500)).expect("a hash")];
    assert_eq!(consumed.alias_recipients(), alias_hash);
    assert_eq!(carried.alias_recipients(), alias_hash);
    // Same-height claims of one burn are ordered by their fields.
    let first = carried.claims(&twice[0]);
    assert_eq!(
        first.iter().map(|claim| claim.height).collect::<Vec<_>>(),
        [1, 1, 900]
    );
    assert_eq!(carried.carry(&rekey).expect("maps again"), carried);

    // A destination `R` refuses fails the carry and lists every such
    // destination; the set itself is untouched.
    let invalid = list(&root, "negative")
        .iter()
        .filter(|entry| entry.get("input_hex").is_some())
        .take(2)
        .map(|entry| bytes(entry, "input_hex"))
        .collect::<Vec<_>>();
    let mut broken = consumed.clone();
    for (offset, destination) in invalid.iter().enumerate() {
        broken.record(
            Sora2TxHash::normalize(&nth_hash(600 + offset)).expect("a hash"),
            ConsumedClaim {
                height: 7,
                recipient_literal: String::new(),
                authority: claim_signer(),
                destination: destination.clone(),
                carried_destination: None,
                amount: Numeric::from(1_u32),
            },
        );
    }
    let snapshot = broken.clone();
    let refusals = broken.carry(&rekey).expect_err("refused destinations");
    assert_eq!(refusals.len(), invalid.len());
    for (refusal, destination) in refusals.iter().zip(&invalid) {
        assert!(
            matches!(refusal, RekeyRefusal::Controller { retired, .. } if retired == destination),
            "{refusal:?}"
        );
    }
    assert_eq!(broken, snapshot);
}

/// The consumed set, its carry and the recipient table do not depend on the
/// order of their inputs, including claims and burns that share a block, and
/// `D` does not depend on the order its rows enter.
#[test]
fn the_consumed_set_and_the_table_do_not_depend_on_input_order() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let accounts = accounts(&root);
    let mut claims: Vec<CommittedClaim> = accounts
        .iter()
        .enumerate()
        .map(|(index, entry)| committed(10, true, &nth_hash(index % 4), entry))
        .collect();
    claims.push(committed(
        10,
        true,
        &format!("0X{}", &nth_hash(9)[2..]),
        accounts[0],
    ));
    claims.push(committed(
        10,
        true,
        &format!("0X{}", &nth_hash(9)[2..]),
        accounts[1],
    ));
    let mut lower = committed(10, true, &nth_hash(1), accounts[2]);
    lower.amount = Numeric::from(1_u32);
    claims.push(lower);
    let expected = consumed_at(&claims, 10);
    let expected_carry = expected.carry(&rekey).expect("maps");
    for order in orders(&claims) {
        let consumed = consumed_at(&order, 10);
        assert_eq!(consumed, expected);
        assert_eq!(consumed.carry(&rekey).expect("maps"), expected_carry);
    }

    let mut burns: Vec<BurnRemark> = accounts
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            burn(
                &nth_hash(index),
                after(3),
                1,
                nested(entry, "retired_i105", "sora"),
            )
        })
        .collect();
    // A second burn of one transaction, given in another spelling, and two
    // more burns of another transaction given out of their index order.
    burns.push(numbered(
        burn(&nth_hash(0).to_ascii_uppercase()[2..], after(3), 2, "x"),
        1,
    ));
    burns.push(numbered(burn(&nth_hash(1), after(3), 1, "y"), 2));
    burns.push(numbered(burn(&nth_hash(1), after(3), 1, "z"), 1));
    let table = format!("{:?}", table_of(&burns, &expected_carry, &rekey));
    for order in orders(&burns) {
        assert_eq!(
            format!("{:?}", table_of(&order, &expected_carry, &rekey)),
            table
        );
    }

    let derived = list(&root, "derived");
    for order in orders(derived) {
        let mut reordered = AdoptionRekey::new();
        for entry in &order {
            let fields = fields_of(entry);
            reordered
                .insert_derived(DerivedRow {
                    domain: domain_of(entry),
                    predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
                    fields,
                    stored: Some(bytes(entry, "retired_id_hex")),
                })
                .expect("enters D");
        }
        assert_eq!(reordered, rekey);
    }
}

/// A recipient with surrounding whitespace goes to review under the union of
/// the two trim sets (every `char::is_whitespace` character, which the Rust
/// claim path trims, and JavaScript's set, which adds U+FEFF), in either
/// version. A claim hash is trimmed with Rust's set only, as the executor
/// trims it. Characters neither set holds stay in the literal, and its
/// decoder refuses them.
#[test]
fn surrounding_whitespace_is_read_with_both_trim_sets() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let entry = &list(&root, "positive")[0];
    let literal = nested(entry, "retired_i105", "sora");
    let new = nested(entry, "new_i105", "sora");
    let rust: Vec<char> = (0..=u32::from(char::MAX))
        .filter_map(char::from_u32)
        .filter(|c| c.is_whitespace())
        .collect();
    // ECMA-262 WhiteSpace (TAB, VT, FF, ZWNBSP, every Zs) and LineTerminator.
    let javascript = [
        '\t', '\u{B}', '\u{C}', '\u{FEFF}', ' ', '\u{A0}', '\u{1680}', '\u{2000}', '\u{2001}',
        '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}',
        '\u{2009}', '\u{200A}', '\u{202F}', '\u{205F}', '\u{3000}', '\n', '\r', '\u{2028}',
        '\u{2029}',
    ];
    let mut union = rust.clone();
    union.extend(javascript.iter().filter(|c| !rust.contains(c)));
    assert_eq!(union.len(), rust.len() + 1);
    let none = consumed_at(&[], CHECKPOINT);
    for c in union {
        for (version, text) in [
            (ClaimRemarkVersion::V1, literal),
            (ClaimRemarkVersion::V2, new),
        ] {
            for padded in [format!("{c}{text}"), format!("{text}{c}")] {
                assert!(
                    matches!(
                        resolve_recipient(version, &padded, &rekey),
                        Err(RecipientReview::Literal(
                            LiteralReview::SurroundingWhitespace
                        ))
                    ),
                    "U+{:04X}",
                    u32::from(c)
                );
            }
        }
        let hash = format!("{c}{HASH_HEX}{c}");
        assert_eq!(
            Sora2TxHash::normalize(&hash).is_some(),
            c.is_whitespace(),
            "U+{:04X}",
            u32::from(c)
        );
        let refusal = claim_refusal(&hash, &only(&none));
        assert_eq!(
            refusal.is_none(),
            c.is_whitespace(),
            "U+{:04X}",
            u32::from(c)
        );
    }
    for c in [
        '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{180E}', '\u{AD}', '\0',
    ] {
        for padded in [format!("{c}{literal}"), format!("{literal}{c}")] {
            match resolve_recipient(ClaimRemarkVersion::V1, &padded, &rekey) {
                Err(RecipientReview::RetiredLiteral(error)) => {
                    assert!(!error.is_resource_limit(), "U+{:04X}", u32::from(c));
                }
                other => panic!("U+{:04X}: {other:?}", u32::from(c)),
            }
        }
        for padded in [format!("{c}{new}"), format!("{new}{c}")] {
            assert!(
                matches!(
                    resolve_recipient(ClaimRemarkVersion::V2, &padded, &rekey),
                    Err(RecipientReview::Literal(LiteralReview::CommitmentLiteral(
                        _
                    )))
                ),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }
}

/// The compatibility (NFKC) forms of the alphabet's half-width kana, from the
/// Unicode 17.0.0 character database: each is a full-width katakana outside
/// the alphabet. The alphabet's full-width ヰ and ヱ and its ASCII symbols are
/// their own NFKC forms.
const HALF_WIDTH_KANA_NFKC: [(char, char); 45] = [
    ('\u{FF72}', '\u{30A4}'),
    ('\u{FF9B}', '\u{30ED}'),
    ('\u{FF8A}', '\u{30CF}'),
    ('\u{FF86}', '\u{30CB}'),
    ('\u{FF8E}', '\u{30DB}'),
    ('\u{FF8D}', '\u{30D8}'),
    ('\u{FF84}', '\u{30C8}'),
    ('\u{FF81}', '\u{30C1}'),
    ('\u{FF98}', '\u{30EA}'),
    ('\u{FF87}', '\u{30CC}'),
    ('\u{FF99}', '\u{30EB}'),
    ('\u{FF66}', '\u{30F2}'),
    ('\u{FF9C}', '\u{30EF}'),
    ('\u{FF76}', '\u{30AB}'),
    ('\u{FF96}', '\u{30E8}'),
    ('\u{FF80}', '\u{30BF}'),
    ('\u{FF9A}', '\u{30EC}'),
    ('\u{FF7F}', '\u{30BD}'),
    ('\u{FF82}', '\u{30C4}'),
    ('\u{FF88}', '\u{30CD}'),
    ('\u{FF85}', '\u{30CA}'),
    ('\u{FF97}', '\u{30E9}'),
    ('\u{FF91}', '\u{30E0}'),
    ('\u{FF73}', '\u{30A6}'),
    ('\u{FF89}', '\u{30CE}'),
    ('\u{FF75}', '\u{30AA}'),
    ('\u{FF78}', '\u{30AF}'),
    ('\u{FF94}', '\u{30E4}'),
    ('\u{FF8F}', '\u{30DE}'),
    ('\u{FF79}', '\u{30B1}'),
    ('\u{FF8C}', '\u{30D5}'),
    ('\u{FF7A}', '\u{30B3}'),
    ('\u{FF74}', '\u{30A8}'),
    ('\u{FF83}', '\u{30C6}'),
    ('\u{FF71}', '\u{30A2}'),
    ('\u{FF7B}', '\u{30B5}'),
    ('\u{FF77}', '\u{30AD}'),
    ('\u{FF95}', '\u{30E6}'),
    ('\u{FF92}', '\u{30E1}'),
    ('\u{FF90}', '\u{30DF}'),
    ('\u{FF7C}', '\u{30B7}'),
    ('\u{FF8B}', '\u{30D2}'),
    ('\u{FF93}', '\u{30E2}'),
    ('\u{FF7E}', '\u{30BB}'),
    ('\u{FF7D}', '\u{30B9}'),
];

/// Recipients and claim hashes are read symbol by symbol, never normalized,
/// width-folded or case-folded, and with no locale: the NFKC form of a literal
/// (full-width kana), full-width ASCII, and case-changed spellings all go to
/// review, and non-ASCII digits are not hash digits.
#[test]
fn recipients_and_hashes_are_never_normalized_or_folded() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let symbols: Vec<char> = iroha_data_model::account::address::I105_SYMBOLS
        .iter()
        .map(|symbol| symbol.chars().next().expect("a symbol"))
        .collect();
    for (half, full) in HALF_WIDTH_KANA_NFKC {
        assert!(symbols.contains(&half) && !symbols.contains(&full));
    }
    let kana = symbols.iter().filter(|symbol| !symbol.is_ascii()).count();
    assert_eq!(kana, HALF_WIDTH_KANA_NFKC.len() + 2);
    let nfkc = |text: &str| -> String {
        text.chars()
            .map(|c| {
                HALF_WIDTH_KANA_NFKC
                    .iter()
                    .find(|(half, _)| *half == c)
                    .map_or(c, |(_, full)| *full)
            })
            .collect()
    };
    let full_width_ascii = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_graphic() {
                    char::from_u32(u32::from(c) + 0xFEE0).expect("a full-width form")
                } else {
                    c
                }
            })
            .collect()
    };
    for entry in list(&root, "positive") {
        let case = text(entry, "case_id");
        for (version, text) in [
            (
                ClaimRemarkVersion::V1,
                nested(entry, "retired_i105", "sora"),
            ),
            (ClaimRemarkVersion::V2, nested(entry, "new_i105", "sora")),
        ] {
            assert!(resolve_recipient(version, text, &rekey).is_ok(), "{case}");
            let payload = text.strip_prefix("sora").expect("the sora sentinel");
            let variants = [
                nfkc(text),
                full_width_ascii(text),
                format!("{}{payload}", full_width_ascii("sora")),
                format!("SORA{payload}"),
                format!("sora{}", payload.to_ascii_uppercase()),
                format!("sora{}", payload.to_ascii_lowercase()),
            ];
            for variant in variants.iter().filter(|variant| variant.as_str() != text) {
                assert!(
                    resolve_recipient(version, variant, &rekey).is_err(),
                    "{case}: {variant}"
                );
            }
        }
    }

    let none = consumed_at(&[], CHECKPOINT);
    let arabic_indic: String = HASH_HEX
        .chars()
        .map(|c| match c.to_digit(10) {
            Some(digit) => char::from_u32(0x0660 + digit).expect("an Arabic-Indic digit"),
            None => c,
        })
        .collect();
    for refused in [
        full_width_ascii(HASH_HEX),
        format!("\u{FF10}\u{FF58}{HASH_HEX}"),
        arabic_indic,
        HASH_HEX.replace('a', "\u{FF41}"),
        format!("0\u{D7}{HASH_HEX}"),
        format!("\u{FEFF}{HASH_HEX}"),
    ] {
        assert_eq!(Sora2TxHash::normalize(&refused), None, "{refused}");
        assert_eq!(
            claim_refusal(&refused, &only(&none)),
            Some(ClaimRefusal::NotAClaimHash),
            "{refused}"
        );
    }
}

/// Changed, dropped, inserted, swapped and truncated symbols of every
/// vector's literal go to review in either version; none pays another
/// account, and none panics.
#[test]
fn mutated_recipients_go_to_review() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let replacements = [
        '1', 'z', '0', 'O', 'l', '\u{FF72}', '\u{30A4}', '\u{30F0}', 'é',
    ];
    for entry in list(&root, "positive") {
        let case = text(entry, "case_id");
        for (version, text, sampled) in [
            (
                ClaimRemarkVersion::V1,
                nested(entry, "retired_i105", "sora"),
                8,
            ),
            (
                ClaimRemarkVersion::V2,
                nested(entry, "new_i105", "sora"),
                usize::MAX,
            ),
        ] {
            let symbols: Vec<char> = text.chars().collect();
            let step = (symbols.len() / sampled).max(1);
            let mut mutations: Vec<String> = Vec::new();
            for position in (0..symbols.len()).step_by(step) {
                for &replacement in &replacements {
                    if replacement != symbols[position] {
                        let mut changed = symbols.clone();
                        changed[position] = replacement;
                        mutations.push(changed.into_iter().collect());
                    }
                }
                let mut dropped = symbols.clone();
                dropped.remove(position);
                mutations.push(dropped.into_iter().collect());
                let mut inserted = symbols.clone();
                inserted.insert(position, symbols[position]);
                mutations.push(inserted.into_iter().collect());
                if position + 1 < symbols.len() && symbols[position] != symbols[position + 1] {
                    let mut swapped = symbols.clone();
                    swapped.swap(position, position + 1);
                    mutations.push(swapped.into_iter().collect());
                }
                mutations.push(symbols[..position].iter().collect());
            }
            for mutation in mutations {
                match resolve_recipient(version, &mutation, &rekey) {
                    Err(review) => assert!(!review.to_string().is_empty()),
                    Ok(resolved) => panic!("{case}: {mutation} pays {resolved:?}"),
                }
            }
        }
    }
}

/// A version 1 literal whose payload after its chain's sentinel is longer than
/// the adoption import's bound goes to review as a resource refusal before
/// any symbol is decoded, counted in symbols rather than bytes; one at the
/// bound is decoded. Version 2's parser bounds its own literals.
#[test]
fn oversized_literals_are_resource_refusals() {
    use super::remark_v1::{LONGEST_SENTINEL_SYMBOLS, MAX_PAYLOAD_SYMBOLS};

    let rekey = AdoptionRekey::new();
    let resource = |literal: &str| {
        matches!(
            resolve_recipient(ClaimRemarkVersion::V1, literal, &rekey),
            Err(RecipientReview::RetiredLiteral(error))
                if error.is_resource_limit()
                    && RetiredRefusalCategory::of(&error) == RetiredRefusalCategory::ResourceLimit
        )
    };
    let long = "1".repeat(MAX_PAYLOAD_SYMBOLS + 1);
    for sentinel in ["sora", "test", "dev"] {
        assert!(resource(&format!("{sentinel}{long}")), "{sentinel}");
        // At the bound the symbols are read, and the invalid last one is
        // refused.
        let at_bound = format!("{sentinel}{}0", "1".repeat(MAX_PAYLOAD_SYMBOLS - 1));
        assert!(
            matches!(
                resolve_recipient(ClaimRemarkVersion::V1, &at_bound, &rekey),
                Err(RecipientReview::RetiredLiteral(
                    PredecessorAddressError::InvalidI105Char('0')
                ))
            ),
            "{sentinel}"
        );
    }
    let kana = "\u{FF72}".repeat(MAX_PAYLOAD_SYMBOLS + 1);
    assert!(resource(&format!("sora{kana}")));
    let under_in_symbols = format!("sora{}0", "\u{FF72}".repeat(MAX_PAYLOAD_SYMBOLS / 2));
    assert!(under_in_symbols.len() > MAX_PAYLOAD_SYMBOLS);
    assert!(!resource(&under_in_symbols));
    let beyond = MAX_PAYLOAD_SYMBOLS + LONGEST_SENTINEL_SYMBOLS + 1;
    for literal in ["n42".to_owned() + &"1".repeat(beyond), "x".repeat(beyond)] {
        assert!(resource(&literal));
    }
    for literal in [format!("sora{long}"), "x".repeat(beyond)] {
        assert!(matches!(
            resolve_recipient(ClaimRemarkVersion::V2, &literal, &rekey),
            Err(RecipientReview::Literal(LiteralReview::CommitmentLiteral(
                _
            )))
        ));
    }
}

/// A SORA 2 transaction without a burn reserves nothing: refused after the
/// hash check, whatever recipient the request states and however it spells
/// the hash, while other transactions' burns name the same recipient.
#[test]
fn a_transaction_without_a_burn_is_refused() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let entry = &list(&root, "positive")[0];
    let literal = nested(entry, "retired_i105", "sora");
    let new_literal = nested(entry, "new_i105", "sora");
    let burns = verified(&[
        burn(OTHER_HEX, after(1), 1, literal),
        burn(THIRD_HEX, after(2), 2, new_literal),
    ]);
    let none = only(&consumed_at(&[], CHECKPOINT));
    let rekey = attested(&rekey);
    let decide = |hash, stated| {
        let request = ClaimRequest {
            sora2_tx_hash: hash,
            stated_recipient: stated,
        };
        decide_claims(&[request], &burns, &none, &rekey).remove(0)
    };
    let spelled = format!(" 0x{}\n", HASH_HEX.to_ascii_uppercase());
    let absent = nth_hash(99);
    for hash in [HASH_HEX, spelled.as_str(), absent.as_str()] {
        for stated in [
            None,
            Some(literal),
            Some(new_literal),
            Some("garbage"),
            Some(""),
        ] {
            assert!(
                matches!(
                    decide(hash, stated),
                    ClaimDecision::Refuse(ClaimRefusal::NoBurn)
                ),
                "{hash:?} {stated:?}"
            );
        }
    }
    // Both burns remain claimable using the same current recipient.
    for hash in [OTHER_HEX, THIRD_HEX] {
        assert!(matches!(
            decide(hash, Some(literal)),
            ClaimDecision::ReviewStatedRecipient { .. }
        ));
        for stated in [None, Some(new_literal)] {
            assert!(
                matches!(decide(hash, stated), ClaimDecision::Pay(_)),
                "{hash} {stated:?}"
            );
        }
    }
}

/// Owner ruling of 2026-12-12 (open item 45): a version 1 recipient whose
/// policy encodes above the stored-policy bound is reviewed, never paid. A real
/// Ed25519 policy just over the bound (the smallest literal per policy byte of
/// any algorithm) has a retired literal far over the literal bound, so the
/// resolver refuses it as a resource refusal before it decodes a symbol.
#[test]
fn a_version_1_policy_over_the_stored_policy_bound_is_reviewed() {
    use super::remark_v1::MAX_PAYLOAD_SYMBOLS;
    use iroha_data_model::account::{
        MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, MultisigPolicyError, curve::CurveId,
    };

    use crate::{
        predecessor::{PredecessorAddressError, predecessor_i105},
        tests::retired_multisig,
    };

    // The current policy constructor and retired_literal both enforce the
    // stored bound. Build the original bytes directly, in canonical key order.
    // Ed25519 admits 3,318 equal-size members under that bound.
    let count = 3_319_usize;
    let mut keys: Vec<_> = (0..count)
        .map(|index| {
            let mut seed = [1_u8; 32];
            seed[..8].copy_from_slice(&(index as u64).to_be_bytes());
            iroha_crypto::KeyPair::from_seed(seed.to_vec(), iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .to_bytes()
                .1
                .to_vec()
        })
        .collect();
    keys.sort_unstable();
    let curve = CurveId::from_algorithm(iroha_crypto::Algorithm::Ed25519).as_u8();
    let members: Vec<_> = keys.iter().map(|key| (curve, 1, key.as_slice())).collect();
    let fits = retired_multisig(1, 1, &members[..count - 1]);
    let accepted = retired_controller(&fits).expect("largest Ed25519 policy");
    let policy = accepted.multisig_policy().expect("multisig");
    assert!(policy.canonical_encoded_len() <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
    let retired = retired_multisig(1, 1, &members);
    assert!(matches!(
        retired_controller(&retired),
        Err(PredecessorAddressError::InvalidMultisigPolicy(
            MultisigPolicyError::PolicyTooLarge {
                encoded_bytes,
                max_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
            }
        )) if encoded_bytes > MULTISIG_POLICY_MAX_ENCODED_BYTES_V1
    ));
    let literal = predecessor_i105(&retired, SORA);
    assert!(literal.chars().count() > 2 * MAX_PAYLOAD_SYMBOLS);

    let rekey = AdoptionRekey::new();
    match resolve_recipient(ClaimRemarkVersion::V1, &literal, &rekey) {
        Err(RecipientReview::RetiredLiteral(error)) => {
            assert_eq!(
                RetiredRefusalCategory::of(&error),
                RetiredRefusalCategory::ResourceLimit
            );
        }
        other => panic!("{count} members: {other:?}"),
    }
    let burns = verified(&[burn(HASH_HEX, after(0), 1, &literal)]);
    let request = ClaimRequest {
        sora2_tx_hash: HASH_HEX,
        stated_recipient: None,
    };
    assert!(matches!(
        &decide_claims(
            &[request],
            &burns,
            &only(&consumed_at(&[], CHECKPOINT)),
            &attested(&rekey)
        )[..],
        [ClaimDecision::ReviewBurn(TableReview::Recipient(
            RecipientReview::RetiredLiteral(_)
        ))]
    ));
}

/// Review finding 1: a claim pays the verified burn's recipient and amount. A
/// stated recipient must be the canonical address of the mapped account,
/// including when the authenticated remark predates the commitment.
#[test]
fn a_claim_pays_the_burns_recipient_and_amount_never_the_requests() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let (alice, bob) = (&positives[0], &positives[1]);
    let alice_literal = nested(alice, "retired_i105", "sora");
    let alice_id = AccountIdBytes::parse(&bytes(alice, "new_id_hex")).expect("a new ID");
    let mut the_burn = burn(HASH_HEX, after(7), 1, alice_literal);
    the_burn.amount = Numeric::from(42_u32);
    let burns = verified(&[the_burn]);
    let none = consumed_at(&[], CHECKPOINT);
    let decide = |stated| {
        let request = ClaimRequest {
            sora2_tx_hash: HASH_HEX,
            stated_recipient: stated,
        };
        let mut decisions = decide_claims(&[request], &burns, &only(&none), &attested(&rekey));
        assert_eq!(decisions.len(), 1);
        decisions.remove(0)
    };
    let alice_canonical = alice_id.to_i105(CLAIM_CHAIN_DISCRIMINANT);
    assert_eq!(alice_canonical, nested(alice, "new_i105", "sora"));
    for stated in [None, Some(alice_canonical.as_str())] {
        match decide(stated) {
            ClaimDecision::Pay(paid) => {
                assert_eq!(paid.recipient.recipient.id(), alice_id, "{stated:?}");
                assert_eq!(
                    paid.amount.as_quantity().as_numeric(),
                    &Numeric::from(42_u32),
                    "{stated:?}"
                );
                assert_eq!(paid.sora2_block, after(7), "{stated:?}");
            }
            other => panic!("{stated:?}: {other:?}"),
        }
    }
    let spaced = format!(" {alice_literal}");
    let alice_on_test = alice_id.to_i105(TEST);
    for stated in [
        alice_literal,
        nested(bob, "retired_i105", "sora"),
        nested(bob, "new_i105", "sora"),
        spaced.as_str(),
        alice_on_test.as_str(),
        "",
    ] {
        match decide(Some(stated)) {
            ClaimDecision::ReviewStatedRecipient {
                stated: named,
                remark,
            } => {
                assert_eq!(named, stated);
                assert_eq!(
                    remark.as_ref(),
                    &Remark::Claim {
                        version: 1,
                        recipient: alice_literal.to_owned()
                    }
                );
            }
            other => panic!("{stated:?}: {other:?}"),
        }
    }
}

/// Review finding 1: the burn count comes from the verified burns of the
/// transaction, never from the request, whatever spelling of the hash the
/// request gives.
#[test]
fn the_burn_count_comes_from_the_verified_burns() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let none = only(&consumed_at(&[], CHECKPOINT));
    let rekey = attested(&rekey);
    let burns = verified(&[
        burn(HASH_HEX, after(1), 1, literal),
        burn(OTHER_HEX, after(2), 1, literal),
        numbered(burn(OTHER_HEX, after(2), 1, literal), 1),
    ]);
    let other = Sora2TxHash::from_hex(OTHER_HEX).expect("a hash");
    assert_eq!(burns.burns(&other).len(), 2);
    for spelling in [
        HASH_HEX.to_owned(),
        format!(" 0x{HASH_HEX}\n"),
        HASH_HEX.to_ascii_uppercase(),
    ] {
        assert!(
            matches!(
                decide_claims(&[ask(&spelling, None)], &burns, &none, &rekey).remove(0),
                ClaimDecision::Pay(_)
            ),
            "{spelling:?}"
        );
    }
    for spelling in [
        OTHER_HEX.to_owned(),
        format!("0x{}", OTHER_HEX.to_ascii_uppercase()),
    ] {
        assert!(
            matches!(
                decide_claims(&[ask(&spelling, None)], &burns, &none, &rekey).remove(0),
                ClaimDecision::ReviewBurn(TableReview::SeveralBurns(2))
            ),
            "{spelling:?}"
        );
    }
    assert!(matches!(
        decide_claims(&[ask(THIRD_HEX, None)], &burns, &none, &rekey).remove(0),
        ClaimDecision::Refuse(ClaimRefusal::NoBurn)
    ));
    assert!(matches!(
        decide_claims(
            &[ask(&format!("0X{HASH_HEX}"), None)],
            &burns,
            &none,
            &rekey
        )
        .remove(0),
        ClaimDecision::Refuse(ClaimRefusal::NotAClaimHash)
    ));
}

/// Review finding 1: within one call two requests for one burn are never both
/// paid. Only the selected eligible request pays. A consumed burn is
/// refused as claimed.
#[test]
fn two_requests_for_one_burn_in_one_call_are_never_both_paid() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let (alice, bob) = (
        nested(&positives[0], "retired_i105", "sora"),
        nested(&positives[1], "retired_i105", "sora"),
    );
    let burns = verified(&[
        burn(HASH_HEX, after(1), 1, alice),
        burn(OTHER_HEX, after(2), 1, bob),
    ]);
    let none = only(&consumed_at(&[], CHECKPOINT));
    let rekey = attested(&rekey);
    let upper = format!(" 0x{}", HASH_HEX.to_ascii_uppercase());
    let requests = [
        ask(HASH_HEX, None),
        ask(&upper, None),
        ask(OTHER_HEX, None),
        ask(HASH_HEX, Some(nested(&positives[0], "new_i105", "sora"))),
    ];
    let decisions = decide_claims(&requests, &burns, &none, &rekey);
    assert!(
        matches!(
            &decisions[..],
            [
                ClaimDecision::Pay(_),
                ClaimDecision::Refuse(ClaimRefusal::RequestedTwice),
                ClaimDecision::Pay(_),
                ClaimDecision::Refuse(ClaimRefusal::RequestedTwice),
            ]
        ),
        "{decisions:?}"
    );
    // Indistinguishable copies still yield just one payment.
    assert!(matches!(
        &decide_claims(&[requests[0]; 2], &burns, &none, &rekey)[..],
        [
            ClaimDecision::Pay(_),
            ClaimDecision::Refuse(ClaimRefusal::RequestedTwice)
        ]
    ));
    // In every order of these requests each burn is paid exactly once.
    for order in orders(&requests) {
        let decisions = decide_claims(&order, &burns, &none, &rekey);
        let mut paid: Vec<Sora2TxHash> = decisions
            .iter()
            .filter_map(|decision| match decision {
                ClaimDecision::Pay(payment) => Some(payment.sora2_tx_hash),
                _ => None,
            })
            .collect();
        assert_eq!(paid.len(), 2, "{decisions:?}");
        paid.sort_unstable();
        paid.dedup();
        assert_eq!(paid.len(), 2, "{decisions:?}");
    }
    // A consumed burn is refused as claimed, not as requested twice.
    let consumed = only(&consumed_at(
        &[committed(3, true, HASH_HEX, &positives[0])],
        3,
    ));
    let decisions = decide_claims(
        &[ask(HASH_HEX, None), ask(HASH_HEX, None)],
        &burns,
        &consumed,
        &rekey,
    );
    assert!(
        matches!(
            &decisions[..],
            [
                ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed),
                ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed),
            ]
        ),
        "{decisions:?}"
    );
}

/// A claim request for `hash`, stating `stated`.
fn ask<'a>(hash: &'a str, stated: Option<&'a str>) -> ClaimRequest<'a> {
    ClaimRequest {
        sora2_tx_hash: hash,
        stated_recipient: stated,
    }
}

/// Review finding 2: a burn before SORA 2 block 25,867,650 reserves nothing by
/// the spec's rule, so it goes to review in the claim path and the table, after
/// the burn count and before the version and recipient.
#[test]
fn a_burn_before_the_reservation_start_goes_to_review() {
    assert_eq!(RESERVATION_START_BLOCK, 25_867_650);
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let none = consumed_at(&[], CHECKPOINT);
    let request = ClaimRequest {
        sora2_tx_hash: HASH_HEX,
        stated_recipient: None,
    };
    for (block, pays) in [
        (RESERVATION_START_BLOCK, true),
        (after(1), true),
        (RESERVATION_START_BLOCK - 1, false),
        (0, false),
    ] {
        let burns = [burn(HASH_HEX, block, 1, literal)];
        let decision = decide_claims(
            &[request],
            &verified(&burns),
            &only(&none),
            &attested(&rekey),
        )
        .remove(0);
        if pays {
            assert!(
                matches!(decision, ClaimDecision::Pay(_)),
                "{block}: {decision:?}"
            );
        } else {
            assert!(
                matches!(
                    decision,
                    ClaimDecision::ReviewBurn(TableReview::BeforeReservationStart(at)) if at == block
                ),
                "{block}: {decision:?}"
            );
        }
        let table = table_of(&burns, &none, &rekey);
        assert_eq!(table[0].payable().is_some(), pays, "{block}");
    }
    let before = RESERVATION_START_BLOCK - 1;
    for (burns, several) in [
        (vec![burn(HASH_HEX, before, 9, literal)], false),
        (vec![burn(HASH_HEX, before, 1, "garbage")], false),
        (vec![burn(HASH_HEX, before, 2, literal)], false),
        (
            vec![
                burn(HASH_HEX, before, 1, literal),
                numbered(burn(HASH_HEX, before, 1, literal), 1),
            ],
            true,
        ),
    ] {
        let decision = decide_claims(
            &[request],
            &verified(&burns),
            &only(&none),
            &attested(&rekey),
        )
        .remove(0);
        match decision {
            ClaimDecision::ReviewBurn(TableReview::SeveralBurns(2)) if several => {}
            ClaimDecision::ReviewBurn(TableReview::BeforeReservationStart(_)) if !several => {}
            other => panic!("{burns:?}: {other:?}"),
        }
    }
}

/// Review finding 9: the payload after every canonical numeric sentinel the
/// retired decoder would try is bounded like a named sentinel's, so such a
/// literal is a resource refusal before any symbol is decoded.
#[test]
fn numeric_sentinel_payloads_over_the_bound_are_resource_refusals() {
    use super::remark_v1::MAX_PAYLOAD_SYMBOLS;

    let rekey = AdoptionRekey::new();
    let resolve = |literal: &str| resolve_recipient(ClaimRemarkVersion::V1, literal, &rekey);
    let resource = |literal: &str| {
        matches!(
            resolve(literal),
            Err(RecipientReview::RetiredLiteral(error))
                if RetiredRefusalCategory::of(&error) == RetiredRefusalCategory::ResourceLimit
        )
    };
    let over = "!".repeat(MAX_PAYLOAD_SYMBOLS + 1);
    for sentinel in ["n1", "n12", "n65535", "n42"] {
        assert!(resource(&format!("{sentinel}{over}")), "{sentinel}");
    }
    // `n12` then the bound: the reading `n1` has one symbol more.
    assert!(resource(&format!("n12{}", "2".repeat(MAX_PAYLOAD_SYMBOLS))));
    // `n753` is no sentinel (753 is `sora`), but `n7` and `n75` are.
    assert!(resource(&format!("n753{over}")));
    // At the bound the symbols are read and refused one by one.
    assert!(matches!(
        resolve(&format!("n1{}", "!".repeat(MAX_PAYLOAD_SYMBOLS))),
        Err(RecipientReview::RetiredLiteral(
            PredecessorAddressError::InvalidI105Char('!')
        ))
    ));
    // `n0` and `n01` are no sentinels (0 is `dev`; a leading zero), so only
    // the whole literal is bounded.
    let unbounded = format!("n01{}", "!".repeat(MAX_PAYLOAD_SYMBOLS + 1));
    assert!(!resource(&unbounded));
}

/// A recipient case's literal, as `fixtures/account/sora2_claim_recipient_vectors.json`
/// writes it: a string, a re-keying vector's `sora` literal, or a repetition.
fn shared_recipient(recipient: &Value, rekey: &BTreeMap<String, Value>) -> String {
    if let Some(literal) = recipient.as_str() {
        return literal.to_owned();
    }
    if let Some(case) = recipient.get("rekey").and_then(Value::as_str) {
        let entry = &rekey[case];
        return entry.get("retired_i105").map_or_else(
            || text(entry, "i105").to_owned(),
            |literals| text(literals, "sora").to_owned(),
        );
    }
    let count = recipient
        .get("count")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .expect("a count");
    format!(
        "{}{}{}",
        text(recipient, "prefix"),
        text(recipient, "repeat").repeat(count),
        text(recipient, "suffix")
    )
}

/// A resolution as the shared vectors record it.
fn shared_outcome(resolution: Result<&ResolvedRecipient, &TableReview>) -> String {
    match resolution {
        Ok(resolved) => {
            let class = match resolved.recipient {
                ClaimRecipient::Multisig { .. } => "multisig",
                ClaimRecipient::SingleKey(_) => "single",
            };
            format!(
                "pay {class} {}",
                hex::encode(resolved.recipient.id().as_bytes())
            )
        }
        Err(review) => format!("review {}", review_code(review)),
    }
}

/// A recipient outcome of the shared vectors.
fn recorded_outcome(outcome: &Value) -> String {
    match outcome.get("pay") {
        Some(pay) => format!("pay {} {}", text(pay, "class"), text(pay, "new_id_hex")),
        None => format!("review {}", text(outcome, "review")),
    }
}

/// A row resolution of the shared vectors.
fn recorded_resolution(row: &Value) -> String {
    let resolution = row.get("resolution").expect("a resolution");
    match resolution.get("recipient") {
        Some(paid) => format!("pay {} {}", text(paid, "class"), text(paid, "new_id_hex")),
        None => format!("review {}", text(resolution, "review")),
    }
}

/// An asset definition ID of the shared vectors: its UUID bytes in hex.
fn shared_definition(value: &Value, key: &str) -> AssetDefinitionId {
    let uuid = bytes(value, key).try_into().expect("16 bytes");
    AssetDefinitionId::from_uuid_bytes(uuid).expect("a version 4 UUID")
}

fn flag(value: &Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or_else(|| panic!("`{key}` is a boolean"))
}

fn number(value: &Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("`{key}` is an unsigned integer"))
}

/// A table row as this module gives it: identity, exact amount, consumption,
/// holds, payability and resolution.
fn shared_row(row: &RecipientTableEntry) -> String {
    let holds: Vec<&str> = row.holds.iter().map(|hold| hold.code()).collect();
    format!(
        "{} {} amount {} consumed {} holds {holds:?} payable {} {}",
        row.burn.sora2_tx_hash.to_hex(),
        row.burn.burn_index,
        row.burn.amount,
        row.consumed,
        row.payable().is_some(),
        shared_outcome(row.resolution.as_ref())
    )
}

/// A table row as the shared vectors record it.
fn recorded_row(row: &Value) -> String {
    let holds: Vec<&str> = list(row, "holds")
        .iter()
        .map(|hold| hold.as_str().expect("a hold code"))
        .collect();
    format!(
        "{} {} amount {} consumed {} holds {holds:?} payable {} {}",
        text(row, "sora2_tx_hash"),
        number(row, "burn_index"),
        text(row, "amount"),
        flag(row, "consumed"),
        flag(row, "payable"),
        recorded_resolution(row)
    )
}

/// A claim decision as the shared vectors' rows imply it.
fn shared_decision(decision: &ClaimDecision<'_>) -> String {
    match decision {
        ClaimDecision::Pay(paid) => format!(
            "{} amount {}",
            shared_outcome(Ok(&paid.recipient)),
            paid.amount
        ),
        ClaimDecision::ReviewBurn(review) => shared_outcome(Err(review)),
        ClaimDecision::Refuse(ClaimRefusal::Held(hold)) => format!("held {}", hold.code()),
        ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed) => "already claimed".to_owned(),
        other => format!("{other:?}"),
    }
}

/// The decision of a claim of one transaction, from its rows: consumed, then
/// the first hold, then the rows' resolution with the amount paid.
fn recorded_decision(rows: &[&Value]) -> String {
    let row = rows[0];
    if flag(row, "consumed") {
        return "already claimed".to_owned();
    }
    if let Some(hold) = list(row, "holds").first() {
        return format!("held {}", hold.as_str().expect("a hold code"));
    }
    let resolution = recorded_resolution(row);
    if flag(row, "payable") {
        format!("{resolution} amount {}", text(row, "amount"))
    } else {
        resolution
    }
}

/// The shared claim vectors: for every recipient case this module gives the
/// pinned answer; for every burn case its recipient table gives the pinned
/// rows (identity, exact amount, consumption, holds, payability, resolution),
/// a claim of each transaction gets the decision its rows imply, and the
/// evidence for `D` is the digest this module computes.
#[test]
fn the_shared_claim_vectors_hold() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/account/sora2_claim_recipient_vectors.json"
    );
    let text_of = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let shared: Value = norito::json::from_str(&text_of).expect("the shared vectors parse");
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let mut by_id = BTreeMap::new();
    for group in ["positive", "negative", "derived"] {
        for entry in list(&root, group) {
            by_id.insert(text(entry, "case_id").to_owned(), entry.clone());
        }
    }

    let recipients = list(&shared, "recipients");
    assert!(recipients.len() > 100);
    for case in recipients {
        let id = text(case, "case_id");
        let version = case
            .get("version")
            .and_then(Value::as_u64)
            .and_then(ClaimRemarkVersion::from_number)
            .expect(id);
        let literal = shared_recipient(case.get("recipient").expect(id), &by_id);
        let resolution =
            resolve_recipient(version, &literal, &rekey).map_err(TableReview::Recipient);
        assert_eq!(
            shared_outcome(resolution.as_ref()),
            recorded_outcome(case.get("outcome").expect(id)),
            "{id}"
        );
    }

    let checkpoint = number(&shared, "checkpoint");
    let inventory = shared.get("derived_inventory").expect("the evidence for D");
    let evidence = DerivedInventory {
        height: checkpoint,
        count: number(inventory, "count"),
        sha256: bytes(inventory, "sha256")
            .try_into()
            .expect("a SHA-256 digest"),
    };
    assert_eq!(DerivedInventory::of(&rekey, checkpoint), evidence);
    let with_evidence =
        ClaimRekey::attested(&rekey, &evidence, checkpoint).expect("the evidence matches");
    let without_evidence = ClaimRekey::unattested(&rekey);

    let definition = shared_definition(&shared, "network_xor_definition_hex");
    let authorities: BTreeSet<Vec<u8>> = list(&shared, "claim_authorities")
        .iter()
        .map(|id| hex::decode(id.as_str().expect("an ID")).expect("hex"))
        .collect();

    let cases = list(&shared, "burns");
    assert!(cases.len() >= 26);
    for case in cases {
        let id = text(case, "case_id");
        let records: Vec<BurnRemark> = list(case, "burns")
            .iter()
            .map(|entry| BurnRemark {
                sora2_tx_hash: Sora2TxHash::from_hex(text(entry, "sora2_tx_hash")).expect(id),
                burn_index: u32::try_from(number(entry, "burn_index")).expect(id),
                sora2_block: number(entry, "sora2_block"),
                amount: text(entry, "amount").parse().expect(id),
                remark: Arc::new(if entry.get("remark_hex").is_some() {
                    Remark::Unreadable(bytes(entry, "remark_hex"))
                } else {
                    Remark::Claim {
                        version: number(entry, "version"),
                        recipient: shared_recipient(entry.get("recipient").expect(id), &by_id),
                    }
                }),
            })
            .collect();
        let burns = VerifiedBurns::new(&records).expect(id);
        let claims: Vec<CommittedClaim> = list(case, "claims")
            .iter()
            .map(|claim| CommittedClaim {
                height: number(claim, "height"),
                applied: flag(claim, "applied"),
                sora2_tx_hash: text(claim, "sora2_tx_hash").to_owned(),
                recipient_literal: shared_recipient(claim.get("recipient").expect(id), &by_id),
                authority: bytes(claim, "authority_hex"),
                definition: shared_definition(claim, "asset_definition_hex"),
                destination: bytes(claim, "destination_hex"),
                amount: text(claim, "amount").parse().expect(id),
            })
            .collect();
        let later: Vec<CommittedClaim> = claims
            .iter()
            .filter(|claim| claim.height > checkpoint)
            .cloned()
            .collect();
        let store: Vec<ClaimStoreRecord> = list(case, "store")
            .iter()
            .map(|record| ClaimStoreRecord {
                sora2_tx_hash: text(record, "sora2_tx_hash").to_owned(),
                claimed: flag(record, "claimed"),
            })
            .collect();
        let exclusions = PaymentExclusions::new(
            ConsumedBurns::at_checkpoint(&claims, checkpoint, &definition),
            &later,
            &store,
        );
        // Every claim record is a payment, a rejection or listed evidence.
        let listed = |key: &str| {
            let mut found: Vec<CommittedClaim> = list(case, key)
                .iter()
                .map(|at| {
                    let at = usize::try_from(at.as_u64().expect("a position")).expect(id);
                    claims[at].clone()
                })
                .collect();
            found.sort();
            found
        };
        let mut other_assets = exclusions.consumed().other_asset_mints().to_vec();
        other_assets.extend_from_slice(exclusions.other_asset_later_mints());
        assert_eq!(other_assets, listed("other_asset_mints"), "{id}");
        assert_eq!(
            unexpected_authorities(&claims, &definition, &authorities),
            listed("unexpected_authorities"),
            "{id}"
        );
        let claim_rekey = match text(case, "derived") {
            "attested" => &with_evidence,
            "unattested" => &without_evidence,
            other => panic!("{id}: {other}"),
        };
        let rows = list(case, "rows");
        let table: Vec<String> = recipient_table(&burns, &exclusions, claim_rekey)
            .iter()
            .map(shared_row)
            .collect();
        let recorded: Vec<String> = rows.iter().map(recorded_row).collect();
        assert_eq!(table, recorded, "{id}");
        // A claim of each transaction gets the decision its rows imply.
        let mut hashes: Vec<&str> = rows.iter().map(|row| text(row, "sora2_tx_hash")).collect();
        hashes.dedup();
        for hash in hashes {
            let of_hash: Vec<&Value> = rows
                .iter()
                .filter(|row| text(row, "sora2_tx_hash") == hash)
                .collect();
            let decided = decide_claims(&[ask(hash, None)], &burns, &exclusions, claim_rekey);
            assert_eq!(
                shared_decision(&decided[0]),
                recorded_decision(&of_hash),
                "{id} {hash}"
            );
        }
    }
}

/// Second review, B1: a record of SORA 2's history spells its hash one way, so
/// two records of one transaction are never split into an indexed and an
/// unreadable one; a repeated burn or a negative amount refuses the whole
/// history.
#[test]
fn burn_records_have_one_hash_spelling() {
    let hash = Sora2TxHash::from_hex(HASH_HEX).expect("the history's spelling");
    assert_eq!(hash.to_hex(), HASH_HEX);
    assert_eq!(Sora2TxHash::normalize(HASH_HEX), Some(hash));
    assert_eq!(Sora2TxHash::from_bytes(*hash.as_bytes()), hash);
    for refused in [
        format!("0x{HASH_HEX}"),
        format!("0X{HASH_HEX}"),
        HASH_HEX.to_ascii_uppercase(),
        format!(" {HASH_HEX}"),
        format!("{HASH_HEX}\n"),
        HASH_HEX[1..].to_owned(),
        format!("{HASH_HEX}0"),
        format!("g{}", &HASH_HEX[1..]),
        String::new(),
    ] {
        assert_eq!(Sora2TxHash::from_hex(&refused), None, "{refused:?}");
    }

    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let none = only(&consumed_at(&[], CHECKPOINT));
    let rekey = attested(&rekey);
    let first = burn(HASH_HEX, after(1), 1, literal);
    let second = numbered(first.clone(), 1);
    for records in [
        [first.clone(), second.clone()],
        [second.clone(), first.clone()],
    ] {
        let burns = verified(&records);
        assert_eq!(burns.burns(&hash), [first.clone(), second.clone()]);
        for spelling in [HASH_HEX.to_owned(), format!("0x{HASH_HEX}")] {
            assert!(
                matches!(
                    &decide_claims(&[ask(&spelling, None)], &burns, &none, &rekey)[..],
                    [ClaimDecision::ReviewBurn(TableReview::SeveralBurns(2))]
                ),
                "{spelling}"
            );
        }
        let table = recipient_table(&burns, &none, &rekey);
        assert!(table.iter().all(|row| row.payable().is_none()));
    }
    assert_eq!(
        VerifiedBurns::new(&[first.clone(), second.clone(), first.clone()]),
        Err(BurnHistoryError::RepeatedBurn(hash, 0))
    );
    let mut negative = second;
    negative.amount = Numeric::from(-5_i64);
    assert_eq!(
        VerifiedBurns::new(&[first, negative]),
        Err(BurnHistoryError::NegativeAmount(hash, 1))
    );
}

/// Second review, B2: a claim is decided against the current exclusions, not
/// only the consumed set at the checkpoint. An applied claim after the
/// checkpoint, a store record marking the hash claimed (a reservation or a
/// payment) without an applied claim at the checkpoint, and a claimed store
/// record whose hash is unreadable each hold the burn in the claim path and
/// the table; a rejected claim and an unclaimed record hold nothing.
#[test]
fn later_claims_and_store_records_hold_payment() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let first = &list(&root, "positive")[0];
    let literal = nested(first, "retired_i105", "sora");
    let fourth = nth_hash(4);
    let burns = verified(&[
        burn(HASH_HEX, after(1), 1, literal),
        burn(OTHER_HEX, after(2), 1, literal),
        burn(THIRD_HEX, after(3), 1, literal),
        burn(&fourth, after(4), 1, literal),
    ]);
    let rekey = attested(&rekey);
    let at_checkpoint = committed(CHECKPOINT, true, HASH_HEX, first);
    let adopted = adopted_claim(
        CHECKPOINT + 1,
        true,
        &format!("0x{}", OTHER_HEX.to_ascii_uppercase()),
        first,
    );
    let rejected = adopted_claim(CHECKPOINT + 2, false, &fourth, first);
    let committed_claims = [at_checkpoint, adopted.clone(), rejected.clone()];
    let consumed = consumed_at(&committed_claims, CHECKPOINT);
    assert_eq!(consumed.len(), 1);
    let store = [
        ClaimStoreRecord {
            sora2_tx_hash: HASH_HEX.to_owned(),
            claimed: true,
        },
        ClaimStoreRecord {
            sora2_tx_hash: THIRD_HEX.to_ascii_uppercase(),
            claimed: true,
        },
        ClaimStoreRecord {
            sora2_tx_hash: fourth.clone(),
            claimed: false,
        },
    ];
    let exclusions = PaymentExclusions::new(consumed.clone(), &[adopted, rejected], &store);
    assert_eq!(exclusions.consumed(), &consumed);
    let held = |hold| Some(ClaimRefusal::Held(hold));
    assert_eq!(
        claim_refusal(HASH_HEX, &exclusions),
        Some(ClaimRefusal::AlreadyClaimed)
    );
    assert_eq!(
        claim_refusal(OTHER_HEX, &exclusions),
        held(PaymentHold::ClaimedAfterCheckpoint)
    );
    assert_eq!(
        claim_refusal(THIRD_HEX, &exclusions),
        held(PaymentHold::ReservedInStore)
    );
    assert_eq!(claim_refusal(&fourth, &exclusions), None);
    let decide = |hash, exclusions: &PaymentExclusions| {
        decide_claims(&[ask(hash, None)], &burns, exclusions, &rekey).remove(0)
    };
    for (hash, hold) in [
        (OTHER_HEX, PaymentHold::ClaimedAfterCheckpoint),
        (THIRD_HEX, PaymentHold::ReservedInStore),
    ] {
        assert!(
            matches!(
                decide(hash, &exclusions),
                ClaimDecision::Refuse(ClaimRefusal::Held(found)) if found == hold
            ),
            "{hash}"
        );
    }
    assert!(matches!(
        decide(&fourth, &exclusions),
        ClaimDecision::Pay(_)
    ));
    let rows: Vec<(bool, Vec<PaymentHold>, bool)> = recipient_table(&burns, &exclusions, &rekey)
        .iter()
        .map(|row| (row.consumed, row.holds.clone(), row.payable().is_some()))
        .collect();
    assert_eq!(
        rows,
        [
            (true, vec![], false),
            (false, vec![PaymentHold::ClaimedAfterCheckpoint], false),
            (false, vec![PaymentHold::ReservedInStore], false),
            (false, vec![], true),
        ]
    );

    // A claimed store record whose hash the executor does not read may name
    // any burn: every claim waits for reconciliation.
    let unreadable_value = format!("0X{HASH_HEX}");
    let unreadable = PaymentExclusions::new(
        consumed_at(&[], CHECKPOINT),
        &[],
        &[ClaimStoreRecord {
            sora2_tx_hash: unreadable_value.clone(),
            claimed: true,
        }],
    );
    assert_eq!(unreadable.unresolved_store_records(), [unreadable_value]);
    for hash in [HASH_HEX, OTHER_HEX, THIRD_HEX, fourth.as_str()] {
        assert_eq!(
            claim_refusal(hash, &unreadable),
            held(PaymentHold::UnresolvedStoreRecord)
        );
        assert!(matches!(
            decide(hash, &unreadable),
            ClaimDecision::Refuse(ClaimRefusal::Held(PaymentHold::UnresolvedStoreRecord))
        ));
    }
    let unclaimed = PaymentExclusions::new(
        consumed_at(&[], CHECKPOINT),
        &[],
        &[ClaimStoreRecord {
            sora2_tx_hash: "garbage".to_owned(),
            claimed: false,
        }],
    );
    assert!(matches!(
        decide(HASH_HEX, &unclaimed),
        ClaimDecision::Pay(_)
    ));

    // Every hold, in the table's order; a refusal names the first.
    let every = PaymentExclusions::new(
        consumed_at(&[], CHECKPOINT),
        &[adopted_claim(CHECKPOINT + 1, true, HASH_HEX, first)],
        &[
            ClaimStoreRecord {
                sora2_tx_hash: "x".to_owned(),
                claimed: true,
            },
            ClaimStoreRecord {
                sora2_tx_hash: HASH_HEX.to_owned(),
                claimed: true,
            },
        ],
    );
    let hash = Sora2TxHash::from_hex(HASH_HEX).expect("a hash");
    assert_eq!(
        every.holds(&hash),
        [
            PaymentHold::ClaimedAfterCheckpoint,
            PaymentHold::ReservedInStore,
            PaymentHold::UnresolvedStoreRecord,
        ]
    );
    assert_eq!(
        claim_refusal(HASH_HEX, &every),
        held(PaymentHold::ClaimedAfterCheckpoint)
    );
    assert_eq!(
        [
            PaymentHold::ClaimedAfterCheckpoint,
            PaymentHold::ReservedInStore,
            PaymentHold::UnresolvedStoreRecord,
        ]
        .map(PaymentHold::code),
        [
            "claimed_after_height",
            "store_claimed_not_consumed_at_height",
            "store_has_unparseable_claimed_hash",
        ]
    );
}

/// Second review: each request's decision is its own. A wrong stated
/// recipient before the correct one does not keep the burn from being paid, a
/// repeated request for a transaction without a burn gets one answer, and only
/// payments are counted against each other: in every order each burn is paid
/// once, and every other answer is the one the request gets alone.
#[test]
fn decisions_do_not_depend_on_other_requests() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let (alice, bob) = (
        nested(&positives[0], "retired_i105", "sora"),
        nested(&positives[1], "retired_i105", "sora"),
    );
    let burns = verified(&[
        burn(HASH_HEX, after(1), 1, alice),
        burn(OTHER_HEX, after(2), 1, bob),
    ]);
    let none = only(&consumed_at(&[], CHECKPOINT));
    let rekey = attested(&rekey);
    assert!(matches!(
        &decide_claims(
            &[
                ask(HASH_HEX, Some(bob)),
                ask(HASH_HEX, Some(nested(&positives[0], "new_i105", "sora")))
            ],
            &burns,
            &none,
            &rekey
        )[..],
        [
            ClaimDecision::ReviewStatedRecipient { .. },
            ClaimDecision::Pay(_)
        ]
    ));
    assert!(matches!(
        &decide_claims(
            &[ask(THIRD_HEX, None), ask(THIRD_HEX, None)],
            &burns,
            &none,
            &rekey
        )[..],
        [
            ClaimDecision::Refuse(ClaimRefusal::NoBurn),
            ClaimDecision::Refuse(ClaimRefusal::NoBurn)
        ]
    ));
    assert!(matches!(
        &decide_claims(
            &[ask("0xnot", None), ask("0xnot", None)],
            &burns,
            &none,
            &rekey
        )[..],
        [
            ClaimDecision::Refuse(ClaimRefusal::NotAClaimHash),
            ClaimDecision::Refuse(ClaimRefusal::NotAClaimHash)
        ]
    ));

    let upper = format!("0x{}", HASH_HEX.to_ascii_uppercase());
    let requests = [
        ask(HASH_HEX, Some(bob)),
        ask(HASH_HEX, None),
        ask(&upper, Some(nested(&positives[0], "new_i105", "sora"))),
        ask(OTHER_HEX, Some(alice)),
        ask(OTHER_HEX, None),
        ask("0xnot", None),
        ask(THIRD_HEX, None),
        ask(THIRD_HEX, Some(alice)),
    ];
    let summary = |decision: &ClaimDecision<'_>| match decision {
        ClaimDecision::Pay(paid) => format!("pay {}", paid.sora2_tx_hash.to_hex()),
        ClaimDecision::ReviewStatedRecipient { stated, .. } => format!("review {stated}"),
        other => format!("{other:?}"),
    };
    let alone: Vec<String> = requests
        .iter()
        .map(|request| summary(&decide_claims(&[*request], &burns, &none, &rekey)[0]))
        .collect();
    let indices: Vec<usize> = (0..requests.len()).collect();
    for order in orders(&indices) {
        let ordered: Vec<ClaimRequest<'_>> = order.iter().map(|&index| requests[index]).collect();
        let decisions = decide_claims(&ordered, &burns, &none, &rekey);
        let mut paid = BTreeMap::new();
        for (&index, decision) in order.iter().zip(&decisions) {
            let answer = summary(decision);
            if alone[index].starts_with("pay ") {
                assert!(
                    answer == alone[index]
                        || matches!(
                            decision,
                            ClaimDecision::Refuse(ClaimRefusal::RequestedTwice)
                        ),
                    "{order:?}: {index} {answer}"
                );
            } else {
                assert_eq!(answer, alone[index], "{order:?}: {index}");
            }
            if let ClaimDecision::Pay(payment) = decision {
                *paid.entry(payment.sora2_tx_hash).or_insert(0) += 1;
            }
        }
        assert_eq!(paid.len(), 2, "{order:?}");
        assert!(paid.values().all(|&count| count == 1), "{order:?}");
    }
}

/// Second review: a burn is paid only in an amount the network's XOR quantity
/// represents (at most nine fractional digits), exactly as burned; another
/// amount goes to review in the claim path and the table, after the block.
#[test]
fn only_network_xor_quantities_are_paid() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let none = only(&consumed_at(&[], CHECKPOINT));
    let rekey = attested(&rekey);
    let hash = Sora2TxHash::from_hex(HASH_HEX).expect("a hash");
    for (text, scale, pays) in [
        ("0.000000001", 9, true),
        ("123456789012345678901234567890.123456789", 9, true),
        ("1.5", 1, true),
        ("7", 0, true),
        ("0.0000000001", 10, false),
        ("1.000000000000000001", 18, false),
    ] {
        let amount: Numeric = text.parse().expect("a decimal");
        assert_eq!(amount.scale(), scale, "{text}");
        let mut record = burn(HASH_HEX, after(1), 1, literal);
        record.amount = amount.clone();
        let burns = verified(&[record]);
        let decision = decide_claims(&[ask(HASH_HEX, None)], &burns, &none, &rekey).remove(0);
        let table = recipient_table(&burns, &none, &rekey);
        assert_eq!(table[0].burn.amount, amount, "{text}");
        if pays {
            match decision {
                ClaimDecision::Pay(paid) => {
                    assert_eq!(paid.amount.to_string(), text);
                    assert_eq!(paid.amount.as_quantity().as_numeric(), &amount);
                }
                other => panic!("{text}: {other:?}"),
            }
            assert!(table[0].payable().is_some(), "{text}");
        } else {
            assert!(
                matches!(
                    decision,
                    ClaimDecision::ReviewBurn(TableReview::AmountNotXorQuantity(found))
                        if found == scale
                ),
                "{text}: {decision:?}"
            );
            assert!(
                matches!(
                    table[0].resolution,
                    Err(TableReview::AmountNotXorQuantity(found)) if found == scale
                ),
                "{text}"
            );
            assert!(table[0].payable().is_none(), "{text}");
        }
    }
    // An invalid amount is reviewed before an unknown remark version.
    let mut unknown = burn(HASH_HEX, after(1), 9, literal);
    unknown.amount = "0.0000000001".parse().expect("a decimal");
    assert!(matches!(
        burn_resolution(&unknown, 1, CHECKPOINT, &rekey),
        Err(TableReview::AmountNotXorQuantity(10))
    ));
    // A negative amount is no burn of SORA 2's history.
    let mut negative = burn(HASH_HEX, after(1), 1, literal);
    negative.amount = Numeric::from(-5_i64);
    assert_eq!(
        VerifiedBurns::new(&[negative]),
        Err(BurnHistoryError::NegativeAmount(hash, 0))
    );
    // The block is reviewed before the amount.
    let mut early = burn(HASH_HEX, RESERVATION_START_BLOCK - 1, 1, literal);
    early.amount = "0.0000000001".parse().expect("a decimal");
    assert!(matches!(
        &decide_claims(&[ask(HASH_HEX, None)], &verified(&[early]), &none, &rekey)[..],
        [ClaimDecision::ReviewBurn(
            TableReview::BeforeReservationStart(_)
        )]
    ));
}

/// Second review: the rows of one transaction follow the burn index, as in
/// `scripts/sora2_claim_recipient_table.py`, whatever their recipients and
/// the input order.
#[test]
fn same_hash_rows_follow_the_burn_index() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let positives = list(&root, "positive");
    let (one, two) = (
        nested(&positives[0], "retired_i105", "sora"),
        nested(&positives[1], "retired_i105", "sora"),
    );
    // Burn 0 names the recipient that sorts last.
    let (low, high) = if one < two { (one, two) } else { (two, one) };
    let records = [
        burn(HASH_HEX, after(1), 1, high),
        numbered(burn(HASH_HEX, after(1), 1, low), 1),
        burn(OTHER_HEX, after(0), 1, low),
    ];
    for order in orders(&records) {
        let table = table_of(&order, &consumed_at(&[], CHECKPOINT), &rekey);
        let rows: Vec<(String, u32, &str)> = table
            .iter()
            .map(|row| {
                (
                    row.burn.sora2_tx_hash.to_hex(),
                    row.burn.burn_index,
                    literal_of(&row.burn.remark),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (OTHER_HEX.to_owned(), 0, low),
                (HASH_HEX.to_owned(), 0, high),
                (HASH_HEX.to_owned(), 1, low),
            ]
        );
    }
}

/// Second review: a version 1 literal is bounded before its surrounding
/// whitespace is examined, the whitespace counting toward the bound, as in
/// `scripts/sora2_claim_recipient_table.py`; version 2's parser bounds its
/// literals after the whitespace check.
#[test]
fn version_1_length_is_checked_before_whitespace() {
    use super::remark_v1::MAX_PAYLOAD_SYMBOLS;

    let rekey = AdoptionRekey::new();
    let bound = MAX_PAYLOAD_SYMBOLS;
    for literal in [
        format!("sora{} ", "2".repeat(bound)),
        format!(" sora{}", "2".repeat(bound + 2)),
        format!("{}\n", "x".repeat(bound + 6)),
    ] {
        assert!(
            matches!(
                resolve_recipient(ClaimRemarkVersion::V1, &literal, &rekey),
                Err(RecipientReview::RetiredLiteral(error)) if error.is_resource_limit()
            ),
            "{}",
            literal.len()
        );
    }
    for literal in [
        format!("sora{} ", "2".repeat(bound - 1)),
        format!(" sora{}", "2".repeat(bound + 1)),
    ] {
        assert!(
            matches!(
                resolve_recipient(ClaimRemarkVersion::V1, &literal, &rekey),
                Err(RecipientReview::Literal(
                    LiteralReview::SurroundingWhitespace
                ))
            ),
            "{}",
            literal.len()
        );
    }
    assert!(matches!(
        resolve_recipient(
            ClaimRemarkVersion::V2,
            &format!("sora{} ", "2".repeat(bound + 1)),
            &rekey
        ),
        Err(RecipientReview::Literal(
            LiteralReview::SurroundingWhitespace
        ))
    ));
}

/// Second review, F3: a version 1 recipient is paid only with evidence that
/// the table's `D` is the complete derived inventory at the checkpoint. Without
/// it (an empty `D` included) a version 1 recipient goes to review and a
/// version 2 recipient is paid; evidence that does not match the table is
/// refused.
#[test]
fn version_1_recipients_need_derived_inventory_evidence() {
    use sha2::{Digest as _, Sha256};

    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let empty = AdoptionRekey::new();
    let derived = &list(&root, "derived")[0];
    let positive = &list(&root, "positive")[0];
    let none = only(&consumed_at(&[], CHECKPOINT));
    let burns = verified(&[
        burn(
            HASH_HEX,
            after(1),
            1,
            nested(derived, "retired_i105", "sora"),
        ),
        burn(
            OTHER_HEX,
            after(2),
            1,
            nested(positive, "retired_i105", "sora"),
        ),
        burn(THIRD_HEX, after(3), 2, nested(positive, "new_i105", "sora")),
    ]);
    let codes = |claim_rekey: &ClaimRekey<'_>| -> Vec<String> {
        recipient_table(&burns, &none, claim_rekey)
            .iter()
            .map(|row| match row.payable() {
                Some(_) => "pay".to_owned(),
                None => review_code(row.resolution.as_ref().expect_err("reviewed")),
            })
            .collect()
    };
    let unattested = "derived_inventory_unattested";
    assert_eq!(
        codes(&ClaimRekey::unattested(&empty)),
        [unattested, unattested, "pay"]
    );
    assert_eq!(
        codes(&ClaimRekey::unattested(&rekey)),
        ["derived_account", unattested, "pay"]
    );
    assert_eq!(codes(&attested(&rekey)), ["derived_account", "pay", "pay"]);
    assert!(!ClaimRekey::unattested(&rekey).is_attested());
    assert!(attested(&rekey).is_attested());
    for hash in [HASH_HEX, OTHER_HEX] {
        assert!(matches!(
            &decide_claims(
                &[ask(hash, None)],
                &burns,
                &none,
                &ClaimRekey::unattested(&empty)
            )[..],
            [ClaimDecision::ReviewBurn(
                TableReview::DerivedInventoryUnattested
            )]
        ));
    }

    // The evidence is D's count and digest at the checkpoint, which
    // `scripts/sora2_claim_recipient_table.py` computes the same way.
    let evidence = DerivedInventory::of(&rekey, CHECKPOINT);
    assert_eq!(evidence.height, CHECKPOINT);
    assert_eq!(
        evidence.count,
        u64::try_from(list(&root, "derived").len()).expect("a small count")
    );
    assert_eq!(
        hex::encode(evidence.sha256),
        "70c816b3b0c882cb267ba63869671f0c4bd9f0de4aad4522ebc6fccf907dec41"
    );
    let nothing: [u8; 32] = Sha256::digest(DERIVED_INVENTORY_DOMAIN).into();
    assert_eq!(DerivedInventory::of(&empty, CHECKPOINT).sha256, nothing);
    assert_eq!(DerivedInventory::of(&empty, CHECKPOINT).count, 0);
    let mut flipped = evidence;
    flipped.sha256[0] ^= 1;
    let mut counted = evidence;
    counted.count += 1;
    let mut elsewhere = evidence;
    elsewhere.height += 1;
    for (table, wrong) in [
        (&rekey, flipped),
        (&rekey, counted),
        (&rekey, elsewhere),
        (&rekey, DerivedInventory::of(&empty, CHECKPOINT)),
        (&empty, evidence),
    ] {
        let mismatch = ClaimRekey::attested(table, &wrong, CHECKPOINT).expect_err("refused");
        assert_eq!(mismatch.evidence, wrong);
        assert_eq!(mismatch.actual, DerivedInventory::of(table, CHECKPOINT));
        assert_eq!(mismatch.checkpoint, CHECKPOINT);
    }
}

/// A digest at another checkpoint cannot authorize even a correctly decoded
/// version 1 recipient. A version 2 literal has no dependency on D.
#[test]
fn claim_checkpoint_must_match_derived_evidence() {
    let root = vectors();
    let first = &list(&root, "positive")[0];
    let rekey = rekey_with_derived(&root);
    let burns = verified(&[
        burn(HASH_HEX, after(1), 1, nested(first, "retired_i105", "sora")),
        burn(OTHER_HEX, after(2), 2, nested(first, "new_i105", "sora")),
    ]);
    let exclusions = only(&consumed_at(&[], CHECKPOINT + 1));
    let stale = attested(&rekey);
    let rows = recipient_table(&burns, &exclusions, &stale);
    assert!(matches!(
        rows[0].resolution,
        Err(TableReview::DerivedInventoryUnattested)
    ));
    assert!(rows[0].payable().is_none());
    assert!(rows[1].payable().is_some());
    let requests = [ask(HASH_HEX, None), ask(OTHER_HEX, None)];
    assert!(matches!(
        &decide_claims(&requests, &burns, &exclusions, &stale)[..],
        [
            ClaimDecision::ReviewBurn(TableReview::DerivedInventoryUnattested),
            ClaimDecision::Pay(_)
        ]
    ));
}

/// Unreadable applied metadata can conceal a payment on either side of H.
/// Never invent a consumed key or lose the mint. Rejected claims hold nothing.
#[test]
fn claim_unreadable_applied_hash_holds_every_burn() {
    let root = vectors();
    let first = &list(&root, "positive")[0];
    let rekey = rekey_with_derived(&root);
    let burns = verified(&[
        burn(HASH_HEX, after(1), 1, nested(first, "retired_i105", "sora")),
        burn(OTHER_HEX, after(2), 2, nested(first, "new_i105", "sora")),
    ]);
    for height in [CHECKPOINT, CHECKPOINT + 1] {
        for applied in [false, true] {
            let hash = format!("0X{HASH_HEX}");
            let claims = [if height > CHECKPOINT {
                adopted_claim(height, applied, &hash, first)
            } else {
                committed(height, applied, &hash, first)
            }];
            let at = consumed_at(&claims, CHECKPOINT)
                .carry(&rekey)
                .expect("carry");
            let later = if height > CHECKPOINT {
                &claims[..]
            } else {
                &[]
            };
            let exclusions = PaymentExclusions::new(at, later, &[]);
            assert!(exclusions.consumed().is_empty());
            let unreadable = if height > CHECKPOINT {
                exclusions.unreadable_later_claims()
            } else {
                exclusions.consumed().unreadable_claims()
            };
            if applied {
                assert_eq!(unreadable, &claims);
            } else {
                assert!(unreadable.is_empty());
            }
            for row in recipient_table(&burns, &exclusions, &attested(&rekey)) {
                let hash = row.burn.sora2_tx_hash.to_hex();
                assert!(!row.consumed);
                assert_eq!(row.payable().is_none(), applied, "{height} {hash}");
                assert_eq!(claim_refusal(&hash, &exclusions).is_some(), applied);
                let decision =
                    decide_claims(&[ask(&hash, None)], &burns, &exclusions, &attested(&rekey));
                assert_eq!(
                    matches!(decision[0], ClaimDecision::Refuse(ClaimRefusal::Held(_))),
                    applied
                );
            }
        }
    }
}

/// Distinct eligible requests for the same burn get the same individual
/// answers in all six permutations, even if a padded spelling sorts first.
#[test]
fn claim_duplicate_choice_is_independent_of_request_order() {
    let root = vectors();
    let first = &list(&root, "positive")[0];
    let literal = nested(first, "retired_i105", "sora");
    let rekey = rekey_with_derived(&root);
    let burns = verified(&[burn(HASH_HEX, after(1), 1, literal)]);
    let exclusions = only(&consumed_at(&[], CHECKPOINT));
    let other = format!(" 0x{}", HASH_HEX.to_ascii_uppercase());
    let requests = [
        ask(HASH_HEX, None),
        ask(HASH_HEX, Some(nested(first, "new_i105", "sora"))),
        ask(&other, None),
    ];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let batch = order.map(|i| requests[i]);
        let decisions = decide_claims(&batch, &burns, &exclusions, &attested(&rekey));
        for (i, decision) in order.into_iter().zip(decisions) {
            if i == 0 {
                assert!(matches!(decision, ClaimDecision::Pay(_)), "{order:?}");
            } else {
                assert!(
                    matches!(
                        decision,
                        ClaimDecision::Refuse(ClaimRefusal::RequestedTwice)
                    ),
                    "{order:?}"
                );
            }
        }
    }
}

/// Repeated incorrect requests can share an arbitrarily long literal. Each
/// review must retain the original evidence without copying its bytes.
#[test]
fn reviews_borrow_the_shared_stated_recipient() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let burns = verified(&[burn(HASH_HEX, after(1), 1, literal)]);
    let exclusions = only(&consumed_at(&[], CHECKPOINT));
    let wrong = "x".repeat(4 * remark_v1::MAX_PAYLOAD_SYMBOLS);
    let requests = [ask(HASH_HEX, Some(&wrong)); 64];
    let decisions = decide_claims(&requests, &burns, &exclusions, &attested(&rekey));
    assert_eq!(decisions.len(), requests.len());
    let original = &burns.burns(&Sora2TxHash::from_hex(HASH_HEX).expect("a hash"))[0].remark;
    for decision in decisions {
        let ClaimDecision::ReviewStatedRecipient { stated, remark } = decision else {
            panic!("a wrong recipient must go to review");
        };
        assert_eq!(stated.len(), wrong.len());
        assert_eq!(stated.as_ptr(), wrong.as_ptr());
        assert_eq!(literal_of(&remark), literal);
        assert!(Arc::ptr_eq(&remark, original));
    }
}

/// History, the verified index and a resource review keep one allocation
/// for the entire version 1 remark, including the over-limit suffix.
#[test]
fn oversized_burn_evidence_is_shared_through_the_table() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = format!("n1{}", "!".repeat(remark_v1::MAX_PAYLOAD_SYMBOLS + 1));
    let history = [burn(HASH_HEX, after(1), 1, &literal)];
    let burns = verified(&history);
    let indexed = &burns.burns(&history[0].sora2_tx_hash)[0];
    let exclusions = only(&consumed_at(&[], CHECKPOINT));
    let rows = recipient_table(&burns, &exclusions, &attested(&rekey));
    let row = &rows[0];
    assert_eq!(
        review_code(row.resolution.as_ref().expect_err("oversized recipient")),
        "retired:resource_limit"
    );
    assert!(row.payable().is_none());
    assert_eq!(literal_of(&row.burn.remark), literal);
    assert!(Arc::ptr_eq(&indexed.remark, &history[0].remark));
    assert!(Arc::ptr_eq(&row.burn.remark, &indexed.remark));
}

/// The burns, the exact entitlement and the stranger's mint of D1: any account
/// can mint its own asset and attach Alice's burn hash.
struct Stranger {
    rekey: AdoptionRekey,
    burns: VerifiedBurns,
    mint: fn(u64, &str, &Value) -> CommittedClaim,
    alice: Value,
}

fn stranger() -> Stranger {
    fn mint(height: u64, hash: &str, alice: &Value) -> CommittedClaim {
        let base = if height > CHECKPOINT {
            adopted_claim(height, true, hash, alice)
        } else {
            committed(height, true, hash, alice)
        };
        CommittedClaim {
            authority: vec![0x66; 36],
            definition: asset(2),
            ..base
        }
    }
    let root = vectors();
    let alice = list(&root, "positive")[0].clone();
    let literal = nested(&alice, "retired_i105", "sora");
    Stranger {
        rekey: rekey_with_derived(&root),
        burns: verified(&[
            burn(HASH_HEX, after(1), 1, literal),
            burn(OTHER_HEX, after(2), 2, nested(&alice, "new_i105", "sora")),
        ]),
        mint,
        alice,
    }
}

/// The exclusions of `claims`, split at [`CHECKPOINT`] as their readers do.
fn split(claims: &[CommittedClaim], rekey: &AdoptionRekey) -> PaymentExclusions {
    let later: Vec<CommittedClaim> = claims
        .iter()
        .filter(|claim| claim.height > CHECKPOINT)
        .cloned()
        .collect();
    let consumed = consumed_at(claims, CHECKPOINT)
        .carry(rekey)
        .expect("every payment's destination maps");
    PaymentExclusions::new(consumed, &later, &[])
}

/// D1: only a mint of the pinned network XOR pays a burn. A stranger's mint of
/// another asset to Alice, with her burn hash and her exact amount or another
/// one, on either side of the checkpoint, neither consumes nor holds her burn.
/// It stays in the evidence, even when `R` refuses its destination.
#[test]
fn another_assets_mint_neither_consumes_nor_holds_a_burn() {
    let Stranger {
        rekey,
        burns,
        mint,
        alice,
    } = stranger();
    let hash = Sora2TxHash::from_hex(HASH_HEX).expect("a hash");
    let exact = burns.burns(&hash)[0].amount.clone();
    let invalid = vec![0xFF; 5];
    assert!(rekey.rekey(&invalid).is_err());
    for height in [CHECKPOINT, CHECKPOINT + 1] {
        for amount in [exact.clone(), Numeric::from(1_u32)] {
            for destination in [bytes(&alice, "retired_id_hex"), invalid.clone()] {
                let claims = [CommittedClaim {
                    amount: amount.clone(),
                    destination,
                    ..mint(height, HASH_HEX, &alice)
                }];
                let exclusions = split(&claims, &rekey);
                assert!(exclusions.consumed().is_empty());
                assert_eq!(claim_refusal(HASH_HEX, &exclusions), None);
                let (at, later) = (
                    exclusions.consumed().other_asset_mints(),
                    exclusions.other_asset_later_mints(),
                );
                let (kept, empty) = if height > CHECKPOINT {
                    (later, at)
                } else {
                    (at, later)
                };
                assert_eq!(kept, &claims);
                assert!(empty.is_empty());
                let rows = recipient_table(&burns, &exclusions, &attested(&rekey));
                assert!(
                    rows.iter().all(|row| !row.consumed
                        && row.holds.is_empty()
                        && row.payable().is_some())
                );
                assert!(verify_consumed(&rows, &exclusions));
                let decision = decide_claims(
                    &[ask(HASH_HEX, None)],
                    &burns,
                    &exclusions,
                    &attested(&rekey),
                )
                .remove(0);
                let ClaimDecision::Pay(payment) = decision else {
                    panic!("{height}: Alice's burn must stay payable: {decision:?}");
                };
                assert_eq!(payment.amount.to_string(), exact.to_string());
            }
        }
    }
    // Beside the real payment it does not count as a second one.
    let paid = CommittedClaim {
        amount: exact.clone(),
        ..committed(CHECKPOINT, true, HASH_HEX, &alice)
    };
    let foreign = CommittedClaim {
        amount: exact,
        ..mint(CHECKPOINT, HASH_HEX, &alice)
    };
    let exclusions = split(&[foreign, paid], &rekey);
    assert_eq!(exclusions.consumed().claims(&hash).len(), 1);
    assert_eq!(
        exclusions.consumed().claims(&hash)[0].authority,
        claim_signer()
    );
    assert!(exclusions.consumed().claimed_more_than_once().is_empty());
    let rows = recipient_table(&burns, &exclusions, &attested(&rekey));
    assert!(verify_consumed(&rows, &exclusions));
}

/// D1: an unreadable hash can conceal a payment only when the mint is XOR.
#[test]
fn another_assets_mint_with_an_unreadable_hash_holds_nothing() {
    let Stranger {
        rekey,
        burns,
        mint,
        alice,
    } = stranger();
    for value in [format!("0X{HASH_HEX}"), "unknown".to_owned(), String::new()] {
        let claims = [
            mint(CHECKPOINT, &value, &alice),
            mint(CHECKPOINT + 1, &value, &alice),
        ];
        let exclusions = split(&claims, &rekey);
        assert!(exclusions.consumed().unreadable_claims().is_empty());
        assert!(exclusions.unreadable_later_claims().is_empty());
        assert_eq!(exclusions.consumed().other_asset_mints(), &claims[..1]);
        assert_eq!(exclusions.other_asset_later_mints(), &claims[1..]);
        for hash in [HASH_HEX, OTHER_HEX] {
            assert_eq!(claim_refusal(hash, &exclusions), None, "{value:?}");
        }
        let rows = recipient_table(&burns, &exclusions, &attested(&rekey));
        assert!(rows.iter().all(|row| row.payable().is_some()));
    }
}

/// An XOR mint signed by an account outside the approved claim signers is
/// still a payment, and is reported.
#[test]
fn an_xor_mint_by_an_unexpected_authority_still_counts_and_is_reported() {
    let Stranger {
        rekey, mint, alice, ..
    } = stranger();
    let by_stranger = |height, hash| CommittedClaim {
        definition: xor(),
        ..mint(height, hash, &alice)
    };
    let claims = [
        by_stranger(CHECKPOINT + 1, OTHER_HEX),
        by_stranger(CHECKPOINT, HASH_HEX),
        committed(CHECKPOINT, true, THIRD_HEX, &alice),
        mint(CHECKPOINT, THIRD_HEX, &alice),
        CommittedClaim {
            applied: false,
            ..by_stranger(CHECKPOINT, THIRD_HEX)
        },
    ];
    let exclusions = split(&claims, &rekey);
    assert_eq!(
        claim_refusal(HASH_HEX, &exclusions),
        Some(ClaimRefusal::AlreadyClaimed)
    );
    assert_eq!(
        claim_refusal(OTHER_HEX, &exclusions),
        Some(ClaimRefusal::Held(PaymentHold::ClaimedAfterCheckpoint))
    );
    let approved = BTreeSet::from([claim_signer()]);
    assert_eq!(
        unexpected_authorities(&claims, &xor(), &approved),
        [claims[1].clone(), claims[0].clone()]
    );
    // Without an approved list every XOR payment is reported. None is refused.
    assert_eq!(
        unexpected_authorities(&claims, &xor(), &BTreeSet::new()).len(),
        3
    );
}

/// D8: a verified burn whose remark cannot be read is a review row beside the
/// other burns of its batch, never a transaction without a burn.
#[test]
fn an_unreadable_remark_is_reviewed_not_missing() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let literal = nested(&list(&root, "positive")[0], "retired_i105", "sora");
    let good = burn(HASH_HEX, after(1), 1, literal);
    let none = only(&consumed_at(&[], CHECKPOINT));
    let decide = |burns: &[BurnRemark], hash| {
        decide_claims(
            &[ask(hash, None)],
            &verified(burns),
            &none,
            &attested(&rekey),
        )
        .remove(0)
    };
    for remark in [&b"not json"[..], b"\xff\x00", b""] {
        let bad = unreadable(burn(OTHER_HEX, after(2), 1, literal), remark);
        let burns = [good.clone(), bad.clone()];
        let rows = recipient_table(&verified(&burns), &none, &attested(&rekey));
        assert_eq!(rows.len(), 2);
        assert!(rows[0].payable().is_some());
        assert_eq!(rows[1].burn, bad);
        assert!(rows[1].payable().is_none());
        assert_eq!(
            review_code(rows[1].resolution.as_ref().expect_err("a review")),
            "remark"
        );
        assert!(matches!(decide(&burns, HASH_HEX), ClaimDecision::Pay(_)));
        assert!(matches!(
            decide(&burns, OTHER_HEX),
            ClaimDecision::ReviewBurn(TableReview::UnreadableRemark)
        ));
        // It counts in its transaction, and earlier reviews come first.
        let shared = [good.clone(), unreadable(numbered(good.clone(), 1), remark)];
        assert!(matches!(
            decide(&shared, HASH_HEX),
            ClaimDecision::ReviewBurn(TableReview::SeveralBurns(2))
        ));
        let early = [unreadable(
            burn(HASH_HEX, RESERVATION_START_BLOCK - 1, 1, literal),
            remark,
        )];
        assert!(matches!(
            decide(&early, HASH_HEX),
            ClaimDecision::ReviewBurn(TableReview::BeforeReservationStart(_))
        ));
        let mut zero = [bad];
        zero[0].amount = Numeric::from(0_u32);
        assert!(matches!(
            decide(&zero, OTHER_HEX),
            ClaimDecision::ReviewBurn(TableReview::ZeroAmount)
        ));
    }
}
