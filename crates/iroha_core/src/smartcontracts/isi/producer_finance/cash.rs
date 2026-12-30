//! Exact cash legs of a governed facility. An order authorizes no general debit,
//! supply change or transfer permission. The surrounding State transaction owns
//! each movement, its receipt and the new book together.
use iroha_data_model::{
    account::{AccountClass, AccountId},
    asset::AssetId,
    governance::economics::{FundingV1, MandateV1, RefusalV1, frame},
    isi::{Mint, error::InstructionExecutionError as Error},
};
use iroha_primitives::numeric::{Numeric, Quantity};
use mv::storage::StorageReadOnly as _;

use super::book::Book;
use crate::{
    smartcontracts::{
        Execute,
        isi::{asset::isi as asset, helpers::ensure_custody_account},
    },
    state::{
        StateReadOnly as _, StateTransaction, WorldReadOnly as _, WorldTransaction,
        asset_quantity_fields,
    },
};

/// Amounts are exact minor units in the single asset named by the mandate.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Cash {
    Lock(u64),
    Pay(AccountId, u64),
    Issue(AccountId, u64),
    Retire(u64),
}

/// One funding debit by the signer or release by the retained facility.
pub(in crate::smartcontracts::isi) struct VerifiedProducerTransfer {
    source: AssetId,
    destination: AssetId,
    quantity: Quantity,
    signer: AccountId,
}

impl VerifiedProducerTransfer {
    /// Consume the exact debit, credit, quantity and submitting authority once.
    pub(in crate::smartcontracts::isi) fn into_parts(
        self,
    ) -> (AssetId, AssetId, Quantity, AccountId) {
        (self.source, self.destination, self.quantity, self.signer)
    }
}

/// Principal already received into the keyless account. The submitter can
/// never select another asset, holder or amount for this retirement.
pub(in crate::smartcontracts::isi) struct VerifiedProducerBurn {
    source: AssetId,
    quantity: Quantity,
}

impl VerifiedProducerBurn {
    /// Consume the exact paid principal once.
    pub(in crate::smartcontracts::isi) fn into_parts(self) -> (AssetId, Quantity) {
        (self.source, self.quantity)
    }
}

fn custody_key(account: &AccountId) -> String {
    format!(
        "producer-finance/custody/{}",
        hex::encode(account.id_bytes().as_bytes())
    )
}

/// Keep even a retired facility's custody closed to unrelated asset instructions.
pub(in crate::smartcontracts::isi) fn registered(
    world: &WorldTransaction<'_, '_>,
    account: &AccountId,
) -> bool {
    account.class() == AccountClass::Protocol
        && world.economic_records.get(&custody_key(account)).is_some()
}

/// Install the reverse lookup only for an unused, deterministic keyless account.
/// Its exact facility binding survives every successor mandate.
pub(super) fn register(world: &mut WorldTransaction<'_, '_>, m: &MandateV1) -> super::Result<()> {
    m.validate()?;
    let custody = m.custody();
    if m.sequence != 1
        || m.predecessor.is_some()
        || registered(world, &custody)
        || world.accounts.get(&custody).is_some()
        || world.assets_in_account_iter(&custody).next().is_some()
    {
        return Err(RefusalV1::Conflict);
    }
    let asset = AssetId::new(m.currency.asset.clone(), custody.clone());
    let (spec, _) =
        asset_quantity_fields(world, &m.currency.asset).map_err(|_| RefusalV1::Currency)?;
    if spec.scale() != Some(m.currency.scale)
        || world
            .resolve_asset_id_for_current_scope(&asset)
            .map_err(|_| RefusalV1::Currency)?
            != asset
    {
        return Err(RefusalV1::Currency);
    }
    let binding = frame(&m.facility)?;
    world
        .economic_records
        .insert(custody_key(&custody), binding);
    Ok(())
}

fn invalid() -> Error {
    Error::InvariantViolation(
        "producer finance cash leg differs from its governed balance or authority".into(),
    )
}

fn quantity(amount: u64, scale: u32) -> Result<Quantity, Error> {
    let numeric = Numeric::try_new(amount, scale).map_err(|_| invalid())?;
    Quantity::try_from_numeric(numeric).map_err(|_| invalid())
}

fn balance(world: &WorldTransaction<'_, '_>, id: &AssetId) -> Quantity {
    world
        .assets
        .get(id)
        .map_or_else(Quantity::zero, |n| n.as_ref().clone())
}

// Reverse the exact ordered legs from the post-operation book. This detects
// missing, excess and wrong-unit custody before the first monetary effect.
fn opening_balance(closing: u64, legs: &[Cash]) -> Result<u64, Error> {
    legs.iter().rev().try_fold(closing, |amount, leg| {
        match leg {
            Cash::Lock(n) if *n > 0 => amount.checked_sub(*n),
            Cash::Pay(_, n) | Cash::Retire(n) if *n > 0 => amount.checked_add(*n),
            Cash::Issue(_, n) if *n > 0 => Some(amount),
            _ => None,
        }
        .ok_or_else(invalid)
    })
}

/// Reconcile both physical custody and total supply against the cash effects.
/// Errors discard the enclosing transaction, including any earlier leg.
pub(super) fn execute(
    state: &mut StateTransaction<'_, '_>,
    signer: &AccountId,
    book: &Book,
    legs: &[Cash],
) -> Result<(), Error> {
    let m = &book.terms;
    let currency = &m.currency;
    let custody = m.custody();
    let vault = AssetId::new(currency.asset.clone(), custody.clone());
    let record = frame(&m.facility).map_err(|_| invalid())?;
    let (spec, supply) = asset_quantity_fields(&*state.world, &currency.asset)?;
    let mut expected_supply = supply.clone();
    let opening = opening_balance(book.totals.custody, legs)?;
    if signer.class() == AccountClass::Protocol
        || state.network_id().as_bytes() != &m.root
        || spec.scale() != Some(currency.scale)
        || state.world.resolve_asset_id_for_current_scope(&vault)? != vault
        || state.world.economic_records.get(&custody_key(&custody)) != Some(&record)
        || balance(&state.world, &vault) != quantity(opening, currency.scale)?
    {
        return Err(invalid());
    }
    // Ordinary mint supports implicit admission. A facility can pay only an
    // existing participant and cannot recreate a retired supplier. Verify all
    // destinations before creating the vault or mutating a balance.
    for leg in legs {
        if let Cash::Pay(account, _) | Cash::Issue(account, _) = leg {
            state.world.account(account)?;
        }
    }
    if !legs.is_empty() {
        ensure_custody_account(&custody, state)?;
    }
    for leg in legs {
        let (actor, amount) = match leg {
            Cash::Lock(n) | Cash::Retire(n) => (signer, *n),
            Cash::Pay(account, n) | Cash::Issue(account, n) => (account, *n),
        };
        if actor.class() == AccountClass::Protocol {
            return Err(invalid());
        }
        let units = quantity(amount, currency.scale)?;
        let external = AssetId::new(currency.asset.clone(), actor.clone());
        match leg {
            Cash::Lock(_) | Cash::Pay(_, _) => {
                let (source, destination) = if matches!(leg, Cash::Lock(_)) {
                    (external, vault.clone())
                } else {
                    (vault.clone(), external)
                };
                asset::execute_verified_producer_transfer(
                    state,
                    VerifiedProducerTransfer {
                        source,
                        destination,
                        quantity: units,
                        signer: signer.clone(),
                    },
                )?;
            }
            Cash::Issue(_, _) => {
                if m.funding != FundingV1::Productive
                    || signer != &m.manager
                    || state.world.asset_definition(&currency.asset)?.owned_by() != signer
                {
                    return Err(invalid());
                }
                expected_supply = expected_supply.checked_add(&units).map_err(|_| invalid())?;
                Mint::asset_quantity(units, external).execute(signer, state)?;
            }
            Cash::Retire(_) => {
                if m.funding != FundingV1::Productive {
                    return Err(invalid());
                }
                expected_supply = expected_supply.checked_sub(&units).map_err(|_| invalid())?;
                asset::execute_verified_producer_burn(
                    state,
                    VerifiedProducerBurn {
                        source: vault.clone(),
                        quantity: units,
                    },
                )?;
            }
        }
    }
    if balance(&state.world, &vault) != quantity(book.totals.custody, currency.scale)?
        || asset_quantity_fields(&*state.world, &currency.asset)?.1 != &expected_supply
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_crypto::Hash;
    use iroha_data_model::{
        Registrable,
        account::Account,
        asset::{Asset, AssetBalancePolicy, AssetDefinition},
        block::BlockHeader,
        domain::Domain,
        governance::economics::{digest, guidance::PathPolicyV1, sample_mandate},
        isi::{Burn, Transfer},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::numeric::NumericSpec;

    fn fixture(test: impl FnOnce(&mut StateTransaction<'_, '_>, MandateV1)) {
        let mut terms = sample_mandate();
        let manager = &terms.manager;
        let asset = &terms.currency.asset;
        let domain = Domain::new(DomainId::try_new("island", "universal").unwrap()).build(manager);
        let definition = AssetDefinition::new(
            asset.clone(),
            "Shell",
            NumericSpec::fractional(0),
            AssetBalancePolicy::Global,
            None,
        )
        .build(manager);
        let source = AssetId::new(asset.clone(), manager.clone());
        let world = World::with_assets(
            [domain],
            [
                Account::new(manager.clone()).build(manager),
                Account::new(terms.auditor.clone()).build(manager),
            ],
            [definition],
            [Asset::new(source, Quantity::from(1000_u32))],
            [],
        );
        let chain = CertifiedTestChain::start(TestChainConfig::new(world, 0)).unwrap();
        let state = chain.state();
        let header = BlockHeader::new(
            u64::try_from(state.view().height() + 1)
                .unwrap()
                .try_into()
                .unwrap(),
            state.view().latest_block_hash(),
            None,
            1_000,
            0,
        );
        let mut block = state.block(header);
        let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0xD8; Hash::LENGTH]));
        terms.root = *tx.network_id().as_bytes();
        test(&mut tx, terms);
    }

    #[test]
    fn minor_units_and_custody_reverse_only_positive_covered_legs() {
        let recipient = sample_mandate().manager;
        let legs = [
            Cash::Lock(25),
            Cash::Pay(recipient.clone(), 10),
            Cash::Issue(recipient, 35),
            Cash::Retire(15),
        ];
        assert_eq!(opening_balance(9, &legs).unwrap(), 9);
        assert!(opening_balance(0, &[Cash::Lock(1)]).is_err());
        assert!(opening_balance(u64::MAX, &[Cash::Retire(1)]).is_err());
        assert!(opening_balance(1, &[Cash::Lock(0)]).is_err());
        assert_eq!(quantity(125, 2).unwrap().as_numeric().to_string(), "1.25");
        assert!(quantity(1, u32::MAX).is_err());
    }

    #[test]
    fn only_the_exact_vault_can_fund_and_release_existing_money() {
        fixture(|tx, mut m| {
            m.currency.scale = 1;
            assert_eq!(register(&mut tx.world, &m), Err(RefusalV1::Currency));
            m.currency.scale = 0;
            register(&mut tx.world, &m).unwrap();
            assert_eq!(register(&mut tx.world, &m), Err(RefusalV1::Conflict));
            let mut book = Book::new(&m).unwrap();
            let custody = m.custody();
            let vault = AssetId::new(m.currency.asset.clone(), custody.clone());
            let owner = AssetId::new(m.currency.asset.clone(), m.manager.clone());
            let payee = AssetId::new(m.currency.asset.clone(), m.auditor.clone());
            let before = asset_quantity_fields(&*tx.world, &m.currency.asset)
                .unwrap()
                .1
                .clone();
            book.totals.custody = 40;
            assert!(execute(tx, &m.manager, &book, &[Cash::Lock(39)]).is_err());
            execute(tx, &m.manager, &book, &[Cash::Lock(40)]).unwrap();
            assert_eq!(balance(&tx.world, &vault), Quantity::from(40_u32));
            assert_eq!(balance(&tx.world, &owner), Quantity::from(960_u32));
            assert!(
                Mint::asset_quantity(1_u32, vault.clone())
                    .execute(&m.manager, tx)
                    .is_err()
            );
            assert!(
                Burn::asset_quantity(1_u32, vault.clone())
                    .execute(&m.manager, tx)
                    .is_err()
            );
            assert!(
                Transfer::asset_quantity(owner.clone(), 1_u32, custody.clone())
                    .execute(&m.manager, tx)
                    .is_err()
            );
            assert!(
                Transfer::asset_quantity(vault.clone(), 1_u32, m.manager.clone())
                    .execute(&custody, tx)
                    .is_err()
            );
            assert!(
                asset::remove_account_asset_with_quantity_candidate(tx, &m.manager, &vault)
                    .is_err()
            );
            assert!(execute(tx, &m.manager, &book, &[Cash::Issue(m.auditor.clone(), 1)]).is_err());
            book.totals.custody = 30;
            assert!(execute(tx, &m.manager, &book, &[Cash::Retire(10)]).is_err());
            execute(tx, &m.manager, &book, &[Cash::Pay(m.auditor.clone(), 10)]).unwrap();
            assert_eq!(balance(&tx.world, &vault), Quantity::from(30_u32));
            assert_eq!(balance(&tx.world, &payee), Quantity::from(10_u32));
            assert_eq!(
                asset_quantity_fields(&*tx.world, &m.currency.asset)
                    .unwrap()
                    .1,
                &before
            );
        });
    }

    #[test]
    fn productive_supply_needs_issuer_authority_and_real_principal() {
        fixture(|tx, mut m| {
            m.funding = FundingV1::Productive;
            m.limits.gross_issue = 1000;
            m.limits.period_issue = 500;
            m.path = Some(PathPolicyV1 {
                publisher: digest(&m.publisher).unwrap(),
                units: [2; 32],
                target: 1150,
                coefficient_bp: 10_000,
                floor_bp: 100,
                cap_bp: 3000,
                living_ceiling_bp: 400,
                average_ceiling_bp: 200,
                loss_ceiling_bp: 1000,
                band_bp: 100,
                cut_bp: 5000,
                brake_start_bp: 200,
                pause_bp: 1000,
                coverage_target_bp: Some(10_000),
                minimum_depth: 1,
            });
            register(&mut tx.world, &m).unwrap();
            let mut book = Book::new(&m).unwrap();
            let vault = AssetId::new(m.currency.asset.clone(), m.custody());
            let payee = AssetId::new(m.currency.asset.clone(), m.auditor.clone());
            let before = asset_quantity_fields(&*tx.world, &m.currency.asset)
                .unwrap()
                .1
                .clone();
            let issue = [Cash::Issue(m.auditor.clone(), 15)];
            book.totals.issued = 15;
            book.totals.released = 15;
            let absent = &m.publisher;
            assert!(tx.world.account(absent).is_err());
            assert!(execute(tx, &m.manager, &book, &[Cash::Issue(absent.clone(), 15)]).is_err());
            assert!(tx.world.account(absent).is_err());
            assert!(tx.world.account(vault.account()).is_err());
            assert!(
                balance(
                    &tx.world,
                    &AssetId::new(m.currency.asset.clone(), absent.clone())
                )
                .is_zero()
            );
            assert_eq!(
                asset_quantity_fields(&*tx.world, &m.currency.asset)
                    .unwrap()
                    .1,
                &before
            );
            assert!(execute(tx, &m.auditor, &book, &issue).is_err());
            let mut delegated = book.clone();
            std::mem::swap(&mut delegated.terms.manager, &mut delegated.terms.auditor);
            assert!(execute(tx, &m.auditor, &delegated, &issue).is_err());
            execute(tx, &m.manager, &book, &issue).unwrap();
            assert_eq!(balance(&tx.world, &payee), Quantity::from(15_u32));
            assert_eq!(
                asset_quantity_fields(&*tx.world, &m.currency.asset)
                    .unwrap()
                    .1,
                &before.checked_add(&Quantity::from(15_u32)).unwrap()
            );
            book.totals.retired = 15;
            assert!(execute(tx, &m.auditor, &book, &[Cash::Retire(15)]).is_err());
            execute(tx, &m.auditor, &book, &[Cash::Lock(15), Cash::Retire(15)]).unwrap();
            assert!(balance(&tx.world, &payee).is_zero());
            assert!(balance(&tx.world, &vault).is_zero());
            assert_eq!(
                asset_quantity_fields(&*tx.world, &m.currency.asset)
                    .unwrap()
                    .1,
                &before
            );
        });
    }
}
