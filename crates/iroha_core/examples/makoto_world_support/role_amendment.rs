//! Certified amendments and detached historical originals for differential execution.
use super::*;
use iroha_core::executor::Executor;
use iroha_data_model::{permission::Permission, role::Role};
use iroha_executor_data_model::permission::{
    account::CanModifyAccountMetadata,
    asset::{CanMintAssetWithDefinition, CanTransferAsset},
};
use iroha_primitives::json::Json;

fn grant(name: &str, token: Permission) -> InstructionBox {
    Grant::role_permission(token, name.parse().unwrap()).into()
}
fn revoke(name: &str, token: Permission) -> InstructionBox {
    Revoke::role_permission(token, name.parse().unwrap()).into()
}
fn extra(asset: &AssetId, pad: &str) -> Permission {
    Permission::new(
        "CanTransferAsset".into(),
        Json::new(norito::json!({"asset": (asset.to_string()), "extra": pad})),
    )
}

fn json_edges(asset: &AssetId) {
    use iroha_primitives::json::{MAX_JSON_BYTES, MAX_JSON_NESTING_DEPTH};
    let empty = extra(asset, "");
    let large = extra(
        asset,
        &"x".repeat(MAX_JSON_BYTES - empty.payload().get().len()),
    );
    let text = large.payload().get();
    assert_eq!(text.len(), MAX_JSON_BYTES);
    let beyond = text.replacen("xxx", "xxxx", 1);
    assert!(Json::from_raw_json(beyond).is_err());
    let nested = |n: usize| {
        format!(
            r#"{{"asset":"{asset}","extra":{}null{}}}"#,
            "[".repeat(n),
            "]".repeat(n)
        )
    };
    let arrays = MAX_JSON_NESTING_DEPTH - 2;
    assert!(Json::from_raw_json(nested(arrays)).is_ok());
    assert!(Json::from_raw_json(nested(arrays + 1)).is_err());
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    accounts: &[AccountId; 2],
    business: &AssetDefinitionId,
    root: &Path,
    mode: Mode,
    publish: impl Fn(
        &mut CertifiedTestChain,
        &str,
        Vec<(usize, Vec<InstructionBox>)>,
        &[u8],
    ) -> Result<()>,
) -> Result<()> {
    let asset = AssetId::new(business.clone(), accounts[0].clone());
    let send: InstructionBox =
        Transfer::asset_quantity(asset.clone(), 1u32, accounts[1].clone()).into();
    if mode != Mode::Amendments {
        publish(chain, "limit-opening", vec![(0, vec![send.clone()])], &[1])?;
        // Keep individual events small. Every raw grant survives both in the
        // ordered permission set and as a distinct key in the epoch map.
        let padded = |name: &str, i: usize, n: usize| {
            grant(name, extra(&asset, &format!("{i}{}", "x".repeat(n))))
        };
        let batch = |name: &str, count: usize, size: usize| {
            (0, (0..count).map(|i| padded(name, i, size)).collect())
        };
        let below = if mode == Mode::EntryLimit {
            vec![batch("alpha", 7, 975)]
        } else {
            vec![
                batch("alpha", 5, 875),
                batch("bravo", 5, 875),
                batch("gamma", 5, 875),
            ]
        };
        let codes = vec![1; below.len()];
        publish(chain, "limit-below", below, &codes)?;
        publish(
            chain,
            "limit-above",
            vec![(0, vec![padded("alpha", 9, 1250)])],
            &[1],
        )?;
        let view = chain.state().world_view();
        let role = view.role(&"alpha".parse()?)?;
        fs::write(
            root.join("limit-above/alpha.bare"),
            norito::codec::encode_adaptive(role),
        )?;
        drop(view);
        return publish(chain, "limit-restart", vec![(0, vec![send])], &[1]);
    }
    let metadata: Permission = CanModifyAccountMetadata {
        account: accounts[0].clone(),
    }
    .into();
    let mint = |id| {
        Permission::from(CanMintAssetWithDefinition {
            asset_definition: id,
        })
    };
    let unit = |name: &str| Permission::new(name.into(), Json::new(()));
    let raw = extra(&asset, "kept");
    let exact: Permission = CanTransferAsset {
        asset: asset.clone(),
    }
    .into();
    publish(
        chain,
        "amend-opening",
        vec![
            (0, vec![send]),
            (1, vec![grant("alpha", unit("CanManageRoles"))]),
        ],
        &[1, 150],
    )?;
    publish(
        chain,
        "amend-nonmember",
        vec![
            (1, vec![grant("alpha", unit("CanRegisterDomain"))]),
            (0, vec![revoke("absent", unit("CanRegisterDomain"))]),
            (1, vec![revoke("alpha", unit("CanManageConsensusKeys"))]),
            (
                1,
                vec![grant(
                    "alpha",
                    Permission::new("CanMintAssetToAccount".into(), Json::new(7u32)),
                )],
            ),
            (0, vec![grant("alpha", unit("CanRegisterDomain"))]),
        ],
        &[150, 150, 150, 150, 151],
    )?;
    publish(
        chain,
        "amend-raw",
        vec![
            (
                0,
                vec![
                    grant("alpha", exact.clone()),
                    grant("alpha", metadata.clone()),
                ],
            ),
            (
                0,
                vec![
                    grant("alpha", raw.clone()),
                    grant("alpha", mint(business.clone())),
                ],
            ),
            (0, vec![grant("alpha", raw.clone())]),
            (0, vec![revoke("alpha", extra(&asset, "absent"))]),
            (
                0,
                vec![grant(
                    "alpha",
                    extra(
                        &AssetId::new(business.clone(), accounts[1].clone()),
                        "foreign",
                    ),
                )],
            ),
        ],
        &[1, 1, 139, 140, 151],
    )?;
    publish(
        chain,
        "amend-survivors",
        vec![
            (
                0,
                vec![
                    revoke("alpha", metadata.clone()),
                    grant("alpha", metadata.clone()),
                    revoke("alpha", raw.clone()),
                    grant("alpha", raw.clone()),
                ],
            ),
            (1, vec![grant("alpha", mint(currency(13)?))]),
            (0, vec![grant("alpha", mint(currency(9)?))]),
            (
                0,
                vec![revoke("alpha", exact.clone()), revoke("alpha", exact)],
            ),
        ],
        &[1, 150, 151, 140],
    )?;
    publish(
        chain,
        "amend-special",
        vec![
            (
                1,
                vec![grant("alpha", unit("CanGrantSmartContractCodeManagement"))],
            ),
            (1, vec![revoke("alpha", unit("CanManageSmartContractCode"))]),
            (1, vec![grant("alpha", unit("CanPrepareAmx"))]),
            (0, vec![grant("alpha", unit("CanManageSmartContractCode"))]),
        ],
        &[165, 166, 167, 1],
    )?;
    publish(
        chain,
        "amend-invalid",
        vec![(1, vec![grant("alpha", unit("CanTransferAsset"))])],
        &[169],
    )?;
    json_edges(&asset);
    detached(chain, accounts, root, metadata, raw);
    Ok(())
}

fn detached(
    chain: &CertifiedTestChain,
    accounts: &[AccountId; 2],
    root: &Path,
    metadata: Permission,
    raw: Permission,
) {
    let height = chain.height() + 1;
    let owner = &accounts[0];
    // These rows have no certified genesis. Exercise the real executor on a
    // disposable overlay after the final block, keeping its results separate.
    chain.setup_world_at(10_000, |tx| {
        let mut probes = String::new();
        let mut probe = |token: Permission| {
            let isi = grant("alpha", token.clone());
            let error = Executor::Initial
                .execute_instruction(tx, &accounts[1], &isi)
                .unwrap_err();
            let decision = match &error {
                iroha_data_model::ValidationFail::NotPermitted(reason) => match &**reason {
                    "authority cannot modify a role it does not hold" => 150,
                    "CanGrantSmartContractCodeManagement is only granted or revoked in genesis" => 165,
                    "granting or revoking CanManageSmartContractCode requires CanGrantSmartContractCodeManagement" => 166,
                    "AMX debit approval requires a direct owner-issued account permission" => 167,
                    INVALID_TRANSFER => 169,
                    _ => 0,
                },
                _ => 0,
            };
            probes.push_str(&format!(
                "{} {} {}\n",
                token.name(),
                decision,
                hex(&norito::codec::encode_adaptive(&token))
            ));
        };
        for &name in CertifiedTestChain::initial_permission_names()
            .iter()
            .chain(["UnknownRoleToken"].iter())
        {
            for payload in [Json::new(()), Json::new(7u32)] {
                probe(Permission::new(name.into(), payload));
            }
        }
        probe(raw.clone());
        for domain in ["test.sora","test","Test.sora"] {
            probe(Permission::new("CanGrantDpnUserForAccountDomain".into(), Json::new(norito::json!({"domain":domain}))));
        }
        for version in [1u16,2] {
            probe(Permission::new("CanGovernSoracloudFhe".into(), Json::new(norito::json!({"policy_name":"policy","schema_version":version,"service_name":"service"}))));
        }
        for name in ["CanSubmitGovernanceBallot", "CanSlashGovernanceLock", "CanRestituteGovernanceLock"] {
            for id in ["g.~1", ".bad", &"x".repeat(128), &"x".repeat(129)] {
                probe(Permission::new(name.into(), Json::new(norito::json!({"referendum_id":id}))));
            }
        }
        for name in ["CanManageSorafsFinalPromotionCustody","CanOperateSorafsFinalPromotion","CanCheckSorafsFinalPromotion","CanManageSorafsFinalPromotionAccountCustody","CanCheckSorafsFinalPromotionAccountCustody"] {
            probe(Permission::new(name.into(), Json::new(norito::json!({"deployment_id":"test"}))));
            probe(Permission::new(name.into(), Json::new(norito::json!({"deployment_id":"test","extra":1}))));
        }
        for id in [[0u8;32], [255u8;32]] {
            use iroha_executor_data_model::permission::sorafs::{CanOperateSorafsStreamTokenGateway, CanCompleteSorafsReplicationOrder};
            let provider: Permission = CanCompleteSorafsReplicationOrder {
                provider_id: iroha_data_model::sorafs::capacity::ProviderId::new(id),
            }.into();
            let gateway: Permission = CanOperateSorafsStreamTokenGateway { gateway_id:id }.into();
            for name in ["CanCompleteSorafsReplicationOrder","CanManageSorafsStreamTokenCustody","CanOperateSorafsRepair","CanRecordSorafsProofOutcome"] {
                probe(Permission::new(name.into(),provider.payload().clone()));
            }
            for name in ["CanOperateSorafsStreamTokenGateway","CanCheckSorafsStreamTokenGateway"] {
                probe(Permission::new(name.into(),gateway.payload().clone()));
            }
        }
        fs::write(root.join("normalization.txt"), probes).unwrap();
        for (label, count) in [("sparse", 0), ("many", 511)] {
            let mut original = Role::new("alpha".parse().unwrap(), owner.clone());
            if count == 0 {
                original = original
                    .add_permission(metadata.clone())
                    .add_permission_with_epoch(
                        Permission::new("CanManageRoles".into(), Json::new(())),
                        2,
                    );
            } else {
                for i in 0..count {
                    original =
                        original.add_permission(Permission::new("CanRegisterDomain".into(), Json::new(i as u32)));
                }
            }
            let before = original.build(owner);
            let id = before.id().clone();
            CertifiedTestChain::install_role_original(tx, before.clone());
            let token = if count == 0 {
                raw.clone()
            } else {
                metadata.clone()
            };
            Executor::Initial
                .execute_instruction(tx, owner, &grant("alpha", token.clone()))
                .unwrap();
            let after = tx.world.role(&id).unwrap();
            assert_eq!(after.permission_epoch(&token), Some(height));
            for (suffix, bytes) in [
                ("before", norito::codec::encode_adaptive(&before)),
                ("token", norito::codec::encode_adaptive(&token)),
                ("after", norito::codec::encode_adaptive(after)),
                (
                    "root",
                    CertifiedTestChain::single_role_permission_root(after).to_vec(),
                ),
            ] {
                fs::write(root.join(format!("{label}-{suffix}.bare")), bytes).unwrap();
            }
        }
    });
}

/// Grow disjoint account prefixes while exercising the full inherited
/// projection. Each group adds 50 roles and 125 durable memberships.
pub(super) fn scale(
    chain: &mut CertifiedTestChain,
    accounts: &[AccountId; 2],
    business: &AssetDefinitionId,
    publish: impl Fn(
        &mut CertifiedTestChain,
        &str,
        Vec<(usize, Vec<InstructionBox>)>,
        &[u8],
    ) -> Result<()>,
) -> Result<()> {
    use iroha_data_model::isi::Unregister;
    let asset = AssetId::new(business.clone(), accounts[0].clone());
    let send: InstructionBox =
        Transfer::asset_quantity(asset.clone(), 1u32, accounts[1].clone()).into();
    let create = |name: &str, owner: &AccountId| -> InstructionBox {
        Register::role(Role::new(name.parse().unwrap(), owner.clone())).into()
    };
    let add = |name: &str, owner: &AccountId| -> InstructionBox {
        Grant::account_role(name.parse().unwrap(), owner.clone()).into()
    };
    let drop_role =
        |name: &str| -> InstructionBox { Unregister::role(name.parse().unwrap()).into() };
    publish(
        chain,
        "scale-open",
        vec![(0, vec![send.clone(), create("alpha", &accounts[0])])],
        &[1],
    )?;

    // Exactly one stored JSON byte over, then equality. The earlier
    // registration in the rejected transaction must roll back.
    let empty = extra(&asset, "");
    let padding = (65_536 - 64) / 2 - empty.name().len() - empty.payload().get().len();
    let exact = extra(&asset, &"x".repeat(padding));
    let over = extra(&asset, &"x".repeat(padding + 1));
    publish(
        chain,
        "scale-bytes",
        vec![
            (
                0,
                vec![create("rolled_back", &accounts[0]), grant("alpha", over)],
            ),
            (0, vec![grant("alpha", exact.clone())]),
            (
                0,
                vec![
                    create("duplicate_rollback", &accounts[0]),
                    grant("alpha", exact.clone()),
                ],
            ),
        ],
        &[191, 1, 139],
    )?;
    let mut fill = Vec::new();
    for i in 0..64 {
        fill.push(create(&format!("slot{i}"), &accounts[1]));
    }
    publish(chain, "scale-slots", vec![(0, fill)], &[1])?;
    publish(
        chain,
        "scale-over",
        vec![
            (
                0,
                vec![
                    create("rolled_back", &accounts[0]),
                    add("alpha", &accounts[1]),
                ],
            ),
            (0, vec![create("excess", &accounts[1])]),
            (0, vec![drop_role("slot0"), add("alpha", &accounts[1])]),
        ],
        &[184, 184, 1],
    )?;
    publish(
        chain,
        "scale-recreate",
        vec![(
            0,
            vec![
                drop_role("alpha"),
                create("alpha", &accounts[0]),
                grant("alpha", exact),
            ],
        )],
        &[1],
    )?;

    for group in 0..40u32 {
        let members: Vec<_> = (0..25u32)
            .map(|i| {
                let mut seed = vec![0x71; 32];
                seed[..4].copy_from_slice(&(25 * group + i).to_le_bytes());
                let key = KeyPair::from_seed(seed, Algorithm::Ed25519);
                AccountId::new(key.public_key().clone())
            })
            .collect();
        let mut ops: Vec<InstructionBox> = members
            .iter()
            .map(|id| Register::account(Account::new(id.clone())).into())
            .collect();
        for i in 0..members.len() {
            for offset in 0..2 {
                let name = format!("team_{group}_{i}_{offset}");
                let role = Role::new(name.parse()?, accounts[0].clone()).add_permission(
                    CanModifyAccountMetadata {
                        account: accounts[0].clone(),
                    },
                );
                ops.push(Register::role(role).into());
                for delta in 0..2 + offset {
                    ops.push(add(&name, &members[(i + delta) % members.len()]));
                }
                ops.push(Revoke::account_role(name.parse()?, accounts[0].clone()).into());
            }
        }
        publish(chain, &format!("scale-{group:02}"), vec![(0, ops)], &[1])?;
    }
    publish(
        chain,
        "scale-delete",
        vec![(
            0,
            vec![drop_role("team_0_0_1"), create("team_0_0_1", &accounts[0])],
        )],
        &[1],
    )?;
    publish(chain, "scale-restart", vec![(0, vec![send])], &[1])
}
