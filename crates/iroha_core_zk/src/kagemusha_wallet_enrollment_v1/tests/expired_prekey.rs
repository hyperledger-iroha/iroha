//! E1 expiry recovery controls over the provider simulator, without device admission claims.

use super::*;
use crate::kagemusha_wallet_advance_v1::{
    enrollment_phase::{test_decode_phase_record, test_phase_record},
    layout::kagemusha_wallet_prepare_slot_dirs_v1,
};
use p256::ecdsa::{Signature as P256Signature, signature::Signer as _};

fn resumed(f: &Fixture, d: &DeviceV1) -> (Owner, PreKeyDispatchV1) {
    let mut current = owner(f, d);
    let first = dispatch(f, &mut current);
    current
        .accept_permit(&permit(f, &first).encode_canonical().unwrap())
        .unwrap();
    drop(current);
    d.fs.restart();
    let mut current = owner(f, d);
    let dispatch = dispatch(f, &mut current);
    (current, dispatch)
}

fn body(f: &Fixture, dispatch: &PreKeyDispatchV1) -> KagemushaEnrollmentExpiryProofBodyV1 {
    let accepted = dispatch.previous_permit.as_ref().unwrap();
    let permit = KagemushaEnrollmentPermitV1::decode_canonical(
        accepted,
        &f.config.scheme,
        &f.config.enrollment_certificate,
    )
    .unwrap();
    KagemushaEnrollmentExpiryProofBodyV1::new(
        dispatch.request_id,
        Sha256::digest(dispatch.encode().unwrap()).into(),
        Sha256::digest(accepted).into(),
        permit.body.attempt_id,
        permit.body.challenge.challenge_digest(),
        permit.body.expires_at_ms,
        permit.body.expires_at_ms + 1,
    )
}

fn signed(body: KagemushaEnrollmentExpiryProofBodyV1, key: u8) -> Vec<u8> {
    let signature: P256Signature = signing_key(key).sign(&body.signing_message().unwrap());
    // Deliberately allow malformed DATA bodies here to exercise Native's own validation.
    norito::encode_canonical(&KagemushaEnrollmentExpiryProofV1 {
        body,
        signature: KagemushaDeviceSignatureV1::from_der_normalizing_low_s(
            signature.to_der().as_bytes(),
        )
        .unwrap(),
    })
    .unwrap()
}

fn expired_name(d: &DeviceV1) -> Option<String> {
    d.fs.visible_names(&KagemushaWalletCustodyDirV1::root())
        .into_iter()
        .find(|name| name.ends_with("-expired.norito"))
}

#[test]
fn expired_prekey_restart_recovers_native_completion_and_blocks_all_key_effects() {
    let f = fixture();
    let d = DeviceV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 190);
    let (mut current, first) = resumed(&f, &d);
    let proof = signed(body(&f, &first), 79);
    assert_eq!(
        current.abandon_expired(&proof).unwrap(),
        EnrollmentAbandonmentV1::LocalAbandoned
    );
    assert!(expired_name(&d).is_some());
    for _ in 0..2 {
        assert_eq!(
            current.abandon_expired(&proof).unwrap(),
            EnrollmentAbandonmentV1::LocalAbandoned
        );
        assert_eq!(current.abandonment_ledger_instruction().unwrap(), None);
    }
    // Native succeeded but the app's completion DATA was never written.
    drop(current);
    d.fs.restart();
    let mut current = owner(&f, &d);
    let new_dispatch = dispatch(&f, &mut current);
    assert_ne!(
        new_dispatch.native_dispatch_nonce,
        first.native_dispatch_nonce
    );
    assert!(current.retained_request().unwrap().is_none());
    assert!(current.retained_result().unwrap().is_none());
    let new_proof = signed(body(&f, &new_dispatch), 79);
    assert_ne!(new_proof, proof);
    assert_eq!(
        current.abandon_expired(&new_proof).unwrap(),
        EnrollmentAbandonmentV1::LocalAbandoned
    );
    assert_eq!(
        current.abandon().unwrap(),
        EnrollmentAbandonmentV1::LocalAbandoned
    );
    let resumed_permit = permit(&f, &new_dispatch).encode_canonical().unwrap();
    assert!(current.accept_permit(&resumed_permit).is_err());
    assert!(
        current
            .authorize(&f.account_public_key(), &[1; 64])
            .is_err()
    );
    let provider = current.into_provider();
    assert_eq!(
        provider
            .prekey_read(&[11; 32], PreKeyRecordV1::Expired)
            .unwrap(),
        Some(proof)
    );
    drop(provider);
    d.platform.with(|s| assert_eq!(s.generate_calls, 0));
    // Another request can begin; no prior Client, Accepted or Expired record is removed.
    let mut current = owner(&f, &d);
    current
        .begin(
            &[12; 32],
            &norito::encode_canonical(&f.account).unwrap(),
            &f.account_public_key(),
            &norito::encode_canonical(&f.asset).unwrap(),
        )
        .unwrap();
    assert_eq!(
        current.abandon().unwrap(),
        EnrollmentAbandonmentV1::LocalAbandoned
    );
}

#[test]
fn expired_prekey_first_publication_requires_every_binding_and_valid_signature() {
    let f = fixture();
    for change in 0..9 {
        let d = DeviceV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 191);
        let (mut current, dispatch) = resumed(&f, &d);
        let mut changed = body(&f, &dispatch);
        match change {
            0 => changed.request_id[0] ^= 1,
            1 => changed.dispatch_sha256[0] ^= 1,
            2 => changed.permit_sha256[0] ^= 1,
            3 => changed.attempt_id[0] ^= 1,
            4 => changed.challenge_digest[0] ^= 1,
            5 => {
                changed.expires_at_ms += 1;
                changed.observed_at_ms += 1;
            }
            6 => changed.observed_at_ms = changed.expires_at_ms - 1,
            7 => changed.refusal_code = 11,
            _ => {}
        }
        assert!(
            current
                .abandon_expired(&signed(changed, if change == 8 { 80 } else { 79 }))
                .is_err(),
            "mutation {change}"
        );
        assert!(expired_name(&d).is_none());
        assert!(current.abandon().is_err());
        d.platform.with(|s| assert_eq!(s.generate_calls, 0));
    }
}

#[test]
fn expired_prekey_refuses_selected_slot_phase_and_lost_associations() {
    let f = fixture();
    for erased in 0..3 {
        let d = DeviceV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 192);
        drop(enrolled(&f, &d));
        let root = KagemushaWalletCustodyDirV1::root();
        let names = d.fs.visible_names(&root);
        if erased >= 1 {
            let slot = names
                .iter()
                .find(|name| name.ends_with("-slot.norito"))
                .unwrap();
            d.fs.unlink(&root, slot).unwrap();
        }
        if erased >= 2 {
            let phase = names
                .iter()
                .find(|name| name.ends_with("-phase.norito"))
                .unwrap();
            d.fs.unlink(&root, phase).unwrap();
        }
        let mut current = owner(&f, &d);
        let resumed = dispatch(&f, &mut current);
        assert!(
            current
                .abandon_expired(&signed(body(&f, &resumed), 79))
                .is_err(),
            "erased {erased}"
        );
        assert!(expired_name(&d).is_none());
        d.platform.with(|s| assert_eq!(s.generate_calls, 1));
    }
}

#[test]
fn expired_prekey_corrupt_terminal_marker_or_lost_originals_never_recover_as_absence() {
    let f = fixture();
    for damaged in ["expired", "client", "accepted"] {
        let d = DeviceV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 193);
        let (mut current, resumed) = resumed(&f, &d);
        current
            .abandon_expired(&signed(body(&f, &resumed), 79))
            .unwrap();
        drop(current);
        let root = KagemushaWalletCustodyDirV1::root();
        let name =
            d.fs.visible_names(&root)
                .into_iter()
                .find(|name| name.ends_with(&format!("-{damaged}.norito")))
                .unwrap();
        if damaged == "expired" {
            d.fs.place_unsynced(&root, &name, b"corrupt expiry proof");
        } else {
            d.fs.unlink(&root, &name).unwrap();
        }
        let mut current = owner(&f, &d);
        assert!(
            current
                .begin(
                    &[11; 32],
                    &norito::encode_canonical(&f.account).unwrap(),
                    &f.account_public_key(),
                    &norito::encode_canonical(&f.asset).unwrap()
                )
                .is_err()
        );
        assert!(current.abandon().is_err());
        assert!(
            current
                .authorize(&f.account_public_key(), &[1; 64])
                .is_err()
        );
        d.platform.with(|s| assert_eq!(s.generate_calls, 0));
    }
}

#[test]
fn expired_prekey_uncertain_marker_requires_durable_adoption_before_success() {
    let f = fixture();
    let baseline = DeviceV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 194);
    let (mut current, resumed_dispatch) = resumed(&f, &baseline);
    let proof = signed(body(&f, &resumed_dispatch), 79);
    let start = baseline.fs.steps();
    current.abandon_expired(&proof).unwrap();
    let trace = baseline.fs.trace_since(start);
    let rename = trace
        .iter()
        .rposition(|step| *step == KagemushaWalletSimStepV1::RenameNoReplace)
        .unwrap();
    let sync = rename
        + trace[rename..]
            .iter()
            .position(|step| *step == KagemushaWalletSimStepV1::SyncDir)
            .unwrap();
    let d = DeviceV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 194);
    let (mut current, resumed_dispatch) = resumed(&f, &d);
    let proof = signed(body(&f, &resumed_dispatch), 79);
    d.fs.inject(
        d.fs.steps() + u64::try_from(sync).unwrap(),
        KagemushaWalletSimFaultV1::Error,
    );
    assert!(current.abandon_expired(&proof).is_err());
    d.fs.clear_faults();
    let before = d.fs.steps();
    assert_eq!(
        current.abandon().unwrap(),
        EnrollmentAbandonmentV1::LocalAbandoned
    );
    assert!(
        d.fs.trace_since(before)
            .contains(&KagemushaWalletSimStepV1::SyncDir)
    );
    drop(current);
    d.fs.restart();
    let mut current = owner(&f, &d);
    dispatch(&f, &mut current);
    assert_eq!(current.abandonment_ledger_instruction().unwrap(), None);
    d.platform.with(|s| assert_eq!(s.generate_calls, 0));
}

fn record_name(d: &DeviceV1, role: &str) -> Option<String> {
    d.fs.visible_names(&KagemushaWalletCustodyDirV1::root())
        .into_iter()
        .find(|name| name.starts_with("prekey-") && name.ends_with(&format!("-{role}.norito")))
}

fn record(d: &DeviceV1, role: &str) -> Option<Vec<u8>> {
    d.fs.visible_file(&KagemushaWalletCustodyDirV1::root(), &record_name(d, role)?)
}

/// Both platform families: files only, and surviving keys with named anchors.
fn families(seed: u8) -> [(Fixture, KagemushaWalletAnchorPolicyV1, u8); 2] {
    [
        (fixture(), KagemushaWalletAnchorPolicyV1::NotRequired, seed),
        (
            apple_collection_fixture(),
            KagemushaWalletAnchorPolicyV1::Keychain,
            seed + 1,
        ),
    ]
}

/// A later attempt of the same account: a new issuer challenge.
fn next_attempt(anchor: KagemushaWalletAnchorPolicyV1) -> Fixture {
    let mut next = if anchor == KagemushaWalletAnchorPolicyV1::Keychain {
        apple_collection_fixture()
    } else {
        fixture()
    };
    next.challenge.issuer_nonce = [0x5a; 32];
    next
}

/// Every device that one authorization, stopped at each storage step, leaves with its Phase
/// and without its Slot.
fn phase_without_slot(
    f: &Fixture,
    anchor: KagemushaWalletAnchorPolicyV1,
    seed: u8,
) -> Vec<(String, DeviceV1)> {
    use KagemushaWalletSimFaultV1 as Fault;
    let base = DeviceV1::new(anchor, seed);
    let steps = {
        let d = base.fork();
        let mut current = owner(f, &d);
        let message = begin(f, &mut current);
        let from = d.fs.steps();
        current
            .authorize(&f.account_public_key(), &sign(f, &message))
            .unwrap();
        d.fs.steps() - from
    };
    let mut found = Vec::new();
    for step in 0..steps {
        for fault in [
            Fault::CrashBefore,
            Fault::CrashAfter,
            Fault::Error,
            Fault::LostWriteback,
        ] {
            let d = base.fork();
            let mut current = owner(f, &d);
            let message = begin(f, &mut current);
            d.fs.inject(d.fs.steps() + step, fault);
            let _ = current.authorize(&f.account_public_key(), &sign(f, &message));
            d.fs.clear_faults();
            drop(current);
            if fault == Fault::Error {
                d.fs.restart();
            } else {
                d.power_loss(KagemushaWalletSimPowerLossV1::DropUnsynced, [0xc5; 32]);
            }
            if record(&d, "phase").is_some() && record(&d, "slot").is_none() {
                found.push((format!("{anchor:?} step {step} {fault:?}"), d));
            }
        }
    }
    assert!(!found.is_empty(), "{anchor:?}: the window is reached");
    found
}

#[test]
fn expired_prekey_releases_an_authorization_interrupted_between_phase_and_slot() {
    for (f, anchor, seed) in families(195) {
        for (label, d) in phase_without_slot(&f, anchor, seed) {
            let originals = ["client", "accepted", "phase"].map(|role| record(&d, role).unwrap());
            let phase = test_decode_phase_record(&originals[2]);
            assert_eq!(
                phase.phase,
                KagemushaWalletEnrollmentPhaseV1::PreIntent,
                "{label}"
            );
            // This schedule models the adapters that can prove absence (Android API 31+
            // and Apple). Older Android's indeterminate lookup has its own crash schedule.
            assert!(matches!(
                d.platform
                    .key_probe(&KagemushaWalletSlotIdV1(phase.binding.slot)),
                KagemushaWalletProbeV1::Absent
            ));
            // A live permit still continues this attempt with the slot its Phase names.
            let live = d.fork();
            let mut current = owner(&f, &live);
            let message = begin(&f, &mut current);
            let progress = current
                .authorize(&f.account_public_key(), &sign(&f, &message))
                .unwrap();
            assert!(
                matches!(progress, EnrollmentProgressV1::Evidence { slot, .. }
                    if slot == phase.binding.slot),
                "{label}"
            );
            drop(current);

            let mut current = owner(&f, &d);
            let first = dispatch(&f, &mut current);
            assert!(current.retained_request().unwrap().is_none(), "{label}");
            assert!(matches!(current.abandon(), Err(Error::Phase)), "{label}");
            // The issuer's statement stays the only authority for the release.
            assert!(
                current
                    .abandon_expired(&signed(body(&f, &first), 80))
                    .is_err(),
                "{label}"
            );
            assert!(expired_name(&d).is_none(), "{label}");
            let proof = signed(body(&f, &first), 79);
            for _ in 0..2 {
                let released = current.abandon_expired(&proof);
                assert!(
                    matches!(released, Ok(EnrollmentAbandonmentV1::LocalAbandoned)),
                    "{label}: {released:?}"
                );
            }
            assert_eq!(current.abandonment_ledger_instruction().unwrap(), None);
            drop(current);
            d.power_loss(KagemushaWalletSimPowerLossV1::DropUnsynced, [0xc6; 32]);

            // Terminal across a restart: no permit, no authorization and no Slot any more.
            let mut current = owner(&f, &d);
            let again = dispatch(&f, &mut current);
            assert!(current.retained_request().unwrap().is_none(), "{label}");
            assert!(
                current
                    .accept_permit(&permit(&f, &again).encode_canonical().unwrap())
                    .is_err(),
                "{label}"
            );
            assert!(
                current
                    .authorize(&f.account_public_key(), &[1; 64])
                    .is_err(),
                "{label}"
            );
            assert_eq!(
                current.abandon().unwrap(),
                EnrollmentAbandonmentV1::LocalAbandoned,
                "{label}"
            );
            assert!(current.test_provider().slots().unwrap().is_empty());
            drop(current);
            assert_eq!(record(&d, "expired"), Some(proof), "{label}");
            assert_eq!(record(&d, "slot"), None, "{label}");
            assert_eq!(
                ["client", "accepted", "phase"].map(|role| record(&d, role).unwrap()),
                originals,
                "{label}"
            );
            d.platform.with(|s| assert_eq!(s.generate_calls, 0));

            // A new request enrolls in its own slot beside the retained terminal originals.
            d.fs.restart();
            let next = next_attempt(anchor);
            let mut current = owner(&next, &d);
            let message = begin_with_id(&next, &mut current, [12; 32]);
            let progress = current
                .authorize(&next.account_public_key(), &sign(&next, &message))
                .unwrap();
            assert!(
                matches!(progress, EnrollmentProgressV1::Evidence { slot, .. }
                    if slot != phase.binding.slot),
                "{label}"
            );
            d.platform.with(|s| assert_eq!(s.generate_calls, 1));
        }
    }
}

#[test]
fn expired_prekey_phase_without_slot_refuses_every_other_binding_phase_or_custody() {
    for (f, anchor, seed) in families(197) {
        let (_, base) = phase_without_slot(&f, anchor, seed).pop().unwrap();
        let root = KagemushaWalletCustodyDirV1::root();
        for case in [
            "intent selected",
            "client",
            "nonce",
            "permit",
            "challenge",
            "dates",
            "profile",
            "anchor",
            "scheme",
            "request",
            "malformed",
            "directory",
            "key",
            "unavailable key",
        ] {
            let label = format!("{anchor:?} {case}");
            let d = base.fork();
            let name = record_name(&d, "phase").unwrap();
            let bytes = record(&d, "phase").unwrap();
            let mut state = test_decode_phase_record(&bytes);
            let slot = KagemushaWalletSlotIdV1(state.binding.slot);
            let mut replacement = None;
            match case {
                "intent selected" => {
                    state.phase = KagemushaWalletEnrollmentPhaseV1::IntentSelected {
                        intent_digest: [7; 32],
                    };
                }
                "client" => state.binding.client_digest[0] ^= 1,
                "nonce" => state.binding.client_nonce[0] ^= 1,
                "permit" => state.binding.permit_digest[0] ^= 1,
                "challenge" => state.binding.challenge.issuer_nonce[0] ^= 1,
                "dates" => state.binding.dates.expires_at_ms += 1,
                "profile" => {
                    state.binding.profile = if anchor == KagemushaWalletAnchorPolicyV1::Keychain {
                        KagemushaWalletKeyProfileV1::SecureElementOrTee
                    } else {
                        KagemushaWalletKeyProfileV1::SecureElement
                    }
                    .tag();
                }
                "anchor" => {
                    state.binding.anchor_kind =
                        if anchor == KagemushaWalletAnchorPolicyV1::Keychain {
                            KagemushaWalletAnchorPolicyV1::NotRequired
                        } else {
                            KagemushaWalletAnchorPolicyV1::Keychain
                        }
                        .tag();
                }
                "scheme" => state.binding.challenge.scheme_id[0] ^= 1,
                "request" => state.binding.request_id[0] ^= 1,
                "malformed" => {
                    let mut malformed = bytes.clone();
                    *malformed.last_mut().unwrap() ^= 1;
                    replacement = Some(malformed);
                }
                "directory" => {
                    let mut current = owner(&f, &d);
                    kagemusha_wallet_prepare_slot_dirs_v1(current.test_provider().store(), &slot)
                        .unwrap();
                    drop(current);
                    d.fs.restart();
                }
                "key" => d.platform.with(|s| {
                    s.keys.insert(slot, signing_key(170));
                }),
                "unavailable key" => d.platform.with(|s| s.probe_unavailable = true),
                _ => unreachable!(),
            }
            if !matches!(case, "directory" | "key" | "unavailable key") {
                d.fs.unlink(&root, &name).unwrap();
                d.fs.place_unsynced(
                    &root,
                    &name,
                    &replacement.unwrap_or_else(|| test_phase_record(&state)),
                );
            }
            let mut names = d.fs.visible_names(&root);
            names.sort();
            let mut current = owner(&f, &d);
            let resumed = dispatch(&f, &mut current);
            for _ in 0..2 {
                let refused = current.abandon_expired(&signed(body(&f, &resumed), 79));
                assert!(
                    if case == "intent selected" {
                        matches!(refused, Err(Error::Phase))
                    } else if case == "unavailable key" {
                        matches!(
                            refused,
                            Err(Error::Provider(
                                KagemushaWalletProviderErrorV1::Unavailable(_)
                            ))
                        )
                    } else {
                        matches!(
                            refused,
                            Err(Error::Provider(
                                KagemushaWalletProviderErrorV1::UnavailableCustodyData { .. }
                            ))
                        )
                    },
                    "{label}: {refused:?}"
                );
            }
            assert!(current.abandon().is_err(), "{label}");
            drop(current);
            let mut after = d.fs.visible_names(&root);
            after.sort();
            assert_eq!(after, names, "{label}: nothing published");
            d.platform.with(|s| assert_eq!(s.generate_calls, 0));
        }
    }
}

#[test]
fn expired_prekey_release_of_a_phase_without_slot_survives_every_interruption() {
    use KagemushaWalletSimFaultV1 as Fault;
    for (f, anchor, seed) in families(199) {
        let (_, base) = phase_without_slot(&f, anchor, seed).pop().unwrap();
        let originals = ["client", "accepted", "phase"].map(|role| record(&base, role).unwrap());
        let steps = {
            let d = base.fork();
            let mut current = owner(&f, &d);
            let resumed = dispatch(&f, &mut current);
            let from = d.fs.steps();
            current
                .abandon_expired(&signed(body(&f, &resumed), 79))
                .unwrap();
            d.fs.steps() - from
        };
        for step in 0..steps {
            for fault in [
                Fault::CrashBefore,
                Fault::CrashAfter,
                Fault::Error,
                Fault::LostWriteback,
            ] {
                let label = format!("{anchor:?} step {step} {fault:?}");
                let d = base.fork();
                let mut current = owner(&f, &d);
                let resumed = dispatch(&f, &mut current);
                d.fs.inject(d.fs.steps() + step, fault);
                let _ = current.abandon_expired(&signed(body(&f, &resumed), 79));
                d.fs.clear_faults();
                drop(current);
                if fault == Fault::Error {
                    d.fs.restart();
                } else {
                    d.power_loss(KagemushaWalletSimPowerLossV1::DropUnsynced, [0xc5; 32]);
                }
                // Released, or still exactly the same attempt; never anything between.
                let mut current = owner(&f, &d);
                let resumed = dispatch(&f, &mut current);
                let released = current.abandon_expired(&signed(body(&f, &resumed), 79));
                assert!(
                    matches!(released, Ok(EnrollmentAbandonmentV1::LocalAbandoned)),
                    "{label}: {released:?}"
                );
                assert!(current.test_provider().slots().unwrap().is_empty());
                drop(current);
                assert_eq!(record(&d, "slot"), None, "{label}");
                assert_eq!(
                    ["client", "accepted", "phase"].map(|role| record(&d, role).unwrap()),
                    originals,
                    "{label}"
                );
                d.fs.restart();
                let next = next_attempt(anchor);
                let mut current = owner(&next, &d);
                let message = begin_with_id(&next, &mut current, [12; 32]);
                let progress = current
                    .authorize(&next.account_public_key(), &sign(&next, &message))
                    .unwrap();
                assert!(
                    matches!(progress, EnrollmentProgressV1::Evidence { .. }),
                    "{label}"
                );
                d.platform.with(|s| assert_eq!(s.generate_calls, 1));
            }
        }
    }
}
