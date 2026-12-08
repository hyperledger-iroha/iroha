//! Exercise stock metadata authorization, typed replacement and retained fees on one chain.
use super::*;
use iroha_data_model::{
    ValidationFail, block::execution_output::TransactionRejectionRef,
    isi::error::InstructionExecutionError, transaction::error::TransactionRejectionReason,
};

pub(super) fn foreign(reason: TransactionRejectionRef<'_>) -> bool {
    matches!(reason,TransactionRejectionRef::Baseline(TransactionRejectionReason::Validation(
        ValidationFail::NotPermitted(text))) if text=="authority cannot modify this metadata")
}

pub(super) fn native_key(reason: TransactionRejectionRef<'_>) -> bool {
    matches!(reason,TransactionRejectionRef::Baseline(TransactionRejectionReason::Validation(
        ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(text))))
        if &**text=="account metadata key `contract_deploy_nonce` is reserved for native contract deployment state")
}

fn values(
    chain: &CertifiedTestChain,
    accounts: &[AccountId; 2],
    out: &Path,
    phase: &str,
) -> Result<()> {
    let state = chain.state();
    let world = state.world_view();
    for (index, id) in accounts.iter().enumerate() {
        let value = world.accounts().get(id).ok_or("original account missing")?;
        fs::write(
            out.join(format!("account-{phase}-{index}.bare")),
            norito::codec::encode_adaptive(value),
        )?;
    }
    Ok(())
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    base: &Path,
) -> Result<()> {
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let set = |i: usize, key: &str, value: u64| -> InstructionBox {
        SetKeyValue::account(
            accounts[i].clone(),
            key.parse().unwrap(),
            iroha_primitives::json::Json::new(value),
        )
        .into()
    };
    for (name, instructions, decisions) in [
        ("first-key", vec![vec![set(0, "level", 1)]], vec![1]),
        (
            "replace-and-deny",
            vec![vec![set(0, "level", 23)], vec![set(1, "level", 77)]],
            vec![1, 133],
        ),
        (
            "rollback-and-insert",
            vec![
                vec![set(0, "tier", 5), set(1, "level", 99)],
                vec![set(0, "class", 42)],
            ],
            vec![133, 1],
        ),
        (
            "reserved",
            vec![vec![set(0, "contract_deploy_nonce", 7)]],
            vec![134],
        ),
    ] {
        let out = base.join(name);
        fs::create_dir_all(&out)?;
        fs::copy(base.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
        values(chain, &accounts, &out, "before")?;
        capture_height(
            chain,
            keys,
            id,
            &instructions,
            &decisions,
            &out,
            Round::Fresh,
            100_000,
        )?;
        values(chain, &accounts, &out, "after")?;
    }
    Ok(())
}

pub(super) fn delegated(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    root: &Path,
) -> Result<()> {
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    for (name, key, n) in [
        ("delegated", "rank", 3u64),
        ("delegated-replace", "rank", 5),
    ] {
        let out = root.join(name);
        fs::create_dir_all(&out)?;
        fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
        values(chain, &accounts, &out, "before")?;
        let write = SetKeyValue::account(
            accounts[1].clone(),
            key.parse()?,
            iroha_primitives::json::Json::new(n),
        );
        capture_height(
            chain,
            keys,
            id,
            &[vec![write.into()]],
            &[1],
            &out,
            Round::Fresh,
            100_000,
        )?;
        values(chain, &accounts, &out, "after")?;
    }
    Ok(())
}
