//! Private relay fee authorization and the durable assignment of signing accounts.

use std::path::Path;

use eyre::{Result, ensure};
use iroha_config::parameters::actual::AmxRelayRoute;
use iroha_data_model::{
    block::consensus::{RootFeePolicy, SumeragiRootScope},
    transaction::FeeChargeKind,
};
use iroha_fs::{PrivateDirectory, PublishMode};

/// Only immutable fields of the pinned original policy constrain account selection.
/// Rates and actual funds are checked by the destination at admission and execution.
pub(super) fn check_private_policy(route: &AmxRelayRoute, policy: &RootFeePolicy) -> Result<()> {
    let (recovery, _) = route
        .recovery_account
        .as_ref()
        .ok_or_else(|| eyre::eyre!("AMX private recovery signer missing"))?;
    ensure!(
        route.authority != policy.sponsor_vault_custody_account_id
            && recovery != &policy.sponsor_vault_custody_account_id,
        "AMX relay fees require an independent account outside sponsor vault custody"
    );
    ensure!(
        route.fee_payment.charge_limits().iter().any(|limit| {
            limit.kind() == FeeChargeKind::Nexus
                && limit.asset_definition_id() == &policy.fee_asset_id
        }),
        "AMX private Nexus fee limit must cover the signed destination currency"
    );
    Ok(())
}

/// An account change would select a different workflow ID for the very same
/// instruction. Pin both roles before the first scan. Fee ceilings and endpoint
/// paths may still change.
pub(super) fn bind_accounts(journal: &Path, route: &AmxRelayRoute) -> Result<()> {
    if route.scope == SumeragiRootScope::Global {
        return Ok(());
    }
    route
        .validate_fee_authorization()
        .map_err(eyre::Report::msg)?;
    let path = super::finality_directory(journal, route.network_id)?;
    let directory = PrivateDirectory::open_or_create(path.with_file_name("accounts"))?;
    let name = hex::encode(route.network_id.as_bytes());
    let binding = norito::encode_canonical(&(
        route.network_id,
        route.scope,
        route.authority.clone(),
        route
            .recovery_account
            .as_ref()
            .map(|(account, _)| account.clone()),
    ))?;
    if let Some(existing) = directory.read_optional(&name, binding.len())? {
        ensure!(
            existing.as_slice() == binding.as_slice(),
            "AMX private signing accounts differ from the original workflow binding"
        );
    } else {
        // A concurrent creator must win exclusively. Never replace an assignment.
        directory.write_atomic(name, &binding, PublishMode::CreateNew)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        nexus::FeeSponsorProgramId,
        transaction::{FeeChargeLimit, FeePaymentIntent},
    };
    use iroha_model_base::topology::DataSpaceId;

    fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }

    fn route() -> (AmxRelayRoute, RootFeePolicy) {
        let network = |label: &[u8]| {
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(label)))
        };
        let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        policy.base_fee = 1_u32.into();
        let route = AmxRelayRoute {
            network_id: network(b"private"),
            chain_id: "private".parse().unwrap(),
            scope: SumeragiRootScope::Dataspace {
                parent_network_id: network(b"global"),
                dataspace_id: DataSpaceId::new(7),
            },
            authority: account(1),
            account_config: "prepare.toml".into(),
            recovery_account: Some((account(2), "settle.toml".into())),
            signed_genesis: "genesis.nrt".into(),
            signed_genesis_sha256: [4; 32],
            genesis_public_key: KeyPair::from_seed(vec![3; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
            fee_payment: FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    policy.fee_asset_id.clone(),
                    512_u32.into(),
                )],
                None,
            ),
        };
        (route, policy)
    }

    #[test]
    fn private_relay_uses_the_signed_currency_and_neither_key_owns_sponsor_custody() {
        let (mut route, mut policy) = route();
        super::super::validate_route_set(std::slice::from_ref(&route)).unwrap();
        check_private_policy(&route, &policy).unwrap();
        let custody = policy.sponsor_vault_custody_account_id.clone();
        for account in [
            route.authority.clone(),
            route.recovery_account.clone().unwrap().0,
        ] {
            policy.sponsor_vault_custody_account_id = account;
            assert!(check_private_policy(&route, &policy).is_err());
        }
        policy.sponsor_vault_custody_account_id = custody;
        policy.fee_asset_id = iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("bank", "private-amx").unwrap(),
            "other".parse().unwrap(),
        );
        assert!(check_private_policy(&route, &policy).is_err());
        route.fee_payment = FeePaymentIntent::sponsor(
            FeeSponsorProgramId::new(account(4), "customers".parse().unwrap()),
            1,
            route.fee_payment.charge_limits().to_vec(),
            None,
        );
        assert!(super::super::validate_route_set(&[route]).is_err());
    }

    #[test]
    fn directly_supplied_routes_cannot_use_a_recovery_key_for_another_destination() {
        let (private, _) = route();
        let mut other = private.clone();
        other.network_id =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"other")));
        other.scope = SumeragiRootScope::Global;
        let (recovery, file) = other.recovery_account.take().unwrap();
        other.authority = recovery;
        other.account_config = "global.toml".into();
        let check = super::super::validate_route_set;
        assert!(check(&[private.clone(), other.clone()]).is_err());
        other.authority = account(7);
        assert!(check(&[private.clone(), other.clone()]).is_ok());
        other.account_config = file;
        assert!(check(&[private.clone(), other]).is_err());
        let mut duplicate = private.clone();
        duplicate.network_id =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"second")));
        duplicate.recovery_account.as_mut().unwrap().1 = "another.toml".into();
        assert!(check(&[private, duplicate]).is_err());
    }

    #[test]
    fn restart_never_reassigns_settlement_to_another_workflow_account() {
        let (mut private, policy) = route();
        let root = tempfile::tempdir().unwrap();
        let journal = root.path().join("amx");
        bind_accounts(&journal, &private).unwrap();
        private.account_config = "moved.toml".into();
        private.fee_payment = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                policy.fee_asset_id,
                1024_u32.into(),
            )],
            None,
        );
        bind_accounts(&journal, &private).unwrap();
        for mutate in [
            |route: &mut AmxRelayRoute| route.authority = account(5),
            |route: &mut AmxRelayRoute| route.recovery_account = None,
            |route: &mut AmxRelayRoute| route.recovery_account.as_mut().unwrap().0 = account(6),
        ] {
            let mut changed = private.clone();
            mutate(&mut changed);
            assert!(bind_accounts(&journal, &changed).is_err());
            bind_accounts(&journal, &private).unwrap();
        }
        let mut shared = private.clone();
        shared.recovery_account = None;
        let other = root.path().join("other");
        assert!(bind_accounts(&other, &shared).is_err());
        assert!(
            check_private_policy(
                &shared,
                &iroha_config::parameters::defaults::nexus::fees::genesis_policy()
            )
            .is_err()
        );
        assert!(super::super::validate_route_set(&[shared]).is_err());
        bind_accounts(&other, &private).unwrap();
    }
}
