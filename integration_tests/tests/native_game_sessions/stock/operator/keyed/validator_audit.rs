// Included in stock::operator::keyed::live::forced_price. The relayer's only
// balance changes during this interval are the audited transaction fees.
struct CostAudit {
    ledger: Ledger,
    votes: VoteRelay,
    network: NetworkId,
    payer: AccountId,
    seen: std::collections::BTreeSet<String>,
    tip: Option<(u64, u64)>,
    initial: Option<Quantity>,
    previous: Quantity,
    paid: Quantity,
    file: std::fs::File,
}

impl CostAudit {
    const WAIT: Duration = Duration::from_secs(60);

    // Resolve labels and settlement size from the exact transaction whose
    // bytes are checked against the archived input. The gas receipt is the
    // source of the debit. These details only support the schedule check.
    fn settlement_bytes(phase: &str, signed: &SignedTransaction) -> Result<u64> {
        use iroha_data_model::transaction::Executable;
        let Executable::Instructions(batch) = signed.instructions() else {
            return Err(eyre!("expected direct Stock instructions"));
        };
        let [op] = batch.as_ref() else {
            return Err(eyre!("expected a single Stock instruction"));
        };
        let any = op.as_any();
        if let Some(settlement) = any.downcast_ref::<SettleStockSessionV1>() {
            ensure!(phase == "payout", "unexpected payout phase");
            return Ok(u64::try_from(settlement.encode().len())?);
        }
        let matches = match phase {
            "challenge" => any.is::<ChallengeGameSessionV1>(),
            "advance" => any.is::<AdvanceGameDeadlineV1>(),
            "commit-0" | "commit-1" => any
                .downcast_ref::<CommitGameInputsV1>()
                .is_some_and(|op| phase == format!("commit-{}", op.input.slot)),
            "reveal-0" | "reveal-1" => any
                .downcast_ref::<RevealGameInputsV1>()
                .is_some_and(|op| phase == format!("reveal-{}", op.reveal.slot)),
            _ => false,
        };
        ensure!(matches, "phase does not match the signed action");
        Ok(0)
    }

    fn new(deployment: &Deployment, payer: AccountId, prefix: u32) -> Result<Self> {
        let dir = std::env::var_os("STOCK_PRIVATE_COSTS")
            .ok_or_else(|| eyre!("missing STOCK_PRIVATE_COSTS output directory"))?;
        Ok(Self {
            ledger: Ledger::new(deployment)?,
            votes: VoteRelay::new(&deployment.roots)?,
            network: deployment.network,
            payer,
            seen: std::collections::BTreeSet::new(),
            tip: None,
            initial: None,
            previous: Quantity::zero(),
            paid: Quantity::zero(),
            file: std::fs::File::create_new(PathBuf::from(dir).join(format!("{prefix}.jsonl")))?,
        })
    }

    // Wait for the applying block on every peer before using the live gate's
    // four independent FindAssetById queries and exact agreement check.
    async fn balance(network: &Network, payer: &AccountId, at: u64) -> Result<Quantity> {
        ensure!(
            network.peers().len() == 4 && network.peers().iter().all(|peer| peer.is_running()),
            "cost audit requires four live validators"
        );
        network.ensure_blocks(at).await?;
        for peer in network.peers() {
            let reader = peer.client();
            while height(&reader).await? < at {
                sleep(Duration::from_millis(100)).await;
            }
        }
        let agreed = balances(network, std::slice::from_ref(payer)).await?;
        Ok(agreed["drivers"][0_usize]
            .as_str()
            .ok_or_else(|| eyre!("missing agreed fee payer balance"))?
            .parse()?)
    }

    // Consume each decision exactly once, including setup and heartbeat blocks.
    fn next_block(
        &mut self,
    ) -> Result<Option<iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock>> {
        let at = self.ledger.next;
        let decision = self
            .ledger
            .archive
            .join(format!("decision-{at:020}.norito"));
        if !self.votes.poll_decision(at, &decision)? {
            return Ok(None);
        }
        let verified = PqArchivedDecisionV1::read(&self.ledger.archive, at)?
            .verify(&mut self.ledger.verifier)?;
        let time_ms = u64::try_from(verified.block().header().creation_time().as_millis())?;
        self.tip = Some((at, time_ms));
        self.ledger.next += 1;
        Ok(Some(verified))
    }

    fn follow_available(&mut self) -> Result<()> {
        while let Some(verified) = self.next_block()? {
            for entry in verified.block().network_entrypoints() {
                if let TransactionEntrypoint::External(input) = entry
                    && input.authority() == &self.payer
                {
                    ensure!(self.initial.is_none(), "untracked fee payer transaction");
                    ensure!(
                        self.seen
                            .insert(hex::encode(input.hash_as_entrypoint().as_ref())),
                        "duplicate setup transaction"
                    );
                }
            }
        }
        Ok(())
    }

    async fn follow_through(&mut self, at: u64) -> Result<()> {
        while self.ledger.next <= at {
            self.follow_available()?;
            if self.ledger.next <= at {
                sleep(Duration::from_millis(100)).await;
            }
        }
        Ok(())
    }

    async fn wait_for_progress(&mut self) -> Result<(u64, u64)> {
        // Keep delivering public votes while the new heartbeat is certified.
        // Only the verified block may advance either selection clock.
        timeout(Self::WAIT, self.follow_through(self.ledger.next))
            .await
            .map_err(|_| eyre!("timed out verifying selection heartbeat"))??;
        self.tip.ok_or_else(|| eyre!("no verified Stock decisions"))
    }

    async fn begin(&mut self, network: &Network) -> Result<()> {
        ensure!(self.initial.is_none(), "cost audit already started");
        ensure!(
            network.network_id() == self.network && network.peers().len() == 4,
            "wrong audit network"
        );
        let baseline = timeout(Self::WAIT, async {
            let at = height(&network.peers()[0].client()).await?;
            // Wait for the setup prefix before taking the separate dispute baseline.
            self.follow_through(at).await?;
            Self::balance(network, &self.payer, self.ledger.next - 1).await
        })
        .await
        .map_err(|_| eyre!("timed out verifying the fee baseline"))??;
        self.previous = baseline.clone();
        self.initial = Some(baseline);
        Ok(())
    }

    fn charge_in(
        &self,
        block: &SignedBlock,
        hash: &str,
        approved: &SignedTransaction,
    ) -> Result<Option<(u32, iroha_data_model::block::consensus::NexusFeeReceipt)>> {
        let mut found = None;
        for (index, entry) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(input) = entry else {
                continue;
            };
            if hex::encode(input.hash_as_entrypoint().as_ref()) != hash {
                ensure!(
                    input.authority() != &self.payer,
                    "untracked fee payer transaction"
                );
                continue;
            }
            ensure!(
                found.is_none()
                    && input.authority() == &self.payer
                    && input.network_id() == Some(&self.network),
                "duplicate or misdirected fee source"
            );
            // Reuse the native check of signature, single signed Nexus cap,
            // direct payer, XOR definition, unique input and successful output.
            assert_paid_game_transaction(block, approved)?;
            let index = u32::try_from(index)?;
            let (_, output) = block
                .network_output_at(index)
                .ok_or_else(|| eyre!("missing execution output"))?;
            let fee = output
                .result
                .nexus_fee_receipt()
                .ok_or_else(|| eyre!("missing execution fee"))?;
            // This also recomputes the exact amount from the signed byte count
            // and the schedule, and checks source, height and burn settlement.
            fee.validate_for_network_input(entry, block.header().height().get())
                .map_err(|reason| eyre!("invalid Stock fee receipt: {reason}"))?;
            let rates = &fee.schedule;
            ensure!(
                rates.instruction_count == 1
                    && rates.gas_used > 0
                    && rates.base_fee.is_zero()
                    && rates.per_byte_fee.is_zero()
                    && rates.per_instruction_fee.is_zero()
                    && rates.per_gas_unit_fee == "0.000111111".parse::<Quantity>()?,
                "unexpected private Stock fee schedule or transaction shape"
            );
            found = Some((index, fee.clone()));
        }
        Ok(found)
    }

    async fn record(
        &mut self,
        network: &Network,
        phase: &str,
        approved: &SignedTransaction,
    ) -> Result<()> {
        use sha2::Digest as _;
        use std::io::Write as _;
        let key = hex::encode(approved.hash_as_entrypoint().as_ref());
        let hash = key.as_str();
        let settlement_bytes = Self::settlement_bytes(phase, approved)?;

        ensure!(
            self.initial.is_some() && network.network_id() == self.network,
            "audit not started on this network"
        );
        ensure!(
            !phase.is_empty()
                && hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && !self.seen.contains(hash),
            "invalid or duplicate cost audit transaction"
        );
        let (at, time_ms, block_hash, index, fee, after) = timeout(Self::WAIT, async {
            loop {
                let Some(verified) = self.next_block()? else {
                    sleep(Duration::from_millis(100)).await;
                    continue;
                };
                if let Some((index, fee)) = self.charge_in(verified.block(), hash, approved)? {
                    let (at, time_ms) = self.tip.ok_or_else(|| eyre!("missing verified tip"))?;
                    let block_hash = hex::encode(verified.block().hash().as_ref());
                    let after = Self::balance(network, &self.payer, at).await?;
                    break Ok::<_, eyre::Report>((at, time_ms, block_hash, index, fee, after));
                }
            }
        })
        .await
        .map_err(|_| eyre!("timed out verifying {phase} transaction {hash}"))??;
        ensure!(
            self.previous.checked_sub(&after)? == fee.fee_amount,
            "validator balance delta differs from {phase} receipt at height {at}"
        );
        let paid = self.paid.checked_add(&fee.fee_amount)?;
        let row = norito::json!({
            "phase": (phase),
            "network": (hex::encode(self.network.as_bytes())),
            "payer_sha256": (hex::encode(Sha256::digest(self.payer.encode()))),
            "hash": (hash),
            "height": (at),
            "time_ms": (time_ms),
            "block_hash": (block_hash),
            "index": (index),
            "asset": (fee.fee_asset_id.to_string()),
            "gas": (fee.schedule.gas_used),
            "settlement_bytes": (settlement_bytes),
            "tx_bytes": (fee.schedule.tx_bytes_len),
            "instructions": (fee.schedule.instruction_count),
            "per_gas_unit_fee": (fee.schedule.per_gas_unit_fee.to_string()),
            "fee": (fee.fee_amount.to_string()),
            "before": (self.previous.to_string()),
            "after": (after.to_string()),
            "validators": (4_u64)
        });
        let mut line = json::to_vec(&row)?;
        line.push(b'\n');
        self.file.write_all(&line)?;
        self.seen.insert(hash.to_owned());
        self.paid = paid;
        self.previous = after;
        Ok(())
    }

    fn finish(&self) -> Result<()> {
        let initial = self
            .initial
            .as_ref()
            .ok_or_else(|| eyre!("missing fee baseline"))?;
        ensure!(
            !self.paid.is_zero() && initial.checked_sub(&self.previous)? == self.paid,
            "cumulative Stock charges differ from validator balances"
        );
        self.file.sync_all()?;
        Ok(())
    }
}
