//! Real World retention guards with explicitly local package-verifier fixtures.
use super::*;
use crate::kagemusha_wallet_v1::account_binding::{self, Binding};

fn retained_rows(state: &State) -> BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>> {
    state
        .view()
        .world
        .kagemusha_wallet_ledger()
        .iter()
        .map(|(key, value)| (*key, value.clone()))
        .collect()
}

fn retain(state: &mut State, memory: &Memory, height: u64) -> Binding {
    let activation: KagemushaWalletActivationV1 = fixture("KagemushaWalletActivationV1");
    assert_eq!(
        activation.credential.body.account_digest,
        kagemusha_wallet_account_digest_v1(&memory.authority).unwrap()
    );
    let binding = Binding::from_credential(&activation.credential).unwrap();
    transact(state, height, |tx| {
        wsv::WsvLedger::new(tx, &memory.authority)?.retain_credential(&CredentialRecord {
            credential: activation.credential,
            certificates: activation.certificates,
        })
    })
    .unwrap();
    binding
}

#[test]
fn observed_credential_blocks_only_its_account_and_preserves_exact_retries() {
    let memory = Memory::new();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let binding = retain(&mut state, &memory, 2);
    let before = retained_rows(&state);
    retain(&mut state, &memory, 3);
    assert_eq!(before, retained_rows(&state));
    assert!(account_has_unresolved_wallet(&state.view().world, &memory.authority).unwrap());
    assert!(
        !account_has_unresolved_wallet(&state.view().world, &memory.registration.reserve).unwrap()
    );
    let funds = balance(&state, &memory, &memory.authority);
    let error = transact(&mut state, 4, |tx| {
        Unregister::account(memory.authority.clone())
            .execute(&memory.authority, tx)
            .map_err(Error::from)
    })
    .unwrap_err();
    assert!(error.to_string().contains("ledger-observed KAGEMUSHA"));
    assert_eq!(funds, balance(&state, &memory, &memory.authority));
    assert_eq!(before, retained_rows(&state));
    assert!(
        state
            .view()
            .world
            .accounts()
            .get(&memory.authority)
            .is_some()
    );
    let bytes = storage::encode(&binding).unwrap();
    let decoded: Binding = storage::decode(&bytes, account_binding::CAP).unwrap();
    assert_eq!(binding, decoded);
    assert_eq!(bytes, storage::encode(&decoded).unwrap());
}

#[test]
fn activation_retains_binding_atomically_and_closed_loads_remain_unresolved() {
    let memory = Memory::new();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let activation: KagemushaWalletActivationV1 = fixture("KagemushaWalletActivationV1");
    let binding = Binding::from_credential(&activation.credential).unwrap();
    let before = retained_rows(&state);
    assert!(
        transact(&mut state, 2, |tx| {
            activate(
                &mut wsv::WsvLedger::new(tx, &memory.authority)?,
                &Verifier::new(true),
                &activation,
            )?;
            Err::<(), _>(Error::Unavailable) // enclosing transaction must roll back all new rows
        })
        .is_err()
    );
    assert_eq!(before, retained_rows(&state));
    transact(&mut state, 2, |tx| {
        activate(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &activation,
        )
    })
    .unwrap();
    assert!(retained_rows(&state).contains_key(&binding.reference_key()));
    let activated = retained_rows(&state);
    transact(&mut state, 3, |tx| {
        activate(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &activation,
        )
    })
    .unwrap();
    assert_eq!(activated, retained_rows(&state));
    // The package fixture proves a later head. Only its ordinal is seeded locally;
    // this is guard/orchestration coverage, not real native-proof qualification.
    let close: KagemushaWalletCloseLoadsV1 = fixture("KagemushaWalletCloseLoadsV1");
    assert_eq!(
        close.credential.body.wallet_id,
        activation.credential.body.wallet_id
    );
    transact(&mut state, 4, |tx| {
        let key = storage::key(
            storage::WALLET,
            close.credential.body.scheme_id,
            close.credential.body.wallet_id,
        );
        let mut wallet: WalletRecord = storage::decode(
            tx.world.kagemusha_wallet_ledger.get(&key).unwrap(),
            storage::WALLET_CAP,
        )?;
        wallet.next_load = close.package.statement.next_load;
        tx.world
            .kagemusha_wallet_ledger
            .insert(key, storage::encode(&wallet)?);
        close_loads(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &close,
        )
    })
    .unwrap();
    assert!(account_has_unresolved_wallet(&state.view().world, &memory.authority).unwrap());
    assert!(
        transact(&mut state, 5, |tx| Unregister::account(
            memory.authority.clone()
        )
        .execute(&memory.authority, tx)
        .map_err(Error::from))
        .unwrap_err()
        .to_string()
        .contains("ledger-observed KAGEMUSHA")
    );
}

#[test]
fn genuinely_unused_abandonment_releases_only_this_retention_guard() {
    let memory = Memory::new();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let binding = retain(&mut state, &memory, 2);
    let abandonment: KagemushaWalletAbandonmentV1 = fixture("KagemushaWalletAbandonmentV1");
    assert_eq!(
        binding.key(),
        account_binding::binding_key(
            abandonment.control.body.scheme_id,
            abandonment.control.body.wallet_id
        )
    );
    transact(&mut state, 3, |tx| {
        abandon(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &abandonment,
        )
    })
    .unwrap();
    assert!(!account_has_unresolved_wallet(&state.view().world, &memory.authority).unwrap());
    let rows = retained_rows(&state);
    assert!(
        rows.contains_key(&binding.reference_key()),
        "history must remain"
    );
    storage::validate_snapshot(rows.iter(), |key| rows.get(key).map(Vec::as_slice)).unwrap();
}

#[test]
fn restored_bindings_require_both_directions_and_originals_without_repair() {
    let memory = Memory::new();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let binding = retain(&mut state, &memory, 2);
    let rows = retained_rows(&state);
    let check = |rows: &BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>>| {
        storage::validate_snapshot(rows.iter(), |key| rows.get(key).map(Vec::as_slice))
    };
    check(&rows).unwrap();
    let credential_key = rows
        .keys()
        .find(|key| key.components().0 == storage::CREDENTIAL)
        .copied()
        .unwrap();
    for key in [binding.key(), binding.reference_key(), credential_key] {
        let mut missing = rows.clone();
        missing.remove(&key);
        assert!(check(&missing).is_err(), "missing {key:?}");
        let mut malformed = rows.clone();
        malformed.insert(key, vec![0]);
        assert!(check(&malformed).is_err(), "malformed {key:?}");
    }
    let mut old = rows.clone();
    old.remove(&binding.key());
    old.remove(&binding.reference_key());
    assert!(
        check(&old).is_err(),
        "older populated snapshots must not imply no references"
    );
    let mut orphan = rows.clone();
    let (_, namespace, _, entry) = binding.reference_key().components();
    orphan.insert(
        storage::entry_key(
            account_binding::ACCOUNT_REFERENCE,
            namespace,
            [7; 32],
            entry,
        ),
        rows[&binding.reference_key()].clone(),
    );
    assert!(check(&orphan).is_err());
    transact(&mut state, 3, |tx| {
        tx.world
            .kagemusha_wallet_ledger
            .remove(binding.reference_key());
        let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
        let activation: KagemushaWalletActivationV1 = fixture("KagemushaWalletActivationV1");
        assert!(
            ledger
                .retain_credential(&CredentialRecord {
                    credential: activation.credential,
                    certificates: activation.certificates
                })
                .is_err(),
            "retry cannot repair missing history"
        );
        Err::<(), _>(Error::Unavailable)
    })
    .unwrap_err();
    assert_eq!(rows, retained_rows(&state));
}

#[test]
fn request_retention_keeps_receiver_binding_and_cannot_restore_without_it() {
    let mut memory = Memory::new();
    memory.history = true;
    let claim: KagemushaWalletFeeClaimV1 = fixture("KagemushaWalletFeeClaimV1");
    let request = memory.fee_inputs(&claim).unwrap().request;
    let binding = Binding::from_credential(&request.receiver_credential).unwrap();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    for height in [2, 3] {
        transact(&mut state, height, |tx| {
            wsv::WsvLedger::new(tx, &memory.authority)?.retain_request(request.clone())
        })
        .unwrap();
    }
    let rows = retained_rows(&state);
    assert!(rows.contains_key(&binding.key()));
    assert!(rows.contains_key(&binding.reference_key()));
    storage::validate_snapshot(rows.iter(), |key| rows.get(key).map(Vec::as_slice)).unwrap();
    let mut missing = rows.clone();
    for key in [
        binding.key(),
        binding.reference_key(),
        storage::key(
            storage::CREDENTIAL,
            request.body.scheme_id,
            request.receiver_credential.credential_digest(),
        ),
    ] {
        missing.remove(&key);
    }
    assert!(
        storage::validate_snapshot(missing.iter(), |key| missing.get(key).map(Vec::as_slice))
            .is_err()
    );
}

#[test]
fn binding_keeps_first_credential_across_renewal_and_refuses_account_substitution() {
    let activation: KagemushaWalletActivationV1 = fixture("KagemushaWalletActivationV1");
    let original = activation.credential;
    let binding = Binding::from_credential(&original).unwrap();
    // Only the stable-binding predicate is under test; this is not a newly signed credential.
    let mut renewed = original;
    renewed.body.renewal_sequence += 1;
    renewed.body.issued_at_ms += 1;
    binding.matches_credential(&renewed).unwrap();
    assert_ne!(binding, Binding::from_credential(&renewed).unwrap());
    renewed.body.account_digest = [11; 32];
    assert!(binding.matches_credential(&renewed).is_err());
}

#[test]
fn activation_and_later_certificate_sets_preserve_first_original_in_both_orders() {
    let activation: KagemushaWalletActivationV1 = fixture("KagemushaWalletActivationV1");
    let unload: KagemushaWalletUnloadClaimV1 = fixture("KagemushaWalletUnloadClaimV1");
    assert_eq!(activation.credential, unload.credential);
    assert!(unload.certificates.certificates.len() > activation.certificates.certificates.len());
    let retained = CredentialRecord {
        credential: unload.credential,
        certificates: unload.certificates,
    };
    let key = storage::key(
        storage::CREDENTIAL,
        retained.credential.body.scheme_id,
        retained.credential.credential_digest(),
    );
    for retain_first in [false, true] {
        let memory = Memory::new();
        let mut state = world_state(&memory, true);
        register(&mut state, &memory, 1).unwrap();
        let mut first = None;
        for (offset, retain_now) in [retain_first, !retain_first].into_iter().enumerate() {
            transact(&mut state, 2 + offset as u64, |tx| {
                let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
                if retain_now {
                    ledger.retain_credential(&retained)
                } else {
                    activate(&mut ledger, &Verifier::new(true), &activation)
                }
            })
            .unwrap();
            let current = retained_rows(&state)[&key].clone();
            if let Some(first) = &first {
                assert_eq!(&current, first);
            } else {
                first = Some(current);
            }
        }
        let rows = retained_rows(&state);
        for certificate in &retained.certificates.certificates {
            assert!(rows.contains_key(&storage::key(
                storage::CERTIFICATE,
                retained.credential.body.scheme_id,
                certificate.certificate_digest()
            )));
        }
        storage::validate_snapshot(rows.iter(), |key| rows.get(key).map(Vec::as_slice)).unwrap();
    }
}

#[test]
fn retained_request_adds_verified_certificates_without_replacing_credential_original() {
    let mut memory = Memory::new();
    memory.history = true;
    let claim: KagemushaWalletFeeClaimV1 = fixture("KagemushaWalletFeeClaimV1");
    let request = memory.fee_inputs(&claim).unwrap().request;
    let issuer = *request
        .certificates
        .certificate(
            &request.receiver_credential.body.issuer_certificate,
            KagemushaWalletSignerRoleV1::Enrollment,
        )
        .unwrap();
    let narrow = CredentialRecord {
        credential: request.receiver_credential,
        certificates: KagemushaWalletCertificateSetV1::new(vec![issuer]).unwrap(),
    };
    assert!(request.certificates.certificates.len() > narrow.certificates.certificates.len());
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    transact(&mut state, 2, |tx| {
        wsv::WsvLedger::new(tx, &memory.authority)?.retain_credential(&narrow)
    })
    .unwrap();
    let key = storage::key(
        storage::CREDENTIAL,
        narrow.credential.body.scheme_id,
        narrow.credential.credential_digest(),
    );
    let first = retained_rows(&state)[&key].clone();
    transact(&mut state, 3, |tx| {
        wsv::WsvLedger::new(tx, &memory.authority)?.retain_request(request.clone())
    })
    .unwrap();
    let rows = retained_rows(&state);
    assert_eq!(rows[&key], first);
    for certificate in &request.certificates.certificates {
        assert!(rows.contains_key(&storage::key(
            storage::CERTIFICATE,
            request.body.scheme_id,
            certificate.certificate_digest()
        )));
    }
    storage::validate_snapshot(rows.iter(), |key| rows.get(key).map(Vec::as_slice)).unwrap();
}

#[test]
fn snapshot_predecessor_cannot_hide_missing_reference_behind_valid_current_state() {
    let memory = Memory::new();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let binding = retain(&mut state, &memory, 2);
    let reference = retained_rows(&state)[&binding.reference_key()].clone();
    // Deliberate test-only corrupt generations: no production writer removes or repairs indexes.
    transact(&mut state, 3, |tx| {
        tx.world
            .kagemusha_wallet_ledger
            .remove(binding.reference_key());
        Ok(())
    })
    .unwrap();
    transact(&mut state, 4, |tx| {
        tx.world
            .kagemusha_wallet_ledger
            .insert(binding.reference_key(), reference);
        Ok(())
    })
    .unwrap();
    let encoded = norito::json::to_json(&state.world.kagemusha_wallet_ledger).unwrap();
    let restored: mv::storage::Storage<KagemushaWalletLedgerKeyV1, Vec<u8>> =
        norito::json::from_str(&encoded).unwrap();
    let current = restored.view();
    storage::validate_snapshot(current.iter(), |key| current.get(key).map(Vec::as_slice)).unwrap();
    let previous = restored.block_and_revert();
    assert!(
        storage::validate_snapshot(previous.iter(), |key| previous.get(key).map(Vec::as_slice))
            .is_err()
    );
}
