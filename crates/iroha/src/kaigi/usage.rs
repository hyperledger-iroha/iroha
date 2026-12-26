//! Payment for service in a call.
//!
//! The host sets a tariff. A member who agrees to it pays a deposit into the ledger's custody
//! ([`KaigiUsagePayer::fund`]). That instruction is the payment authorization, and the deposit is
//! the most the member can lose.
//!
//! While the call runs, the member measures the service it receives and sends the host a signed
//! voucher from time to time ([`KaigiUsagePayer::acknowledge`]). A voucher states the cumulative
//! time since the deposit, so the host needs only the newest one. The host claims with it
//! ([`KaigiUsagePayee::claim`]). The ledger pays the price of the acknowledged time, and never
//! for more time than it saw the member in the call.
//!
//! # What counts as service
//!
//! Time counts while authenticated frames arrive. An interval between two frames counts if it is
//! not longer than [`KAIGI_SERVICE_GAP`]. A longer silence does not count at all, so an outage is
//! free. A host that has nothing to say sends a small frame now and then. A completed handshake,
//! a seat in the room and a report by the host never count.
//!
//! # Who risks what
//!
//! Nobody has to trust the other side for more than the time between two vouchers. A member that
//! stops acknowledging has received that much unpaid service, and the host stops serving it. A
//! host that stops serving gets no further voucher, and the rest of the deposit goes back.
//! There is no dispute to decide on the ledger: it pays what the member signed, or nothing.

use std::{
    num::NonZeroU64,
    time::{Duration, Instant},
};

use iroha_crypto::Hash;
use iroha_data_model::{
    isi::kaigi_session::{ClaimKaigiUsageV1, FundKaigiUsageV1},
    kaigi::session::{KaigiDepositV1, KaigiTariffV1, KaigiUsageVoucherBodyV1, KaigiUsageVoucherV1},
};
use iroha_primitives::numeric::Quantity;

use super::*;

/// Longest silence between two authenticated frames that still counts as service.
pub const KAIGI_SERVICE_GAP: Duration = Duration::from_secs(5);

fn voucher_key(key: &KeyPair) -> Result<[u8; 32]> {
    key.public_key()
        .try_to_bytes()
        .ok()
        .filter(|(algorithm, _)| *algorithm == Algorithm::Ed25519)
        .and_then(|(_, bytes)| bytes.try_into().ok())
        .ok_or(KaigiMediaError::Usage)
}

/// The paying member's side of one deposit.
///
/// Keep the voucher key for as long as the deposit is open. Someone who holds it can acknowledge
/// service the member never received, up to the deposit and the time the member was in the call.
pub struct KaigiUsagePayer {
    body: KaigiUsageVoucherBodyV1,
    key: KeyPair,
    /// Service acknowledged in the newest voucher.
    signed_ms: u64,
    /// Service before this object was made.
    earlier_ms: u64,
    received: Duration,
    last_frame: Option<Instant>,
    limit_ms: u64,
}

impl KaigiUsagePayer {
    /// Instruction that agrees to the call's tariff and moves `amount` into custody.
    ///
    /// Show the member the tariff first. Use a new Ed25519 key for each deposit. The same key
    /// again adds to a deposit that is still open.
    ///
    /// # Errors
    /// Fails for a call without a tariff and for a voucher key that is not Ed25519.
    pub fn fund(call: &KaigiCallV1, key: &KeyPair, amount: Quantity) -> Result<FundKaigiUsageV1> {
        Ok(FundKaigiUsageV1 {
            call_id: call.id.clone(),
            instance: call.instance,
            tariff: call.tariff.clone().ok_or(KaigiMediaError::Usage)?,
            voucher_key: voucher_key(key)?,
            amount,
        })
    }

    /// Meter service against a deposit that is on the ledger.
    ///
    /// `earlier_ms` is [`Self::acknowledged_ms`] of a previous run of the application, or zero.
    /// Losing it costs the member nothing, but the host sees no progress until the new count
    /// passes the old one. `limit_ms` is the most service the member will ever acknowledge.
    ///
    /// # Errors
    /// Fails when `key` does not belong to the deposit.
    pub fn new(
        network: &NetworkId,
        call: &KaigiCallV1,
        payer: AccountId,
        deposit: &KaigiDepositV1,
        key: KeyPair,
        earlier_ms: u64,
        limit_ms: u64,
    ) -> Result<Self> {
        if voucher_key(&key)? != deposit.voucher_key {
            return Err(KaigiMediaError::Usage);
        }
        let earlier_ms = earlier_ms.max(deposit.claimed_ms);
        Ok(Self {
            body: KaigiUsageVoucherBodyV1 {
                network: *network,
                instance: call.instance,
                payer,
                serial: deposit.serial,
                cumulative_ms: NonZeroU64::MIN,
            },
            key,
            signed_ms: earlier_ms,
            earlier_ms,
            received: Duration::ZERO,
            last_frame: None,
            limit_ms,
        })
    }

    /// Count one frame of the paid service. Call it after `open` has returned the frame, and for
    /// no other bytes.
    pub fn frame_received(&mut self) {
        self.frame_at(Instant::now());
    }

    fn frame_at(&mut self, now: Instant) {
        let silence = self
            .last_frame
            .replace(now)
            .map(|last| now.saturating_duration_since(last));
        if let Some(silence) = silence
            && silence <= KAIGI_SERVICE_GAP
        {
            self.received = self.received.saturating_add(silence);
        }
    }

    /// Service received since the deposit, whether or not it was acknowledged.
    #[must_use]
    pub fn received_ms(&self) -> u64 {
        u64::try_from(self.received.as_millis())
            .unwrap_or(u64::MAX)
            .saturating_add(self.earlier_ms)
    }

    /// Service the newest voucher acknowledges. Store it to resume after a restart.
    #[must_use]
    pub const fn acknowledged_ms(&self) -> u64 {
        self.signed_ms
    }

    /// Sign a voucher for the service received so far. Returns `None` when nothing was received
    /// since the last one. Send that one again if it got lost.
    ///
    /// # Errors
    /// [`KaigiMediaError::Budget`] once a voucher for the whole limit was signed and more service
    /// arrived.
    pub fn acknowledge(&mut self) -> Result<Option<KaigiUsageVoucherV1>> {
        let received = self.received_ms();
        let cumulative = received.min(self.limit_ms);
        if cumulative <= self.signed_ms {
            return if received > self.signed_ms {
                Err(KaigiMediaError::Budget)
            } else {
                Ok(None)
            };
        }
        let mut body = self.body.clone();
        body.cumulative_ms = NonZeroU64::new(cumulative).ok_or(KaigiMediaError::Usage)?;
        let voucher = body
            .sign(self.key.private_key())
            .map_err(|_| KaigiMediaError::Authentication)?;
        self.signed_ms = cumulative;
        Ok(Some(voucher))
    }
}

/// The host's side of one member's deposit.
pub struct KaigiUsagePayee {
    network: NetworkId,
    call: KaigiId,
    instance: Hash,
    tariff: KaigiTariffV1,
    payer: AccountId,
    deposit: KaigiDepositV1,
    newest: Option<KaigiUsageVoucherV1>,
}

impl KaigiUsagePayee {
    /// Collect vouchers against a deposit that is on the ledger.
    ///
    /// # Errors
    /// Fails for a call without a tariff.
    pub fn new(
        network: &NetworkId,
        call: &KaigiCallV1,
        payer: AccountId,
        deposit: KaigiDepositV1,
    ) -> Result<Self> {
        Ok(Self {
            network: *network,
            call: call.id.clone(),
            instance: call.instance,
            tariff: call.tariff.clone().ok_or(KaigiMediaError::Usage)?,
            payer,
            deposit,
            newest: None,
        })
    }

    /// Take over a newer ledger row of the same deposit, after a claim or a further payment.
    ///
    /// # Errors
    /// Refuses the row of another deposit.
    pub fn refresh(&mut self, deposit: KaigiDepositV1) -> Result<()> {
        if (deposit.serial, deposit.voucher_key) != (self.deposit.serial, self.deposit.voucher_key)
        {
            return Err(KaigiMediaError::Usage);
        }
        self.deposit = deposit;
        Ok(())
    }

    /// Check a voucher and keep it if it is the newest. Returns the cumulative time it
    /// acknowledges.
    ///
    /// Compare that with the service actually sent. Stop serving a member whose vouchers stay
    /// behind by more than the host is ready to lose.
    ///
    /// # Errors
    /// Refuses a voucher for another network, call, member or deposit, a forged one, and one that
    /// acknowledges no more than an earlier voucher or claim.
    pub fn accept(&mut self, voucher: KaigiUsageVoucherV1) -> Result<u64> {
        let body = &voucher.body;
        if body.network != self.network
            || body.instance != self.instance
            || body.payer != self.payer
            || body.serial != self.deposit.serial
        {
            return Err(KaigiMediaError::Usage);
        }
        voucher
            .verify(&self.deposit.voucher_key)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let cumulative = body.cumulative_ms.get();
        if cumulative <= self.acknowledged_ms() {
            return Err(KaigiMediaError::Replay);
        }
        self.newest = Some(voucher);
        Ok(cumulative)
    }

    /// Service the member has acknowledged so far.
    #[must_use]
    pub fn acknowledged_ms(&self) -> u64 {
        self.newest
            .as_ref()
            .map_or(0, |voucher| voucher.body.cumulative_ms.get())
            .max(self.deposit.claimed_ms)
    }

    /// Whether the deposit cannot pay for `served_ms` of service. `scale` is the number of decimal
    /// places of the asset. Ask the member to pay in more, or stop serving.
    ///
    /// # Errors
    /// Fails when the price leaves the asset's numeric domain.
    pub fn is_exhausted(&self, served_ms: u64, scale: u32) -> Result<bool> {
        self.tariff
            .charge(served_ms, scale)
            .map(|price| price > self.deposit.funded)
            .map_err(|_| KaigiMediaError::Usage)
    }

    /// What a claim in a block at `now_ms` would pay.
    ///
    /// # Errors
    /// Fails for another call, and when the price leaves the asset's numeric domain.
    pub fn claimable(&self, call: &KaigiCallV1, now_ms: u64, scale: u32) -> Result<Quantity> {
        if call.instance != self.instance {
            return Err(KaigiMediaError::Usage);
        }
        let (_, earned) = self
            .deposit
            .earned(call, &self.tariff, self.acknowledged_ms(), now_ms, scale)
            .map_err(|_| KaigiMediaError::Usage)?;
        Ok(earned
            .checked_sub(&self.deposit.paid)
            .unwrap_or_else(|_| Quantity::zero()))
    }

    /// Instruction that claims everything the newest voucher is worth. Returns `None` without a
    /// voucher that is newer than the last claim.
    ///
    /// Claim before the tariff's claim window ends. It opens when the member leaves or the call
    /// closes. Any account can submit the instruction. The ledger always pays the host.
    #[must_use]
    pub fn claim(&self) -> Option<ClaimKaigiUsageV1> {
        self.newest
            .as_ref()
            .filter(|voucher| voucher.body.cumulative_ms.get() > self.deposit.claimed_ms)
            .map(|voucher| ClaimKaigiUsageV1 {
                call_id: self.call.clone(),
                voucher: voucher.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::asset::AssetDefinitionId;
    use iroha_model_base::domain::DomainId;

    use super::*;
    use crate::kaigi::tests::{account, key, network, room};

    const START: u64 = 1_000;

    fn paid_room() -> KaigiCallV1 {
        let mut call = room(&key(1), &[&key(2)]).call;
        call.tariff = Some(KaigiTariffV1 {
            asset: AssetDefinitionId::derive_from_components(
                DomainId::try_new("kaigi", "universal").unwrap(),
                "credit".parse().unwrap(),
            ),
            // One unit for each millisecond.
            price_per_minute: Quantity::from(60_000_u32),
            claim_window_ms: 600_000,
        });
        call.next_deposit = 1;
        call.open_deposits = 1;
        call
    }

    fn deposit(key: &KeyPair) -> KaigiDepositV1 {
        KaigiDepositV1 {
            serial: 0,
            voucher_key: voucher_key(key).unwrap(),
            funded: Quantity::from(10_000_u32),
            paid: Quantity::zero(),
            claimed_ms: 0,
            metered_ms: 0,
            present_since_ms: Some(START),
            departed_at_ms: None,
        }
    }

    fn payer(earlier_ms: u64, limit_ms: u64) -> KaigiUsagePayer {
        KaigiUsagePayer::new(
            &network(1),
            &paid_room(),
            account(&key(2)),
            &deposit(&key(9)),
            key(9),
            earlier_ms,
            limit_ms,
        )
        .unwrap()
    }

    fn payee() -> KaigiUsagePayee {
        KaigiUsagePayee::new(
            &network(1),
            &paid_room(),
            account(&key(2)),
            deposit(&key(9)),
        )
        .unwrap()
    }

    /// Deliver frames `step` apart for `total`, starting where the last call stopped.
    fn serve(payer: &mut KaigiUsagePayer, total: Duration, step: Duration) {
        let mut now = payer.last_frame.unwrap_or_else(|| {
            let start = Instant::now();
            payer.frame_at(start);
            start
        });
        let end = now + total;
        while now < end {
            now += step;
            payer.frame_at(now);
        }
    }

    #[test]
    fn only_time_with_frames_counts_and_an_outage_is_free() {
        let mut payer = payer(0, u64::MAX);
        assert_eq!(payer.acknowledge(), Ok(None));
        payer.frame_received();
        // One frame proves no duration.
        assert_eq!(payer.acknowledge(), Ok(None));
        serve(
            &mut payer,
            Duration::from_secs(10),
            Duration::from_millis(100),
        );
        assert_eq!(payer.received_ms(), 10_000);
        let after_outage = payer.last_frame.unwrap() + KAIGI_SERVICE_GAP + Duration::from_millis(1);
        payer.frame_at(after_outage);
        assert_eq!(payer.received_ms(), 10_000);
        payer.frame_at(after_outage + KAIGI_SERVICE_GAP);
        assert_eq!(payer.received_ms(), 15_000);
        // A clock that stands still or runs back adds nothing.
        payer.frame_at(after_outage);
        assert_eq!(payer.received_ms(), 15_000);
    }

    #[test]
    fn a_host_claims_what_the_member_acknowledged_and_nothing_twice() {
        let call = paid_room();
        let (mut payer, mut payee) = (payer(0, u64::MAX), payee());
        assert!(payee.claim().is_none());
        assert_eq!(
            payee.claimable(&call, START + 9_000, 0),
            Ok(Quantity::zero())
        );
        serve(
            &mut payer,
            Duration::from_secs(2),
            Duration::from_millis(50),
        );
        let first = payer.acknowledge().unwrap().unwrap();
        // The next voucher needs new service.
        assert_eq!(payer.acknowledge(), Ok(None));
        assert_eq!(payee.accept(first.clone()), Ok(2_000));
        assert_eq!(payee.accept(first.clone()), Err(KaigiMediaError::Replay));
        assert_eq!(payee.claim().unwrap().voucher, first);
        assert_eq!(
            payee.claimable(&call, START + 9_000, 0),
            Ok(Quantity::from(2_000_u32))
        );
        // The ledger saw the member for one second only.
        assert_eq!(
            payee.claimable(&call, START + 1_000, 0),
            Ok(Quantity::from(1_000_u32))
        );
        serve(
            &mut payer,
            Duration::from_secs(1),
            Duration::from_millis(50),
        );
        let second = payer.acknowledge().unwrap().unwrap();
        // The host lost nothing by never seeing a voucher in between.
        assert_eq!(payee.accept(second.clone()), Ok(3_000));
        assert_eq!(payee.accept(first), Err(KaigiMediaError::Replay));
        let mut paid = deposit(&key(9));
        paid.claimed_ms = 3_000;
        paid.paid = Quantity::from(3_000_u32);
        payee.refresh(paid.clone()).unwrap();
        assert!(payee.claim().is_none());
        assert_eq!(
            payee.claimable(&call, START + 9_000, 0),
            Ok(Quantity::zero())
        );
        paid.serial = 1;
        assert_eq!(payee.refresh(paid), Err(KaigiMediaError::Usage));
        assert_eq!(payee.is_exhausted(10_000, 0), Ok(false));
        assert_eq!(payee.is_exhausted(10_001, 0), Ok(true));
    }

    #[test]
    fn a_voucher_serves_one_call_one_member_and_one_deposit() {
        let mut payer = payer(0, u64::MAX);
        serve(
            &mut payer,
            Duration::from_secs(1),
            Duration::from_millis(50),
        );
        let honest = payer.acknowledge().unwrap().unwrap();
        type Change = fn(&mut KaigiUsageVoucherBodyV1);
        let changes: [Change; 4] = [
            |body| body.network = network(2),
            |body| body.instance = Hash::new(b"another run"),
            |body| body.payer = account(&key(3)),
            |body| body.serial = 1,
        ];
        for change in changes {
            let mut body = honest.body.clone();
            change(&mut body);
            // Even the right key cannot move an acknowledgement elsewhere.
            let voucher = body.sign(key(9).private_key()).unwrap();
            assert_eq!(payee().accept(voucher), Err(KaigiMediaError::Usage));
        }
        let mut inflated = honest.clone();
        inflated.body.cumulative_ms = NonZeroU64::new(9_000).unwrap();
        assert_eq!(
            payee().accept(inflated),
            Err(KaigiMediaError::Authentication)
        );
        let foreign = honest
            .body
            .clone()
            .sign(key(1).private_key())
            .expect("the host can sign, but not for the member");
        assert_eq!(
            payee().accept(foreign),
            Err(KaigiMediaError::Authentication)
        );
        assert_eq!(payee().accept(honest), Ok(1_000));
    }

    #[test]
    fn a_member_never_acknowledges_past_its_limit_and_resumes_where_it_stopped() {
        let mut payer = payer(500, 1_200);
        assert_eq!(payer.acknowledged_ms(), 500);
        serve(
            &mut payer,
            Duration::from_secs(1),
            Duration::from_millis(50),
        );
        let voucher = payer.acknowledge().unwrap().unwrap();
        assert_eq!(voucher.body.cumulative_ms.get(), 1_200);
        assert_eq!(payer.received_ms(), 1_500);
        assert_eq!(payer.acknowledge(), Err(KaigiMediaError::Budget));
        // What was claimed already is never claimed again after a lost count.
        let mut claimed = deposit(&key(9));
        claimed.claimed_ms = 800;
        let resumed = KaigiUsagePayer::new(
            &network(1),
            &paid_room(),
            account(&key(2)),
            &claimed,
            key(9),
            0,
            u64::MAX,
        )
        .unwrap();
        assert_eq!(resumed.acknowledged_ms(), 800);
    }

    #[test]
    fn a_deposit_repeats_the_tariff_and_needs_its_own_ed25519_key() {
        let call = paid_room();
        let amount = Quantity::from(60_000_u32);
        let fund = KaigiUsagePayer::fund(&call, &key(9), amount.clone()).unwrap();
        assert_eq!(Some(&fund.tariff), call.tariff.as_ref());
        assert_eq!(fund.instance, call.instance);
        assert_eq!(fund.voucher_key, voucher_key(&key(9)).unwrap());
        let mut free = call.clone();
        free.tariff = None;
        assert!(KaigiUsagePayer::fund(&free, &key(9), amount.clone()).is_err());
        assert!(
            KaigiUsagePayee::new(&network(1), &free, account(&key(2)), deposit(&key(9))).is_err()
        );
        let post_quantum = KeyPair::try_random_with_algorithm(Algorithm::MlDsa).unwrap();
        assert!(KaigiUsagePayer::fund(&call, &post_quantum, amount).is_err());
        assert!(
            KaigiUsagePayer::new(
                &network(1),
                &call,
                account(&key(2)),
                &deposit(&key(8)),
                key(9),
                0,
                1
            )
            .is_err()
        );
    }
}
