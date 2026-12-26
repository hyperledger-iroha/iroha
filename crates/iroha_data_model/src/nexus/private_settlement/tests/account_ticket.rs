//! Economic binding and confidentiality regressions for bridge ticket openings.
use super::super::account_bridge::*;
use super::*;
use crate::asset::{AssetBalanceScope, AssetId};
use iroha_primitives::numeric::{NumericSpec, Quantity};
use zeroize::Zeroizing;

fn located(
    p: &PrivateSettlementAuditPlaintextV1,
    commitment: PrivacyCommitmentV1,
) -> PrivateSettlementAccountNoteV1 {
    PrivateSettlementAccountNoteV1 {
        route: p.route,
        pool_id: p.pool_id,
        slot: 0,
        binding: PrivateSettlementAccountNoteBindingV1::Funding(commitment),
    }
}

#[test]
fn account_ticket_nonce_domains_and_networks_are_independent() {
    let secret = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new([3; 32])).unwrap();
    let fresh = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new([4; 32])).unwrap();
    assert!(PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new([0; 32])).is_err());
    let n = network(1);
    let markers = [
        secret.retirement_nonce(n),
        fresh.retirement_nonce(n),
        secret.retirement_nonce(network(2)),
        secret.redemption_authority(n),
        fresh.redemption_authority(n),
        secret.redemption_authority(network(2)),
    ];
    assert_eq!(BTreeSet::from(markers).len(), markers.len());
}

#[test]
fn account_ticket_matches_exact_funded_quantity_scope_and_owner() {
    use PrivateSettlementAccountDirectionV1::{Fund, Redeem};
    let (_, p) = audit_plaintext_fixture();
    let scope = AssetBalanceScope::Dataspace(DataSpaceId::new(15));
    let bucket = AssetId::with_scope(p.asset_definition_id.clone(), p.payer.clone(), scope);
    let secret = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new([9; 32])).unwrap();
    let q = "1.2".parse::<Quantity>().unwrap();
    let spec = NumericSpec::fractional(2);
    let ticket = secret
        .commitment(
            p.network_id,
            Fund,
            &bucket,
            &q,
            located(&p, p.inputs[0].commitment),
        )
        .unwrap();
    let mut other_pool = located(&p, p.inputs[0].commitment);
    other_pool.pool_id = PrivacyPoolIdV1::new([197; 32]);
    assert_ne!(
        ticket,
        secret
            .commitment(p.network_id, Fund, &bucket, &q, other_pool)
            .unwrap()
    );
    let mut other_slot = located(&p, p.inputs[0].commitment);
    other_slot.slot = 1;
    assert_ne!(
        ticket,
        secret
            .commitment(p.network_id, Fund, &bucket, &q, other_slot)
            .unwrap()
    );
    let check = |slot, bucket: &AssetId, scope, spec, q: &Quantity| {
        verify_private_settlement_account_ticket_v1(
            &p, Fund, slot, bucket, scope, spec, q, &ticket, &secret,
        )
    };
    assert!(check(0, &bucket, scope, spec, &q).is_ok());
    assert!(check(1, &bucket, scope, spec, &q).is_err());
    assert!(check(2, &bucket, scope, spec, &q).is_err());
    assert!(check(0, &bucket, AssetBalanceScope::Global, spec, &q).is_err());
    assert!(check(0, &bucket, scope, NumericSpec::unconstrained(), &q).is_err());
    assert!(check(0, &bucket, scope, NumericSpec::fractional(3), &q).is_err());
    assert!(check(0, &bucket, scope, spec, &"1.201".parse().unwrap()).is_err());
    let other = AssetId::with_scope(p.asset_definition_id.clone(), p.recipient.clone(), scope);
    assert!(check(0, &other, scope, spec, &q).is_err());
    let other_asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("bank-b", "regulated").unwrap(),
        "cbdc".parse().unwrap(),
    );
    assert!(
        check(
            0,
            &AssetId::with_scope(other_asset, p.payer.clone(), scope),
            scope,
            spec,
            &q
        )
        .is_err()
    );
    let other_bucket = AssetId::new(p.asset_definition_id.clone(), p.payer.clone());
    assert_ne!(
        ticket,
        secret
            .commitment(
                p.network_id,
                Fund,
                &other_bucket,
                &q,
                located(&p, p.inputs[0].commitment)
            )
            .unwrap()
    );
    assert_ne!(
        ticket,
        secret
            .commitment(
                p.network_id,
                Redeem,
                &bucket,
                &q,
                PrivateSettlementAccountNoteV1 {
                    route: p.route,
                    pool_id: p.pool_id,
                    slot: 0,
                    binding: PrivateSettlementAccountNoteBindingV1::Redemption
                }
            )
            .unwrap()
    );
    assert_ne!(ticket, secret.retirement_nonce(p.network_id));
    assert_ne!(ticket, *p.inputs[0].commitment.as_bytes());
    assert!(
        secret
            .commitment(
                p.network_id,
                Fund,
                &bucket,
                &Quantity::zero(),
                located(&p, p.inputs[0].commitment)
            )
            .is_err()
    );
    assert!(
        secret
            .commitment(
                p.network_id,
                Fund,
                &bucket,
                &q,
                located(&p, PrivacyCommitmentV1::new([0; 32]))
            )
            .is_err()
    );
}

#[test]
fn account_ticket_requires_retirement_and_exact_redemption_role() {
    use PrivateSettlementAccountDirectionV1::Redeem;
    let (_, mut p) = audit_plaintext_fixture();
    let secret = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new([11; 32])).unwrap();
    let q = Quantity::from(100u32);
    let spec = NumericSpec::integer();
    let bucket = AssetId::new(p.asset_definition_id.clone(), p.recipient.clone());
    let ticket = secret
        .commitment(
            p.network_id,
            Redeem,
            &bucket,
            &q,
            PrivateSettlementAccountNoteV1 {
                route: p.route,
                pool_id: p.pool_id,
                slot: 0,
                binding: PrivateSettlementAccountNoteBindingV1::Redemption,
            },
        )
        .unwrap();
    let verify = |p: &PrivateSettlementAuditPlaintextV1, slot| {
        verify_private_settlement_account_ticket_v1(
            p,
            Redeem,
            slot,
            &bucket,
            AssetBalanceScope::Global,
            spec,
            &q,
            &ticket,
            &secret,
        )
    };
    assert!(verify(&p, 0).is_err());
    p.outputs[0].note.spending_authority = secret.redemption_authority(p.network_id);
    assert!(verify(&p, 0).is_ok());
    assert!(verify(&p, 1).is_err());
    assert!(verify(&p, 2).is_err());
    assert!(verify(&p, 3).is_err());
    p.outputs[0].role = PrivateSettlementAuditOutputRoleV1::SponsorReimbursement;
    assert!(verify(&p, 0).is_err());
}

#[test]
fn account_ticket_funding_instruction_discloses_only_public_terms() {
    let (_, p) = audit_plaintext_fixture();
    let secret = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new([37; 32])).unwrap();
    let bucket = AssetId::new(p.asset_definition_id.clone(), p.payer.clone());
    let note = located(&p, p.inputs[0].commitment);
    let q = Quantity::from(120u32);
    let build = |batch, expiry| {
        prepare_private_settlement_account_funding_v1(
            p.network_id,
            &bucket,
            &q,
            note,
            &secret,
            batch,
            expiry,
        )
    };
    let isi = build([9; 32], 1500).unwrap();
    assert_eq!(isi.amount, q);
    assert_eq!(isi.destination, p.payer);
    assert_eq!(isi.release_authority.as_ref(), Some(&p.payer));
    assert_eq!(isi.expires_at_ms, Some(1500));
    let ticket = secret
        .commitment(
            p.network_id,
            PrivateSettlementAccountDirectionV1::Fund,
            &bucket,
            &q,
            note,
        )
        .unwrap();
    assert_eq!(
        isi.escrow_id,
        private_settlement_account_funding_lock_id_v1(p.network_id, &ticket)
    );
    assert_ne!(
        isi.escrow_id,
        private_settlement_account_funding_lock_id_v1(network(82), &ticket)
    );
    assert_ne!(
        isi.evidence_hashes,
        build([8; 32], 1500).unwrap().evidence_hashes
    );
    let bytes = norito::encode_canonical(&isi).unwrap();
    for private in [
        p.inputs[0].commitment.as_bytes(),
        p.pool_id.as_bytes(),
        &p.asset_binding_salt,
        &[37; 32],
        &secret.retirement_nonce(p.network_id),
    ] {
        assert!(!bytes.windows(32).any(|chunk| chunk == private));
    }
    assert!(build([0; 32], 1500).is_err());
    assert!(build([9; 32], 0).is_err());
}

#[test]
fn account_ticket_batch_balances_each_asset_and_scope_and_preserves_unordered_pairing() {
    let (_, p) = audit_plaintext_fixture();
    let a = AssetId::new(p.asset_definition_id.clone(), p.payer.clone());
    let b = AssetId::with_scope(
        p.asset_definition_id.clone(),
        p.payer.clone(),
        AssetBalanceScope::Dataspace(DataSpaceId::new(9)),
    );
    let row = |ticket, bucket: &AssetId, amount: u32| PrivateSettlementAccountRowV1 {
        ticket: [ticket; 32],
        bucket: bucket.clone(),
        atomic_scale: 0,
        quantity: Quantity::from(amount),
    };
    let mut plan = PrivateSettlementAccountBatchV1 {
        network_id: p.network_id,
        debits: vec![row(1, &a, 7), row(4, &b, 8)],
        credits: vec![row(2, &b, 8), row(3, &a, 7)],
    };
    let authorized = plan.authorization(2).unwrap();
    let bytes = norito::encode_canonical(&plan).unwrap();
    let decoded: PrivateSettlementAccountBatchV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(decoded.authorization(2).unwrap(), authorized);
    assert!(plan.authorization(3).is_err());
    plan.credits.swap(0, 1);
    assert!(plan.authorization(2).is_err());
    plan.credits.swap(0, 1);
    plan.credits[0].ticket = plan.debits[0].ticket;
    assert!(plan.authorization(2).is_err());
    plan.credits[0].ticket = [2; 32];
    plan.credits[0].bucket = a.clone();
    assert!(plan.authorization(2).is_err());
    plan.credits[0].bucket = b.clone();
    plan.credits[1].quantity = Quantity::from(6u32);
    assert!(plan.authorization(2).is_err());
    plan.credits[1].quantity = Quantity::from(7u32);
    plan.credits[1].bucket = AssetId::new(p.asset_definition_id.clone(), p.recipient.clone());
    assert_ne!(plan.authorization(2).unwrap(), authorized);
    plan.credits[1].quantity = Quantity::zero();
    assert!(plan.authorization(2).is_err());
}

#[test]
fn account_ticket_principal_requires_exact_signed_endpoints_and_full_retirement() {
    let (_, mut p) = audit_plaintext_fixture();
    p.inputs[0].value = p.amount;
    p.outputs[0].note.blinding = [0x34; 32];
    let mut batch = PrivateSettlementAccountBatchV1 {
        network_id: p.network_id,
        debits: vec![],
        credits: vec![],
    };
    let quantity = Quantity::from(p.amount);
    let debit = AssetId::new(p.asset_definition_id.clone(), p.payer.clone());
    let credit = AssetId::new(p.asset_definition_id.clone(), p.recipient.clone());
    let input =
        PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(p.inputs[0].blinding)).unwrap();
    let output =
        PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(p.outputs[0].note.blinding))
            .unwrap();
    p.outputs[0].note.spending_authority = output.redemption_authority(p.network_id);
    let note = located(&p, p.inputs[0].commitment);
    let source = input
        .commitment(
            p.network_id,
            PrivateSettlementAccountDirectionV1::Fund,
            &debit,
            &quantity,
            note,
        )
        .unwrap();
    let sink = output
        .commitment(
            p.network_id,
            PrivateSettlementAccountDirectionV1::Redeem,
            &credit,
            &quantity,
            PrivateSettlementAccountNoteV1 {
                binding: PrivateSettlementAccountNoteBindingV1::Redemption,
                ..note
            },
        )
        .unwrap();
    for (rows, bucket, ticket, other) in [
        (&mut batch.debits, debit, source, [10; 32]),
        (&mut batch.credits, credit, sink, [11; 32]),
    ] {
        for tag in [ticket, other] {
            rows.push(PrivateSettlementAccountRowV1 {
                ticket: tag,
                bucket: bucket.clone(),
                quantity: quantity.clone(),
                atomic_scale: 0,
            });
        }
        rows.sort_by_key(|r| r.ticket);
    }
    assert_eq!(batch.verify_principal(&p, 2), batch.authorization(2));
    assert!(batch.verify_principal(&p, 2).is_ok());
    p.inputs[0].value += 1;
    assert!(batch.verify_principal(&p, 2).is_err());
    p.inputs[0].value -= 1;
    p.outputs[0].note.spending_authority = [5; 32];
    assert!(batch.verify_principal(&p, 2).is_err());
}

#[test]
fn account_ticket_cohort_is_independent_of_asset_pairing_and_rejects_intersection() {
    let (_, p) = audit_plaintext_fixture();
    let mut routes = vec![p.route; 3];
    for (i, route) in routes.iter_mut().enumerate() {
        route.dataspace_id = DataSpaceId::new(i as u64 + 1);
    }
    let domain = DomainId::try_new("bank", "universal").unwrap();
    let mut assets = ["a", "b", "c"]
        .map(|n| AssetDefinitionId::derive_from_components(domain.clone(), n.parse().unwrap()));
    let pools = private_settlement_account_pools_v1(p.network_id, &routes, &assets).unwrap();
    assets.swap(0, 2);
    assert_eq!(
        pools,
        private_settlement_account_pools_v1(p.network_id, &routes, &assets).unwrap()
    );
    let smaller =
        private_settlement_account_pools_v1(p.network_id, &routes[..2], &assets[..2]).unwrap();
    assert!(smaller.iter().all(|pool| !pools.contains(pool)));
    assets[1] = assets[0].clone();
    assert!(private_settlement_account_pools_v1(p.network_id, &routes, &assets).is_err());
}

#[test]
fn account_funding_path_has_an_exact_binary_and_json_shape() {
    let funding = PrivateSettlementFundingRootV1 {
        batch_digest: hash(1),
        commitment: PrivacyCommitmentV1::new([2; 32]),
        retirement_nonce: [3; 32],
        position: 7,
        path: core::array::from_fn(|i| [i as u8; 32]),
        root: PrivacyRootV1::new([4; 32]),
    };
    let wire = norito::to_bytes(&funding).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<PrivateSettlementFundingRootV1>(&wire).unwrap(),
        funding
    );
    let json = norito::json::to_json(&funding).unwrap();
    assert_eq!(
        norito::json::from_json::<PrivateSettlementFundingRootV1>(&json).unwrap(),
        funding
    );
    for wrong in ["[[],[", "[[0],[", "[[0,"] {
        let invalid = json.replacen("[[", wrong, 1);
        assert_ne!(invalid, json);
        assert!(norito::json::from_json::<PrivateSettlementFundingRootV1>(&invalid).is_err());
    }
}
