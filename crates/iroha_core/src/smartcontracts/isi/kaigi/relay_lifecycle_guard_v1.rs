//! Keep live Kaigi relay routes bound to their registered HPKE keys.

use super::{
    AccountId, Error, IndexedKaigiDependency, KAIGI_DEPENDENCY_ACTIVE_CALL, RouteRelays,
    StateTransaction, relay_error, validate_indexed_kaigi_dependency,
};
use crate::state::range_bounds::index_members;

/// Reject changing a relay's route while a live call's usable manifest names its exact ID.
///
/// An expired manifest cannot route traffic, so it stops pinning the relay: an
/// abandoned call must not keep a compromised key or a retired relay in place. Its
/// host has to set a fresh manifest, which is admitted only from live descriptors.
///
/// The reverse index narrows the search to this relay, but each indexed call is
/// decoded and checked against authoritative metadata before it can block the
/// operation. An invalid locator is an invariant failure, not permission to
/// strand a route.
pub(super) fn ensure_no_active_manifest_reference(
    state_transaction: &StateTransaction<'_, '_>,
    relay_id: &AccountId,
    operation: &str,
) -> Result<(), Error> {
    let now_ms = state_transaction.block_unix_timestamp_ms();
    for dependency in index_members(
        &state_transaction.world.kaigi_account_dependencies,
        relay_id,
    ) {
        if dependency.0 < KAIGI_DEPENDENCY_ACTIVE_CALL {
            continue;
        }
        let indexed =
            validate_indexed_kaigi_dependency(&state_transaction.world, relay_id, dependency)
                .map_err(|error| {
                    state_transaction
                        .world
                        .attempt_error_to_instruction_error(error)
                })?;
        let (call, route) = match &indexed {
            IndexedKaigiDependency::ActiveCall(record) => (
                &record.id,
                record.relay_manifest.as_ref().map(RouteRelays::from),
            ),
            IndexedKaigiDependency::TypedCall(call) => {
                (&call.id, call.relay_route.as_ref().map(RouteRelays::from))
            }
            IndexedKaigiDependency::RelayRegistration | IndexedKaigiDependency::RelayFeedback => {
                return Err(Error::InvariantViolation(
                    "Kaigi active-call dependency changed kind during relay preflight".into(),
                ));
            }
        };
        if route.is_some_and(|route| {
            route.expiry_ms > now_ms && route.hops.iter().any(|hop| hop.relay_id == relay_id)
        }) {
            return Err(relay_error(format!(
                "cannot {operation} relay {relay_id}: active Kaigi {call} manifest still references its registered HPKE key"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::store_kaigi_record_for_testing;
    use super::super::test_relay_hpke_key;
    use super::super::tests::{
        assert_invariant_error, assert_smart_contract_error, load_call_record,
        load_relay_registration, register_manifest_relays, sample_ids, sample_manifest,
        with_state_transaction, with_state_transaction_at,
    };
    use super::*;
    use crate::{smartcontracts::isi::Execute, state::WorldReadOnly};
    use iroha_data_model::{
        HasMetadata,
        isi::kaigi::{
            CreateKaigi, EndKaigi, RegisterKaigiRelay, ReportKaigiRelayHealth,
            SetKaigiRelayManifest, UnregisterKaigiRelay,
        },
        kaigi::{
            KAIGI_RELAY_LEASE_MS_V1, KaigiId, KaigiRecord, KaigiRelayHealthStatus, KaigiStatus,
            NewKaigi, kaigi_relay_lease_key,
        },
        prelude::{Account, Domain, Register},
    };
    use iroha_model_base::name::Name;
    use iroha_test_samples::ALICE_ID;
    use std::str::FromStr;

    #[test]
    fn live_manifest_blocks_relay_key_rotation_and_unregister_until_host_end() {
        let (domain, host, _) = sample_ids();
        let call = KaigiId::new(
            domain.clone(),
            Name::from_str("relay-route-retention").expect("call name"),
        );
        let manifest = sample_manifest();
        let relay = manifest.hops[0].relay_id.clone();
        with_state_transaction(|stx| {
            Register::domain(Domain::new(domain.clone()))
                .execute(&ALICE_ID, stx)
                .expect("register call and relay home domain");
            Register::account(Account::new(host.clone()))
                .execute(&ALICE_ID, stx)
                .expect("register host");
            register_manifest_relays(stx, &domain, &manifest);
            let mut template = NewKaigi::with_defaults(call.clone(), host.clone());
            template.relay_manifest = Some(manifest.clone());
            CreateKaigi {
                call: template,
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .execute(&host, stx)
            .expect("create a call with a live registered route");
            stx.world.take_external_events();

            let mut registration =
                load_relay_registration(stx, &domain, &relay).expect("relay has a registered key");
            registration.bandwidth_class = 2;
            RegisterKaigiRelay {
                relay: registration.clone(),
            }
            .execute(&relay, stx)
            .expect("bandwidth-only update does not strand the route");
            stx.world.take_external_events();
            let previous_record: KaigiRecord = load_call_record(stx, &call);
            let internal_events_before = stx.world.internal_event_buf.len();

            let mut rotated = registration.clone();
            rotated.hpke_public_key = test_relay_hpke_key(0xAB);
            let error = RegisterKaigiRelay {
                relay: rotated.clone(),
            }
            .execute(&relay, stx)
            .expect_err("a live manifest must pin the old HPKE key");
            assert_smart_contract_error(error, "active Kaigi");
            assert_eq!(
                load_relay_registration(stx, &domain, &relay),
                Some(registration.clone())
            );
            assert_eq!(load_call_record(stx, &call), previous_record);
            assert!(stx.world.take_external_events().is_empty());
            assert_eq!(stx.world.internal_event_buf.len(), internal_events_before);

            let error = UnregisterKaigiRelay {
                relay_id: relay.clone(),
            }
            .execute(&relay, stx)
            .expect_err("a live manifest must retain its relay registration");
            assert_smart_contract_error(error, "active Kaigi");
            assert_eq!(
                load_relay_registration(stx, &domain, &relay),
                Some(registration)
            );
            assert_eq!(load_call_record(stx, &call), previous_record);
            assert!(stx.world.take_external_events().is_empty());
            assert_eq!(stx.world.internal_event_buf.len(), internal_events_before);

            EndKaigi {
                call_id: call.clone(),
                ended_at_ms: None,
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .execute(&host, stx)
            .expect("the actual host ends the call");
            assert_eq!(load_call_record(stx, &call).status, KaigiStatus::Ended);
            stx.world.take_external_events();
            RegisterKaigiRelay {
                relay: rotated.clone(),
            }
            .execute(&relay, stx)
            .expect("key rotation is available after the retained call ends");
            assert_eq!(load_relay_registration(stx, &domain, &relay), Some(rotated));
            stx.world.take_external_events();
            UnregisterKaigiRelay {
                relay_id: relay.clone(),
            }
            .execute(&relay, stx)
            .expect("retirement is available after the retained call ends");
            assert!(load_relay_registration(stx, &domain, &relay).is_none());
        });
    }

    #[test]
    fn expired_manifest_stops_pinning_its_relays() {
        let (domain, host, _) = sample_ids();
        let call = KaigiId::new(
            domain.clone(),
            Name::from_str("abandoned-call").expect("call name"),
        );
        let manifest = sample_manifest();
        let expiry_ms = manifest.expiry_ms;
        let relay = manifest.hops[0].relay_id.clone();
        let seed = |stx: &mut StateTransaction<'_, '_>| {
            Register::domain(Domain::new(domain.clone()))
                .execute(&ALICE_ID, stx)
                .expect("register call and relay home domain");
            Register::account(Account::new(host.clone()))
                .execute(&ALICE_ID, stx)
                .expect("register host");
            register_manifest_relays(stx, &domain, &manifest);
            let mut template = NewKaigi::with_defaults(call.clone(), host.clone());
            template.relay_manifest = Some(manifest.clone());
            // The host has gone: the call stays live, and nothing refreshes its manifest.
            store_kaigi_record_for_testing(stx, &KaigiRecord::from_new(&template, 0))
                .expect("store the abandoned call");
            load_relay_registration(stx, &domain, &relay).expect("relay registration")
        };
        // Up to the instant it expires, the manifest still protects its route.
        with_state_transaction_at(expiry_ms - 1, |stx| {
            let mut rotated = seed(stx);
            rotated.hpke_public_key = test_relay_hpke_key(0xAB);
            let error = RegisterKaigiRelay { relay: rotated }
                .execute(&relay, stx)
                .expect_err("a usable manifest pins the relay key");
            assert_smart_contract_error(error, "active Kaigi");
        });
        with_state_transaction_at(expiry_ms, |stx| {
            let mut rotated = seed(stx);
            rotated.hpke_public_key = test_relay_hpke_key(0xAB);
            RegisterKaigiRelay {
                relay: rotated.clone(),
            }
            .execute(&relay, stx)
            .expect("an expired manifest no longer pins the relay key");
            assert_eq!(load_relay_registration(stx, &domain, &relay), Some(rotated));
            UnregisterKaigiRelay {
                relay_id: relay.clone(),
            }
            .execute(&relay, stx)
            .expect("an expired manifest no longer blocks retirement");
            assert!(load_relay_registration(stx, &domain, &relay).is_none());
            stx.world.take_external_events();
            let error = ReportKaigiRelayHealth {
                call_id: call.clone(),
                relay_id: relay.clone(),
                status: KaigiRelayHealthStatus::Degraded,
                reported_at_ms: expiry_ms - 1,
                notes: None,
            }
            .execute(&host, stx)
            .expect_err("a retired relay must not regain feedback through an expired manifest");
            assert_smart_contract_error(error, "expiry");
            assert!(
                super::super::load_relay_feedback(stx, &relay)
                    .unwrap()
                    .is_none()
            );
            assert!(
                !stx.world
                    .domain(&domain)
                    .unwrap()
                    .metadata()
                    .contains(&kaigi_relay_lease_key(&relay).unwrap())
            );
            assert!(stx.world.take_external_events().is_empty());
            // The retained call keeps its self-contained historical manifest.
            assert_eq!(
                load_call_record(stx, &call).relay_manifest.as_ref(),
                Some(&manifest)
            );
        });
    }

    #[test]
    fn operator_lease_bounds_new_and_renewed_routes_and_report_end_ordering() {
        let (domain, host, _) = sample_ids();
        let call = KaigiId::new(domain.clone(), "lease-limit".parse().unwrap());
        let mut manifest = sample_manifest();
        let relay = manifest.hops[0].relay_id.clone();
        with_state_transaction_at(20, |stx| {
            Register::domain(Domain::new(domain.clone()))
                .execute(&ALICE_ID, stx)
                .unwrap();
            Register::account(Account::new(host.clone()))
                .execute(&ALICE_ID, stx)
                .unwrap();
            register_manifest_relays(stx, &domain, &manifest);
            // A hop registered twenty milliseconds earlier determines the route deadline.
            let lease = kaigi_relay_lease_key(&relay).unwrap();
            stx.world
                .domain_mut(&domain)
                .unwrap()
                .metadata_mut()
                .insert(lease.clone(), KAIGI_RELAY_LEASE_MS_V1);
            let mut template = NewKaigi::with_defaults(call.clone(), host.clone());
            manifest.expiry_ms = KAIGI_RELAY_LEASE_MS_V1 + 1;
            template.relay_manifest = Some(manifest.clone());
            let error = CreateKaigi {
                call: template.clone(),
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .execute(&host, stx)
            .expect_err("the host cannot outlast the shortest lease");
            assert_smart_contract_error(error, "operator's lease");
            manifest.expiry_ms -= 1;
            template.relay_manifest = Some(manifest.clone());
            store_kaigi_record_for_testing(stx, &KaigiRecord::from_new(&template, 0)).unwrap();
            super::super::ensure_manifest_relays_registered(stx, &manifest)
                .expect("exact lease expiry");
            manifest.expiry_ms += 1;
            let update = SetKaigiRelayManifest {
                call_id: call.clone(),
                relay_manifest: Some(manifest.clone()),
            };
            let error = update
                .clone()
                .execute(&host, stx)
                .expect_err("renewal still requires the operator");
            assert_smart_contract_error(error, "operator's lease");
            let registration = load_relay_registration(stx, &domain, &relay).unwrap();
            RegisterKaigiRelay {
                relay: registration,
            }
            .execute(&relay, stx)
            .expect("renew the unchanged descriptor");
            assert_eq!(
                stx.world
                    .domain(&domain)
                    .unwrap()
                    .metadata()
                    .get(&lease)
                    .unwrap()
                    .try_into_any_norito::<u64>()
                    .unwrap(),
                KAIGI_RELAY_LEASE_MS_V1 + 20
            );
            update.execute(&host, stx).unwrap();
            ReportKaigiRelayHealth {
                call_id: call.clone(),
                relay_id: relay.clone(),
                status: KaigiRelayHealthStatus::Healthy,
                reported_at_ms: 15,
                notes: None,
            }
            .execute(&host, stx)
            .unwrap();
            SetKaigiRelayManifest {
                call_id: call.clone(),
                relay_manifest: None,
            }
            .execute(&host, stx)
            .unwrap();
            stx.world.take_external_events();
            let end = EndKaigi {
                call_id: call.clone(),
                ended_at_ms: Some(10),
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            };
            let error = end
                .clone()
                .execute(&host, stx)
                .expect_err("backdating before removed route's report");
            assert_smart_contract_error(error, "current block time");
            assert!(stx.world.take_external_events().is_empty());
            EndKaigi {
                ended_at_ms: None,
                ..end
            }
            .execute(&host, stx)
            .unwrap();
            assert_eq!(load_call_record(stx, &call).ended_at_ms, Some(20));
            super::super::collect_kaigi_account_dependencies_at(&stx.world, Some(20))
                .expect("the retained report is consistent with the finalized end");
        });
    }

    #[test]
    fn corrupt_active_call_locator_fails_closed_before_relay_update() {
        let (domain, host, _) = sample_ids();
        let call = KaigiId::new(
            domain.clone(),
            Name::from_str("relay-route-locator").expect("call name"),
        );
        let manifest = sample_manifest();
        let relay = manifest.hops[0].relay_id.clone();
        with_state_transaction(|stx| {
            Register::domain(Domain::new(domain.clone()))
                .execute(&ALICE_ID, stx)
                .expect("register call and relay home domain");
            Register::account(Account::new(host.clone()))
                .execute(&ALICE_ID, stx)
                .expect("register host");
            register_manifest_relays(stx, &domain, &manifest);
            let mut template = NewKaigi::with_defaults(call.clone(), host.clone());
            template.relay_manifest = Some(manifest.clone());
            CreateKaigi {
                call: template,
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: None,
            }
            .execute(&host, stx)
            .expect("create a call with a registered route");
            stx.world.take_external_events();
            let missing_call_key = iroha_data_model::kaigi::kaigi_metadata_key(
                &Name::from_str("a-missing-call").expect("missing call name"),
            )
            .expect("missing call metadata key");
            let missing = (
                KAIGI_DEPENDENCY_ACTIVE_CALL,
                domain.clone(),
                missing_call_key,
            );
            stx.world
                .kaigi_account_dependencies
                .insert((relay.clone(), missing), ());
            let registration =
                load_relay_registration(stx, &domain, &relay).expect("relay registration");
            let mut rotated = registration.clone();
            rotated.hpke_public_key = test_relay_hpke_key(0xAB);
            let internal_events_before = stx.world.internal_event_buf.len();
            let error = RegisterKaigiRelay { relay: rotated }
                .execute(&relay, stx)
                .expect_err("corrupt indexed call evidence must not authorize key rotation");
            assert_invariant_error(error, "references missing metadata");
            assert_eq!(
                load_relay_registration(stx, &domain, &relay),
                Some(registration)
            );
            assert!(stx.world.take_external_events().is_empty());
            assert_eq!(stx.world.internal_event_buf.len(), internal_events_before);
        });
    }
}
