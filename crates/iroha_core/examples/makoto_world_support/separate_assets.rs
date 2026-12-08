//! Execute ordinary Global transfers while charging the separately registered network currency.
use super::*;

pub(super) fn business() -> Result<AssetDefinitionId> {
    let mut uuid = [5; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Ok(AssetDefinitionId::from_uuid_bytes(uuid)?)
}

pub(super) fn genesis(
    cfg: &mut TestChainConfig,
    business: &AssetDefinitionId,
    accounts: &[AccountId; 2],
    owned: bool,
    register: bool,
) {
    if register {
        cfg.genesis_instructions.push(
            Register::asset_definition(AssetDefinition::numeric(
                business.clone(),
                "secondary",
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
        );
        cfg.genesis_instructions.push(
            Mint::asset_quantity(1000u32, AssetId::new(business.clone(), accounts[0].clone()))
                .into(),
        );
    }
    if owned {
        cfg.genesis_instructions.push(
            Transfer::asset_definition(
                AccountId::new(cfg.genesis_key.public_key().clone()),
                business.clone(),
                accounts[0].clone(),
            )
            .into(),
        );
    }
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    business: &AssetDefinitionId,
    fees: &AssetDefinitionId,
    root: &Path,
    supply: bool,
) -> Result<()> {
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let payer = AssetId::new(business.clone(), accounts[0].clone());
    let transfer = |amount: u32| -> InstructionBox {
        Transfer::asset_quantity(payer.clone(), amount, accounts[1].clone()).into()
    };
    let cases = if supply {
        let receiver = AssetId::new(business.clone(), accounts[1].clone());
        let mint = |amount: u32, target: &AssetId| -> InstructionBox {
            Mint::asset_quantity(amount, target.clone()).into()
        };
        let burn =
            |amount: u32| -> InstructionBox { Burn::asset_quantity(amount, payer.clone()).into() };
        if business == fees {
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
            &instructions,
            &decisions,
            &out,
            Round::Fresh,
            10_000,
        )?;
    }
    Ok(())
}
