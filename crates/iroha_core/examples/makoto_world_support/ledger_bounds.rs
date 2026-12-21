//! Blocks at the account boundaries of the peer's paged account changes: one
//! block registers 1,100 accounts; one transaction grants to 129 accounts beside
//! a duplicate grant and a revocation of a missing token; blocks grant to exactly
//! 511, 512, 513 and 1,024 accounts; blocks register N accounts and grant to each
//! (N = 127, 128, 129, 255, 256, 257), alone and beside a domain removal; 300
//! accounts are registered with metadata and then granted to; 257 holders lose
//! the tokens that name a removed account; a rejected transaction touching 200
//! accounts precedes a committed one touching 50 of them; an account is removed
//! and registered again in one block; five grants of 250 KiB take the direct sets
//! past 1 MiB before revocations and the holder's removal; and the last block
//! removes two domains, which the peer does not execute (one per block).
use super::*;
use iroha_data_model::{domain::Domain, isi::Revoke, permission::Permission};
use iroha_executor_data_model::permission::{
    account::{CanModifyAccountMetadata, CanUnregisterAccount},
    asset::{CanMintAssetToAccount, CanTransferAsset},
    domain::CanUnregisterDomain,
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::json::Json;
use std::time::Instant;

/// Accounts one block registers; later blocks grant to them.
const REGISTERED: u16 = 1100;
/// Register-and-grant block sizes around one and two pages of 128 two-claim slots.
const SIZES: [u16; 6] = [127, 128, 129, 255, 256, 257];
/// Domains registered in genesis: six for the register-and-grant blocks, two for the last.
const DOMAINS: u8 = 8;
/// Bytes of padding in each large token.
const LARGE: usize = 250 * 1024;

/// Account `index` of group `group`: group 1 is registered in one block, groups 2 to
/// 13 by the register-and-grant blocks and group 14 with metadata.
pub(super) fn member(group: u8, index: u16) -> AccountId {
    let key = KeyPair::from_seed(
        vec![122, group, (index >> 8) as u8, index as u8],
        Algorithm::Ed25519,
    );
    AccountId::new(key.public_key().clone())
}

/// Removable accounts registered in genesis: 2 is removed with 257 holders, 3 is
/// removed and registered again, 4 holds the large tokens.
pub(super) fn removable(index: u8) -> AccountId {
    let key = KeyPair::from_seed(vec![123, index], Algorithm::Ed25519);
    AccountId::new(key.public_key().clone())
}

fn domain_id(index: u8) -> DomainId {
    DomainId::parse_fully_qualified(&format!("bounds{index}.universal")).expect("valid domain")
}

/// Register the removable accounts and domains; accounts[0] may unregister each.
pub(super) fn genesis(cfg: &mut TestChainConfig, granted: &mut Vec<Permission>) {
    for index in 2..=4 {
        cfg.genesis_instructions
            .push(Register::account(Account::new(removable(index))).into());
        granted.push(
            CanUnregisterAccount {
                account: removable(index),
            }
            .into(),
        );
    }
    for index in 1..=DOMAINS {
        cfg.genesis_instructions
            .push(Register::domain(Domain::new(domain_id(index))).into());
        granted.push(
            CanUnregisterDomain {
                domain: domain_id(index),
            }
            .into(),
        );
    }
}

/// `CanTransferAsset` for an unregistered definition numbered by `index` and `salt`,
/// held by `owner`; the owner may grant it.
fn token(owner: &AccountId, index: u16, salt: u8) -> Result<Permission> {
    let mut uuid = [salt; 16];
    uuid[0] = 0xd3;
    uuid[1] = (index >> 8) as u8;
    uuid[2] = index as u8;
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Ok(CanTransferAsset {
        asset: AssetId::new(AssetDefinitionId::from_uuid_bytes(uuid)?, owner.clone()),
    }
    .into())
}

/// `CanModifyAccountMetadata` for `account` padded with `LARGE` copies of `fill`.
fn large_token(account: &AccountId, fill: char) -> Result<Permission> {
    let base: Permission = CanModifyAccountMetadata {
        account: account.clone(),
    }
    .into();
    let text = base.payload().get();
    let body = text.strip_suffix('}').ok_or("payload is an object")?;
    let padded = format!(
        "{body},\"padding\":\"{}\"}}",
        fill.to_string().repeat(LARGE)
    );
    Ok(Permission::new(
        base.name().parse()?,
        Json::from_raw_json(padded)?,
    ))
}

/// Split instructions into transactions of at most `size` by signer 0.
fn batches(instructions: Vec<InstructionBox>, size: usize) -> Vec<(usize, Vec<InstructionBox>)> {
    instructions
        .chunks(size)
        .map(|chunk| (0, chunk.to_vec()))
        .collect()
}

pub(super) fn cases(
    chain: &mut CertifiedTestChain,
    accounts: &[AccountId; 2],
    business: &AssetDefinitionId,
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
    // Rust's time for a whole capture (execution, validation, commit and fixture writing).
    let timed = |chain: &mut CertifiedTestChain,
                 name: &str,
                 signed: Vec<(usize, Vec<InstructionBox>)>,
                 codes: &[u8]|
     -> Result<()> {
        let start = Instant::now();
        publish(chain, name, signed, codes)?;
        let elapsed = start.elapsed().as_millis();
        fs::write(
            root.join(name).join("rust-capture-ms.txt"),
            format!("{elapsed}\n"),
        )?;
        Ok(())
    };
    let registered = (0..REGISTERED)
        .map(|i| Register::account(Account::new(member(1, i))).into())
        .collect::<Vec<InstructionBox>>();
    let count = registered.len().div_ceil(220);
    timed(
        chain,
        "bounds-register",
        batches(registered, 220),
        &vec![1; count],
    )?;

    let one = (0..129)
        .map(|i| Ok(grant(token(&accounts[0], i, 11)?, &member(1, i))))
        .collect::<Result<Vec<_>>>()?;
    publish(
        chain,
        "bounds-129",
        vec![
            (0, one),
            (0, vec![grant(token(&accounts[0], 0, 11)?, &member(1, 0))]),
            (0, vec![revoke(token(&accounts[0], 0, 12)?, &member(1, 0))]),
        ],
        &[1, 139, 140],
    )?;

    for (k, n) in [511u16, 512, 513, 1024].into_iter().enumerate() {
        let wide = (0..n)
            .map(|i| Ok(grant(token(&accounts[0], i, 20 + k as u8)?, &member(1, i))))
            .collect::<Result<Vec<_>>>()?;
        let count = wide.len().div_ceil(256);
        publish(
            chain,
            &format!("bounds-{n}"),
            batches(wide, 256),
            &vec![1; count],
        )?;
    }

    for (k, n) in SIZES.into_iter().chain(SIZES).enumerate() {
        let group = 2 + k as u8;
        let mut paired = Vec::new();
        for i in 0..n {
            paired.push(Register::account(Account::new(member(group, i))).into());
            paired.push(grant(
                token(&accounts[0], i, 30 + k as u8)?,
                &member(group, i),
            ));
        }
        let mut signed = vec![(0, paired)];
        let name = if k < SIZES.len() {
            format!("bounds-pair-{n}")
        } else {
            signed.push((
                0,
                vec![Unregister::domain(domain_id((k - SIZES.len() + 1) as u8)).into()],
            ));
            format!("bounds-pair-{n}-domain")
        };
        let codes = vec![1; signed.len()];
        publish(chain, &name, signed, &codes)?;
    }

    let described = (0..300u16)
        .map(|i| -> Result<InstructionBox> {
            let mut details = Metadata::default();
            details.insert("tier".parse()?, Json::new(u32::from(i)));
            Ok(Register::account(Account::new(member(14, i)).with_metadata(details)).into())
        })
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "bounds-metadata", vec![(0, described)], &[1])?;
    let described = (0..300)
        .map(|i| Ok(grant(token(&accounts[0], i, 50)?, &member(14, i))))
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "bounds-metadata-grant", vec![(0, described)], &[1])?;

    let mint = CanMintAssetToAccount {
        asset_definition: business.clone(),
        account: removable(2),
    };
    let holders = (0..257)
        .map(|i| grant(mint.clone().into(), &member(1, i)))
        .collect::<Vec<_>>();
    publish(chain, "bounds-holders-257", vec![(0, holders)], &[1])?;
    timed(
        chain,
        "bounds-remove-257",
        vec![(0, vec![Unregister::account(removable(2)).into()])],
        &[1],
    )?;

    // The rejected transaction's 200 grants roll back, so the next one's 50 are new.
    let mut failed = (0..200)
        .map(|i| Ok(grant(token(&accounts[0], i, 60)?, &member(1, i))))
        .collect::<Result<Vec<_>>>()?;
    failed.push(grant(token(&accounts[0], 0, 60)?, &member(1, 0)));
    let kept = (0..50)
        .map(|i| Ok(grant(token(&accounts[0], i, 60)?, &member(1, i))))
        .collect::<Result<Vec<_>>>()?;
    publish(
        chain,
        "bounds-rollback",
        vec![(0, failed), (0, kept)],
        &[139, 1],
    )?;

    publish(
        chain,
        "bounds-recreate",
        vec![
            (0, vec![Unregister::account(removable(3)).into()]),
            (
                0,
                vec![Register::account(Account::new(removable(3))).into()],
            ),
        ],
        &[1, 1],
    )?;

    let fills = ['a', 'b', 'c', 'd', 'e'];
    let large = fills
        .iter()
        .map(|fill| {
            Ok((
                1,
                vec![grant(large_token(&accounts[1], *fill)?, &removable(4))],
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    publish(chain, "bounds-large", large, &[1; 5])?;
    timed(
        chain,
        "bounds-large-remove",
        vec![
            (
                1,
                vec![revoke(large_token(&accounts[1], 'a')?, &removable(4))],
            ),
            (
                1,
                vec![revoke(large_token(&accounts[1], 'b')?, &removable(4))],
            ),
            (0, vec![Unregister::account(removable(4)).into()]),
        ],
        &[1, 1, 1],
    )?;

    // Rust commits both removals; the peer removes at most one domain per block.
    publish(
        chain,
        "bounds-domains",
        vec![
            (0, vec![Unregister::domain(domain_id(DOMAINS - 1)).into()]),
            (0, vec![Unregister::domain(domain_id(DOMAINS)).into()]),
        ],
        &[1, 1],
    )
}

#[test]
fn batches_keep_each_registered_account_once_at_page_boundaries() {
    let entries = (0..257)
        .map(|i| Register::account(Account::new(member(14, i))).into())
        .collect::<Vec<InstructionBox>>();
    let groups = batches(entries.clone(), 128);
    assert_eq!(
        groups
            .iter()
            .map(|(_, batch)| batch.len())
            .collect::<Vec<_>>(),
        [128, 128, 1]
    );
    assert_eq!(
        groups
            .into_iter()
            .flat_map(|(_, batch)| batch)
            .collect::<Vec<_>>(),
        entries
    );
}
