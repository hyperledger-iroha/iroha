//! Payment for service that a member acknowledged (`specs/kaigi_sessions.md`).
//!
//! The host sets one tariff for the call. A member agrees to it by paying a deposit into keyless
//! protocol custody, signed by the member's account. From then on two things limit what the host
//! can get: the vouchers that the member's voucher key signs, and the time in which the ledger
//! itself saw the member in the call. The host's own usage reports have no part in this.
//!
//! Every movement goes through [`VerifiedKaigiUsageTransfer`]. Only this module can make one, and
//! the asset kernel checks it against State again before it moves the money.

use super::{
    session::{
        current_account, is_past_retention, live_member, load_call, open_call, overflow,
        require_host, require_selected,
        rows::{self, seat_key},
        session_error, store_call,
    },
    *,
};
use crate::smartcontracts::isi::{
    asset::isi::{assert_numeric_spec_with, execute_verified_kaigi_usage_transfer},
    helpers::ensure_custody_account,
};
use iroha_data_model::{
    NetworkId,
    account::protocol_domains::KAIGI_USAGE_CUSTODY,
    asset::{AssetBalancePolicy, AssetDefinitionId, AssetId},
    isi::kaigi_session::{
        ClaimKaigiUsageV1, FundKaigiUsageV1, RefundKaigiUsageV1, SetKaigiTariffV1,
    },
    kaigi::session::{KaigiCallV1, KaigiDepositV1, KaigiSeatKeyV1, kaigi_voucher_key_v1},
};
use iroha_primitives::numeric::{
    MAX_DECIMAL_SCALE, NumericOperationError, NumericSpec, Quantity, RoundingMode,
};

/// Account that holds all open Kaigi deposits of one network. It has no key.
#[must_use]
pub fn kaigi_usage_custody_account_id(network: &NetworkId) -> AccountId {
    AccountId::protocol(KAIGI_USAGE_CUSTODY, &[network.as_bytes()])
}

/// Whether `account` is the Kaigi custody account while it holds money for someone.
pub(crate) fn is_kaigi_usage_custody(stx: &StateTransaction<'_, '_>, account: &AccountId) -> bool {
    !stx.world.kaigi_deposits.is_empty()
        && *account == kaigi_usage_custody_account_id(stx.network_id())
}

/// Which way a verified transfer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::smartcontracts::isi) enum KaigiUsagePurpose {
    /// From the member who signed into custody.
    Fund,
    /// From custody to the host.
    Claim,
    /// From custody back to the member who paid.
    Refund,
}

/// Permission for exactly one transfer that a handler of this module checked.
pub(in crate::smartcontracts::isi) struct VerifiedKaigiUsageTransfer {
    purpose: KaigiUsagePurpose,
    submitter: AccountId,
    deposit: KaigiSeatKeyV1,
    instance: Hash,
    serial: u64,
    source: AssetId,
    destination: AssetId,
    amount: Quantity,
}

/// What the asset kernel moves, and the exact facts its transcript binds.
pub(in crate::smartcontracts::isi) struct KaigiUsageMovement {
    pub(in crate::smartcontracts::isi) purpose: KaigiUsagePurpose,
    pub(in crate::smartcontracts::isi) submitter: AccountId,
    pub(in crate::smartcontracts::isi) source: AssetId,
    pub(in crate::smartcontracts::isi) destination: AssetId,
    pub(in crate::smartcontracts::isi) amount: Quantity,
    /// Call, run of the call, payer and serial number of the deposit.
    pub(in crate::smartcontracts::isi) deposit: (KaigiSeatKeyV1, Hash, u64),
}

impl VerifiedKaigiUsageTransfer {
    /// Use the permission up, after checking it once more against State.
    ///
    /// # Errors
    /// Refuses a transfer whose call, deposit, accounts or amount no longer match.
    pub(in crate::smartcontracts::isi) fn redeem(
        self,
        stx: &StateTransaction<'_, '_>,
    ) -> Result<KaigiUsageMovement, Error> {
        let mismatch =
            || Error::InvariantViolation("Kaigi usage transfer does not match its deposit".into());
        let custody = kaigi_usage_custody_account_id(stx.network_id());
        let call = stx
            .world
            .kaigi_calls
            .get(&self.deposit.call)
            .filter(|call| call.instance == self.instance)
            .ok_or_else(mismatch)?;
        let tariff = call.tariff.as_ref().ok_or_else(mismatch)?;
        let same_asset = *self.source.definition() == tariff.asset
            && *self.destination.definition() == tariff.asset;
        let stored = stx.world.kaigi_deposits.get(&self.deposit);
        let agrees = match self.purpose {
            KaigiUsagePurpose::Fund => {
                *self.source.account() == self.submitter
                    && *self.destination.account() == custody
                    && call.status == KaigiStatus::Active
                    && stored.map_or(self.serial == call.next_deposit, |deposit| {
                        deposit.serial == self.serial
                    })
            }
            KaigiUsagePurpose::Claim | KaigiUsagePurpose::Refund => {
                let deposit = stored
                    .filter(|deposit| deposit.serial == self.serial)
                    .ok_or_else(mismatch)?;
                let held = deposit.held().map_err(session_error)?;
                let (beneficiary, amount_fits) = if self.purpose == KaigiUsagePurpose::Refund {
                    (&self.deposit.owner, self.amount == held)
                } else {
                    (&call.host, self.amount <= held)
                };
                *self.source.account() == custody
                    && *self.destination.account() == current_account(stx, beneficiary)?
                    && amount_fits
            }
        };
        if !same_asset || !agrees || self.amount.is_zero() {
            return Err(mismatch());
        }
        Ok(KaigiUsageMovement {
            purpose: self.purpose,
            submitter: self.submitter,
            source: self.source,
            destination: self.destination,
            amount: self.amount,
            deposit: (self.deposit, self.instance, self.serial),
        })
    }
}

/// Decimal places to which a charge in this asset is rounded.
fn charge_scale(spec: NumericSpec) -> u32 {
    spec.scale().unwrap_or(MAX_DECIMAL_SCALE)
}

impl Execute for SetKaigiTariffV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_selected(stx)?;
        let mut call = open_call(stx, &self.call_id)?;
        require_host(
            stx,
            &call,
            authority,
            "only the host may set the Kaigi tariff",
        )?;
        if let Some(current) = &call.tariff {
            return if *current == self.tariff {
                Ok(())
            } else {
                Err(usage_error(
                    "the Kaigi tariff is already set and cannot change",
                ))
            };
        }
        self.tariff.check().map_err(session_error)?;
        let policy = stx
            .world
            .asset_definition(&self.tariff.asset)?
            .balance_scope_policy();
        if policy != AssetBalancePolicy::Global {
            return Err(usage_error(
                "Kaigi payment needs an asset with one balance across all data spaces",
            ));
        }
        let spec = stx.numeric_spec_for(&self.tariff.asset)?;
        assert_numeric_spec_with(self.tariff.price_per_minute.as_numeric(), spec)?;
        self.tariff
            .check_charges(charge_scale(spec))
            .map_err(session_error)?;
        call.tariff = Some(self.tariff);
        store_call(stx, call)
    }
}

impl Execute for FundKaigiUsageV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_selected(stx)?;
        let mut call = open_call(stx, &self.call_id)?;
        if self.instance != call.instance {
            return Err(usage_error("the deposit names another run of this Kaigi"));
        }
        if call.tariff.as_ref() != Some(&self.tariff) {
            return Err(usage_error(
                "the Kaigi tariff is not the one the member agreed to",
            ));
        }
        kaigi_voucher_key_v1(&self.voucher_key).map_err(session_error)?;
        let spec = stx.numeric_spec_for(&self.tariff.asset)?;
        assert_numeric_spec_with(self.amount.as_numeric(), spec)?;
        if self.amount.is_zero() {
            return Err(usage_error("a Kaigi deposit must be positive"));
        }
        let (owner, _) = live_member(stx, &call, authority)?;
        let key = seat_key(&call.id, &owner);
        let deposit = match stx.world.kaigi_deposits.get(&key) {
            Some(open) if open.voucher_key == self.voucher_key => {
                let deposit = KaigiDepositV1 {
                    funded: open
                        .funded
                        .checked_add(&self.amount)
                        .map_err(|_| overflow("deposit"))?,
                    ..open.clone()
                };
                // The new total can be exact and its difference to what was paid not, when one is
                // very large and the other very fine. No node could read such a deposit back.
                deposit.held().map_err(|_| overflow("deposit"))?;
                deposit
            }
            Some(_) => {
                return Err(usage_error(
                    "the open Kaigi deposit uses another voucher key",
                ));
            }
            None => {
                if self.amount < self.tariff.price_per_minute {
                    return Err(usage_error(
                        "a Kaigi deposit must pay for at least one minute",
                    ));
                }
                KaigiDepositV1 {
                    serial: call.next_deposit,
                    voucher_key: self.voucher_key,
                    funded: self.amount.clone(),
                    paid: Quantity::zero(),
                    claimed_ms: 0,
                    metered_ms: 0,
                    present_since_ms: Some(stx.block_unix_timestamp_ms()),
                    departed_at_ms: None,
                }
            }
        };
        let is_new = deposit.serial == call.next_deposit;
        if is_new {
            // Stored after the money has moved.
            call.count_deposit().map_err(session_error)?;
        }
        let custody = kaigi_usage_custody_account_id(stx.network_id());
        ensure_custody_account(&custody, stx)?;
        execute_verified_kaigi_usage_transfer(
            stx,
            VerifiedKaigiUsageTransfer {
                purpose: KaigiUsagePurpose::Fund,
                submitter: authority.clone(),
                deposit: key.clone(),
                instance: call.instance,
                serial: deposit.serial,
                source: AssetId::new(self.tariff.asset.clone(), authority.clone()),
                destination: AssetId::new(self.tariff.asset, custody),
                amount: self.amount,
            },
        )?;
        stx.world.kaigi_deposits.insert(key, deposit);
        if is_new {
            store_call(stx, call.clone())?;
            rows::sync_dependency(stx, &call, &owner);
            let host = call.host.clone();
            rows::sync_dependency(stx, &call, &host);
        }
        Ok(())
    }
}

impl Execute for ClaimKaigiUsageV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_selected(stx)?;
        stx.world.account(authority)?;
        let call = load_call(stx, &self.call_id)?;
        let body = &self.voucher.body;
        if body.network != *stx.network_id() || body.instance != call.instance {
            return Err(usage_error("the voucher is for another run of this Kaigi"));
        }
        let key = seat_key(&call.id, &body.payer);
        let (Some(mut deposit), Some(tariff)) =
            (stx.world.kaigi_deposits.get(&key).cloned(), &call.tariff)
        else {
            return Err(usage_error("the member has no open Kaigi deposit"));
        };
        if body.serial != deposit.serial {
            return Err(usage_error("the voucher draws on another Kaigi deposit"));
        }
        self.voucher
            .verify(&deposit.voucher_key)
            .map_err(session_error)?;

        let spec = stx.numeric_spec_for(&tariff.asset)?;
        let (credited, owed) = deposit
            .earned(
                &call,
                tariff,
                body.cumulative_ms.get(),
                stx.block_unix_timestamp_ms(),
                charge_scale(spec),
            )
            .map_err(session_error)?;
        deposit.claimed_ms = deposit.claimed_ms.max(credited);
        // A voucher that was already paid, or an older one, is not an error. Anyone can submit
        // it, so an error would let the member make the host's other claims fail with it.
        if owed > deposit.paid {
            let payment = owed
                .checked_sub(&deposit.paid)
                .map_err(|_| overflow("payment"))?;
            let host = current_account(stx, &call.host)?;
            let custody = kaigi_usage_custody_account_id(stx.network_id());
            execute_verified_kaigi_usage_transfer(
                stx,
                VerifiedKaigiUsageTransfer {
                    purpose: KaigiUsagePurpose::Claim,
                    submitter: authority.clone(),
                    deposit: key.clone(),
                    instance: call.instance,
                    serial: deposit.serial,
                    source: AssetId::new(tariff.asset.clone(), custody),
                    destination: AssetId::new(tariff.asset.clone(), host),
                    amount: payment,
                },
            )?;
            deposit.paid = owed;
        }
        stx.world.kaigi_deposits.insert(key, deposit);
        Ok(())
    }
}

/// The account that gets the rest of a deposit back.
///
/// Returns nothing if the payer no longer has the account, no node can follow its history, and the
/// closed call is due for removal. The money then stays in custody. Without this end, such a payer
/// could keep the call and its domain for ever.
fn refund_account(
    stx: &StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    payer: &AccountId,
) -> Result<Option<AccountId>, Error> {
    if stx.world.accounts.get(payer).is_none()
        && is_past_retention(stx, call)
        && kaigi_rekey_history(&stx.world, [payer.clone()])?
            .followed()
            .is_none()
    {
        return Ok(None);
    }
    current_account(stx, payer).map(Some)
}

impl Execute for RefundKaigiUsageV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_selected(stx)?;
        stx.world.account(authority)?;
        let mut call = load_call(stx, &self.call_id)?;
        let key = seat_key(&call.id, &self.payer);
        let (Some(deposit), Some(tariff)) =
            (stx.world.kaigi_deposits.get(&key).cloned(), &call.tariff)
        else {
            return Err(usage_error("the member has no open Kaigi deposit"));
        };
        if stx.block_unix_timestamp_ms() < deposit.refundable_at_ms(&call) {
            require_host(
                stx,
                &call,
                authority,
                "only the host may return a Kaigi deposit before its claim time ends",
            )?;
        }
        let rest = deposit.held().map_err(session_error)?;
        let payer = if rest.is_zero() {
            None
        } else {
            refund_account(stx, &call, &self.payer)?
        };
        if let Some(payer) = payer {
            let custody = kaigi_usage_custody_account_id(stx.network_id());
            execute_verified_kaigi_usage_transfer(
                stx,
                VerifiedKaigiUsageTransfer {
                    purpose: KaigiUsagePurpose::Refund,
                    submitter: authority.clone(),
                    deposit: key.clone(),
                    instance: call.instance,
                    serial: deposit.serial,
                    source: AssetId::new(tariff.asset.clone(), custody),
                    destination: AssetId::new(tariff.asset.clone(), payer),
                    amount: rest,
                },
            )?;
        }
        stx.world.kaigi_deposits.remove(key);
        call.open_deposits = call
            .open_deposits
            .checked_sub(1)
            .ok_or_else(|| overflow("deposit count"))?;
        store_call(stx, call.clone())?;
        rows::sync_dependency(stx, &call, &self.payer);
        let host = call.host.clone();
        rows::sync_dependency(stx, &call, &host);
        Ok(())
    }
}

/// An exact sum of deposits. A very large and a very fine amount can each be a [`Quantity`] while
/// their sum is none, so whole units and fractions are added apart.
struct Owed {
    whole: Quantity,
    fraction: Quantity,
}

impl Owed {
    fn new(amount: &Quantity) -> Result<Self, NumericOperationError> {
        let whole = amount
            .as_numeric()
            .try_quantize(0, RoundingMode::TowardZero)?;
        let whole = Quantity::try_from_numeric(whole)?;
        Ok(Self {
            fraction: amount.checked_sub(&whole)?,
            whole,
        })
    }

    /// Fails only when the sum is larger than any balance.
    fn add(&mut self, amount: &Quantity) -> Result<(), NumericOperationError> {
        let amount = Self::new(amount)?;
        let fraction = Self::new(&self.fraction.checked_add(&amount.fraction)?)?;
        self.whole = self
            .whole
            .checked_add(&amount.whole)?
            .checked_add(&fraction.whole)?;
        self.fraction = fraction.fraction;
        Ok(())
    }

    fn is_covered_by(&self, balance: &Quantity) -> Result<bool, NumericOperationError> {
        let balance = Self::new(balance)?;
        Ok((&self.whole, &self.fraction) <= (&balance.whole, &balance.fraction))
    }
}

/// Check the parts of restored Kaigi state that need the network's identity.
///
/// Every call must belong to this network, and custody must hold at least what all open deposits
/// still account for.
///
/// # Errors
/// Names the first call of another network, or the asset that custody lacks.
pub(crate) fn validate_restored_kaigi_custody(
    world: &impl WorldReadOnly,
    network: &NetworkId,
) -> Result<(), String> {
    for (id, call) in world.kaigi_calls().iter() {
        call.check(network)
            .map_err(|error| format!("restored Kaigi {id}: {error}"))?;
    }
    let mut owed = BTreeMap::<&AssetDefinitionId, Owed>::new();
    for (key, deposit) in world.kaigi_deposits().iter() {
        let asset = world
            .kaigi_calls()
            .get(&key.call)
            .and_then(|call| call.tariff.as_ref())
            .map(|tariff| &tariff.asset)
            .ok_or_else(|| format!("restored Kaigi deposit in {} has no tariff", key.call))?;
        let held = deposit.held().map_err(|error| error.to_string())?;
        owed.entry(asset)
            .or_insert_with(|| Owed {
                whole: Quantity::zero(),
                fraction: Quantity::zero(),
            })
            .add(&held)
            .map_err(|error| format!("Kaigi deposits of {asset}: {error}"))?;
    }
    let custody = kaigi_usage_custody_account_id(network);
    for (asset, total) in owed {
        let balance = world
            .assets()
            .get(&AssetId::new(asset.clone(), custody.clone()))
            .map_or_else(Quantity::zero, |balance| balance.as_ref().clone());
        if !total
            .is_covered_by(&balance)
            .map_err(|error| error.to_string())?
        {
            return Err(format!(
                "Kaigi custody holds {balance} of {asset}, less than the open deposits account for"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
