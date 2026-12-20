//! Execute ordinary Global transfers while charging the separately registered network currency.
use super::*;
use iroha_model_base::domain::DomainId;

#[path = "role_amendment.rs"]
mod role_amendment;

#[path = "direct_scale.rs"]
mod direct_scale;

#[path = "ledger_bounds.rs"]
mod ledger_bounds;

pub(super) const INVALID_TRANSFER: &str = r#"Permission { name: "CanTransferAsset", payload: Json("null") }: Invalid permission payload (Deserialize(ExpectedObjectStart { byte: 0, line: 1, col: 1 }))"#;

#[derive(Copy, Clone, Eq, PartialEq)]
pub(super) enum Mode {
    Transfer,
    Supply,
    Shared,
    ExactGrants,
    DefinitionGrants,
    NoGrants,
    Batch,
    Mixed,
    Permissions,
    Delegation,
    OrderedLedger,
    RotateAssets,
    MultiCurrency,
    IdentityTransfers,
    MintBudget,
    LedgerRoles,
    Amendments,
    EntryLimit,
    BookLimit,
    RoleScale,
    RoleVerify,
    Resources,
    RoleLifecycle,
    SupplyDelegation,
    TransferDelegation,
    DirectScale,
    LedgerBounds,
}
impl Mode {
    pub(super) fn parse(option: Option<&str>) -> Option<Self> {
        match option {
            Some("--separate-assets") => Some(Self::Transfer),
            Some("--supply-assets") => Some(Self::Supply),
            Some("--shared-supply") => Some(Self::Shared),
            Some("--supply-exact-grants") => Some(Self::ExactGrants),
            Some("--supply-definition-grants") => Some(Self::DefinitionGrants),
            Some("--supply-no-grants") => Some(Self::NoGrants),
            Some("--supply-batches") => Some(Self::Batch),
            Some("--ledger-permissions") => Some(Self::Permissions),
            Some("--ledger-delegation") => Some(Self::Delegation),
            Some("--ordered-ledger") => Some(Self::OrderedLedger),
            Some("--supply-delegation") => Some(Self::SupplyDelegation),
            Some("--role-lifecycle") => Some(Self::RoleLifecycle),
            Some("--role-amendments") => Some(Self::Amendments),
            Some("--role-entry-limit") => Some(Self::EntryLimit),
            Some("--resources") => Some(Self::Resources),
            Some("--direct-scale") => Some(Self::DirectScale),
            Some("--ledger-bounds") => Some(Self::LedgerBounds),
            Some("--role-scale") => Some(Self::RoleScale),
            Some("--role-verify") => Some(Self::RoleVerify),
            Some("--role-book-limit") => Some(Self::BookLimit),
            Some("--ledger-roles") => Some(Self::LedgerRoles),
            Some("--mint-budget") => Some(Self::MintBudget),
            Some("--identity-transfers") => Some(Self::IdentityTransfers),
            Some("--multi-currency") => Some(Self::MultiCurrency),
            Some("--rotate-assets") => Some(Self::RotateAssets),
            Some("--transfer-delegation") => Some(Self::TransferDelegation),
            Some("--mixed-assets") => Some(Self::Mixed),
            _ => None,
        }
    }
}

fn funded_account() -> AccountId {
    let key = KeyPair::from_seed(vec![82; 32], Algorithm::Ed25519);
    AccountId::new(key.public_key().clone())
}

fn resource_account() -> AccountId {
    let key = KeyPair::from_seed(vec![81; 32], Algorithm::Ed25519);
    AccountId::new(key.public_key().clone())
}

fn resource_genesis(
    cfg: &mut TestChainConfig,
    business: &AssetDefinitionId,
    accounts: &[AccountId; 2],
) -> Vec<iroha_data_model::permission::Permission> {
    use iroha_data_model::role::Role;
    use iroha_executor_data_model::permission::{
        account::CanUnregisterAccount, asset::CanTransferAsset, domain::CanUnregisterDomain,
    };

    let fees = iroha_config::parameters::actual::Nexus::default()
        .fees
        .fee_asset_id;
    let funded = funded_account();
    cfg.genesis_instructions.extend([
        Mint::asset_quantity(
            1_000_000u32,
            AssetId::new(fees.clone(), accounts[1].clone()),
        )
        .into(),
        Register::account(Account::new(funded.clone())).into(),
        Mint::asset_quantity(23u32, AssetId::new(business.clone(), funded.clone())).into(),
        Mint::asset_quantity(47u32, AssetId::new(fees, funded.clone())).into(),
    ]);
    let domain = CanUnregisterDomain {
        domain: DomainId::parse_fully_qualified("genesis.universal").unwrap(),
    };
    let account = CanUnregisterAccount {
        account: resource_account(),
    };
    let transfer = |holder| CanTransferAsset {
        asset: AssetId::new(business.clone(), holder),
    };
    let cleanup = Role::new("cleanup".parse().unwrap(), accounts[0].clone())
        .add_permission(domain)
        .add_permission(account.clone())
        .add_permission(transfer(resource_account()))
        .add_permission(transfer(accounts[0].clone()));
    let guest = Role::new("guest".parse().unwrap(), accounts[0].clone());
    cfg.genesis_instructions.extend([
        InstructionBox::from(Register::role(cleanup)),
        Register::role(guest).into(),
    ]);
    vec![
        account.into(),
        transfer(resource_account()).into(),
        transfer(accounts[0].clone()).into(),
        CanUnregisterAccount {
            account: accounts[1].clone(),
        }
        .into(),
        CanUnregisterAccount { account: funded }.into(),
    ]
}

pub(super) fn business() -> Result<AssetDefinitionId> {
    currency(5)
}

fn currency(byte: u8) -> Result<AssetDefinitionId> {
    let mut uuid = [byte; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Ok(AssetDefinitionId::from_uuid_bytes(uuid)?)
}

pub(super) fn genesis(
    cfg: &mut TestChainConfig,
    business: &AssetDefinitionId,
    accounts: &[AccountId; 2],
    mode: Mode,
) {
    if mode != Mode::Shared {
        let mut registered = AssetDefinition::numeric(
            business.clone(),
            "secondary",
            AssetBalancePolicy::Global,
            None,
        );
        if mode == Mode::MintBudget {
            registered = registered
                .try_mintable_limited(3)
                .expect("positive registration budget");
        }
        cfg.genesis_instructions
            .push(Register::asset_definition(registered).into());
        cfg.genesis_instructions.push(
            Mint::asset_quantity(1000u32, AssetId::new(business.clone(), accounts[0].clone()))
                .into(),
        );
    }
    if matches!(
        mode,
        Mode::RotateAssets | Mode::MultiCurrency | Mode::Amendments
    ) {
        let third = currency(9).expect("fixed asset UUID");
        cfg.genesis_instructions.push(
            Register::asset_definition(AssetDefinition::numeric(
                third.clone(),
                "third",
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
        );
        cfg.genesis_instructions
            .push(Mint::asset_quantity(250u32, AssetId::new(third, accounts[0].clone())).into());
    }
    if mode == Mode::MintBudget {
        let third = currency(9).expect("fixed asset UUID");
        cfg.genesis_instructions.push(
            Register::asset_definition(
                AssetDefinition::numeric(
                    third.clone(),
                    "one-shot",
                    AssetBalancePolicy::Global,
                    None,
                )
                .mintable_once(),
            )
            .into(),
        );
        cfg.genesis_instructions.push(
            Transfer::asset_definition(
                AccountId::new(cfg.genesis_key.public_key().clone()),
                third,
                accounts[0].clone(),
            )
            .into(),
        );
    }
    if matches!(
        mode,
        Mode::Supply
            | Mode::SupplyDelegation
            | Mode::MintBudget
            | Mode::Shared
            | Mode::Batch
            | Mode::Mixed
            | Mode::Amendments
            | Mode::EntryLimit
            | Mode::RoleScale
            | Mode::RoleVerify
            | Mode::BookLimit
            | Mode::Resources
            | Mode::DirectScale
            | Mode::LedgerBounds
            | Mode::RoleLifecycle
            | Mode::TransferDelegation
            | Mode::MultiCurrency
    ) {
        cfg.genesis_instructions.push(
            Transfer::asset_definition(
                AccountId::new(cfg.genesis_key.public_key().clone()),
                business.clone(),
                accounts[0].clone(),
            )
            .into(),
        );
    }
    use iroha_executor_data_model::permission::asset::{
        CanBurnAsset, CanBurnAssetWithDefinition, CanMintAssetToAccount, CanMintAssetWithDefinition,
    };
    if matches!(
        mode,
        Mode::TransferDelegation
            | Mode::MultiCurrency
            | Mode::IdentityTransfers
            | Mode::Amendments
            | Mode::EntryLimit
            | Mode::RoleScale
            | Mode::RoleVerify
            | Mode::BookLimit
            | Mode::RoleLifecycle
            | Mode::LedgerRoles
            | Mode::SupplyDelegation
    ) {
        let fee = iroha_config::parameters::actual::Nexus::default()
            .fees
            .fee_asset_id;
        cfg.genesis_instructions
            .push(Mint::asset_quantity(10_000u32, AssetId::new(fee, accounts[1].clone())).into());
    }
    if matches!(mode, Mode::Amendments | Mode::EntryLimit | Mode::BookLimit) {
        for name in ["alpha", "bravo", "gamma"] {
            let role =
                iroha_data_model::role::Role::new(name.parse().unwrap(), accounts[0].clone());
            cfg.genesis_instructions.push(Register::role(role).into());
        }
    }
    if mode == Mode::LedgerRoles {
        use iroha_data_model::role::Role;
        use iroha_executor_data_model::permission::{
            account::CanModifyAccountMetadata, asset::CanTransferAsset,
        };
        let issue = Role::new("issuers".parse().unwrap(), accounts[1].clone())
            .add_permission(CanMintAssetWithDefinition {
                asset_definition: business.clone(),
            })
            .add_permission(CanModifyAccountMetadata {
                account: accounts[0].clone(),
            });
        let send = Role::new("operators".parse().unwrap(), accounts[0].clone()).add_permission(
            CanTransferAsset {
                asset: AssetId::new(business.clone(), accounts[0].clone()),
            },
        );
        cfg.genesis_instructions.extend([
            InstructionBox::from(Register::role(issue)),
            Register::role(send).into(),
            Grant::account_role("operators".parse().unwrap(), accounts[1].clone()).into(),
        ]);
    }
    let permissions: Vec<iroha_data_model::permission::Permission> = match mode {
        Mode::Resources => resource_genesis(cfg, business, accounts),
        Mode::DirectScale => {
            let mut granted = resource_genesis(cfg, business, accounts);
            direct_scale::genesis(cfg);
            granted.push(iroha_executor_data_model::permission::executor::CanUpgradeExecutor.into());
            granted
        }
        Mode::LedgerBounds => {
            let mut granted = resource_genesis(cfg, business, accounts);
            ledger_bounds::genesis(cfg, &mut granted);
            granted
        }
        Mode::RoleScale => vec![iroha_executor_data_model::permission::role::CanManageRoles.into()],
        Mode::RoleVerify => role_amendment::verify_genesis(cfg, accounts),
        Mode::Amendments => vec![iroha_executor_data_model::permission::smart_contract::CanGrantSmartContractCodeManagement.into()],
        Mode::RoleLifecycle => {
            use iroha_data_model::role::Role;
            use iroha_executor_data_model::permission::role::CanManageRoles;
            let managers = Role::new("managers".parse().unwrap(), accounts[1].clone())
                .add_permission(CanManageRoles);
            cfg.genesis_instructions
                .push(Register::role(managers).into());
            vec![CanManageRoles.into()]
        }
        Mode::ExactGrants => vec![
            CanMintAssetToAccount {
                asset_definition: business.clone(),
                account: accounts[1].clone(),
            }
            .into(),
            CanBurnAsset {
                asset: AssetId::new(business.clone(), accounts[1].clone()),
            }
            .into(),
        ],
        Mode::DefinitionGrants => vec![
            CanMintAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into(),
            CanBurnAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into(),
        ],
        _ => vec![],
    };
    for grant in permissions {
        cfg.genesis_instructions
            .push(Grant::account_permission(grant, accounts[0].clone()).into());
    }
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    business: &AssetDefinitionId,
    fees: &AssetDefinitionId,
    root: &Path,
    mode: Mode,
) -> Result<()> {
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let publish_asset = |chain: &mut CertifiedTestChain,
                         selected: &AssetDefinitionId,
                         name: &str,
                         signed: Vec<(usize, Vec<InstructionBox>)>,
                         codes: &[u8]|
     -> Result<()> {
        let out = root.join(name);
        fs::create_dir_all(&out)?;
        fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
        capture_assets(
            chain,
            keys,
            selected,
            fees,
            signed.iter().map(|(signer, batch)| (&keys[*signer], batch)),
            codes,
            &out,
            Round::Fresh,
            if matches!(
                mode,
                Mode::RoleScale | Mode::RoleVerify | Mode::DirectScale | Mode::LedgerBounds
            ) {
                2_000_000
            } else if mode == Mode::Resources {
                100_000
            } else {
                10_000
            },
        )
    };
    let publish =
        |chain: &mut CertifiedTestChain,
         name: &str,
         signed: Vec<(usize, Vec<InstructionBox>)>,
         codes: &[u8]| { publish_asset(chain, business, name, signed, codes) };
    if mode == Mode::Resources {
        use iroha_data_model::{domain::Domain, isi::Unregister};
        let domain = |name: &str| -> InstructionBox {
            Register::domain(Domain::new(DomainId::parse_fully_qualified(name).unwrap())).into()
        };
        let drop_domain = |name: &str| -> InstructionBox {
            Unregister::domain(DomainId::parse_fully_qualified(name).unwrap()).into()
        };
        use iroha_model_base::metadata::Metadata;
        use iroha_primitives::json::Json;
        let genesis = "genesis.universal";
        let send = || -> InstructionBox {
            Transfer::asset_quantity(
                AssetId::new(business.clone(), accounts[0].clone()),
                1u32,
                accounts[1].clone(),
            )
            .into()
        };
        let fresh = "fresh.universal";
        let account =
            || -> InstructionBox { Register::account(Account::new(resource_account())).into() };
        let remove = || -> InstructionBox { Unregister::account(resource_account()).into() };
        let mut relay = Metadata::default();
        relay.insert("kaigi_relay_allowlist".parse()?, Json::new(123u32));
        let priced = Register::domain(
            Domain::new(DomainId::parse_fully_qualified(fresh)?).with_metadata(relay),
        );
        let mut details = Metadata::default();
        details.insert("visits".parse()?, Json::new(7u32));
        details.insert("active".parse()?, Json::new(true));
        let with_details =
            Register::account(Account::new(resource_account()).with_metadata(details));
        let mut reserved = Metadata::default();
        reserved.insert(
            iroha_data_model::asset::ASSET_TRANSFER_CONTROL_METADATA_KEY.parse()?,
            Json::new(1u32),
        );
        let forbidden = Register::account(Account::new(resource_account()).with_metadata(reserved));
        assert!(DomainId::parse_fully_qualified("malformed..universal").is_err());
        publish(
            chain,
            "domain-reserved",
            vec![
                (0, vec![send()]),
                (0, vec![domain(fresh)]),
                (0, vec![domain(genesis)]),
                (0, vec![priced.into()]),
            ],
            &[1, 185, 185, 185],
        )?;
        publish(
            chain,
            "domain-permission",
            vec![
                (1, vec![drop_domain(genesis)]),
                (0, vec![drop_domain(fresh)]),
            ],
            &[186, 187],
        )?;
        publish(
            chain,
            "domain-rollback",
            vec![(0, vec![drop_domain(genesis), domain(fresh)])],
            &[185],
        )?;
        publish(
            chain,
            "domain-delete",
            vec![(0, vec![send(), drop_domain(genesis)])],
            &[1],
        )?;
        publish(
            chain,
            "domain-gone",
            vec![(0, vec![drop_domain(genesis)])],
            &[187],
        )?;
        publish(chain, "account-absent", vec![(0, vec![remove()])], &[157])?;
        let member = Grant::account_role("guest".parse().unwrap(), resource_account()).into();
        publish(
            chain,
            "account-create",
            vec![(0, vec![with_details.into(), member])],
            &[1],
        )?;
        publish(
            chain,
            "account-permission",
            vec![
                (1, vec![remove()]),
                (0, vec![account()]),
                (0, vec![forbidden.into()]),
                (0, vec![Unregister::account(accounts[0].clone()).into()]),
                (0, vec![Unregister::account(accounts[1].clone()).into()]),
            ],
            &[186, 131, 132, 188, 189],
        )?;
        publish(
            chain,
            "account-rollback",
            vec![(0, vec![remove(), domain(fresh)])],
            &[185],
        )?;
        publish(
            chain,
            "account-delete",
            vec![(0, vec![send(), remove()])],
            &[1],
        )?;
        publish(
            chain,
            "account-recreate",
            vec![(0, vec![remove()]), (0, vec![account()])],
            &[186, 1],
        )?;
        let retire = || -> InstructionBox { Unregister::account(funded_account()).into() };
        publish(
            chain,
            "funded-rollback",
            vec![(0, vec![retire(), domain(fresh)])],
            &[185],
        )?;
        publish(chain, "funded-delete", vec![(0, vec![retire()])], &[1])?;
        return publish(
            chain,
            "funded-recreate",
            vec![
                (0, vec![retire()]),
                (
                    0,
                    vec![Register::account(Account::new(funded_account())).into()],
                ),
            ],
            &[186, 1],
        );
    }
    if mode == Mode::RoleScale {
        return role_amendment::scale(chain, &accounts, business, publish);
    }
    if mode == Mode::DirectScale {
        return direct_scale::cases(chain, &accounts, business, &funded_account(), root, publish);
    }
    if mode == Mode::LedgerBounds {
        return ledger_bounds::cases(chain, &accounts, business, root, publish);
    }
    if mode == Mode::RoleVerify {
        return role_amendment::verify(chain, &accounts, business, publish);
    }
    if matches!(mode, Mode::Amendments | Mode::EntryLimit | Mode::BookLimit) {
        return role_amendment::cases(chain, &accounts, business, root, mode, publish);
    }
    if mode == Mode::RoleLifecycle {
        use iroha_data_model::{isi::Unregister, permission::Permission, role::Role};
        use iroha_executor_data_model::permission::{
            account::CanModifyAccountMetadata, asset::CanTransferAsset, role::CanManageRoles,
        };
        let empty =
            |name: &str, who: usize| Role::new(name.parse().unwrap(), accounts[who].clone());
        let delete =
            |name: &str| -> InstructionBox { Unregister::role(name.parse().unwrap()).into() };
        let grant = |name: &str, who: usize| -> InstructionBox {
            Grant::account_role(name.parse().unwrap(), accounts[who].clone()).into()
        };
        let metadata = || CanModifyAccountMetadata {
            account: accounts[0].clone(),
        };
        let set = |rank: u32| -> InstructionBox {
            SetKeyValue::account(
                accounts[0].clone(),
                "rank".parse().unwrap(),
                iroha_primitives::json::Json::new(rank),
            )
            .into()
        };
        let asset = AssetId::new(business.clone(), accounts[0].clone());
        let send = |amount: u32| -> InstructionBox {
            Transfer::asset_quantity(asset.clone(), amount, accounts[1].clone()).into()
        };
        // Initial rebuilds the role from typed grants. The caller's epoch is
        // discarded and both representations of the same transfer coalesce.
        let redundant = Permission::new(
            "CanTransferAsset".into(),
            iroha_primitives::json::Json::new(
                norito::json!({"asset": (asset.to_string()), "extra": 7}),
            ),
        );
        let create = |include_typed: bool| -> InstructionBox {
            let mut role = empty("editors", 1)
                .add_permission_with_epoch(metadata(), 77)
                .add_permission(redundant.clone());
            if include_typed {
                role = role.add_permission(CanTransferAsset {
                    asset: asset.clone(),
                });
            }
            Register::role(role).into()
        };
        let blank = || -> InstructionBox { Register::role(empty("empty", 0)).into() };
        publish(
            chain,
            "role-create",
            vec![
                (1, vec![delete("unknown")]),
                (0, vec![create(true)]),
                (1, vec![set(1), send(1), grant("editors", 0)]),
            ],
            &[148, 1, 1],
        )?;
        publish(
            chain,
            "role-create-errors",
            vec![
                (0, vec![create(true)]),
                (1, vec![create(true)]),
                (
                    0,
                    vec![Register::role(empty("MULTISIG_SIGNATORY/test", 0)).into()],
                ),
                (0, vec![delete("missing")]),
            ],
            &[152, 152, 155, 148],
        )?;
        publish(
            chain,
            "role-delete-rollback",
            vec![
                (0, vec![delete("editors"), delete("editors")]),
                (1, vec![set(2), send(1)]),
                (0, vec![blank(), blank()]),
                (0, vec![delete("empty")]),
            ],
            &[148, 1, 152, 148],
        )?;
        publish(
            chain,
            "role-recreate",
            vec![
                (0, vec![delete("editors"), create(false)]),
                (1, vec![set(3), grant("editors", 0)]),
                (0, vec![blank()]),
            ],
            &[1, 1, 1],
        )?;
        publish(
            chain,
            "role-delete",
            vec![
                (1, vec![send(1)]),
                (0, vec![delete("editors")]),
                (1, vec![set(4)]),
                (1, vec![send(2)]),
            ],
            &[1, 1, 133, 142],
        )?;
        let seed = |name: &str| -> InstructionBox {
            Register::role(empty(name, 1).add_permission(metadata())).into()
        };
        publish(
            chain,
            "role-inherited-manager",
            vec![
                (1, vec![seed("seed")]),
                (
                    0,
                    vec![
                        Register::role(empty("escalated", 1).add_permission(CanManageRoles)).into(),
                    ],
                ),
                (1, vec![delete("empty")]),
            ],
            &[156, 158, 1],
        )?;
        publish(
            chain,
            "role-remove-manager",
            vec![
                (1, vec![delete("managers"), blank()]),
                (1, vec![blank(), delete("empty"), delete("managers")]),
                (1, vec![delete("managers")]),
                (1, vec![seed("seed-again")]),
                (1, vec![blank()]),
            ],
            &[153, 1, 154, 156, 153],
        )?;
        let missing = Role::new(
            "orphan".parse()?,
            AccountId::new(
                KeyPair::from_seed(vec![93; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            ),
        );
        publish(
            chain,
            "role-missing-owner",
            vec![
                (0, vec![Register::role(missing).into()]),
                (0, vec![delete("orphan")]),
                (
                    1,
                    vec![Register::role(empty("MULTISIG_SIGNATORY", 1)).into()],
                ),
                (
                    0,
                    vec![
                        Register::role(empty("MULTISIG_SIGNATORY_extra", 0)).into(),
                        delete("MULTISIG_SIGNATORY_extra"),
                    ],
                ),
            ],
            &[157, 148, 155, 1],
        )?;

        use iroha_executor_data_model::permission::asset::{
            CanBurnAsset, CanBurnAssetWithDefinition, CanMintAssetToAccount,
            CanMintAssetWithDefinition, CanTransferAssetWithDefinition,
        };
        // Each denial precedes the management check. The definition owner
        // then registers the whole set and the sole member relinquishes it.
        let seeds: [Permission; 6] = [
            CanTransferAsset {
                asset: asset.clone(),
            }
            .into(),
            CanTransferAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into(),
            CanMintAssetToAccount {
                asset_definition: business.clone(),
                account: accounts[0].clone(),
            }
            .into(),
            CanMintAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into(),
            CanBurnAsset {
                asset: asset.clone(),
            }
            .into(),
            CanBurnAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into(),
        ];
        let mut requests = Vec::new();
        let mut all = empty("treasury", 1);
        for token in seeds {
            let proposed = empty("treasury", 1).add_permission(token.clone());
            requests.push((1, vec![Register::role(proposed).into()]));
            all = all.add_permission(token);
        }
        requests.push((0, vec![Register::role(all).into()]));
        publish(
            chain,
            "role-quantity-seeds",
            requests,
            &[159, 160, 161, 162, 163, 164, 1],
        )?;
        let leave = Revoke::account_role("treasury".parse()?, accounts[1].clone());
        publish(
            chain,
            "role-last-member",
            vec![(1, vec![leave.into()])],
            &[1],
        )?;
        return publish(
            chain,
            "role-delete-unassigned",
            vec![(0, vec![delete("treasury")])],
            &[1],
        );
    }
    if mode == Mode::SupplyDelegation {
        use iroha_data_model::permission::Permission;
        use iroha_executor_data_model::permission::asset::{
            CanBurnAsset, CanBurnAssetWithDefinition, CanMintAssetToAccount,
            CanMintAssetWithDefinition, CanTransferAsset,
        };
        let holding = |i: usize| AssetId::new(business.clone(), accounts[i].clone());
        let mint =
            |i: usize, n: u32| -> InstructionBox { Mint::asset_quantity(n, holding(i)).into() };
        let burn =
            |i: usize, n: u32| -> InstructionBox { Burn::asset_quantity(n, holding(i)).into() };
        let give = |p: Permission, i: usize| -> InstructionBox {
            Grant::account_permission(p, accounts[i].clone()).into()
        };
        let take = |p: Permission, i: usize| -> InstructionBox {
            Revoke::account_permission(p, accounts[i].clone()).into()
        };
        let exact_mint = || {
            CanMintAssetToAccount {
                asset_definition: business.clone(),
                account: accounts[1].clone(),
            }
            .into()
        };
        let exact_burn = || CanBurnAsset { asset: holding(1) }.into();
        let wide_mint = || {
            CanMintAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into()
        };
        let wide_burn = || {
            CanBurnAssetWithDefinition {
                asset_definition: business.clone(),
            }
            .into()
        };
        let transfer = || CanTransferAsset { asset: holding(1) }.into();
        publish(
            chain,
            "supply-owner",
            vec![
                (0, vec![mint(1, 50)]),
                (1, vec![give(exact_mint(), 1)]),
                (0, vec![give(transfer(), 0)]),
                (0, vec![give(exact_burn(), 1)]),
            ],
            &[1, 141, 141, 1],
        )?;
        publish(
            chain,
            "supply-exact",
            vec![
                (0, vec![give(exact_mint(), 1)]),
                (1, vec![mint(1, 7)]),
                (1, vec![mint(0, 3)]),
                (1, vec![burn(0, 2)]),
                (1, vec![give(exact_burn(), 0)]),
            ],
            &[1, 1, 137, 138, 1],
        )?;
        publish(
            chain,
            "supply-regrant",
            vec![
                (1, vec![give(exact_mint(), 0)]),
                (1, vec![take(exact_mint(), 1)]),
                (1, vec![mint(1, 4)]),
                (0, vec![take(exact_burn(), 1)]),
            ],
            &[1, 1, 137, 1],
        )?;
        publish(
            chain,
            "supply-wide",
            vec![
                (0, vec![give(wide_mint(), 1), give(wide_burn(), 1)]),
                (1, vec![mint(0, 11), burn(0, 9)]),
                (1, vec![give(exact_mint(), 1)]),
            ],
            &[1, 1, 141],
        )?;
        publish(
            chain,
            "supply-revoke-rollback",
            vec![
                (1, vec![take(wide_mint(), 1), mint(0, 5)]),
                (1, vec![mint(1, 12)]),
                (0, vec![take(wide_burn(), 1)]),
                (1, vec![burn(0, 4)]),
            ],
            &[137, 1, 1, 138],
        )?;
        return publish(
            chain,
            "supply-final",
            vec![
                (0, vec![take(wide_mint(), 1)]),
                (1, vec![take(wide_mint(), 1)]),
                (1, vec![give(exact_burn(), 1)]),
                (0, vec![take(exact_burn(), 1)]),
            ],
            &[1, 141, 1, 1],
        );
    }
    if mode == Mode::LedgerRoles {
        let holding = |i: usize| AssetId::new(business.clone(), accounts[i].clone());
        let set = |rank: u32| -> InstructionBox {
            SetKeyValue::account(
                accounts[0].clone(),
                "rank".parse().unwrap(),
                iroha_primitives::json::Json::new(rank),
            )
            .into()
        };
        let token = || {
            iroha_data_model::permission::Permission::from(
                iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                    account: accounts[0].clone(),
                },
            )
        };
        let grant =
            || -> InstructionBox { Grant::account_permission(token(), accounts[1].clone()).into() };
        let revoke = || -> InstructionBox {
            Revoke::account_permission(token(), accounts[1].clone()).into()
        };
        publish(
            chain,
            "role-scope",
            vec![
                (
                    1,
                    vec![
                        Mint::asset_quantity(17u32, holding(0)).into(),
                        Transfer::asset_quantity(holding(0), 11u32, accounts[1].clone()).into(),
                        set(1),
                    ],
                ),
                (0, vec![Mint::asset_quantity(7u32, holding(0)).into()]),
                (
                    0,
                    vec![Transfer::asset_quantity(holding(1), 1u32, accounts[0].clone()).into()],
                ),
            ],
            &[1, 137, 142],
        )?;
        publish(
            chain,
            "role-overlap",
            vec![(1, vec![grant()]), (0, vec![grant()]), (1, vec![set(2)])],
            &[1, 139, 1],
        )?;
        publish(
            chain,
            "role-survives",
            vec![(1, vec![revoke()]), (0, vec![revoke()]), (1, vec![set(3)])],
            &[1, 140, 1],
        )?;
        publish(
            chain,
            "role-rollback",
            vec![(1, vec![set(4), grant(), grant()]), (0, vec![revoke()])],
            &[139, 140],
        )?;
        let give = || -> InstructionBox {
            Grant::account_role("operators".parse().unwrap(), accounts[1].clone()).into()
        };
        let take = || -> InstructionBox {
            Revoke::account_role("operators".parse().unwrap(), accounts[1].clone()).into()
        };
        let send = |n: u32| -> InstructionBox {
            Transfer::asset_quantity(holding(0), n, accounts[1].clone()).into()
        };
        publish(
            chain,
            "role-withdraw",
            vec![(0, vec![take()]), (1, vec![send(7)]), (1, vec![set(5)])],
            &[1, 142, 1],
        )?;
        publish(
            chain,
            "role-refusals",
            vec![(1, vec![give()]), (0, vec![take()]), (1, vec![take()])],
            &[149, 148, 149],
        )?;
        publish(
            chain,
            "role-restore",
            vec![(0, vec![give()]), (1, vec![send(8)]), (1, vec![give()])],
            &[1, 1, 147],
        )?;
        publish(
            chain,
            "role-self-withdraw",
            vec![
                (1, vec![take(), send(9)]),
                (1, vec![send(10)]),
                (1, vec![take()]),
                (1, vec![send(11)]),
            ],
            &[142, 1, 1, 142],
        )?;
        publish(
            chain,
            "role-net-zero",
            vec![
                (0, vec![give(), take()]),
                (1, vec![send(12)]),
                (0, vec![give(), give()]),
                (1, vec![send(13)]),
            ],
            &[1, 142, 147, 142],
        )?;
        let issue = || -> InstructionBox { Mint::asset_quantity(1u32, holding(0)).into() };
        let add = Grant::account_role("issuers".parse()?, accounts[0].clone());
        let remove = Revoke::account_role("issuers".parse()?, accounts[1].clone());
        publish(
            chain,
            "role-issuer-grant",
            vec![(1, vec![add.into()]), (0, vec![issue()])],
            &[1, 1],
        )?;
        publish(
            chain,
            "role-issuer-revoke",
            vec![
                (0, vec![remove.into()]),
                (1, vec![issue()]),
                (1, vec![set(6)]),
                (0, vec![issue()]),
            ],
            &[1, 137, 133, 1],
        )?;
        let add = || -> InstructionBox {
            Grant::role_permission(token(), "operators".parse().unwrap()).into()
        };
        let drop = || -> InstructionBox {
            Revoke::role_permission(token(), "operators".parse().unwrap()).into()
        };
        // The first paid rejection must commit the permission table as it
        // stands after the last transaction, including the newly stamped row.
        publish(
            chain,
            "role-amend",
            vec![
                (1, vec![add()]),
                (0, vec![give(), add()]),
                (1, vec![set(7)]),
            ],
            &[150, 1, 1],
        )?;
        publish(
            chain,
            "role-amend-rollback",
            vec![
                (0, vec![drop(), drop()]),
                (1, vec![set(8)]),
                (0, vec![add()]),
            ],
            &[140, 1, 139],
        )?;
        publish(
            chain,
            "role-restamp",
            vec![
                (1, vec![set(9)]),
                (0, vec![drop(), add()]),
                (1, vec![set(10)]),
            ],
            &[1, 1, 1],
        )?;
        publish(
            chain,
            "role-strip",
            vec![
                (1, vec![drop()]),
                (1, vec![set(11)]),
                (1, vec![add()]),
                (0, vec![drop()]),
            ],
            &[1, 133, 151, 140],
        )?;
        return publish(
            chain,
            "role-amend-net-zero",
            vec![
                (0, vec![add(), drop()]),
                (1, vec![set(12)]),
                (1, vec![send(1)]),
            ],
            &[1, 133, 1],
        );
    }
    if mode == Mode::MintBudget {
        let third = currency(9)?;
        let mint = |id: &AssetDefinitionId, holder: usize, amount: u32| -> InstructionBox {
            Mint::asset_quantity(amount, AssetId::new(id.clone(), accounts[holder].clone())).into()
        };
        let burn = |id: &AssetDefinitionId, amount: u32| -> InstructionBox {
            Burn::asset_quantity(amount, AssetId::new(id.clone(), accounts[0].clone())).into()
        };
        publish(
            chain,
            "remaining-budget",
            vec![
                (0, vec![mint(business, 0, 0)]),
                (0, vec![mint(business, 1, 17)]),
            ],
            &[145, 1],
        )?;
        let payer = AssetId::new(fees.clone(), accounts[0].clone());
        let available = chain
            .state()
            .world_view()
            .assets()
            .get(&payer)
            .ok_or("missing payer")?
            .0
            .clone();
        let drain = Transfer::asset_quantity(payer, available, accounts[1].clone()).into();
        publish(
            chain,
            "budget-fee-rollback",
            vec![(0, vec![mint(business, 0, 15), mint(&third, 0, 30), drain])],
            &[130],
        )?;
        publish(
            chain,
            "budget-rollback",
            vec![
                (0, vec![mint(business, 0, 5), mint(business, 1, 6)]),
                (0, vec![burn(business, 3)]),
            ],
            &[146, 1],
        )?;
        publish(
            chain,
            "last-issuance",
            vec![(
                0,
                vec![mint(business, 0, 4), burn(business, 4), mint(&third, 0, 80)],
            )],
            &[1],
        )?;
        publish_asset(
            chain,
            &third,
            "closed-issuance",
            vec![
                (0, vec![mint(&third, 1, 20)]),
                (0, vec![mint(business, 0, 11)]),
                (0, vec![burn(&third, 4)]),
            ],
            &[146, 146, 1],
        )?;
        return Ok(());
    }
    if mode == Mode::IdentityTransfers {
        let send = |id: &AssetDefinitionId, from: usize, to: usize, q: u32| -> InstructionBox {
            Transfer::asset_quantity(
                AssetId::new(id.clone(), accounts[from].clone()),
                q,
                accounts[to].clone(),
            )
            .into()
        };
        publish(
            chain,
            "self-partial",
            vec![(0, vec![send(business, 0, 0, 99), send(business, 0, 1, 50)])],
            &[1],
        )?;
        publish(
            chain,
            "self-exact",
            vec![
                (0, vec![send(business, 0, 0, 950)]),
                (1, vec![send(business, 1, 1, 50)]),
            ],
            &[1, 1],
        )?;
        publish(
            chain,
            "self-overdraw",
            vec![
                (0, vec![send(business, 0, 1, 1), send(business, 0, 0, 950)]),
                (1, vec![send(fees, 1, 1, 90), send(business, 1, 0, 50)]),
            ],
            &[0, 1],
        )?;
        publish(
            chain,
            "self-missing",
            vec![
                (1, vec![send(business, 1, 1, 1)]),
                (0, vec![send(business, 0, 1, 70)]),
            ],
            &[144, 1],
        )?;
        publish(
            chain,
            "self-zero",
            vec![
                (0, vec![send(business, 0, 1, 20), send(business, 0, 0, 0)]),
                (1, vec![send(business, 1, 1, 0)]),
                (0, vec![send(business, 0, 0, 7)]),
            ],
            &[143, 143, 1],
        )?;
        return Ok(());
    }
    if mode == Mode::TransferDelegation {
        use iroha_executor_data_model::permission::asset::{
            CanTransferAsset, CanTransferAssetWithDefinition,
        };
        let source = AssetId::new(business.clone(), accounts[0].clone());
        let exact: iroha_data_model::permission::Permission = CanTransferAsset {
            asset: source.clone(),
        }
        .into();
        let other: iroha_data_model::permission::Permission = CanTransferAsset {
            asset: AssetId::new(business.clone(), accounts[1].clone()),
        }
        .into();
        let family: iroha_data_model::permission::Permission = CanTransferAssetWithDefinition {
            asset_definition: business.clone(),
        }
        .into();
        let grant = |token| -> InstructionBox {
            Grant::account_permission(token, accounts[1].clone()).into()
        };
        let revoke = |token| -> InstructionBox {
            Revoke::account_permission(token, accounts[1].clone()).into()
        };
        let send = |amount: u32| -> InstructionBox {
            Transfer::asset_quantity(source.clone(), amount, accounts[1].clone()).into()
        };
        for (name, signed, codes) in [
            (
                "no-transfer-grant",
                vec![(1usize, vec![send(10)])],
                vec![142],
            ),
            (
                "exact-transfer-grant",
                vec![(0, vec![grant(exact.clone())]), (1, vec![send(20)])],
                vec![1, 1],
            ),
            (
                "replace-transfer-grant",
                vec![
                    (0, vec![revoke(exact.clone())]),
                    (1, vec![send(30)]),
                    (0, vec![grant(family.clone())]),
                ],
                vec![1, 142, 1],
            ),
            (
                "definition-transfer-grant",
                vec![(1, vec![send(40)]), (0, vec![revoke(family.clone())])],
                vec![1, 1],
            ),
            (
                "other-transfer-grant",
                vec![
                    (1, vec![grant(other)]),
                    (1, vec![send(50)]),
                    (0, vec![send(5)]),
                ],
                vec![1, 142, 1],
            ),
            (
                "foreign-transfer-grants",
                vec![
                    (1, vec![grant(exact.clone())]),
                    (1, vec![grant(family.clone())]),
                    (1, vec![revoke(exact)]),
                ],
                vec![141, 141, 141],
            ),
            (
                "standalone-transfer-grant",
                vec![
                    (0, vec![grant(family.clone())]),
                    (
                        1,
                        vec![Grant::account_permission(family.clone(), accounts[0].clone()).into()],
                    ),
                    (1, vec![revoke(family.clone())]),
                    (
                        1,
                        vec![
                            Log::new(iroha_data_model::Level::INFO, "after renunciation".into())
                                .into(),
                            revoke(family),
                        ],
                    ),
                ],
                vec![1, 1, 1, 141],
            ),
        ] {
            let out = root.join(name);
            fs::create_dir_all(&out)?;
            fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
            capture_assets(
                chain,
                keys,
                business,
                fees,
                signed.iter().map(|(signer, batch)| (&keys[*signer], batch)),
                &codes,
                &out,
                Round::Fresh,
                10_000,
            )?;
        }
        return Ok(());
    }
    if mode == Mode::MultiCurrency {
        let third = currency(9)?;
        fs::write(root.join("third-definition-id.bin"), third.aid_bytes())?;
        let transfer = |id: &AssetDefinitionId, from: usize, quantity: u32| -> InstructionBox {
            Transfer::asset_quantity(
                AssetId::new(id.clone(), accounts[from].clone()),
                quantity,
                accounts[1 - from].clone(),
            )
            .into()
        };
        let mint = |quantity: u32| -> InstructionBox {
            Mint::asset_quantity(
                quantity,
                AssetId::new(business.clone(), accounts[0].clone()),
            )
            .into()
        };
        publish(
            chain,
            "two-currency",
            vec![
                (0, vec![transfer(fees, 0, 75), transfer(business, 0, 100)]),
                (1, vec![transfer(business, 1, 11), transfer(fees, 1, 9)]),
            ],
            &[1, 1],
        )?;
        publish(
            chain,
            "cross-currency-rollback",
            vec![
                (
                    0,
                    vec![transfer(fees, 0, 33), mint(5), transfer(business, 0, 4000)],
                ),
                (1, vec![transfer(fees, 1, 21), transfer(business, 1, 17)]),
            ],
            &[0, 1],
        )?;
        publish(
            chain,
            "three-currency",
            vec![
                (
                    0,
                    vec![
                        transfer(business, 0, 3),
                        transfer(&third, 0, 50),
                        transfer(fees, 0, 31),
                        mint(7),
                    ],
                ),
                (1, vec![transfer(&third, 1, 12), transfer(business, 1, 4)]),
            ],
            &[1, 1],
        )?;
        publish(
            chain,
            "three-currency-rollback",
            vec![
                (
                    0,
                    vec![
                        transfer(business, 0, 9),
                        transfer(&third, 0, 18),
                        transfer(fees, 0, 29),
                        transfer(&third, 0, 2000),
                    ],
                ),
                (1, vec![transfer(business, 1, 2), transfer(&third, 1, 13)]),
            ],
            &[0, 1],
        )?;
        let payer = AssetId::new(fees.clone(), accounts[0].clone());
        let available = chain
            .state()
            .world_view()
            .assets()
            .get(&payer)
            .ok_or("missing fee holding")?
            .0
            .clone();
        let drain: InstructionBox =
            Transfer::asset_quantity(payer.clone(), available, accounts[1].clone()).into();
        let burn = |id: &AssetDefinitionId, owner: usize, q: u32| -> InstructionBox {
            Burn::asset_quantity(q, AssetId::new(id.clone(), accounts[owner].clone())).into()
        };
        publish(
            chain,
            "cross-currency-fee-rollback",
            vec![
                (0, vec![mint(2), transfer(&third, 0, 7), drain]),
                (1, vec![transfer(business, 1, 3), burn(&third, 1, 2)]),
            ],
            &[130, 1],
        )?;
        publish(
            chain,
            "cross-currency-supply",
            vec![
                (0, vec![mint(6), burn(fees, 0, 7), burn(&third, 0, 8)]),
                (1, vec![transfer(&third, 1, 2), transfer(business, 1, 5)]),
            ],
            &[1, 1],
        )?;
        return Ok(());
    }
    if mode == Mode::RotateAssets {
        let third = currency(9)?;
        for (name, asset, sends, codes) in [
            ("fee-transfer", fees, vec![(0usize, 1usize, 70u32)], vec![1]),
            ("secondary-transfer", business, vec![(0, 1, 100)], vec![1]),
            ("return-to-fees", fees, vec![(1, 0, 40)], vec![1]),
            ("third-transfer", &third, vec![(0, 1, 77)], vec![1]),
            ("resume-secondary", business, vec![(1, 0, 30)], vec![1]),
            (
                "resume-third",
                &third,
                vec![(1, 0, 78), (0, 1, 23)],
                vec![0, 1],
            ),
        ] {
            let signed: Vec<_> = sends
                .into_iter()
                .map(|(from, to, amount)| {
                    let instruction = Transfer::asset_quantity(
                        AssetId::new(asset.clone(), accounts[from].clone()),
                        amount,
                        accounts[to].clone(),
                    );
                    (from, vec![instruction.into()])
                })
                .collect();
            let out = root.join(name);
            fs::create_dir_all(&out)?;
            fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
            capture_assets(
                chain,
                keys,
                asset,
                fees,
                signed.iter().map(|(from, batch)| (&keys[*from], batch)),
                &codes,
                &out,
                Round::Fresh,
                10_000,
            )?;
        }
        return Ok(());
    }
    if matches!(mode, Mode::Delegation | Mode::OrderedLedger) {
        let permission = |subject: usize| -> iroha_data_model::permission::Permission {
            iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                account: accounts[subject].clone(),
            }
            .into()
        };
        let grant = |subject, recipient: usize| -> InstructionBox {
            Grant::account_permission(permission(subject), accounts[recipient].clone()).into()
        };
        let revoke = |subject, recipient: usize| -> InstructionBox {
            Revoke::account_permission(permission(subject), accounts[recipient].clone()).into()
        };
        let set = |subject: usize, rank: u32| -> InstructionBox {
            SetKeyValue::account(
                accounts[subject].clone(),
                "rank".parse().unwrap(),
                iroha_primitives::json::Json::new(rank),
            )
            .into()
        };
        let send = |source: usize, dest: usize, amount: u32| -> InstructionBox {
            Transfer::asset_quantity(
                AssetId::new(business.clone(), accounts[source].clone()),
                amount,
                accounts[dest].clone(),
            )
            .into()
        };
        let cases = if mode == Mode::OrderedLedger {
            vec![
                (
                    "mixed-grant-use",
                    vec![
                        (
                            0,
                            vec![
                                grant(0, 1),
                                set(0, 1),
                                send(0, 1, 40),
                                Log::new(iroha_data_model::Level::INFO, "paid".into()).into(),
                            ],
                        ),
                        (1, vec![set(0, 2), send(1, 0, 5)]),
                    ],
                    vec![1, 1],
                ),
                (
                    "mixed-revoke-rollback",
                    vec![
                        (
                            0,
                            vec![send(0, 1, 15), revoke(0, 1), set(0, 3), revoke(0, 1)],
                        ),
                        (1, vec![set(0, 4), send(1, 0, 3)]),
                    ],
                    vec![140, 1],
                ),
                (
                    "mixed-transfer-rollback",
                    vec![
                        (0, vec![revoke(0, 1), send(0, 1, 4)]),
                        (1, vec![send(1, 0, 1), set(0, 5)]),
                    ],
                    vec![1, 133],
                ),
            ]
        } else {
            vec![
                (
                    "grant-and-use",
                    vec![
                        (1, vec![set(0, 1)]),
                        (0, vec![grant(0, 1)]),
                        (1, vec![set(0, 2)]),
                    ],
                    vec![133, 1, 1],
                ),
                (
                    "revoke-and-deny",
                    vec![
                        (1, vec![set(0, 3)]),
                        (0, vec![revoke(0, 1)]),
                        (1, vec![set(0, 4)]),
                    ],
                    vec![1, 1, 133],
                ),
                (
                    "reciprocal-grants",
                    vec![
                        (1, vec![grant(1, 0)]),
                        (0, vec![grant(0, 1)]),
                        (0, vec![set(1, 5)]),
                        (1, vec![set(0, 6)]),
                    ],
                    vec![1, 1, 1, 1],
                ),
                (
                    "partial-revoke",
                    vec![
                        (1, vec![revoke(1, 0)]),
                        (0, vec![set(1, 7)]),
                        (1, vec![set(0, 8)]),
                    ],
                    vec![1, 133, 1],
                ),
            ]
        };
        for (name, signed, codes) in cases {
            let out = root.join(name);
            fs::create_dir_all(&out)?;
            fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
            capture_assets(
                chain,
                keys,
                business,
                fees,
                signed.iter().map(|(owner, batch)| (&keys[*owner], batch)),
                &codes,
                &out,
                Round::Fresh,
                10_000,
            )?;
        }
        return Ok(());
    }
    let payer = AssetId::new(business.clone(), accounts[0].clone());
    let transfer = |amount: u32| -> InstructionBox {
        Transfer::asset_quantity(payer.clone(), amount, accounts[1].clone()).into()
    };
    let cases = if mode != Mode::Transfer {
        let receiver = AssetId::new(business.clone(), accounts[1].clone());
        let mint = |amount: u32, target: &AssetId| -> InstructionBox {
            Mint::asset_quantity(amount, target.clone()).into()
        };
        let burn =
            |amount: u32| -> InstructionBox { Burn::asset_quantity(amount, payer.clone()).into() };
        if mode == Mode::Permissions {
            let token: iroha_data_model::permission::Permission =
                iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                    account: accounts[0].clone(),
                }
                .into();
            let grant = || -> InstructionBox {
                Grant::account_permission(token.clone(), accounts[1].clone()).into()
            };
            let revoke = || -> InstructionBox {
                Revoke::account_permission(token.clone(), accounts[1].clone()).into()
            };
            let foreign: iroha_data_model::permission::Permission =
                iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                    account: accounts[1].clone(),
                }
                .into();
            vec![
                ("grant", vec![vec![grant()]], vec![1]),
                ("duplicate", vec![vec![grant()]], vec![139]),
                ("revoke", vec![vec![revoke()]], vec![1]),
                ("missing", vec![vec![revoke()]], vec![140]),
                ("rollback-grant", vec![vec![grant(), grant()]], vec![139]),
                (
                    "foreign-grant",
                    vec![vec![
                        Grant::account_permission(foreign.clone(), accounts[0].clone()).into(),
                    ]],
                    vec![141],
                ),
                (
                    "foreign-revoke",
                    vec![vec![
                        Revoke::account_permission(foreign, accounts[0].clone()).into(),
                    ]],
                    vec![141],
                ),
            ]
        } else if mode == Mode::Mixed {
            let from_receiver = |amount: u32| -> InstructionBox {
                Burn::asset_quantity(amount, receiver.clone()).into()
            };
            vec![
                (
                    "ordered-transfers",
                    vec![vec![
                        transfer(60),
                        mint(25, &payer),
                        transfer(50),
                        from_receiver(5),
                        transfer(15),
                    ]],
                    vec![1],
                ),
                (
                    "rollback-transfers",
                    vec![vec![transfer(200), mint(5, &payer), transfer(1000)]],
                    vec![0],
                ),
                (
                    "two-transfer-sets",
                    vec![
                        vec![mint(10, &payer), transfer(59)],
                        vec![transfer(1), transfer(400), burn(4)],
                    ],
                    vec![1, 1],
                ),
            ]
        } else if mode == Mode::Batch {
            let from_receiver = |amount: u32| -> InstructionBox {
                Burn::asset_quantity(amount, receiver.clone()).into()
            };
            vec![
                (
                    "mint-burn-recreate",
                    vec![vec![
                        mint(80, &receiver),
                        from_receiver(80),
                        mint(15, &receiver),
                        mint(35, &receiver),
                    ]],
                    vec![1],
                ),
                (
                    "rollback-after-credit",
                    vec![vec![mint(25, &receiver), from_receiver(76)]],
                    vec![130],
                ),
                (
                    "two-originals",
                    vec![
                        vec![from_receiver(50), mint(10, &payer)],
                        vec![mint(20, &receiver), burn(5)],
                    ],
                    vec![1, 1],
                ),
            ]
        } else if matches!(
            mode,
            Mode::ExactGrants | Mode::DefinitionGrants | Mode::NoGrants
        ) {
            let granted = mode != Mode::NoGrants;
            vec![
                (
                    "mint-receiver",
                    vec![vec![mint(40, &receiver)]],
                    vec![if granted { 1 } else { 137 }],
                ),
                (
                    "mint-payer",
                    vec![vec![mint(23, &payer)]],
                    vec![if mode == Mode::DefinitionGrants {
                        1
                    } else {
                        137
                    }],
                ),
                (
                    "burn-receiver",
                    vec![vec![Burn::asset_quantity(15u32, receiver).into()]],
                    vec![if granted { 1 } else { 138 }],
                ),
                ("burn-payer", vec![vec![burn(15)]], vec![1]),
            ]
        } else if business == fees {
            // With the configured 153-unit charge, H4 consumes the fee custody in
            // the business overlay. H6 leaves exactly the fee in that same holding.
            vec![
                ("mint-receiver", vec![vec![mint(40, &receiver)]], vec![1]),
                ("burn-payer", vec![vec![burn(15)]], vec![1]),
                ("rollback-burn", vec![vec![burn(9679)]], vec![130]),
                ("mint-payer", vec![vec![mint(23, &payer)]], vec![1]),
                ("settle-payer", vec![vec![burn(9243)]], vec![1]),
            ]
        } else {
            vec![
                ("mint-receiver", vec![vec![mint(40, &receiver)]], vec![1]),
                ("burn-payer", vec![vec![burn(15)]], vec![1]),
                ("close-payer", vec![vec![burn(985)]], vec![1]),
                ("reopen-payer", vec![vec![mint(23, &payer)]], vec![1]),
                ("reject-burn", vec![vec![burn(24)]], vec![130]),
            ]
        }
    } else {
        vec![
            ("transfer", vec![vec![transfer(300)]], vec![1]),
            (
                "reject-and-transfer",
                vec![vec![transfer(1001)], vec![transfer(700)]],
                vec![0, 1],
            ),
            (
                "fee-only",
                vec![vec![
                    Log::new(
                        iroha_data_model::Level::INFO,
                        "separate fee original".into(),
                    )
                    .into(),
                ]],
                vec![1],
            ),
        ]
    };
    for (name, instructions, decisions) in cases {
        let out = root.join(name);
        fs::create_dir_all(&out)?;
        fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
        capture_assets(
            chain,
            keys,
            business,
            fees,
            instructions.iter().map(|batch| (&keys[0], batch)),
            &decisions,
            &out,
            Round::Fresh,
            10_000,
        )?;
    }
    Ok(())
}

/// Replay the captured payloads through the certified worker, without the
/// fixture writer's negative controls, alternate quorums or diagnostic dumps.
/// The comparison driver supplies ordered case names and each Set A triple.
pub(super) fn replay_scale(chain: &mut CertifiedTestChain, root: &Path) -> Result<()> {
    let mut args = std::env::args().skip(4);
    let mut count = 0;
    while let Some(name) = args.next() {
        let mut seats = [0u32; 3];
        for seat in &mut seats {
            *seat = args.next().ok_or("missing Set A seat")?.parse()?;
        }
        let case = root.join(name);
        let fresh = case.join("fresh-proposal");
        let header = norito::decode_canonical(&fs::read(fresh.join("core-header.nrt"))?)?;
        let body = chain.author_payload(header, fs::read(fresh.join("payload.nrt"))?);
        assert_eq!(
            norito::encode_canonical(body.availability())?,
            fs::read(fresh.join("availability.nrt"))?
        );
        let height = chain.height() + 1;
        let mut pending = chain.begin_available_proposal(body)?;
        let published = pending.publish(Signers::Selected(seats))?;
        let expected = fs::read(case.join(format!("{height}.wire")))?;
        if published.block().canonical_wire()?.into_vec() != expected {
            return Err(format!("different published block at height {height}").into());
        }
        count += 1;
    }
    if count == 0 {
        return Err("missing scale replay cases".into());
    }
    println!("{count} certified blocks reproduced");
    Ok(())
}
