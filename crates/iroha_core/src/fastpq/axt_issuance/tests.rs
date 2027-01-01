//! Rules of the issuer steps on a genuine certified source call. The source tests supply it.

use iroha_model_base::topology::DataSpaceId;

use super::*;
use iroha_data_model::account::AccountId;

type Change = fn(&mut AxtIssuanceBundleV1);

fn legs_mut(bundle: &mut AxtIssuanceBundleV1) -> impl Iterator<Item = &mut Leg> {
    let effects = bundle.source.evidence.effects.effects.iter_mut();
    effects.filter_map(|effect| match &mut effect.kind {
        FastpqExecutionEffectKindV1::Transfer(leg) => Some(leg),
        _ => None,
    })
}

/// Give selected transfers another amount in both the certified effects and the transcripts.
fn set_amounts(bundle: &mut AxtIssuanceBundleV1, skip: usize, amount: &str) {
    let amount: Quantity = amount.parse().expect("test amount");
    for leg in legs_mut(bundle).skip(skip) {
        leg.amount = amount.clone();
    }
    let transcripts = bundle.source.transcripts.iter_mut();
    for delta in transcripts.flat_map(|row| &mut row.deltas).skip(skip) {
        delta.amount = amount.clone();
    }
}

fn refusal(bundle: &AxtIssuanceBundleV1, terms: &AxtIssuanceTermsV1) -> Error {
    prepare_axt_issuance_v1(bundle.clone(), terms.clone()).expect_err("must be refused")
}

/// Check every rule on one valid call with two equal transfers. Produces no proof.
pub(crate) fn check_issuance_rules(
    bundle: &AxtIssuanceBundleV1,
    terms: &AxtIssuanceTermsV1,
    other: &AccountId,
) {
    let prepared = prepare_axt_issuance_v1(bundle.clone(), terms.clone()).expect("valid issuance");
    assert_eq!(prepared.transfers().len(), 2);
    assert_eq!(
        prepared.first_handle_counter(),
        bundle.authority.next_handle_counter
    );
    assert_ne!(prepared.drafts[0].occurrence, prepared.drafts[1].occurrence);
    check_source_rules(bundle, terms, other);
    check_term_rules(bundle, terms);
    check_files(bundle, terms);
}

fn check_source_rules(bundle: &AxtIssuanceBundleV1, terms: &AxtIssuanceTermsV1, other: &AccountId) {
    let changed = |change: &dyn Fn(&mut AxtIssuanceBundleV1)| {
        let mut bundle = bundle.clone();
        change(&mut bundle);
        bundle
    };
    let changes: [(&str, Change); 8] = [
        ("receipt anchor", |b| {
            b.source.receipt.finalized_anchor_digest[0] ^= 1
        }),
        ("receipt call", |b| {
            b.source.receipt.source_tx_commitment[0] ^= 1;
        }),
        ("receipt call", |b| b.source.receipt.source_tx_index += 1),
        ("transaction set", |b| {
            b.source.evidence.opening.leaf.tx_set_hash[0] ^= 1;
        }),
        ("source data space", |b| {
            b.source.evidence.opening.leaf.dataspace_id = DataSpaceId::new(9_999);
        }),
        ("issuer context", |b| {
            b.authority.context.asset_dsid = DataSpaceId::new(9_999);
        }),
        ("target contract", |b| {
            b.authority.target.code_hash = Hash::new(b"another contract");
        }),
        ("target lane", |b| {
            b.authority.target_lane = LaneId::new(u32::MAX);
        }),
    ];
    for (what, change) in changes {
        let error = refusal(&changed(&change), terms);
        assert!(
            matches!(error, Error::SourceMismatch(field) if field == what),
            "{what}: {error:?}"
        );
    }
    assert!(matches!(
        refusal(&changed(&|b| b.source.transcripts.clear()), terms),
        Error::TransferCount(0)
    ));
    let three = changed(&|b| {
        let deltas = &mut b.source.transcripts[0].deltas;
        deltas.extend(vec![deltas[0].clone(); 3 - 2]);
    });
    assert!(matches!(refusal(&three, terms), Error::TransferCount(3)));
    let changes: [Change; 4] = [
        |b| b.source.transcripts[0].batch_hash = Hash::new(b"another call"),
        |b| b.source.transcripts[0].authority_digest = Hash::new(b"another authority"),
        |b| b.source.transcripts[0].deltas[0].amount = Quantity::from(3_u64),
        |b| {
            let effects = &mut b.source.evidence.effects.effects;
            effects.push(effects.last().expect("transfer").clone());
        },
    ];
    for change in changes {
        assert!(matches!(
            refusal(&changed(&change), terms),
            Error::TranscriptMismatch
        ));
    }
    let mixed = changed(&|b| {
        let leg = legs_mut(b).nth(1).expect("second transfer");
        leg.source.scope =
            iroha_data_model::asset::AssetBalanceScope::Dataspace(DataSpaceId::new(9_999));
        leg.destination.scope = leg.source.scope;
    });
    assert!(matches!(refusal(&mixed, terms), Error::MixedAssets));
    assert!(matches!(
        refusal(&changed(&|b| set_amounts(b, 1, "3")), terms),
        Error::UnequalAmounts
    ));
    for amount in ["0", "1.5", "340282366920938463463374607431768211456"] {
        assert!(matches!(
            refusal(&changed(&|b| set_amounts(b, 0, amount)), terms),
            Error::UnsupportedAmount
        ));
    }
    // Two transfers may pay different accounts.
    let payees = changed(&|b| {
        legs_mut(b)
            .nth(1)
            .expect("second transfer")
            .destination
            .account = other.clone();
        let transcripts = b.source.transcripts.iter_mut();
        let mut deltas = transcripts.flat_map(|row| &mut row.deltas);
        deltas.nth(1).expect("second transfer").to_account = other.clone();
    });
    assert_eq!(check_transfers(&payees.source).expect("payees").len(), 2);
}

fn check_term_rules(bundle: &AxtIssuanceBundleV1, terms: &AxtIssuanceTermsV1) {
    let skew = u32::try_from(bundle.authority.max_clock_skew_ms + 1).expect("test skew");
    let observed = bundle.authority.observed_slot;
    let changes: [(&str, &dyn Fn(&mut AxtIssuanceTermsV1)); 10] = [
        ("descriptor", &|t| t.descriptor.dsids.clear()),
        ("descriptor", &|t| {
            t.descriptor.dsids = vec![DataSpaceId::new(9_999)];
        }),
        ("group", &|t| t.group_binding.epoch_id = 0),
        ("group", &|t| t.group_binding.composability_group_id.clear()),
        ("cumulative budget", &|t| {
            t.budget.remaining = Quantity::from(3_u64);
        }),
        ("per-use budget", &|t| {
            t.budget.per_use = Some(Quantity::from(1_u64));
        }),
        ("expiry slot", &|t| t.expiry_slot = observed),
        ("clock skew", &|t| t.max_clock_skew_ms = Some(skew)),
        ("already used", &|t| t.first_handle_counter = Some(0)),
        ("exhausted", &|t| {
            t.first_handle_counter = Some(u64::MAX - 1)
        }),
    ];
    for (reason, change) in changes {
        let mut terms = terms.clone();
        change(&mut terms);
        let error = refusal(bundle, &terms);
        assert!(
            matches!(error, Error::InvalidTerms(text) if text.contains(reason)),
            "{reason}: {error:?}"
        );
    }
    // An issuer with an unredeemed issuance names a later counter.
    let mut later = terms.clone();
    later.first_handle_counter = Some(bundle.authority.next_handle_counter + 2);
    let later = prepare_axt_issuance_v1(bundle.clone(), later).expect("later counter");
    assert_eq!(
        later.first_handle_counter(),
        bundle.authority.next_handle_counter + 2
    );
}

fn check_files(bundle: &AxtIssuanceBundleV1, terms: &AxtIssuanceTermsV1) {
    let mut bytes = encode_axt_issuance_v1(bundle).expect("bundle file");
    assert_eq!(
        &norito::decode_canonical::<AxtIssuanceBundleV1>(&bytes).expect("bundle"),
        bundle
    );
    bytes.push(0);
    assert!(norito::decode_canonical::<AxtIssuanceBundleV1>(&bytes).is_err());
    let json = norito::json::to_json(terms).expect("terms file");
    assert_eq!(
        &norito::json::from_str::<AxtIssuanceTermsV1>(&json).expect("terms"),
        terms
    );
    let extra = json.replacen('{', "{\"unknown\":1,", 1);
    assert!(norito::json::from_str::<AxtIssuanceTermsV1>(&extra).is_err());
}

#[test]
fn oversized_issuance_files_are_refused() {
    let bytes = vec![0_u8; MAX_AXT_ISSUANCE_FRAME_BYTES_V1 + 1];
    assert!(matches!(
        encode_axt_issuance_v1(&bytes),
        Err(Error::TooLarge(actual)) if actual > bytes.len()
    ));
}

#[test]
fn a_busy_prover_is_the_only_retryable_refusal() {
    assert!(matches!(
        prover_error(fastpq_prover::Error::ProducerBusy),
        Error::ProducerBusy
    ));
    assert!(matches!(
        prover_error(fastpq_prover::Error::CommitmentMismatch),
        Error::Prover(fastpq_prover::Error::CommitmentMismatch)
    ));
}
