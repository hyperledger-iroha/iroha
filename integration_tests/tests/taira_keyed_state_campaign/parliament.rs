//! Four disposable validators and sixteen funded citizens on one certified predecessor.

use super::*;
use iroha_config_base::read::ConfigReader;
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::{
    isi::{governance::RegisterCitizen, taira_read_scope::ScheduleTairaReadScopeV1},
    parameter::{
        Parameter,
        system::{SumeragiNposParameters, SumeragiParameter},
    },
    permission::Permission,
    runtime::{
        lifecycle::RuntimeNoticeV1,
        taira_read_scope::{
            KEYED_PREDECESSOR, SCOPED_SUCCESSOR, TAIRA_READ_SCOPE_VERSION_V1,
            TairaReadScopeCertificateV1, TairaReadScopePlanV1,
        },
    },
};
use iroha_executor_data_model::permission::{
    governance::CanProposeRuntimeChangeSet, parameter::CanSetParameters,
    query::CanReadAllLedgerData,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_test_network::DisposableGenesisDkgOutput;
use sha2::{Digest as _, Sha256};
use tokio::runtime::Runtime;

use iroha_core::smartcontracts::isi::sorafs_provider_admission::test_fixture::key;
#[path = "parliament/deployment.rs"]
mod deployment;
#[path = "../kagemusha_network_setup/provisioning.rs"]
mod provisioning;
use deployment::verify_production_refusal;
#[path = "parliament/bootstrap.rs"]
mod bootstrap;
#[path = "parliament/controls.rs"]
mod controls;
#[path = "parliament/decision.rs"]
mod decision;
#[cfg(feature = "privacy-release-evidence")]
#[path = "parliament/kaigi.rs"]
mod kaigi;
#[path = "parliament/policy.rs"]
mod policy;
#[path = "parliament/recovery.rs"]
mod recovery;
#[path = "parliament/settlement.rs"]
mod settlement;
#[path = "parliament/stock.rs"]
mod stock;
#[path = "parliament/upgrades.rs"]
mod upgrades;
#[path = "parliament/witness.rs"]
mod witness;

const FEE_FLOAT: u32 = 10_000;
const CITIZENS: usize = 16;

/// Only the scoped-read campaign needs the separate permission. The upgrade
/// campaign uses the original ledger reader and the current candidate's
/// authenticated keyed State. Neither predecessor authorizes the other.
#[derive(Clone, Copy)]
enum CampaignCut {
    CandidateKeyed,
    CertifiedScoped,
}

pub(super) struct Fixture {
    predecessor: iroha_data_model::runtime::definition::SelectionId,
    pub(super) network: Network,
    pub(super) runtime: Runtime,
    pub(super) citizens: PathBuf,
    pub(super) proposer: AccountId,
    pub(super) release: PathBuf,
    pub(super) daemon: PathBuf,
    pub(super) source_manifest: PathBuf,
    pub(super) finality:
        std::cell::RefCell<Option<iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier>>,
    // The provider owners keep the four genuine DKG credentials alive on restarts.
    _dkg: DisposableGenesisDkgOutput,
}

/// Finish shutdown on the fixture runtime before a synchronous campaign exits.
/// Network's detached fallback can lose the race with the test process exiting.
struct CampaignShutdown<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> CampaignShutdown<F> {
    fn hand_off(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for CampaignShutdown<F> {
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop();
        }
    }
}

#[test]
fn campaign_shutdown_waits_on_error_and_hands_off_once() {
    let stopped = std::cell::Cell::new(0);
    let stop = || stopped.set(stopped.get() + 1);
    let run = |start: Result<()>, campaign: Result<()>| -> Result<()> {
        let startup = CampaignShutdown(Some(stop));
        start?;
        startup.hand_off();
        let shutdown = CampaignShutdown(Some(stop));
        campaign?;
        drop(shutdown);
        Ok(())
    };
    assert_eq!(
        run(Err(eyre!("startup")), Ok(())).unwrap_err().to_string(),
        "startup"
    );
    assert_eq!(stopped.get(), 1);
    assert_eq!(
        run(Ok(()), Err(eyre!("campaign"))).unwrap_err().to_string(),
        "campaign"
    );
    assert_eq!(stopped.get(), 2);
    run(Ok(()), Ok(())).unwrap();
    assert_eq!(stopped.get(), 3);
}

fn requested_epoch() -> Result<u64> {
    match std::env::var("TAIRA_PARLIAMENT_CAMPAIGN_PROFILE").as_deref() {
        Ok("t2") | Err(std::env::VarError::NotPresent) => Ok(8),
        Ok("t3") => Ok(3600),
        _ => Err(eyre!("TAIRA_PARLIAMENT_CAMPAIGN_PROFILE must be t2 or t3")),
    }
}

fn builder<const N: usize>(
    citizens: &[KeyPair; N],
    genesis: &KeyPair,
    escrow: &AccountId,
    epoch: u64,
) -> Result<NetworkBuilder> {
    let npos = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(epoch).ok_or_else(|| eyre!("empty epoch"))?,
        slashing_delay_blocks: epoch,
        evidence_horizon_blocks: epoch
            .checked_mul(2)
            .ok_or_else(|| eyre!("epoch overflow"))?,
        ..Default::default()
    };
    npos.validate().map_err(|error| eyre!(error))?;
    let xor = npos.xor_asset_definition_id.clone();
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = ALICE_ID.clone();
    fees.base_fee = "1".parse()?;
    fees.per_byte_fee = "0".parse()?;
    fees.per_instruction_fee = "0".parse()?;
    fees.per_gas_unit_fee = "0".parse()?;
    let escrow_id = escrow.to_string();
    let xor_id = xor.to_string();
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_npos_consensus()
        .with_npos_genesis_bootstrap(1_000u64.into())
        .with_genesis_keypair(genesis.clone())
        .with_auto_populated_trusted_peers()
        .with_block_cadence(Duration::from_secs(1))
        .with_config_layer(move |cfg| {
            cfg.write(["gov", "citizenship_asset_id"], xor_id.clone())
                .write(["gov", "citizenship_escrow_account"], escrow_id.clone())
                .write(["snapshot", "mode"], "read_write")
                .write(["snapshot", "create_every_ms"], 2_000_i64)
                .write(["pipeline", "ivm_execution_max_bytes"], CUTOVER_POOL_BYTES);
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()?,
        )));
    for seed in 1..=5 {
        builder = builder.with_genesis_instruction(Register::account(Account::new(account(seed))));
    }
    // Only the accounts belong to signed genesis. One genesis input per
    // citizen exceeds the FASTPQ input bound, while merging the bonds into
    // one input exceeds the intrinsic delta limit. Each owner bonds after H5.
    for key in citizens {
        builder = builder.with_genesis_instruction(Register::account(Account::new(
            AccountId::new(key.public_key().clone()),
        )));
    }
    Ok(builder.with_genesis_post_bootstrap_isi(vec![
        Register::account(Account::new(escrow.clone())).into(),
        Mint::asset_quantity(
            FEE_FLOAT,
            AssetId::new(xor, AccountId::new(genesis.public_key().clone())),
        )
        .into(),
    ]))
}

/// Complete the original beacon ceremony before the first ordinary funding
/// transfer. Each distinct owner pays for and signs their own registration.
fn seat_electorate<const N: usize>(
    network: &Network,
    runtime: &Runtime,
    directory: &Path,
    genesis: &KeyPair,
    citizens: &[KeyPair; N],
    escrow: &AccountId,
) -> Result<DisposableGenesisDkgOutput> {
    runtime.block_on(network.start_all())?;
    runtime.block_on(network.ensure_blocks(1))?;
    let dkg = provisioning::provision(network, runtime, directory, genesis)?;
    eprintln!("N14_DKG validators=4");
    let admin = network.client();
    let asset = AssetId::new(
        SumeragiNposParameters::default().xor_asset_definition_id,
        ALICE_ID.clone(),
    );
    let bond = iroha_config::parameters::defaults::governance::citizenship_bond_amount();
    // The fixture charges one unit per transaction and no variable fees.
    let amount = bond.try_add(&Quantity::from(FEE_FLOAT + 1))?;
    for key in citizens {
        let owner = AccountId::new(key.public_key().clone());
        applied(
            &admin,
            Transfer::asset_quantity(asset.clone(), amount.clone(), owner.clone()).into(),
        )?;
        let client = network.peers()[0].client_for(&owner, key.private_key().clone());
        applied(
            &client,
            RegisterCitizen {
                owner,
                amount: bond.clone(),
            }
            .into(),
        )?;
    }
    bootstrap::governed::await_height_on_every_peer(network, tip(&admin)?)?;
    verify_seating(network, citizens, escrow)?;
    eprintln!("N14_ELECTORATE bonded={N} validators=4");
    Ok(dkg)
}

fn write_client_config(
    network: &Network,
    discriminant: u16,
    dir: &PrivateDirectory,
    name: &str,
    key: &KeyPair,
) -> Result<()> {
    let config = format!(
        "chain = {:?}\nnetwork_id = {:?}\ntorii_url = {:?}\n[account]\nchain_discriminant = {}\npublic_key = {:?}\nprivate_key = {:?}\n",
        network.chain_id().to_string(),
        network.network_id().to_string(),
        network.peers()[0].torii_url(),
        discriminant,
        key.public_key().to_string(),
        ExposedPrivateKey(key.private_key().clone()).to_string()
    );
    dir.write_atomic(name, config.as_bytes(), PublishMode::CreateNew)?;
    Ok(())
}

fn verify_seating<const N: usize>(
    network: &Network,
    citizens: &[KeyPair; N],
    escrow: &AccountId,
) -> Result<()> {
    use iroha::data_model::query::prelude::FindAssetById;
    let xor = SumeragiNposParameters::default().xor_asset_definition_id;
    let bond = iroha_config::parameters::defaults::governance::citizenship_bond_amount();
    let total = citizens
        .iter()
        .try_fold(Quantity::zero(), |sum, _| sum.try_add(&bond))?;
    let unique: BTreeSet<_> = citizens
        .iter()
        .map(|key| AccountId::new(key.public_key().clone()))
        .collect();
    ensure!(unique.len() == N, "duplicate citizen account");
    for peer in network.validators() {
        let client = peer.client();
        let native = client.client();
        let funds = |owner: AccountId| -> Result<Quantity> {
            Ok(native
                .query_single(FindAssetById::new(AssetId::new(xor.clone(), owner)))?
                .value()
                .clone())
        };
        ensure!(
            funds(escrow.clone())? == total,
            "genesis escrow did not receive every citizen bond"
        );
        for citizen in &unique {
            ensure!(
                funds(citizen.clone())? == Quantity::from(FEE_FLOAT),
                "citizen fee float differs"
            );
        }
        let proposer = AccountId::new(citizens[0].public_key().clone());
        let permissions = native.read_effective_permissions(&proposer)?;
        ensure!(
            !permissions.contains(&Permission::from(CanProposeRuntimeChangeSet)),
            "proposer already has the ordinary grant"
        );
        let permissions = native.read_effective_permissions(&ALICE_ID)?;
        ensure!(
            permissions.contains(&Permission::from(CanSetParameters))
                && permissions.contains(&Permission::from(CanReadAllLedgerData)),
            "parameter signer lacks its parameter or ledger-read permission"
        );
        let config = peer
            .kura_store_dir()
            .parent()
            .ok_or_else(|| eyre!("missing peer directory"))?
            .join("run-1-config.toml");
        let actual = ConfigReader::new()
            .without_env()
            .read_toml_with_extends(&config)
            .map_err(|_| eyre!("cannot read validator config"))?
            .read_and_complete::<iroha_config::parameters::user::Root>()
            .map_err(|_| eyre!("incomplete validator config"))?
            .parse()
            .map_err(|_| eyre!("invalid validator config"))?;
        ensure!(
            actual.nexus.governance.default_module.is_none()
                && actual
                    .nexus
                    .lane_catalog
                    .lanes()
                    .iter()
                    .find(|lane| lane.id == iroha_model_base::topology::LaneId::SINGLE)
                    .is_some_and(|lane| lane.governance.is_none()),
            "universal lane already has a governance module"
        );
    }
    Ok(())
}

fn scoped_step(
    network: &Network,
    release_digest: [u8; 32],
    source_digest: [u8; 32],
) -> Result<Step> {
    let client = network.client();
    let roster = committee(network)?;
    let effective_height = tip(&client)?
        .checked_add(12)
        .ok_or_else(|| eyre!("height overflow"))?;
    let drafted = iroha_core::runtime::taira_read_scope::draft(
        &selection(&network.peers()[0])?,
        network.network_id(),
        effective_height,
        source_digest,
    )
    .map_err(|error| eyre!(error))?;
    let plan = TairaReadScopePlanV1 {
        version: TAIRA_READ_SCOPE_VERSION_V1,
        chain_id: network.chain_id(),
        network_id: network.network_id(),
        operation_id: drafted.id()?.0,
        change_set: drafted.clone(),
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 0,
            approval_cushion_ms: 0,
        },
        committee: roster
            .iter()
            .map(|seat| seat.public_key().clone())
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| eyre!("expected four seats"))?,
        expires_at_unix_ms: unix_ms()?
            .checked_add(3_600_000)
            .ok_or_else(|| eyre!("clock overflow"))?,
        authorization_digest: Sha256::digest(
            b"Isolated four-seat Iroha release-R scoped-read activation fixture only",
        )
        .into(),
        release_digest,
        source_closure_digest: source_digest,
    };
    let bytes = plan.signing_bytes()?;
    let signatures = roster
        .iter()
        .map(|seat| Ok(Signature::new(signer(network, seat)?.private_key(), &bytes)))
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| eyre!("expected four signatures"))?;
    let certificate = TairaReadScopeCertificateV1 { plan, signatures };
    certificate.verify()?;
    Ok(Step {
        change_set: drafted.id()?.to_string(),
        successor: drafted.successor.to_string(),
        drafted,
        effective_height,
        instruction: ScheduleTairaReadScopeV1 { certificate }.into(),
    })
}

/// Independently replay each peer's native finality prefix from its signed genesis. The
/// selection and result at the cut are public evidence. Vote subsets may differ among peers.
fn retain_predecessor(network: &Network, height: u64, cut: CampaignCut) -> Result<()> {
    use iroha_core::sumeragi::certified_chain::CertifiedPrefix;
    use iroha_data_model::block::{SharedSignedBlock, decode_framed_signed_block};
    let genesis = network.genesis().0;
    let scope = iroha_genesis::signed_genesis_consensus_metadata(&genesis)?
        .sumeragi_context
        .root_scope;
    let mut agreed = None;
    for peer in network.validators() {
        let client = peer.client();
        let budget = iroha_core::state::AllocationBudget::new(256 << 20);
        let mut prefix = None;
        for h in 1..=height {
            let proof = client
                .client()
                .get_sumeragi_finality_proof(NonZeroU64::new(h).unwrap(), scope)?;
            proof.decode_checked(scope.into())?;
            let block =
                SharedSignedBlock::try_new(decode_framed_signed_block(&proof.block_wire)?, &budget)
                    .map_err(|(_, error)| error)?;
            if h == 1 {
                prefix = Some(CertifiedPrefix::new(
                    &network.chain_id(),
                    network.network_id(),
                    block,
                )?);
            } else {
                let step = prefix
                    .as_mut()
                    .ok_or_else(|| eyre!("missing signed genesis"))?
                    .push(block)?
                    .into_parts()
                    .0;
                if h == height {
                    let committed = step.committed();
                    let decision = (
                        committed.block_hash().to_string(),
                        hex::encode(committed.result().0),
                        hex::encode(committed.commitment().execution.world_state_root.payload()),
                    );
                    if let Some(previous) = &agreed {
                        ensure!(
                            previous == &decision,
                            "certified block, result or State root diverged"
                        );
                    }
                    agreed = Some(decision);
                }
            }
        }
    }
    let (header, result, root) = agreed.ok_or_else(|| eyre!("no certified predecessor"))?;
    let evidence = norito::json!({
        "chain": (network.chain_id().to_string()), "network": (network.network_id().to_string()), "height": height,
        "header": header, "result_hex": result, "state_root_hex": root,
        "selection": (selection_id(&network.peers()[0])?), "ordered_seats": (committee(network)?.iter().map(|s| s.public_key().to_string()).collect::<Vec<_>>()),
    });
    fs::write(
        network.env_dir().join(match cut {
            CampaignCut::CandidateKeyed => "keyed-predecessor.json",
            CampaignCut::CertifiedScoped => "scoped-predecessor.json",
        }),
        json::to_vec(&evidence)?,
    )?;
    Ok(())
}

fn advance_from_genesis(
    network: &Network,
    daemon: &Path,
    manifest: &Path,
    cut: CampaignCut,
) -> Result<iroha_data_model::runtime::definition::SelectionId> {
    let client = network.client();
    let all: Vec<_> = network.peers().iter().collect();
    applied(
        &client,
        Register::asset_definition(AssetDefinition::numeric(
            asset_definition()?,
            "Ironwood campaign".to_owned(),
            AssetBalancePolicy::Global,
            Some(DomainId::try_new("wonderland", "universal")?),
        ))
        .into(),
    )?;
    apply_repair(network, &client)?;
    eprintln!("N14_REPAIRED selection={}", selection_id(&all[0])?);
    let activation = schedule_activation(network, &client)?;
    ensure!(
        activation.successor == TIME_IRONWOOD_SELECTION,
        "unexpected Time and Ironwood successor"
    );
    attest_everywhere(network, &activation.change_set)?;
    reach(&client, activation.effective_height)?;
    wait_until(
        "Time and Ironwood on all four seats",
        Duration::from_secs(180),
        || {
            Ok(all
                .iter()
                .all(|peer| selection_id(peer).is_ok_and(|id| id == TIME_IRONWOOD_SELECTION)))
        },
    )?;
    same_certified_block(network, activation.effective_height)?;
    eprintln!("N14_TIME_IRONWOOD selection={TIME_IRONWOOD_SELECTION}");
    let mut effective = activation.effective_height;
    for (name, expected) in [
        ("kernel-adoption", "kernel_adoption"),
        ("profile-cutover", "profile_cutover"),
    ] {
        let predecessor = selection_id(&all[0])?;
        let step = certify(network, &client, name, expected)?;
        schedule(network, &client, &step, &predecessor)?;
        attest_everywhere(network, &step.change_set)?;
        reach(&client, step.effective_height)?;
        activated_everywhere(&all, &step)?;
        same_certified_block(network, step.effective_height)?;
        effective = step.effective_height;
        eprintln!(
            "N14_KEYED step={name} height={effective} selection={}",
            step.successor
        );
    }
    let predecessor = match cut {
        CampaignCut::CandidateKeyed => {
            let id = selection(&all[0])?.id()?;
            // Mirrors runtime::catalog::tests::CANDIDATE_KEYED. The read-scope
            // certificate is pinned to another pair and cannot be used here.
            ensure!(
                id.to_string()
                    == "1dc0a1e04d9b646901874a4ccbd8135ffccba9e83f0c1fa6e2678d3fe6701a23"
                    && id != KEYED_PREDECESSOR
                    && id != SCOPED_SUCCESSOR,
                "unexpected candidate keyed selection"
            );
            id
        }
        CampaignCut::CertifiedScoped => {
            let step = scoped_step(
                network,
                deployment::digest(daemon)?,
                deployment::digest(manifest)?,
            )?;
            ensure!(
                step.drafted.predecessor == KEYED_PREDECESSOR
                    && step.drafted.successor == SCOPED_SUCCESSOR,
                "scoped draft uses unexpected selection"
            );
            applied(&client, step.instruction.clone())?;
            attest_everywhere(network, &step.change_set)?;
            reach(&client, step.effective_height)?;
            activated_everywhere(&all, &step)?;
            same_certified_block(network, step.effective_height)?;
            effective = step.effective_height;
            SCOPED_SUCCESSOR
        }
    };
    for peer in all {
        ensure!(
            selection(peer)?.commitment_profile == profile_id()
                && selection(peer)?.id()? == predecessor,
            "wrong keyed State predecessor"
        );
        let listed: Vec<String> = json::from_value(upgrades(peer)?["committee"].clone())?;
        ensure!(
            listed
                == committee(network)?
                    .iter()
                    .map(|seat| seat.public_key().to_string())
                    .collect::<Vec<_>>(),
            "keyed cut serves a different ordered roster"
        );
    }
    // An unmodified daemon cannot replay a local identity certificate from genesis. Let every
    // peer persist a keyed snapshot, then leave one certified ordinary block above the snapshots.
    wait_until(
        "keyed snapshot on all four seats",
        Duration::from_secs(300),
        || {
            for peer in network.peers() {
                if !snapshot_heights(peer)?
                    .iter()
                    .any(|height| *height >= effective)
                {
                    tick(&client)?;
                    return Ok(false);
                }
            }
            Ok(true)
        },
    )?;
    let height = tip(&client)?
        .checked_add(1)
        .ok_or_else(|| eyre!("height overflow"))?;
    reach(&client, height)?;
    wait_until(
        "last stable keyed block on every peer",
        Duration::from_secs(120),
        || {
            Ok(network
                .peers()
                .iter()
                .all(|peer| tip(&peer.client()).is_ok_and(|h| h == height)))
        },
    )?;
    retain_predecessor(network, height, cut)?;
    Ok(predecessor)
}

fn dkg_genesis_owner() -> Result<KeyPair> {
    // The native provisioning ceremony authenticates a single Ed25519 genesis owner.
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .wrap_err("generating the disposable DKG genesis owner")
}

pub(super) fn predecessor() -> Result<Fixture> {
    predecessor_with_citizens::<CITIZENS>(requested_epoch()?)
}

/// The independent narrow-majority control provisions a larger disjoint Confirmation pool.
pub(super) fn predecessor_with_citizens<const N: usize>(epoch: u64) -> Result<Fixture> {
    campaign::<N>(epoch, CampaignCut::CertifiedScoped)
}

fn campaign<const N: usize>(epoch: u64, cut: CampaignCut) -> Result<Fixture> {
    campaign_with::<N>(epoch, cut, |builder, _| Ok(builder))
}

/// Like [`campaign`], with more signed genesis instructions. `extend` gets the genesis owner.
fn campaign_with<const N: usize>(
    epoch: u64,
    cut: CampaignCut,
    extend: impl FnOnce(NetworkBuilder, &KeyPair) -> Result<NetworkBuilder>,
) -> Result<Fixture> {
    ensure!(
        matches!((N, epoch), (16, 8 | 3600) | (32, 8)),
        "unexpected campaign citizen or epoch profile"
    );
    // Fail before costly local builds if sandboxed loopback is unavailable.
    drop(
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .wrap_err("four-validator campaign requires real loopback TCP")?,
    );
    // Resolve the ceremony workers and signing CLI before starting peers. Concurrent implicit
    // Cargo builds inside the four participants do not belong to this fixed build lane.
    for variable in [
        "TEST_NETWORK_BIN_IROHA",
        "TEST_NETWORK_BIN_IROHAD_TAIRA",
        "TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER",
    ] {
        let path = std::env::var_os(variable)
            .ok_or_else(|| eyre!("set {variable} to the matching prebuilt executable"))?;
        ensure!(
            Path::new(&path).is_absolute() && Path::new(&path).is_file(),
            "invalid {variable}"
        );
    }
    let _descriptors = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    iroha_test_network::init_instruction_registry();
    let citizens: [KeyPair; N] = std::array::from_fn(|_| KeyPair::random());
    let escrow = AccountId::new(KeyPair::random().public_key().clone());
    let genesis = dkg_genesis_owner()?;
    let builder = extend(builder(&citizens, &genesis, &escrow, epoch)?, &genesis)?;
    let (network, runtime) = builder.build_blocking();
    let original = network.native_genesis_provisioning_bundle()?;
    let private = PrivateDirectory::open_or_create(network.env_dir().join("parliament-private"))?;
    let configs = PrivateDirectory::open_or_create(private.path().join("citizens"))?;
    for (index, key) in citizens.iter().enumerate() {
        write_client_config(
            &network,
            original.chain_discriminant,
            &configs,
            &format!("citizen-{:02}.client.toml", index + 1),
            key,
        )?;
    }
    write_client_config(
        &network,
        original.chain_discriminant,
        &private,
        "carrier.client.toml",
        &iroha_test_samples::ALICE_KEYPAIR,
    )?;
    eprintln!("N14_GENESIS citizens={N} validators=4");
    let (release, daemon, source_manifest) = deployment::build(&network)?;
    eprintln!("N14_DAEMONS ordinary_and_fixture=true");
    let startup = CampaignShutdown(Some(|| {
        runtime.block_on(network.shutdown());
    }));
    let dkg = seat_electorate(
        &network,
        &runtime,
        private.path(),
        &genesis,
        &citizens,
        &escrow,
    )?;
    let predecessor = advance_from_genesis(&network, &daemon, &source_manifest, cut)?;
    startup.hand_off();
    Ok(Fixture {
        predecessor,
        network,
        runtime,
        citizens: configs.path().to_owned(),
        proposer: AccountId::new(citizens[0].public_key().clone()),
        release,
        daemon,
        source_manifest,
        finality: Default::default(),
        _dkg: dkg,
    })
}

#[test]
fn signed_genesis_fits_the_input_limit_for_both_electorates() -> Result<()> {
    fn check<const N: usize>() -> Result<()> {
        let citizens = std::array::from_fn::<_, N, _>(|_| KeyPair::random());
        let escrow = AccountId::new(KeyPair::random().public_key().clone());
        let (network, _runtime) =
            builder(&citizens, &dkg_genesis_owner()?, &escrow, 8)?.build_blocking();
        // Signing enforces the FASTPQ input bound before a daemon starts.
        network.native_genesis_provisioning_bundle()?;
        ensure!(network.validators().len() == 4, "wrong campaign committee");
        Ok(())
    }
    iroha_test_network::init_instruction_registry();
    check::<CITIZENS>()?;
    check::<32>()
}

#[test]
#[ignore = "four real local validators and native DKG workers"]
fn four_validators_verify_the_bonded_electorate_before_bootstrap() -> Result<()> {
    let _descriptors = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    iroha_test_network::init_instruction_registry();
    let citizens: [KeyPair; CITIZENS] = std::array::from_fn(|_| KeyPair::random());
    let escrow = AccountId::new(KeyPair::random().public_key().clone());
    let genesis = dkg_genesis_owner()?;
    let (network, runtime) = builder(&citizens, &genesis, &escrow, 8)?.build_blocking();
    let private = PrivateDirectory::open_or_create(network.env_dir().join("parliament-private"))?;
    let _dkg = seat_electorate(
        &network,
        &runtime,
        private.path(),
        &genesis,
        &citizens,
        &escrow,
    )?;
    runtime.block_on(network.shutdown());
    Ok(())
}

#[test]
fn generated_genesis_owner_is_accepted_by_native_dkg() -> Result<()> {
    let owner = dkg_genesis_owner()?;
    let identity = provisioning::require_genesis_owner(owner.public_key(), &owner)?;
    assert_eq!(identity, AccountId::new(owner.public_key().clone()));
    Ok(())
}

#[test]
#[ignore = "requires real loopback and campaign daemons"]
fn four_seats_certify_the_scoped_predecessor_with_sixteen_bonded_citizens() -> Result<()> {
    let fixture = predecessor()?;
    fixture.runtime.block_on(fixture.network.shutdown());
    Ok(())
}
