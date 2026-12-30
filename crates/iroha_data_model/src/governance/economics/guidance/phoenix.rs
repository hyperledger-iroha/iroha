//! G05 and G06 replay for one synthetic producer-credit series.
//!
//! No instruction installs these terms or posts these flows to the shared ledger.
//! Deposits and receipts are assumed settled in one XOR denomination. Senior deposits
//! are fixed-term claims. Junior capital is residual and has no redemption promise.
//! Subscribed loans spend pool cash and lose junior principal first. For a loan already
//! issued outside the pool, only its dedicated stake moves into escrow. A hypothetical
//! purchase uses the series' existing float, never creates a certificate, and consumes
//! a distinct settlement receipt. The normal rule is full retirement.
//!
//! Each synthetic close accrues a coupon on opening senior principal, pays coupons
//! then matured exits from unearmarked cash above the operating floor, and assesses
//! new commitments separately. Import escrow is outside the lending pool. Operating
//! releases return to working cash, never to realized fee income. No event authorizes
//! a distribution. The reported surplus is a ceiling for scenario comparison only.

use std::collections::BTreeMap;

use super::{
    BASIS, CapitalResultV1, CapitalV1, Decode, Encode, ExitV1, ImportCloseV1, ImportReserveV1,
    PhoenixFillV1, RefusalV1 as R, RegimeV1, ReserveTermsV1, RetirementV1, mul_ceil, reserve_room,
    retire_principal, settle_exits, sum,
};

/// Frozen assumptions for a single series, with no live policy defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PhoenixTermsV1")]
pub struct PhoenixTermsV1 {
    /// End of the admission window in quarters.
    pub review: u64,
    /// Ceiling on cumulative paid senior and junior subscriptions.
    pub cap: u64,
    /// Phoenix units available in this series for hypothetical secondary purchases.
    pub float: u64,
    /// Scheduled senior coupon per close, in basis points, rounded up.
    pub coupon_bp: u16,
    /// Stop new lending once an unsettled exit reaches this age.
    pub exit_age: u64,
    /// Ordinary import escrow target.
    pub ordinary: u64,
    /// Stress target and maximum import deposits.
    pub ceiling: u64,
    /// Committed reserve policy.
    pub reserve: ReserveTermsV1,
    /// Frozen repayment rule for externally issued principal only.
    pub retirement: RetirementV1,
}

/// Mutually exclusive destinations for a single settled receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::CapitalRankV1")]
pub enum CapitalRankV1 {
    /// Term senior creditor with a maturity and coupon.
    Senior,
    /// Subordinated capital bearing losses before senior principal.
    Junior,
    /// Separate callable loss protection for external debt.
    Protection,
    /// Owner-funded import balance.
    Owner,
    /// Operating import deposit, potentially released after qualifying closes.
    Operating,
}

/// Ordered replay input. Amounts are in XOR minor units except where indicated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PhoenixActionV1")]
pub enum PhoenixActionV1 {
    /// One paid deposit. Only a senior deposit specifies maturity.
    Deposit {
        /// Exclusive source assignment.
        rank: CapitalRankV1,
        /// Settled quantity.
        amount: u64,
        /// Senior maturity quarter or zero.
        maturity: u64,
    },
    /// Pay a verified order out of subscribed cash in two explicit ranks.
    Fund {
        /// Senior principal.
        senior: u64,
        /// Junior principal.
        junior: u64,
        /// Verified gross cost of the order.
        paid: u64,
        /// Cost already paid by a sponsor and ineligible for funding again.
        sponsored: u64,
        /// Last quarter before arrears.
        due: u64,
        /// Maximum fee collectible after principal.
        fee: u64,
    },
    /// Record existing debt from an external history and lock first loss.
    Back {
        /// Outstanding XOR principal already issued outside the pool.
        principal: u64,
        /// Segregated protection assigned exactly once.
        stake: u64,
        /// Last quarter before arrears.
        due: u64,
        /// Maximum fee collectible after principal.
        fee: u64,
    },
    /// Change the assessed value of a funded loan, without changing cash.
    Mark {
        /// Opening receipt.
        loan: u64,
        /// Independently collectible principal, capped at face.
        value: u64,
    },
    /// Collect a partial or final principal payment.
    Repay {
        /// Opening receipt.
        loan: u64,
        /// Verified cash received.
        amount: u64,
        /// Final secondary trade. Unspent authority reverts to XOR retirement.
        fill: Option<PhoenixFillV1>,
    },
    /// Collect an earned fee after principal is discharged.
    Fee {
        /// Opening receipt.
        loan: u64,
        /// Fee actually received.
        amount: u64,
    },
    /// Recognize remaining loss after maturity, with no fee, reward or purchase.
    WriteOff {
        /// Opening receipt.
        loan: u64,
    },
    /// Queue a matured senior withdrawal. Settlement occurs during a close.
    Exit {
        /// Original senior deposit receipt.
        deposit: u64,
        /// Amount, net of earlier requests.
        amount: u64,
    },
    /// Close exactly the next quarter.
    Close {
        /// Actual import observations in outside minor units.
        report: ImportCloseV1,
        /// Executable quote denominator.
        outside: u64,
        /// XOR cost for that amount.
        xor: u64,
        /// Exclusive quote expiry quarter.
        expires: u64,
        /// False on lost buyers, project delays or disputed critical inputs.
        healthy: bool,
        /// Whether the facility is under resolution.
        resolution: bool,
    },
}

/// A retained record with a distinct evidence identity and consecutive ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::guidance::PhoenixEntryV1")]
pub struct PhoenixEntryV1 {
    /// One-based position across the series' entire history.
    pub position: u64,
    /// Nonzero receipt identity, also the order, deposit or request identifier.
    pub id: u64,
    /// Change being applied.
    pub action: PhoenixActionV1,
}

/// Totals after one committed replay step, with no netting across denominations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhoenixFlowsV1 {
    /// Senior deposits including principal subsequently withdrawn.
    pub senior: u64,
    /// Junior cash paid in.
    pub junior: u64,
    /// Segregated protection deposits.
    pub protection: u64,
    /// External owner and operating import deposits.
    pub deposits: u64,
    /// Imported historical principal, with no local issuance.
    pub debt: u64,
    /// External principal actually collected.
    pub collected: u64,
    /// Unretired external principal after collection of first loss on default.
    pub uncovered: u64,
    /// Burn funded by first loss on default.
    pub stake_lost: u64,
    /// Realized loss on the junior portion of funded loans.
    pub junior_loss: u64,
    /// Realized loss on senior-funded positions, leaving senior claims outstanding.
    pub senior_loss: u64,
    /// Fees actually collected.
    pub fees: u64,
    /// Coupons due to date, including arrears.
    pub accrued: u64,
    /// Paid senior coupons.
    pub coupons: u64,
    /// Settled senior exits.
    pub withdrawals: u64,
    /// Import payments in XOR.
    pub imports: u64,
    /// Returned operating deposits, excluded from fee income.
    pub released: u64,
    /// XOR retired, including any collected first loss.
    pub retired: u64,
    /// Hypothetical reward paid from external repayments.
    pub reward: u64,
    /// Hypothetical purchase cost in XOR.
    pub purchased: u64,
    /// Phoenix units retired, never included in XOR reserves.
    pub certificates: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Loan {
    senior: u64,
    junior: u64,
    marked: u64,
    external: u64,
    stake: u64,
    due: u64,
    fee: u64,
}

impl Loan {
    fn due_amount(&self) -> Result<u64, R> {
        sum([self.senior, self.junior, self.external])
    }
}

/// A bounded scenario book reconstructed solely from frozen terms and ordered inputs.
/// No deserializer can install unchecked balances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoenixReplayV1 {
    terms: PhoenixTermsV1,
    history: Vec<PhoenixEntryV1>,
    flows: PhoenixFlowsV1,
    senior_lots: BTreeMap<u64, (u64, u64)>,
    loans: BTreeMap<u64, Loan>,
    exits: Vec<ExitV1>,
    imports: Vec<ImportCloseV1>,
    fresh: Vec<u64>,
    cash: u64,
    protection: u64,
    owner: u64,
    operating: u64,
    fresh_exits: u64,
    gap: u64,
    healthy: bool,
    resolution: bool,
    regime: RegimeV1,
    qualified: u32,
    green: u32,
}

fn add(total: &mut u64, amount: u64) -> Result<(), R> {
    *total = total.checked_add(amount).ok_or(R::Overflow)?;
    Ok(())
}

fn take(total: &mut u64, amount: u64) -> Result<(), R> {
    *total = total.checked_sub(amount).ok_or(R::Limit)?;
    Ok(())
}

impl PhoenixReplayV1 {
    /// Reconstruct a scenario, including all loss, liquidity and evidence checks.
    /// An empty history starts an unfunded book in Red.
    ///
    /// # Errors
    /// Refuses inconsistent terms or the first invalid entry.
    pub fn restore(terms: PhoenixTermsV1, history: &[PhoenixEntryV1]) -> Result<Self, R> {
        if terms.review == 0
            || terms.cap == 0
            || terms.exit_age == 0
            || u64::from(terms.coupon_bp) > BASIS
            || terms.ordinary > terms.ceiling
            || terms.ceiling == 0
        {
            return Err(R::InvalidTerms);
        }
        retire_principal(0, terms.retirement, None)?;
        let mut book = Self {
            terms,
            history: Vec::new(),
            flows: PhoenixFlowsV1::default(),
            senior_lots: BTreeMap::new(),
            loans: BTreeMap::new(),
            exits: Vec::new(),
            imports: Vec::new(),
            fresh: Vec::new(),
            cash: 0,
            protection: 0,
            owner: 0,
            operating: 0,
            fresh_exits: 0,
            gap: terms.ceiling,
            healthy: false,
            resolution: false,
            regime: RegimeV1::Red,
            qualified: 0,
            green: 0,
        };
        book.assessment()?;
        for &entry in history {
            book.apply(entry)?;
        }
        Ok(book)
    }

    /// Retained inputs for independent replay.
    #[must_use]
    pub fn history(&self) -> &[PhoenixEntryV1] {
        &self.history
    }

    /// Paid and realized amounts, including distinct XOR and Phoenix burn counters.
    #[must_use]
    pub fn flows(&self) -> PhoenixFlowsV1 {
        self.flows
    }

    /// Completed quarter, or zero before the first close.
    #[must_use]
    pub fn quarter(&self) -> u64 {
        self.imports.last().map_or(0, |r| r.quarter)
    }

    /// Original request ages and cumulative settlements, including completed rows.
    #[must_use]
    pub fn exits(&self) -> &[ExitV1] {
        &self.exits
    }

    /// Owner and operating escrow balances, respectively, in XOR minor units.
    #[must_use]
    pub fn import_balances(&self) -> (u64, u64) {
        (self.owner, self.operating)
    }

    /// Current balance sheet including unpaid exits and overdue principal.
    ///
    /// # Errors
    /// Rejects inconsistent or unrepresentable totals.
    pub fn capital(&self) -> Result<CapitalV1, R> {
        let f = self.flows;
        let senior = f.senior.checked_sub(f.withdrawals).ok_or(R::Evidence)?;
        let arrears = f.accrued.checked_sub(f.coupons).ok_or(R::Evidence)?;
        let queued = sum(self.exits.iter().map(|e| e.amount - e.settled))?;
        let overdue = self
            .loans
            .values()
            .any(|l| self.quarter() > l.due && (l.senior != 0 || l.junior != 0 || l.external != 0));
        let aged = self.exits.iter().any(|e| {
            e.amount != e.settled
                && self.quarter().saturating_sub(e.requested_at) >= self.terms.exit_age
        });
        let marked = sum(self.loans.values().map(|l| l.marked))?;
        let provision = sum(self.loans.values().map(|l| l.senior + l.junior - l.marked))?;
        let costs = sum([f.accrued, f.junior_loss, f.senior_loss, provision])?;
        Ok(CapitalV1 {
            cash: self.cash,
            earmarks: 0,
            marked,
            senior,
            arrears,
            coupon: mul_ceil(senior, u64::from(self.terms.coupon_bp), BASIS)?,
            queued,
            protection: self.protection,
            surplus: f.fees.saturating_sub(costs),
            import_gap: self.gap,
            healthy: self.healthy && !aged && !overdue && arrears == 0,
            resolution: self.resolution,
        })
    }

    /// Assess current conditions. A fresh receipt cannot restart the recovery clock.
    ///
    /// # Errors
    /// Rejects malformed policy or arithmetic overflow.
    pub fn assessment(&self) -> Result<CapitalResultV1, R> {
        self.capital()?
            .assess(self.terms.reserve, self.regime, 0, self.forecast())
    }

    fn forecast(&self) -> &[u64] {
        if self.fresh.is_empty() {
            &[0]
        } else {
            &self.fresh
        }
    }

    /// Apply one event atomically and return the post-event reserve measurements.
    /// Replay is bounded to 256 receipts per synthetic history.
    ///
    /// # Errors
    /// Refuses missing or duplicate evidence, invalid chronology, unfunded amounts,
    /// unauthorized splits, failed reserve tests or broken cash conservation.
    pub fn apply(&mut self, entry: PhoenixEntryV1) -> Result<CapitalResultV1, R> {
        if self.history.len() >= 256 {
            return Err(R::Capacity);
        }
        if entry.position != self.history.len() as u64 + 1 {
            return Err(R::Stale);
        }
        if entry.id == 0 {
            return Err(R::Evidence);
        }
        if self.history.iter().any(|r| r.id == entry.id) {
            return Err(R::Duplicate);
        }
        let mut next = self.clone();
        next.step(entry)?;
        next.reconcile()?;
        let result = next.assessment()?;
        if result.regime > next.regime {
            next.regime = result.regime;
            next.qualified = 0;
            next.green = 0;
        }
        next.history.push(entry);
        *self = next;
        Ok(result)
    }

    /// Check independent cash, external debt, escrow, loan and senior subledgers.
    ///
    /// # Errors
    /// Rejects any discrepancy even if offset by a different account.
    pub fn reconcile(&self) -> Result<(), R> {
        let f = self.flows;
        let senior = sum(self.loans.values().map(|l| l.senior))?;
        let junior = sum(self.loans.values().map(|l| l.junior))?;
        let external = sum(self.loans.values().map(|l| l.external))?;
        let stake = sum(self.loans.values().map(|l| l.stake))?;
        let requests = sum(self.exits.iter().map(|e| e.amount))?;
        let unrequested = sum(self.senior_lots.values().map(|(_, q)| *q))?;
        if sum([
            self.cash,
            senior,
            junior,
            f.senior_loss,
            f.junior_loss,
            f.coupons,
            f.withdrawals,
        ])? != sum([f.senior, f.junior, f.fees, f.released])?
            || sum([self.protection, stake, f.stake_lost])? != f.protection
            || sum([self.owner, self.operating, f.released, f.imports])? != f.deposits
            || sum([external, f.collected, f.uncovered, f.stake_lost])? != f.debt
            || sum([f.retired, f.reward, f.purchased])? != sum([f.collected, f.stake_lost])?
            || sum([unrequested, requests])? != f.senior
            || sum(self.exits.iter().map(|e| e.settled))? != f.withdrawals
            || f.certificates > self.terms.float
        {
            return Err(R::Evidence);
        }
        Ok(())
    }

    fn step(&mut self, entry: PhoenixEntryV1) -> Result<(), R> {
        use PhoenixActionV1::*;
        let now = self.quarter();
        let id = entry.id;
        match entry.action {
            Deposit {
                rank,
                amount,
                maturity,
            } => self.deposit(id, rank, amount, maturity)?,
            Fund {
                senior,
                junior,
                paid,
                sponsored,
                due,
                fee,
            } => {
                let amount = sum([senior, junior])?;
                self.admit(due, amount)?;
                reserve_room(paid, sponsored, 0, amount)?;
                let locked = sum(self.loans.values().map(|l| l.junior))?;
                reserve_room(self.flows.junior, self.flows.junior_loss, locked, junior)?;
                let locked = sum(self.loans.values().map(|l| l.senior))?;
                reserve_room(
                    self.capital()?.senior,
                    self.flows.senior_loss,
                    locked,
                    senior,
                )?;
                take(&mut self.cash, amount)?;
                self.loans.insert(
                    id,
                    Loan {
                        senior,
                        junior,
                        marked: amount,
                        external: 0,
                        stake: 0,
                        due,
                        fee,
                    },
                );
            }
            Back {
                principal,
                stake,
                due,
                fee,
            } => {
                if stake == 0 || stake > principal {
                    return Err(R::InvalidTerms);
                }
                self.admit(due, stake)?;
                take(&mut self.protection, stake)?;
                if self.protection < self.terms.reserve.protection_floor {
                    return Err(R::Limit);
                }
                add(&mut self.flows.debt, principal)?;
                self.loans.insert(
                    id,
                    Loan {
                        senior: 0,
                        junior: 0,
                        marked: 0,
                        external: principal,
                        stake,
                        due,
                        fee,
                    },
                );
            }
            Mark { loan, value } => {
                let l = self.loans.get_mut(&loan).ok_or(R::Evidence)?;
                if l.external != 0 || l.due_amount()? == 0 || value > l.due_amount()? {
                    return Err(R::InvalidTerms);
                }
                l.marked = value;
            }
            Repay { loan, amount, fill } => self.repay(loan, amount, fill)?,
            Fee { loan, amount } => {
                let l = self.loans.get_mut(&loan).ok_or(R::Evidence)?;
                if l.due_amount()? != 0 {
                    return Err(R::Pending);
                }
                if amount == 0 {
                    return Err(R::InvalidTerms);
                }
                take(&mut l.fee, amount)?;
                add(&mut self.cash, amount)?;
                add(&mut self.flows.fees, amount)?;
            }
            WriteOff { loan } => {
                let l = self.loans.get_mut(&loan).ok_or(R::Evidence)?;
                if now <= l.due {
                    return Err(R::Pending);
                }
                if l.due_amount()? == 0 {
                    return Err(R::Closed);
                }
                let consumed = l.external.min(l.stake);
                add(&mut self.protection, l.stake - consumed)?;
                add(&mut self.flows.stake_lost, consumed)?;
                add(&mut self.flows.retired, consumed)?;
                add(&mut self.flows.uncovered, l.external - consumed)?;
                add(&mut self.flows.junior_loss, l.junior)?;
                add(&mut self.flows.senior_loss, l.senior)?;
                self.loans.remove(&loan);
            }
            Exit { deposit, amount } => {
                let (maturity, free) = self.senior_lots.get_mut(&deposit).ok_or(R::Unauthorized)?;
                if now < *maturity {
                    return Err(R::Pending);
                }
                if amount == 0 {
                    return Err(R::InvalidTerms);
                }
                take(free, amount)?;
                add(&mut self.fresh_exits, amount)?;
                self.exits.push(ExitV1 {
                    id,
                    requested_at: now,
                    amount,
                    settled: 0,
                });
            }
            Close {
                report,
                outside,
                xor,
                expires,
                healthy,
                resolution,
            } => {
                self.close(report, outside, xor, expires, healthy, resolution)?;
            }
        }
        Ok(())
    }

    fn deposit(
        &mut self,
        id: u64,
        rank: CapitalRankV1,
        amount: u64,
        maturity: u64,
    ) -> Result<(), R> {
        use CapitalRankV1::*;
        if amount == 0 || (rank != Senior && maturity != 0) {
            return Err(R::InvalidTerms);
        }
        let f = &mut self.flows;
        match rank {
            Senior | Junior => {
                let now = self.imports.last().map_or(0, |r| r.quarter);
                if now >= self.terms.review {
                    return Err(R::Closed);
                }
                reserve_room(self.terms.cap, f.senior, f.junior, amount)?;
                if rank == Senior {
                    if maturity <= now || maturity > self.terms.review {
                        return Err(R::InvalidTerms);
                    }
                    self.senior_lots.insert(id, (maturity, amount));
                    add(&mut f.senior, amount)?;
                } else {
                    add(&mut f.junior, amount)?;
                }
                add(&mut self.cash, amount)?;
            }
            Protection => {
                add(&mut self.protection, amount)?;
                add(&mut f.protection, amount)?;
            }
            Owner | Operating => {
                reserve_room(self.terms.ceiling, self.owner, self.operating, amount)?;
                if rank == Owner {
                    add(&mut self.owner, amount)?;
                } else {
                    add(&mut self.operating, amount)?;
                }
                add(&mut f.deposits, amount)?;
            }
        }
        Ok(())
    }

    fn admit(&self, due: u64, cash_at_risk: u64) -> Result<(), R> {
        if cash_at_risk == 0 || due <= self.quarter() || due > self.terms.review {
            return Err(R::InvalidTerms);
        }
        let result = self.assessment()?;
        if result.credit_bp == 0 {
            return Err(R::Closed);
        }
        if cash_at_risk > result.headroom {
            return Err(R::Limit);
        }
        Ok(())
    }

    fn repay(&mut self, loan: u64, amount: u64, fill: Option<PhoenixFillV1>) -> Result<(), R> {
        let l = self.loans.get_mut(&loan).ok_or(R::Evidence)?;
        if amount == 0 || amount > l.due_amount()? {
            return Err(R::Limit);
        }
        if l.external == 0 {
            if fill.is_some() {
                return Err(R::Unauthorized);
            }
            let senior = amount.min(l.senior);
            l.senior -= senior;
            l.junior -= amount - senior;
            l.marked = l.marked.saturating_sub(amount);
            return add(&mut self.cash, amount);
        }
        let r = retire_principal(amount, self.terms.retirement, fill)?;
        if let Some(trade) = r.purchase {
            reserve_room(self.terms.float, self.flows.certificates, 0, trade.retired)?;
            add(&mut self.flows.certificates, trade.retired)?;
            add(&mut self.flows.purchased, trade.spent)?;
        }
        add(&mut self.flows.retired, r.retired)?;
        add(&mut self.flows.reward, r.reward)?;
        add(&mut self.flows.collected, amount)?;
        l.external -= amount;
        if l.external == 0 {
            add(&mut self.protection, l.stake)?;
            l.stake = 0;
        }
        Ok(())
    }

    fn close(
        &mut self,
        report: ImportCloseV1,
        outside: u64,
        xor: u64,
        expires: u64,
        healthy: bool,
        resolution: bool,
    ) -> Result<(), R> {
        let now = report.quarter;
        if self.quarter().checked_add(1) != Some(now) {
            return Err(R::Stale);
        }
        if report.imports > report.outward
            || report.draw > report.imports
            || xor == 0
            || outside == 0
        {
            return Err(R::Evidence);
        }
        let expired = expires <= now;
        if expired && report.draw > 0 {
            return Err(R::Expired);
        }
        let spent = mul_ceil(report.draw, xor, outside)?;
        // Charge the operating tranche first. Spending the owner's earmark
        // prematurely would leave too much eligible for a later release.
        let operating = self.operating.min(spent);
        self.operating -= operating;
        take(&mut self.owner, spent - operating)?;
        add(&mut self.flows.imports, spent)?;
        // An expired quote or disrupted project breaks the clean-close streak
        // even when the current invoice was zero.
        self.imports.push(ImportCloseV1 {
            diverted: report.diverted || expired || !healthy || resolution,
            ..report
        });
        if self.imports.len() > 7 {
            self.imports.remove(0);
        }
        self.healthy = healthy && !expired && report.missed == 0 && !report.diverted;
        self.resolution = resolution;
        if expired {
            self.gap = self.terms.ceiling - self.owner - self.operating;
        } else {
            let release = ImportReserveV1 {
                operating: self.operating,
                owner: self.owner,
                ordinary: self.terms.ordinary,
                ceiling: self.terms.ceiling,
                outside,
                xor,
                expires_at: expires,
            }
            .release(now, &self.imports)?;
            self.gap = release.gap;
            take(&mut self.operating, release.released)?;
            add(&mut self.cash, release.released)?;
            add(&mut self.flows.released, release.released)?;
        }
        let c = self.capital()?;
        add(&mut self.flows.accrued, c.coupon)?;
        let free = self.cash.saturating_sub(self.terms.reserve.cash_floor);
        let paid = free.min(sum([c.coupon, c.arrears])?);
        take(&mut self.cash, paid)?;
        add(&mut self.flows.coupons, paid)?;
        let available = (free - paid).saturating_sub(c.coupon);
        let updated = settle_exits(now, available, &self.exits)?;
        let settled = sum(updated.iter().map(|e| e.settled))?;
        take(&mut self.cash, settled - self.flows.withdrawals)?;
        self.flows.withdrawals = settled;
        self.exits = updated;
        self.fresh.push(std::mem::take(&mut self.fresh_exits));
        if self.fresh.len() > 4 {
            self.fresh.remove(0);
        }
        let c = self.capital()?;
        let t = self.terms.reserve;
        let candidate = c.assess(t, RegimeV1::Green, 0, self.forecast())?.regime;
        let count = |prior: u32, threshold| {
            if candidate <= threshold {
                prior.saturating_add(1).min(t.recovery_closes)
            } else {
                0
            }
        };
        self.qualified = count(self.qualified, RegimeV1::Yellow);
        self.green = count(self.green, RegimeV1::Green);
        self.regime = candidate.max(t.recovery_floor(self.regime, self.qualified, self.green));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
