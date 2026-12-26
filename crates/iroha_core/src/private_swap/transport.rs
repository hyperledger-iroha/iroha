//! Canonical Norito frames for signed requests to priced-settlement validators.
//!
//! Only a local leg and the common price evidence cross a committee boundary.
//! An upload carries no approvals or final manifest. Prepare supplies those
//! bindings and names the retained material by certificate. A Commit request names a
//! leg of a committed registration; the caller cannot supply a replacement
//! authority, a height, or a Prepare barrier. A view is a local observation,
//! not a finality proof. Verify its signed chain evidence independently.

use iroha_data_model::nexus::{
    PricedBundleIdV1, PricedBundleStateV1, PricedPrivateSettlementV1, PricedSettlementIntentV1,
    PrivateSettlementAuditApprovalV1, PrivateSettlementAuditCapsuleV1,
    PrivateSettlementAuditPolicyV1, PrivateSettlementAuthorityCatalogV1, SwapPoolIdV1,
    SwapPoolRecordV1,
};
use iroha_torii_shared::private_swap::{PrivateSwapRequestV1, PrivateSwapRouteV1};
use norito::codec::{Decode, Encode};

use super::{
    availability::{PricedAvailabilityCertificateV1, PricedAvailabilityRequestV1},
    committee::{PricedLocalLegV1, PricedSharedEvidenceV1},
};

/// Require the committed root to select the exact implementation addressed
/// by this request. For a vote, apply the restrictions of the earliest
/// possible carrier height. Commit can complete an existing obligation
/// after closure of new admission; the signer checks the live registration.
/// Closure never erases a sponsor's access to a committed receipt.
#[must_use]
pub fn priced_request_selected_v1(
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
    route: PrivateSwapRouteV1,
    height: u64,
) -> bool {
    use crate::runtime::{self, catalog::additions::PRIVATE_SWAP, obligations::Step};
    use iroha_data_model::isi::private_swap::{
        RecordPricedSettlementCommitV1, RegisterPricedSettlementPrepareV1,
    };
    let wire = match route {
        PrivateSwapRouteV1::Commit => RecordPricedSettlementCommitV1::WIRE_ID,
        PrivateSwapRouteV1::Availability
        | PrivateSwapRouteV1::Prepare
        | PrivateSwapRouteV1::Pool
        | PrivateSwapRouteV1::Bundle => RegisterPricedSettlementPrepareV1::WIRE_ID,
    };
    let Ok(index) = selection
        .bindings
        .binary_search_by(|entry| entry.wire_id.as_str().cmp(wire))
    else {
        return false;
    };
    let binding = &selection.bindings[index];
    let Ok(catalog) = runtime::release_catalog() else {
        return false;
    };
    let Some(addition) = catalog.additions.iter().find(|addition| {
        addition.module == PRIVATE_SWAP.module && addition.implementation == binding.implementation
    }) else {
        return false;
    };
    if addition.interfaces.get(wire) != Some(&binding.interface)
        || selection.active.binary_search(&binding.interface).is_err()
        || selection
            .active
            .binary_search(&binding.implementation)
            .is_err()
        || addition
            .storage
            .values()
            .any(|table| selection.installed_storage.binary_search(table).is_err())
    {
        return false;
    }
    if matches!(route, PrivateSwapRouteV1::Pool | PrivateSwapRouteV1::Bundle) {
        return true;
    }
    let Some(candidate) = height.checked_add(1) else {
        return false;
    };
    [binding.interface, binding.implementation]
        .iter()
        .all(|id| {
            runtime::blocking_restriction(selection, id, candidate).is_none_or(|restriction| {
                route == PrivateSwapRouteV1::Commit && Step::Complete.runs_under(restriction)
            })
        })
}

/// Provisional priced evidence for the local validator's availability promise.
#[derive(Clone, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedUploadV1")]
pub struct PricedUploadV1 {
    /// The priced intent fixed before either payment proof.
    pub intent: PricedSettlementIntentV1,
    /// The original authority catalog for both routes.
    pub authorities: PrivateSettlementAuthorityCatalogV1,
    /// Both public payment statements and their shared price proof.
    pub shared: PricedSharedEvidenceV1,
    /// Restricted material of the receiving validator's own leg only.
    pub local: PricedLocalLegV1,
    /// The local auditor's encrypted capsule.
    pub capsule: PrivateSettlementAuditCapsuleV1,
    /// The local policy authenticated by the receiving committee.
    pub policy: PrivateSettlementAuditPolicyV1,
}

impl PricedUploadV1 {
    /// Borrow this frame for the signer's verified custody path.
    #[must_use]
    pub const fn as_request(&self) -> PricedAvailabilityRequestV1<'_> {
        PricedAvailabilityRequestV1 {
            intent: &self.intent,
            authorities: &self.authorities,
            shared: &self.shared,
            local: &self.local,
            capsule: &self.capsule,
            policy: &self.policy,
        }
    }
}

/// Request one Prepare vote against the validator's own durable upload.
///
/// The validator reads the proofs, payment, capsule and policy from custody.
/// A sponsor cannot resupply any of those objects in this frame.
#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedPrepareV1")]
pub struct PricedPrepareV1 {
    /// Final manifest binding both availability certificates.
    pub manifest: PricedPrivateSettlementV1,
    /// The compact authority catalog for both routes.
    pub authorities: PrivateSettlementAuthorityCatalogV1,
    /// Zero-based index of the retained payment in this bundle.
    pub leg_ordinal: u8,
    /// Local approvals in strictly increasing auditor order.
    pub approvals: Vec<PrivateSettlementAuditApprovalV1>,
    /// Local committee's joint commitment to payment and price evidence.
    pub availability: PricedAvailabilityCertificateV1,
}

/// Request a Commit vote for one leg of an existing priced registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedCommitV1")]
pub struct PricedCommitV1 {
    /// Exact identifier of the priced bundle.
    pub bundle_id: PricedBundleIdV1,
    /// Zero-based ordinal under its committed barrier.
    pub leg_ordinal: u8,
}

/// Select a single pool by its full identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedPoolQueryV1")]
pub struct PricedPoolQueryV1 {
    /// Immutable pool identifier.
    pub pool_id: SwapPoolIdV1,
}

/// A committed pool and the height at which it was observed.
#[derive(Clone, Debug, Eq, PartialEq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedPoolViewV1")]
pub struct PricedPoolViewV1 {
    /// Local committed height of this read.
    pub height: u64,
    /// Pool configuration, owner and book heads, without reserve openings.
    pub pool: SwapPoolRecordV1,
}

/// Select a single bundle by its full identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedBundleQueryV1")]
pub struct PricedBundleQueryV1 {
    /// Immutable bundle identifier.
    pub bundle_id: PricedBundleIdV1,
}

/// The sponsor's committed registration, receipt or release and its observation height.
#[derive(Clone, Debug, Eq, PartialEq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::transport::PricedBundleViewV1")]
pub struct PricedBundleViewV1 {
    /// Local committed height of this read.
    pub height: u64,
    /// The committed row for this exact priced bundle.
    pub bundle: PricedBundleStateV1,
}

impl PrivateSwapRequestV1 for PricedUploadV1 {
    type Response = super::availability::PricedAvailabilityShareV1;
    const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Availability;
}

impl PrivateSwapRequestV1 for PricedPrepareV1 {
    type Response = iroha_data_model::nexus::PricedPhaseVoteV1;
    const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Prepare;
}

impl PrivateSwapRequestV1 for PricedCommitV1 {
    type Response = iroha_data_model::nexus::PricedPhaseVoteV1;
    const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Commit;
}

impl PrivateSwapRequestV1 for PricedPoolQueryV1 {
    type Response = PricedPoolViewV1;
    const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Pool;
}

impl PrivateSwapRequestV1 for PricedBundleQueryV1 {
    type Response = PricedBundleViewV1;
    const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Bundle;
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_torii_shared::private_swap::{
        PRICED_EVIDENCE_REQUEST_MAX_BYTES_V1, PRICED_SELECTOR_MAX_BYTES_V1,
    };

    #[test]
    fn selectors_have_distinct_bounded_canonical_frames() {
        let bundle_id = PricedBundleIdV1(iroha_crypto::Hash::new(b"priced selector"));
        let commit = PricedCommitV1 {
            bundle_id,
            leg_ordinal: 1,
        };
        let bundle = PricedBundleQueryV1 { bundle_id };
        let pool = PricedPoolQueryV1 {
            pool_id: SwapPoolIdV1::new([3; 32]),
        };
        let mut vote_wire = norito::encode_canonical(&commit).unwrap();
        let bundle_wire = norito::encode_canonical(&bundle).unwrap();
        let pool_wire = norito::encode_canonical(&pool).unwrap();
        for bytes in [&vote_wire, &bundle_wire, &pool_wire] {
            assert!(bytes.len() <= PRICED_SELECTOR_MAX_BYTES_V1);
        }
        assert_eq!(
            norito::decode_canonical::<PricedCommitV1>(&vote_wire).unwrap(),
            commit
        );
        assert_eq!(
            norito::decode_canonical::<PricedBundleQueryV1>(&bundle_wire).unwrap(),
            bundle
        );
        assert_eq!(
            norito::decode_canonical::<PricedPoolQueryV1>(&pool_wire).unwrap(),
            pool
        );
        assert!(norito::decode_canonical::<PricedBundleQueryV1>(&pool_wire).is_err());
        assert!(norito::decode_canonical::<PricedCommitV1>(&bundle_wire).is_err());
        vote_wire.push(0);
        assert!(norito::decode_canonical::<PricedCommitV1>(&vote_wire).is_err());
    }

    #[test]
    fn priced_upload_and_prepare_preserve_the_two_material_addresses() {
        use crate::private_swap::{
            auditor::priced_approval_body_v1,
            availability::PricedAvailabilityShareV1,
            committee_tests::three_proof_tests::{
                ExchangeProofsV1, exchange_with_proofs, fixture_upload,
            },
        };
        use iroha_data_model::nexus::{
            PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1, PRIVATE_SETTLEMENT_MAX_AUDITORS_V1,
        };
        let (f, original, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
        for (i, audit) in audits.iter().enumerate() {
            let request = original.request(i);
            let (input, body) = fixture_upload(&request, audit);
            let upload = PricedUploadV1 {
                intent: input.intent.clone(),
                authorities: input.authorities.clone(),
                shared: input.shared.clone(),
                local: input.local.clone(),
                capsule: input.capsule.clone(),
                policy: input.policy.clone(),
            };
            let bytes = norito::encode_canonical(&upload).unwrap();
            assert!(bytes.len() <= PRICED_EVIDENCE_REQUEST_MAX_BYTES_V1);
            assert!(norito::decode_canonical::<PricedPrepareV1>(&bytes).is_err());
            let decoded = norito::decode_canonical::<PricedUploadV1>(&bytes).unwrap();
            let borrowed = decoded.as_request();
            assert_eq!(borrowed.intent, input.intent);
            assert_eq!(borrowed.authorities, input.authorities);
            assert_eq!(
                borrowed.local.digest().unwrap(),
                input.local.digest().unwrap()
            );
            assert_eq!(
                borrowed.shared.digest().unwrap(),
                body.shared_evidence_digest
            );
            assert_eq!(borrowed.capsule, input.capsule);
            assert_eq!(borrowed.policy, input.policy);
            let authority = f.authority(&f.market, i);
            let shares = f.keys[..3]
                .iter()
                .map(|k| {
                    let signed = body.sign_after_custody(k).unwrap();
                    let wire = norito::encode_canonical(&signed).unwrap();
                    let recovered =
                        norito::decode_canonical::<PricedAvailabilityShareV1>(&wire).unwrap();
                    assert_eq!(recovered, signed);
                    recovered
                })
                .collect::<Vec<_>>();
            let availability =
                PricedAvailabilityCertificateV1::aggregate(&authority, &shares).unwrap();
            // Sizing only. Reserve the largest supported signature at every
            // auditor slot, in addition to the entire public barrier budget.
            let approval = PrivateSettlementAuditApprovalV1 {
                body: priced_approval_body_v1(
                    borrowed.local,
                    borrowed.capsule,
                    &authority,
                    &borrowed.policy.body.auditors[0].auditor_id,
                )
                .unwrap(),
                signature: iroha_crypto::Signature::from_bytes(
                    &[1; iroha_crypto::ML_DSA_87_SIGNATURE_BYTES],
                ),
            };
            let prepare = PricedPrepareV1 {
                manifest: request.manifest,
                authorities: request.authorities,
                leg_ordinal: request.leg_ordinal,
                approvals: vec![approval; PRIVATE_SETTLEMENT_MAX_AUDITORS_V1],
                availability,
            };
            let bytes = norito::encode_canonical(&prepare).unwrap();
            assert!(
                bytes.len() + PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1
                    <= PricedPrepareV1::ROUTE.request_limit()
            );
            assert!(norito::decode_canonical::<PricedUploadV1>(&bytes).is_err());
            let actual = norito::decode_canonical::<PricedPrepareV1>(&bytes).unwrap();
            assert!(actual == prepare);
            assert_eq!(actual.availability.body, body);
            actual.availability.verify(&authority).unwrap();
        }
    }

    #[test]
    fn priced_observations_and_votes_round_trip() {
        use crate::private_swap::{
            protocol::sign_priced_phase_vote_v1,
            tests::{priced_fixture, registered_ledger},
        };
        use iroha_data_model::nexus::{PricedPhaseVoteV1, PrivateSettlementPhaseV1};
        let f = priced_fixture();
        let (mut ledger, barrier) = registered_ledger(&f, true);
        let bundle_id = barrier.manifest.intent.bundle_id;
        let body = barrier
            .expected_phase_body(0, PrivateSettlementPhaseV1::Commit)
            .unwrap();
        let vote = sign_priced_phase_vote_v1(body, &f.keys[0]).unwrap();
        let encoded = norito::encode_canonical(&vote).unwrap();
        assert_eq!(
            norito::decode_canonical::<PricedPhaseVoteV1>(&encoded).unwrap(),
            vote
        );
        for height in [11, 12] {
            if height == 12 {
                assert_eq!(
                    ledger.record(&f, (height, 0), &f.commit(&barrier, 0, [0, 1, 2])),
                    Ok(true)
                );
            }
            let view = PricedBundleViewV1 {
                height,
                bundle: ledger.bundles[&bundle_id].clone(),
            };
            let bytes = norito::encode_canonical(&view).unwrap();
            assert_eq!(
                norito::decode_canonical::<PricedBundleViewV1>(&bytes).unwrap(),
                view
            );
            let pool = PricedPoolViewV1 {
                height,
                pool: ledger.swap_pools[&f.market.config.pool_id].clone(),
            };
            let bytes = norito::encode_canonical(&pool).unwrap();
            assert_eq!(
                norito::decode_canonical::<PricedPoolViewV1>(&bytes).unwrap(),
                pool
            );
        }
    }

    #[test]
    fn priced_routes_require_governed_activation_and_preserve_completion() {
        use crate::state::{World, WorldReadOnly as _};
        use PrivateSwapRouteV1::*;
        use iroha_data_model::{
            isi::private_swap::RegisterPricedSettlementPrepareV1,
            runtime::definition::{RestrictionEntryV1, RestrictionV1},
        };
        let world = World::default();
        for route in [Availability, Prepare, Commit, Pool, Bundle] {
            assert!(!priced_request_selected_v1(
                world.view().runtime_selection(),
                route,
                3
            ));
        }
        crate::runtime::activate_additions_for_testing(&world, "iroha.private_swap.v1").unwrap();
        let mut selection = world.view().runtime_selection().clone();
        for route in [Availability, Prepare, Commit, Pool, Bundle] {
            assert!(priced_request_selected_v1(&selection, route, 3));
        }
        let register = selection
            .bindings
            .iter()
            .find(|b| b.wire_id == RegisterPricedSettlementPrepareV1::WIRE_ID)
            .unwrap()
            .clone();
        for restriction in [
            RestrictionV1::AdmissionClosed(7),
            RestrictionV1::CompletionOnly(7),
            RestrictionV1::Disabled(7),
        ] {
            selection.restrictions = vec![RestrictionEntryV1 {
                definition: register.implementation,
                restriction,
            }];
            assert!(priced_request_selected_v1(&selection, Availability, 5));
            assert!(!priced_request_selected_v1(&selection, Availability, 6));
            assert!(!priced_request_selected_v1(&selection, Prepare, 6));
            assert_eq!(
                priced_request_selected_v1(&selection, Commit, 6),
                !matches!(restriction, RestrictionV1::Disabled(_))
            );
            assert!(priced_request_selected_v1(&selection, Bundle, 6));
        }
        selection.restrictions = vec![RestrictionEntryV1 {
            definition: register.interface,
            restriction: RestrictionV1::AdmissionClosed(1),
        }];
        assert!(!priced_request_selected_v1(&selection, Prepare, 6));
        assert!(priced_request_selected_v1(&selection, Commit, 6));
        assert!(!priced_request_selected_v1(&selection, Commit, u64::MAX));
        selection.restrictions.clear();
        let index = selection
            .bindings
            .iter()
            .position(|b| b.wire_id == register.wire_id)
            .unwrap();
        let mut missing = selection.clone();
        missing.installed_storage.clear();
        assert!(!priced_request_selected_v1(&missing, Pool, 6));
        missing = selection.clone();
        missing.active.retain(|id| id != &register.interface);
        assert!(!priced_request_selected_v1(&missing, Prepare, 6));
        missing = selection.clone();
        missing.bindings[index].interface = register.implementation;
        assert!(!priced_request_selected_v1(&missing, Availability, 6));
        selection.bindings[index].implementation = register.interface;
        assert!(!priced_request_selected_v1(&selection, Prepare, 6));
    }
}
