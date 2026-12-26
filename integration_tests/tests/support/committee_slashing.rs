//! Real-XOR custody of one finality-owned consensus slash on actual peers.
//!
//! The signed staking policy names a slash sink distinct from the stake escrow and a
//! partial slash fraction, so a committed penalty is an observable XOR transfer. Custody is
//! read from one committed tip; burned transaction fees are reconstructed from the
//! independently authenticated native chain, never from a node's own accounting.

use super::*;
use iroha::data_model::{
    block::consensus::{NexusFeeReceipt, PublicLaneStakingPolicy},
    nexus::{
        FeeDebitSource, PublicLanePreparationBalanceV1, PublicLanePreparationOperationV1,
        PublicLanePreparationRequestV1, PublicLanePrepareBondV1, PublicLanePrepareClaimV1,
    },
};
use iroha_test_samples::{BOB_ID, CARPENTER_ID};

/// Signed slash fraction of the qualification networks: one tenth of the exposure.
pub const SLASH_BPS: u16 = 1_000;

/// The original staking policy every qualification genesis signs.
///
/// Stake escrow and slash sink are two existing, separately owned genesis accounts, so a
/// consensus slash moves XOR between distinct custody balances instead of relabelling one.
pub fn signed_policy(xor: &AssetDefinitionId) -> PublicLaneStakingPolicy {
    let mut policy =
        iroha_genesis::default_staking_policy(xor.clone(), CARPENTER_ID.clone(), BOB_ID.clone());
    policy.max_slash_bps = SLASH_BPS;
    policy
}

/// The exact slash of `exposure` under the signed fraction.
pub fn slash_of(exposure: u64) -> Result<Quantity> {
    let slashed = u128::from(exposure) * u128::from(SLASH_BPS);
    ensure!(
        slashed % 10_000 == 0,
        "qualification exposure must slash to a whole quantity"
    );
    Ok(Quantity::from(u64::try_from(slashed / 10_000)?))
}

/// Escrow, sink and supply of the staking currency at one committed tip.
pub struct Custody {
    /// Committed height every value was read at.
    pub height: u64,
    block_hash: Hash,
    escrow: PublicLanePreparationBalanceV1,
    sink_balance: Quantity,
    supply: Quantity,
}

impl Custody {
    /// Bind the preparation's exact committed block, including across independent prefix reads.
    pub(super) fn authenticate(&self, chain: &[CertifiedBlock]) -> Result<()> {
        ensure!(
            chain.iter().any(|block| block.height() == self.height
                && Hash::from(block.block_hash()) == self.block_hash),
            "slash custody does not match the certified block at height {}",
            self.height
        );
        Ok(())
    }

    /// The withdrawal changes the escrow and fees reduce supply. Only the slash
    /// sink must still match the original application cut after all restarts.
    pub(super) fn verify_restored(
        &self,
        chain: &[CertifiedBlock],
        applied: &Self,
        escrow: &PublicLanePreparationBalanceV1,
        supply: &Quantity,
    ) -> Result<()> {
        applied.authenticate(chain)?;
        self.authenticate(chain)?;
        ensure!(
            chain.last().is_some_and(|tip| tip.height() == self.height)
                && self.height > applied.height
                && self.sink_balance == applied.sink_balance
                && self.escrow.asset == applied.escrow.asset
                && &self.escrow == escrow
                && &self.supply == supply,
            "restored tip, slash sink, escrow, reserves or XOR supply differs"
        );
        Ok(())
    }
}

/// Preview a self top-up from an unaffected voter's funded XOR balance.
/// The bootstrapped validators have not consented to third-party deposits.
fn custody_request(probe: &AccountId) -> PublicLanePreparationRequestV1 {
    PublicLanePreparationRequestV1 {
        lane_id: LaneId::SINGLE,
        valid_for_blocks: EPOCH,
        operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
            validator: probe.clone(),
            staker: probe.clone(),
            amount: 1_u64.into(),
        }),
    }
}

/// Read stake custody around one unchanged committed tip.
pub async fn custody(
    admin: &Client,
    policy: &PublicLaneStakingPolicy,
    escrow: &AssetId,
    probe: &AccountId,
    deadline: Instant,
) -> Result<Custody> {
    ensure!(
        escrow.account() == &policy.stake_escrow_account_id
            && escrow.definition() == &policy.stake_asset_id
            && policy.slash_sink_account_id != policy.stake_escrow_account_id,
        "slash custody requires the signed escrow and a distinct signed sink"
    );
    let sink = AssetId::with_scope(
        policy.stake_asset_id.clone(),
        policy.slash_sink_account_id.clone(),
        *escrow.scope(),
    );
    let request = custody_request(probe);
    let bounded = admin.client().with_request_deadline(deadline);
    let prepare = async || {
        committee_read_until(deadline, async || {
            bounded.nexus().prepare_public_lane_plan(&request).await
        })
        .await
    };
    loop {
        ensure!(
            Instant::now() < deadline,
            "slash custody observation deadline elapsed"
        );
        let before = prepare().await??;
        let (sink_balance, supply) = committee_observation_until(
            deadline,
            read_on_dedicated_thread({
                let admin = admin.clone();
                let sink = sink.clone();
                let definition = policy.stake_asset_id.clone();
                move || -> Result<(Quantity, Quantity)> {
                    let client = admin.client().with_request_deadline(deadline);
                    let balance = client.query_single(FindAssetById::new(sink.clone()))?;
                    let asset =
                        client.query_single(FindAssetDefinitionById::new(definition.clone()))?;
                    ensure!(
                        balance.id() == &sink && asset.id() == &definition,
                        "slash custody query returned a different sink or staking currency"
                    );
                    Ok((balance.value().clone(), asset.total_quantity().clone()))
                }
            }),
        )
        .await?
        .wrap_err("slash sink and supply worker failed")?;
        let after = prepare().await??;
        if before.observed_height != after.observed_height
            || before.observed_block_hash != after.observed_block_hash
        {
            continue;
        }
        ensure!(
            before == after
                && before.network_id == *admin.client().network_id()
                && before.request == request
                && before.xor_asset_definition_id == policy.stake_asset_id,
            "one committed tip returned inconsistent or foreign stake custody"
        );
        let row = before
            .balances
            .iter()
            .find(|row| &row.asset == escrow)
            .ok_or_else(|| eyre!("stake custody observation omitted the signed escrow"))?;
        ensure!(
            row.balance >= row.stake_reserved.checked_add(&row.rewards_reserved)?,
            "signed escrow does not cover its stake and reward reserves"
        );
        return Ok(Custody {
            height: before.observed_height,
            block_hash: before.observed_block_hash,
            escrow: row.clone(),
            sink_balance,
            supply,
        });
    }
}

/// Require that `recipient` has no claimable staking reward on this network.
///
/// A reward exists only as funded conversion of collected retail fees under a
/// Parliament-enacted payout lifecycle and pricing policy. A fresh network has neither:
/// pricing activates no earlier than thirty days after its enactment block, on a Honiara
/// month boundary, and only a closed earning month converts. Service, stake, a slash or a
/// withdrawal must therefore never produce a claim plan here.
pub async fn assert_no_reward_entitlement(admin: &Client, recipient: &AccountId) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    let bounded = admin.client().with_request_deadline(deadline);
    let parameters = committee_observation_until(
        deadline,
        read_on_dedicated_thread({
            let client = bounded.clone();
            move || Ok(client.query_single(FindParameters)?)
        }),
    )
    .await?
    .wrap_err("validation-fee registry worker failed")?;
    ensure!(
        !parameters
            .custom()
            .contains_key(&ValidationFeePolicyRegistryV1::parameter_id()),
        "a fresh qualification network cannot hold an enacted validation-fee policy"
    );
    let request = PublicLanePreparationRequestV1 {
        lane_id: LaneId::SINGLE,
        valid_for_blocks: EPOCH,
        operation: PublicLanePreparationOperationV1::ClaimRewards(PublicLanePrepareClaimV1 {
            recipient: recipient.clone(),
        }),
    };
    let result = committee_read_until(deadline, async || {
        bounded.nexus().prepare_public_lane_plan(&request).await
    })
    .await?;
    verify_staking_refusal(result, "no funded reward entitlement is available to claim")
}

/// Recompute one authority-paid burn against the original signed intent and fee limit.
pub(super) fn paid_burn<'a>(
    input: &TransactionEntrypoint,
    receipt: Option<&'a NexusFeeReceipt>,
    height: u64,
    xor: &AssetDefinitionId,
) -> Result<&'a Quantity> {
    let receipt = receipt.ok_or_else(|| eyre!("paid progress omitted fee settlement"))?;
    receipt
        .validate_for_network_input(input, height)
        .map_err(|error| eyre!(error))?;
    ensure!(
        receipt.lane_id == LaneId::SINGLE
            && receipt.dataspace_id == iroha_model_base::topology::DataSpaceId::UNIVERSAL
            && receipt.fee_asset_id == *xor
            && matches!(&receipt.debit_source, FeeDebitSource::Account(_)),
        "paid progress requires the authority's original XOR burn"
    );
    Ok(&receipt.fee_amount)
}

/// Each progress height after `start` carries one paid Log from the fixture's account.
fn burned_fees(chain: &[CertifiedBlock], start: u64, xor: &AssetDefinitionId) -> Result<Quantity> {
    let mut burned = Quantity::zero();
    let mut previous = start;
    for block in chain.iter().filter(|block| block.height() > start) {
        ensure!(
            previous.checked_add(1) == Some(block.height()),
            "missing or unordered progress block"
        );
        previous = block.height();
        ensure!(
            block.block().network_entrypoint_count() > 0,
            "slash interval omitted paid work"
        );
        for (index, input) in block.block().network_entrypoints().enumerate() {
            let (_, output) = block
                .block()
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| eyre!("paid progress omitted a Network output"))?;
            ensure!(output.result.0.is_ok(), "slash progress transaction failed");
            burned = burned.checked_add(paid_burn(
                input,
                output.result.nexus_fee_receipt(),
                block.height(),
                xor,
            )?)?;
        }
    }
    ensure!(previous > start, "no paid progress after height {start}");
    Ok(burned)
}

/// Require exactly one consensus slash of `slashed` between two custody observations.
///
/// `chain` is the independently authenticated native chain through `after.height`. The
/// escrow loses the slashed principal and its stake reserve, the distinct sink receives the
/// same quantity, and the currency supply changes only by the authenticated fee burns.
pub fn assert_slashed(
    before: &Custody,
    after: &Custody,
    chain: &[CertifiedBlock],
    xor: &AssetDefinitionId,
    slashed: &Quantity,
) -> Result<()> {
    ensure!(
        before.height < after.height
            && chain.last().is_some_and(|tip| tip.height() == after.height)
            && !slashed.is_zero(),
        "slash accounting requires a positive penalty over one authenticated interval"
    );
    before.authenticate(chain)?;
    after.authenticate(chain)?;
    let burned = burned_fees(chain, before.height, xor)?;
    assert_slash_transfer(before, after, xor, slashed, &burned)
}

fn assert_slash_transfer(
    before: &Custody,
    after: &Custody,
    xor: &AssetDefinitionId,
    slashed: &Quantity,
    burned: &Quantity,
) -> Result<()> {
    ensure!(
        before.escrow.asset == after.escrow.asset
            && before.escrow.asset.definition() == xor
            && before.escrow.balance.checked_sub(slashed)? == after.escrow.balance
            && before.escrow.stake_reserved.checked_sub(slashed)? == after.escrow.stake_reserved
            && before.escrow.rewards_reserved == after.escrow.rewards_reserved
            && before.sink_balance.checked_add(slashed)? == after.sink_balance
            && before.supply.checked_sub(burned)? == after.supply,
        "consensus slash did not move exactly the signed fraction from stake escrow to the signed sink"
    );
    Ok(())
}

/// Four bonded genesis voters and one separately running, never-admitted candidate process.
///
/// One voter's operator double-signs the next height. The honest daemons retain the
/// conflict, an honest leader admits it with ordinary paid work, and after the signed delay
/// the mandatory penalty moves one tenth of the offender's real XOR bond to the signed sink.
/// The slashed seat keeps voting: an obligated seat leaves only by certified replacement.
#[cfg(unix)]
pub async fn run_double_sign_qualification() -> Result<()> {
    const SEED: &str = "npos-double-sign-slash";
    const BOND: u64 = 1_000;
    init_instruction_registry();
    let npos = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(EPOCH).expect("nonzero epoch"),
        min_self_bond: BOND.into(),
        evidence_horizon_blocks: EPOCH * 2,
        slashing_delay_blocks: SLASHING_DELAY,
        ..SumeragiNposParameters::default()
    };
    let xor: AssetDefinitionId = npos.xor_asset_definition_id.clone();
    ensure!(
        xor.to_string() == TAIRA_XOR,
        "staking must use real genesis-pinned XOR"
    );
    npos.validate().map_err(|error| eyre!(error))?;
    let policy = signed_policy(&xor);
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_max_validator_capacity(7)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_npos_genesis_bootstrap(BOND.into())
        .with_genesis_staking_policy(policy.clone())
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(NonZeroU64::new(EPOCH).expect("nonzero epoch")),
        )))
        .with_committee_validator_p2p_bootstrap(CommitteeValidatorP2pBootstrap::new(1)?)?
        .with_config_layer(|layer| {
            layer.write(["logger", "filter"], "info,iroha_core::sumeragi=debug");
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )));
    let network = sandbox::build_network_or_skip(builder, SEED).ok_or_else(|| {
        eyre!("double-sign qualification requires an actual five-process disposable network")
    })?;
    let result = Box::pin(async {
        network.start_all().await?;
        network.ensure_blocks(1).await?;
        let admin = rebind_blocking_client(&network.client(), |builder| {
            builder.transaction_status_timeout = WAIT;
        });
        let genesis_hash = network.genesis().0.hash();
        let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
            .sumeragi_context
            .root_scope;
        let network_id = network.network_id();
        let escrow = validator_xor_escrow(&network.genesis(), &xor)?;
        let voters = network
            .validators()
            .iter()
            .map(iroha_test_network::NetworkPeer::id)
            .collect::<Vec<_>>();
        let voter_set = voters.iter().cloned().collect::<BTreeSet<_>>();
        let carrier = network
            .committee_validators()
            .first()
            .ok_or_else(|| eyre!("fixture has no separately running non-voting process"))?
            .id();
        let offender_process = network
            .validators()
            .last()
            .ok_or_else(|| eyre!("fixture has no voters"))?;
        let offender = offender_process.id();
        let probe = network.validators()[0].account_id();
        ensure!(
            probe != offender_process.account_id() && !voter_set.contains(&carrier),
            "fixture must separate the offender, the custody probe and the transport process"
        );
        let authenticated = |height: u64| {
            let admin = admin.clone();
            async move {
                read_on_dedicated_thread(move || {
                    read_contiguous_finality_chain(
                        &admin,
                        network_id,
                        genesis_hash,
                        height,
                        root_scope,
                    )
                })
                .await
                .wrap_err("slash finality worker failed")
                .map(|(_, chain)| chain)
            }
        };

        // Ordinary paid progress first: the offence must be judged by committed history.
        advance_to_height(&network, &voters, 3).await?;
        let before = custody(&admin, &policy, &escrow, &probe, Instant::now() + WAIT).await?;
        let chain = authenticated(before.height).await?;
        before.authenticate(&chain)?;
        let tip = chain
            .last()
            .ok_or_else(|| eyre!("no authenticated tip before the offence"))?;
        verify_equal_vote_context(tip, &voter_set)?;

        let sign = committee_equivocation::double_sign(&network, &carrier, &offender, tip).await?;
        ensure!(
            sign.height == before.height + 1 && sign.offender == offender,
            "double-sign must name the first uncommitted height of the observed custody"
        );
        // The custody probe's own node, an honest voter, reads the committed evidence.
        let penalty = committee_equivocation::await_applied_penalty(
            &network,
            &voters,
            &network.validators()[0],
            &sign,
            SLASHING_DELAY,
        )
        .await?;
        let after = custody(&admin, &policy, &escrow, &probe, Instant::now() + WAIT).await?;
        ensure!(
            after.height == penalty.applied_height
                && penalty.applied_height == penalty.admitted_height + SLASHING_DELAY,
            "custody must be observed at the exact height that applied the penalty"
        );
        let chain = authenticated(after.height).await?;
        let slashed =
            penalty.verify_history(&chain, &sign, &offender_process.account_id(), &policy, BOND)?;
        assert_slashed(&before, &after, &chain, &xor, &slashed)?;
        for block in chain.iter().filter(|block| block.height() > before.height) {
            verify_equal_vote_context(block, &voter_set)?;
        }
        assert_no_reward_entitlement(&admin, &offender_process.account_id()).await?;

        // The slashed seat is still obligated: the same exact quorum keeps finalizing paid
        // work, and no further penalty follows the single committed offence.
        advance_to_height(&network, &voters, after.height + 2).await?;
        let settled = custody(&admin, &policy, &escrow, &probe, Instant::now() + WAIT).await?;
        let chain = authenticated(settled.height).await?;
        before.authenticate(&chain)?;
        after.authenticate(&chain)?;
        settled.authenticate(&chain)?;
        penalty.verify_history(&chain, &sign, &offender_process.account_id(), &policy, BOND)?;
        ensure!(
            settled.height == after.height + 2
                && settled.escrow == after.escrow
                && settled.sink_balance == after.sink_balance
                && after
                    .supply
                    .checked_sub(&burned_fees(&chain, after.height, &xor)?)?
                    == settled.supply,
            "one committed offence was penalized more than once"
        );
        for block in chain.iter().filter(|block| block.height() > after.height) {
            verify_equal_vote_context(block, &voter_set)?;
        }
        Ok(())
    })
    .await;
    let closure = shutdown_all_cleanly(&network).await;
    Box::pin(network.shutdown_and_release()).await;
    match (result, closure) {
        (Ok(()), closure) => closure,
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(closure)) => Err(error).wrap_err(format!(
            "validator process closure also failed: {closure:#}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_custody_preview_uses_the_probes_own_liquid_xor() {
        let request = custody_request(&BOB_ID);
        assert_eq!(request.lane_id, LaneId::SINGLE);
        assert_eq!(request.valid_for_blocks, EPOCH);
        let PublicLanePreparationOperationV1::Bond(bond) = request.operation else {
            panic!("expected a bond preview");
        };
        assert_eq!(bond.validator, *BOB_ID);
        assert_eq!(bond.staker, bond.validator);
        assert_eq!(bond.amount, Quantity::from(1_u64));
    }

    #[test]
    fn paid_burn_requires_the_original_signed_fee_limit_and_output() -> Result<()> {
        use iroha::data_model::{
            block::{BlockHeader, consensus::NexusFeeScheduleInputs},
            transaction::{FeeChargeKind, FeeChargeLimit, TransactionBuilder, fee_metered_bytes},
        };
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        let network = NetworkId::from_genesis_hash(
            iroha::crypto::HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                b"burn fixture",
            )),
        );
        let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, xor.clone(), 2_u64.into());
        let tx = TransactionBuilder::new(
            network,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(vec![limit], None),
        )
        .sign(iroha_test_samples::ALICE_KEYPAIR.private_key());
        let payload_bytes = u64::try_from(norito::canonical_frame_len(tx.payload())?)?;
        let tx_bytes_len = u64::try_from(fee_metered_bytes(&tx)?)?;
        assert!(
            tx_bytes_len > payload_bytes,
            "the authority witness is billed"
        );
        let input = TransactionEntrypoint::External(tx);
        let mut receipt = NexusFeeReceipt {
            version: NexusFeeReceipt::VERSION,
            source_id: *Hash::from(input.hash()).as_ref(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(0),
            lane_id: LaneId::SINGLE,
            block_height: 4,
            debit_source: FeeDebitSource::Account(ALICE_ID.clone()),
            fee_asset_id: xor.clone(),
            program_revision: None,
            lease_id: None,
            fee_amount: 2_u64.into(),
            settlement: iroha::data_model::block::consensus::NexusFeeSettlementV1::Burn,
            schedule: NexusFeeScheduleInputs {
                tx_bytes_len,
                instruction_count: 0,
                gas_used: 0,
                base_fee: 2_u64.into(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: Quantity::zero(),
                per_gas_unit_fee: Quantity::zero(),
            },
        };
        assert_eq!(
            paid_burn(&input, Some(&receipt), 4, &xor)?,
            &Quantity::from(2_u64)
        );
        assert!(paid_burn(&input, None, 4, &xor).is_err());
        assert!(paid_burn(&input, Some(&receipt), 5, &xor).is_err());
        receipt.lane_id = LaneId::new(1);
        assert!(paid_burn(&input, Some(&receipt), 4, &xor).is_err());
        receipt.lane_id = LaneId::SINGLE;
        receipt.dataspace_id = iroha_model_base::topology::DataSpaceId::new(1);
        assert!(paid_burn(&input, Some(&receipt), 4, &xor).is_err());
        receipt.dataspace_id = iroha_model_base::topology::DataSpaceId::UNIVERSAL;
        assert!(paid_burn(&input, Some(&receipt), 4, &xor).is_ok());
        receipt.schedule.tx_bytes_len = payload_bytes;
        assert!(paid_burn(&input, Some(&receipt), 4, &xor).is_err());
        receipt.schedule.tx_bytes_len = tx_bytes_len;
        for amount in [0_u64, 3] {
            receipt.fee_amount = amount.into();
            receipt.schedule.base_fee = amount.into();
            assert!(paid_burn(&input, Some(&receipt), 4, &xor).is_err());
        }
        Ok(())
    }

    #[test]
    fn custody_requires_both_height_and_hash_of_the_certified_block() -> Result<()> {
        use iroha_core::{
            state::World,
            sumeragi::{
                certified_chain::CertifiedChain,
                test_chain::{CertifiedTestChain, TestChainConfig},
            },
        };
        let mut fixture = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000))
            .map_err(|error| eyre!("certified custody fixture: {error:?}"))?;
        for _ in 2..=4 {
            fixture.commit(Vec::new());
        }
        let view = fixture.state().view();
        let source = CertifiedChain::new(&view).map_err(|error| eyre!("{error:?}"))?;
        let chain = (2..=4)
            .map(|height| source.certified(height).map_err(|error| eyre!("{error:?}")))
            .collect::<Result<Vec<_>>>()?;
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        let at = |block: &CertifiedBlock| Custody {
            height: block.height(),
            block_hash: Hash::from(block.block_hash()),
            escrow: PublicLanePreparationBalanceV1 {
                asset: AssetId::new(xor.clone(), CARPENTER_ID.clone()),
                balance: 1_000_u64.into(),
                stake_reserved: 900_u64.into(),
                rewards_reserved: 10_u64.into(),
            },
            sink_balance: 100_u64.into(),
            supply: 2_000_u64.into(),
        };
        let mut observed = at(&chain[0]);
        observed.authenticate(&chain)?;
        observed.height = 3;
        assert!(observed.authenticate(&chain).is_err());
        observed.height = 2;
        observed.block_hash = Hash::new(b"other block at height two");
        assert!(observed.authenticate(&chain).is_err());
        let mut applied = at(&chain[0]);
        applied.escrow.balance = 1_100_u64.into();
        applied.escrow.stake_reserved = 1_000_u64.into();
        applied.supply = 2_002_u64.into();
        let survivor = at(&chain[2]);
        let check = |peer: &Custody| {
            peer.verify_restored(&chain, &applied, &survivor.escrow, &survivor.supply)
        };
        check(&survivor)?;
        assert!(check(&at(&chain[1])).is_err(), "stale certified cut");
        for mutation in 0..7 {
            let mut peer = at(&chain[2]);
            match mutation {
                0 => peer.block_hash = Hash::new(b"foreign restored tip"),
                1 => peer.sink_balance = 200_u64.into(),
                2 => peer.escrow.asset = AssetId::new(xor.clone(), BOB_ID.clone()),
                3 => peer.escrow.balance = 999_u64.into(),
                4 => peer.escrow.stake_reserved = 899_u64.into(),
                5 => peer.escrow.rewards_reserved = 11_u64.into(),
                _ => peer.supply = 2_001_u64.into(),
            }
            assert!(
                check(&peer).is_err(),
                "accepted custody mutation {mutation}"
            );
        }
        assert!(
            survivor
                .verify_restored(&chain, &observed, &survivor.escrow, &survivor.supply)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn signed_policy_separates_escrow_from_sink_and_slashes_one_tenth() -> Result<()> {
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        let policy = signed_policy(&xor);
        policy.validate().map_err(|error| eyre!("{error}"))?;
        ensure!(
            policy.stake_asset_id == xor
                && policy.stake_escrow_account_id != policy.slash_sink_account_id
                && policy.max_slash_bps == SLASH_BPS,
            "qualification policy lost its distinct sink or partial slash"
        );
        assert_eq!(slash_of(1_000)?, Quantity::from(100_u64));
        assert_eq!(slash_of(2_000)?, Quantity::from(200_u64));
        assert!(slash_of(1_005).is_err());
        Ok(())
    }

    #[test]
    fn slash_accounting_requires_exact_escrow_sink_and_supply_movement() -> Result<()> {
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        let observed = |height, escrow: u64, reserved: u64, sink: u64, supply: u64| Custody {
            height,
            block_hash: Hash::new(b"custody observation"),
            escrow: PublicLanePreparationBalanceV1 {
                asset: AssetId::new(xor.clone(), CARPENTER_ID.clone()),
                balance: escrow.into(),
                stake_reserved: reserved.into(),
                rewards_reserved: Quantity::zero(),
            },
            sink_balance: sink.into(),
            supply: supply.into(),
        };
        let before = observed(3, 4_000, 4_000, 10, 9_000);
        // An interval without an authenticated tip at the observed height is refused
        // before any balance is compared.
        assert!(
            assert_slashed(
                &before,
                &observed(5, 3_900, 3_900, 110, 9_000),
                &[],
                &xor,
                &100_u64.into()
            )
            .is_err()
        );
        assert!(
            assert_slashed(
                &before,
                &observed(3, 3_900, 3_900, 110, 9_000),
                &[],
                &xor,
                &100_u64.into()
            )
            .is_err()
        );
        assert!(
            assert_slashed(
                &before,
                &observed(5, 4_000, 4_000, 10, 9_000),
                &[],
                &xor,
                &Quantity::zero()
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn slash_accounting_refuses_certified_progress_without_paid_receipts() -> Result<()> {
        use iroha_core::{
            state::World,
            sumeragi::{
                certified_chain::CertifiedChain,
                test_chain::{CertifiedTestChain, TestChainConfig},
            },
        };

        // This chain signs a zero-priced fee policy. Its real clock transactions
        // finalize successfully but provide no burn to explain a supply change.
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 50_000))
            .map_err(|error| eyre!("fee control startup failed: {error:?}"))?;
        chain.commit_at(50_001, Vec::new());
        let view = chain.state().view();
        let history = CertifiedChain::new(&view)?;
        let blocks = [history.certified(1)?, history.certified(2)?];
        let (_, output) = blocks[1]
            .block()
            .network_output_at(0)
            .expect("clock output");
        assert!(output.result.0.is_ok());
        assert!(output.result.nexus_fee_receipt().is_none());
        let xor = TAIRA_XOR.parse()?;
        assert!(burned_fees(&blocks, 2, &xor).is_err());
        assert!(burned_fees(&blocks, 0, &xor).is_err());
        let error = burned_fees(&blocks, 1, &xor).expect_err("unpriced progress must fail");
        assert!(
            error
                .to_string()
                .contains("paid progress omitted fee settlement")
        );
        Ok(())
    }

    #[test]
    fn one_slash_moves_only_principal_and_only_fees_reduce_supply() -> Result<()> {
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        let observed = |escrow: u64, reserved: u64, sink: u64, supply: u64| Custody {
            height: 5,
            block_hash: Hash::new(b"custody observation"),
            escrow: PublicLanePreparationBalanceV1 {
                asset: AssetId::new(xor.clone(), CARPENTER_ID.clone()),
                balance: escrow.into(),
                stake_reserved: reserved.into(),
                rewards_reserved: Quantity::zero(),
            },
            sink_balance: sink.into(),
            supply: supply.into(),
        };
        let before = Custody {
            height: 3,
            ..observed(4_200, 4_000, 10, 9_000)
        };
        let check =
            |after| assert_slash_transfer(&before, &after, &xor, &100_u64.into(), &2_u64.into());
        check(observed(4_100, 3_900, 110, 8_998))?;
        for wrong in [
            observed(4_200, 3_900, 110, 8_998),
            observed(4_100, 4_000, 110, 8_998),
            observed(4_100, 3_900, 10, 8_998),
            observed(4_100, 3_900, 110, 9_000),
            observed(4_100, 3_900, 110, 8_898),
            observed(4_000, 3_800, 210, 8_998),
        ] {
            assert!(check(wrong).is_err());
        }
        Ok(())
    }
}
