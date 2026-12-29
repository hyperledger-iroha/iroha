#[cfg(unix)]
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::{
    env, fs,
    io::BufWriter,
    path::{Path, PathBuf},
};

use iroha_config::{
    base::toml::TomlSource, kura::FsyncMode, logger::Directives, parameters::actual,
};
use iroha_data_model::{
    block::{consensus_v2::PROTOCOL_VERSION, decode_framed_signed_block},
    isi::{GrantBox, MintBox, RevokeBox, SetParameter, TransferBox},
    parameter::{
        Parameter,
        system::{Parameters, SumeragiConsensusMode, SumeragiNposParameters, consensus_metadata},
    },
    transaction::Executable,
};
use iroha_executor_data_model::permission::account::CanDelegateAccountAliasResolution;
use norito::{json, literal};

use super::*;

fn localnet_options(
    profile: (BuildLine, Option<SoraProfile>, Option<LocalnetPerfProfile>),
    peers: NonZeroU16,
    seed: Option<String>,
    hosts: (String, String),
    ports: (u16, u16),
    out_dir: PathBuf,
    extras: (u16, Vec<AssetSpec>, Option<u64>, SumeragiConsensusMode),
) -> LocalnetOptions {
    let (build_line, sora_profile, perf_profile) = profile;
    let (bind_host, public_host) = hosts;
    let (base_api_port, base_p2p_port) = ports;
    let (extra_accounts, assets, block_cadence_ms, consensus_mode) = extras;
    LocalnetOptions {
        build_line,
        sora_profile,
        perf_profile,
        peers,
        seed,
        bind_host,
        public_host,
        base_api_port,
        base_p2p_port,
        out_dir,
        extra_accounts,
        assets,
        block_cadence_ms,
        consensus_mode,
    }
}

fn default_localnet_options(
    peers: NonZeroU16,
    seed: Option<String>,
    hosts: (String, String),
    ports: (u16, u16),
    out_dir: PathBuf,
    extra_accounts: u16,
) -> LocalnetOptions {
    localnet_options(
        (BuildLine::Iroha3, None, None),
        peers,
        seed,
        hosts,
        ports,
        out_dir,
        (
            extra_accounts,
            Vec::new(),
            None,
            SumeragiConsensusMode::Npos,
        ),
    )
}

#[test]
fn localnet_uses_a_durable_fsync_policy() {
    assert_eq!(
        LOCALNET_KURA_FSYNC_MODE.parse::<FsyncMode>().unwrap(),
        FsyncMode::Batched
    );
    assert!("off".parse::<FsyncMode>().is_err());
}

#[cfg(unix)]
#[test]
fn owner_only_localnet_writer_sets_mode_before_write_and_refuses_overwrite() {
    let temp = tempfile::tempdir().expect("make private writer temp dir");
    let path = temp.path().join("peer0.toml");

    write_owner_only_localnet_file(&path, b"private_key = 'secret'\n")
        .expect("write owner-only config");
    let mode = fs::metadata(&path)
        .expect("owner-only config metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    let error = write_owner_only_localnet_file(&path, b"private_key = 'replacement'\n")
        .expect_err("owner-only writer must not overwrite an existing config");
    assert!(error.to_string().contains("create owner-only file"));
    assert_eq!(
        fs::read_to_string(path).expect("read preserved owner-only config"),
        "private_key = 'secret'\n"
    );
}

#[test]
fn genesis_key_files_are_canonical_consistent_and_non_overwriting() {
    let temp = tempfile::tempdir().expect("make genesis key temp dir");
    let public_path = temp.path().join(GENESIS_PUBLIC_KEY_FILE);
    let private_path = temp.path().join(GENESIS_PRIVATE_KEY_FILE);
    let (public_key, private_key) =
        KeyPair::try_from_seed(vec![41_u8; 32], iroha_crypto::Algorithm::Ed25519)
            .expect("derive fixture genesis key")
            .into_parts();
    let private_key = ExposedPrivateKey(private_key);

    write_genesis_key_files(
        &public_path,
        &private_path,
        &public_key,
        &private_key,
        false,
    )
    .expect("write genesis key files");

    let public_record = fs::read_to_string(&public_path).expect("read public key file");
    assert_eq!(public_record, format!("{public_key}\n"));
    let private_record = fs::read_to_string(&private_path).expect("read private key file");
    assert_eq!(
        private_record,
        format!(
            "{}\n",
            private_key
                .try_to_multihash_string()
                .expect("canonical private key")
        )
    );
    let reconstructed = KeyPair::from_private_key(private_key.0.clone())
        .expect("derive public key from private file");
    assert_eq!(reconstructed.public_key(), &public_key);

    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&private_path)
            .expect("private key metadata")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    assert!(
        write_genesis_key_files(
            &public_path,
            &private_path,
            &public_key,
            &private_key,
            false,
        )
        .is_err(),
        "existing genesis key custody must never be overwritten"
    );
}

#[test]
fn raw_npos_genesis_receives_the_chain_bound_localnet_epoch_seed() {
    let chain_id = ChainId::from("pk3");
    let genesis = generate_raw_genesis(
        REAL_GENESIS_ACCOUNT_KEYPAIR.public_key(),
        SumeragiConsensusMode::Npos,
        chain_id.as_str(),
    )
    .expect("generate NPoS localnet genesis");
    let parameters = genesis
        .effective_parameters()
        .expect("generated NPoS genesis parameters");
    let npos = parameters
        .custom()
        .get(&SumeragiNposParameters::parameter_id())
        .and_then(SumeragiNposParameters::from_custom_parameter)
        .expect("generated NPoS parameters");
    assert_eq!(npos.epoch_seed(), localnet_npos_epoch_seed(&chain_id));
    assert_ne!(npos.epoch_seed(), [0; 32]);
}

fn localnet_genesis_for_opts(opts: &LocalnetOptions) -> RawGenesisTransaction {
    localnet_genesis_for_opts_and_client(opts, &localnet_client_account_id())
}

fn localnet_genesis_for_opts_and_client(
    opts: &LocalnetOptions,
    client_account_id: &AccountId,
) -> RawGenesisTransaction {
    let default_client_account_id = localnet_client_account_id();
    let uses_default_client = client_account_id == &default_client_account_id;
    let seed_bytes = opts.seed.as_ref().map(String::as_bytes);
    let peers = build_peers(
        opts.peers.get(),
        seed_bytes,
        opts.base_api_port,
        opts.base_p2p_port,
    )
    .expect("test localnet peer key generation should succeed");
    let npos_bootstrap = localnet_uses_npos(opts.consensus_mode);
    let perf_spec = opts.perf_profile.map(LocalnetPerfProfile::spec);
    let block_cadence_override = opts
        .block_cadence_ms
        .or_else(|| perf_spec.map(|spec| spec.block_cadence_ms));
    let block_cadence_ms = Some(block_cadence_override.unwrap_or(LOCALNET_PIPELINE_TIME_MS));
    let block_max_transactions = perf_spec.map_or(LOCALNET_BLOCK_MAX_TRANSACTIONS, |spec| {
        spec.block_max_transactions
    });
    let requested_stake_amount = perf_spec.map(|spec| spec.stake_amount);
    let (genesis_public_key, _) = generate_genesis_key_pair(seed_bytes, GENESIS_SEED)
        .expect("test localnet genesis key generation should succeed");
    let genesis_account_id = AccountId::new(genesis_public_key.clone());
    let assets = if uses_default_client {
        effective_localnet_assets(&opts.assets)
    } else {
        effective_localnet_assets_for_client(&opts.assets, client_account_id)
    };
    let mut genesis =
        generate_raw_genesis(&genesis_public_key, opts.consensus_mode, DEFAULT_CHAIN_ID)
            .expect("generate raw genesis");
    if opts.extra_accounts > 0 || !assets.is_empty() {
        genesis = extend_genesis(
            genesis,
            &genesis_account_id,
            seed_bytes,
            opts.extra_accounts,
            &assets,
        )
        .expect("extend genesis");
    }
    genesis = apply_parameter_overrides(
        genesis,
        block_cadence_ms,
        block_max_transactions,
        opts.consensus_mode,
    );
    genesis = if uses_default_client {
        append_localnet_contract_permissions(genesis, &genesis_account_id)
    } else {
        append_localnet_contract_permissions_for_client(
            genesis,
            &genesis_account_id,
            client_account_id,
        )
    };
    genesis = append_peer_pop(genesis, &peers);
    if npos_bootstrap {
        let gas_account_id = localnet_gas_account_id(&genesis_public_key)
            .expect("test localnet gas account derivation should succeed");
        let stake_amount = localnet_npos_stake_amount(
            &genesis
                .effective_parameters()
                .expect("generated localnet genesis has one structured parameter block"),
            requested_stake_amount,
        );
        genesis = if uses_default_client {
            append_localnet_npos_bootstrap(
                genesis,
                &peers,
                &gas_account_id,
                &stake_amount,
                opts.sora_profile,
                &genesis_account_id,
            )
        } else {
            append_localnet_npos_bootstrap_for_client(
                genesis,
                &peers,
                &gas_account_id,
                &stake_amount,
                opts.sora_profile,
                &genesis_account_id,
                client_account_id,
            )
        }
        .expect("append localnet NPoS bootstrap");
        genesis = append_private_dataspace_genesis_bootstrap_for_client(
            genesis,
            opts.sora_profile,
            &genesis_account_id,
            client_account_id,
        )
        .expect("append private-dataspace genesis bootstrap");
    }
    apply_localnet_crypto_overrides(genesis, npos_bootstrap)
}

#[test]
#[allow(clippy::too_many_lines)]
fn private_profiles_seed_exact_sns_owners_and_least_privilege_permissions() {
    struct Case {
        profile: SoraProfile,
        alias: &'static str,
        dataspace_id: u64,
        domains: &'static [&'static str],
    }

    for case in [
        Case {
            profile: SoraProfile::PrivateSbp,
            alias: "sbp",
            dataspace_id: LOCALNET_PAYNET_ALIAS_DATASPACE_ID,
            domains: SBP_BOOTSTRAP_DOMAINS,
        },
        Case {
            profile: SoraProfile::PrivateCbuae,
            alias: "cbuae",
            dataspace_id: LOCALNET_CBUAE_ALIAS_DATASPACE_ID,
            domains: &[],
        },
    ] {
        let seed = format!("private-profile-sns-bootstrap-{}", case.alias);
        let opts = localnet_options(
            (BuildLine::Iroha3, Some(case.profile), None),
            NonZeroU16::new(4).expect("non-zero"),
            Some(seed.clone()),
            (
                DEFAULT_PUBLIC_HOST.to_owned(),
                DEFAULT_PUBLIC_HOST.to_owned(),
            ),
            (29_080, 33_337),
            PathBuf::from("unused"),
            (0, Vec::new(), None, SumeragiConsensusMode::Npos),
        );
        let (genesis_public_key, _) =
            generate_genesis_key_pair(Some(seed.as_bytes()), GENESIS_SEED)
                .expect("derive test genesis account");
        let genesis_account_id = AccountId::new(genesis_public_key);
        let client_identity = localnet_client_identity(Some(seed.as_bytes()), true)
            .expect("derive fresh private-profile client");
        let client_account_id = client_identity.account_id;
        let payment_amount: Quantity = LOCALNET_PRIVATE_SNS_LEASE_PAYMENT
            .parse()
            .expect("parse expected SNS lease payment");

        let manifest = localnet_genesis_for_opts_and_client(&opts, &client_account_id);
        let expected_normalized = manifest
            .clone()
            .normalize()
            .expect("normalize in-memory private-profile genesis");
        let manifest_json =
            json::to_json(&manifest).expect("serialize private-profile genesis manifest");
        let manifest: RawGenesisTransaction =
            json::from_str(&manifest_json).expect("deserialize private-profile genesis manifest");
        let normalized = manifest
            .clone()
            .normalize()
            .expect("normalize private-profile genesis");
        let expected_boundary_lengths = expected_normalized
            .transactions
            .iter()
            .map(Vec::len)
            .collect::<Vec<_>>();
        let persisted_boundary_lengths = normalized
            .transactions
            .iter()
            .map(Vec::len)
            .collect::<Vec<_>>();
        assert_eq!(
            persisted_boundary_lengths, expected_boundary_lengths,
            "persisted private genesis JSON must preserve every routing boundary"
        );
        assert!(
            normalized.transactions.len() <= 16,
            "persisted private genesis must remain within the protocol transaction limit"
        );
        let alias_setup_batches = normalized
            .transactions
            .iter()
            .enumerate()
            .filter(|(_, instructions)| {
                instructions
                    .iter()
                    .any(|instruction| instruction.as_any().downcast_ref::<EnsureAlias>().is_some())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            alias_setup_batches.len(),
            1,
            "private profile must emit exactly one declarative alias bootstrap transaction"
        );
        let (alias_setup_batch_index, alias_setup_batch) = alias_setup_batches[0];
        let private_dataspace = DataSpaceId::new(case.dataspace_id);
        let mut expected_intents = vec![AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
            dataspace: ResolvedDataSpaceV1::new(
                case.alias.parse().expect("private dataspace alias"),
                private_dataspace,
            ),
            owner: client_account_id.clone(),
        })];
        expected_intents.extend(case.domains.iter().map(|domain| {
            AliasIntentV1::Domain(AliasDomainIntentV1 {
                domain: ResolvedDomainV1::new(
                    DomainId::parse_fully_qualified(domain)
                        .expect("static private-profile domain must parse"),
                    private_dataspace,
                ),
                owner: client_account_id.clone(),
            })
        }));
        let resource_count = expected_intents.len();
        assert_eq!(
            alias_setup_batch.len(),
            resource_count.saturating_mul(3).saturating_add(2),
            "private bootstrap must contain one account materialization, exact temporary grants, ensures, revokes, and one restricted-read grant"
        );
        let private_registration = alias_setup_batch[0]
            .as_any()
            .downcast_ref::<RegisterBox>()
            .expect("private alias bootstrap must start with account materialization");
        let RegisterBox::Account(private_registration) = private_registration else {
            panic!("private alias bootstrap must start with account registration");
        };
        assert_eq!(private_registration.object().id, client_account_id);
        assert_eq!(private_registration.object().metadata, Metadata::default());
        assert_eq!(private_registration.object().label, None);
        assert_eq!(private_registration.object().uaid, None);
        assert!(private_registration.object().opaque_ids.is_empty());

        let expected_temporary_permissions = expected_intents
            .iter()
            .map(|intent| match intent {
                AliasIntentV1::Dataspace(intent) => Permission::from(CanManageAccountAlias {
                    scope: AccountAliasPermissionScope::Dataspace(intent.dataspace.dataspace_id),
                }),
                AliasIntentV1::Domain(intent) => Permission::from(CanManageAccountAlias {
                    scope: AccountAliasPermissionScope::Domain(
                        intent.domain.canonical_name.clone(),
                    ),
                }),
                AliasIntentV1::AccountAlias(_) => {
                    panic!("private bootstrap unexpectedly contains an account alias")
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            alias_setup_batch[1..resource_count.saturating_add(1)]
                .iter()
                .map(|instruction| {
                    let grant = instruction
                        .as_any()
                        .downcast_ref::<GrantBox>()
                        .expect("temporary authorization must use account grants");
                    let GrantBox::Permission(grant) = grant else {
                        panic!("temporary authorization must grant a permission");
                    };
                    assert_eq!(grant.destination(), &genesis_account_id);
                    grant.object().clone()
                })
                .collect::<Vec<_>>(),
            expected_temporary_permissions,
            "genesis authority must receive only the exact temporary setup scopes"
        );
        let ensure_start = resource_count.saturating_add(1);
        let revoke_start = ensure_start.saturating_add(resource_count);
        let restricted_read_index = revoke_start.saturating_add(resource_count);
        let ensures = alias_setup_batch[ensure_start..revoke_start]
            .iter()
            .map(|instruction| {
                instruction
                    .as_any()
                    .downcast_ref::<EnsureAlias>()
                    .cloned()
                    .expect("declarative setup vector must contain only EnsureAlias")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ensures
                .iter()
                .map(|ensure| ensure.intent.clone())
                .collect::<Vec<_>>(),
            expected_intents,
            "private setup intents must remain ordered dataspace then domains"
        );
        for ensure in &ensures {
            assert_eq!(ensure.acquisition, AliasLeaseAcquisitionV1::new(1, None));
            assert_eq!(
                ensure.quote_guard,
                AliasQuoteGuardV1 {
                    expected_policy_version: LOCALNET_ALIAS_SETUP_POLICY_VERSION,
                    expected_payment_asset: localnet_fee_asset_definition_id(),
                    max_amount: payment_amount.clone(),
                    valid_until_ms: u64::MAX,
                }
            );
        }
        assert_eq!(
            alias_setup_batch[revoke_start..restricted_read_index]
                .iter()
                .map(|instruction| {
                    let revoke = instruction
                        .as_any()
                        .downcast_ref::<RevokeBox>()
                        .expect("temporary setup scopes must be revoked");
                    let RevokeBox::Permission(revoke) = revoke else {
                        panic!("temporary setup cleanup must revoke a permission");
                    };
                    assert_eq!(revoke.destination(), &genesis_account_id);
                    revoke.object().clone()
                })
                .collect::<Vec<_>>(),
            expected_temporary_permissions,
            "temporary setup scopes must be removed in their grant order"
        );
        let restricted_read_grant = alias_setup_batch[restricted_read_index]
            .as_any()
            .downcast_ref::<GrantBox>()
            .expect("private alias bootstrap must end with the restricted-read grant");
        let GrantBox::Permission(restricted_read_grant) = restricted_read_grant else {
            panic!("private alias bootstrap must end with an account permission grant");
        };
        let restricted_read_permission = Permission::from(CanReadRestrictedDataspace {
            dataspace: private_dataspace,
        });
        assert_eq!(restricted_read_grant.destination(), &client_account_id);
        assert_eq!(restricted_read_grant.object(), &restricted_read_permission);

        let expected_universal_permissions = [
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
            }),
            Permission::from(CanResolveAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
            }),
        ];
        let mut expected_private_permissions = vec![
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(private_dataspace),
            }),
            Permission::from(CanDelegateAccountAliasResolution {
                scope: AccountAliasPermissionScope::Dataspace(private_dataspace),
            }),
            Permission::from(CanResolveAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(private_dataspace),
            }),
        ];
        for domain in case.domains {
            let domain = DomainId::parse_fully_qualified(domain)
                .expect("static private-profile domain must parse");
            expected_private_permissions.push(Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain.clone()),
            }));
            expected_private_permissions.push(Permission::from(
                CanDelegateAccountAliasResolution {
                    scope: AccountAliasPermissionScope::Domain(domain.clone()),
                },
            ));
            expected_private_permissions.push(Permission::from(CanResolveAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain),
            }));
        }
        assert_eq!(
            ensures
                .iter()
                .flat_map(|ensure| {
                    iroha_core::alias_setup::exact_alias_permission_bundle(&ensure.intent)
                })
                .collect::<Vec<_>>(),
            expected_private_permissions,
            "EnsureAlias must derive the exact manage/delegate/resolve owner bundle"
        );

        let observed_permissions = manifest
            .instructions()
            .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
            .filter_map(|grant| match grant {
                GrantBox::Permission(grant) if grant.destination() == &client_account_id => {
                    let permission = grant.object();
                    matches!(
                        permission.name(),
                        "CanManageAccountAlias"
                            | "CanResolveAccountAlias"
                            | "CanReadRestrictedDataspace"
                    )
                    .then(|| permission.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let observed_permission_inventory = observed_permissions
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        assert_eq!(
            observed_permission_inventory.len(),
            observed_permissions.len(),
            "direct private-profile permissions must be unique in staged genesis"
        );
        let expected_direct_permissions = vec![
            expected_universal_permissions[0].clone(),
            restricted_read_permission.clone(),
            expected_universal_permissions[1].clone(),
        ];
        assert_eq!(
            observed_permissions, expected_direct_permissions,
            "direct grants must contain the universal ancillary permissions and one private restricted-read capability"
        );

        let observed_restricted_read_grants = manifest
            .instructions()
            .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
            .filter_map(|grant| match grant {
                GrantBox::Permission(grant)
                    if grant.object().name() == "CanReadRestrictedDataspace" =>
                {
                    Some((grant.destination().clone(), grant.object().clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            observed_restricted_read_grants,
            vec![(
                client_account_id.clone(),
                restricted_read_permission.clone(),
            )],
            "fresh private genesis must materialize one exact direct read grant in the private execution world"
        );

        let expected_reader_role_id =
            crate::genesis::private_dataspace_reader_role_id(case.alias, private_dataspace);
        let observed_reader_roles = manifest
            .instructions()
            .filter_map(|instruction| instruction.as_any().downcast_ref::<RegisterBox>())
            .filter_map(|register| match register {
                RegisterBox::Role(register) => Some(register.object()),
                _ => None,
            })
            .filter(|role| role.inner().id == expected_reader_role_id)
            .collect::<Vec<_>>();
        assert_eq!(
            observed_reader_roles.len(),
            1,
            "fresh private genesis must register exactly one deterministic ingress reader role"
        );
        let reader_role = observed_reader_roles[0];
        assert_eq!(reader_role.grant_to(), &client_account_id);
        assert_eq!(
            reader_role
                .inner()
                .permissions()
                .cloned()
                .collect::<Vec<_>>(),
            vec![restricted_read_permission.clone()],
            "the ingress role must hold only the exact restricted-dataspace read capability"
        );

        let universal_permission_batch = normalized
            .transactions
            .get(alias_setup_batch_index.saturating_add(1))
            .expect("alias bootstrap must be followed by its universal ingress transaction");
        assert_eq!(
            universal_permission_batch.len(),
            expected_universal_permissions.len(),
            "the universal ingress transaction must contain one reader role plus the missing deduplicated ancillary grants"
        );
        let RegisterBox::Role(universal_reader_role) = universal_permission_batch[0]
            .as_any()
            .downcast_ref::<RegisterBox>()
            .expect("universal ingress transaction starts with role registration")
        else {
            panic!("universal ingress transaction must start with role registration");
        };
        assert_eq!(
            universal_reader_role.object().inner().id,
            expected_reader_role_id
        );
        assert_eq!(
            universal_reader_role.object().grant_to(),
            &client_account_id
        );
        assert_eq!(
            universal_reader_role
                .object()
                .inner()
                .permissions()
                .cloned()
                .collect::<Vec<_>>(),
            vec![restricted_read_permission]
        );
        assert_eq!(
                universal_permission_batch[1..]
                    .iter()
                    .map(|instruction| {
                        let grant = instruction
                            .as_any()
                            .downcast_ref::<GrantBox>()
                            .expect("universal ingress transaction must contain only grants after its role");
                        let GrantBox::Permission(grant) = grant else {
                            panic!("universal ingress transaction must contain account grants after its role");
                        };
                        assert_eq!(grant.destination(), &client_account_id);
                        grant.object().clone()
                    })
                    .collect::<Vec<_>>(),
                expected_universal_permissions[1..].to_vec(),
                "the existing universal manage grant must remain deduplicated while missing grants preserve order"
            );
        let forbidden_domains = case
            .domains
            .iter()
            .map(|domain| {
                DomainId::parse_fully_qualified(domain)
                    .expect("static private-profile domain must parse")
            })
            .collect::<BTreeSet<_>>();
        assert!(
            !manifest.instructions().any(|instruction| {
                instruction
                    .as_any()
                    .downcast_ref::<RegisterBox>()
                    .is_some_and(|register| match register {
                        RegisterBox::Domain(register) => {
                            forbidden_domains.contains(&register.object().id)
                        }
                        _ => false,
                    })
            }),
            "private-profile app domains must be created only by declarative EnsureAlias execution"
        );
    }
}

#[test]
fn private_profiles_stage_and_sign_role_based_restricted_read_bootstrap() {
    for (profile, alias, base_api_port, base_p2p_port) in [
        (SoraProfile::PrivateSbp, "sbp", 39_080, 43_337),
        (SoraProfile::PrivateCbuae, "cbuae", 49_080, 53_337),
    ] {
        let temp = tempfile::tempdir().expect("create private-profile signing directory");
        let opts = localnet_options(
            (BuildLine::Iroha3, Some(profile), None),
            NonZeroU16::new(4).expect("non-zero"),
            Some(format!("private-profile-staged-sign-{alias}")),
            (
                DEFAULT_PUBLIC_HOST.to_owned(),
                DEFAULT_PUBLIC_HOST.to_owned(),
            ),
            (base_api_port, base_p2p_port),
            temp.path().join(alias),
            (0, Vec::new(), None, SumeragiConsensusMode::Npos),
        );

        generate_localnet(&opts, &mut BufWriter::new(Vec::new()))
            .unwrap_or_else(|error| panic!("stage and sign {alias} private genesis: {error:#}"));
        let signed = fs::read(opts.out_dir.join("genesis.signed.nrt"))
            .expect("read staged and signed private genesis");
        assert!(
            !signed.is_empty(),
            "{alias} staged genesis signer must emit a framed block"
        );
    }
}

fn genesis_json_from_path(path: &Path) -> json::Value {
    let contents = fs::read_to_string(path).expect("read genesis");
    json::from_str(&contents).expect("parse genesis json")
}

fn genesis_parameters(manifest: &json::Value) -> Parameters {
    let transactions = manifest
        .get("transactions")
        .and_then(json::Value::as_array)
        .expect("genesis transactions");
    let params_value = transactions
        .iter()
        .rev()
        .find_map(|tx| tx.get("parameters"))
        .expect("parameters entry");
    json::from_value(params_value.clone()).expect("parse genesis parameters")
}

#[test]
fn generated_configs_parse_with_current_schema() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-config-compat".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (19080, 23337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let source =
        TomlSource::from_file(temp.path().join("peer0.toml")).expect("read generated config");
    actual::Root::from_toml_source(source).expect("generated config must parse");
}

#[test]
fn generated_configs_for_user_localnet_parse() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = LocalnetOptions {
        build_line: BuildLine::Iroha3,
        sora_profile: None,
        perf_profile: None,
        peers: NonZeroU16::new(4).expect("non-zero"),
        seed: Some("Iroha".to_owned()),
        bind_host: DEFAULT_PUBLIC_HOST.to_owned(),
        public_host: DEFAULT_PUBLIC_HOST.to_owned(),
        base_api_port: 29080,
        base_p2p_port: 33337,
        out_dir: temp.path().to_path_buf(),
        extra_accounts: 0,
        assets: vec![AssetSpec {
            id: localnet_sample_asset_literal(),
            name: LOCALNET_SAMPLE_ASSET_NAME.to_owned(),
            alias: None,
            owned_by: ALICE_ID.clone(),
            mint_to: ALICE_ID.clone(),
            quantity: 100,
        }],
        block_cadence_ms: None,
        consensus_mode: SumeragiConsensusMode::Npos,
    };

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let source =
        TomlSource::from_file(temp.path().join("peer0.toml")).expect("read generated config");
    actual::Root::from_toml_source(source).expect("generated config must parse");
}

#[test]
fn requested_localnet_asset_spec_trims_and_uses_client_owner_with_initial_reserve() {
    let asset_id = localnet_sample_asset_literal();
    let spec = requested_localnet_asset_spec(&format!("  {asset_id}  ")).expect("asset spec");
    let client_account_id = localnet_client_account_id();

    assert_eq!(spec.id, asset_id);
    assert_eq!(spec.alias, None);
    assert_eq!(spec.owned_by, client_account_id);
    assert_eq!(spec.mint_to, spec.owned_by);
    assert_eq!(spec.quantity, LOCALNET_REQUESTED_ASSET_INITIAL_QUANTITY);
}

#[test]
fn requested_localnet_asset_spec_rejects_blank_or_invalid_asset_definition_id() {
    assert!(requested_localnet_asset_spec("   ").is_err());
    assert!(requested_localnet_asset_spec("not-valid").is_err());
}

#[test]
fn generated_localnet_registers_requested_asset_definition_for_client_owner() {
    let requested_asset_literal = localnet_sample_asset_literal();
    let opts = LocalnetOptions {
        build_line: BuildLine::Iroha3,
        sora_profile: None,
        perf_profile: None,
        peers: NonZeroU16::new(4).expect("non-zero"),
        seed: Some("requested-asset-bootstrap".to_owned()),
        bind_host: DEFAULT_PUBLIC_HOST.to_owned(),
        public_host: DEFAULT_PUBLIC_HOST.to_owned(),
        base_api_port: 29080,
        base_p2p_port: 33337,
        out_dir: PathBuf::from("unused"),
        extra_accounts: 0,
        assets: vec![requested_localnet_asset_spec(&requested_asset_literal).expect("asset spec")],
        block_cadence_ms: None,
        consensus_mode: SumeragiConsensusMode::Npos,
    };

    let manifest = localnet_genesis_for_opts(&opts);
    let requested_asset_id = AssetDefinitionId::parse_address_literal(&requested_asset_literal)
        .expect("requested asset id");
    let client_account_id = localnet_client_account_id();
    let requested_asset = AssetId::new(requested_asset_id.clone(), client_account_id.clone());

    let has_definition = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<RegisterBox>()
            .is_some_and(|register| {
                matches!(
                    register,
                    RegisterBox::AssetDefinition(register)
                        if register.object().id == requested_asset_id
                )
            })
    });
    assert!(
        has_definition,
        "localnet must register requested asset definitions"
    );

    let has_owner_transfer = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<TransferBox>()
            .is_some_and(|transfer| match transfer {
                TransferBox::AssetDefinition(transfer_asset) => {
                    transfer_asset.object() == &requested_asset_id
                        && transfer_asset.destination() == &client_account_id
                }
                _ => false,
            })
    });
    assert!(
        has_owner_transfer,
        "requested asset definition ownership must transfer to the generated client signer"
    );

    let has_initial_mint = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<MintBox>()
            .is_some_and(|mint| match mint {
                MintBox::Asset(mint_asset) => mint_asset.destination() == &requested_asset,
                _ => false,
            })
    });
    assert!(
        has_initial_mint,
        "requested asset definitions must mint an initial reserve to the generated client signer"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn generated_generic_localnet_bootstraps_kagemusha_asset_without_offline_opt_in() {
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagemusha-bootstrap".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        PathBuf::from("unused"),
        0,
    );

    let manifest = localnet_genesis_for_opts(&opts);
    let kagemusha_asset_id = AssetDefinitionId::parse_address_literal(LOCALNET_KAGEMUSHA_ASSET_ID)
        .expect("Kagemusha asset id");
    let kagemusha_alias = LOCALNET_KAGEMUSHA_ASSET_ALIAS
        .parse::<AssetDefinitionAlias>()
        .expect("Kagemusha asset alias");
    let client_account_id = localnet_client_account_id();
    let (genesis_public_key, _) =
        generate_genesis_key_pair(opts.seed.as_ref().map(String::as_bytes), GENESIS_SEED)
            .expect("test localnet genesis key generation should succeed");
    let genesis_account_id = AccountId::new(genesis_public_key);
    let expected_explicit_manage_offline_escrow_grants =
        usize::from(client_account_id != *ALICE_ID);
    let expected_mint_destination =
        AssetId::new(kagemusha_asset_id.clone(), client_account_id.clone());
    let offline_enabled_key: iroha_data_model::name::Name =
        iroha_data_model::offline::OFFLINE_ASSET_ENABLED_METADATA_KEY
            .parse()
            .expect("offline asset metadata key");

    let has_definition_without_offline_opt_in = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<RegisterBox>()
            .is_some_and(|register| {
                matches!(
                    register,
                    RegisterBox::AssetDefinition(register)
                        if register.object().id == kagemusha_asset_id
                            && register
                                .object()
                                .metadata
                                .get(&offline_enabled_key)
                                .is_none()
                )
            })
    });
    assert!(
        has_definition_without_offline_opt_in,
        "generic localnet must register the built-in Kagemusha asset without opting it into offline cash"
    );

    let has_alias_binding = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<SetAssetDefinitionAlias>()
            .is_some_and(|set_alias| {
                set_alias.asset_definition_id() == &kagemusha_asset_id
                    && set_alias.alias().as_ref() == Some(&kagemusha_alias)
            })
    });
    assert!(
        has_alias_binding,
        "localnet must bind the built-in Kagemusha asset alias"
    );

    let has_initial_mint = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<MintBox>()
            .is_some_and(|mint| match mint {
                MintBox::Asset(mint_asset) => {
                    mint_asset.destination() == &expected_mint_destination
                }
                _ => false,
            })
    });
    assert!(
        has_initial_mint,
        "localnet must mint the built-in Kagemusha asset to the client signer"
    );

    let has_owner_transfer = manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<TransferBox>()
            .is_some_and(|transfer| match transfer {
                TransferBox::AssetDefinition(transfer_asset) => {
                    transfer_asset.object() == &kagemusha_asset_id
                        && transfer_asset.destination() == &client_account_id
                }
                _ => false,
            })
    });
    assert!(
        has_owner_transfer,
        "localnet must transfer Kagemusha asset ownership to the client signer"
    );

    let mut has_alias_manage = false;
    let mut has_manifest_publish = false;
    let mut manage_offline_escrow_grants = 0usize;
    let mut total_manage_offline_escrow_grants = 0usize;
    let mut genesis_manage_verifying_keys_grants = 0usize;
    let mut client_manage_verifying_keys_grants = 0usize;
    let mut total_manage_verifying_keys_grants = 0usize;
    for instruction in manifest.instructions() {
        let Some(grant) = instruction.as_any().downcast_ref::<GrantBox>() else {
            continue;
        };
        let GrantBox::Permission(grant_permission) = grant else {
            continue;
        };
        let permission_name: &str = grant_permission.object().name();
        if permission_name == "CanManageOfflineEscrow" {
            total_manage_offline_escrow_grants =
                total_manage_offline_escrow_grants.saturating_add(1);
        }
        if permission_name == "CanManageVerifyingKeys" {
            total_manage_verifying_keys_grants =
                total_manage_verifying_keys_grants.saturating_add(1);
        }
        if permission_name == "CanManageVerifyingKeys"
            && grant_permission.destination() == &genesis_account_id
        {
            genesis_manage_verifying_keys_grants =
                genesis_manage_verifying_keys_grants.saturating_add(1);
        }
        if grant_permission.destination() != &client_account_id {
            continue;
        }
        match permission_name {
            "CanManageAccountAlias" => has_alias_manage = true,
            "CanManageOfflineEscrow" => {
                manage_offline_escrow_grants = manage_offline_escrow_grants.saturating_add(1);
            }
            "CanManageVerifyingKeys" => {
                client_manage_verifying_keys_grants =
                    client_manage_verifying_keys_grants.saturating_add(1);
            }
            "CanPublishSpaceDirectoryManifest" => has_manifest_publish = true,
            _ => {}
        }
    }
    assert!(
        has_alias_manage,
        "localnet client signer must be able to manage account aliases for onboarding"
    );
    assert!(
        has_manifest_publish,
        "localnet client signer must be able to publish onboarding manifests"
    );
    assert_eq!(
        manage_offline_escrow_grants, expected_explicit_manage_offline_escrow_grants,
        "localnet must only emit an explicit CanManageOfflineEscrow grant when the client signer is not Alice"
    );
    assert_eq!(
        total_manage_offline_escrow_grants, expected_explicit_manage_offline_escrow_grants,
        "localnet genesis must not emit duplicate explicit CanManageOfflineEscrow grants"
    );
    assert_eq!(
        genesis_manage_verifying_keys_grants, 1,
        "localnet genesis must grant CanManageVerifyingKeys to the genesis signer exactly once"
    );
    assert_eq!(
        client_manage_verifying_keys_grants, 1,
        "localnet genesis must grant CanManageVerifyingKeys to the maintenance client signer exactly once"
    );
    let expected_total_manage_verifying_keys_grants = if client_account_id == genesis_account_id {
        1
    } else {
        2
    };
    assert_eq!(
        total_manage_verifying_keys_grants, expected_total_manage_verifying_keys_grants,
        "localnet genesis must not emit duplicate CanManageVerifyingKeys grants"
    );
}

#[test]
fn permissioned_localnet_genesis_deduplicates_offline_escrow_grant() {
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("permissioned-offline-escrow-dedup".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        PathBuf::from("unused"),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );

    let manifest = localnet_genesis_for_opts(&opts);
    let client_account_id = localnet_client_account_id();
    let expected_explicit_manage_offline_escrow_grants =
        usize::from(client_account_id != *ALICE_ID);
    let offline_escrow_grants = manifest
        .instructions()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
        .filter_map(|grant| match grant {
            GrantBox::Permission(grant_permission) => Some(grant_permission),
            _ => None,
        })
        .filter(|grant_permission| grant_permission.destination() == &client_account_id)
        .filter(|grant_permission| grant_permission.object().name() == "CanManageOfflineEscrow")
        .count();

    assert_eq!(
        offline_escrow_grants, expected_explicit_manage_offline_escrow_grants,
        "permissioned localnet genesis must not duplicate the offline escrow manager grant and must skip the redundant Alice bootstrap grant"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn generated_generic_localnet_does_not_opt_in_offline_cash() {
    let temp = tempfile::tempdir().expect("make temp dir");
    #[cfg(unix)]
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))
        .expect("make localnet output directory owner-held");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagemusha-config".to_owned()),
        (
            DEFAULT_PUBLIC_HOST.to_owned(),
            DEFAULT_PUBLIC_HOST.to_owned(),
        ),
        (29080, 33337),
        temp.path().canonicalize().expect("canonical temp dir"),
        0,
    );

    let mut command_output = BufWriter::new(Vec::new());
    generate_localnet_with_line(&opts, &mut command_output, true)
        .expect("generate fresh-custody localnet files");
    let command_output = String::from_utf8(
        command_output
            .into_inner()
            .expect("flush localnet command output"),
    )
    .expect("localnet command output is UTF-8");

    let peer_config_text =
        fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config");
    let peer_cfg: toml::Value = toml::from_str(&peer_config_text).expect("parse peer config");

    let operator =
        localnet_ephemeral_identity(opts.seed.as_deref().map(str::as_bytes), b"operator-root")
            .expect("derive generated operator");
    let onboarding_identity =
        localnet_ephemeral_identity(opts.seed.as_deref().map(str::as_bytes), b"onboarding-root")
            .expect("derive generated onboarding signer");
    let onboarding_account_id = onboarding_identity.account_literal(None);
    let onboarding = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .and_then(|torii| torii.get("account_onboarding"))
        .and_then(toml::Value::as_table)
        .expect("torii.account_onboarding table");
    assert_eq!(
        onboarding.get("authority").and_then(toml::Value::as_str),
        Some(onboarding_account_id.as_str())
    );
    assert_ne!(onboarding_identity.account_id, operator.account_id);
    assert!(onboarding.get("enabled").is_none());
    assert!(onboarding.get("private_key").is_none());
    let signer_path = onboarding
        .get("private_key_file")
        .and_then(toml::Value::as_str)
        .map(PathBuf::from)
        .expect("runtime-only signer key path");
    assert_eq!(
        signer_path,
        temp.path()
            .canonicalize()
            .expect("canonical temp dir")
            .join(LOCALNET_RUNTIME_DIRECTORY)
            .join(LOCALNET_ONBOARDING_SIGNER_KEY_FILE)
    );
    let credentials = onboarding
        .get("credentials")
        .and_then(toml::Value::as_array)
        .expect("onboarding credentials");
    assert_eq!(credentials.len(), 1);
    let credential = credentials[0].as_table().expect("credential table");
    assert_eq!(
        credential.get("id").and_then(toml::Value::as_str),
        Some(LOCALNET_ONBOARDING_CREDENTIAL_ID)
    );
    let scope = credential
        .get("scope")
        .and_then(toml::Value::as_table)
        .expect("credential scope");
    assert_eq!(
        scope.get("domain").and_then(toml::Value::as_str),
        Some(CLIENT_ACCOUNT_DOMAIN)
    );
    let raw_token = fs::read_to_string(
        temp.path()
            .join(LOCALNET_RUNTIME_DIRECTORY)
            .join(LOCALNET_ONBOARDING_TOKEN_FILE),
    )
    .expect("read runtime-only onboarding token");
    assert_eq!(
        raw_token,
        raw_token.trim_end(),
        "the runtime token file must contain only the exact header credential"
    );
    assert!(!peer_config_text.contains(&raw_token));
    assert!(!peer_config_text.contains(operator.private_key.as_str()));
    assert!(!peer_config_text.contains(onboarding_identity.private_key.as_str()));
    assert!(!command_output.contains(&raw_token));
    assert!(!command_output.contains(operator.private_key.as_str()));
    assert!(!command_output.contains(onboarding_identity.private_key.as_str()));
    for peer_index in 0..opts.peers.get() {
        let config = fs::read_to_string(temp.path().join(format!("peer{peer_index}.toml")))
            .expect("read validator config for output redaction check");
        let config: toml::Value = toml::from_str(&config).expect("parse validator config");
        let private_key = config
            .get("private_key")
            .and_then(toml::Value::as_str)
            .expect("validator private key");
        assert!(!command_output.contains(private_key));
    }
    assert!(command_output.contains("onboarding_signer_key:"));
    assert!(command_output.contains("onboarding_token_file:"));
    assert!(command_output.contains("alias_setup_intent:"));
    let expected_digest = format!("blake3:{}", blake3::hash(raw_token.as_bytes()).to_hex());
    assert_eq!(
        credential.get("token_hash").and_then(toml::Value::as_str),
        Some(expected_digest.as_str())
    );
    let configured_program = onboarding
        .get("fee_sponsor_program_id")
        .and_then(toml::Value::as_str)
        .expect("exact onboarding fee sponsor program");
    let configured_program = configured_program
        .parse::<FeeSponsorProgramId>()
        .expect("canonical onboarding fee sponsor program id");
    let (genesis_public_key, _) =
        generate_genesis_key_pair(opts.seed.as_deref().map(str::as_bytes), GENESIS_SEED)
            .expect("derive expected genesis sponsor");
    assert_eq!(
        configured_program,
        localnet_fee_sponsor_program_id(&AccountId::new(genesis_public_key))
    );
    let manifest = RawGenesisTransaction::from_path(temp.path().join("genesis.json"))
        .expect("parse generated genesis");
    let setup_transaction = manifest
        .transactions()
        .last()
        .expect("alias setup transaction");
    let setup_instructions = setup_transaction
        .instructions()
        .iter()
        .map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<EnsureAlias>()
                .cloned()
                .expect("final transaction contains only EnsureAlias instructions")
        })
        .collect::<Vec<_>>();
    assert_eq!(setup_instructions.len(), 3);
    assert!(matches!(
        &setup_instructions[0].intent,
        AliasIntentV1::Dataspace(_)
    ));
    assert!(matches!(
        &setup_instructions[1].intent,
        AliasIntentV1::Domain(_)
    ));
    assert!(matches!(
        &setup_instructions[2].intent,
        AliasIntentV1::AccountAlias(_)
    ));
    let setup_intent_json = fs::read_to_string(temp.path().join(LOCALNET_ALIAS_SETUP_INTENT_FILE))
        .expect("read secret-free setup intent");
    assert!(!setup_intent_json.contains(raw_token.trim_end()));
    assert!(!setup_intent_json.contains(onboarding_identity.private_key.as_str()));
    let setup_request: AliasSetupPlanRequestV1 =
        norito::json::from_str(&setup_intent_json).expect("parse generated setup intent");
    assert_eq!(setup_request.intents, setup_instructions);
    let registrations = BootstrapRegistrations::from_manifest(&manifest);
    assert!(
        registrations
            .accounts
            .contains(&onboarding_identity.account_id),
        "onboarding signer must exist before Torii starts"
    );
    let domain =
        DomainId::parse_fully_qualified(CLIENT_ACCOUNT_DOMAIN).expect("local onboarding domain");
    let expected_onboarding_permissions = BTreeSet::from([
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(domain.clone()),
        }),
        Permission::from(CanRegisterAccount {
            domain: domain.clone(),
        }),
        Permission::from(CanPublishSpaceDirectoryManifestForAccountDomain {
            dataspace: DataSpaceId::UNIVERSAL,
            domain,
        }),
        Permission::from(CanEnrollFeeSponsorProgram {
            program_id: configured_program.clone(),
        }),
    ]);
    let actual_onboarding_permissions = manifest
        .instructions()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
        .filter_map(|grant| match grant {
            GrantBox::Permission(grant) => Some(grant),
            _ => None,
        })
        .filter(|grant| grant.destination() == &onboarding_identity.account_id)
        .map(|grant| grant.object().clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        actual_onboarding_permissions, expected_onboarding_permissions,
        "generated onboarding must use only exact execution capabilities"
    );
    let onboarding_fee_asset = AssetId::new(
        localnet_fee_asset_definition_id(),
        onboarding_identity.account_id.clone(),
    );
    assert!(manifest.instructions().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<MintBox>()
            .is_some_and(|mint| match mint {
                MintBox::Asset(mint) => mint.destination() == &onboarding_fee_asset,
                _ => false,
            })
    }));
    assert!(onboarding.get("fee_sponsor_account").is_none());
    assert!(onboarding.get("fee_sponsor_policy").is_none());
    assert_eq!(
        fs::read_to_string(temp.path().join(".gitignore")).expect("protective ignore file"),
        concat!(
            "# Kagami localnets contain private signing material and runtime tokens.\n",
            "*\n",
            "!.gitignore\n",
        )
    );

    #[cfg(unix)]
    {
        fn assert_private_tree_modes(root: &Path, path: &Path) {
            let metadata = fs::symlink_metadata(path).expect("private tree entry metadata");
            let relative = path.strip_prefix(root).expect("entry below localnet root");
            if metadata.is_dir() {
                assert_eq!(
                    metadata.permissions().mode() & 0o777,
                    0o700,
                    "private directory must be owner-only: {}",
                    relative.display()
                );
                for entry in fs::read_dir(path).expect("read private localnet directory") {
                    let entry = entry.expect("read private localnet entry");
                    assert_private_tree_modes(root, &entry.path());
                }
                return;
            }
            assert!(
                metadata.is_file(),
                "fresh localnet must not contain special entries: {}",
                relative.display()
            );
            assert_eq!(
                metadata.nlink(),
                1,
                "fresh localnet files must be single-link: {}",
                relative.display()
            );
            let expected_mode = if matches!(relative.to_str(), Some("start.sh" | "stop.sh")) {
                0o700
            } else {
                0o600
            };
            assert_eq!(
                metadata.permissions().mode() & 0o777,
                expected_mode,
                "fresh localnet entry has the wrong custody mode: {}",
                relative.display()
            );
        }

        assert_private_tree_modes(temp.path(), temp.path());
    }

    let settlement_offline = peer_cfg
        .get("settlement")
        .and_then(toml::Value::as_table)
        .and_then(|settlement| settlement.get("offline"))
        .and_then(toml::Value::as_table)
        .expect("settlement.offline table");
    let escrow_accounts = settlement_offline
        .get("escrow_accounts")
        .and_then(toml::Value::as_table)
        .expect("settlement.offline.escrow_accounts table");
    assert_eq!(
        settlement_offline
            .get("enabled")
            .and_then(toml::Value::as_bool),
        Some(false),
        "the generic localnet must not require unprovisioned offline-cash services"
    );
    assert_eq!(
        settlement_offline
            .get("escrow_required")
            .and_then(toml::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        escrow_accounts.len(),
        0,
        "generic localnet config must not fabricate an offline-enabled asset binding"
    );
}

#[test]
fn generated_peer_config_includes_required_addr_literals() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-addr-literals".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (21080, 24337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    assert!(
        peer_cfg.get("public_key").is_some(),
        "public_key is required"
    );
    assert!(
        peer_cfg.get("private_key").is_some(),
        "private_key is required"
    );
    assert!(peer_cfg.get("genesis").is_some(), "genesis is required");

    let network = peer_cfg
        .get("network")
        .and_then(toml::Value::as_table)
        .expect("network table");
    let torii = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .expect("torii table");
    let addr_fields = [
        ("network.address", network.get("address")),
        ("network.public_address", network.get("public_address")),
        ("torii.address", torii.get("address")),
    ];
    for (label, value) in addr_fields {
        let literal = value
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("{label} is required"));
        let body = literal::parse("addr", literal).unwrap_or_else(|err| panic!("{label}: {err}"));
        assert!(
            body.contains(':'),
            "expected host:port in {label}, got {body}"
        );
    }
}

#[test]
fn generated_peer_config_allows_bls_signing_for_npos() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-crypto-allow".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (31080, 35337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let allowed = peer_cfg
        .get("crypto")
        .and_then(|crypto| crypto.get("allowed_signing"))
        .and_then(|value| value.as_array())
        .expect("crypto.allowed_signing should be set for NPoS localnet");
    assert!(
        allowed
            .iter()
            .filter_map(|value| value.as_str())
            .any(|value| value.eq_ignore_ascii_case("bls_normal")),
        "allowed_signing must include bls_normal for NPoS localnet"
    );
}

#[test]
fn generated_genesis_allows_bls_signing_for_npos() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-genesis-crypto".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (32080, 36337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let manifest = localnet_genesis_for_opts(&opts);
    let crypto = manifest.crypto();
    assert!(
        crypto
            .allowed_signing
            .iter()
            .any(|algo| matches!(algo, iroha_crypto::Algorithm::BlsNormal)),
        "genesis allowed_signing must include bls_normal for NPoS localnet"
    );
    let bls_curve = iroha_data_model::account::curve::CurveId::try_from_algorithm(
        iroha_crypto::Algorithm::BlsNormal,
    )
    .expect("bls curve id");
    assert!(
        crypto.allowed_curve_ids.contains(&bls_curve.as_u8()),
        "genesis allowed_curve_ids must include bls_normal for NPoS localnet"
    );
}

#[test]
fn generated_peer_configs_include_peer_telemetry_urls() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-peer-telemetry".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (19080, 23337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let urls = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .and_then(|torii| torii.get("peer_telemetry_urls"))
        .and_then(toml::Value::as_array)
        .expect("peer_telemetry_urls array");
    let urls = urls
        .iter()
        .filter_map(toml::Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        vec![
            "http://127.0.0.1:19080/",
            "http://127.0.0.1:19081/",
            "http://127.0.0.1:19082/",
            "http://127.0.0.1:19083/",
        ],
    );

    let allowlist = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .and_then(|torii| torii.get("preauth_allow_cidrs"))
        .and_then(toml::Value::as_array)
        .expect("preauth_allow_cidrs array");
    let allowlist = allowlist
        .iter()
        .filter_map(toml::Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(allowlist, LOCALNET_PREAUTH_ALLOW_CIDRS);

    let allowlist = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .and_then(|torii| torii.get("api_allow_cidrs"))
        .and_then(toml::Value::as_array)
        .expect("api_allow_cidrs array");
    let allowlist = allowlist
        .iter()
        .filter_map(toml::Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(allowlist, LOCALNET_PREAUTH_ALLOW_CIDRS);

    assert_eq!(
        peer_cfg
            .get("torii")
            .and_then(toml::Value::as_table)
            .and_then(|torii| torii.get("max_content_len"))
            .and_then(toml::Value::as_integer),
        Some(
            i64::try_from(LOCALNET_TORII_MAX_CONTENT_LEN)
                .expect("LOCALNET_TORII_MAX_CONTENT_LEN fits i64")
        ),
        "localnet configs should pin the resolved Torii body-cap default explicitly"
    );

    let telemetry_enabled = peer_cfg
        .get("telemetry_enabled")
        .and_then(toml::Value::as_bool)
        .expect("telemetry_enabled boolean");
    assert!(telemetry_enabled);

    let telemetry_profile = peer_cfg
        .get("telemetry_profile")
        .and_then(toml::Value::as_str)
        .expect("telemetry_profile string");
    assert_eq!(telemetry_profile, LOCALNET_TELEMETRY_PROFILE);
}

#[test]
fn generated_sora_profile_peer_config_includes_mcp_writer_profile() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-taira-mcp".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (29080, 33337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let mcp = peer_cfg
        .get("torii")
        .and_then(toml::Value::as_table)
        .and_then(|torii| torii.get("mcp"))
        .and_then(toml::Value::as_table)
        .expect("torii.mcp table");
    assert_eq!(
        peer_cfg
            .get("torii")
            .and_then(toml::Value::as_table)
            .and_then(|torii| torii.get("max_content_len"))
            .and_then(toml::Value::as_integer),
        Some(
            i64::try_from(LOCALNET_TORII_MAX_CONTENT_LEN)
                .expect("LOCALNET_TORII_MAX_CONTENT_LEN fits i64")
        ),
        "Sora-profile localnet should pin the resolved Torii body-cap default explicitly"
    );
    assert_eq!(
        mcp.get("enabled").and_then(toml::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        mcp.get("profile").and_then(toml::Value::as_str),
        Some("writer")
    );
    let network = peer_cfg
        .get("network")
        .and_then(toml::Value::as_table)
        .expect("network table");
    assert_eq!(
        network
            .get("max_frame_bytes_tx_gossip")
            .and_then(toml::Value::as_integer),
        Some(
            i64::try_from(LOCALNET_MAX_FRAME_BYTES_TX_GOSSIP_NEXUS)
                .expect("LOCALNET_MAX_FRAME_BYTES_TX_GOSSIP_NEXUS fits i64")
        ),
        "sora-profile localnet should raise tx gossip frame cap for large public writes"
    );
    assert_eq!(
        mcp.get("expose_operator_routes")
            .and_then(toml::Value::as_bool),
        Some(false)
    );
    let allow_prefixes = mcp
        .get("allow_tool_prefixes")
        .and_then(toml::Value::as_array)
        .expect("allow_tool_prefixes array")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(allow_prefixes, vec!["iroha."]);
}
