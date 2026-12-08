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
) {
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
        Mint::asset_quantity(1000u32, AssetId::new(business.clone(), accounts[0].clone())).into(),
    );
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    business: &AssetDefinitionId,
    fees: &AssetDefinitionId,
    root: &Path,
) -> Result<()> {
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let payer = AssetId::new(business.clone(), accounts[0].clone());
    let transfer = |amount: u32| -> InstructionBox {
        Transfer::asset_quantity(payer.clone(), amount, accounts[1].clone()).into()
    };
    for (name, instructions, decisions) in [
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
    ] {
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
