#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! 4-peer SORA parliament lifecycle smoke: fund, bond citizenship, approve, vote, finalize, enact.

#[path = "common/sora_runtime_governance.rs"]
#[allow(dead_code)]
mod sora_runtime_governance;

use sora_runtime_governance::{
    BALANCE_WAIT_TIMEOUT, BALLOT_DURATION_BLOCKS, BALLOT_LOCK, CITIZEN_BOND, CITIZEN_COUNT,
    CITIZEN_FUND, FIRST_CONTRACT_ID, GOV_DOMAIN_ID, GOV_MAX_CONVICTION, SECOND_CONTRACT_ID,
    THIRD_REFERENDUM_APPROVE_VOTERS, THIRD_REFERENDUM_VOTERS, canonical_abi_hex,
    cast_stage_approvals_from_snapshot, expected_plain_total_weight, find_account_keypair,
    governance_asset_definition_id, governance_escrow_account_literal, json_u128,
    numeric_asset_balance_u128, parse_hex32, proposal_snapshot_body_members, tune_client_timeouts,
    wait_for_account_registration, wait_for_all_citizen_balances, wait_for_asset_balance,
    wait_for_asset_definition_registration, wait_for_council_member_present,
    wait_for_domain_registration, wait_for_proposal_found, wait_for_proposal_status,
    wait_for_ready_torii_peer, wait_for_referendum_found, wait_for_referendum_status,
    wait_for_tally_total, wait_for_tx_applied, wait_for_tx_rejected,
};

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, eyre};
use integration_tests::{sandbox, sync};
use iroha::client::Client;
use iroha::data_model::{
    asset::AssetDefinition,
    asset::id::AssetId,
    domain::DomainId,
    governance::types::ParliamentBody,
    isi::governance::{
        ApproveGovernanceProposal, AtWindow, CastParliamentBallot, CastPlainBallot,
        EnactReferendum, FinalizeReferendum, ParliamentDecision, PersistCouncilForEpoch,
        ProposeDeployContract, ProposeRuntimeUpgradeProposal, RegisterCitizen, VotingMode,
    },
    permission::Permission,
    prelude::{Account, Grant, Mint, QueryBuilderExt, Register, Transfer},
    query::permission::prelude::FindPermissionsByAccountId,
    runtime::RuntimeUpgradeManifest,
    smart_contract::{
        ContractAddress,
        manifest::{ContractManifest, ManifestProvenance},
    },
};
use iroha_crypto::{Hash, KeyPair};
use iroha_executor_data_model::permission::governance::{
    CanEnactGovernance, CanManageParliament, CanProposeContractDeployment,
    CanSubmitGovernanceBallot,
};
use iroha_test_network::{NetworkBuilder, ensure_domain_setup_for_network};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, gen_account_in};

const FIRST_REFERENDUM_VOTERS: usize = 10;
const FIRST_REFERENDUM_APPROVE_VOTERS: usize = 7;
const SECOND_REFERENDUM_VOTERS: usize = CITIZEN_COUNT - FIRST_REFERENDUM_VOTERS;
const SECOND_REFERENDUM_REJECT_VOTERS: usize = 8;
const HOSTILE_RULES_SIZE: usize = 3;
const HOSTILE_PARLIAMENT_QUORUM_BPS: u16 = 6_667;
const HOSTILE_ATTACKERS_BLOCKED: usize = 8;
const HOSTILE_HONEST_BLOCKED: usize = 4;
const HOSTILE_ATTACKERS_CAPTURED: usize = 18;
const HOSTILE_HONEST_CAPTURED: usize = 2;
const HOSTILE_DEPLOY_CONTRACT_ID: &str = "parliament.hostile.capture.deploy.contract";
const HOSTILE_RUNTIME_PERMISSION_CONTRACT_ID: &str =
    "parliament.hostile.capture.runtime.permission";
const HOSTILE_DEPLOY_CODE_HASH_HEX: &str =
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HOSTILE_RUNTIME_START_HEIGHT: u64 = 1_000;
const HOSTILE_RUNTIME_END_HEIGHT: u64 = 1_060;

fn governance_contract_address(contract_id: &str) -> ContractAddress {
    let deploy_nonce = match contract_id {
        FIRST_CONTRACT_ID => 1,
        SECOND_CONTRACT_ID => 2,
        HOSTILE_DEPLOY_CONTRACT_ID => 3,
        HOSTILE_RUNTIME_PERMISSION_CONTRACT_ID => 4,
        other => panic!("unexpected governance smoke contract id `{other}`"),
    };
    ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &ALICE_ID,
        deploy_nonce,
        iroha::data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("governance smoke contract address")
}

fn manifest_provenance(
    code_hash_hex: &str,
    abi_hash_hex: &str,
    signer: &KeyPair,
) -> ManifestProvenance {
    let code_hash = Hash::prehashed(parse_hex32(code_hash_hex));
    let abi_hash = Hash::prehashed(parse_hex32(abi_hash_hex));
    ContractManifest {
        seiyaku_name: None,
        code_hash: Some(code_hash),
        abi_hash: Some(abi_hash),
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    }
    .signed(signer)
    .provenance
    .expect("manifest should contain provenance")
}

fn compute_proposal_id(
    contract_address: &ContractAddress,
    code_hash_hex: &str,
    abi_hash_hex: &str,
) -> [u8; 32] {
    use iroha_crypto::blake2::{Blake2b512, Digest as _};

    let code_hash = parse_hex32(code_hash_hex);
    let abi_hash = parse_hex32(abi_hash_hex);
    let contract_address = contract_address.as_str();
    let contract_address_len =
        u32::try_from(contract_address.len()).expect("contract address length fits");

    let mut input = Vec::with_capacity(
        b"iroha:gov:proposal:v1|".len()
            + core::mem::size_of::<u32>()
            + contract_address.len()
            + code_hash.len()
            + abi_hash.len(),
    );
    input.extend_from_slice(b"iroha:gov:proposal:v1|");
    input.extend_from_slice(&contract_address_len.to_le_bytes());
    input.extend_from_slice(contract_address.as_bytes());
    input.extend_from_slice(&code_hash);
    input.extend_from_slice(&abi_hash);

    let digest = Blake2b512::digest(&input);
    let mut out = [0_u8; 32];
    out.copy_from_slice(&digest[..32]);
    out
}

fn group_permission_grants_by_account(
    grants: &[(iroha::data_model::account::AccountId, Permission)],
) -> Vec<(iroha::data_model::account::AccountId, Vec<Permission>)> {
    let mut grouped = Vec::<(iroha::data_model::account::AccountId, Vec<Permission>)>::new();
    for (account_id, permission) in grants {
        if let Some((_, permissions)) = grouped
            .iter_mut()
            .find(|(existing_account, _)| existing_account == account_id)
        {
            if !permissions.iter().any(|existing| existing == permission) {
                permissions.push(permission.clone());
            }
        } else {
            grouped.push((account_id.clone(), vec![permission.clone()]));
        }
    }
    grouped
}

async fn wait_for_account_permissions(
    client: &Client,
    account_id: &iroha::data_model::account::AccountId,
    required_permissions: &[Permission],
    timeout: Duration,
    context: &str,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut last_observed = Vec::new();
    loop {
        let mut last_error = None::<String>;
        match client
            .query(FindPermissionsByAccountId::new(account_id.clone()))
            .execute_all()
        {
            Ok(permissions) => {
                let all_present = required_permissions
                    .iter()
                    .all(|required| permissions.iter().any(|permission| permission == required));
                last_observed = permissions;
                if all_present {
                    return Ok(());
                }
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }
        if Instant::now() >= deadline {
            let suffix = last_error
                .map(|err| format!("; last permission query error: {err}"))
                .unwrap_or_default();
            return Err(eyre!(
                "{context}: timed out waiting for permissions on `{account_id}`; required {required_permissions:?}; last observed {last_observed:?}{suffix}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn submit_permission_grants_and_wait(
    client: &Client,
    grants: Vec<(iroha::data_model::account::AccountId, Permission)>,
    timeout: Duration,
    submit_context: &str,
    wait_context: &str,
) -> Result<()> {
    if grants.is_empty() {
        return Ok(());
    }
    let required_permissions = group_permission_grants_by_account(&grants);
    let tx_hash = client
        .submit_all(
            grants
                .into_iter()
                .map(|(account_id, permission)| Grant::account_permission(permission, account_id)),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err_with(|| submit_context.to_owned())?;
    for (account_id, permissions) in required_permissions {
        wait_for_account_permissions(client, &account_id, &permissions, timeout, wait_context)
            .await
            .wrap_err_with(|| {
                let tx_status = client.get_transaction_status(tx_hash).ok().flatten();
                format!(
                    "{wait_context}; permission grant tx hash {tx_hash}; tx status {tx_status:?}"
                )
            })?;
    }
    Ok(())
}

#[cfg(test)]
mod helper_tests {
    use super::*;

    #[test]
    fn group_permission_grants_by_account_deduplicates_permissions() {
        let other_account = gen_account_in("wonderland").0;
        let enact_perm: Permission = CanEnactGovernance.into();
        let propose_perm: Permission = CanProposeContractDeployment {
            contract_address: governance_contract_address(FIRST_CONTRACT_ID),
        }
        .into();
        let grouped = group_permission_grants_by_account(&[
            (ALICE_ID.clone(), enact_perm.clone()),
            (ALICE_ID.clone(), enact_perm.clone()),
            (ALICE_ID.clone(), propose_perm.clone()),
            (other_account.clone(), enact_perm.clone()),
        ]);

        assert_eq!(grouped.len(), 2);
        let alice_permissions = grouped
            .iter()
            .find(|(account_id, _)| account_id == &*ALICE_ID)
            .map(|(_, permissions)| permissions)
            .expect("alice permissions should be grouped");
        assert_eq!(alice_permissions.len(), 2);
        assert!(
            alice_permissions
                .iter()
                .any(|permission| permission == &enact_perm)
        );
        assert!(
            alice_permissions
                .iter()
                .any(|permission| permission == &propose_perm)
        );

        let other_permissions = grouped
            .iter()
            .find(|(account_id, _)| account_id == &other_account)
            .map(|(_, permissions)| permissions)
            .expect("other account permissions should be grouped");
        assert_eq!(other_permissions, &vec![enact_perm]);
    }
}

fn governance_builder_for_hostile_takeover() -> NetworkBuilder {
    let alice_escrow_account = governance_escrow_account_literal();
    let governance_asset_id = governance_asset_definition_id().to_string();
    NetworkBuilder::new()
        .with_peers(4)
        .with_config_layer(move |layer| {
            layer
                .write(["default_account_domain_label"], "wonderland")
                .write(["nexus", "governance", "default_module"], "parliament")
                .write(
                    [
                        "nexus",
                        "governance",
                        "modules",
                        "parliament",
                        "module_type",
                    ],
                    "parliament_sortition_jit",
                )
                .write(
                    [
                        "nexus",
                        "governance",
                        "modules",
                        "parliament",
                        "params",
                        "selection",
                    ],
                    "multibody_sortition",
                )
                .write(["gov", "voting_asset_id"], governance_asset_id.clone())
                .write(["gov", "citizenship_asset_id"], governance_asset_id.clone())
                .write(
                    ["gov", "citizenship_bond_amount"],
                    i64::try_from(CITIZEN_BOND).expect("bond amount should fit i64"),
                )
                .write(["gov", "min_bond_amount"], 0)
                .write(["gov", "plain_voting_enabled"], true)
                .write(["gov", "min_enactment_delay"], 0)
                .write(["gov", "window_span"], 500)
                .write(["gov", "conviction_step_blocks"], 1)
                .write(
                    ["gov", "max_conviction"],
                    i64::try_from(GOV_MAX_CONVICTION).expect("max conviction should fit i64"),
                )
                .write(
                    ["gov", "citizenship_escrow_account"],
                    alice_escrow_account.clone(),
                )
                .write(["gov", "bond_escrow_account"], alice_escrow_account.clone())
                .write(
                    ["gov", "slash_receiver_account"],
                    alice_escrow_account.clone(),
                )
                .write(["gov", "parliament_term_blocks"], 100)
                .write(
                    ["gov", "parliament_quorum_bps"],
                    i64::from(HOSTILE_PARLIAMENT_QUORUM_BPS),
                )
                .write(
                    ["gov", "rules_committee_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(
                    ["gov", "agenda_council_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(
                    ["gov", "interest_panel_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(
                    ["gov", "review_panel_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(
                    ["gov", "policy_jury_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(
                    ["gov", "oversight_committee_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(
                    ["gov", "fma_committee_size"],
                    i64::try_from(HOSTILE_RULES_SIZE).expect("size should fit i64"),
                )
                .write(["gov", "parliament_alternate_size"], 2);
        })
}

fn hostile_required_approvals() -> usize {
    let required = u128::try_from(HOSTILE_RULES_SIZE)
        .expect("size should fit u128")
        .saturating_mul(u128::from(HOSTILE_PARLIAMENT_QUORUM_BPS))
        .saturating_add(9_999)
        .saturating_div(10_000);
    usize::try_from(required.max(1)).expect("required approvals should fit usize")
}

struct HostileFixture {
    network: sandbox::SerializedNetwork,
    http: reqwest::Client,
    ready_peer_idx: usize,
    alice: Client,
    attackers: Vec<(iroha::data_model::account::AccountId, KeyPair)>,
    honest: Vec<(iroha::data_model::account::AccountId, KeyPair)>,
}

async fn setup_hostile_fixture(
    test_name: &'static str,
    attacker_count: usize,
    honest_count: usize,
) -> Result<Option<HostileFixture>> {
    let builder = governance_builder_for_hostile_takeover();
    let Some(network) = sandbox::start_network_async_or_skip(builder, test_name).await? else {
        return Ok(None);
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let ready_peer_idx = wait_for_ready_torii_peer(&network, &http, Duration::from_secs(180))
        .await
        .wrap_err("wait for a Torii peer with live /status")?;
    let ready_peer = &network.peers()[ready_peer_idx];
    let mut alice = ready_peer.client();
    tune_client_timeouts(&mut alice);
    sync::get_status_with_retry_async(&alice)
        .await
        .wrap_err("wait for selected Torii peer status readiness")?;

    let mut all_citizens: Vec<_> = (0..(attacker_count + honest_count))
        .map(|_| gen_account_in("wonderland"))
        .collect();
    let honest = all_citizens.split_off(attacker_count);
    let attackers = all_citizens;

    let gov_domain_id = DomainId::parse_fully_qualified(GOV_DOMAIN_ID)?;
    let asset_def_id = governance_asset_definition_id();
    ensure_domain_setup_for_network(&network, &gov_domain_id)
        .wrap_err("ensure governance domain and lease state for hostile fixture")?;
    wait_for_domain_registration(&alice, &gov_domain_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for governance domain registration in hostile fixture")?;
    alice
        .submit_blocking(
            Register::asset_definition(
                AssetDefinition::numeric(asset_def_id.clone())
                    .with_name(asset_def_id.name().to_string()),
            ),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("register governance asset definition for hostile fixture")?;
    wait_for_asset_definition_registration(&alice, &asset_def_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for governance asset definition registration in hostile fixture")?;

    let deploy_perm: Permission = CanProposeContractDeployment {
        contract_address: governance_contract_address(HOSTILE_DEPLOY_CONTRACT_ID),
    }
    .into();
    let runtime_perm: Permission = CanProposeContractDeployment {
        contract_address: governance_contract_address(HOSTILE_RUNTIME_PERMISSION_CONTRACT_ID),
    }
    .into();
    let enact_perm: Permission = CanEnactGovernance.into();
    let manage_parliament_perm: Permission = CanManageParliament.into();
    submit_permission_grants_and_wait(
        &alice,
        vec![
            (ALICE_ID.clone(), deploy_perm),
            (ALICE_ID.clone(), runtime_perm),
            (ALICE_ID.clone(), enact_perm),
            (ALICE_ID.clone(), manage_parliament_perm),
        ],
        Duration::from_secs(180),
        "submit hostile-fixture governance permission grants to alice",
        "wait for hostile-fixture governance permissions on alice",
    )
    .await
    .wrap_err("grant hostile-fixture governance permissions to alice")?;

    alice
        .submit_all_blocking(
            attackers
                .iter()
                .chain(honest.iter())
                .map(|(account_id, _)| Register::account(Account::new(account_id.clone()))),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("register hostile-fixture accounts")?;
    for (account_id, _) in attackers.iter().chain(honest.iter()) {
        wait_for_account_registration(&alice, account_id, Duration::from_secs(180))
            .await
            .wrap_err_with(|| {
                format!("wait for hostile-fixture account registration `{account_id}`")
            })?;
    }

    let total_accounts = attacker_count.saturating_add(honest_count);
    let total_fund = CITIZEN_FUND.saturating_mul(u128::try_from(total_accounts).expect("count"));
    let alice_asset_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    let funding_mint_tx_hash = alice
        .submit(
            Mint::asset_quantity(
                u64::try_from(total_fund).expect("mint amount should fit u64"),
                alice_asset_id.clone(),
            ),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("mint hostile-fixture governance balances")?;
    wait_for_tx_applied(
        &http,
        &alice.torii_url,
        &hex::encode(funding_mint_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for hostile-fixture proposer mint tx to be applied",
    )
    .await
    .wrap_err("wait for hostile-fixture proposer mint tx")?;
    wait_for_asset_balance(
        &alice,
        alice_asset_id.clone(),
        total_fund,
        Duration::from_secs(180),
        "wait for hostile-fixture proposer mint",
    )
    .await
    .wrap_err("wait for hostile-fixture proposer mint balance")?;

    alice
        .submit_all_blocking(
            attackers
                .iter()
                .chain(honest.iter())
                .map(|(account_id, _)| {
                    Transfer::asset_quantity(
                        AssetId::new(asset_def_id.clone(), ALICE_ID.clone()),
                        u64::try_from(CITIZEN_FUND).expect("fund amount should fit u64"),
                        account_id.clone(),
                    )
                }),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("transfer hostile-fixture funding allocations")?;
    for (account_id, _) in attackers.iter().chain(honest.iter()) {
        wait_for_asset_balance(
            &alice,
            AssetId::new(asset_def_id.clone(), account_id.clone()),
            CITIZEN_FUND,
            BALANCE_WAIT_TIMEOUT,
            "wait for hostile-fixture initial funding distribution",
        )
        .await
        .wrap_err_with(|| format!("wait for hostile-fixture account funding `{account_id}`"))?;
    }

    for (idx, (account_id, key_pair)) in attackers.iter().chain(honest.iter()).enumerate() {
        let mut citizen_client = ready_peer.client_for(account_id, key_pair.private_key().clone());
        tune_client_timeouts(&mut citizen_client);
        let tx_hash = citizen_client
            .submit(
                RegisterCitizen {
                    owner: account_id.clone(),
                    amount: CITIZEN_BOND.into(),
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!("submit hostile-fixture citizen bond #{idx} ({account_id})")
            })?;
        wait_for_tx_applied(
            &http,
            &citizen_client.torii_url,
            &hex::encode(tx_hash.as_ref()),
            Duration::from_secs(180),
            "wait for hostile-fixture citizen bond tx to be applied",
        )
        .await
        .wrap_err_with(|| {
            format!("wait for hostile-fixture bond tx #{idx} ({account_id}) applied")
        })?;
    }
    for (account_id, _) in attackers.iter().chain(honest.iter()) {
        wait_for_asset_balance(
            &alice,
            AssetId::new(asset_def_id.clone(), account_id.clone()),
            BALLOT_LOCK,
            BALANCE_WAIT_TIMEOUT,
            "wait for hostile-fixture post-bond balances",
        )
        .await
        .wrap_err_with(|| format!("wait for hostile-fixture post-bond balance `{account_id}`"))?;
    }

    Ok(Some(HostileFixture {
        network,
        http,
        ready_peer_idx,
        alice,
        attackers,
        honest,
    }))
}

fn hostile_parliament_bodies() -> [ParliamentBody; 7] {
    [
        ParliamentBody::RulesCommittee,
        ParliamentBody::AgendaCouncil,
        ParliamentBody::InterestPanel,
        ParliamentBody::ReviewPanel,
        ParliamentBody::PolicyJury,
        ParliamentBody::OversightCommittee,
        ParliamentBody::FmaCommittee,
    ]
}

fn deploy_parliament_bodies() -> [ParliamentBody; 6] {
    [
        ParliamentBody::RulesCommittee,
        ParliamentBody::AgendaCouncil,
        ParliamentBody::InterestPanel,
        ParliamentBody::ReviewPanel,
        ParliamentBody::PolicyJury,
        ParliamentBody::OversightCommittee,
    ]
}

#[tokio::test]
async fn sora_parliament_lifecycle_smoke() -> Result<()> {
    eprintln!("sora smoke: start");
    let builder = sora_runtime_governance::governance_builder_for_runtime_resilience();

    let Some(network) =
        sandbox::start_network_async_or_skip(builder, stringify!(sora_parliament_lifecycle_smoke))
            .await?
    else {
        return Ok(());
    };

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let ready_peer_idx = wait_for_ready_torii_peer(&network, &http, Duration::from_secs(180))
        .await
        .wrap_err("wait for a Torii peer with live /status")?;
    let ready_peer = &network.peers()[ready_peer_idx];
    let mut alice = ready_peer.client();
    tune_client_timeouts(&mut alice);
    sync::get_status_with_retry_async(&alice)
        .await
        .wrap_err("wait for selected Torii peer status readiness")?;
    eprintln!("sora smoke: ready peer selected");

    let citizens: Vec<_> = (0..CITIZEN_COUNT)
        .map(|_| gen_account_in("wonderland"))
        .collect();
    if citizens.is_empty() {
        return Err(eyre!("expected at least one generated citizen"));
    }
    assert_eq!(
        FIRST_REFERENDUM_VOTERS + SECOND_REFERENDUM_VOTERS,
        CITIZEN_COUNT,
        "referendum voter splits must cover all generated citizens"
    );
    assert!(
        FIRST_REFERENDUM_APPROVE_VOTERS < FIRST_REFERENDUM_VOTERS,
        "first referendum should include both approve and reject votes"
    );
    assert!(
        SECOND_REFERENDUM_REJECT_VOTERS < SECOND_REFERENDUM_VOTERS,
        "second referendum should include both reject and approve votes"
    );
    assert!(
        THIRD_REFERENDUM_APPROVE_VOTERS < THIRD_REFERENDUM_VOTERS,
        "third referendum should include both approve and reject votes"
    );
    let (outsider_id, outsider_key_pair) = gen_account_in("wonderland");
    let unique_citizens: BTreeSet<_> = citizens.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(
        unique_citizens.len(),
        CITIZEN_COUNT,
        "generated citizen identities must be unique"
    );

    let contract_id = FIRST_CONTRACT_ID;
    let reject_contract_id = SECOND_CONTRACT_ID;
    let contract_address = governance_contract_address(contract_id);
    let reject_contract_address = governance_contract_address(reject_contract_id);
    let code_hash_hex = "dd".repeat(32);
    let reject_code_hash_hex = "ee".repeat(32);
    let abi_hash_hex = canonical_abi_hex();
    let proposal_id = compute_proposal_id(&contract_address, &code_hash_hex, &abi_hash_hex);
    let reject_proposal_id = compute_proposal_id(
        &reject_contract_address,
        &reject_code_hash_hex,
        &abi_hash_hex,
    );
    let proposal_id_hex = hex::encode(proposal_id);
    let reject_proposal_id_hex = hex::encode(reject_proposal_id);
    let referendum_id = proposal_id_hex.clone();
    let reject_referendum_id = reject_proposal_id_hex.clone();

    let gov_domain_id = DomainId::parse_fully_qualified(GOV_DOMAIN_ID)?;
    let asset_def_id = governance_asset_definition_id();
    ensure_domain_setup_for_network(&network, &gov_domain_id)
        .wrap_err("ensure governance domain and lease state")?;
    wait_for_domain_registration(&alice, &gov_domain_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for governance domain registration")?;
    alice
        .submit_blocking(
            Register::asset_definition(
                AssetDefinition::numeric(asset_def_id.clone())
                    .with_name(asset_def_id.name().to_string()),
            ),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("register governance numeric asset definition")?;
    wait_for_asset_definition_registration(&alice, &asset_def_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for governance asset definition registration")?;
    eprintln!("sora smoke: governance domain + asset ready");

    let propose_perm: Permission = CanProposeContractDeployment {
        contract_address: contract_address.clone(),
    }
    .into();
    let reject_propose_perm: Permission = CanProposeContractDeployment {
        contract_address: reject_contract_address.clone(),
    }
    .into();
    let enact_perm: Permission = CanEnactGovernance.into();
    let manage_parliament_perm: Permission = CanManageParliament.into();
    submit_permission_grants_and_wait(
        &alice,
        vec![
            (ALICE_ID.clone(), propose_perm),
            (ALICE_ID.clone(), reject_propose_perm),
            (ALICE_ID.clone(), enact_perm),
            (ALICE_ID.clone(), manage_parliament_perm),
        ],
        Duration::from_secs(180),
        "submit governance proposal/enact permission grants to alice",
        "wait for governance proposal/enact permissions on alice",
    )
    .await
    .wrap_err("grant governance proposal/enact permissions to alice")?;

    alice
        .submit_all_blocking(
            citizens
                .iter()
                .map(|(account_id, _)| Register::account(Account::new(account_id.clone()))),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("register citizen accounts")?;
    for (account_id, _) in &citizens {
        wait_for_account_registration(&alice, account_id, Duration::from_secs(180))
            .await
            .wrap_err_with(|| format!("wait for account registration `{account_id}`"))?;
    }
    alice
        .submit_blocking(
            Register::account(Account::new(outsider_id.clone())),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("register outsider account for negative authorization tests")?;
    wait_for_account_registration(&alice, &outsider_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for outsider account registration")?;
    eprintln!("sora smoke: citizen accounts registered");

    let total_fund = CITIZEN_FUND.saturating_mul(u128::try_from(CITIZEN_COUNT).expect("count"));
    let alice_asset_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    let funding_mint_tx_hash = alice
        .submit(
            Mint::asset_quantity(
                u64::try_from(total_fund).expect("total fund should fit u64"),
                alice_asset_id.clone(),
            ),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("mint total governance balances for citizen funding")?;
    wait_for_tx_applied(
        &http,
        &alice.torii_url,
        &hex::encode(funding_mint_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for proposer funding mint tx to be applied",
    )
    .await
    .wrap_err("wait for proposer funding mint tx")?;
    if let Err(initial_mint_wait_err) = wait_for_asset_balance(
        &alice,
        alice_asset_id.clone(),
        total_fund,
        Duration::from_secs(180),
        "wait for proposer funding mint",
    )
    .await
    {
        let observed = numeric_asset_balance_u128(&alice, &alice_asset_id)?.unwrap_or(0);
        if observed > total_fund {
            return Err(eyre!(
                "proposer funding asset exceeded expected amount: observed={observed}, expected={total_fund}"
            ));
        }
        let missing = total_fund.saturating_sub(observed);
        if missing > 0 {
            let retry_mint_tx_hash = alice
                .submit(
                    Mint::asset_quantity(
                        u64::try_from(missing).expect("missing fund should fit u64"),
                        alice_asset_id.clone(),
                    ),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .wrap_err(
                    "retry minting missing governance balances for citizen funding after timeout",
                )?;
            wait_for_tx_applied(
                &http,
                &alice.torii_url,
                &hex::encode(retry_mint_tx_hash.as_ref()),
                Duration::from_secs(180),
                "wait for retry proposer funding mint tx to be applied",
            )
            .await
            .wrap_err("wait for retry proposer funding mint tx")?;
        }
        wait_for_asset_balance(
            &alice,
            alice_asset_id.clone(),
            total_fund,
            Duration::from_secs(180),
            "wait for proposer funding mint after retry",
        )
        .await
        .wrap_err_with(|| format!("initial proposer mint wait failed: {initial_mint_wait_err}"))?;
    }
    eprintln!("sora smoke: proposer funding minted");

    submit_permission_grants_and_wait(
        &alice,
        citizens
            .iter()
            .flat_map(|(account_id, _)| {
                let first_ballot_perm: Permission = CanSubmitGovernanceBallot {
                    referendum_id: referendum_id.clone(),
                }
                .into();
                let second_ballot_perm: Permission = CanSubmitGovernanceBallot {
                    referendum_id: reject_referendum_id.clone(),
                }
                .into();
                [
                    (account_id.clone(), first_ballot_perm),
                    (account_id.clone(), second_ballot_perm),
                ]
            })
            .collect(),
        Duration::from_secs(180),
        "submit ballot permission grants for both referenda",
        "wait for ballot permissions for both referenda",
    )
    .await
    .wrap_err("grant ballot permissions for both referenda")?;

    alice
        .submit_all_blocking(
            citizens.iter().map(|(account_id, _)| {
                Transfer::asset_quantity(
                    AssetId::new(asset_def_id.clone(), ALICE_ID.clone()),
                    u64::try_from(CITIZEN_FUND).expect("fund amount should fit u64"),
                    account_id.clone(),
                )
            }),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("transfer citizen funding allocations")?;

    wait_for_all_citizen_balances(
        &alice,
        &asset_def_id,
        &citizens,
        CITIZEN_FUND,
        BALANCE_WAIT_TIMEOUT,
        "wait for citizen funding distribution",
    )
    .await?;
    eprintln!("sora smoke: citizen funding distributed");
    wait_for_asset_balance(
        &alice,
        alice_asset_id.clone(),
        0,
        BALANCE_WAIT_TIMEOUT,
        "wait for proposer balance after funding",
    )
    .await?;
    eprintln!("sora smoke: proposer post-funding balance settled");

    let mut outsider_client =
        ready_peer.client_for(&outsider_id, outsider_key_pair.private_key().clone());
    tune_client_timeouts(&mut outsider_client);
    let outsider_bond_tx_hash = outsider_client
        .submit(
            RegisterCitizen {
                owner: outsider_id.clone(),
                amount: CITIZEN_BOND.into(),
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit outsider underfunded citizenship bond (negative path)")?;
    wait_for_tx_rejected(
        &http,
        &outsider_client.torii_url,
        &hex::encode(outsider_bond_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for outsider underfunded citizenship bond to be rejected",
    )
    .await
    .wrap_err("outsider underfunded citizenship bond should be rejected")?;
    eprintln!("sora smoke: outsider underfunded bond rejected");

    for (idx, (account_id, key_pair)) in citizens.iter().enumerate() {
        let mut citizen_client = ready_peer.client_for(account_id, key_pair.private_key().clone());
        tune_client_timeouts(&mut citizen_client);
        let tx_hash = citizen_client
            .submit(
                RegisterCitizen {
                    owner: account_id.clone(),
                    amount: CITIZEN_BOND.into(),
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| format!("register citizen bond #{idx} ({account_id})"))?;
        wait_for_tx_applied(
            &http,
            &citizen_client.torii_url,
            &hex::encode(tx_hash.as_ref()),
            Duration::from_secs(180),
            "wait for citizen bond tx to be applied",
        )
        .await
        .wrap_err_with(|| {
            format!("wait for register citizen bond tx #{idx} ({account_id}) applied")
        })?;
    }
    eprintln!("sora smoke: citizen bond txs submitted");

    wait_for_all_citizen_balances(
        &alice,
        &asset_def_id,
        &citizens,
        BALLOT_LOCK,
        BALANCE_WAIT_TIMEOUT,
        "wait for post-bond citizen balances",
    )
    .await?;
    eprintln!("sora smoke: citizen post-bond balances settled");

    let expected_escrow_delta =
        CITIZEN_BOND.saturating_mul(u128::try_from(CITIZEN_COUNT).expect("count"));
    wait_for_asset_balance(
        &alice,
        alice_asset_id.clone(),
        expected_escrow_delta,
        BALANCE_WAIT_TIMEOUT,
        "wait for escrowed citizenship bond total",
    )
    .await?;
    eprintln!("sora smoke: escrow bond total settled");

    let (council_member_id, _) = &citizens[0];
    let council_split = CITIZEN_COUNT / 2;
    let council_members: Vec<_> = citizens
        .iter()
        .take(council_split)
        .map(|(account_id, _)| account_id.clone())
        .collect();
    let council_alternates: Vec<_> = citizens
        .iter()
        .skip(council_split)
        .map(|(account_id, _)| account_id.clone())
        .collect();
    alice
        .submit(
            PersistCouncilForEpoch {
                epoch: 0,
                members: council_members.clone(),
                alternates: council_alternates,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("persist fallback council for epoch 0")?;
    wait_for_council_member_present(&alice, council_member_id, 0, Duration::from_secs(180))
        .await
        .wrap_err("wait for persisted council epoch 0 member")?;
    eprintln!("sora smoke: council persisted");

    alice
        .submit(
            ProposeDeployContract {
                contract_address: contract_address.clone(),
                code_hash_hex: code_hash_hex.clone(),
                abi_hash_hex: abi_hash_hex.clone(),
                abi_version: "1".to_string(),
                window: None,
                mode: Some(VotingMode::Plain),
                manifest_provenance: Some(manifest_provenance(
                    &code_hash_hex,
                    &abi_hash_hex,
                    &ALICE_KEYPAIR,
                )),
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("propose governance contract deployment referendum")?;
    wait_for_proposal_found(&alice, &proposal_id_hex, Duration::from_secs(180))
        .await
        .wrap_err("wait for governance proposal to be queryable")?;
    eprintln!("sora smoke: proposal submitted");

    let mut unauthorized_approver_client =
        ready_peer.client_for(&outsider_id, outsider_key_pair.private_key().clone());
    tune_client_timeouts(&mut unauthorized_approver_client);
    let unauthorized_approval_tx_hash = unauthorized_approver_client
        .submit(
            ApproveGovernanceProposal {
                body: ParliamentBody::RulesCommittee,
                proposal_id,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit unauthorized proposal approval attempt from outsider account")?;
    wait_for_tx_rejected(
        &http,
        &unauthorized_approver_client.torii_url,
        &hex::encode(unauthorized_approval_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for unauthorized proposal approval attempt to be rejected",
    )
    .await
    .wrap_err("unauthorized proposal approval attempt should be rejected")?;

    let proposal_payload = alice
        .get_gov_proposal_json(&proposal_id_hex)
        .wrap_err("query first governance proposal payload for parliament snapshot")?;
    let rules_approvers =
        proposal_snapshot_body_members(&proposal_payload, ParliamentBody::RulesCommittee)
            .wrap_err("extract rules committee roster for first proposal")?
            .ok_or_else(|| eyre!("first proposal is missing parliament snapshot"))?;
    let first_rules_approver = rules_approvers
        .first()
        .cloned()
        .expect("rules committee roster should include at least one member");
    let first_rules_key_pair = find_account_keypair(&citizens, &first_rules_approver)
        .wrap_err("find key pair for first rules committee approver")?;
    let mut first_rules_client = ready_peer.client_for(
        &first_rules_approver,
        first_rules_key_pair.private_key().clone(),
    );
    tune_client_timeouts(&mut first_rules_client);
    let first_rules_tx_hash = first_rules_client
        .submit(
            ApproveGovernanceProposal {
                body: ParliamentBody::RulesCommittee,
                proposal_id,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit first rules committee approval")?;
    wait_for_tx_applied(
        &http,
        &first_rules_client.torii_url,
        &hex::encode(first_rules_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for first rules committee approval transaction to be applied",
    )
    .await
    .wrap_err("wait for first rules committee approval applied")?;
    wait_for_referendum_found(&alice, &referendum_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for referendum record to appear")?;
    wait_for_referendum_status(&alice, &referendum_id, "Proposed", Duration::from_secs(60))
        .await
        .wrap_err("wait for referendum to remain proposed after one rules ballot")?;

    cast_stage_approvals_from_snapshot(
        &http,
        ready_peer,
        &citizens,
        &proposal_payload,
        proposal_id,
        &[
            ParliamentBody::RulesCommittee,
            ParliamentBody::AgendaCouncil,
        ],
        "first proposal rules+agenda gate",
    )
    .await?;
    wait_for_referendum_status(&alice, &referendum_id, "Proposed", Duration::from_secs(60))
        .await
        .wrap_err("deploy referendum must remain proposed after only Rules + Agenda")?;
    eprintln!("sora smoke: deploy referendum stayed proposed after Rules + Agenda only");

    cast_stage_approvals_from_snapshot(
        &http,
        ready_peer,
        &citizens,
        &proposal_payload,
        proposal_id,
        &[
            ParliamentBody::InterestPanel,
            ParliamentBody::ReviewPanel,
            ParliamentBody::PolicyJury,
            ParliamentBody::OversightCommittee,
        ],
        "first proposal remaining parliament gates",
    )
    .await?;
    wait_for_referendum_status(&alice, &referendum_id, "Open", Duration::from_secs(180))
        .await
        .wrap_err("wait for referendum status to open after full parliament gate")?;
    eprintln!("sora smoke: referendum open");

    for (idx, (account_id, key_pair)) in citizens.iter().take(FIRST_REFERENDUM_VOTERS).enumerate() {
        let mut citizen_client = ready_peer.client_for(account_id, key_pair.private_key().clone());
        tune_client_timeouts(&mut citizen_client);
        citizen_client
            .submit(
                CastPlainBallot {
                    referendum_id: referendum_id.clone(),
                    owner: account_id.clone(),
                    amount: BALLOT_LOCK.into(),
                    duration_blocks: BALLOT_DURATION_BLOCKS,
                    direction: if idx < FIRST_REFERENDUM_APPROVE_VOTERS {
                        0
                    } else {
                        1
                    },
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| format!("cast citizen ballot #{idx} ({account_id})"))?;
    }
    let expected_total_weight = expected_plain_total_weight(FIRST_REFERENDUM_VOTERS);
    wait_for_tally_total(
        &alice,
        &referendum_id,
        expected_total_weight,
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for full ballot tally ingestion")?;
    eprintln!("sora smoke: tally reached expected total");

    let premature_enact_tx_hash = alice
        .submit(
            EnactReferendum {
                referendum_id: proposal_id,
                preimage_hash: [0; 32],
                at_window: AtWindow {
                    lower: 0,
                    upper: u64::MAX,
                },
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit premature enact referendum before finalize (negative path)")?;
    wait_for_tx_rejected(
        &http,
        &alice.torii_url,
        &hex::encode(premature_enact_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for premature enact referendum tx to be rejected",
    )
    .await
    .wrap_err("premature enact referendum should be rejected before finalize")?;
    eprintln!("sora smoke: premature enact rejected");

    let finalize_tx_hash = alice
        .submit(
            FinalizeReferendum {
                referendum_id: referendum_id.clone(),
                proposal_id,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("finalize referendum")?;
    wait_for_tx_applied(
        &http,
        &alice.torii_url,
        &hex::encode(finalize_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for finalize referendum tx to be applied",
    )
    .await
    .wrap_err("wait for finalize referendum tx applied")?;
    wait_for_proposal_status(
        &alice,
        &proposal_id_hex,
        "Approved",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for approved proposal status before enactment")?;

    let enact_tx_hash = alice
        .submit(
            EnactReferendum {
                referendum_id: proposal_id,
                preimage_hash: [0; 32],
                at_window: AtWindow {
                    lower: 0,
                    upper: u64::MAX,
                },
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("enact referendum")?;
    wait_for_tx_applied(
        &http,
        &alice.torii_url,
        &hex::encode(enact_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for enact referendum tx to be applied",
    )
    .await
    .wrap_err("wait for enact referendum tx applied")?;
    wait_for_referendum_status(&alice, &referendum_id, "Closed", Duration::from_secs(180))
        .await
        .wrap_err("wait for closed referendum status")?;
    wait_for_proposal_status(
        &alice,
        &proposal_id_hex,
        "Enacted",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for enacted proposal status")?;
    eprintln!("sora smoke: enactment observed for first referendum");

    let referendum_payload = alice.get_gov_referendum_json(&referendum_id)?;
    assert_eq!(
        referendum_payload
            .get("found")
            .and_then(norito::json::Value::as_bool),
        Some(true),
        "referendum endpoint should report existing record"
    );
    let referendum_status = referendum_payload
        .get("referendum")
        .and_then(|value| value.get("status"))
        .and_then(norito::json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(referendum_status, "Closed");

    let proposal_payload = alice.get_gov_proposal_json(&proposal_id_hex)?;
    assert_eq!(
        proposal_payload
            .get("found")
            .and_then(norito::json::Value::as_bool),
        Some(true),
        "proposal endpoint should report existing record"
    );
    let proposal_status = proposal_payload
        .get("proposal")
        .and_then(|value| value.get("status"))
        .and_then(norito::json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(proposal_status, "Enacted");

    let tally_payload = alice.get_gov_tally_json(&referendum_id)?;
    let approve = tally_payload
        .get("approve")
        .and_then(json_u128)
        .unwrap_or_default();
    let reject = tally_payload
        .get("reject")
        .and_then(json_u128)
        .unwrap_or_default();
    assert!(
        approve > reject,
        "approval votes should exceed rejection votes"
    );

    let deployed_instance = alice.get_gov_contract_json(&contract_address)?;
    assert_eq!(
        deployed_instance
            .get("found")
            .and_then(norito::json::Value::as_bool),
        Some(true),
        "expected governed contract binding for `{contract_address}`"
    );
    assert_eq!(
        deployed_instance
            .get("code_hash_hex")
            .and_then(norito::json::Value::as_str),
        Some(code_hash_hex.as_str()),
        "deployed instance should be bound to the enacted code hash"
    );

    let manifest_payload = alice
        .get_contract_manifest_json(&code_hash_hex)
        .wrap_err("fetch contract manifest for enacted code hash")?;
    assert_eq!(
        manifest_payload
            .get("manifest")
            .and_then(|manifest| manifest.get("code_hash"))
            .and_then(norito::json::Value::as_str),
        Some(code_hash_hex.as_str()),
        "manifest code hash should match enacted contract hash"
    );
    assert_eq!(
        manifest_payload
            .get("manifest")
            .and_then(|manifest| manifest.get("abi_hash"))
            .and_then(norito::json::Value::as_str),
        Some(abi_hash_hex.as_str()),
        "manifest abi hash should match proposed ABI hash"
    );
    eprintln!("sora smoke: deployment side effects verified");

    alice
        .submit(
            ProposeDeployContract {
                contract_address: reject_contract_address.clone(),
                code_hash_hex: reject_code_hash_hex.clone(),
                abi_hash_hex: abi_hash_hex.clone(),
                abi_version: "1".to_string(),
                window: None,
                mode: Some(VotingMode::Plain),
                manifest_provenance: Some(manifest_provenance(
                    &reject_code_hash_hex,
                    &abi_hash_hex,
                    &ALICE_KEYPAIR,
                )),
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("propose second governance contract deployment referendum for rejection path")?;
    wait_for_proposal_found(&alice, &reject_proposal_id_hex, Duration::from_secs(180))
        .await
        .wrap_err("wait for second governance proposal to be queryable")?;
    eprintln!("sora smoke: rejection-path proposal submitted");

    let reject_proposal_payload = alice
        .get_gov_proposal_json(&reject_proposal_id_hex)
        .wrap_err("query second governance proposal payload for parliament snapshot")?;
    cast_stage_approvals_from_snapshot(
        &http,
        ready_peer,
        &citizens,
        &reject_proposal_payload,
        reject_proposal_id,
        &deploy_parliament_bodies(),
        "rejection-path deploy parliament gate",
    )
    .await?;
    wait_for_referendum_found(&alice, &reject_referendum_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for rejection-path referendum record to appear")?;
    wait_for_referendum_status(
        &alice,
        &reject_referendum_id,
        "Open",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for rejection-path referendum status to open")?;

    for (idx, (account_id, key_pair)) in citizens
        .iter()
        .skip(FIRST_REFERENDUM_VOTERS)
        .take(SECOND_REFERENDUM_VOTERS)
        .enumerate()
    {
        let mut citizen_client = ready_peer.client_for(account_id, key_pair.private_key().clone());
        tune_client_timeouts(&mut citizen_client);
        citizen_client
            .submit(
                CastPlainBallot {
                    referendum_id: reject_referendum_id.clone(),
                    owner: account_id.clone(),
                    amount: BALLOT_LOCK.into(),
                    duration_blocks: BALLOT_DURATION_BLOCKS,
                    direction: if idx < SECOND_REFERENDUM_REJECT_VOTERS {
                        1
                    } else {
                        0
                    },
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!("cast rejection-path citizen ballot #{idx} ({account_id})")
            })?;
    }
    wait_for_tally_total(
        &alice,
        &reject_referendum_id,
        expected_plain_total_weight(SECOND_REFERENDUM_VOTERS),
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for rejection-path ballot tally ingestion")?;

    let reject_finalize_tx_hash = alice
        .submit(
            FinalizeReferendum {
                referendum_id: reject_referendum_id.clone(),
                proposal_id: reject_proposal_id,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("finalize rejection-path referendum")?;
    wait_for_tx_applied(
        &http,
        &alice.torii_url,
        &hex::encode(reject_finalize_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for rejection-path finalize tx to be applied",
    )
    .await
    .wrap_err("wait for rejection-path finalize tx applied")?;
    wait_for_proposal_status(
        &alice,
        &reject_proposal_id_hex,
        "Rejected",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for rejection-path proposal status")?;

    let rejected_enact_tx_hash = alice
        .submit(
            EnactReferendum {
                referendum_id: reject_proposal_id,
                preimage_hash: [0; 32],
                at_window: AtWindow {
                    lower: 0,
                    upper: u64::MAX,
                },
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit enactment for rejected proposal (negative path)")?;
    wait_for_tx_rejected(
        &http,
        &alice.torii_url,
        &hex::encode(rejected_enact_tx_hash.as_ref()),
        Duration::from_secs(180),
        "wait for rejected proposal enactment tx to be rejected",
    )
    .await
    .wrap_err("enactment of rejected proposal should be rejected")?;

    let reject_tally_payload = alice.get_gov_tally_json(&reject_referendum_id)?;
    let reject_path_approve = reject_tally_payload
        .get("approve")
        .and_then(json_u128)
        .unwrap_or_default();
    let reject_path_reject = reject_tally_payload
        .get("reject")
        .and_then(json_u128)
        .unwrap_or_default();
    assert!(
        reject_path_reject > reject_path_approve,
        "rejection-path votes should reject the proposal"
    );

    let reject_proposal_payload = alice.get_gov_proposal_json(&reject_proposal_id_hex)?;
    let reject_proposal_status = reject_proposal_payload
        .get("proposal")
        .and_then(|value| value.get("status"))
        .and_then(norito::json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        reject_proposal_status, "Rejected",
        "second proposal should finish as rejected"
    );
    eprintln!("sora smoke: rejection-path referendum verified");

    let mut runtime_fixture = sora_runtime_governance::RuntimeGovernanceFixture {
        network,
        http,
        ready_peer_idx,
        alice,
        citizens,
        asset_def_id,
        alice_asset_id,
    };
    let runtime_outcome =
        sora_runtime_governance::enact_runtime_upgrade_round(&mut runtime_fixture, "smoke", None)
            .await
            .wrap_err("run shared runtime-upgrade governance round in smoke test")?;
    assert!(
        runtime_outcome.activated_height > 0,
        "runtime-upgrade governance round should produce a positive activation height"
    );
    eprintln!("sora smoke: runtime-upgrade governance path verified");

    Ok(())
}

#[tokio::test]
async fn sora_parliament_hostile_takeover_blocked_without_sortition_capture() -> Result<()> {
    let Some(fixture) = setup_hostile_fixture(
        stringify!(sora_parliament_hostile_takeover_blocked_without_sortition_capture),
        HOSTILE_ATTACKERS_BLOCKED,
        HOSTILE_HONEST_BLOCKED,
    )
    .await?
    else {
        return Ok(());
    };

    let ready_peer = &fixture.network.peers()[fixture.ready_peer_idx];
    let honest_members: Vec<_> = fixture
        .honest
        .iter()
        .take(HOSTILE_RULES_SIZE)
        .map(|(account_id, _)| account_id.clone())
        .collect();
    assert_eq!(
        honest_members.len(),
        HOSTILE_RULES_SIZE,
        "blocked hostile scenario requires enough honest parliament members"
    );
    assert!(
        honest_members.len() >= hostile_required_approvals(),
        "blocked hostile scenario must seat enough honest members to satisfy quorum"
    );
    let honest_alternates: Vec<_> = fixture
        .honest
        .iter()
        .skip(HOSTILE_RULES_SIZE)
        .map(|(account_id, _)| account_id.clone())
        .collect();
    fixture
        .alice
        .submit(
            PersistCouncilForEpoch {
                epoch: 0,
                members: honest_members.clone(),
                alternates: honest_alternates,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("persist honest-only parliament selection for blocked hostile scenario")?;
    wait_for_council_member_present(
        &fixture.alice,
        honest_members.first().expect("at least one honest member"),
        0,
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for honest-only parliament selection")?;

    let contract_address = governance_contract_address(HOSTILE_DEPLOY_CONTRACT_ID);
    let code_hash_hex = HOSTILE_DEPLOY_CODE_HASH_HEX.to_owned();
    let abi_hash_hex = canonical_abi_hex();
    let proposal_id = compute_proposal_id(&contract_address, &code_hash_hex, &abi_hash_hex);
    let proposal_id_hex = hex::encode(proposal_id);
    let referendum_id = proposal_id_hex.clone();

    fixture
        .alice
        .submit(
            ProposeDeployContract {
                contract_address: contract_address.clone(),
                code_hash_hex: code_hash_hex.clone(),
                abi_hash_hex: abi_hash_hex.clone(),
                abi_version: "1".to_owned(),
                window: None,
                mode: Some(VotingMode::Plain),
                manifest_provenance: Some(manifest_provenance(
                    &code_hash_hex,
                    &abi_hash_hex,
                    &ALICE_KEYPAIR,
                )),
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit blocked hostile deployment proposal")?;
    wait_for_proposal_found(&fixture.alice, &proposal_id_hex, Duration::from_secs(180))
        .await
        .wrap_err("wait for blocked hostile proposal to be queryable")?;
    wait_for_referendum_found(&fixture.alice, &referendum_id, Duration::from_secs(180))
        .await
        .wrap_err("wait for blocked hostile referendum to be queryable")?;

    for (idx, (attacker_id, attacker_keypair)) in fixture.attackers.iter().take(3).enumerate() {
        let mut attacker_client =
            ready_peer.client_for(attacker_id, attacker_keypair.private_key().clone());
        tune_client_timeouts(&mut attacker_client);
        let rules_hash = attacker_client
            .submit(
                ApproveGovernanceProposal {
                    body: ParliamentBody::RulesCommittee,
                    proposal_id,
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!("submit blocked hostile rules approval attempt #{idx} ({attacker_id})")
            })?;
        wait_for_tx_rejected(
            &fixture.http,
            &attacker_client.torii_url,
            &hex::encode(rules_hash.as_ref()),
            Duration::from_secs(180),
            "wait for blocked hostile rules approval attempt rejection",
        )
        .await
        .wrap_err_with(|| {
            format!("blocked hostile rules approval attempt should be rejected for `{attacker_id}`")
        })?;

        let agenda_hash = attacker_client
            .submit(
                ApproveGovernanceProposal {
                    body: ParliamentBody::AgendaCouncil,
                    proposal_id,
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!("submit blocked hostile agenda approval attempt #{idx} ({attacker_id})")
            })?;
        wait_for_tx_rejected(
            &fixture.http,
            &attacker_client.torii_url,
            &hex::encode(agenda_hash.as_ref()),
            Duration::from_secs(180),
            "wait for blocked hostile agenda approval attempt rejection",
        )
        .await
        .wrap_err_with(|| {
            format!(
                "blocked hostile agenda approval attempt should be rejected for `{attacker_id}`"
            )
        })?;
    }

    wait_for_referendum_status(
        &fixture.alice,
        &referendum_id,
        "Proposed",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("blocked hostile referendum should remain Proposed")?;
    let proposal_payload = fixture
        .alice
        .get_gov_proposal_json(&proposal_id_hex)
        .wrap_err("query blocked hostile proposal")?;
    let proposal_status = proposal_payload
        .get("proposal")
        .and_then(|value| value.get("status"))
        .and_then(norito::json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        proposal_status, "Proposed",
        "wealthy non-members must not progress proposal without sortition capture"
    );

    Ok(())
}

#[tokio::test]
async fn sora_parliament_hostile_takeover_enacts_malicious_deploy_and_runtime_after_economic_capture()
-> Result<()> {
    let Some(fixture) = setup_hostile_fixture(
        stringify!(
            sora_parliament_hostile_takeover_enacts_malicious_deploy_and_runtime_after_economic_capture
        ),
        HOSTILE_ATTACKERS_CAPTURED,
        HOSTILE_HONEST_CAPTURED,
    )
    .await?
    else {
        return Ok(());
    };

    let ready_peer = &fixture.network.peers()[fixture.ready_peer_idx];
    let attacker_members: Vec<_> = fixture.attackers.iter().take(HOSTILE_RULES_SIZE).collect();
    assert_eq!(
        attacker_members.len(),
        HOSTILE_RULES_SIZE,
        "captured hostile scenario requires full committee capture to satisfy quorum"
    );
    assert!(
        attacker_members.len() >= hostile_required_approvals(),
        "captured hostile scenario must include enough attacker members to satisfy quorum"
    );
    let council_members: Vec<_> = attacker_members
        .iter()
        .map(|(account_id, _)| (*account_id).clone())
        .collect();
    let council_alternates: Vec<_> = fixture
        .honest
        .iter()
        .map(|(account_id, _)| account_id.clone())
        .collect();
    fixture
        .alice
        .submit(
            PersistCouncilForEpoch {
                epoch: 0,
                members: council_members.clone(),
                alternates: council_alternates,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("persist attacker-captured parliament selection")?;
    wait_for_council_member_present(
        &fixture.alice,
        council_members
            .first()
            .expect("captured hostile scenario should have members"),
        0,
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for attacker-captured parliament selection")?;

    let contract_address = governance_contract_address(HOSTILE_DEPLOY_CONTRACT_ID);
    let code_hash_hex = HOSTILE_DEPLOY_CODE_HASH_HEX.to_owned();
    let abi_hash_hex = canonical_abi_hex();
    let deploy_proposal_id = compute_proposal_id(&contract_address, &code_hash_hex, &abi_hash_hex);
    let deploy_proposal_id_hex = hex::encode(deploy_proposal_id);
    let deploy_referendum_id = deploy_proposal_id_hex.clone();

    let deploy_voters: Vec<_> = fixture.attackers.iter().take(6).collect();
    submit_permission_grants_and_wait(
        &fixture.alice,
        deploy_voters
            .iter()
            .map(|(account_id, _)| {
                let ballot_perm: Permission = CanSubmitGovernanceBallot {
                    referendum_id: deploy_referendum_id.clone(),
                }
                .into();
                (account_id.clone(), ballot_perm)
            })
            .collect(),
        Duration::from_secs(180),
        "submit hostile deploy referendum ballot permission grants",
        "wait for hostile deploy referendum ballot permissions",
    )
    .await
    .wrap_err("grant hostile deploy referendum ballot permissions")?;

    fixture
        .alice
        .submit(
            ProposeDeployContract {
                contract_address: contract_address.clone(),
                code_hash_hex: code_hash_hex.clone(),
                abi_hash_hex: abi_hash_hex.clone(),
                abi_version: "1".to_owned(),
                window: None,
                mode: Some(VotingMode::Plain),
                manifest_provenance: Some(manifest_provenance(
                    &code_hash_hex,
                    &abi_hash_hex,
                    &ALICE_KEYPAIR,
                )),
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit captured hostile deployment proposal")?;
    wait_for_proposal_found(
        &fixture.alice,
        &deploy_proposal_id_hex,
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for captured hostile deploy proposal to be queryable")?;

    for body in deploy_parliament_bodies() {
        for (member_id, member_keypair) in &attacker_members {
            let mut member_client =
                ready_peer.client_for(member_id, member_keypair.private_key().clone());
            tune_client_timeouts(&mut member_client);
            member_client
                .submit(CastParliamentBallot {
                    body,
                    proposal_id: deploy_proposal_id,
                    decision: ParliamentDecision::Approve,
                }, iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None))
                .wrap_err_with(|| {
                    format!(
                        "submit attacker-captured deploy approval for body {body:?} from `{member_id}`"
                    )
                })?;
        }
    }
    wait_for_referendum_status(
        &fixture.alice,
        &deploy_referendum_id,
        "Open",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for captured hostile deploy referendum to open")?;

    for (idx, (account_id, key_pair)) in deploy_voters.iter().enumerate() {
        let mut voter_client = ready_peer.client_for(account_id, key_pair.private_key().clone());
        tune_client_timeouts(&mut voter_client);
        voter_client
            .submit(
                CastPlainBallot {
                    referendum_id: deploy_referendum_id.clone(),
                    owner: account_id.clone(),
                    amount: BALLOT_LOCK.into(),
                    duration_blocks: BALLOT_DURATION_BLOCKS,
                    direction: 0,
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!("cast captured hostile deploy ballot #{idx} ({account_id})")
            })?;
    }
    wait_for_tally_total(
        &fixture.alice,
        &deploy_referendum_id,
        expected_plain_total_weight(deploy_voters.len()),
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for captured hostile deploy tally ingestion")?;

    let deploy_finalize_hash = fixture
        .alice
        .submit(
            FinalizeReferendum {
                referendum_id: deploy_referendum_id.clone(),
                proposal_id: deploy_proposal_id,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit captured hostile deploy finalize")?;
    wait_for_tx_applied(
        &fixture.http,
        &fixture.alice.torii_url,
        &hex::encode(deploy_finalize_hash.as_ref()),
        Duration::from_secs(180),
        "wait for captured hostile deploy finalize tx applied",
    )
    .await
    .wrap_err("captured hostile deploy finalize should apply")?;
    wait_for_proposal_status(
        &fixture.alice,
        &deploy_proposal_id_hex,
        "Approved",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("captured hostile deploy proposal should become approved")?;

    let deploy_enact_hash = fixture
        .alice
        .submit(
            EnactReferendum {
                referendum_id: deploy_proposal_id,
                preimage_hash: [0; 32],
                at_window: AtWindow {
                    lower: 0,
                    upper: u64::MAX,
                },
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit captured hostile deploy enact")?;
    wait_for_tx_applied(
        &fixture.http,
        &fixture.alice.torii_url,
        &hex::encode(deploy_enact_hash.as_ref()),
        Duration::from_secs(180),
        "wait for captured hostile deploy enact tx applied",
    )
    .await
    .wrap_err("captured hostile deploy enact should apply")?;
    wait_for_proposal_status(
        &fixture.alice,
        &deploy_proposal_id_hex,
        "Enacted",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("captured hostile deploy proposal should become enacted")?;

    let runtime_manifest = RuntimeUpgradeManifest {
        name: "parliament.hostile.runtime.v1".to_owned(),
        description: "captured parliament runtime tamper scenario".to_owned(),
        abi_version: 1,
        abi_hash: parse_hex32(&canonical_abi_hex()),
        added_syscalls: vec![],
        added_pointer_types: vec![],
        start_height: HOSTILE_RUNTIME_START_HEIGHT,
        end_height: HOSTILE_RUNTIME_END_HEIGHT,
        sbom_digests: vec![],
        slsa_attestation: vec![],
        provenance: vec![],
    };
    let runtime_proposal_id =
        sora_runtime_governance::compute_runtime_upgrade_proposal_id(&runtime_manifest);
    let runtime_proposal_id_hex = hex::encode(runtime_proposal_id);
    let runtime_referendum_id = runtime_proposal_id_hex.clone();
    let runtime_voters: Vec<_> = fixture.attackers.iter().skip(6).take(6).collect();
    submit_permission_grants_and_wait(
        &fixture.alice,
        runtime_voters
            .iter()
            .map(|(account_id, _)| {
                let ballot_perm: Permission = CanSubmitGovernanceBallot {
                    referendum_id: runtime_referendum_id.clone(),
                }
                .into();
                (account_id.clone(), ballot_perm)
            })
            .collect(),
        Duration::from_secs(180),
        "submit hostile runtime referendum ballot permission grants",
        "wait for hostile runtime referendum ballot permissions",
    )
    .await
    .wrap_err("grant hostile runtime referendum ballot permissions")?;

    fixture
        .alice
        .submit(
            ProposeRuntimeUpgradeProposal {
                manifest: runtime_manifest.clone(),
                window: None,
                mode: Some(VotingMode::Plain),
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit captured hostile runtime upgrade proposal")?;
    wait_for_proposal_found(
        &fixture.alice,
        &runtime_proposal_id_hex,
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for captured hostile runtime proposal to be queryable")?;

    for body in hostile_parliament_bodies() {
        for (member_id, member_keypair) in &attacker_members {
            let mut member_client =
                ready_peer.client_for(member_id, member_keypair.private_key().clone());
            tune_client_timeouts(&mut member_client);
            member_client
                .submit(CastParliamentBallot {
                    body,
                    proposal_id: runtime_proposal_id,
                    decision: ParliamentDecision::Approve,
                }, iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None))
                .wrap_err_with(|| {
                    format!(
                        "submit attacker-captured runtime approval for body {body:?} from `{member_id}`"
                    )
                })?;
        }
    }
    wait_for_referendum_status(
        &fixture.alice,
        &runtime_referendum_id,
        "Open",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for captured hostile runtime referendum to open")?;

    for (idx, (account_id, key_pair)) in runtime_voters.iter().enumerate() {
        let mut voter_client = ready_peer.client_for(account_id, key_pair.private_key().clone());
        tune_client_timeouts(&mut voter_client);
        voter_client
            .submit(
                CastPlainBallot {
                    referendum_id: runtime_referendum_id.clone(),
                    owner: account_id.clone(),
                    amount: BALLOT_LOCK.into(),
                    duration_blocks: BALLOT_DURATION_BLOCKS,
                    direction: 0,
                },
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!("cast captured hostile runtime ballot #{idx} ({account_id})")
            })?;
    }
    wait_for_tally_total(
        &fixture.alice,
        &runtime_referendum_id,
        expected_plain_total_weight(runtime_voters.len()),
        Duration::from_secs(180),
    )
    .await
    .wrap_err("wait for captured hostile runtime tally ingestion")?;

    let runtime_finalize_hash = fixture
        .alice
        .submit(
            FinalizeReferendum {
                referendum_id: runtime_referendum_id.clone(),
                proposal_id: runtime_proposal_id,
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit captured hostile runtime finalize")?;
    wait_for_tx_applied(
        &fixture.http,
        &fixture.alice.torii_url,
        &hex::encode(runtime_finalize_hash.as_ref()),
        Duration::from_secs(180),
        "wait for captured hostile runtime finalize tx applied",
    )
    .await
    .wrap_err("captured hostile runtime finalize should apply")?;
    wait_for_proposal_status(
        &fixture.alice,
        &runtime_proposal_id_hex,
        "Approved",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("captured hostile runtime proposal should become approved")?;

    let runtime_enact_hash = fixture
        .alice
        .submit(
            EnactReferendum {
                referendum_id: runtime_proposal_id,
                preimage_hash: [0; 32],
                at_window: AtWindow {
                    lower: 0,
                    upper: u64::MAX,
                },
            },
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("submit captured hostile runtime enact")?;
    wait_for_tx_applied(
        &fixture.http,
        &fixture.alice.torii_url,
        &hex::encode(runtime_enact_hash.as_ref()),
        Duration::from_secs(180),
        "wait for captured hostile runtime enact tx applied",
    )
    .await
    .wrap_err("captured hostile runtime enact should apply")?;
    wait_for_proposal_status(
        &fixture.alice,
        &runtime_proposal_id_hex,
        "Enacted",
        Duration::from_secs(180),
    )
    .await
    .wrap_err("captured hostile runtime proposal should become enacted")?;

    let upgrades_payload = fixture
        .alice
        .get_runtime_upgrades_json()
        .wrap_err("query runtime upgrades after captured hostile enactment")?;
    let runtime_manifest_present = upgrades_payload
        .get("items")
        .and_then(norito::json::Value::as_array)
        .into_iter()
        .flatten()
        .any(|entry| {
            entry
                .get("record")
                .and_then(|record| record.get("manifest"))
                .and_then(|manifest| manifest.get("name"))
                .and_then(norito::json::Value::as_str)
                == Some(runtime_manifest.name.as_str())
        });
    assert!(
        runtime_manifest_present,
        "captured hostile runtime proposal should publish runtime upgrade record"
    );

    Ok(())
}
