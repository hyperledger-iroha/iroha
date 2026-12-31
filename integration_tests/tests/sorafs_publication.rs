//! Real four-validator publication, native replication, retrieval, restart and corruption repair.
//!
//! Signed genesis establishes provider admission. Owner-funded reserve, capacity, publication
//! assertions and repair transitions execute through the production queue. The three providers
//! use explicit software custody and bounded authenticated source transport, without State writes.

use super::{
    permissions::{account_permissions, account_role_ids},
    sorafs_network::{
        bounded_storage, prepare_transaction, submit_instruction, submit_transaction,
    },
    sorafs_publication_authority::{ADMISSION_SECS, PublicationAuthorityFixture},
    sorafs_publication_compliance::PublicationComplianceFixture,
    sorafs_publication_config::{ProviderFixture, set},
    sorafs_publication_http as wire,
};
use eyre::{Result, WrapErr as _, ensure, eyre};
use futures_util::future::try_join_all;
use integration_tests::sandbox;
use iroha::{blocking::Client, crypto::KeyPair};
use iroha_data_model::{
    da::ingest::DaIngestReceipt,
    isi::sorafs::{
        AssertSorafsPublicationV1, DecideSorafsReserveMovement, RegisterCapacityDeclaration,
        RegisterPinManifest, RegisterSorafsReserveAccount, RequestSorafsReserveMovement,
        SetSorafsReservePolicy, SubmitSorafsRepairTask, UpsertProviderCredit,
    },
    prelude::*,
    query::sorafs::prelude::FindSorafsRepairTask,
    sorafs::{
        moderation_ledger::RepairLedgerTerminalKindV1,
        pin_registry::{ManifestDigest, StorageClass},
        pricing::ProviderCreditRecord,
        publication::{PUBLICATION_PROOF_MAX_BYTES_V1, verify_sorafs_publication_v1},
        reserve::{
            RESERVE_AUTHORITY_POLICY_VERSION_V1, ReserveAuthorityPolicyV1, ReserveDuration,
            ReserveMovementKindV1, ReservePolicyV1, ReserveProviderTermsV1, ReserveTier,
        },
    },
    sumeragi_finality::SumeragiFinalityCheckpoint,
    transaction::Executable,
};
use iroha_executor_data_model::permission::sorafs::{
    CanOperateSorafsRepair, CanSetSorafsReservePolicy, CanUpsertSorafsProviderCredit,
};
use iroha_model_base::{domain::DomainId, metadata::Metadata};
use iroha_primitives::numeric::Quantity;
use iroha_test_network::{
    Network, NetworkBuilder, init_instruction_registry, read_on_dedicated_thread,
};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use iroha_version::codec::DecodeVersioned as _;
use sorafs_car::{CarBuildPlan, CarWriter, FileEntry};
use sorafs_manifest::{
    DagCodecId, ManifestBuilder, ManifestV1, PinPolicy,
    capacity::{
        CAPACITY_DECLARATION_VERSION_V1, CapacityDeclarationV1, CapacityMetadataEntry,
        ChunkerCommitmentV1, ReplicationOrderV1,
    },
    provider_advert::StakePointer,
    repair::{
        REPAIR_EVIDENCE_VERSION_V1, REPAIR_REPORT_VERSION_V1, RepairCauseV1, RepairEvidenceV1,
        RepairManualCauseV1, RepairReportV1, RepairTicketId,
    },
};
use std::{
    borrow::Cow,
    fs,
    io::{Read as _, Write as _},
    os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::{Duration, Instant, timeout, timeout_at};

const TICKET: &str = "REP-PUBLICATION-NATIVE-1";

/// Key of the CLI publisher, an ordinary account holding no granted permission.
fn cli_publisher() -> KeyPair {
    KeyPair::from_seed(vec![0x9B; 32], iroha_crypto::Algorithm::Ed25519)
}

/// Asset of the reserve and of the pin fee, defined in this network's genesis.
fn publication_asset() -> Result<AssetDefinitionId> {
    let domain = DomainId::try_new("sorafspublication", "universal")?;
    Ok(AssetDefinitionId::derive_from_components(
        domain,
        "xor".parse()?,
    ))
}

fn cli_publisher_id() -> AccountId {
    AccountId::new(cli_publisher().public_key().clone())
}

pub struct PublishedNetwork {
    pub network: sandbox::SerializedNetwork,
    pub authority: PublicationAuthorityFixture,
    pub providers: Vec<ProviderFixture>,
    pub layers: Vec<toml::Table>,
    pub http: reqwest::Client,
    pub manifest: ManifestV1,
    /// Indices of the providers that hold the published copies, in ascending order. The ledger
    /// chose them; the provider with index `n` runs on peer `n`.
    pub assigned: Vec<usize>,
    pub floor: SumeragiFinalityCheckpoint,
    pub payload: Vec<u8>,
    cli_binary: PathBuf,
    runtime_directory: tempfile::TempDir,
}

pub fn client(network: &Network, peer: usize, key: &KeyPair) -> Client {
    let client = network.peers()[peer].client_for(
        &AccountId::new(key.public_key().clone()),
        key.private_key().clone(),
    );
    integration_tests::sync::rebind_blocking_client(&client, |client| {
        client.transaction_status_timeout = wire::DEADLINE;
        client.torii_request_timeout = Duration::from_secs(10);
        client.transaction_ttl = Some(Duration::from_secs(300));
        client.add_transaction_nonce = true;
    })
}

pub fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

pub fn merge(target: &mut toml::Table, overlay: toml::Table) {
    for (key, value) in overlay {
        match (target.get_mut(&key), value) {
            (Some(toml::Value::Table(existing)), toml::Value::Table(next)) => merge(existing, next),
            (_, value) => {
                target.insert(key, value);
            }
        }
    }
}

/// Fund every provider identity, then install reserve policy, reserve, credit and a
/// `capacity_gib` capacity declaration through ordinary signed transactions.
pub async fn fund_and_declare(
    network: &Network,
    providers: &[ProviderFixture],
    asset: AssetDefinitionId,
    capacity_gib: u64,
) -> Result<u64> {
    let governor = client(network, 0, &ALICE_KEYPAIR);
    // NPoS genesis funds the test-network bootstrap accounts, not caller-registered workers.
    // Fund every separate production custody account through ordinary signed transfers.
    let native_fee_asset =
        iroha_genesis::signed_genesis_root_fee_policy(&network.genesis().0)?.fee_asset_id;
    let mut funding = Vec::new();
    for provider in providers {
        ensure!(
            provider.owner() != provider.completion_signer(),
            "dedicated completion account required"
        );
        for account in [provider.owner(), provider.completion_signer()]
            .into_iter()
            .chain(
                provider
                    .role_keys
                    .iter()
                    .map(|key| AccountId::new(key.public_key().clone())),
            )
        {
            funding.push(Transfer::asset_quantity(
                AssetId::of(native_fee_asset.clone(), ALICE_ID.clone()),
                10_000_u32,
                account,
            ));
        }
    }
    // These exact transfers share Alice's authority. Bound each native batch
    // so setup does not create a separate finality-proof block for every worker.
    for batch in funding.chunks(5) {
        let transaction =
            prepare_transaction(&governor, batch.iter().cloned(), Metadata::default()).await?;
        submit_transaction(&governor, &transaction).await?;
    }
    let policy = ReserveAuthorityPolicyV1 {
        version: RESERVE_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        economics: ReservePolicyV1::default(),
        asset_definition: asset,
        custody_account: BOB_ID.clone(),
        treasury_account: ALICE_ID.clone(),
        operations_authority: ALICE_ID.clone(),
        decision_authority: ALICE_ID.clone(),
        grace_period_days: 7,
        default_after_days: 30,
        max_provider_debt: "1000".parse()?,
        max_pending_movements_per_provider: 4,
        max_open_appeals_per_provider: 2,
    };
    let policy_digest = policy.digest()?;
    submit_instruction(&governor, SetSorafsReservePolicy::new(policy)).await?;
    let mut earliest_capacity_expiry = u64::MAX;
    for (index, provider) in providers.iter().enumerate() {
        let owner = client(network, 0, &provider.owner_key);
        submit_instruction(&owner, provider.completion_authority()).await?;
        submit_instruction(
            &governor,
            RegisterSorafsReserveAccount::new(
                ReserveProviderTermsV1 {
                    provider_id: provider.id,
                    provider_account: provider.owner(),
                    tier: ReserveTier::TierA,
                    storage_class: StorageClass::Hot,
                    duration: ReserveDuration::Monthly,
                    capacity_gib,
                },
                policy_digest,
            ),
        )
        .await?;
        let movement = [0xB0 + u8::try_from(index).expect("fixture provider index fits u8"); 32];
        submit_instruction(
            &owner,
            RequestSorafsReserveMovement::new(
                movement,
                provider.id,
                ReserveMovementKindV1::TopUp,
                "100".parse()?,
                1,
                policy_digest,
            ),
        )
        .await?;
        submit_instruction(
            &governor,
            DecideSorafsReserveMovement::new(
                movement,
                2,
                policy_digest,
                true,
                "owner-funded publication reserve".into(),
            ),
        )
        .await?;
        let instant = now()?;
        submit_instruction(
            &governor,
            UpsertProviderCredit {
                expected_current: None,
                record: ProviderCreditRecord::new(
                    provider.id,
                    Quantity::from(100_u32),
                    Quantity::from(100_u32),
                    Quantity::from(1_u32),
                    Quantity::zero(),
                    instant,
                    instant,
                    Metadata::default(),
                ),
            },
        )
        .await?;
        // Admission must cover the complete ingest window measured from the
        // later pin block, not just one ingest window measured during setup.
        let valid_until = instant.checked_add(2 * u64::from(
            iroha_data_model::sorafs::pin_registry::SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1,
        )).ok_or_else(|| eyre!("publication capacity expiry overflow"))?;
        earliest_capacity_expiry = earliest_capacity_expiry.min(valid_until);
        let declaration = CapacityDeclarationV1 {
            version: CAPACITY_DECLARATION_VERSION_V1,
            provider_id: *provider.id.as_bytes(),
            stake: StakePointer {
                pool_id: [0xC0 + u8::try_from(index).expect("fixture provider index fits u8"); 32],
                stake_amount: "1".parse()?,
            },
            committed_capacity_gib: capacity_gib,
            chunker_commitments: vec![ChunkerCommitmentV1 {
                profile_id: "sorafs.sf1@1.0.0".into(),
                profile_aliases: None,
                committed_gib: capacity_gib,
                capability_refs: Vec::new(),
            }],
            lane_commitments: Vec::new(),
            pricing: None,
            valid_from: instant - 120,
            valid_until,
            metadata: vec![
                CapacityMetadataEntry {
                    key: "sorafs.owner_account_id".into(),
                    value: provider.owner().to_string(),
                },
                CapacityMetadataEntry {
                    key: "sorafs.storage_class".into(),
                    value: "hot".into(),
                },
            ],
        };
        declaration.validate()?;
        submit_instruction(
            &owner,
            RegisterCapacityDeclaration::new(norito::encode_canonical(&declaration)?),
        )
        .await?;
    }
    Ok(earliest_capacity_expiry)
}

pub async fn refresh_adverts(published: &PublishedNetwork) -> Result<()> {
    refresh_network_adverts(
        &published.http,
        &published.network,
        &published.authority,
        &[0, 1, 2],
    )
    .await
}
/// Deliver a fresh advert of every provider to the discovery service of each listed peer.
pub async fn refresh_network_adverts(
    http: &reqwest::Client,
    network: &Network,
    authority: &PublicationAuthorityFixture,
    gateways: &[usize],
) -> Result<()> {
    timeout(wire::DEADLINE, async {
        for provider in 0..3 {
            let advert = authority.advert(provider, network.network_id(), now()?)?;
            for peer in gateways.iter().map(|&gateway| &network.peers()[gateway]) {
                let response = http
                    .post(format!(
                        "{}{}",
                        peer.torii_url().trim_end_matches('/'),
                        iroha_torii_shared::route_catalog::sorafs::PROVIDER_ADVERT.path(),
                    ))
                    .header("Content-Type", "application/x-norito")
                    .body(norito::encode_canonical(&advert)?)
                    .send()
                    .await?;
                let status = response.status();
                if !status.is_success() {
                    let body = wire::bytes(response, 4096).await?;
                    return Err(eyre!(
                        "actual signed provider advert rejected: {status}; {}",
                        String::from_utf8_lossy(&body)
                    ));
                }
            }
        }
        Ok::<_, eyre::Report>(())
    })
    .await?
}

/// Build an actual network and return only after all three production workers finalize completion.
/// A caller may add the genuine Parliament corridor before genesis for subsequent revocation tests.
pub async fn create_and_publish(
    transform: impl FnOnce(NetworkBuilder) -> NetworkBuilder,
) -> Result<PublishedNetwork> {
    create_publication_network(transform, 3, ADMISSION_SECS, |_, _, _| {}).await
}

/// Pack one file for `replicas` hot copies that are kept until `retention_epoch`.
fn package(
    data: Vec<u8>,
    replicas: u16,
    retention_epoch: u64,
) -> Result<(ManifestV1, CarBuildPlan, Vec<u8>)> {
    let (plan, payload) = CarBuildPlan::from_files(vec![FileEntry {
        path: vec!["payload.bin".into()],
        data,
    }])?;
    let car = CarWriter::new(&plan, &payload)?.write_to(std::io::sink())?;
    let manifest = ManifestBuilder::new()
        .root_cid(car.root_cids[0].clone())
        .dag_codec(DagCodecId(car.dag_codec))
        .chunking_from_profile(
            plan.chunk_profile,
            sorafs_manifest::BLAKE3_256_MULTIHASH_CODE,
        )
        .chunk_digest_sha3_256(sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(sorafs_car::compute_por_root(&payload, &plan)?)
        .content_length(plan.content_length)
        .car_digest(*car.car_archive_digest.as_bytes())
        .car_size(car.car_size)
        .pin_policy(PinPolicy {
            min_replicas: replicas,
            retention_epoch,
            storage_class: sorafs_manifest::StorageClass::Hot,
        })
        .build()?;
    Ok((manifest, plan, payload))
}

/// Publish with `replicas` copies on three providers. The ledger selects the providers, whose
/// admissions all end `admission_secs` after genesis assembly begins.
async fn create_publication_network(
    transform: impl FnOnce(NetworkBuilder) -> NetworkBuilder,
    replicas: u16,
    admission_secs: u64,
    configure_peer: impl Fn(usize, &std::path::Path, &mut toml::Table),
) -> Result<PublishedNetwork> {
    init_instruction_registry();
    let cli_binary = std::env::var_os("TEST_NETWORK_BIN_SORAFS_CLI")
        .map(PathBuf::from)
        .ok_or_else(|| eyre!("prebuild the same-source sorafs_cli with its default features and set TEST_NETWORK_BIN_SORAFS_CLI; publication qualification must execute the CLI"))?;
    ensure!(
        cli_binary.is_absolute()
            && cli_binary.is_file()
            && fs::metadata(&cli_binary)?.permissions().mode() & 0o111 != 0,
        "TEST_NETWORK_BIN_SORAFS_CLI must be an existing executable absolute same-source artifact"
    );
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target");
    fs::create_dir_all(&target)?;
    let runtime_directory = tempfile::Builder::new()
        .prefix("sorafs-publication-")
        .tempdir_in(target.canonicalize()?)?;
    let providers = (0..3)
        .map(|index| ProviderFixture::new(runtime_directory.path(), index))
        .collect::<Result<Vec<_>>>()?;
    let compliance = PublicationComplianceFixture::new(runtime_directory.path(), 3)?;
    let domain = DomainId::try_new("sorafspublication", "universal")?;
    let asset = publication_asset()?;
    let fee_asset = asset.to_string();
    let treasury = BOB_ID.to_string();
    let mut builder = bounded_storage(
        NetworkBuilder::new()
            .with_peers(4)
            .with_auto_populated_trusted_peers()
            .with_block_cadence(Duration::from_secs(1))
            .with_npos_consensus(),
    )
    .with_config_layer(move |layer| {
        layer
            // Provider overlays enable the SORA Nexus service profile after build;
            // keep every peer on the same explicitly selected genesis geometry.
            .write(["nexus", "lane_count"], 1_i64)
            .write(["sorafs", "storage", "enabled"], false)
            .write(["gov", "sorafs_pin_fee_asset_id"], fee_asset.clone())
            .write(["gov", "sorafs_pin_fee_treasury_account"], treasury.clone());
    })
    .with_genesis_instruction(Register::domain(Domain::new(domain)))
    .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
        asset.clone(),
        "Publication reserve",
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )))
    .with_genesis_instruction(Grant::account_permission(
        Permission::from(CanSetSorafsReservePolicy),
        ALICE_ID.clone(),
    ))
    .with_genesis_instruction(Grant::account_permission(
        Permission::from(CanUpsertSorafsProviderCredit),
        ALICE_ID.clone(),
    ));
    for provider in &providers {
        for instruction in provider.genesis_accounts() {
            builder = builder.with_genesis_instruction(instruction);
        }
        builder = builder
            .with_genesis_instruction(Mint::asset_quantity(
                1000_u32,
                AssetId::of(asset.clone(), provider.owner()),
            ))
            .with_genesis_instruction(Grant::account_permission(
                Permission::from(CanOperateSorafsRepair {
                    provider_id: provider.id,
                }),
                ALICE_ID.clone(),
            ));
    }
    builder = builder
        .with_genesis_instruction(Mint::asset_quantity(
            1000_u32,
            AssetId::of(asset.clone(), ALICE_ID.clone()),
        ))
        // The CLI publishes from an ordinary account: registered and funded for the pin
        // fee, with no granted permission. Publication must not need ledger-wide reads.
        .with_genesis_instruction(Register::account(Account::new(cli_publisher_id())))
        .with_genesis_instruction(Mint::asset_quantity(
            1000_u32,
            AssetId::of(asset.clone(), cli_publisher_id()),
        ));
    for instruction in PublicationComplianceFixture::genesis_instructions(&ALICE_ID)? {
        builder = builder.with_genesis_instruction(instruction);
    }
    // Waiting for either network permit can outlast the short expiry test's entire lease.
    // Issue admissions during genesis assembly, after both permits and owner registration.
    let ids = providers
        .iter()
        .map(|provider| *provider.id.as_bytes())
        .collect::<Vec<_>>();
    let owners = providers
        .iter()
        .map(ProviderFixture::owner)
        .collect::<Vec<_>>();
    let admission = Arc::new(OnceLock::new());
    let pending = Arc::clone(&admission);
    let builder = transform(builder).with_genesis_post_topology_isi_from(move |_| {
        match pending.get_or_init(|| -> Result<_> {
            let authority =
                PublicationAuthorityFixture::with_admission(&ids, &owners, admission_secs)?;
            let instructions = authority.genesis_instructions()?;
            Ok((authority, instructions))
        }) {
            Ok((_, instructions)) => instructions.clone(),
            // The builder's hook is infallible. Propagate the original error before startup.
            Err(_) => Vec::new(),
        }
    });
    let context = "four_peer_native_publication_and_storage_lifecycle";
    let network = sandbox::build_network_or_skip(builder, context);
    let network = sandbox::enforce_network_start_requirement(network, context)?
        .ok_or_else(|| eyre!("publication qualification requires an actual four-validator network; startup was unavailable"))?;
    let (authority, _) = Arc::into_inner(admission)
        .and_then(OnceLock::into_inner)
        .ok_or_else(|| eyre!("genesis did not finish preparing provider admissions"))??;
    ensure!(
        network.peers().len() == 4,
        "publication requires exactly four validators"
    );
    let origins = providers
        .iter()
        .zip(network.peers())
        .map(|(provider, peer)| (provider.id, peer.torii_url()))
        .collect::<Vec<_>>();
    let mut layers = Vec::new();
    for (index, provider) in providers.iter().enumerate() {
        let mut layer = provider.config(&origins)?;
        merge(&mut layer, compliance.config(index)?);
        layers.push(layer);
    }
    let mut validator_layer = toml::Table::new();
    set(
        &mut validator_layer,
        &["sorafs", "storage", "enabled"],
        false,
    );
    layers.push(validator_layer);
    for (index, layer) in layers.iter_mut().enumerate() {
        configure_peer(index, runtime_directory.path(), layer);
    }
    let genesis = network.genesis();
    let startup = network.peer_startup_timeout();
    timeout(
        startup,
        try_join_all(network.peers().iter().zip(&layers).map(|(peer, layer)| {
            peer.start_checked(
                network
                    .config_layers_for_peer(peer)
                    .chain(std::iter::once(Cow::Borrowed(layer))),
                Some(&genesis),
            )
        })),
    )
    .await
    .wrap_err_with(|| format!("four-validator network startup exceeded {startup:?}"))??;
    network.ensure_blocks(1).await?;
    let http = wire::http()?;
    let checkpoint = wire::genesis_checkpoint(&http, &network).await?;
    for (index, peer) in network.peers().iter().take(3).enumerate() {
        compliance
            .install(
                &http,
                &network.network_id(),
                &peer.torii_url(),
                &ALICE_KEYPAIR,
                index,
            )
            .await?;
    }
    let capacity_expiry =
        fund_and_declare(&network, &providers, asset, ProviderFixture::CAPACITY_GIB).await?;
    refresh_network_adverts(&http, &network, &authority, &[0, 1, 2]).await?;
    let data = (0..128 * 1024)
        .map(|index| {
            u8::try_from((index * 17 + index / 251) % 251).expect("fixture residue is below 251")
        })
        .collect::<Vec<_>>();
    // Keep the content exactly as long as every provider has committed its capacity.
    // The reliability rules refuse a provider whose capacity ends before the pin does.
    let (manifest, plan, payload) = package(data, replicas, capacity_expiry)?;
    let digest = ManifestDigest::from_manifest(&manifest)?;
    let publisher = client(&network, 0, &ALICE_KEYPAIR);
    ensure!(
        now()?.checked_add(u64::from(
            iroha_data_model::sorafs::pin_registry::SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1,
        )).is_some_and(|deadline| deadline < capacity_expiry),
        "provider capacity must remain valid throughout the later pin's ingest window"
    );
    submit_instruction(
        &publisher,
        RegisterPinManifest::new(norito::encode_canonical(&manifest)?, None, None),
    )
    .await?;
    let base = network.peers()[0].torii_url();
    let row = wire::preparation(
        &http,
        &network.network_id(),
        &base,
        &ALICE_KEYPAIR,
        digest,
        false,
    )
    .await?;
    let assigned_height = wire::prove(
        &http,
        &publisher,
        &base,
        &ALICE_KEYPAIR,
        &row,
        &checkpoint,
        false,
    )
    .await?;
    // Compact publication evidence authenticates execution but never replaces the trust root.
    // Advance it separately so later requests bind the assertion's committed block.
    let assigned_floor =
        wire::advance_checkpoint(&http, &network, &checkpoint, assigned_height).await?;
    let placement: ReplicationOrderV1 = wire::decode(&row.order.canonical_order, 256 << 10)?;
    let mut assigned = placement
        .assignments
        .iter()
        .map(|slot| {
            providers
                .iter()
                .position(|provider| *provider.id.as_bytes() == slot.provider_id)
                .ok_or_else(|| eyre!("the ledger selected a provider outside this network"))
        })
        .collect::<Result<Vec<_>>>()?;
    assigned.sort_unstable();
    assigned.dedup();
    ensure!(
        assigned.len() == usize::from(replicas),
        "the ledger must place each copy on its own provider"
    );
    let (first, second) = (assigned[0], assigned[1]);
    let source_request = iroha_data_model::sorafs::publication::SorafsAssignedSourceRequestV1 {
        target_provider: *providers[second].id.as_bytes(),
        source_provider: *providers[first].id.as_bytes(),
        order_id: *row.order.order_id.as_bytes(),
        assignment_revision: row.order.assignment_revision,
        manifest_digest: *digest.as_bytes(),
        chunk_index: None,
        floor_height: assigned_floor.height(),
        floor_block_hash: *assigned_floor.block_hash().as_ref(),
    };
    for (key, request) in [
        (&*ALICE_KEYPAIR, source_request),
        (&providers[second].owner_key, source_request),
        (
            &providers[second].completion_key,
            iroha_data_model::sorafs::publication::SorafsAssignedSourceRequestV1 {
                assignment_revision: source_request.assignment_revision + 1,
                ..source_request
            },
        ),
    ] {
        let response = wire::post(
            &http,
            &network.network_id(),
            &network.peers()[first].torii_url(),
            key,
            "v1/sorafs/provider/source",
            norito::encode_canonical(&request)?,
        )
        .await?;
        ensure!(
            response.status() == reqwest::StatusCode::FORBIDDEN,
            "unowned or stale source request was not refused by native authority: {}",
            response.status()
        );
    }
    // Seed just one provider. The other assigned production workers must obtain authenticated
    // chunk bytes from that provider and submit their own exact native completion transactions.
    wire::stage(
        &http,
        &network.network_id(),
        &network.peers()[first].torii_url(),
        &ALICE_KEYPAIR,
        *providers[first].id.as_bytes(),
        &row,
        (&manifest, &plan, &payload),
    )
    .await?;
    let complete = wire::preparation(
        &http,
        &network.network_id(),
        &base,
        &ALICE_KEYPAIR,
        digest,
        true,
    )
    .await?;
    ensure!(
        complete.order.provider_completions.len() == assigned.len(),
        "every assigned provider must complete independently"
    );
    for completion in &complete.order.provider_completions {
        let provider = providers
            .iter()
            .find(|provider| provider.id == completion.provider_id)
            .ok_or_else(|| eyre!("completion provider must belong to the test network"))?;
        ensure!(
            completion.completed_by == provider.completion_signer(),
            "native completion must retain the dedicated signer"
        );
        ensure!(
            completion.completion_authority.provider_owner == provider.owner(),
            "native completion must retain the independent owner"
        );
        ensure!(
            completion.completion_authority.completion_signer == completion.completed_by,
            "full completion authority must bind the signer"
        );
    }
    let completed_height = wire::prove(
        &http,
        &publisher,
        &base,
        &ALICE_KEYPAIR,
        &complete,
        &assigned_floor,
        true,
    )
    .await?;
    let floor =
        wire::advance_checkpoint(&http, &network, &assigned_floor, completed_height).await?;
    Ok(PublishedNetwork {
        network,
        authority,
        providers,
        layers,
        http,
        manifest,
        assigned,
        floor,
        payload,
        cli_binary,
        runtime_directory,
    })
}

pub fn cid(bytes: &[u8]) -> String {
    let alphabet = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut output = String::from("b");
    let (mut accumulator, mut bits) = (0_u32, 0_u32);
    for byte in bytes {
        accumulator = (accumulator << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            output.push(char::from(
                alphabet[((accumulator >> (bits - 5)) & 31) as usize],
            ));
            bits -= 5;
        }
    }
    if bits != 0 {
        output.push(char::from(
            alphabet[((accumulator << (5 - bits)) & 31) as usize],
        ));
    }
    output
}

pub async fn retrieve(published: &PublishedNetwork, peer: usize) -> Result<reqwest::Response> {
    Ok(published
        .http
        .get(format!(
            "{}/sorafs/cid/{}/payload.bin",
            published.network.peers()[peer]
                .torii_url()
                .trim_end_matches('/'),
            cid(&published.manifest.root_cid)
        ))
        .header("Accept-Encoding", "identity")
        .send()
        .await?)
}

async fn check_payload(published: &PublishedNetwork, peer: usize) -> Result<()> {
    let response = retrieve(published, peer).await?;
    ensure!(
        response.status().is_success(),
        "public CID retrieval from provider {peer} failed: {}",
        response.status()
    );
    ensure!(
        wire::bytes(response, published.payload.len()).await? == published.payload,
        "verified public CID bytes changed"
    );
    Ok(())
}

pub async fn restart(published: &PublishedNetwork, peer: usize) -> Result<()> {
    let prior = stop_provider(published, peer).await?;
    start_stopped_provider(published, peer, prior).await
}

async fn stop_provider(published: &PublishedNetwork, peer: usize) -> Result<usize> {
    let node = &published.network.peers()[peer];
    let prior = published.network.startup_snapshot()[peer]
        .logs
        .stderr_run_id
        .ok_or_else(|| eyre!("provider has no original process run"))?;
    ensure!(node.process_id().await.is_some());
    timeout(wire::DEADLINE, node.shutdown()).await?;
    ensure!(
        !node.is_running() && node.process_id().await.is_none(),
        "provider stayed live across cold restart"
    );
    Ok(prior)
}

async fn start_stopped_provider(
    published: &PublishedNetwork,
    peer: usize,
    prior: usize,
) -> Result<()> {
    let node = &published.network.peers()[peer];
    let startup = published.network.peer_startup_timeout();
    timeout(
        startup,
        node.start_checked(
            published
                .network
                .config_layers_for_peer(node)
                .chain(std::iter::once(Cow::Borrowed(&published.layers[peer]))),
            None,
        ),
    )
    .await
    .wrap_err_with(|| format!("provider {peer} cold startup exceeded {startup:?}"))??;
    let current = published.network.startup_snapshot()[peer]
        .logs
        .stderr_run_id;
    ensure!(
        prior.checked_add(1) == current && node.is_running() && node.process_id().await.is_some(),
        "cold restart did not produce the next live provider process run"
    );
    Ok(())
}

pub async fn qualify_storage_lifecycle(published: &PublishedNetwork) -> Result<()> {
    for peer in 0..3 {
        check_payload(published, peer).await?;
    }
    restart(published, 1).await?;
    check_payload(published, 1).await?;
    let prior = stop_provider(published, 0).await?;
    let digest = ManifestDigest::from_manifest(&published.manifest)?;
    let chunk_dir = published.providers[0]
        .storage_dir
        .join("manifests")
        .join(hex::encode(digest.as_bytes()))
        .join("chunks");
    let mut chunks = fs::read_dir(&chunk_dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    chunks.sort();
    let path = chunks
        .first()
        .ok_or_else(|| eyre!("native producer created no chunk files"))?;
    let chunk_length = fs::metadata(path)?.len();
    ensure!(
        chunk_length > 0 && chunk_length <= u64::from(sorafs_car::CHUNK_STORE_MAX_CHUNK_BYTES),
        "corruption fixture must modify exactly one bounded persisted chunk"
    );
    let mut corrupted = fs::read(path)?;
    ensure!(corrupted.len() as u64 == chunk_length);
    let expected_digest = blake3::hash(&corrupted);
    // Keep unrelated healthy manifests available, but rule out every local copy of the
    // missing content. Completion must exercise the authenticated remote repair source.
    for manifest in fs::read_dir(published.providers[0].storage_dir.join("manifests"))? {
        for candidate in fs::read_dir(manifest?.path().join("chunks"))? {
            let candidate = candidate?.path();
            if candidate == *path || fs::metadata(&candidate)?.len() != chunk_length {
                continue;
            }
            let bytes = fs::read(&candidate)?;
            ensure!(bytes.len() as u64 == chunk_length);
            ensure!(
                blake3::hash(&bytes) != expected_digest,
                "remote repair qualification must not have a valid local source for the corrupted chunk"
            );
        }
    }
    corrupted[0] ^= 0x80;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)?;
    file.write_all(&corrupted)?;
    file.sync_all()?;
    drop(file);
    start_stopped_provider(published, 0, prior).await?;
    let unavailable = retrieve(published, 0).await?;
    ensure!(
        unavailable.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE,
        "corrupt payload must remain unavailable after restart, got {}",
        unavailable.status()
    );
    let unavailable_body = String::from_utf8(wire::bytes(unavailable, 65536).await?)?;
    ensure!(
        unavailable_body.contains("manifest payload is quarantined pending verified repair"),
        "an unrelated restart or finality error cannot establish payload quarantine; response body ({} bytes, at most 4096-byte UTF8 prefix): {:?}",
        unavailable_body.len(),
        &unavailable_body[..unavailable_body.floor_char_boundary(4096)],
    );
    // An unaffected replica remains available before any repair task can be claimed.
    check_payload(published, 1).await?;
    refresh_adverts(published).await?;
    let report = RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: RepairTicketId(TICKET.into()),
        auditor_account: ALICE_ID.to_string(),
        submitted_at_unix: now()?,
        evidence: RepairEvidenceV1 {
            version: REPAIR_EVIDENCE_VERSION_V1,
            manifest_digest: *digest.as_bytes(),
            provider_id: *published.providers[0].id.as_bytes(),
            por_history_id: None,
            cause: RepairCauseV1::Manual(RepairManualCauseV1 {
                reason: "real restart corruption qualification".into(),
            }),
            evidence_json: None,
            notes: None,
        },
        notes: None,
    };
    let operator = client(&published.network, 1, &ALICE_KEYPAIR);
    let canonical_report = norito::encode_canonical(&report)?;
    submit_instruction(
        &operator,
        SubmitSorafsRepairTask::new([0xD7; 32], canonical_report.clone()),
    )
    .await?;
    let completed = timeout_at(Instant::now() + wire::DEADLINE, async {
        loop {
            let reader = client(&published.network, 1, &ALICE_KEYPAIR);
            let snapshot = read_on_dedicated_thread(move || {
                Ok(reader
                    .client()
                    .query_single(FindSorafsRepairTask::new(TICKET.into(), None))?)
            })
            .await?;
            let task = &snapshot.task;
            ensure!(
                task.ticket_id == TICKET
                    && task.canonical_report == canonical_report
                    && task.manifest_digest == *digest.as_bytes()
                    && task.provider_id == *published.providers[0].id.as_bytes()
                    && task.source_identity == [0xD7; 32]
                    && task.submitted_by == *ALICE_ID,
                "repair query substituted the admitted publication task"
            );
            if let Some(terminal) = &task.terminal_outcome {
                let RepairLedgerTerminalKindV1::Completed(completion) = &terminal.kind else {
                    return Err(eyre!(
                        "production repair did not complete: {:?}",
                        terminal.kind
                    ));
                };
                ensure!(
                    completion.evidence_digest != [0; 32]
                        && terminal.lease_generation > 0
                        && terminal.finalized_by
                            == AccountId::new(
                                published.providers[0].role_keys[1].public_key().clone()
                            )
                        && terminal.finalized_at_unix_ms >= task.submitted_at_unix_ms
                        && snapshot.finalized_cursor.height > 0
                        && snapshot.finalized_cursor.block_hash != [0; 32],
                    "completion did not bind the assigned native repair worker and finalized task"
                );
                break Ok::<_, eyre::Report>(snapshot);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await??;
    // Query actual applied State on every validator, not only a local worker's completion.
    timeout_at(Instant::now() + wire::DEADLINE, async {
        for peer in 0..4 {
            loop {
                let reader = client(&published.network, peer, &ALICE_KEYPAIR);
                let snapshot = read_on_dedicated_thread(move || {
                    Ok(reader
                        .client()
                        .query_single(FindSorafsRepairTask::new(TICKET.into(), None))?)
                })
                .await?;
                if snapshot.finalized_cursor.height >= completed.finalized_cursor.height {
                    ensure!(
                        snapshot.task == completed.task,
                        "validator {peer} did not apply the exact terminal native repair task"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok::<_, eyre::Report>(())
    })
    .await??;
    check_payload(published, 0).await?;
    restart(published, 0).await?;
    check_payload(published, 0).await?;
    qualify_cli_deploy(published, None).await?;
    Ok(())
}

// Read only the child-owned stdout/stderr log, before the private runtime
// directory is removed. Never copy the adjacent client config or checkpoint.
fn bounded_cli_failure_log(log: &std::path::Path) -> String {
    let read = || -> std::io::Result<(u64, Vec<u8>)> {
        let file = fs::File::open(log)?;
        let total = file.metadata()?.len();
        let mut bytes = Vec::new();
        file.take(4096).read_to_end(&mut bytes)?;
        Ok((total, bytes))
    };
    match read() {
        Ok((total, bytes)) => format!(
            "CLI log {total} bytes, first {} bytes: {}",
            bytes.len(),
            bytes.escape_ascii()
        ),
        Err(error) => format!("CLI log unavailable: {:?}", error.kind()),
    }
}

#[test]
fn cli_failure_log_is_bounded_escaped_and_survives_runtime_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("cli.log");
    let mut bytes = b"pin registration rejected\n\xff\x1b".to_vec();
    bytes.resize(4096, b'x');
    bytes.extend_from_slice(b"unread trailing content");
    fs::write(&log, &bytes).unwrap();
    let diagnostic = bounded_cli_failure_log(&log);
    assert!(diagnostic.starts_with(&format!(
        "CLI log {} bytes, first 4096 bytes: ",
        bytes.len()
    )));
    assert!(diagnostic.contains(r"pin registration rejected\n\xff\x1b"));
    assert!(!diagnostic.contains("unread trailing content"));
    assert!(!diagnostic.contains('\n'));
    directory.close().unwrap();
    assert!(diagnostic.contains("pin registration rejected"));
    assert_eq!(
        bounded_cli_failure_log(&log),
        "CLI log unavailable: NotFound"
    );
}

fn receipt_artifact(
    directory: &std::path::Path,
    entry: &norito::json::Value,
    name: &str,
    maximum: usize,
) -> Result<Vec<u8>> {
    ensure!(
        entry["file"].as_str() == Some(name),
        "unexpected artifact name"
    );
    let mut bytes = Vec::new();
    fs::File::open(directory.join(name))?
        .take(maximum as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= maximum,
        "oversized or empty publication artifact"
    );
    ensure!(
        entry["blake3_hex"].as_str() == Some(blake3::hash(&bytes).to_hex().as_str()),
        "publication artifact digest mismatch"
    );
    Ok(bytes)
}

fn verify_retained_publication(
    directory: &std::path::Path,
    receipt: &norito::json::Value,
    network: &NetworkId,
    floor: &SumeragiFinalityCheckpoint,
    manifest: &ManifestV1,
) -> Result<ReplicationOrderV1> {
    let order_bytes = receipt_artifact(
        directory,
        &receipt["canonical_order"],
        "publication.order.to",
        256 << 10,
    )?;
    let order: ReplicationOrderV1 = wire::decode(&order_bytes, 256 << 10)?;
    order.validate()?;
    let providers = order
        .assignments
        .iter()
        .map(|a| norito::json::Value::from(hex::encode(a.provider_id)))
        .collect::<Vec<_>>();
    ensure!(
        receipt["provider_ids_hex"].as_array() == Some(&providers)
            && receipt["provider_count"].as_u64() == Some(providers.len() as u64)
            && receipt["order_id_hex"].as_str() == Some(hex::encode(order.order_id).as_str())
            && order.manifest_cid == manifest.root_cid
            && order.manifest_digest == *manifest.digest()?.as_bytes()
            && order.target_replicas == manifest.pin_policy.min_replicas
    );
    for (phase, field, complete) in [
        ("assigned", "assignment_evidence", false),
        ("completed", "completion_evidence", true),
    ] {
        let evidence = &receipt[field];
        let assertion_bytes = receipt_artifact(
            directory,
            &evidence["assertion"],
            &format!("publication.{phase}.assertion.to"),
            1 << 20,
        )?;
        let assertion = SignedTransaction::decode_all_versioned(&assertion_bytes)?;
        let proof_bytes = receipt_artifact(
            directory,
            &evidence["proof"],
            &format!("publication.{phase}.proof.to"),
            PUBLICATION_PROOF_MAX_BYTES_V1,
        )?;
        let proof = wire::decode(&proof_bytes, PUBLICATION_PROOF_MAX_BYTES_V1)?;
        let verified = verify_sorafs_publication_v1(network, floor, &assertion, &proof)?;
        ensure!(
            verified.completed() == complete
                && evidence["height"].as_u64() == Some(verified.height())
        );
        if complete {
            ensure!(receipt["finalized_height"].as_u64() == Some(verified.height()));
        }
        let Executable::Instructions(instructions) = assertion.instructions() else {
            return Err(eyre!("publication assertion omitted native instructions"));
        };
        let instruction = instructions[0]
            .as_any()
            .downcast_ref::<AssertSorafsPublicationV1>()
            .ok_or_else(|| eyre!("publication instruction substituted"))?;
        ensure!(
            assertion.authority() == &cli_publisher_id()
                && instruction.manifest_digest == ManifestDigest::from_manifest(manifest)?
                && instruction.order_id.as_bytes() == &order.order_id
                && instruction.canonical_order_digest == *blake3::hash(&order_bytes).as_bytes()
                && receipt["assignment_revision"].as_u64() == Some(instruction.assignment_revision)
        );
    }
    Ok(order)
}

async fn run_deploy_cli(
    published: &PublishedNetwork,
    input: &[String],
    config_path: &std::path::Path,
    checkpoint: &std::path::Path,
    out_dir: &std::path::Path,
) -> Result<norito::json::Value> {
    fs::create_dir(out_dir)?;
    let receipt = out_dir.join("receipt.json");
    let log = out_dir.join("cli.log");
    let output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&log)?;
    let mut command = tokio::process::Command::new(&published.cli_binary);
    command
        .arg("deploy")
        .args(input)
        .arg(format!("--client-config={}", config_path.display()))
        .arg(format!("--finality-checkpoint={}", checkpoint.display()))
        .arg(format!("--out-dir={}", out_dir.display()))
        .arg(format!("--summary-out={}", receipt.display()))
        .arg(format!(
            "--gateway-base-url={}",
            published.network.peers()[0].torii_url()
        ))
        .arg("--name=native-cli")
        .arg("--no-peer-discovery")
        .stdout(output.try_clone()?)
        .stderr(output)
        .kill_on_drop(true);
    for peer in published.network.peers().iter().take(3) {
        command.arg(format!("--provider-url={}", peer.torii_url()));
    }
    let mut child = command.spawn()?;
    let status = match timeout(Duration::from_secs(620), child.wait()).await {
        Ok(status) => status?,
        Err(error) => {
            // Reap our own test child before its private runtime directory is removed.
            child
                .kill()
                .await
                .wrap_err("terminate and reap timed-out publication CLI")?;
            return Err(error).wrap_err(format!(
                "same-source publication CLI exceeded its deadline; {}",
                bounded_cli_failure_log(&log)
            ));
        }
    };
    ensure!(
        status.success(),
        "same-source sorafs_cli deploy failed ({status}); {}",
        bounded_cli_failure_log(&log)
    );
    ensure!(
        fs::metadata(&receipt)?.len() <= 1024 * 1024,
        "CLI receipt exceeded bound"
    );
    let receipt: norito::json::Value = norito::json::from_slice(&fs::read(receipt)?)?;
    ensure!(
        receipt["success"].as_bool() == Some(true)
            && receipt["publication_verified"].as_bool() == Some(true)
            && receipt["gateway_verification"]["success"].as_bool() == Some(true),
        "CLI failed native finality or asset verification"
    );
    Ok(receipt)
}

/// A stored presentation as `taikai_viewer --recording` lays it out, all in one directory. The
/// real names contain digests. The media bytes are placeholders, because the gateway does not
/// look inside.
const RECORDING: [(&str, &str); 4] = [
    (
        "recording/master.m3u8",
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\ntrack-720p.m3u8\n",
    ),
    (
        "recording/track-720p.m3u8",
        "#EXTM3U\n#EXT-X-MAP:URI=\"init-720p.mp4\"\n#EXTINF:1.6,\nmedia-720p-0.m4s\n#EXT-X-ENDLIST\n",
    ),
    ("recording/init-720p.mp4", "initialization segment"),
    ("recording/media-720p-0.m4s", "first fragment"),
];

/// Follow the playlists of a stored recording like an HLS player that knows one provider.
async fn play_recording(
    published: &PublishedNetwork,
    peer: usize,
    manifest: &ManifestV1,
) -> Result<()> {
    let root = format!(
        "{}/sorafs/cid/{}/",
        published.network.peers()[peer]
            .torii_url()
            .trim_end_matches('/'),
        cid(&manifest.root_cid)
    );
    let mut open = vec!["recording/master.m3u8".to_owned()];
    let mut played = std::collections::BTreeSet::new();
    while let Some(path) = open.pop() {
        let response = published
            .http
            .get(format!("{root}{path}"))
            .header("Accept-Encoding", "identity")
            .send()
            .await?
            .error_for_status()?;
        let playlist = std::path::Path::new(&path)
            .extension()
            .is_some_and(|extension| extension == "m3u8");
        let expected = if playlist {
            "application/vnd.apple.mpegurl"
        } else {
            "video/mp4"
        };
        ensure!(
            response.headers()[reqwest::header::CONTENT_TYPE] == expected,
            "{path} has an unexpected media type"
        );
        let content = response.text().await?;
        ensure!(
            RECORDING.contains(&(path.as_str(), content.as_str())),
            "{path} changed"
        );
        let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        for line in content.lines().filter(|_| playlist) {
            let map = line
                .strip_prefix("#EXT-X-MAP:URI=\"")
                .and_then(|uri| uri.strip_suffix('"'));
            if let Some(uri) = map.or_else(|| (!line.starts_with('#')).then_some(line)) {
                open.push(format!("{directory}/{uri}"));
            }
        }
        played.insert(path);
    }
    ensure!(
        played.len() == RECORDING.len(),
        "the playlists do not name every file"
    );
    Ok(())
}

async fn qualify_cli_deploy(
    published: &PublishedNetwork,
    da: Option<(
        &std::path::Path,
        &SumeragiFinalityCheckpoint,
        &DaIngestReceipt,
    )>,
) -> Result<ManifestV1> {
    let root = published.runtime_directory.path().join("cli");
    fs::create_dir(&root)?;
    let payload = root.join("payload");
    if da.is_none() {
        fs::create_dir(&payload)?;
        fs::write(
            payload.join("hello.txt"),
            b"actual same-source SoraFS CLI publication\n",
        )?;
        for (file, content) in RECORDING {
            let path = payload.join(file);
            fs::create_dir_all(path.parent().ok_or_else(|| eyre!("no directory"))?)?;
            fs::write(path, content)?;
        }
    }
    let publisher = cli_publisher();
    let publisher_id = cli_publisher_id();
    let governor = client(&published.network, 0, &ALICE_KEYPAIR);
    let reader = client(&published.network, 0, &publisher);
    let reader_id = publisher_id.clone();
    let (granted, roles) = read_on_dedicated_thread(move || {
        Ok((
            account_permissions(&reader, &reader_id)?,
            account_role_ids(&reader, &reader_id)?,
        ))
    })
    .await?;
    ensure!(
        granted.is_empty() && roles.is_empty(),
        "the CLI publisher must hold no granted permission or role"
    );
    // Ordinary transaction fees only; the pin fee was minted in genesis.
    let native_fee_asset =
        iroha_genesis::signed_genesis_root_fee_policy(&published.network.genesis().0)?.fee_asset_id;
    submit_instruction(
        &governor,
        Transfer::asset_quantity(
            AssetId::of(native_fee_asset, ALICE_ID.clone()),
            10_000_u32,
            publisher_id,
        ),
    )
    .await?;
    let deploy_client = client(&published.network, 0, &publisher);
    let mut config = toml::Table::new();
    set(
        &mut config,
        &["network_id"],
        published.network.network_id().to_string(),
    );
    set(
        &mut config,
        &["chain"],
        published.network.chain_id().to_string(),
    );
    set(
        &mut config,
        &["torii_url"],
        published.network.peers()[0].torii_url(),
    );
    set(
        &mut config,
        &["account", "public_key"],
        publisher.public_key().to_string(),
    );
    set(
        &mut config,
        &["account", "private_key"],
        iroha_crypto::ExposedPrivateKey(publisher.private_key().clone())
            .try_to_multihash_string()?,
    );
    set(
        &mut config,
        &["account", "chain_discriminant"],
        i64::from(deploy_client.client().account_chain_discriminant()),
    );
    let config_path = root.join("client.toml");
    let mut config_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&config_path)?;
    config_file.write_all(toml::to_string(&config)?.as_bytes())?;
    config_file.sync_all()?;
    let checkpoint = root.join("trusted-finality.to");
    let floor = da.map_or(&published.floor, |(_, floor, _)| floor);
    fs::write(&checkpoint, floor.encode_canonical()?)?;
    // Longer than the two days that a deployment asks for by itself.
    const RETENTION: u64 = 3 * 24 * 60 * 60;
    let input = da.map_or_else(
        || {
            vec![
                format!("--payload={}", payload.display()),
                "--replicas=3".to_owned(),
                format!("--retention-secs={RETENTION}"),
            ]
        },
        |(source, _, _)| vec![format!("--da-source={}", source.display())],
    );
    let out_dir = root.join("output");
    let started = now()?;
    let receipt = run_deploy_cli(published, &input, &config_path, &checkpoint, &out_dir).await?;
    ensure!(
        receipt["provider_ingest"]["finalized_height"]
            .as_u64()
            .is_some_and(|height| height > published.floor.height()),
        "CLI did not authenticate completion after its trusted checkpoint"
    );
    ensure!(fs::metadata(out_dir.join("native-cli.manifest.to"))?.len() <= 4 * 1024 * 1024);
    let manifest: ManifestV1 = wire::decode(
        &fs::read(out_dir.join("native-cli.manifest.to"))?,
        4 * 1024 * 1024,
    )?;
    ensure!(
        receipt["cid_base32"].as_str() == Some(cid(&manifest.root_cid).as_str())
            && receipt["cid_hex"].as_str() == Some(hex::encode(&manifest.root_cid).as_str())
            && receipt["manifest_digest_hex"].as_str()
                == Some(manifest.digest()?.to_hex().as_str()),
        "publication receipt differs from its exact exported package"
    );
    let order = verify_retained_publication(
        &out_dir,
        &receipt["provider_ingest"],
        &published.network.network_id(),
        floor,
        &manifest,
    )?;
    if da.is_none() {
        ensure!(manifest.pin_policy.min_replicas == 3 && order.assignments.len() == 3);
        let kept = started + RETENTION..=now()? + RETENTION;
        ensure!(
            kept.contains(&manifest.pin_policy.retention_epoch),
            "the pin does not carry the requested retention"
        );
        for peer in 0..3 {
            play_recording(published, peer, &manifest)
                .await
                .wrap_err_with(|| format!("play the recording from provider {peer}"))?;
        }
    }
    if let Some((source, inclusion, ingest)) = da {
        let providers: std::collections::BTreeSet<_> = published
            .providers
            .iter()
            .map(|p| *p.id.as_bytes())
            .collect();
        ensure!(
            order
                .assignments
                .iter()
                .map(|a| a.provider_id)
                .collect::<std::collections::BTreeSet<_>>()
                == providers,
            "completion assertion does not cover every fixture provider"
        );

        ensure!(
            receipt["da_storage_ticket"].as_str()
                == source.file_name().and_then(|name| name.to_str())
                && receipt["da_manifest_hash"].as_str()
                    == Some(hex::encode(ingest.manifest_hash.as_bytes()).as_str())
                && receipt["da_block_height"].as_u64() == Some(inclusion.height())
                && receipt["da_block_hash"].as_str()
                    == Some(inclusion.block_hash().to_string().as_str()),
            "native deploy receipt does not name the finalized DA source"
        );
        // A separate invocation has no local transaction record. Require the existing
        // assigned order and fresh finality evidence from the same checkpoint.
        let second_dir = root.join("retry");
        let retry =
            run_deploy_cli(published, &input, &config_path, &checkpoint, &second_dir).await?;
        ensure!(
            receipt["registration"]["submission_mode"].as_str() == Some("pin_register_http")
                && retry["registration"]["submission_mode"].as_str() == Some("existing_pin")
                && retry["registration"]["success"].as_bool() == Some(true)
                && retry["reported_pin_fee"].is_null()
                && retry["artifacts"].get("pin_register_response").is_none()
                && retry["manifest_digest_hex"] == receipt["manifest_digest_hex"]
                && retry["da_storage_ticket"] == receipt["da_storage_ticket"]
                && retry["cid_base32"] == receipt["cid_base32"]
                && !second_dir
                    .join("native-cli.pin-register.response.json")
                    .exists(),
            "another invocation registered the certified package again or selected different data"
        );
        let retry_order = verify_retained_publication(
            &second_dir,
            &retry["provider_ingest"],
            &published.network.network_id(),
            inclusion,
            &manifest,
        )?;
        ensure!(
            retry_order == order,
            "retry changed the assigned replication order"
        );
    }
    let row = wire::preparation(
        &published.http,
        &published.network.network_id(),
        &published.network.peers()[0].torii_url(),
        &publisher,
        ManifestDigest::from_manifest(&manifest)?,
        true,
    )
    .await?;
    wire::prove(
        &published.http,
        &deploy_client,
        &published.network.peers()[0].torii_url(),
        &publisher,
        &row,
        &published.floor,
        true,
    )
    .await?;
    Ok(manifest)
}

#[test]
fn four_peer_publication_replication_retrieval_restart_and_native_repair() -> Result<()> {
    super::sorafs_network::run("sorafs-publication", || async {
        let published = Box::pin(create_and_publish(|builder| builder)).await?;
        qualify_storage_lifecycle(&published)
            .await
            .wrap_err("actual native publication lifecycle")?;
        Ok(())
    })
}

#[test]
fn cid_encoding_uses_canonical_multibase_bits() {
    assert_eq!(cid(&[0, 255]), "bad7q");
}

#[path = "sorafs_publication_da.rs"]
mod da_lifecycle;
#[path = "sorafs_publication_expiry.rs"]
mod expiry;
#[path = "sorafs_publication_replacement.rs"]
mod replacement;
