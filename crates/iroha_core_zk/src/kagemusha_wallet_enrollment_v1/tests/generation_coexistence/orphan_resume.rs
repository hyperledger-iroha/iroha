//! Reinstall residue: payment keys that outlive every application file (a Secure Enclave key
//! and its keychain anchor survive removal of the application), beside an enrollment that is
//! interrupted at any storage step and then resumed, expired or started again.
//!
//! A surviving key is outside an accepted attempt's search for its own lost slot only when
//! the key itself records that it was generated for another issuer challenge (Apple keeps the
//! challenge digest in the key item's label). A key bound to the attempt's own challenge, and
//! a key with no known binding, keep every refusal.
//!
//! These tests use the model-credential owner and the explicit hardware simulator, so they
//! need no program bundle. The orphans are real: each comes from a real earlier enrollment
//! whose files are gone. No attestation, Keystore or Secure Enclave claim is made.

use super::*;

/// Request identity of the interrupted attempt and of the attempt started after it.
const ATTEMPT: [u8; 32] = [0x5c; 32];
const AGAIN: [u8; 32] = [0x5d; 32];
/// Issuer nonce of the interrupted attempt's E1. Every earlier enrollment in these tests
/// used another challenge, as every E1 of an issuer does.
const ATTEMPT_NONCE: u8 = 0x51;

/// What an earlier installation left in the key store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Orphan {
    /// An enrolled marker of the same scheme: key, and anchor naming generation zero.
    Enrolled,
    /// A funded journal of the same scheme: key, and anchor naming a released head.
    Funded,
    /// An enrolled marker of another scheme.
    OtherScheme,
    /// A key that records no generation binding, and whose anchor is gone too.
    BareKey,
}

/// One surviving key: its slot alias, public key, exact anchor value and the generation
/// request the key item records.
struct Left {
    slot: Slot,
    key: KagemushaDevicePublicKeyV1,
    anchor: Option<Vec<u8>>,
    binding: Option<KagemushaWalletKeyGenerationRequestV1>,
}

/// The component fixture under another scheme (another network identity).
fn other_scheme() -> Fixture {
    let mut f = fixture();
    f.config.scheme.network_id = *Hash::new(b"orphan source network").as_ref();
    let scheme_id = f.config.scheme.scheme_id();
    f.config.installation.scheme_id = scheme_id;
    f.config.app.scheme_id = scheme_id;
    f.config.policy.scheme_id = scheme_id;
    f.config.policy.app_policy = f.config.app.policy_digest().unwrap();
    f.config.enrollment_certificate = enrollment_certificate(&f.config.scheme);
    f.challenge.scheme_id = scheme_id;
    f.challenge.app_policy = f.config.app.policy_digest().unwrap();
    f.challenge.enrollment_policy = f.config.policy.policy_digest().unwrap();
    f
}

/// The component fixture under another issuer challenge, as a new E1 issues.
fn challenged(nonce: u8) -> Fixture {
    let mut f = fixture();
    f.challenge.issuer_nonce = [nonce; 32];
    f
}

/// A device after the application was removed and installed again: an empty custody root,
/// and a key store that still holds every key (and anchor) of `orphans`.
fn reinstalled(family: Family, orphans: &[Orphan], seed: u8) -> (DeviceV1, Vec<Left>) {
    let d = family.device(seed);
    let mut left = Vec::new();
    for (index, orphan) in orphans.iter().enumerate() {
        let source_seed = seed.wrapping_add(1 + u8::try_from(index).unwrap());
        let (platform, slot) = match orphan {
            Orphan::Enrolled => {
                let old = build_old(Residue::MarkerOnly, Family::Apple, source_seed);
                (old.d.platform.clone(), old.slot.unwrap())
            }
            Orphan::Funded => {
                let old = build_old(Residue::Funded, Family::Apple, source_seed);
                (old.d.platform.clone(), old.slot.unwrap())
            }
            Orphan::OtherScheme => {
                let f = other_scheme();
                let source = Family::Apple.device(source_seed);
                let mut current = enrolled(&f, &source);
                let slot = current.test_provider().slots().unwrap()[0];
                drop(current);
                (source.platform.clone(), slot)
            }
            Orphan::BareKey => {
                let source = Family::Apple.device(source_seed);
                let slot = KagemushaWalletSlotIdV1([0xb0 + u8::try_from(index).unwrap(); 32]);
                source.platform.with(|state| {
                    state.keys.insert(slot, signing_key(source_seed));
                });
                (source.platform.clone(), slot)
            }
        };
        // The key item carries its generation binding with it; nothing else survives.
        let (key, anchor, original) = platform.with(|state| {
            (
                state.keys[&slot].clone(),
                state.anchors.get(&slot).cloned(),
                state.generation_originals.get(&slot).copied(),
            )
        });
        assert_eq!(anchor.is_some(), *orphan != Orphan::BareKey, "{orphan:?}");
        assert_eq!(original.is_some(), *orphan != Orphan::BareKey, "{orphan:?}");
        d.platform.with(|state| {
            state.keys.insert(slot, key.clone());
            if let Some(anchor) = &anchor {
                state.anchors.insert(slot, anchor.clone());
            }
            if let Some(original) = original {
                state.generation_originals.insert(slot, original);
            }
        });
        let binding = d.platform.key_generation_binding(&slot).unwrap();
        assert_eq!(binding, original.map(|(request, _)| request), "{orphan:?}");
        left.push(Left {
            slot,
            key: public_key(&key),
            anchor,
            binding,
        });
    }
    // No two surviving keys share an alias or a key.
    for (index, one) in left.iter().enumerate() {
        for other in &left[index + 1..] {
            assert_ne!(one.slot, other.slot);
            assert_ne!(one.key, other.key);
        }
    }
    // Every later key differs from every surviving one.
    d.platform
        .with(|state| state.next_key_seed = seed.wrapping_add(0x40));
    (d, left)
}

/// No surviving key or anchor is removed, replaced or given a directory.
fn assert_orphans_untouched(d: &DeviceV1, left: &[Left], label: &str) {
    assert_orphans_kept(d, left, label);
    for orphan in left {
        assert!(
            !d.fs
                .visible_dir(&kagemusha_wallet_slot_dir_v1(&orphan.slot)),
            "{label}: a surviving key received a directory"
        );
    }
}

/// No surviving key or anchor is removed or replaced.
fn assert_orphans_kept(d: &DeviceV1, left: &[Left], label: &str) {
    for orphan in left {
        assert_eq!(d.platform.key_of(&orphan.slot), Some(orphan.key), "{label}");
        assert_eq!(
            d.platform
                .with(|state| state.anchors.get(&orphan.slot).cloned()),
            orphan.anchor,
            "{label}"
        );
        assert_eq!(
            d.platform.key_generation_binding(&orphan.slot),
            Ok(orphan.binding),
            "{label}"
        );
    }
    d.platform
        .with(|state| assert_eq!(state.delete_calls, 0, "{label}"));
}

fn model_owner<R: Root>(root: &R, f: &Fixture) -> Res<Enrolling<R::Fs>> {
    // As `spartan_owner`: no two generated keys are equal.
    root.platform()
        .0
        .with(|state| state.next_key_seed = state.next_key_seed.wrapping_add(1));
    EnrollmentOwnerV1::new(
        provider(root, f.config.scheme.scheme_id())?,
        f.config.clone(),
    )
    .map_err(|(_, error)| format!("owner: {error:?}"))
}

fn begin_attempt<F: KagemushaWalletFsV1>(
    owner: &mut Enrolling<F>,
    f: &Fixture,
    id: &[u8; 32],
) -> Res<PreKeyDispatchV1> {
    PreKeyDispatchV1::decode(
        &owner
            .begin(
                id,
                &enc(&f.account),
                &f.account_public_key(),
                &enc(&f.asset),
            )
            .map_err(fail("begin"))?,
    )
    .map_err(fail("dispatch"))
}

/// The issuer's permit for `dispatch`, the account's authorization and E2–E4.
fn authorize_attempt<F: KagemushaWalletFsV1>(
    owner: &mut Enrolling<F>,
    f: &Fixture,
    dispatch: &PreKeyDispatchV1,
) -> Res<EnrollmentProgressV1> {
    let message = owner
        .accept_permit(&permit(f, dispatch).encode_canonical().unwrap())
        .map_err(fail("accept_permit"))?;
    owner
        .authorize(&f.account_public_key(), &sign(f, &message))
        .map_err(fail("authorize"))
}

/// E5 and the issuer's E6, retained and opened.
fn model_e5_e6<F: KagemushaWalletFsV1>(owner: &mut Enrolling<F>, f: &Fixture) -> Res<Vec<u8>> {
    let request = match owner
        .prepare_request(&f.evidence)
        .map_err(fail("prepare_request"))?
    {
        RequestPreparationV1::AccountChallenge(message) => owner
            .retain_request(&f.account_public_key(), &sign(f, &message))
            .map_err(fail("retain_request"))?,
        RequestPreparationV1::Retained(bytes) => bytes,
    };
    let offered = issuer_result(f, &RequestV1::decode(&request).map_err(fail("E5"))?)
        .encode()
        .map_err(fail("E6"))?;
    let retained = owner
        .accept_credential(&offered)
        .map_err(fail("accept_credential"))?;
    if retained != offered {
        return Err("another E6 is retained for this request".into());
    }
    owner.open_originals().map_err(fail("open_originals"))?;
    Ok(retained)
}

/// A complete enrollment of request `id`; returns its slot.
fn model_enroll<R: Root>(root: &R, f: &Fixture, id: &[u8; 32]) -> Res<Slot> {
    let mut owner = model_owner(root, f)?;
    let dispatch = begin_attempt(&mut owner, f, id)?;
    let slot = match authorize_attempt(&mut owner, f, &dispatch)? {
        EnrollmentProgressV1::Evidence { slot, .. } => KagemushaWalletSlotIdV1(slot),
        other => return Err(format!("enrollment stopped at {}", progress_name(&other))),
    };
    model_e5_e6(&mut owner, f)?;
    Ok(slot)
}

/// Which pre-key records of `ATTEMPT` are durable: (Accepted, Phase, Slot).
fn attempt_records(d: &DeviceV1, f: &Fixture) -> (bool, bool, bool) {
    let reader = provider(d, f.config.scheme.scheme_id()).unwrap();
    let present = |role| reader.prekey_read(&ATTEMPT, role).unwrap().is_some();
    let records = (
        present(PreKeyRecordV1::Accepted),
        present(PreKeyRecordV1::Phase),
        present(PreKeyRecordV1::Slot),
    );
    drop(reader);
    d.fs.restart();
    records
}

/// What Start again does in Native: the holder's abandonment or, for an accepted attempt
/// that selected no slot, the issuer's expiry statement.
fn release<R: Root>(root: &R, f: &Fixture) -> Res<&'static str> {
    let mut owner = model_owner(root, f)?;
    let dispatch = begin_attempt(&mut owner, f, &ATTEMPT)?;
    match owner.abandon() {
        Ok(_) => Ok("abandoned"),
        Err(Error::Phase) if dispatch.previous_permit.is_some() => owner
            .abandon_expired(&expiry_proof(f, &dispatch))
            .map(|_| "expired")
            .map_err(fail("abandon_expired")),
        Err(error) => Err(format!("abandon: {error:?}")),
    }
}

/// Counts of one crash schedule.
#[derive(Debug, Default)]
struct Tally {
    steps: u64,
    interruptions: u32,
    /// The same request continued to its E6.
    resumed: u32,
    /// The request was released by Native and a new request reached its E6.
    restarted: u32,
    /// Interruptions that left the issuer permit durable and no Slot (with or without a Phase).
    permit_without_slot: u32,
    /// Of those: the Phase is durable.
    phase_without_slot: u32,
    /// Of those without a Slot: expiry release followed by a new complete enrollment.
    expired_and_restarted: u32,
    /// Of those: the expiry release was refused.
    expiry_refused: u32,
    /// Interruptions after which Native answers neither resume nor release.
    blocked: Vec<String>,
    /// Interruptions the holder cannot release without a live issuer permit (measured only).
    unreleasable: BTreeMap<String, u32>,
    /// First refusal of each kind.
    refusals: BTreeMap<String, u32>,
}

/// A fresh enrollment interrupted before every storage step, each followed by power loss,
/// on a reinstalled device. After each interruption the application's own next steps must be
/// answered: the retained-request question, then resume or release and start again.
fn schedule(family: Family, orphans: &[Orphan], seed: u8, seeded_too: bool) -> Tally {
    let f = challenged(ATTEMPT_NONCE);
    let (base, left) = reinstalled(family, orphans, seed);
    for binding in left.iter().filter_map(|orphan| orphan.binding) {
        // Each recorded binding names another challenge than this attempt's.
        assert_ne!(binding.challenge_digest, f.challenge.challenge_digest());
    }
    let clean = base.fork();
    let start = clean.fs.steps();
    let slot = model_enroll(&clean, &f, &ATTEMPT).unwrap();
    assert!(left.iter().all(|orphan| orphan.slot != slot));
    assert!(
        left.iter()
            .all(|orphan| clean.platform.key_of(&slot) != Some(orphan.key))
    );
    let mut tally = Tally {
        steps: clean.fs.steps() - start,
        ..Tally::default()
    };
    for step in 0..tally.steps {
        for seeded in [false, true] {
            if seeded && !seeded_too {
                continue;
            }
            let d = base.fork();
            assert_eq!(d.fs.steps(), start);
            d.fs.inject(start + step, KagemushaWalletSimFaultV1::CrashBefore);
            let _ = model_enroll(&d, &f, &ATTEMPT);
            d.power_loss(
                if seeded {
                    KagemushaWalletSimPowerLossV1::Seeded(0x0a11_0000 + step)
                } else {
                    KagemushaWalletSimPowerLossV1::DropUnsynced
                },
                [0xc5; 32],
            );
            tally.interruptions += 1;
            let label = format!("{family:?} {orphans:?} step {step} seeded {seeded}");
            assert_orphans_untouched(&d, &left, &label);
            let (accepted, phase, selected) = attempt_records(&d, &f);

            // The permit is durable and no slot is selected: both ways out are exercised.
            if accepted && !selected {
                tally.permit_without_slot += 1;
                tally.phase_without_slot += u32::from(phase);
                let expired = d.fork();
                match release(&expired, &f) {
                    Ok("expired") => {
                        expired.fs.restart();
                        match model_enroll(&expired, &challenged(0x52), &AGAIN) {
                            Ok(_) => tally.expired_and_restarted += 1,
                            Err(error) => tally
                                .blocked
                                .push(format!("{label}: start again after expiry: {error}")),
                        }
                    }
                    Ok(other) => panic!("{label}: an accepted attempt was released as {other}"),
                    Err(error) => {
                        *tally.refusals.entry(error).or_default() += 1;
                        tally.expiry_refused += 1;
                    }
                }
                assert_orphans_untouched(&expired, &left, &label);
            }
            // Measured only: can the holder release this attempt without the issuer?
            let probe = d.fork();
            if let Err(error) = release(&probe, &f) {
                *tally
                    .unreleasable
                    .entry(format!(
                        "accepted {accepted} phase {phase} slot {selected}: {error}"
                    ))
                    .or_default() += 1;
            }

            // The application's next start with the same retained request.
            let resumed = (|| {
                let mut owner = model_owner(&d, &f)?;
                let dispatch = begin_attempt(&mut owner, &f, &ATTEMPT)?;
                // Every retry first asks for the retained request.
                owner.retained_request().map_err(fail("retained_request"))?;
                match authorize_attempt(&mut owner, &f, &dispatch)? {
                    EnrollmentProgressV1::Evidence { .. } => model_e5_e6(&mut owner, &f).map(drop),
                    other => Err(format!("resumed attempt is {}", progress_name(&other))),
                }
            })();
            d.fs.restart();
            match resumed {
                Ok(()) => tally.resumed += 1,
                Err(why) => {
                    let released = release(&d, &f);
                    d.fs.restart();
                    match released
                        .and_then(|_| model_enroll(&d, &challenged(0x53), &AGAIN).map(drop))
                    {
                        Ok(()) => tally.restarted += 1,
                        Err(error) => {
                            *tally.refusals.entry(why.clone()).or_default() += 1;
                            tally
                                .blocked
                                .push(format!("{label}: resume: {why}; start again: {error}"));
                        }
                    }
                }
            }
            d.fs.restart();
            assert_orphans_untouched(&d, &left, &label);
        }
    }
    // The surviving keys are still exactly what their own provider calls them.
    if family == Family::Apple {
        let mut reader = provider(&base, f.config.scheme.scheme_id()).unwrap();
        for orphan in &left {
            assert_eq!(
                reader.status(&orphan.slot).map(drop),
                Err(KagemushaWalletProviderErrorV1::LostCustody(
                    KagemushaWalletLostCustodyV1::KeyWithoutMarker
                ))
            );
        }
    }
    eprintln!(
        "orphan schedule {family:?} {orphans:?}: {} steps, {} interruptions; resumed {}, \
         restarted {}, blocked {}; permit without slot {} (with phase {}, expired and \
         restarted {}, expiry refused {})",
        tally.steps,
        tally.interruptions,
        tally.resumed,
        tally.restarted,
        tally.blocked.len(),
        tally.permit_without_slot,
        tally.phase_without_slot,
        tally.expired_and_restarted,
        tally.expiry_refused
    );
    for (refusal, count) in &tally.refusals {
        eprintln!("orphan schedule refusal x{count} | {refusal}");
    }
    for (state, count) in &tally.unreleasable {
        eprintln!("orphan schedule not releasable by the holder x{count} | {state}");
    }
    for line in tally.blocked.iter().take(6) {
        eprintln!("orphan schedule blocked | {line}");
    }
    tally
}

/// One surviving funded key, on the platform family that enumerates keys.
#[test]
fn reinstall_residue_of_one_key_never_blocks_an_interrupted_enrollment() {
    let tally = schedule(Family::Apple, &[Orphan::Funded], 0x21, true);
    assert!(
        tally.permit_without_slot > 0,
        "the schedule reaches the window"
    );
    assert_eq!(tally.expiry_refused, 0);
    assert_eq!(tally.expired_and_restarted, tally.permit_without_slot);
    assert!(tally.blocked.is_empty(), "{} blocked", tally.blocked.len());
    assert_eq!(tally.resumed + tally.restarted, tally.interruptions);
    // The expiry statement also releases an attempt that stopped between Phase and Slot.
    assert!(tally.phase_without_slot > 0);
    assert_eq!(tally.unreleasable, BTreeMap::new());
}

/// Several surviving keys of the same and of another scheme.
#[test]
fn reinstall_residue_of_several_keys_never_blocks_an_interrupted_enrollment() {
    let tally = schedule(
        Family::Apple,
        &[
            Orphan::Enrolled,
            Orphan::Funded,
            Orphan::OtherScheme,
            Orphan::Funded,
        ],
        0x61,
        true,
    );
    assert!(
        tally.permit_without_slot > 0,
        "the schedule reaches the window"
    );
    assert_eq!(tally.expiry_refused, 0);
    assert_eq!(tally.expired_and_restarted, tally.permit_without_slot);
    assert!(tally.blocked.is_empty(), "{} blocked", tally.blocked.len());
    assert_eq!(tally.resumed + tally.restarted, tally.interruptions);
    // The expiry statement also releases an attempt that stopped between Phase and Slot.
    assert!(tally.phase_without_slot > 0);
    assert_eq!(tally.unreleasable, BTreeMap::new());
}

/// A surviving key that records no generation binding (as every key does for an adapter that
/// cannot answer the question) keeps every refusal of the schedule: the attempt with a
/// durable permit and no slot is neither resumed nor expired, exactly as before.
#[test]
fn surviving_keys_without_a_known_binding_keep_every_refusal_of_the_schedule() {
    let tally = schedule(Family::Apple, &[Orphan::BareKey], 0x31, false);
    assert!(
        tally.permit_without_slot > 0,
        "the schedule reaches the window"
    );
    assert_eq!(tally.expiry_refused, tally.permit_without_slot);
    assert_eq!(tally.expired_and_restarted, 0);
    assert!(tally.blocked.len() >= tally.permit_without_slot as usize);
    assert_eq!(
        tally.resumed + tally.restarted + u32::try_from(tally.blocked.len()).unwrap(),
        tally.interruptions
    );
}

/// On Android API 26–30 an absent alias cannot prove that its key is gone. A live
/// enrollment still resumes. Expiry cannot release a named PreIntent slot under that answer.
#[test]
fn android_fresh_only_resumes_but_refuses_expiry_when_named_key_absence_is_unknown() {
    let tally = schedule(Family::Android, &[Orphan::Funded], 0xa1, false);
    assert!(tally.phase_without_slot > 0);
    assert!(tally.permit_without_slot > tally.phase_without_slot);
    assert_eq!(tally.expiry_refused, tally.phase_without_slot);
    assert_eq!(
        tally.expired_and_restarted,
        tally.permit_without_slot - tally.phase_without_slot
    );
    assert_eq!(
        tally.unreleasable,
        BTreeMap::from([(
            "accepted true phase true slot false: abandon_expired: Provider(Unavailable(Platform(10)))".to_owned(),
            tally.phase_without_slot,
        )])
    );
    assert!(tally.blocked.is_empty(), "{} blocked", tally.blocked.len());
    assert_eq!(tally.resumed + tally.restarted, tally.interruptions);
}

/// The attempt whose issuer permit is durable and that selected no slot (the application was
/// locked or stopped at the account signature), reopened in a new process.
fn permit_without_slot(d: &DeviceV1, f: &Fixture) {
    let mut owner = model_owner(d, f).unwrap();
    let dispatch = begin_attempt(&mut owner, f, &ATTEMPT).unwrap();
    owner
        .accept_permit(&permit(f, &dispatch).encode_canonical().unwrap())
        .unwrap();
    drop(owner);
    d.fs.restart();
    assert_eq!(attempt_records(d, f), (true, false, false));
}

/// The three answers an application needs at that point, each on its own copy of the device:
/// the retained request, the resumed authorization and the expiry release.
fn answers(d: &DeviceV1, f: &Fixture) -> [Res<String>; 4] {
    let retained = {
        let d = d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            begin_attempt(&mut owner, f, &ATTEMPT)?;
            owner
                .retained_request()
                .map(|request| format!("retained request {}", request.is_some()))
                .map_err(fail("retained_request"))
        })()
    };
    let resumed = {
        let d = d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            let dispatch = begin_attempt(&mut owner, f, &ATTEMPT)?;
            authorize_attempt(&mut owner, f, &dispatch)
                .map(|progress| progress_name(&progress).to_owned())
        })()
    };
    let abandoned = {
        let d = d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            begin_attempt(&mut owner, f, &ATTEMPT)?;
            owner
                .abandon()
                .map(|_| "abandoned".to_owned())
                .map_err(fail("abandon"))
        })()
    };
    let expired = {
        let d = d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            let dispatch = begin_attempt(&mut owner, f, &ATTEMPT)?;
            owner
                .abandon_expired(&expiry_proof(f, &dispatch))
                .map(|_| "expired".to_owned())
                .map_err(fail("abandon_expired"))
        })()
    };
    [retained, resumed, abandoned, expired]
}

/// Surviving keys change none of the answers of an accepted attempt without a slot. Start
/// again's plain abandonment answers `Phase` with or without them: an accepted attempt is
/// released only by the issuer's expiry statement.
#[test]
fn surviving_keys_change_no_answer_of_an_accepted_attempt_without_a_slot() {
    let f = challenged(ATTEMPT_NONCE);
    let expected = [
        Ok("retained request false".to_owned()),
        Ok("Evidence".to_owned()),
        Err("abandon: Phase".to_owned()),
        Ok("expired".to_owned()),
    ];
    let (clean, _) = reinstalled(Family::Apple, &[], 0x11);
    permit_without_slot(&clean, &f);
    assert_eq!(answers(&clean, &f), expected, "no surviving key");
    for orphans in [
        vec![Orphan::Funded],
        vec![Orphan::Enrolled],
        vec![Orphan::OtherScheme],
        vec![
            Orphan::Enrolled,
            Orphan::Funded,
            Orphan::OtherScheme,
            Orphan::Funded,
        ],
    ] {
        let (d, left) = reinstalled(Family::Apple, &orphans, 0x13);
        permit_without_slot(&d, &f);
        let before = sim_snapshot(&d);
        let (generated, signed) = d.platform.with(|s| (s.generate_calls, s.sign_calls));
        let answered = answers(&d, &f);
        for answer in &answered {
            eprintln!("orphan answers {orphans:?} | {answer:?}");
        }
        assert_eq!(answered, expected, "{orphans:?}");
        // The answers were given on copies: the device itself is as it was.
        assert_eq!(
            sim_changes(&before, &sim_snapshot(&d)),
            Vec::<String>::new()
        );
        assert_orphans_untouched(&d, &left, "answers");
        d.platform.with(|s| {
            assert_eq!((s.generate_calls, s.sign_calls), (generated, signed));
        });

        // The resumed attempt takes a slot and a key of its own, and completes.
        let mut owner = model_owner(&d, &f).unwrap();
        let dispatch = begin_attempt(&mut owner, &f, &ATTEMPT).unwrap();
        // The question about the retained request only reads and lists.
        let asked = d.fs.steps();
        assert!(owner.retained_request().unwrap().is_none());
        let trace = d.fs.trace_since(asked);
        assert!(
            trace.iter().all(|step| matches!(
                step,
                KagemushaWalletSimStepV1::Read | KagemushaWalletSimStepV1::List
            )),
            "{orphans:?}: {trace:?}"
        );
        let EnrollmentProgressV1::Evidence { slot, marker, .. } =
            authorize_attempt(&mut owner, &f, &dispatch).unwrap()
        else {
            panic!("{orphans:?}: the resumed attempt reaches its marker")
        };
        assert!(left.iter().all(|orphan| orphan.slot.0 != slot));
        assert!(left.iter().all(|orphan| orphan.key != marker.payment_key));
        model_e5_e6(&mut owner, &f).unwrap();
        drop(owner);
        d.fs.restart();
        assert_orphans_untouched(&d, &left, "resumed");
        d.platform
            .with(|s| assert_eq!(s.generate_calls, generated + 1));
    }
}

/// Everything that is not a positive key, with no file and no Phase or Slot naming it, that
/// records another issuer challenge still refuses, with its unknown answers kept unknown, and
/// publishes nothing.
#[test]
fn unknown_answers_unbound_keys_and_keys_with_a_directory_still_refuse() {
    for case in [
        "key probe unavailable",
        "key enumeration unavailable",
        "key binding unavailable",
        "key without a recorded binding",
        "one of two keys without a recorded binding",
        "key bound to the challenge of this attempt",
        "key bound to the challenge of this attempt under another profile",
        "one of two keys bound to the challenge of this attempt",
        "empty slot directory",
        "slot directory with a stray intent",
    ] {
        // Only the last-named cause differs from the residue that is answered.
        let own_challenge = case.contains("bound to the challenge of this attempt");
        let f = if own_challenge {
            fixture()
        } else {
            challenged(ATTEMPT_NONCE)
        };
        let orphans: &[Orphan] = match case {
            "key without a recorded binding" => &[Orphan::BareKey],
            "one of two keys without a recorded binding" => &[Orphan::BareKey, Orphan::Funded],
            "one of two keys bound to the challenge of this attempt" => {
                &[Orphan::Funded, Orphan::OtherScheme]
            }
            _ => &[Orphan::Funded],
        };
        let (d, mut left) = reinstalled(Family::Apple, orphans, 0x15);
        permit_without_slot(&d, &f);
        let orphan = left[0].slot;
        match case {
            "key probe unavailable" => d.platform.with(|s| s.probe_unavailable = true),
            "key enumeration unavailable" => d.platform.with(|s| {
                s.enumerate_override = Some(Err(KagemushaWalletUnavailableV1::Locked));
            }),
            "key binding unavailable" => d.platform.with(|s| s.binding_unavailable = true),
            "key without a recorded binding" | "one of two keys without a recorded binding" => {
                assert_eq!(left[0].binding, None);
            }
            _ if own_challenge => {
                let bound = left[0].binding.as_mut().unwrap();
                assert_eq!(bound.challenge_digest, f.challenge.challenge_digest());
                if case.ends_with("another profile") {
                    // The challenge alone decides; a profile never makes a key foreign.
                    bound.profile = KagemushaWalletKeyProfileV1::SecureElementOrTee;
                    d.platform.with(|s| {
                        s.generation_originals.get_mut(&orphan).unwrap().0 = *bound;
                    });
                }
            }
            _ => {
                let reader = provider(&d, f.config.scheme.scheme_id()).unwrap();
                crate::kagemusha_wallet_advance_v1::layout::kagemusha_wallet_prepare_slot_dirs_v1(
                    reader.store(),
                    &orphan,
                )
                .unwrap();
                drop(reader);
                d.fs.restart();
                if case == "slot directory with a stray intent" {
                    d.fs.place_unsynced(
                        &kagemusha_wallet_slot_dir_v1(&orphan),
                        "intent.norito",
                        b"lost original",
                    );
                }
            }
        }
        let before = bytes_only(&sim_snapshot(&d));
        let generated = d.platform.with(|s| s.generate_calls);
        let [retained, resumed, abandoned, expired] = answers(&d, &f);
        eprintln!("orphan refusals | {case} | {retained:?} | {resumed:?} | {expired:?}");
        assert!(retained.is_err(), "{case}: {retained:?}");
        assert!(resumed.is_err(), "{case}: {resumed:?}");
        assert!(expired.is_err(), "{case}: {expired:?}");
        assert!(abandoned.is_err(), "{case}: {abandoned:?}");
        match case {
            // An unknown inventory or binding stays unavailable: never absence, never loss.
            "key enumeration unavailable" | "key binding unavailable" => {
                for answer in [&retained, &resumed, &expired] {
                    assert!(
                        answer.as_ref().unwrap_err().contains("Unavailable("),
                        "{case}: {answer:?}"
                    );
                }
            }
            "key probe unavailable" => assert!(
                resumed.as_ref().unwrap_err().contains("Unavailable("),
                "{case}: {resumed:?}"
            ),
            // A key that may be this attempt's own keeps the typed loss, as before.
            _ if own_challenge || case.ends_with("without a recorded binding") => {
                for answer in [&retained, &expired] {
                    assert!(
                        answer
                            .as_ref()
                            .unwrap_err()
                            .contains("unselected custody intent lost"),
                        "{case}: {answer:?}"
                    );
                }
                assert!(
                    resumed.as_ref().unwrap_err().contains("KeyWithoutMarker"),
                    "{case}: {resumed:?}"
                );
            }
            _ => {}
        }
        assert_eq!(
            changed(&before, &bytes_only(&sim_snapshot(&d))),
            Vec::<String>::new()
        );
        assert_eq!(attempt_records(&d, &f), (true, false, false), "{case}");
        d.platform.with(|s| {
            assert_eq!(s.generate_calls, generated, "{case}");
            assert_eq!(s.delete_calls, 0, "{case}");
        });
        match case {
            // The key store does not answer the questions this would ask.
            "key probe unavailable" | "key binding unavailable" => {}
            // The case itself gave this key its directory.
            "empty slot directory" | "slot directory with a stray intent" => {
                assert_orphans_kept(&d, &left, case);
            }
            _ => assert_orphans_untouched(&d, &left, case),
        }
    }
}

/// Remove `path` and everything below it, durably.
fn remove_tree(d: &DeviceV1, parent: &KagemushaWalletCustodyDirV1, name: &str) {
    let dir = parent.child(&KagemushaWalletEntryNameV1::new(name).unwrap());
    for entry in d.fs.visible_names(&dir) {
        if d.fs.visible_file(&dir, &entry).is_some() {
            d.fs.unlink(&dir, &entry).unwrap();
        } else {
            remove_tree(d, &dir, &entry);
        }
    }
    d.fs.sync_dir(&dir).unwrap();
    d.fs.remove_dir(parent, name).unwrap();
    d.fs.sync_dir(parent).unwrap();
}

/// What of an attempt's own selection is lost while its Client and Accepted originals stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lost {
    /// Phase, Slot and the whole slot directory: only the key (and anchor) remain.
    Everything,
    /// Phase and Slot; the slot directory keeps its originals.
    PhaseAndSlot,
    /// Phase and Slot; the slot directory is emptied but still exists.
    PhaseSlotAndContents,
    /// Slot and the directory; the Phase still names the slot.
    SlotAndDirectory,
    /// Phase and the directory; the Slot selection remains.
    PhaseAndDirectory,
}

/// An attempt that selected its slot and generated its key (enrolled, or funded with a
/// journal), then lost part of that selection. Returns the device, the fixture, the lost
/// slot and, for a funded wallet, its retained E6.
fn lost_selection(lost: Lost, funded: bool, seed: u8) -> (Old, Slot, Option<Vec<u8>>) {
    let old = build_old(
        if funded {
            Residue::Funded
        } else {
            Residue::MarkerOnly
        },
        Family::Apple,
        seed,
    );
    let slot = old.slot.unwrap();
    let e6 = funded.then(|| {
        classic_view(&old.d, old.f.config.scheme.scheme_id(), &slot)
            .unwrap()
            .e6
            .unwrap()
    });
    old.d.fs.restart();
    let root = KagemushaWalletCustodyDirV1::root();
    let prekey = |role: &str| format!("prekey-{}-{role}.norito", hex::encode(OLD_ID));
    if lost != Lost::SlotAndDirectory {
        old.d.fs.unlink(&root, &prekey("phase")).unwrap();
    }
    if lost != Lost::PhaseAndDirectory {
        old.d.fs.unlink(&root, &prekey("slot")).unwrap();
    }
    old.d.fs.sync_dir(&root).unwrap();
    let slots = crate::kagemusha_wallet_advance_v1::layout::kagemusha_wallet_slots_dir_v1();
    let name = slot.dir_name();
    match lost {
        Lost::PhaseAndSlot => {}
        Lost::PhaseSlotAndContents => {
            let dir = kagemusha_wallet_slot_dir_v1(&slot);
            for entry in old.d.fs.visible_names(&dir) {
                if old.d.fs.visible_file(&dir, &entry).is_some() {
                    old.d.fs.unlink(&dir, &entry).unwrap();
                } else {
                    remove_tree(&old.d, &dir, &entry);
                }
            }
            old.d.fs.sync_dir(&dir).unwrap();
        }
        _ => remove_tree(&old.d, &slots, name.as_str()),
    }
    // The loss is durable, and the next process starts on another boot.
    old.d
        .power_loss(KagemushaWalletSimPowerLossV1::DropUnsynced, [0xc7; 32]);
    for role in ["client", "accepted"] {
        assert!(old.d.fs.visible_file(&root, &prekey(role)).is_some());
    }
    assert!(old.d.platform.key_of(&slot).is_some());
    (old, slot, e6)
}

/// The same four answers for the retained request `OLD_ID` of a lost selection.
fn lost_answers(old: &Old) -> [Res<String>; 3] {
    let f = &old.f;
    let retained = {
        let d = old.d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            begin_attempt(&mut owner, f, &OLD_ID)?;
            owner
                .retained_request()
                .map(|request| format!("retained request {}", request.is_some()))
                .map_err(fail("retained_request"))
        })()
    };
    let resumed = {
        let d = old.d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            let dispatch = begin_attempt(&mut owner, f, &OLD_ID)?;
            authorize_attempt(&mut owner, f, &dispatch)
                .map(|progress| progress_name(&progress).to_owned())
        })()
    };
    let expired = {
        let d = old.d.fork();
        (|| {
            let mut owner = model_owner(&d, f)?;
            let dispatch = begin_attempt(&mut owner, f, &OLD_ID)?;
            if dispatch.previous_permit.is_none() {
                return Err("no resumed dispatch".to_owned());
            }
            owner
                .abandon_expired(&expiry_proof(f, &dispatch))
                .map(|_| "expired".to_owned())
                .map_err(fail("abandon_expired"))
        })()
    };
    [retained, resumed, expired]
}

/// This very attempt's selection is lost in part: whatever still names the slot (a Phase, a
/// Slot selection, or a directory, even an empty one) keeps every refusal. Nothing is
/// published and no key is generated.
#[test]
fn a_partly_lost_selection_of_the_same_attempt_still_refuses() {
    for lost in [
        Lost::PhaseAndSlot,
        Lost::PhaseSlotAndContents,
        Lost::SlotAndDirectory,
        Lost::PhaseAndDirectory,
    ] {
        for funded in [false, true] {
            let (old, slot, _) = lost_selection(lost, funded, 0x71);
            let before = bytes_only(&sim_snapshot(&old.d));
            let key = old.d.platform.key_of(&slot).unwrap();
            let generated = old.d.platform.with(|s| s.generate_calls);
            let answered = lost_answers(&old);
            eprintln!("orphan lost selection {lost:?} funded {funded} | {answered:?}");
            for answer in &answered {
                assert!(answer.is_err(), "{lost:?} funded {funded}: {answer:?}");
            }
            assert_eq!(
                changed(&before, &bytes_only(&sim_snapshot(&old.d))),
                Vec::<String>::new()
            );
            assert_eq!(old.d.platform.key_of(&slot), Some(key));
            old.d.platform.with(|s| {
                assert_eq!(s.generate_calls, generated);
                assert_eq!(s.delete_calls, 0);
            });
        }
    }
}

/// This very attempt's Phase, Slot and directory are all lost while its Client and Accepted
/// originals stay. No file tells its key from the key of an earlier installation, but the key
/// does: it records the challenge of the permit this request still holds. Every answer stays
/// a refusal, nothing is published and no second key is generated for the request.
#[test]
fn a_wholly_lost_selection_of_the_same_attempt_still_refuses() {
    for funded in [false, true] {
        let (old, lost, _) = lost_selection(Lost::Everything, funded, 0x73);
        let key = old.d.platform.key_of(&lost).unwrap();
        let anchor = old.d.platform.with(|s| s.anchors.get(&lost).cloned());
        assert!(anchor.is_some());
        assert!(!old.d.fs.visible_dir(&kagemusha_wallet_slot_dir_v1(&lost)));
        assert_eq!(
            old.d
                .platform
                .key_generation_binding(&lost)
                .unwrap()
                .unwrap()
                .challenge_digest,
            old.f.challenge.challenge_digest()
        );
        let before = bytes_only(&sim_snapshot(&old.d));
        let generated = old.d.platform.with(|s| s.generate_calls);
        let [retained, resumed, expired] = lost_answers(&old);
        eprintln!(
            "orphan lost selection Everything funded {funded} | {retained:?} | {resumed:?} | \
             {expired:?}"
        );
        for answer in [&retained, &expired] {
            assert!(
                answer
                    .as_ref()
                    .unwrap_err()
                    .contains("unselected custody intent lost"),
                "funded {funded}: {answer:?}"
            );
        }
        assert!(
            resumed.as_ref().unwrap_err().contains("KeyWithoutMarker"),
            "funded {funded}: {resumed:?}"
        );
        assert_eq!(
            changed(&before, &bytes_only(&sim_snapshot(&old.d))),
            Vec::<String>::new()
        );
        assert_eq!(old.d.platform.key_of(&lost), Some(key));
        assert_eq!(
            old.d.platform.with(|s| s.anchors.get(&lost).cloned()),
            anchor
        );
        old.d.platform.with(|s| {
            assert_eq!(s.generate_calls, generated);
            assert_eq!(s.delete_calls, 0);
        });
    }
}

/// The same device and the same surviving key and anchor, with the lost attempt's Client and
/// Accepted gone too, under an attempt that holds the permit of another challenge: the key is
/// a key of an earlier installation. The request has no retained E5, the resumed permit
/// selects a new slot and a new key, expiry releases it, the surviving key and its anchor stay
/// exactly as they are, and the credential the issuer signed for the surviving key is refused
/// for the new one.
#[test]
fn the_same_surviving_key_never_blocks_an_attempt_under_another_challenge() {
    for funded in [false, true] {
        let (old, lost, old_e6) = lost_selection(Lost::Everything, funded, 0x75);
        let root = KagemushaWalletCustodyDirV1::root();
        for role in ["client", "accepted"] {
            old.d
                .fs
                .unlink(
                    &root,
                    &format!("prekey-{}-{role}.norito", hex::encode(OLD_ID)),
                )
                .unwrap();
        }
        old.d.fs.sync_dir(&root).unwrap();
        old.d
            .power_loss(KagemushaWalletSimPowerLossV1::DropUnsynced, [0xc9; 32]);
        let d = &old.d;
        let f = challenged(ATTEMPT_NONCE);
        let key = d.platform.key_of(&lost).unwrap();
        let anchor = d.platform.with(|s| s.anchors.get(&lost).cloned());
        assert!(anchor.is_some());
        let bound = d.platform.key_generation_binding(&lost).unwrap().unwrap();
        assert_eq!(bound.challenge_digest, old.f.challenge.challenge_digest());
        assert_ne!(bound.challenge_digest, f.challenge.challenge_digest());

        permit_without_slot(d, &f);
        let generated = d.platform.with(|s| s.generate_calls);
        let answered = answers(d, &f);
        eprintln!("orphan other challenge funded {funded} | {answered:?}");
        assert_eq!(
            answered,
            [
                Ok("retained request false".to_owned()),
                Ok("Evidence".to_owned()),
                Err("abandon: Phase".to_owned()),
                Ok("expired".to_owned()),
            ],
            "funded {funded}"
        );

        let mut owner = model_owner(d, &f).unwrap();
        let dispatch = begin_attempt(&mut owner, &f, &ATTEMPT).unwrap();
        assert!(dispatch.previous_permit.is_some());
        assert!(owner.retained_request().unwrap().is_none());
        let EnrollmentProgressV1::Evidence { slot, marker, .. } =
            authorize_attempt(&mut owner, &f, &dispatch).unwrap()
        else {
            panic!("the resumed permit reaches a marker")
        };
        assert_ne!(slot, lost.0, "never the surviving alias");
        assert_ne!(marker.payment_key, key, "never the surviving key");
        let RequestPreparationV1::AccountChallenge(message) =
            owner.prepare_request(&f.evidence).unwrap()
        else {
            panic!("no E5 of the surviving key is recovered")
        };
        let request = owner
            .retain_request(&f.account_public_key(), &sign(&f, &message))
            .unwrap();
        if let Some(old_e6) = &old_e6 {
            // The credential of the surviving key never attaches to the new key.
            assert!(owner.accept_credential(old_e6).is_err());
            assert!(owner.retained_result().unwrap().is_none());
        }
        let issued = issuer_result(&f, &RequestV1::decode(&request).unwrap())
            .encode()
            .unwrap();
        assert_eq!(owner.accept_credential(&issued).unwrap(), issued);
        let mut reader = owner.into_provider();
        assert_eq!(
            reader.status(&lost).map(drop),
            Err(KagemushaWalletProviderErrorV1::LostCustody(
                KagemushaWalletLostCustodyV1::KeyWithoutMarker
            ))
        );
        drop(reader);
        assert_eq!(d.platform.key_of(&lost), Some(key));
        assert_eq!(d.platform.with(|s| s.anchors.get(&lost).cloned()), anchor);
        assert_eq!(d.platform.key_generation_binding(&lost), Ok(Some(bound)));
        assert!(!d.fs.visible_dir(&kagemusha_wallet_slot_dir_v1(&lost)));
        d.platform.with(|s| {
            assert_eq!(s.generate_calls, generated + 1);
            assert_eq!(s.delete_calls, 0);
        });
    }
}
