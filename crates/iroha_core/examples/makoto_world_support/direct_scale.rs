//! Direct permission sets larger than any fixed buffer: one account receives
//! 150 `CanTransferAsset` tokens in one transaction and a single token above
//! 16 KiB, tokens repeat and go missing, most are revoked, and removing an
//! account clears the tokens that name it from many holders' sets. One block
//! registers 1,000 accounts, one transaction grants to 129 of them and one
//! block grants to all 1,000, past the peer's former bound of 128 accounts per
//! block and past the 512 claims of one World update.
use super::*;
use iroha_data_model::{isi::Revoke, permission::Permission};
use iroha_executor_data_model::permission::{
    account::CanModifyAccountMetadata,
    asset::{CanBurnAsset, CanMintAssetToAccount, CanTransferAsset},
};
use iroha_primitives::json::Json;

/// Holders that receive tokens naming the removed account.
pub(super) const HOLDERS: u8 = 40;
/// Tokens granted to one account in a single transaction.
const MANY: u8 = 150;
/// Accounts registered in one block and granted to in one block.
const WIDE: u16 = 1000;
/// Grant targets of one transaction, one more than the peer's former bound.
const WIDE_ONE: u16 = 129;

pub(super) fn wide(index: u16) -> AccountId {
    let key = KeyPair::from_seed(
        vec![121, (index >> 8) as u8, index as u8],
        Algorithm::Ed25519,
    );
    AccountId::new(key.public_key().clone())
}

fn wide_token(owner: &AccountId, index: u16, salt: u8) -> Result<Permission> {
    let mut uuid = [salt; 16];
    uuid[0] = 0xd2;
    uuid[1] = (index >> 8) as u8;
    uuid[2] = index as u8;
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Ok(CanTransferAsset {
        asset: AssetId::new(AssetDefinitionId::from_uuid_bytes(uuid)?, owner.clone()),
    }
    .into())
}

pub(super) fn holder(index: u8) -> AccountId {
    let key = KeyPair::from_seed(vec![120, index], Algorithm::Ed25519);
    AccountId::new(key.public_key().clone())
}

/// Register the holders in genesis.
pub(super) fn genesis(cfg: &mut TestChainConfig) {
    for index in 0..HOLDERS {
        cfg.genesis_instructions
            .push(Register::account(Account::new(holder(index))).into());
    }
}

fn definition(index: u8) -> Result<AssetDefinitionId> {
    // Distinct from the business (5) and fee definitions; none is registered.
    let mut uuid = [index; 16];
    uuid[0] = 0xd1;
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Ok(AssetDefinitionId::from_uuid_bytes(uuid)?)
}

fn transfer_token(owner: &AccountId, index: u8) -> Result<Permission> {
    Ok(CanTransferAsset {
        asset: AssetId::new(definition(index)?, owner.clone()),
    }
    .into())
}

/// `CanModifyAccountMetadata` for `account` with an extra member that makes the
/// stored token larger than 16 KiB. The Initial executor stores this token as
/// written: its typed decoding admits unknown members.
fn large_token(account: &AccountId) -> Result<Permission> {
    let base: Permission = CanModifyAccountMetadata {
        account: account.clone(),
    }
    .into();
    let text = base.payload().get();
    let body = text.strip_suffix('}').ok_or("payload is an object")?;
    let padded = format!("{body},\"padding\":\"{}\"}}", "x".repeat(17_000));
    Ok(Permission::new(
        base.name().parse()?,
        Json::from_raw_json(padded)?,
    ))
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    accounts: &[AccountId; 2],
    business: &AssetDefinitionId,
    removed: &AccountId,
    root: &Path,
    publish: impl Fn(
        &mut CertifiedTestChain,
        &str,
        Vec<(usize, Vec<InstructionBox>)>,
        &[u8],
    ) -> Result<()>,
) -> Result<()> {
    use iroha_data_model::isi::Unregister;
    let grant = |token: Permission, to: &AccountId| -> InstructionBox {
        Grant::account_permission(token, to.clone()).into()
    };
    let revoke = |token: Permission, from: &AccountId| -> InstructionBox {
        Revoke::account_permission(token, from.clone()).into()
    };
    let many = (0..MANY)
        .map(|i| Ok(grant(transfer_token(&accounts[0], i)?, &accounts[1])))
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "direct-many", vec![(0, many)], &[1])?;
    let large = large_token(&accounts[1])?;
    assert!(large.payload().get().len() > 16_384);
    publish(
        chain,
        "direct-large",
        vec![
            (1, vec![grant(large.clone(), &accounts[0])]),
            (
                0,
                vec![grant(transfer_token(&accounts[0], 7)?, &accounts[1])],
            ),
            (
                0,
                vec![revoke(transfer_token(&accounts[0], MANY)?, &accounts[1])],
            ),
            (1, vec![grant(large.clone(), &accounts[0])]),
        ],
        &[1, 139, 140, 139],
    )?;
    let revoked = (0..100)
        .map(|i| Ok(revoke(transfer_token(&accounts[0], i)?, &accounts[1])))
        .collect::<Result<Vec<_>>>()?;
    publish(
        chain,
        "direct-revoke",
        vec![(0, revoked), (1, vec![revoke(large, &accounts[0])])],
        &[1, 1],
    )?;
    let registered = (0..4u16)
        .map(|t| {
            (
                0,
                (t * 250..(t + 1) * 250)
                    .map(|i| Register::account(Account::new(wide(i))).into())
                    .collect::<Vec<InstructionBox>>(),
            )
        })
        .collect::<Vec<_>>();
    publish(chain, "wide-register", registered, &[1, 1, 1, 1])?;
    let one = (0..WIDE_ONE)
        .map(|i| Ok(grant(wide_token(&accounts[0], i, 1)?, &wide(i))))
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "wide-grant", vec![(0, one)], &[1])?;
    let block = (0..8u16)
        .map(|t| {
            Ok((
                0,
                (t * 125..(t + 1) * 125)
                    .map(|i| Ok(grant(wide_token(&accounts[0], i, 2)?, &wide(i))))
                    .collect::<Result<Vec<_>>>()?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "wide-block", block, &[1; 8])?;
    let mint = || -> Permission {
        CanMintAssetToAccount {
            asset_definition: business.clone(),
            account: removed.clone(),
        }
        .into()
    };
    let burn = || -> Permission {
        CanBurnAsset {
            asset: AssetId::new(business.clone(), removed.clone()),
        }
        .into()
    };
    let mut holders = Vec::new();
    for index in 0..HOLDERS {
        holders.push(grant(mint(), &holder(index)));
        holders.push(grant(burn(), &holder(index)));
    }
    holders.push(grant(mint(), &accounts[1]));
    // Removing the account then cleans more holders than one World update takes.
    for index in 0..WIDE {
        holders.push(grant(mint(), &wide(index)));
    }
    publish(chain, "direct-holders", vec![(0, holders)], &[1])?;
    // Rust's time for the whole capture (execution, validation, commit and fixture writing).
    let start = std::time::Instant::now();
    publish(
        chain,
        "direct-remove",
        vec![(0, vec![Unregister::account(removed.clone()).into()])],
        &[1],
    )?;
    let elapsed = start.elapsed().as_millis();
    fs::write(
        root.join("direct-remove").join("rust-capture-ms.txt"),
        format!("{elapsed}\n"),
    )?;
    let rest = (100..MANY)
        .map(|i| Ok(revoke(transfer_token(&accounts[0], i)?, &accounts[1])))
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "direct-empty", vec![(0, rest)], &[1])?;
    // Refusals whose committed text holds non-ASCII characters: Rust 1.95 and
    // 1.99.1 print U+FF9E differently, and every compiler prints U+00E9 raw.
    let refused = |text: &str| -> Result<InstructionBox> {
        Ok(grant(
            Permission::new(
                "CanTransferAsset".parse()?,
                Json::from_raw_json(text.to_owned())?,
            ),
            &accounts[1],
        ))
    };
    publish(
        chain,
        "text-payloads",
        vec![
            (0, vec![refused("{\"a\":\"\u{e9}\",\"asset\":5}")?]),
            (0, vec![refused("{\"a\":\"\u{ff9e}\",\"asset\":5}")?]),
            (0, vec![refused("{\"a\":\"\u{3164}\\u0027\",\"asset\":5}")?]),
        ],
        &[169, 169, 169],
    )?;
    // An authorized upgrade whose bytecode does not load commits the migration's
    // message chain. The peer does not execute upgrades and must stop here.
    let malformed = iroha_data_model::executor::Executor::new(
        iroha_data_model::transaction::IvmBytecode::from_compiled(vec![0xde, 0xad, 0xbe, 0xef]),
    );
    publish(
        chain,
        "text-upgrade",
        vec![(
            0,
            vec![iroha_data_model::isi::Upgrade::executor(malformed).into()],
        )],
        &[190],
    )
}

#[test]
fn permission_targets_and_wide_indices_are_distinct() -> Result<()> {
    assert_ne!(wide(0), wide(256));
    assert_ne!(wide(0), holder(0));
    let owner = holder(0);
    assert_ne!(wide_token(&owner, 0, 1)?, wide_token(&owner, 256, 1)?);
    assert_ne!(wide_token(&owner, 0, 1)?, wide_token(&owner, 0, 2)?);
    assert_ne!(transfer_token(&owner, 0)?, wide_token(&owner, 0, 1)?);
    assert!(large_token(&owner)?.payload().get().len() > 16 * 1024);
    Ok(())
}
