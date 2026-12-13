//! Whole-intent withdrawal classification at the file wallet (CX1ax sections 1-2, CX1ay
//! sections 1-3): every ordinal must be present, only a complete set of this invocation's own
//! markers replays, mixed, bound, completed or foreign sets publish nothing, the disposition
//! binds each of its inputs independently, the custody lock fences the call, and withdrawn
//! rows keep their never-bound terminal shape. The fresh release itself needs verified
//! selected contexts and is exercised over the one-call operation
//! (`one_call_abort/preflight/withdraw.rs`); these invocations carry none, so a complete
//! pending set is refused at reauthentication or at the decision, after every whole-intent
//! guard has passed.

use super::*;
use crate::{PrivateSettlementPreflightRefusalCause, PrivateSettlementWithdrawalReceipt};
use iroha_data_model::nexus::PrivateSettlementCapsulePaddingV1;

const REQUEST: Digest32 = [0x51; 32];
const ROUND: Digest32 = [0x52; 32];
const CUT: Digest32 = [0x53; 32];

fn index_bytes(wallet: &FilePrivateSettlementWallet) -> Vec<u8> {
    std::fs::read(wallet.directory.path().join(STATE_NAME)).unwrap()
}

// The fixture intent with a third leg on its own data space: three ordinals for the
// first/middle/last cases (CX1ay section 2).
fn three_leg_intent() -> (
    PrivateSettlementProofIntentV1,
    Vec<PrivateSettlementBusinessTerms>,
) {
    let (intent, terms, _, _) = original();
    let mut legs = intent.legs.clone();
    let mut third = legs.last().unwrap().clone();
    third.ordinal = u8::try_from(legs.len()).unwrap();
    third.route.dataspace_id = u64::MAX.into();
    legs.push(third);
    let intent = PrivateSettlementProofIntentV1::new(
        intent.network_id,
        intent.authority_context_height,
        intent.expiry_height,
        intent.sponsor().clone(),
        intent.sponsor_policy().expect("bound sponsor").cloned(),
        intent.public_fee_intent.clone(),
        intent.reimbursement_terms_commitment,
        intent.reimbursement_leg_ordinal,
        legs,
    )
    .unwrap();
    assert_eq!(intent.legs.len(), 3);
    let terms = vec![terms; 3];
    (intent, terms)
}

// A pending never-bound row of `ordinal` whose inner ciphertexts are opaque: it passes every
// whole-intent guard and is refused at reauthentication.
fn pending_row(
    wallet: &FilePrivateSettlementWallet,
    intent: &PrivateSettlementProofIntentV1,
    ordinal: u8,
) -> Reservation {
    let seed = 0x70 + ordinal * 4;
    let mut row = Reservation {
        id: reservation_id(intent, ordinal).unwrap(),
        terms: [seed; 32],
        original: [seed + 1; 32],
        input_ids: vec![Hash::new([seed + 2])],
        round: None,
        completion: None,
        pending: None,
    };
    row.pending = Some(Pending {
        opening: wallet.encrypt(&row, "opening", b"opaque-opening").unwrap(),
        authorization: wallet
            .encrypt(&row, "authorization", b"opaque-native-codec")
            .unwrap(),
    });
    row
}

// `row` withdrawn under `marker`, in the exact shape the wallet publishes.
fn withdrawn(mut row: Reservation, marker: Withdrawal) -> Reservation {
    row.pending = None;
    row.input_ids.clear();
    row.completion = Some(Completion::Withdrawn(marker));
    row
}

fn marker_of(receipt: &PrivateSettlementWithdrawalReceipt) -> Withdrawal {
    let decision = receipt.decision();
    Withdrawal {
        disposition: receipt.disposition(),
        cause: WithdrawalCause::stored(decision.cause()),
        failing_ordinal: decision.failing_ordinal(),
        class: decision.class(),
    }
}

fn decision(
    cause: PrivateSettlementPreflightRefusalCause,
    failing_ordinal: u8,
    class: PrivateSettlementCapsulePaddingV1,
) -> crate::PrivateSettlementWithdrawalDecision {
    crate::PrivateSettlementWithdrawalDecision {
        cause,
        failing_ordinal,
        class,
    }
}

fn publish_rows(wallet: &FilePrivateSettlementWallet, mut rows: Vec<Reservation>) -> Vec<u8> {
    rows.sort_by_key(|row| row.id);
    let lock = wallet.writer().unwrap();
    let exists = wallet.load().unwrap().1;
    wallet
        .publish(
            &lock,
            exists,
            &State {
                inputs: ReservationIndex { reservations: rows },
                ..State::default()
            },
        )
        .unwrap();
    index_bytes(wallet)
}

fn custody_error(
    result: std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>,
) -> Error {
    match result {
        Err(OneCallPrivateSettlementError::WalletCustody(error)) => error,
        other => panic!("expected a wallet custody refusal, got {other:?}"),
    }
}

/// CX1ay section 2, reduction (i): with a three-leg intent, a missing first, middle or last
/// ordinal is `Missing` and publishes nothing, for a pending set and for a marker set. The
/// complete twins pass the ordinal guard: the complete pending set reaches reauthentication
/// (refused there on its opaque material) and the complete marker set replays its receipt.
#[test]
fn every_ordinal_of_the_intent_is_required_before_any_release_or_replay() {
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let (intent, terms) = three_leg_intent();
    let withdrawal =
        PrivateSettlementWithdrawal::for_store_tests(REQUEST, &intent, &terms, ROUND, CUT);
    let rows = (0_u8..3)
        .map(|ordinal| pending_row(&wallet, &intent, ordinal))
        .collect::<Vec<_>>();

    for missing in 0..3 {
        let mut partial = rows.clone();
        partial.remove(missing);
        let before = publish_rows(&wallet, partial);
        assert!(
            matches!(
                custody_error(PrivateSettlementWallet::withdraw_refused(
                    &wallet,
                    &withdrawal
                )),
                Error::Missing
            ),
            "pending ordinal {missing}"
        );
        assert_eq!(index_bytes(&wallet), before, "pending ordinal {missing}");
    }
    let before = publish_rows(&wallet, rows.clone());
    assert!(matches!(
        custody_error(PrivateSettlementWallet::withdraw_refused(
            &wallet,
            &withdrawal
        )),
        Error::Binding
    ));
    assert_eq!(index_bytes(&wallet), before);

    let identities = rows.iter().map(original_identity).collect::<Vec<_>>();
    let receipt = withdrawal
        .issue(
            decision(
                PrivateSettlementPreflightRefusalCause::CapsuleFit,
                1,
                PrivateSettlementCapsulePaddingV1::KiB16,
            ),
            &identities,
        )
        .unwrap();
    let markers = rows
        .iter()
        .map(|row| withdrawn(row.clone(), marker_of(&receipt)))
        .collect::<Vec<_>>();
    for missing in 0..3 {
        let mut partial = markers.clone();
        partial.remove(missing);
        let before = publish_rows(&wallet, partial);
        assert!(
            matches!(
                custody_error(PrivateSettlementWallet::withdraw_refused(
                    &wallet,
                    &withdrawal
                )),
                Error::Missing
            ),
            "marker ordinal {missing}"
        );
        assert_eq!(index_bytes(&wallet), before, "marker ordinal {missing}");
    }
    let before = publish_rows(&wallet, markers);
    assert_eq!(
        PrivateSettlementWallet::withdraw_refused(&wallet, &withdrawal).unwrap(),
        receipt
    );
    assert_eq!(index_bytes(&wallet), before, "a replay publishes nothing");
}

/// Exactly two whole-intent states proceed. Mixed withdrawn/pending sets in either order,
/// a bound row, consumed or aborted rows, and complete marker sets of another request,
/// round, cut, cause, leg, class or set of originals, or with a leg outside the intent, all
/// publish nothing. Every case has the eligible twin of the previous test.
#[test]
fn only_a_complete_set_of_this_invocations_markers_replays() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    use PrivateSettlementPreflightRefusalCause::{CapsuleFit, ExcludedClass};
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let (intent, terms) = three_leg_intent();
    let withdrawal =
        PrivateSettlementWithdrawal::for_store_tests(REQUEST, &intent, &terms, ROUND, CUT);
    let rows = (0_u8..3)
        .map(|ordinal| pending_row(&wallet, &intent, ordinal))
        .collect::<Vec<_>>();
    let identities = rows.iter().map(original_identity).collect::<Vec<_>>();
    let own = withdrawal
        .issue(decision(ExcludedClass, 2, KiB64), &identities)
        .unwrap();
    let marked = |receipt: &PrivateSettlementWithdrawalReceipt| {
        rows.iter()
            .map(|row| withdrawn(row.clone(), marker_of(receipt)))
            .collect::<Vec<_>>()
    };
    let refuses = |set: Vec<Reservation>, expected: fn(&Error) -> bool, case: &str| {
        let before = publish_rows(&wallet, set);
        let error = custody_error(PrivateSettlementWallet::withdraw_refused(
            &wallet,
            &withdrawal,
        ));
        assert!(expected(&error), "{case}: {error:?}");
        assert_eq!(index_bytes(&wallet), before, "{case}");
    };
    let is_withdrawn: fn(&Error) -> bool = |error| matches!(error, Error::Withdrawn);

    // Mixed sets, the marker first and last.
    let mut mixed = marked(&own);
    mixed[2] = rows[2].clone();
    refuses(mixed, is_withdrawn, "marker then pending");
    let mut mixed = rows.clone();
    mixed[2] = withdrawn(rows[2].clone(), marker_of(&own));
    refuses(mixed, is_withdrawn, "pending then marker");
    // Bound, consumed and aborted siblings.
    let mut bound = rows.clone();
    bound[1].round = Some([0x5E; 32]);
    refuses(
        bound,
        |error| matches!(error, Error::Binding),
        "bound sibling",
    );
    let mut consumed = rows.clone();
    consumed[1].round = Some([0x5E; 32]);
    consumed[1].pending = None;
    consumed[1].completion = Some(Completion::Consumed([0x5F; 32]));
    refuses(
        consumed,
        |error| matches!(error, Error::Consumed),
        "consumed",
    );
    let mut aborted = rows.clone();
    aborted[1].round = Some([0x5E; 32]);
    aborted[1].pending = None;
    aborted[1].input_ids.clear();
    aborted[1].completion = Some(Completion::Aborted([0x5F; 32]));
    refuses(aborted, |error| matches!(error, Error::Aborted), "aborted");

    // Complete sets of other invocations' markers, one input varied at a time.
    let other = |request, round, cut| {
        PrivateSettlementWithdrawal::for_store_tests(request, &intent, &terms, round, cut)
            .issue(decision(ExcludedClass, 2, KiB64), &identities)
            .unwrap()
    };
    refuses(
        marked(&other([0x61; 32], ROUND, CUT)),
        is_withdrawn,
        "request",
    );
    refuses(
        marked(&other(REQUEST, [0x62; 32], CUT)),
        is_withdrawn,
        "round",
    );
    refuses(
        marked(&other(REQUEST, ROUND, [0x63; 32])),
        is_withdrawn,
        "cut",
    );
    for (case, varied) in [
        ("cause", decision(CapsuleFit, 2, KiB64)),
        ("leg", decision(ExcludedClass, 1, KiB64)),
        ("class", decision(ExcludedClass, 2, KiB16)),
    ] {
        let mut set = marked(&own);
        for row in &mut set {
            let Some(Completion::Withdrawn(marker)) = &mut row.completion else {
                unreachable!()
            };
            marker.cause = WithdrawalCause::stored(varied.cause);
            marker.failing_ordinal = varied.failing_ordinal;
            marker.class = varied.class;
        }
        refuses(set, is_withdrawn, case);
    }
    // One marker differing from its siblings.
    let mut set = marked(&own);
    set[1] = withdrawn(rows[1].clone(), marker_of(&other([0x61; 32], ROUND, CUT)));
    refuses(set, is_withdrawn, "unequal markers");
    // A recorded leg outside the intent, with the disposition recomputed for it.
    let mut outside = marker_of(&own);
    outside.failing_ordinal = 3;
    outside.disposition = domain_digest(
        b"iroha:private-settlement:withdrawal-disposition:v1\0",
        &[
            &REQUEST,
            &ROUND,
            &CUT,
            &[0, 3],
            &norito::encode_canonical(&KiB64).unwrap(),
            &identities.concat(),
        ],
    );
    // The same recomputation reproduces the own in-range marker, so only the leg differs.
    assert_eq!(
        domain_digest(
            b"iroha:private-settlement:withdrawal-disposition:v1\0",
            &[
                &REQUEST,
                &ROUND,
                &CUT,
                &[0, 2],
                &norito::encode_canonical(&KiB64).unwrap(),
                &identities.concat(),
            ],
        ),
        own.disposition()
    );
    refuses(
        rows.iter()
            .map(|row| withdrawn(row.clone(), outside))
            .collect(),
        is_withdrawn,
        "leg outside the intent",
    );
    // The own complete set replays.
    let before = publish_rows(&wallet, marked(&own));
    assert_eq!(
        PrivateSettlementWallet::withdraw_refused(&wallet, &withdrawal).unwrap(),
        own
    );
    assert_eq!(index_bytes(&wallet), before);
}

/// CX1ay section 3, M4: the disposition binds the request, the round, the original cut, the
/// cause, the failing leg, the class and the ordered identities of the originals, each
/// independently; `replay` accepts only the exact recomputation.
#[test]
fn the_disposition_binds_each_of_its_inputs_independently() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    use PrivateSettlementPreflightRefusalCause::{CapsuleFit, ExcludedClass};
    let (intent, terms) = three_leg_intent();
    let identities = vec![[0x81; 32], [0x82; 32], [0x83; 32]];
    let at = |request, round, cut| {
        PrivateSettlementWithdrawal::for_store_tests(request, &intent, &terms, round, cut)
    };
    let base = at(REQUEST, ROUND, CUT);
    let receipt = base
        .issue(decision(ExcludedClass, 1, KiB64), &identities)
        .unwrap();
    let replays = |withdrawal: &PrivateSettlementWithdrawal<'_>,
                   cause,
                   leg,
                   class,
                   originals: &[Digest32]| {
        withdrawal.replay(cause, leg, class, receipt.disposition(), originals)
    };
    assert_eq!(
        replays(&base, ExcludedClass, 1, KiB64, &identities).unwrap(),
        receipt
    );
    let mut swapped = identities.clone();
    swapped.swap(0, 1);
    let mut changed = identities.clone();
    changed[2][0] ^= 1;
    for (case, result) in [
        (
            "request",
            replays(
                &at([0x61; 32], ROUND, CUT),
                ExcludedClass,
                1,
                KiB64,
                &identities,
            ),
        ),
        (
            "round",
            replays(
                &at(REQUEST, [0x62; 32], CUT),
                ExcludedClass,
                1,
                KiB64,
                &identities,
            ),
        ),
        (
            "cut",
            replays(
                &at(REQUEST, ROUND, [0x63; 32]),
                ExcludedClass,
                1,
                KiB64,
                &identities,
            ),
        ),
        ("cause", replays(&base, CapsuleFit, 1, KiB64, &identities)),
        ("leg", replays(&base, ExcludedClass, 0, KiB64, &identities)),
        (
            "class",
            replays(&base, ExcludedClass, 1, KiB16, &identities),
        ),
        ("order", replays(&base, ExcludedClass, 1, KiB64, &swapped)),
        (
            "original",
            replays(&base, ExcludedClass, 1, KiB64, &changed),
        ),
        (
            "count",
            replays(&base, ExcludedClass, 1, KiB64, &identities[..2]),
        ),
        (
            "outside",
            replays(&base, ExcludedClass, 3, KiB64, &identities),
        ),
    ] {
        assert!(
            matches!(result, Err(OneCallPrivateSettlementError::Binding)),
            "{case}: {result:?}"
        );
    }
    // No terms, opening or byte count reaches the receipt's diagnostics.
    let debug = format!("{receipt:?}");
    assert!(
        !debug.contains("memo") && !debug.contains("amount"),
        "{debug}"
    );
}

/// `domain_digest` concatenates its chunks without framing, so each digest of the repair is
/// injective only through its domain and fixed chunk widths. The original identity hashes three
/// fixed 32-byte digests; C6's `original_digest` hashes two variable chunks. Inputs chosen so
/// that both concatenations are equal (material = row id || terms digest, opening = original
/// digest) must still give different digests, which needs distinct domains. Every chunk of the
/// disposition except the trailing ordered identities has a fixed width: the class chunk's
/// canonical frame has the same length for every class.
#[test]
fn withdrawal_digests_stay_distinct_under_unframed_concatenation() {
    use PrivateSettlementCapsulePaddingV1::{KiB4, KiB16, KiB64, KiB256};
    let row = Reservation {
        id: [0x21; 32],
        terms: [0x22; 32],
        original: [0x23; 32],
        input_ids: Vec::new(),
        round: None,
        completion: None,
        pending: None,
    };
    let material = [row.id, row.terms].concat();
    assert_ne!(
        original_identity(&row),
        original_digest(&material, &row.original)
    );
    let widths =
        [KiB4, KiB16, KiB64, KiB256].map(|class| norito::encode_canonical(&class).unwrap().len());
    assert!(widths.iter().all(|width| *width == widths[0]), "{widths:?}");
}

/// The custody lock fences the whole classification: while another writer holds it the call
/// reads and publishes nothing, also for a replay, and it then completes.
#[test]
fn withdrawal_waits_for_the_custody_lock() {
    use PrivateSettlementCapsulePaddingV1::KiB64;
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let (intent, terms) = three_leg_intent();
    let withdrawal =
        PrivateSettlementWithdrawal::for_store_tests(REQUEST, &intent, &terms, ROUND, CUT);
    let rows = (0_u8..3)
        .map(|ordinal| pending_row(&wallet, &intent, ordinal))
        .collect::<Vec<_>>();
    let identities = rows.iter().map(original_identity).collect::<Vec<_>>();
    let receipt = withdrawal
        .issue(
            decision(
                PrivateSettlementPreflightRefusalCause::ExcludedClass,
                0,
                KiB64,
            ),
            &identities,
        )
        .unwrap();
    let before = publish_rows(
        &wallet,
        rows.iter()
            .map(|row| withdrawn(row.clone(), marker_of(&receipt)))
            .collect(),
    );
    let competing = open_wallet(&root);
    let lock = competing.writer().unwrap();
    assert!(matches!(
        custody_error(PrivateSettlementWallet::withdraw_refused(
            &wallet,
            &withdrawal
        )),
        Error::Busy
    ));
    drop(lock);
    assert_eq!(
        PrivateSettlementWallet::withdraw_refused(&wallet, &withdrawal).unwrap(),
        receipt
    );
    assert_eq!(index_bytes(&wallet), before);
}

/// A withdrawn row was never bound to a round, keeps no input exclusion and no ciphertext,
/// and records a nonzero disposition; every earlier terminal shape keeps its own rules.
#[test]
fn withdrawn_markers_require_their_never_bound_terminal_shape() {
    use PrivateSettlementCapsulePaddingV1::KiB64;
    let root = tempfile::tempdir().unwrap();
    let wallet = open_wallet(&root);
    let marker = Withdrawal {
        disposition: [42; 32],
        cause: WithdrawalCause::ExcludedClass,
        failing_ordinal: 0,
        class: KiB64,
    };
    let row = withdrawn(opaque_row(&wallet, 35), marker);
    let lock = wallet.writer().unwrap();
    let publish = |row: &Reservation, exists| {
        wallet
            .publish(
                &lock,
                exists,
                &State {
                    inputs: ReservationIndex {
                        reservations: vec![row.clone()],
                    },
                    ..State::default()
                },
            )
            .unwrap();
        wallet.load().map(|_| ())
    };
    assert!(publish(&row, false).is_ok());
    let mut bound = row.clone();
    bound.round = Some([41; 32]);
    assert!(matches!(publish(&bound, true), Err(Error::Binding)));
    let mut excluding = row.clone();
    excluding.input_ids = vec![Hash::new([38_u8])];
    assert!(matches!(publish(&excluding, true), Err(Error::Binding)));
    let mut pending = opaque_row(&wallet, 35);
    pending.completion = Some(Completion::Withdrawn(marker));
    assert!(matches!(publish(&pending, true), Err(Error::Binding)));
    let mut zero = row.clone();
    zero.completion = Some(Completion::Withdrawn(Withdrawal {
        disposition: [0; 32],
        ..marker
    }));
    assert!(matches!(publish(&zero, true), Err(Error::Binding)));
    // Every other terminal marker still requires its round.
    let mut aborted = row;
    aborted.completion = Some(Completion::Aborted([42; 32]));
    assert!(matches!(publish(&aborted, true), Err(Error::Binding)));
}

// Group H (CX1ax section 5). Canonical plaintext frames of the four index shapes C6 could
// write, generated at C6 3487882080 by a temporary test in worktree `le` (provenance in
// `logs/le/le-c6frames.log` of the run directory), one row per frame and all four together,
// and of the two completion values C6 knew.
const C6_STATE_UNBOUND: &str = "4e5254300000b313e60171807812585aa7f3bc032983006a010000000000000dabd2b72c97e1e302e8020100000000000000de0240011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001104001110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111400112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011229010000000000000020a318ee67737d7d19b425d9500db52ae0e6b8e6b0d87b421995221a18fa02eec7010001006c016a302800000000000000a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1383000000000000000b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const C6_STATE_BOUND: &str = "4e5254300000b313e60171807812585aa7f3bc03298300ab010000000000007979bcd9e4d1b71802a90301000000000000009f03400120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012040012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101214001220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122290100000000000000202208e439244a1d0ef238352e3693098aba9de9dd0154f9056551636c8ed15dc14201400124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401006c016a302800000000000000a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1383000000000000000b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const C6_STATE_CONSUMED: &str = "4e5254300000b313e60171807812585aa7f3bc032983008601000000000000904a223501c41a950284030100000000000000fa0240013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001304001310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131400132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013229010000000000000020581348337b0f3e148620173daaa5f94d00d881705dcbf0aa83efdaba61d2ede1420140013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401344701450000000040013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350100";
const C6_STATE_ABORTED: &str = "4e5254300000b313e60171807812585aa7f3bc032983006501000000000000bde097dea45a0ddb02e3020100000000000000d902400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014040014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101414001420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142080000000000000000420140014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401444701450100000040014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450100";
const C6_STATE_ALL: &str = "4e5254300000b313e60171807812585aa7f3bc03298300e205000000000000d82bfc7a6cf5de3002e00b0400000000000000de0240011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001100110011001104001110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111011101110111400112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011201120112011229010000000000000020a318ee67737d7d19b425d9500db52ae0e6b8e6b0d87b421995221a18fa02eec7010001006c016a302800000000000000a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1383000000000000000b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b29f03400120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012001200120012040012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101210121012101214001220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122012201220122290100000000000000202208e439244a1d0ef238352e3693098aba9de9dd0154f9056551636c8ed15dc14201400124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401240124012401006c016a302800000000000000a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1383000000000000000b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2fa0240013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001300130013001304001310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131013101310131400132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013201320132013229010000000000000020581348337b0f3e148620173daaa5f94d00d881705dcbf0aa83efdaba61d2ede1420140013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401340134013401344701450000000040013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350100d902400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014001400140014040014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101410141014101414001420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142014201420142080000000000000000420140014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401444701450100000040014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450100";
const C6_COMPLETION_CONSUMED: &str = "4e5254300000c0835ef91e6e73684ad3637b537149f0004500000000000000904b5c890f750ec002000000004001350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135013501350135";
const C6_COMPLETION_ABORTED: &str = "4e5254300000c0835ef91e6e73684ad3637b537149f0004500000000000000f70a3958829b39f802010000004001450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145014501450145";
// The appended withdrawn completion, pinned at le-release (first printed by run rel-v2c).
const COMPLETION_WITHDRAWN: &str = "4e5254300000c0835ef91e6e73684ad3637b537149f000520000000000000075aa9ab11a7d4af202020000004d4001550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155040100000001070401000000";

// The rows of the C6 generator, value for value.
fn c6_row(seed: u8) -> Reservation {
    Reservation {
        id: [seed; 32],
        terms: [seed + 1; 32],
        original: [seed + 2; 32],
        input_ids: vec![Hash::new([seed + 3])],
        round: None,
        completion: None,
        pending: Some(Pending {
            opening: vec![0xA1; 40],
            authorization: vec![0xB2; 48],
        }),
    }
}

fn c6_shapes() -> [(&'static str, Reservation); 4] {
    let unbound = c6_row(0x10);
    let mut bound = c6_row(0x20);
    bound.round = Some([0x24; 32]);
    let mut consumed = c6_row(0x30);
    consumed.round = Some([0x34; 32]);
    consumed.pending = None;
    consumed.completion = Some(Completion::Consumed([0x35; 32]));
    let mut aborted = c6_row(0x40);
    aborted.round = Some([0x44; 32]);
    aborted.pending = None;
    aborted.input_ids.clear();
    aborted.completion = Some(Completion::Aborted([0x45; 32]));
    [
        (C6_STATE_UNBOUND, unbound),
        (C6_STATE_BOUND, bound),
        (C6_STATE_CONSUMED, consumed),
        (C6_STATE_ABORTED, aborted),
    ]
}

fn frame_round_trips<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
    pinned: &str,
) -> T {
    let frame = hex::decode(pinned).unwrap();
    let value: T = norito::decode_canonical(&frame).unwrap();
    assert_eq!(norito::encode_canonical(&value).unwrap(), frame);
    value
}

/// Every C6 index shape decodes and re-encodes byte for byte, and the same values encode to
/// the same bytes; the completion tags stay 0 (consumed) and 1 (aborted) and the appended
/// withdrawn completion takes tag 2 with its pinned marker payload.
#[test]
fn c6_index_frames_decode_and_reencode_byte_for_byte() {
    let mut all = Vec::new();
    for (pinned, row) in c6_shapes() {
        let state: ReservationIndex = frame_round_trips(pinned);
        assert_eq!(state.reservations.len(), 1);
        let frame = norito::encode_canonical(&ReservationIndex {
            reservations: vec![row.clone()],
        })
        .unwrap();
        assert_eq!(hex::encode(frame), pinned);
        all.push(row);
    }
    let state: ReservationIndex = frame_round_trips(C6_STATE_ALL);
    assert_eq!(state.reservations.len(), 4);
    assert_eq!(
        hex::encode(norito::encode_canonical(&ReservationIndex { reservations: all }).unwrap()),
        C6_STATE_ALL
    );
    let consumed: Completion = frame_round_trips(C6_COMPLETION_CONSUMED);
    assert!(consumed == Completion::Consumed([0x35; 32]));
    let aborted: Completion = frame_round_trips(C6_COMPLETION_ABORTED);
    assert!(aborted == Completion::Aborted([0x45; 32]));
    let withdrawn: Completion = frame_round_trips(COMPLETION_WITHDRAWN);
    assert!(
        withdrawn
            == Completion::Withdrawn(Withdrawal {
                disposition: [0x55; 32],
                cause: WithdrawalCause::CapsuleFit,
                failing_ordinal: 7,
                class: PrivateSettlementCapsulePaddingV1::KiB16,
            })
    );
    // The completion frames share the 40-byte header layout and differ in the tag.
    let tag = |pinned: &str| {
        let frame = hex::decode(pinned).unwrap();
        u32::from_le_bytes(frame[40..44].try_into().unwrap())
    };
    assert_eq!(
        [
            tag(C6_COMPLETION_CONSUMED),
            tag(C6_COMPLETION_ABORTED),
            tag(COMPLETION_WITHDRAWN)
        ],
        [0, 1, 2]
    );
}

// Look-alike encoders under the same schema names (Norito's frame hash is name-based), to
// produce validly framed but malformed completions.
mod malformed {
    use super::{Digest32, Encode};

    #[derive(Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha::private_settlement::WalletCompletionV1")]
    pub enum Completion {
        Consumed(Digest32),
        Aborted(Digest32),
        Withdrawn(Withdrawal),
        Fourth(Digest32),
    }

    #[derive(Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha::private_settlement::WalletWithdrawalV1")]
    pub struct Withdrawal {
        pub disposition: Digest32,
        pub cause: Cause,
    }

    #[derive(Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha::private_settlement::WalletWithdrawalCauseV1")]
    pub enum Cause {
        ExcludedClass,
        CapsuleFit,
        Third,
    }
}

/// An unknown completion tag, a truncated marker and an unknown cause are refused at decoding.
#[test]
fn malformed_withdrawn_completions_are_refused_at_decoding() {
    for (case, value) in [
        ("unknown tag", malformed::Completion::Fourth([0x55; 32])),
        (
            "truncated marker",
            malformed::Completion::Withdrawn(malformed::Withdrawal {
                disposition: [0x55; 32],
                cause: malformed::Cause::CapsuleFit,
            }),
        ),
        (
            "truncated excluded-class marker",
            malformed::Completion::Withdrawn(malformed::Withdrawal {
                disposition: [0x55; 32],
                cause: malformed::Cause::ExcludedClass,
            }),
        ),
        (
            "unknown cause",
            malformed::Completion::Withdrawn(malformed::Withdrawal {
                disposition: [0x55; 32],
                cause: malformed::Cause::Third,
            }),
        ),
    ] {
        let frame = norito::encode_canonical(&value).unwrap();
        assert!(
            norito::decode_canonical::<Completion>(&frame).is_err(),
            "{case}"
        );
    }
    // The look-alike encodes the C6 completions exactly: only the malformed parts differ.
    for (value, pinned) in [
        (
            malformed::Completion::Consumed([0x35; 32]),
            C6_COMPLETION_CONSUMED,
        ),
        (
            malformed::Completion::Aborted([0x45; 32]),
            C6_COMPLETION_ABORTED,
        ),
    ] {
        assert_eq!(
            hex::encode(norito::encode_canonical(&value).unwrap()),
            pinned
        );
    }
}
