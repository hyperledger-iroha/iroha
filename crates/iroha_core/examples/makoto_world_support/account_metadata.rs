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

pub(super) fn removal_denied(reason: TransactionRejectionRef<'_>) -> bool {
    matches!(reason, TransactionRejectionRef::Baseline(TransactionRejectionReason::Validation(
        ValidationFail::NotPermitted(text))) if text == "authority cannot remove this metadata")
}

pub(super) fn missing_key(reason: TransactionRejectionRef<'_>) -> bool {
    matches!(
        reason,
        TransactionRejectionRef::Baseline(TransactionRejectionReason::Validation(
            ValidationFail::InstructionFailed(InstructionExecutionError::Find(
                iroha_data_model::query::error::FindError::MetadataKey(_)
            ))
        ))
    )
}

pub(super) fn removals(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    root: &Path,
) -> Result<()> {
    let owners = keys
        .each_ref()
        .map(|kp| AccountId::new(kp.public_key().clone()));
    let third = AccountId::new(
        KeyPair::from_seed(vec![46; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let set = |who: &AccountId, k: &str, v: &str| -> InstructionBox {
        SetKeyValue::account(
            who.clone(),
            k.parse().unwrap(),
            iroha_primitives::json::Json::new(v),
        )
        .into()
    };
    let del = |who: &AccountId, k: &str| -> InstructionBox {
        RemoveKeyValue::account(who.clone(), k.parse().unwrap()).into()
    };
    for (name, instructions, decisions) in [
        (
            "seed",
            vec![
                vec![
                    set(&owners[0], "alpha", "original"),
                    set(&owners[0], "keep", "other"),
                ],
                vec![set(&owners[1], "rank", "delegated")],
            ],
            vec![1, 1],
        ),
        (
            "delegated-and-denied",
            vec![vec![del(&owners[1], "rank")], vec![del(&third, "rank")]],
            vec![1, 135],
        ),
        (
            "rollback-and-remove",
            vec![
                vec![del(&owners[0], "alpha"), del(&owners[0], "missing")],
                vec![del(&owners[0], "alpha")],
            ],
            vec![136, 1],
        ),
        (
            "missing-and-reserved",
            vec![
                vec![del(&owners[0], "alpha")],
                vec![del(&owners[0], "contract_deploy_nonce")],
            ],
            vec![136, 134],
        ),
        (
            "set-remove",
            vec![vec![
                set(&owners[0], "keep", "replacement"),
                del(&owners[0], "keep"),
            ]],
            vec![1],
        ),
    ] {
        let out = root.join(name);
        fs::create_dir_all(&out)?;
        fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
        values(chain, &owners, &out, "before")?;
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
        values(chain, &owners, &out, "after")?;
    }
    Ok(())
}
