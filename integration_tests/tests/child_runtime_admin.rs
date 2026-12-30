//! Four real validators govern a signed child foundation and recover its authority on restart.
//!
//! Standalone journeys pin a fixture parent. The joint sponsorship journey binds its
//! signed child to a second four-validator Global root and verifies its record proofs.
//! Every live transition uses paid ordinary transactions and native consensus; no selection,
//! administrator state, certificate result or support record is injected after genesis.
//! Qualification requires `IROHA_TEST_REQUIRE_NETWORK=1`; an ordinary developer sandbox skip
//! follows the shared harness policy and supplies no network qualification evidence.

use std::{
    collections::BTreeMap,
    num::NonZeroU64,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sandbox;
use iroha::{blocking::Client, client::TransactionWaitOptions};
use iroha_config::base::toml::WriteExt as _;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    Level, NetworkId,
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetId},
    block::consensus::{RootFeePolicy, SumeragiGenesisContextParameters, SumeragiRootScope},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    domain::Domain,
    isi::{
        CustomInstruction, Grant, InstructionBox, Log, Mint, Register, Transfer,
        child_runtime::{AttestChildRuntimeSupportV1, AuthorizeChildRuntimeActionV1},
    },
    parameter::{
        CustomParameter, Parameter, runtime_upgrade_policy::RuntimeUpgradePolicyV1,
        system::ConsensusMode,
    },
    runtime::{
        child_admin::{
            ChildAdminSignatureV1, ChildRootIdentityV1, ChildRuntimeAdminActionV1,
            ChildRuntimeAdminCertificateV1, ChildRuntimeAdminPlanV1, ChildRuntimeAdminPolicyV1,
            foundation::ChildRuntimeFoundationV1,
        },
        definition::{RootSelectionV1, SelectionId},
        lifecycle::{
            ChangeSetId, ChangeSetStatusV1, ChangeSetV1, RootScopeV1, RuntimeNoticeV1,
            SelectionTransitionV1,
        },
    },
    sns::{DATASPACE_ALIAS_SUFFIX_ID, NameSelectorV1},
    sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier, VerifiedSumeragiBlock},
    transaction::{FeePaymentIntent, SignedTransaction},
};
use iroha_genesis::GenesisBuilder;
use iroha_model_base::{chain::ChainId, domain::DomainId, topology::DataSpaceId};
use iroha_primitives::{json::Json, numeric::Quantity};
use iroha_test_network::{Network, NetworkBuilder};
use iroha_test_samples::ALICE_ID;
use norito::json;
use toml::{Table, Value};

use crate::governed_activation::harness;

#[path = "support/listener_credential.rs"]
mod listener_credential;
#[path = "support/multisig_activation.rs"]
mod multisig_activation;

#[path = "child_runtime_admin/pair.rs"]
mod pair;
#[path = "child_runtime_admin/pair_contract.rs"]
mod pair_contract;
#[path = "support/private_fee_sponsor.rs"]
mod private_fee_sponsor;
#[path = "support/retained_state/child.rs"]
mod retained_child;

const LABEL: &str = "child-runtime-admin";
const HEIGHT_TIMEOUT: Duration = Duration::from_secs(240);
const MULTISIG_REGISTRATION: &str = "iroha.multisig.derived_registration.v1";
const RESTRICTED_READ: &str = "iroha.dataspace.restricted_read_delegation.v1";

fn admins() -> Vec<KeyPair> {
    let mut keys: Vec<_> = (0x71..=0x73)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519))
        .collect();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    keys
}

fn policy() -> ChildRuntimeAdminPolicyV1 {
    let notice = RuntimeNoticeV1 {
        blocks: 2,
        ms: 0,
        approval_cushion_ms: 0,
    };
    ChildRuntimeAdminPolicyV1 {
        revision: 1,
        admins: admins()
            .iter()
            .map(|key| key.public_key().clone())
            .collect(),
        threshold: 2,
        notice: RuntimeUpgradePolicyV1 {
            support_window_blocks: std::num::NonZeroU64::MIN,
            activation: notice,
            disable: notice,
        },
        provenance: None,
    }
}

fn parent() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"independent child-admin test parent pin; parent anchoring is a separate gate",
    )))
}

fn manifest() -> [u8; 32] {
    NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, LABEL)
        .unwrap()
        .name_hash()
}

fn home() -> DataSpaceId {
    DataSpaceId::from_hash(&manifest())
}

// Public catalog authoring reproduces the exact fixed genesis recipe. It grants no live
// activation authority: Core's original signed-genesis owner validates this selection itself.
fn foundation() -> Result<SelectionId> {
    let catalog = iroha_core::runtime::release_catalog()?;
    let mut selected = catalog.baseline.clone();
    let mut published: BTreeMap<_, _> = catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect();
    for module in ["iroha.runtime.lifecycle.v1", "iroha.runtime.child_admin.v1"] {
        let change = catalog.activation(module, &selected, &published, parent(), 1, [0; 32])?;
        let applied = change.apply(&selected, &published)?;
        published.extend(applied.published);
        selected = applied.selection;
    }
    Ok(selected.id()?)
}

fn builder() -> Result<NetworkBuilder> {
    child_builder(false, parent())
}

fn child_builder(sponsorship: bool, parent_network_id: NetworkId) -> Result<NetworkBuilder> {
    child_with_accounts(sponsorship, parent_network_id, Vec::new())
}

fn child_owner() -> KeyPair {
    KeyPair::from_seed(vec![0x61; 32], Algorithm::Ed25519)
}

fn child_with_accounts(
    sponsorship: bool,
    parent_network_id: NetworkId,
    additional: Vec<InstructionBox>,
) -> Result<NetworkBuilder> {
    let key = child_owner();
    let owner = AccountId::new(key.public_key().clone());
    let chain: ChainId = LABEL.into();
    let fee_asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let domain = DomainId::try_new("fees", LABEL)?;
    let staking =
        iroha_genesis::default_staking_policy(fee_asset.clone(), owner.clone(), owner.clone());
    let mut context = SumeragiGenesisContextParameters::recommended();
    context.root_scope = SumeragiRootScope::Dataspace {
        parent_network_id,
        dataspace_id: home(),
    };
    let mut parameters = vec![
        Parameter::Custom(
            ChildRuntimeFoundationV1 {
                selection: if sponsorship {
                    iroha_core::runtime::guarded_child_foundation_selection_id()?
                } else {
                    foundation()?
                },
                policy: policy(),
            }
            .to_custom_parameter()?,
        ),
        Parameter::Custom(
            RootFeePolicy {
                fee_asset_id: fee_asset.clone(),
                fee_sink_account_id: owner.clone(),
                sponsor_vault_custody_account_id: if sponsorship {
                    private_fee_sponsor::custody()
                } else {
                    owner.clone()
                },
                successful_claim_fee_exempt_authorities: Default::default(),
                base_fee: Quantity::one(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: Quantity::one(),
                per_gas_unit_fee: Quantity::one(),
            }
            .into_custom_parameter()?,
        ),
    ];
    for (name, value) in [
        ("ivm_gas_tech_account_id", norito::json!(owner.to_string())),
        (
            "ivm_gas_accepted_assets",
            norito::json::Value::Array(vec![fee_asset.canonical_address().into()]),
        ),
        (
            "ivm_gas_units_per_gas",
            norito::json!([{
                "asset": (fee_asset.canonical_address()), "units_per_gas": 1,
                "twap_local_per_xor": "1", "liquidity_profile": "tier2", "volatility_class": "stable"
            }]),
        ),
    ] {
        parameters.push(Parameter::Custom(CustomParameter::new(
            name.parse()?,
            Json::new(value),
        )));
    }
    let mut instructions: Vec<InstructionBox> = vec![
        Register::account(Account::new(ALICE_ID.clone())).into(),
        Register::domain(Domain::new(domain.clone())).into(),
        Register::asset_definition(AssetDefinition::numeric(
            fee_asset.clone(),
            "Child administration fee",
            AssetBalancePolicy::DataspaceRestricted,
            Some(domain),
        ))
        .into(),
        Grant::account_permission(
            iroha_executor_data_model::permission::query::CanReadAllLedgerData,
            ALICE_ID.clone(),
        )
        .into(),
        Grant::account_permission(
            iroha_executor_data_model::permission::query::CanReadRestrictedDataspace {
                dataspace: home(),
            },
            ALICE_ID.clone(),
        )
        .into(),
    ];
    if sponsorship {
        instructions.push(Register::account(Account::new(private_fee_sponsor::custody())).into());
        instructions.push(
            Register::account(
                Account::new(iroha_test_samples::BOB_ID.clone()).with_controller(Some(
                    iroha_data_model::account::AccountController::single(
                        iroha_test_samples::BOB_KEYPAIR.public_key().clone(),
                    ),
                )),
            )
            .into(),
        );
    }
    for account in [owner, ALICE_ID.clone()] {
        instructions.push(
            Mint::asset_quantity(
                1_000_000_u32,
                AssetId::with_scope(
                    fee_asset.clone(),
                    account,
                    AssetBalanceScope::Dataspace(home()),
                ),
            )
            .into(),
        );
    }
    instructions.extend(additional);
    let signed_chain = chain.clone();
    let signed_key = key.clone();
    Ok(NetworkBuilder::new()
        .with_api_token(listener_credential::listener_credential()?)
        .with_base_seed(LABEL)
        .with_peers(4)
        .with_permissioned_consensus()
        .with_auto_populated_trusted_peers()
        .with_genesis_keypair(key)
        .with_block_cadence(Duration::from_secs(1))
        .with_genesis_block(move |_, entries| {
            let genesis = GenesisBuilder::new_without_executor(
                signed_chain.clone(),
                ".",
                CryptoAdmissionPolicyV1::new(vec![
                    Algorithm::Ed25519,
                    Algorithm::Secp256k1,
                    Algorithm::BlsNormal,
                ])
                .unwrap(),
            )
            .with_staking_policy(staking.clone())
            .unwrap()
            .with_block_cadence_ms(NonZeroU64::new(1_000).unwrap())
            .set_topology(entries)
            .with_sumeragi_context_parameters(context);
            let genesis = parameters
                .clone()
                .into_iter()
                .fold(genesis, GenesisBuilder::append_parameter)
                .next_transaction();
            instructions
                .clone()
                .into_iter()
                .fold(genesis, GenesisBuilder::append_instruction)
                .build_raw()
                .unwrap()
                .with_consensus_mode(ConsensusMode::Permissioned.into())
                .with_consensus_meta()
                .unwrap()
                .build_and_sign(&signed_key)
                .unwrap()
        })
        .with_config_layer(move |layer| {
            layer
                .write("chain", chain.to_string())
                .write(["concurrency", "rayon_global_threads"], 2_i64)
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1_073_741_824_i64,
                )
                .write(
                    ["nexus", "lane_catalog"],
                    vec![Value::Table(
                        Table::new()
                            .write("index", 0_i64)
                            .write("alias", "private-root")
                            .write("dataspace", LABEL)
                            .write("visibility", "restricted")
                            .write("storage", "full_replica"),
                    )],
                )
                .write(
                    ["nexus", "dataspace_catalog"],
                    vec![Value::Table(
                        Table::new()
                            .write("alias", LABEL)
                            .write("manifest_hash", hex::encode(manifest()))
                            .write("fault_tolerance", 1_i64),
                    )],
                )
                .write(["nexus", "routing_policy", "default_lane"], 0_i64)
                .write(["nexus", "routing_policy", "default_dataspace"], LABEL);
        }))
}

fn fee() -> FeePaymentIntent {
    // The ordinary client obtains and signs the exact quote for each child instruction.
    FeePaymentIntent::authority(Vec::new(), None)
}

fn submit(client: &Client, instruction: impl Into<InstructionBox>) -> Result<u64> {
    let hash = client.submit(instruction.into(), fee())?;
    client
        .wait_for_transaction_applied(hash, TransactionWaitOptions::default())?
        .block_height
        .ok_or_else(|| eyre!("applied child transaction has no committed height"))
}

fn applied_on_every_validator(network: &Network, hash: HashOf<SignedTransaction>) -> Result<u64> {
    let mut agreed = None;
    for peer in network.validators() {
        let receipt = peer
            .client()
            .wait_for_transaction_applied_local(hash, TransactionWaitOptions::default())
            .wrap_err_with(|| format!("{} did not apply {hash}", peer.mnemonic()))?;
        let height = receipt
            .block_height
            .ok_or_else(|| eyre!("{} omitted the block height for {hash}", peer.mnemonic()))?;
        ensure!(
            *agreed.get_or_insert(height) == height,
            "{} returned a different block height for {hash}",
            peer.mnemonic()
        );
    }
    agreed.ok_or_else(|| eyre!("no validators observed {hash}"))
}

fn reject(client: &Client, instruction: impl Into<InstructionBox>, reason: &str) -> Result<()> {
    let error = submit(client, instruction).expect_err("invalid child action must not apply");
    ensure!(
        format!("{error:?}").contains(reason),
        "unexpected refusal: {error:?}"
    );
    Ok(())
}

fn identity(network: &Network, parent_network_id: NetworkId) -> Result<ChildRootIdentityV1> {
    let metadata = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?;
    let scope = metadata.sumeragi_context.root_scope;
    ensure!(
        scope
            == SumeragiRootScope::Dataspace {
                parent_network_id,
                dataspace_id: home()
            }
    );
    Ok(ChildRootIdentityV1 {
        network: network.network_id(),
        parent_network: parent_network_id,
        dataspace: home(),
        instance: scope
            .instance_id(
                &iroha_core::sumeragi::crypto::BlsCrypto::new(),
                network.network_id(),
                network.chain_id().as_str(),
            )?
            .0,
    })
}

fn certificate(
    network: &Network,
    policy: &ChildRuntimeAdminPolicyV1,
    nonce: u64,
    action: ChildRuntimeAdminActionV1,
    signatures: usize,
) -> Result<AuthorizeChildRuntimeActionV1> {
    certificate_for_parent(network, parent(), policy, nonce, action, signatures)
}

fn certificate_for_parent(
    network: &Network,
    parent_network_id: NetworkId,
    policy: &ChildRuntimeAdminPolicyV1,
    nonce: u64,
    action: ChildRuntimeAdminActionV1,
    signatures: usize,
) -> Result<AuthorizeChildRuntimeActionV1> {
    let height = harness::tip(&network.client())?;
    let plan = ChildRuntimeAdminPlanV1 {
        root: identity(network, parent_network_id)?,
        policy_id: policy.id()?,
        policy_revision: policy.revision,
        nonce,
        valid_from: height + 1,
        valid_until: height + 64,
        action,
    };
    let signatures = admins()[..signatures]
        .iter()
        .map(|key| ChildAdminSignatureV1::sign(&plan, key))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(AuthorizeChildRuntimeActionV1 {
        certificate: ChildRuntimeAdminCertificateV1 { plan, signatures },
    })
}

fn draft(network: &Network, module: &str, height: u64, marker: u8) -> Result<ChangeSetV1> {
    draft_with_qualification(network, module, height, [marker; 32])
}

fn draft_with_qualification(
    network: &Network,
    module: &str,
    height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1> {
    let mut agreed = None;
    for peer in network.validators() {
        let response = peer.client().client().post_runtime_draft_upgrade_json(
            module,
            height,
            &hex::encode(qualification),
        )?;
        let change: ChangeSetV1 = json::from_value(response["change_set"].clone())?;
        ensure!(
            change.network == network.network_id()
                && change.root == RootScopeV1::DataSpace(home())
                && change.effective_height == height
                && change.qualification == qualification
        );
        ensure!(response["id_hex"].as_str() == Some(hex::encode(change.id()?.0).as_str()));
        ensure!(change.predecessor.to_string() == harness::runtime_view(peer)?.selection_id_hex);
        if let Some(expected) = &agreed {
            ensure!(expected == &change, "validator drafts differ");
        } else {
            agreed = Some(change);
        }
    }
    agreed.ok_or_else(|| eyre!("child has no validators"))
}

fn assert_record(
    network: &Network,
    id: ChangeSetId,
    status: ChangeSetStatusV1,
    selection: SelectionId,
    supports: usize,
) -> Result<()> {
    for peer in network.validators() {
        let view = harness::runtime_view(peer)?;
        let record = view.record(id).ok_or_else(|| {
            let known: Vec<_> = view.records.iter().map(|(id, _)| id.as_str()).collect();
            eyre!("{} is missing child change {id}, expected {status:?} with {supports} attestations, selection={}, recorded={known:?}",
                peer.mnemonic(), view.selection_id_hex)
        })?;
        ensure!(
            view.selection_id_hex == selection.to_string()
                && record.status == status
                && record.attestations.len() == supports,
            "child validators disagree on authority transition"
        );
        ensure!(record.change_set.root == RootScopeV1::DataSpace(home()));
    }
    Ok(())
}

fn carry(network: &Network, client: &Client, target: u64) -> Result<()> {
    let deadline = Instant::now() + HEIGHT_TIMEOUT;
    while harness::tip(client)? < target {
        ensure!(
            Instant::now() < deadline,
            "child did not reach activation height"
        );
        let carrier = Log::new(Level::INFO, format!("child admin carrier toward {target}"));
        applied_on_every_validator(network, client.submit(carrier, fee())?)?;
    }
    harness::await_height_on_every_peer(network, target)
}

fn support(
    network: &Network,
    client: &Client,
    id: ChangeSetId,
    selection: SelectionId,
    count: usize,
) -> Result<()> {
    for (index, peer) in network.validators().iter().take(count).enumerate() {
        let drafted = peer
            .client()
            .client()
            .post_runtime_attest_upgrade_json(&hex::encode(id.0))?;
        let instruction = harness::drafted_instruction(&drafted)?;
        let support = instruction
            .as_any()
            .downcast_ref::<AttestChildRuntimeSupportV1>()
            .ok_or_else(|| eyre!("child node drafted a universal support instruction"))?;
        ensure!(support.attestation.attestation.root == RootScopeV1::DataSpace(home()));
        applied_on_every_validator(network, client.submit(instruction, fee())?)?;
        assert_record(
            network,
            id,
            ChangeSetStatusV1::Scheduled,
            selection,
            index + 1,
        )?;
    }
    Ok(())
}

fn child_verifier(network: &Network) -> Result<SumeragiFinalityVerifier> {
    let genesis = network.genesis().0;
    let validators = iroha_genesis::signed_genesis_validator_pops(&genesis)?
        .into_iter()
        .map(|(public_key, proof_of_possession)| FinalityValidator {
            public_key,
            proof_of_possession,
        })
        .collect();
    Ok(SumeragiFinalityVerifier::new(
        &genesis,
        network.chain_id().as_ref(),
        validators,
    )?)
}

fn verify_history(network: &Network, through: u64) -> Result<Hash> {
    verify_history_with_tip(network, through, |_| Ok(()))
}

fn verify_history_with_tip(
    network: &Network,
    through: u64,
    mut check: impl FnMut(&VerifiedSumeragiBlock) -> Result<()>,
) -> Result<Hash> {
    let original = child_verifier(network)?;
    let mut common = None;
    for peer in network.validators() {
        let mut verifier = original.clone();
        let client = peer.client();
        let mut terminal = None;
        for height in 1..=through {
            let proof = client.client().get_sumeragi_finality_proof(
                NonZeroU64::new(height).unwrap(),
                verifier.root_scope(),
            )?;
            let verified = verifier.verify(&proof)?;
            if height == through {
                check(&verified)?;
                terminal = Some(verified.context_id());
            }
        }
        let terminal = terminal.ok_or_else(|| eyre!("missing positive child history"))?;
        if let Some(expected) = common {
            ensure!(terminal == expected, "certified child results differ");
        }
        common = Some(terminal);
    }
    common.ok_or_else(|| eyre!("no child validators"))
}

/// An existing child adopts keyed State, AXT receipts, native AMX and the paired host.
/// Each step has its own administrator action and support votes.
/// The activated root must redeem two issuer-signed transfers in a single paid
/// contract invocation and refuse a fresh replay after a full restart.
#[test]
fn four_validators_activate_amx_and_axt_source_receipts_then_restart() -> Result<()> {
    use iroha_core::runtime::AXT_PAIR_MODULE as PAIR;
    use iroha_data_model::{
        block::proofs::TrustedBlockProofAnchor,
        runtime::{
            axt_source_receipts::MODULE as AXT,
            definition::{DefinitionDescriptorV1, HostProfileDescriptorV1},
            keyed_state::PROFILE_NAME as KEYED,
            native_amx,
        },
    };
    const AMX: &str = "iroha.runtime.native_amx_capture.v1";
    let context = "four_validators_activate_amx_and_axt_source_receipts_then_restart";
    let Some((network, runtime)) =
        sandbox::start_network_blocking_or_skip(pair::builder()?, context)?
    else {
        return Ok(());
    };
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4);
    let client = network.client();
    let admins = policy();
    let catalog = iroha_core::runtime::release_catalog()?;
    let mut selected = foundation()?;
    let mut approved = Vec::new();
    let original = network.network_id();
    let prior = Log::new(Level::INFO, "paid work before keyed adoption".into());
    let start = applied_on_every_validator(&network, client.submit(prior, fee())?)?;
    ensure!(start > 1);
    let history = verify_history(&network, start)?;
    let profile = ivm::IvmProfileId::C10_AXT_PAIR;
    let pair_host = DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
        abi_version: 1,
        abi_hash: profile.abi_hash(),
        metering: ivm::gas::schedule_hash_for_policy(profile.policy())
            .ok_or_else(|| eyre!("paired AXT schedule missing"))?
            .into(),
    });
    let pair_id = pair_host.id()?;

    // A kernel change alone cannot issue receipts. Every draft reads the newly
    // committed predecessor after the previous activation, including the cutover.
    for (nonce, module) in [KEYED, KEYED, AXT, AMX, PAIR].into_iter().enumerate() {
        let height = harness::tip(&client)? + 12;
        if module == KEYED {
            let refusal = harness::draft_refusal(&network.validators()[0], AXT, height)?;
            ensure!(
                refusal.contains("source receipts require keyed State"),
                "{refusal}"
            );
        }
        if module == AXT {
            let refusal = harness::draft_refusal(&network.validators()[0], PAIR, height)?;
            ensure!(
                refusal.contains("activate keyed AXT source receipts"),
                "{refusal}"
            );
        }
        let change = draft(&network, module, height, 0xA0 + u8::try_from(nonce)?)?;
        ensure!(change.predecessor == selected && change.successor != selected);
        if module == PAIR {
            ensure!(change.publish == std::slice::from_ref(&pair_host));
            ensure!(change.transitions == [SelectionTransitionV1::Activate(pair_id)]);
        }
        let id = change.id()?;
        let signed = certificate(
            &network,
            &admins,
            u64::try_from(nonce)?,
            ChildRuntimeAdminActionV1::Schedule {
                change_set: change.clone(),
                provenance: Vec::new(),
            },
            usize::from(admins.threshold),
        )?;
        applied_on_every_validator(&network, client.submit(signed, fee())?)?;
        assert_record(&network, id, ChangeSetStatusV1::Scheduled, selected, 0)?;
        support(&network, &client, id, selected, 4)?;
        carry(&network, &client, height)?;
        selected = change.successor;
        assert_record(
            &network,
            id,
            ChangeSetStatusV1::Activated(height),
            selected,
            4,
        )?;
        for peer in network.validators() {
            let route = peer.client().client().get_runtime_upgrades_json()?;
            let root: RootSelectionV1 = json::from_value(route["selection"].clone())?;
            ensure!(root.id()? == selected && catalog.unsupported(&root).is_none());
            ensure!(iroha_core::runtime::keyed_state::selected(&root) == (nonce >= 1));
            ensure!(
                catalog.service_enabled(
                    root.services_profile,
                    native_amx::SERVICE,
                    Hash::new(native_amx::SERVICE_CLOSURE).into(),
                )? == matches!(module, AMX | PAIR)
            );
            ensure!(
                catalog.axt_source_receipts_enabled(&root)? == matches!(module, AXT | AMX | PAIR)
            );
            ensure!(root.active.binary_search(&pair_id).is_ok() == (module == PAIR));
        }
        eprintln!("child activation module={module} height={height} selection={selected}");
        approved.push(change);
    }

    let refusal =
        harness::draft_refusal(&network.validators()[0], PAIR, harness::tip(&client)? + 12)?;
    ensure!(
        refusal.contains("paired AXT host already active"),
        "{refusal}"
    );
    let asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let source = AssetId::with_scope(
        asset.clone(),
        ALICE_ID.clone(),
        AssetBalanceScope::Dataspace(home()),
    );
    let recipient = network
        .genesis()
        .0
        .external_transactions()
        .next()
        .ok_or_else(|| eyre!("missing funded child genesis authority"))?
        .authority()
        .clone();
    let payment = Transfer::asset_quantity(source, 17_u32, recipient.clone());
    let hash = client.submit(payment, fee())?;
    let height = applied_on_every_validator(&network, hash)?;
    ensure!(height > approved.last().unwrap().effective_height);
    let check_tip = |verified: &VerifiedSumeragiBlock| -> Result<()> {
        let block = verified.block();
        let tx = block
            .external_transactions()
            .find(|tx| tx.hash() == hash)
            .ok_or_else(|| eyre!("certified tip lacks the paid transfer"))?;
        tx.verify_signature()?;
        let entry = tx.hash_as_entrypoint();
        let anchor = TrustedBlockProofAnchor::from_verified_finality(block, verified, &entry)?;
        let proof = block
            .network_execution_proof(&entry)
            .ok_or_else(|| eyre!("missing transfer execution proof"))?;
        ensure!(proof.verify(&anchor) && proof.output_proof.output().result().is_ok());
        let call = Hash::from(entry);
        let transcripts = proof
            .fastpq_transcripts
            .get(&call)
            .ok_or_else(|| eyre!("missing source transfer transcript"))?;
        ensure!(
            transcripts.iter().any(|item| {
                item.batch_hash == call
                    && item.poseidon_preimage_digest.is_some()
                    && item.deltas.iter().any(|delta| {
                        delta.asset_definition == asset
                            && delta.from_account == *ALICE_ID
                            && delta.to_account == recipient
                            && delta.amount == Quantity::from(17_u32)
                    })
            }),
            "certified source execution differs from the submitted transfer"
        );
        Ok(())
    };
    let certified = verify_history_with_tip(&network, height, check_tip)?;
    let restarted = &network.validators()[3];
    runtime.block_on(restarted.shutdown());
    let layers: Vec<_> = network.config_layers_for_peer(restarted).collect();
    runtime
        .block_on(restarted.start_checked(layers.iter(), None))
        .wrap_err("restart child after paired AXT host activation")?;
    harness::await_height_on_every_peer(&network, height)?;
    ensure!(network.network_id() == original && verify_history(&network, start)? == history);
    ensure!(verify_history_with_tip(&network, height, check_tip)? == certified);
    pair::redeem(&network, &runtime)?;
    ensure!(network.network_id() == original && verify_history(&network, start)? == history);
    ensure!(verify_history_with_tip(&network, height, check_tip)? == certified);
    for change in approved {
        assert_record(
            &network,
            change.id()?,
            ChangeSetStatusV1::Activated(change.effective_height),
            selected,
            4,
        )?;
    }
    Ok(())
}

#[test]
fn four_validators_authorize_support_activate_and_restart_child_runtime() -> Result<()> {
    let Some((network, runtime)) = sandbox::start_network_blocking_or_skip(builder()?, LABEL)?
    else {
        return Ok(());
    };
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4);
    let client = network.client();
    let original = foundation()?;
    let initial = policy();
    let cancel_height = harness::tip(&client)? + 14;
    let cancelled = draft(&network, RESTRICTED_READ, cancel_height, 0x41)?;
    ensure!(cancelled.predecessor == original && cancelled.successor != original);
    let successor = cancelled.successor;
    let multisig = draft(&network, MULTISIG_REGISTRATION, cancel_height, 0x41)?;
    ensure!(multisig.predecessor == original && multisig.successor != original);
    ensure!(multisig.successor != successor);
    // Neither draft may change the active selection or schedule a change.
    for peer in network.validators() {
        let view = harness::runtime_view(peer)?;
        ensure!(view.selection_id_hex == original.to_string() && view.records.is_empty());
    }
    let cancelled_id = cancelled.id()?;
    let schedule = certificate(
        &network,
        &initial,
        0,
        ChildRuntimeAdminActionV1::Schedule {
            change_set: cancelled,
            provenance: Vec::new(),
        },
        2,
    )?;
    let mut foreign = schedule.clone();
    foreign.certificate.plan.root.parent_network =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"another parent")));
    foreign.certificate.signatures = admins()[..2]
        .iter()
        .map(|key| ChildAdminSignatureV1::sign(&foreign.certificate.plan, key))
        .collect::<Result<_, _>>()?;
    reject(&client, foreign, "action names another root")?;
    let height = submit(&client, schedule.clone())?;
    harness::await_height_on_every_peer(&network, height)?;
    assert_record(
        &network,
        cancelled_id,
        ChangeSetStatusV1::Scheduled,
        original,
        0,
    )?;
    let cancel = certificate(
        &network,
        &initial,
        1,
        ChildRuntimeAdminActionV1::Cancel(cancelled_id),
        2,
    )?;
    let cancelled_at = submit(&client, cancel)?;
    harness::await_height_on_every_peer(&network, cancelled_at)?;
    assert_record(
        &network,
        cancelled_id,
        ChangeSetStatusV1::Cancelled(cancelled_at),
        original,
        0,
    )?;
    reject(&client, schedule, "nonce is not the next consumable nonce")?;

    // Three validator signatures are a consensus quorum but cannot authorize an upgrade.
    let lapsed = draft(&network, RESTRICTED_READ, harness::tip(&client)? + 8, 0x43)?;
    let lapsed_id = lapsed.id()?;
    let height = submit(
        &client,
        certificate(
            &network,
            &initial,
            2,
            ChildRuntimeAdminActionV1::Schedule {
                change_set: lapsed.clone(),
                provenance: Vec::new(),
            },
            2,
        )?,
    )?;
    harness::await_height_on_every_peer(&network, height)?;
    support(&network, &client, lapsed_id, original, 3)?;
    carry(&network, &client, lapsed.effective_height)?;
    assert_record(
        &network,
        lapsed_id,
        ChangeSetStatusV1::Lapsed(lapsed.effective_height),
        original,
        3,
    )?;

    let change = draft(&network, RESTRICTED_READ, harness::tip(&client)? + 12, 0x42)?;
    ensure!(change.predecessor == original && change.successor == successor);
    let catalog = iroha_core::runtime::release_catalog()?;
    let mut wires = Vec::new();
    for transition in &change.transitions {
        if let SelectionTransitionV1::Bind(binding) = transition {
            ensure!(catalog.native_module(&binding.implementation) == Some(RESTRICTED_READ));
            wires.push(binding.wire_id.as_str());
        }
    }
    wires.sort_unstable();
    ensure!(
        wires
            == [
                "iroha.grant",
                "iroha.register",
                "iroha.revoke",
                "iroha.unregister"
            ]
    );
    let id = change.id()?;
    let action = ChildRuntimeAdminActionV1::Schedule {
        change_set: change.clone(),
        provenance: Vec::new(),
    };
    reject(
        &client,
        certificate(&network, &initial, 3, action.clone(), 1)?,
        "falls short of the committed threshold",
    )?;
    let height = submit(&client, certificate(&network, &initial, 3, action, 2)?)?;
    harness::await_height_on_every_peer(&network, height)?;
    support(&network, &client, id, original, 4)?;
    // Support is every actual committee member, not merely consensus's three-vote quorum.
    for peer in network.validators() {
        let view = harness::runtime_view(peer)?;
        let mut signed: Vec<_> = view
            .record(id)
            .unwrap()
            .attestations
            .iter()
            .map(|signed| signed.attestation.validator.clone())
            .collect();
        let mut committee = view.committee;
        signed.sort();
        committee.sort();
        ensure!(signed == committee && signed.len() == 4);
    }
    carry(&network, &client, change.effective_height)?;
    assert_record(
        &network,
        id,
        ChangeSetStatusV1::Activated(change.effective_height),
        change.successor,
        4,
    )?;

    // The signed child foundation has a compiled restricted-read successor.
    // Its newly selected permission bundle has no further such successor.
    for peer in network.validators() {
        let refusal = harness::draft_refusal(peer, RESTRICTED_READ, change.effective_height + 12)?;
        ensure!(
            refusal.contains("restricted-read predecessor composition is not compiled"),
            "unexpected restricted-read drafting error: {refusal}"
        );
    }
    let mut rotated = initial.clone();
    rotated.revision = 2;
    rotated.threshold = 3;
    let height = submit(
        &client,
        certificate(
            &network,
            &initial,
            4,
            ChildRuntimeAdminActionV1::RotatePolicy(rotated.clone()),
            2,
        )?,
    )?;
    harness::await_height_on_every_peer(&network, height)?;
    let certified = verify_history(&network, height)?;
    let restarted = &network.validators()[3];
    runtime.block_on(restarted.shutdown());
    let layers: Vec<_> = network.config_layers_for_peer(restarted).collect();
    runtime
        .block_on(restarted.start_checked(layers.iter(), None))
        .wrap_err("restart child from its original signed genesis and Kura")?;
    harness::await_height_on_every_peer(&network, height)?;
    ensure!(verify_history(&network, height)? == certified);
    assert_record(
        &network,
        id,
        ChangeSetStatusV1::Activated(change.effective_height),
        change.successor,
        4,
    )?;

    // The restarted seat must retain the nonce and rotated threshold, and all four must agree
    // on an ordinary fresh action under it. No snapshot or query DTO supplies that authority.
    let mut next = rotated.clone();
    next.revision = 3;
    let action = ChildRuntimeAdminActionV1::RotatePolicy(next);
    reject(
        &restarted.client(),
        certificate(&network, &rotated, 5, action.clone(), 2)?,
        "falls short of the committed threshold",
    )?;
    let valid = certificate(&network, &rotated, 5, action, 3)?;
    let height = submit(&restarted.client(), valid.clone())?;
    harness::await_height_on_every_peer(&network, height)?;
    reject(&restarted.client(), valid, "action names another policy")?;
    verify_history(&network, height)?;
    Ok(())
}

#[test]
fn four_validators_activate_derived_multisig_registration() -> Result<()> {
    let context = "four_validators_activate_derived_multisig_registration";
    let Some((network, runtime)) = sandbox::start_network_blocking_or_skip(builder()?, context)?
    else {
        return Ok(());
    };
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4);
    let client = network.client();
    let original = foundation()?;
    let initial = policy();
    let change = draft(
        &network,
        MULTISIG_REGISTRATION,
        harness::tip(&client)? + 12,
        0x4d,
    )?;
    ensure!(change.predecessor == original && change.successor != original);
    let id = change.id()?;
    let mut rebinds = change
        .transitions
        .iter()
        .filter_map(|transition| match transition {
            SelectionTransitionV1::Bind(binding) => Some(binding),
            _ => None,
        });
    let binding = rebinds
        .next()
        .ok_or_else(|| eyre!("missing multisig binding"))?;
    ensure!(binding.wire_id == CustomInstruction::WIRE_ID && rebinds.next().is_none());
    let catalog = iroha_core::runtime::release_catalog()?;
    ensure!(catalog.native_module(&binding.implementation) == Some(MULTISIG_REGISTRATION));

    let schedule = certificate(
        &network,
        &initial,
        0,
        ChildRuntimeAdminActionV1::Schedule {
            change_set: change.clone(),
            provenance: Vec::new(),
        },
        usize::from(initial.threshold),
    )?;
    let schedule_hash = client.submit(schedule, fee())?;
    let scheduled_at = applied_on_every_validator(&network, schedule_hash)?;
    eprintln!("CHILD_MULTISIG_SCHEDULE tx={schedule_hash} height={scheduled_at} change_set={id}");
    assert_record(&network, id, ChangeSetStatusV1::Scheduled, original, 0)?;
    support(&network, &client, id, original, 4)?;
    carry(&network, &client, change.effective_height)?;

    for peer in network.validators() {
        let route = peer.client().client().get_runtime_upgrades_json()?;
        let view = harness::RuntimeView::from_route(&route)?;
        let selected: RootSelectionV1 = json::from_value(route["selection"].clone())?;
        ensure!(
            selected.id()? == change.successor
                && view.selection_id_hex == change.successor.to_string()
        );
        ensure!(
            selected
                .bindings
                .iter()
                .find(|b| b.wire_id == CustomInstruction::WIRE_ID)
                == Some(binding)
        );
        let record = view
            .record(id)
            .ok_or_else(|| eyre!("missing multisig change record"))?;
        ensure!(
            record.change_set == change
                && record.status == ChangeSetStatusV1::Activated(change.effective_height)
        );
        let mut voters = Vec::new();
        for signed in &record.attestations {
            signed.verify()?;
            let vote = &signed.attestation;
            ensure!(
                vote.network == change.network
                    && vote.root == change.root
                    && vote.change_set == id
                    && vote.predecessor == original
                    && vote.successor == change.successor
            );
            voters.push(vote.validator.clone());
        }
        voters.sort();
        let mut expected = view.committee;
        expected.sort();
        expected.dedup();
        ensure!(
            voters == expected && voters.len() == 4,
            "missing committee support"
        );
    }
    let registered_at = multisig_activation::exercise(&network, &client)?;
    ensure!(registered_at > change.effective_height);
    harness::await_height_on_every_peer(&network, registered_at)?;
    let certified = verify_history(&network, registered_at)?;
    eprintln!(
        "MULTISIG_REGISTRATION_ACTIVATED network={} child={} admin_threshold={}/{} validator_support=4/4 change_set={} predecessor={} successor={} scheduled={} activated={} implementation={} registration={} certified={}",
        network.network_id(),
        home(),
        initial.threshold,
        initial.admins.len(),
        id,
        original,
        change.successor,
        scheduled_at,
        change.effective_height,
        binding.implementation,
        registered_at,
        certified,
    );
    Ok(())
}
