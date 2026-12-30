//! Exact DATA projection and durable lookup tests; relation authority is explicitly mocked.
use super::*;
use crate::kagemusha_wallet_state_v1::tests::{
    TestProofs, Wallet, bootstrap, fixture, frozen, wallet,
};

fn originals(claim: &KagemushaWalletUnloadClaimV1) -> Option<ChargeOriginalsV1> {
    claim.charge.quote().map(|quote| ChargeOriginalsV1 {
        quote: quote.to_canonical_bytes().unwrap(),
        certificates: archive::encode(
            &KagemushaWalletCertificateSetV1::new(vec![
                *claim
                    .certificates
                    .certificate(
                        &quote.body.signer_certificate,
                        KagemushaWalletSignerRoleV1::RegulatoryPolicy,
                    )
                    .unwrap(),
            ])
            .unwrap(),
        )
        .unwrap(),
    })
}
#[test]
fn canonical_projection_keeps_exact_package_and_rejects_foreign_account_quote_and_beneficiary() {
    let scheme = fixture("KagemushaWalletSchemeV1");
    let claim: KagemushaWalletUnloadClaimV1 = fixture("KagemushaWalletUnloadClaimV1");
    let amount = claim.payout().unwrap().amount;
    let charge = originals(&claim);
    let beneficiary = archive::encode(claim.charge.beneficiary().unwrap()).unwrap();
    let run =
        |charge: Option<&ChargeOriginalsV1>, account: &AccountId, beneficiary: Option<&[u8]>| {
            compose(
                &scheme,
                amount,
                charge,
                &claim.credential,
                &claim.certificates,
                claim.package.clone(),
                account,
                beneficiary,
            )
        };
    assert_eq!(
        run(charge.as_ref(), &claim.account, Some(&beneficiary)).unwrap(),
        claim.to_canonical_bytes().unwrap()
    );
    assert!(run(charge.as_ref(), &claim.account, None).is_err());
    assert!(run(None, &claim.account, Some(&beneficiary)).is_err());
    assert!(run(None, &claim.account, None).is_err());
    let wrong_account = claim.charge.beneficiary().unwrap();
    assert_ne!(wrong_account, &claim.account);
    assert!(run(charge.as_ref(), wrong_account, Some(&beneficiary)).is_err());
    assert!(
        run(
            charge.as_ref(),
            &claim.account,
            Some(&archive::encode(&claim.account).unwrap())
        )
        .is_err()
    );
    let mut trailing = beneficiary.clone();
    trailing.push(0);
    assert!(run(charge.as_ref(), &claim.account, Some(&trailing)).is_err());
    let mut altered = charge.unwrap();
    altered.quote[50] ^= 1;
    assert!(run(Some(&altered), &claim.account, Some(&beneficiary)).is_err());
}

fn prepared() -> (Wallet, OperationRequestV1, AccountId, [u8; 32], [u8; 32]) {
    let mut w = wallet();
    let (request, account, capsule, credential) = prepare_unload(&mut w);
    (w, request, account, capsule, credential)
}

fn prepare_unload<C: Custody, A: ArchiveStore>(
    w: &mut Coordinator<C, A, TestProofs>,
) -> (OperationRequestV1, AccountId, [u8; 32], [u8; 32]) {
    let boot = bootstrap();
    w.commit(boot.clone()).unwrap();
    w.scheduler().set_activity(true, false);
    w.fold_once().unwrap();
    w.fold_once().unwrap();
    let (_, manifest) = w.sync_manifest().unwrap();
    let step = w.indexed_step(&manifest, 0).unwrap();
    let source = w.source_custody(&manifest, &step).unwrap();
    let lineage = w.read_fold(&step).unwrap().unwrap().record.lineage;
    let mut next = frozen(
        Some(&boot),
        KagemushaWalletEffectV1::Unload {
            nullifier: kagemusha_wallet_unload_nullifier_v1(&w.scheme_id, &w.wallet_id, 0),
            redeem_ordinal: 0,
            amount: 10,
            online_charge: 0,
            charge_quote: [0; 32],
        },
    );
    let mut c = next.capsule.body().clone();
    c.predecessor_lineage = KagemushaWalletLineageSlotV1::Present {
        lineage: lineage.clone(),
    };
    c.statement.lineage_burned_total = lineage.public.burned_total;
    c.statement.lineage_pending_outgoing_root = lineage.public.pending_outgoing_root;
    c.successor_state.core.burned_total = c.statement.lineage_burned_total;
    c.statement.successor = c.successor_state.commitment().unwrap();
    c.operation_id = c.statement.operation_id(&c.wallet_id).unwrap();
    c.output = KagemushaWalletOutputDescriptorV1::for_transition(
        &c.statement,
        &c.proof_digest().unwrap(),
        &c.payment_digest,
    )
    .unwrap();
    next.capsule = c
        .freeze()
        .expect("valid synthetic body")
        .seal([0; 32])
        .expect("synthetic opening");
    let c = &next.capsule;
    let capsule = c.custody_digest();
    w.retain_source_custody(capsule, &source).unwrap();
    w.commit(next.clone()).unwrap();
    let (root, mut manifest) = w.sync_manifest().unwrap();
    let request = OperationRequestV1 {
        request_id: [101; 32],
        action: OperationActionV1::Unload {
            amount: 10,
            charge: None,
        },
    };
    let intent = NativeIntentV1::user(request.clone());
    let original = archive::encode(&intent).unwrap();
    let request_object = w
        .archive
        .write_object(&original, REQUEST_MAX_BYTES)
        .unwrap();
    let plan = Plan {
        version: 1,
        scheme: w.scheme_id,
        wallet: w.wallet_id,
        request_id: request.request_id,
        kind: KagemushaWalletOperationKindV1::Unload,
        request: digest("wallet-preparation-request", &original),
        source: boot.capsule.custody_digest(),
        native: PrivateArchiveBytes::copy_from(&[1]).unwrap(),
        request_object,
        draft: source,
    };
    let address = w
        .archive
        .write_object(&archive::encode(&plan).unwrap(), PLAN_BOUND)
        .unwrap();
    let entry = Entry {
        binding: Entry::bound(&w.scheme_id, &w.wallet_id, &intent, &original).binding,
        kind: intent.kind(),
        request: Some(request_object),
        plan: Some(address),
        capsule: Some(capsule),
        capsule_commitment: Some(next.capsule.receipt_commitment()),
        operation: Some(next.capsule.body().operation_id),
    };
    manifest.preparations = manifest
        .preparations
        .set(
            &mut w.archive,
            request.request_id,
            &archive::encode(&entry).unwrap(),
        )
        .unwrap();
    manifest.capsule_plans = manifest
        .capsule_plans
        .set(&mut w.archive, capsule, &address)
        .unwrap();
    w.publish_manifest(root, &manifest).unwrap();
    let account = fixture::<KagemushaWalletUnloadClaimV1>("KagemushaWalletUnloadClaimV1").account;
    assert_eq!(
        kagemusha_wallet_account_digest_v1(&account).unwrap(),
        next.credential.body.account_digest
    );
    let credential = w
        .archive
        .write_object(
            &next.credential.to_canonical_bytes().unwrap(),
            KAGEMUSHA_WALLET_CREDENTIAL_MAX_BYTES_V1,
        )
        .unwrap();
    (request, account, capsule, credential)
}

fn retiring_after_unload<C: Custody, A: ArchiveStore>(
    w: &mut Coordinator<C, A, TestProofs>,
) -> FrozenTransition {
    w.fold_once().unwrap();
    w.fold_once().unwrap();
    let (_, manifest) = w.sync_manifest().unwrap();
    let previous = w
        .indexed_step(&manifest, manifest.indexed.unwrap())
        .unwrap();
    let source = w.source_custody(&manifest, &previous).unwrap();
    let lineage = w.read_fold(&previous).unwrap().unwrap().record.lineage;
    let mut next = frozen(
        Some(&previous.ordinary_parts().0),
        KagemushaWalletEffectV1::Retiring,
    );
    let mut c = next.capsule.body().clone();
    c.predecessor_lineage = KagemushaWalletLineageSlotV1::Present {
        lineage: lineage.clone(),
    };
    c.statement.lineage_burned_total = lineage.public.burned_total;
    c.statement.lineage_pending_outgoing_root = lineage.public.pending_outgoing_root;
    c.successor_state.core.burned_total = c.statement.lineage_burned_total;
    c.statement.successor = c.successor_state.commitment().unwrap();
    c.operation_id = c.statement.operation_id(&c.wallet_id).unwrap();
    c.output = KagemushaWalletOutputDescriptorV1::for_transition(
        &c.statement,
        &c.proof_digest().unwrap(),
        &c.payment_digest,
    )
    .unwrap();
    next.capsule = c
        .freeze()
        .expect("valid synthetic body")
        .seal([0; 32])
        .expect("synthetic opening");
    let c = &next.capsule;
    w.retain_source_custody(c.custody_digest(), &source)
        .unwrap();
    next
}

#[test]
fn permanent_plan_projects_after_capsule_collection_and_restart_without_signing() {
    let (mut w, request, account, capsule, _) = prepared();
    let original = w
        .retained_unload_claim(&request.request_id, &account, None)
        .unwrap();
    let next = retiring_after_unload(&mut w);
    w.commit(next).unwrap();
    w.fold_once().unwrap();
    w.fold_once().unwrap();
    while !matches!(
        w.collect_retained_step(1).unwrap(),
        CollectionStatus::Collected(1)
    ) {}
    assert!(
        w.archive
            .get(ArchiveKey::Capsule(capsule), FROZEN_BOUND)
            .unwrap()
            .is_none()
    );
    let signatures = w.custody.signatures;
    let mut w = Coordinator::new(w.custody, w.archive, w.proofs, w.scheme_id, w.wallet_id).unwrap();
    assert_eq!(
        w.retained_unload_claim(&request.request_id, &account, None)
            .unwrap(),
        original
    );
    assert_eq!(w.custody.signatures, signatures);
    let claim = KagemushaWalletUnloadClaimV1::decode_canonical(&original, &w.scheme_id).unwrap();
    assert_eq!(claim.payout().unwrap().account_payout, 10);
    let (_, selected) = w.manifest().unwrap();
    let operation = w.step_entry(&selected, 1).unwrap().operation;
    let Lookup::Retained(retained) = w.custody.lookup(&operation).unwrap() else {
        panic!("exact completion remains retained after capsule collection");
    };
    let exact = retained.record.output;
    assert_eq!(
        w.retry(&operation).unwrap(),
        Some(Completion::Complete(exact))
    );
    assert_eq!(w.custody.signatures, signatures);
}

#[test]
fn pending_successor_replays_unload_claim_only_from_its_selected_predecessor() {
    let (mut w, request, account, capsule, _) = prepared();
    let exact = w
        .retained_unload_claim(&request.request_id, &account, None)
        .unwrap();
    let prior = w.frozen(capsule).unwrap();
    let pending = frozen(Some(&prior), KagemushaWalletEffectV1::Retiring)
        .capsule
        .head_marker_state();
    w.custody.select_pending_payout_head(pending, false);
    w.custody.refuse_payment_export = true;
    let records = w.archive.records.lock().unwrap().clone();
    let checkpoint = w.custody.checkpoint.clone();
    let signatures = w.custody.signatures;
    let publications = w.custody.publication_calls;
    assert_eq!(
        w.retained_unload_claim(&request.request_id, &account, None)
            .unwrap(),
        exact
    );
    w.custody.select_pending_payout_head(pending, true);
    assert!(matches!(
        w.retained_unload_claim(&request.request_id, &account, None),
        Err(Error::WitnessLost("Unload claim pending source changed"))
    ));
    // An unknown request on an obsolete selection is not a definitive lookup.
    let mut other = request.request_id;
    other[0] ^= 1;
    assert!(matches!(
        w.retained_unload_claim(&other, &account, None),
        Err(Error::Invalid("unknown Unload request"))
    ));
    w.custody.select_pending_payout_head(pending, true);
    assert!(matches!(
        w.retained_unload_claim(&other, &account, None),
        Err(Error::WitnessLost("Unload claim pending source changed"))
    ));
    assert_eq!(
        w.retained_unload_claim(&request.request_id, &account, None)
            .unwrap(),
        exact
    );
    let mut stale = pending;
    let KagemushaWalletMarkerStateV1::Head {
        predecessor_capsule_digest,
        ..
    } = &mut stale
    else {
        panic!("pending head")
    };
    predecessor_capsule_digest[0] ^= 1;
    w.custody.select_pending_payout_head(stale, false);
    assert!(matches!(
        w.retained_unload_claim(&request.request_id, &account, None),
        Err(Error::WitnessLost("Unload claim pending checkpoint"))
    ));
    assert_eq!(w.custody.checkpoint, checkpoint);
    assert_eq!(*w.archive.records.lock().unwrap(), records);
    assert_eq!(w.custody.signatures, signatures);
    assert_eq!(w.custody.publication_calls, publications);
}

#[test]
fn unload_projection_requires_selected_bytes_even_for_another_valid_receipt() {
    use crate::kagemusha_wallet_state_v1::tests::{alternate_retained_completion, field};

    let (mut w, request, account, capsule, _) = prepared();
    let frozen_unload = w.frozen(capsule).unwrap();
    let exact = w
        .retained_unload_claim(&request.request_id, &account, None)
        .unwrap();
    w.commit(frozen(
        Some(&frozen_unload),
        KagemushaWalletEffectV1::Load {
            load_ordinal: 0,
            receipt_digest: field(115),
            amount: 1,
            online_charge: 0,
        },
    ))
    .unwrap();
    let operation = frozen_unload.capsule.body().operation_id;
    let Lookup::Retained(original) = w.custody.lookup(&operation).unwrap() else {
        panic!("retained Unload");
    };
    let signatures = w.custody.signatures;
    let selected = w.manifest().unwrap().0;
    assert_eq!(
        w.retained_unload_claim(&request.request_id, &account, None)
            .unwrap(),
        exact
    );
    w.custody
        .replace_retained(alternate_retained_completion(&frozen_unload, &original));
    assert!(matches!(
        w.retained_unload_claim(&request.request_id, &account, None),
        Err(Error::WitnessLost("retry selected completion binding"))
    ));
    w.custody.replace_retained(*original);
    assert_eq!(
        w.retained_unload_claim(&request.request_id, &account, None)
            .unwrap(),
        exact
    );
    assert_eq!(w.custody.signatures, signatures);
    assert_eq!(w.manifest().unwrap().0, selected);
}

#[test]
fn unknown_and_lost_selected_originals_never_reconstruct_a_claim() {
    let (mut w, request, account, _, credential) = prepared();
    assert!(w.retained_unload_claim(&[0; 32], &account, None).is_err());
    assert!(w.retained_unload_claim(&[102; 32], &account, None).is_err());
    assert!(
        w.retained_unload_claim(&request.request_id, &account, Some(&[]))
            .is_err()
    );
    assert!(
        w.retained_unload_claim(
            &request.request_id,
            &account,
            Some(&vec![0; KAGEMUSHA_WALLET_UNLOAD_CLAIM_MAX_BYTES_V1 + 1])
        )
        .is_err()
    );
    w.archive.remove(ArchiveKey::Object(credential)).unwrap();
    assert!(matches!(
        w.retained_unload_claim(&request.request_id, &account, None),
        Err(Error::WitnessLost(_))
    ));
}

#[test]
fn suffix_prior_unload_charge_uses_selected_plan_and_rejects_mapping_mutation() {
    let (mut w, _, _, capsule, _) = prepared();
    let (_, mut manifest) = w.sync_manifest().unwrap();
    let step = w
        .indexed_step(&manifest, manifest.indexed.unwrap())
        .unwrap();
    assert_eq!(step.capsule_digest(), capsule);
    assert_eq!(w.suffix_step_charge(&manifest, &step).unwrap(), None);
    // An indexed capsule with a missing or substituted permanent plan cannot supply even
    // an uncharged prior Unload. This is a custody test, not a sigma proof fixture.
    manifest.capsule_plans = IndexRoot::default();
    assert!(w.suffix_step_charge(&manifest, &step).is_err());
    manifest.capsule_plans = manifest
        .capsule_plans
        .set(&mut w.archive, capsule, &[7; 32])
        .unwrap();
    assert!(w.suffix_step_charge(&manifest, &step).is_err());
}

/// Selector 45 uses this claim projection under the native archive call boundary.
/// Exercise real Advance, journal, archive and anchor checks. The platform,
/// proof verdicts and preparation inputs are explicit test fixtures.
#[test]
fn unload_original_survives_native_reopen_and_pending_retirement() {
    use crate::kagemusha_wallet_advance_v1::{
        KagemushaWalletAnchorPolicyV1, KagemushaWalletEnrollmentDatesV1,
        KagemushaWalletEnrollmentStepV1, KagemushaWalletKeyProfileV1,
        KagemushaWalletLostCustodyV1 as Lost, KagemushaWalletSimFsV1 as Fs,
        test_support::{FakePlatformV1, test_options},
    };
    use crate::kagemusha_wallet_state_v1::tests::signer;

    let credential: KagemushaWalletCredentialV1 = fixture("KagemushaWalletCredentialV1");
    let seed = signer(&credential).to_bytes()[0];
    let body = &credential.body;
    let challenge = KagemushaWalletEnrollmentChallengeV1 {
        version: 1,
        scheme_id: body.scheme_id,
        asset_digest: body.asset_digest,
        account_digest: body.account_digest,
        app_policy: body.app_policy,
        enrollment_policy: [0x32; 32],
        issuer_nonce: [seed; 32],
    };
    let fs = Fs::new();
    let platform = FakePlatformV1::new(KagemushaWalletAnchorPolicyV1::Keychain, seed);
    let mut provider =
        NativeProviderV1::open(fs.clone(), platform.clone(), body.scheme_id, test_options())
            .unwrap();
    let KagemushaWalletEnrollmentStepV1::Enrolled { slot, .. } = provider
        .test_begin_enrollment(
            &challenge,
            KagemushaWalletKeyProfileV1::SecureElement,
            KagemushaWalletEnrollmentDatesV1 {
                issued_at_ms: 1,
                expires_at_ms: 600_001,
            },
        )
        .unwrap()
    else {
        panic!("fixture enrollment");
    };
    provider
        .retain_enrollment_request(&slot, b"state fixture request")
        .unwrap();
    provider
        .store_credential(&slot, 0, &archive::encode(&credential).unwrap())
        .unwrap();
    drop(provider);

    type Owner = Coordinator<
        AdvanceHandle<Fs, FakePlatformV1>,
        ProviderArchive<Fs, FakePlatformV1>,
        TestProofs,
    >;
    let reopen = |fs: Fs, device: FakePlatformV1| -> Result<Owner, Error> {
        let provider = NativeProviderV1::open(fs, device, body.scheme_id, test_options())?;
        let custody = AdvanceHandle::new(provider, slot);
        let archive = custody.archive(body.scheme_id, body.wallet_id);
        Coordinator::new(
            custody,
            archive,
            TestProofs::default(),
            body.scheme_id,
            body.wallet_id,
        )
    };
    let mut w = reopen(fs.clone(), platform.clone()).unwrap();
    let (request, account, capsule, _) = prepare_unload(&mut w);
    let claim = |w: &mut Owner, id: &[u8; 32]| {
        w.open_archive_call();
        let result = w.retained_unload_claim(id, &account, None);
        w.close_archive_call(result.is_ok()).unwrap();
        result
    };
    // Drop the first response before the managed caller observes it. Only
    // the test oracle keeps a copy. The retry receives the request ID alone.
    let original = claim(&mut w, &request.request_id).unwrap();
    let signs = platform.signature_attempts();
    drop(w);
    let older = fs.fork();
    let mut w = reopen(fs.clone(), platform.clone()).unwrap();
    assert_eq!(claim(&mut w, &request.request_id).unwrap(), original);
    assert_eq!(platform.signature_attempts(), signs);
    w.scheduler().set_activity(true, false);
    let retiring = retiring_after_unload(&mut w);
    platform.refuse_next_signature();
    assert_eq!(w.commit(retiring).unwrap(), Completion::Pending);
    assert!(w.has_pending_operation().unwrap());
    let pending = w.status().unwrap();
    let selected = w.manifest().unwrap().0;
    drop(w);

    assert!(matches!(
        reopen(older, platform.clone()),
        Err(Error::Provider(ProviderError::LostCustody(
            Lost::RolledBack
        )))
    ));
    assert!(matches!(
        reopen(fs.fork(), platform.conflicting_anchor_copy(&slot)),
        Err(Error::Provider(ProviderError::LostCustody(
            Lost::AnchorMismatch
        )))
    ));
    let mut w = reopen(fs.clone(), platform.clone()).unwrap();
    assert_eq!(claim(&mut w, &request.request_id).unwrap(), original);
    assert!(matches!(
        claim(&mut w, &[102; 32]),
        Err(Error::Invalid("unknown Unload request"))
    ));
    assert_eq!(w.status().unwrap(), pending);
    assert_eq!(w.manifest().unwrap().0, selected);
    assert_eq!(platform.signature_attempts(), signs + 1);
    assert!(matches!(w.resume().unwrap(), Some(Completion::Complete(_))));
    w.scheduler().set_activity(true, false);
    w.fold_once().unwrap();
    w.fold_once().unwrap();
    while !matches!(
        w.collect_retained_step(1).unwrap(),
        CollectionStatus::Collected(1)
    ) {}
    assert!(
        w.archive
            .get(ArchiveKey::Capsule(capsule), FROZEN_BOUND)
            .unwrap()
            .is_none()
    );
    drop(w);
    let mut w = reopen(fs, platform.clone()).unwrap();
    assert_eq!(claim(&mut w, &request.request_id).unwrap(), original);
    assert_eq!(platform.signature_attempts(), signs + 2);
}
