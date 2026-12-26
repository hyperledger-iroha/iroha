//! Reconcile both entrants, the unrelated fee payer and the session reserve
//! with the actual fee receipts and the certified World at the same PQ tip.
use super::*;
use iroha_data_model::{
    asset::{
        AssetTransferAvailability::{Disabled, Enabled},
        AssetValue,
    },
    isi::SetAssetTransferAvailability,
    sumeragi_finality::WorldStateSnapshotV1,
};
use iroha_executor_data_model::permission::asset::CanSetAssetTransferAvailability;

#[path = "custody/rollout.rs"]
mod rollout;

/// Both drivers commit the same nonzero XOR amount in the signed join terms.
pub(super) const STAKE: u32 = 3;
/// The canonical race has two entrants and exactly one winner at slot zero.
pub(super) const PRIZE: u32 = 2 * STAKE;

/// Append the restriction after minting. Delegate availability control for
/// the winner and this one test asset to a separate operator.
pub(super) fn builder(
    accounts: &[AccountId; 3],
    operator: Option<&AccountId>,
    bystander: Option<&AccountId>,
) -> Result<NetworkBuilder> {
    let mut funded = accounts.to_vec();
    if let Some(id) = bystander {
        ensure!(
            !funded.contains(id),
            "expected an independent Stock bystander"
        );
        funded.push(id.clone());
    }
    let Some(operator) = operator else {
        return game_network_builder(&funded);
    };
    ensure!(
        !funded.contains(operator),
        "Stock operator must be independent"
    );
    funded.push(operator.clone());
    let asset: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    let restrict = SetAssetTransferAvailability::new(
        accounts[0].clone(),
        asset.clone(),
        0,
        Disabled,
        Enabled,
        None,
    );
    let control = Grant::account_permission(
        CanSetAssetTransferAvailability {
            account: accounts[0].clone(),
            asset_definition: asset,
        },
        operator.clone(),
    );
    Ok(game_network_builder(&funded)?
        .with_genesis_post_bootstrap_isi(vec![restrict.into(), control.into()]))
}

/// Restore delivery after the relayer has settled the immutable award.
pub(super) fn enable(session: &ReplayGameSessionV1) -> SetAssetTransferAvailability {
    SetAssetTransferAvailability::new(
        session.participants[0].account.clone(),
        session.asset_definition.clone(),
        1,
        Enabled,
        Enabled,
        None,
    )
}

/// Track fee debits separately so that an award cannot be mistaken for a
/// returned fee or an unspent limit. All funded accounts receive identical
/// balances from `game_network_builder` and no further minting.
pub(super) struct Balances {
    pub(super) pricing: Pricing,
    accounts: [AccountId; 3],
    operator: Option<AccountId>,
    bystander: Option<AccountId>,
    after_fees: [Quantity; 5],
    charges: [usize; 5],
}

impl Balances {
    pub(super) fn new(
        accounts: [AccountId; 3],
        operator: Option<AccountId>,
        bystander: Option<AccountId>,
        pricing: Pricing,
    ) -> Self {
        Self {
            pricing,
            accounts,
            operator,
            bystander,
            after_fees: std::array::from_fn(|_| Quantity::from(1_000_000_u32)),
            charges: [0; 5],
        }
    }

    fn payers(&self) -> impl Iterator<Item = (usize, &AccountId)> {
        self.accounts
            .iter()
            .enumerate()
            .chain(self.operator.iter().map(|owner| (3, owner)))
            .chain(self.bystander.iter().map(|owner| (4, owner)))
    }

    /// Apply fees only from blocks which have passed both finality checks.
    pub(super) fn charge(&mut self, block: &SignedBlock) -> Result<()> {
        let height = block.header().height().get();
        for (index, entry) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(input) = entry else {
                return Err(eyre!("unexpected fixture transaction at height {height}"));
            };
            let payer = self
                .payers()
                .find_map(|(slot, id)| (id == input.authority()).then_some(slot))
                .ok_or_else(|| eyre!("unexpected Stock payer at height {height}"))?;
            assert_paid_game_transaction(block, input)?;
            let (_, output) = block
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| eyre!("missing Stock output at height {height}"))?;
            let fee = output
                .result
                .nexus_fee_receipt()
                .ok_or_else(|| eyre!("missing Stock fee at height {height}"))?;
            fee.validate_for_network_input(entry, height)
                .map_err(|error| eyre!(error))?;
            self.pricing.check(&fee.fee_amount)?;
            if self.pricing == Pricing::OneXor {
                eprintln!(
                    "Stock fee height={height} slot={payer} charged={}",
                    fee.fee_amount
                );
            }
            self.after_fees[payer] = self.after_fees[payer].checked_sub(&fee.fee_amount)?;
            self.charges[payer] += 1;
        }
        Ok(())
    }

    /// Reconstruct balances independently of the session's recorded awards.
    /// A paid claim alone does not prove the intended account was credited.
    pub(super) fn verify(
        &self,
        verifier: &SumeragiPqVerifierV1,
        proof: &SumeragiFinalityProof,
        membership: &StockMembershipV1,
        session: &ReplayGameSessionV1,
    ) -> Result<()> {
        // Slot zero pays to open, join, start and checkpoint. Slot one only
        // joins. The relayer pays for settlement and any subsequent claim.
        // Restoring delivery alone must leave the award in custody.
        // A restart can include one separately paid, unrelated block
        // after the terminal checkpoint and before review.
        let activity = usize::from(self.bystander.is_some());
        let race_height = proof
            .height()
            .checked_sub(u64::try_from(activity)?)
            .ok_or_else(|| eyre!("invalid Stock audit height"))?;
        let (paid, [host, guest, relay, operator]) =
            match (&session.phase, self.operator.is_some(), race_height) {
                (GamePhaseV1::Lobby, false, 2) => (false, [1, 0, 0, 0]),
                (GamePhaseV1::Lobby, false, 3) => (false, [2, 0, 0, 0]),
                (GamePhaseV1::Lobby, false, 4) => (false, [2, 1, 0, 0]),
                (GamePhaseV1::Playing, false, 5) => (false, [3, 1, 0, 0]),
                (GamePhaseV1::AwaitingProof, _, 6) => (false, [4, 1, 0, 0]),
                (GamePhaseV1::Settled, false, 7) => (true, [4, 1, 1, 0]),
                (GamePhaseV1::Settled, true, 7) => (false, [4, 1, 1, 0]),
                (GamePhaseV1::Settled, true, 8) => (false, [4, 1, 1, 1]),
                (GamePhaseV1::Settled, true, 9) => (true, [4, 1, 2, 1]),
                _ => return Err(eyre!("unexpected Stock audit at height {}", proof.height())),
            };
        ensure!(
            self.charges == [host, guest, relay, operator, activity],
            "unexpected Stock fee counts {:?}",
            self.charges
        );
        ensure!(
            session.participants.len()
                == if session.phase == GamePhaseV1::Lobby {
                    usize::try_from(proof.height() - 2)?
                } else {
                    2
                }
                && session.stake == Quantity::from(self.pricing.stake())
                && session
                    .participants
                    .iter()
                    .enumerate()
                    .all(|(i, p)| p.account == self.accounts[i])
                && !self.accounts.contains(&session.custody)
                && self.operator.as_ref() != Some(&session.custody)
                && self.bystander.as_ref() != Some(&session.custody),
            "Stock stake or account selection changed"
        );
        if session.phase == GamePhaseV1::Settled {
            let [claim] = session.payout_claims.as_slice() else {
                return Err(eyre!("expected one immutable Stock award"));
            };
            ensure!(
                claim.slot == 0
                    && claim.amount == Quantity::from(self.pricing.prize())
                    && claim.remaining == session.liability,
                "Stock award changed or disagrees with custody"
            );
        } else {
            ensure!(session.payout_claims.is_empty(), "premature Stock award");
        }
        let StockMembershipV1::World(frame) = membership else {
            return Err(eyre!("funded audit requires the complete local World"));
        };
        let block = verifier.verify_retained_tip(proof)?;
        let world = WorldStateSnapshotV1::decode_bounded_canonical(frame)?.authenticate(&block)?;
        let asset =
            |account: &AccountId| AssetId::new(session.asset_definition.clone(), account.clone());
        for (slot, owner) in self.payers() {
            let mut amount = self.after_fees[slot].clone();
            if slot < session.participants.len() {
                amount = amount.checked_sub(&Quantity::from(self.pricing.stake()))?;
            }
            if paid && slot == 0 {
                amount = amount.checked_add(&Quantity::from(self.pricing.prize()))?;
            }
            world
                .verify_table_value("world.assets", &asset(owner), &AssetValue::new(amount.clone()))
                .map_err(|error| {
                    eyre!(
                        "wrong Stock balance for account {slot} at height {} (expected {amount}): {error}",
                        proof.height()
                    )
                })?;
            if self.pricing == Pricing::OneXor {
                if paid && slot == 0 {
                    ensure!(
                        amount >= "1000000.95".parse()?,
                        "winner net gain below 0.95 XOR"
                    );
                }
                eprintln!(
                    "Stock balance network={} session={} height={} slot={slot} balance={amount} paid={paid} liability={}",
                    session.network_id,
                    session.session_id,
                    proof.height(),
                    session.liability
                );
            }
        }
        let reserve = asset(&session.custody);
        if paid || session.participants.is_empty() {
            ensure!(
                session.liability.is_zero(),
                "paid session retained liability"
            );
            world.verify_asset_absent(&reserve)?;
        } else {
            ensure!(
                session.liability
                    == Quantity::from(
                        self.pricing.stake() * u32::try_from(session.participants.len())?
                    ),
                "wrong outstanding liability"
            );
            world.verify_table_value(
                "world.assets",
                &reserve,
                &AssetValue::new(session.liability.clone()),
            )?;
        }
        Ok(())
    }
}
