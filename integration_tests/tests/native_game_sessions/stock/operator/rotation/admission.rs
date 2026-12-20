//! The four new operators pay their own bonds and readiness fees. A fifth
//! account submits ordinary work while the committee and its keys change.

use super::*;
use eyre::WrapErr as _;
use iroha_crypto::SignatureOf;
use iroha_data_model::{
    NetworkId,
    asset::AssetBalancePolicy,
    isi::staking::{
        PublicLaneCandidateAuthorization, RegisterPublicLaneCandidate, RegisterPublicLaneValidator,
    },
    nexus::{
        AdmitPqSeatV1, PqSeatReadinessV1, PublicLaneMonetaryPlanV1,
        PublicLaneMonetaryPreconditionV1, PublicLaneMonetaryRegistrationV1,
        PublicLaneMonetaryScopeV1, ValidatorCommitteeOperationV1,
    },
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::numeric::{NumericSpec, Quantity};
use std::sync::OnceLock;

const BOND: u64 = 1_000;

pub(super) struct Admission {
    window: Window,
    operators: [KeyPair; 4],
    payer: KeyPair,
    escrow: AssetId,
    approvals: Vec<OnceLock<SignedTransaction>>,
}

impl Admission {
    pub(super) fn configure(
        mut builder: NetworkBuilder,
        npos: &SumeragiNposParameters,
        window: Window,
    ) -> Result<(NetworkBuilder, Self)> {
        // Disabling automatic NPoS bonds also disables the fee bootstrap.
        // Author the same global XOR for fees and principal, but no seats.
        let xor: AssetDefinitionId =
            iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
        ensure!(
            npos.xor_asset_definition_id == xor && npos.min_self_bond <= Quantity::from(BOND),
            "candidate bonds must cover the signed minimum in the network fee asset"
        );
        let escrow = account(&test_key(0x63)?);
        let staking = iroha_genesis::default_staking_policy(
            xor.clone(),
            escrow.clone(),
            account(&test_key(0x64)?),
        );
        builder = builder.with_genesis_staking_policy(staking);
        for slug in ["nexus", "ivm", "universal"] {
            builder = builder.with_genesis_instruction(Register::domain(Domain::new(
                DomainId::try_new(slug, "universal")?,
            )));
        }
        builder =
            builder.with_genesis_instruction(Register::asset_definition(AssetDefinition::new(
                xor.clone(),
                "XOR",
                NumericSpec::fractional(9),
                AssetBalancePolicy::Global,
                None,
            )));
        let operators = [
            test_key(0x70)?,
            test_key(0x71)?,
            test_key(0x72)?,
            test_key(0x73)?,
        ];
        let payer = test_key(0x74)?;
        let mut balances = Vec::new();
        for key in operators.iter().chain([&payer]) {
            let id = account(key);
            builder = builder.with_genesis_instruction(Register::account(Account::new(id.clone())));
            balances.push(Mint::asset_quantity(10_000_u64, AssetId::new(xor.clone(), id)).into());
        }
        Ok((
            builder.with_genesis_post_bootstrap_isi(balances),
            Self {
                window,
                operators,
                payer,
                escrow: AssetId::new(xor, escrow),
                approvals: (2..=window.last()).map(|_| OnceLock::new()).collect(),
            },
        ))
    }

    fn join(&self, network: NetworkId, index: usize, peer: &NetworkPeer) -> Result<InstructionBox> {
        let validator = consensus_key(peer)?;
        let pop = peer
            .bls_pop()
            .ok_or_else(|| eyre!("missing candidate possession proof"))?;
        iroha_crypto::consensus_pop_verify(validator.public_key(), pop)?;
        let owner = account(&self.operators[index]);
        let registration = RegisterPublicLaneValidator {
            lane_id: LaneId::SINGLE,
            validator: owner.clone(),
            peer_id: peer.id(),
            stake_account: owner.clone(),
            initial_stake: Quantity::from(BOND),
            metadata: Metadata::default(),
            monetary_plan: PublicLaneMonetaryPlanV1 {
                network_scope: PublicLaneMonetaryScopeV1::Network(network),
                valid_until_height: self.window.epoch - 1,
                source_asset: AssetId::new(self.escrow.definition().clone(), owner),
                destination_asset: self.escrow.clone(),
                amount: Quantity::from(BOND),
                precondition: PublicLaneMonetaryPreconditionV1::Registration(
                    PublicLaneMonetaryRegistrationV1 {
                        activation_height: self.window.first(),
                    },
                ),
            },
        };
        let consent = PublicLaneCandidateAuthorization::new(
            network,
            registration.clone(),
            self.window.first(),
        );
        Ok(RegisterPublicLaneCandidate {
            registration,
            activation_height: self.window.first(),
            proof_of_possession: pop.to_vec(),
            peer_signature: SignatureOf::try_new(validator.private_key(), &consent)?,
        }
        .into())
    }

    fn approval(&self, at: u64) -> Result<&OnceLock<SignedTransaction>> {
        ensure!(
            (2..=self.window.last()).contains(&at),
            "unexpected rotation height H{at}"
        );
        Ok(&self.approvals[usize::try_from(at - 2)?])
    }

    pub(super) async fn submit(
        &self,
        network: &Network,
        at: u64,
        preparation: Option<&ValidatorCommitteePreparationV1>,
    ) -> Result<()> {
        let approval = self.approval(at)?;
        let mut incoming: Vec<_> = network.committee_validators().iter().collect();
        incoming.sort_by_key(|peer| peer.id());
        ensure!(incoming.len() == self.operators.len());
        let (signer, instruction) = match at {
            2..=5 => {
                let index = usize::try_from(at - 2)?;
                (
                    &self.operators[index],
                    self.join(network.network_id(), index, incoming[index])?,
                )
            }
            h if (self.window.ready_first..self.window.ready_first + 4).contains(&h) => {
                let index = usize::try_from(at - self.window.ready_first)?;
                let frozen =
                    preparation.ok_or_else(|| eyre!("no authenticated election at H{at}"))?;
                ensure!(
                    frozen.network_id == network.network_id()
                        && frozen.selection_epoch == 0
                        && frozen.selection_height == self.window.epoch
                        && frozen.target_epoch == 2
                        && frozen.first_height == self.window.first()
                        && frozen.last_height == self.window.last()
                        && frozen.committee.len() == incoming.len()
                        && frozen
                            .committee
                            .iter()
                            .zip(&incoming)
                            .all(|(member, peer)| {
                                member.validator == peer.id()
                                    && peer.bls_pop() == Some(member.proof_of_possession.as_slice())
                            }),
                    "refusing to sign a different committee or election"
                );
                (
                    &self.operators[index],
                    readiness(frozen, index, incoming[index])?,
                )
            }
            _ => (
                &self.payer,
                Log::new(Level::INFO, format!("PQ rotation H{at}")).into(),
            ),
        };
        let endpoint = if at < self.window.first() {
            &network.validators()[0]
        } else {
            &network.committee_validators()[0]
        };
        let client = client(endpoint, signer)?;
        ensure!(
            super::observed_height(endpoint, &client, at - 1).await? == at - 1,
            "unexpected prestate for H{at}"
        );
        let tx = prepare_instruction(&client, instruction, fees())
            .await
            .wrap_err_with(|| format!("quoting paid rotation H{at}"))?;
        let [limit] = tx.fee_payment_intent().charge_limits() else {
            return Err(eyre!("expected exactly one fee for H{at}"));
        };
        ensure!(
            limit.kind == FeeChargeKind::Nexus
                && &limit.asset_definition_id == self.escrow.definition()
                && !limit.max_amount.is_zero(),
            "missing positive XOR fee quote at H{at}"
        );
        approval
            .set(tx.clone())
            .map_err(|_| eyre!("duplicate submission at H{at}"))?;
        let hash = client
            .account_client()
            .submit_transaction_and_wait(&tx)
            .await
            .wrap_err_with(|| format!("applying paid rotation H{at}"))?;
        ensure!(hash == tx.hash(), "submitted transaction changed at H{at}");
        Ok(())
    }

    /// Match the exact signed authorization and positive fee in each peer's
    /// verified original, independently of the submission endpoint's status.
    pub(super) fn verify_paid(&self, block: &SignedBlock) -> Result<()> {
        let at = block.header().height().get();
        let tx = self
            .approval(at)?
            .get()
            .ok_or_else(|| eyre!("no approval for H{at}"))?;
        assert_paid_game_transaction(block, tx)
            .wrap_err_with(|| format!("checking original paid transaction at H{at}"))
    }
}

// The harness uses the same accessors for both suites. Refuse any mismatch
// between the ML-DSA consensus signer and the enrolled transport identity.
fn consensus_key(peer: &NetworkPeer) -> Result<&KeyPair> {
    let key = peer
        .bls_key_pair()
        .ok_or_else(|| eyre!("missing validator key"))?;
    ensure!(
        key.public_key() == peer.id().public_key()
            && key.public_key().try_algorithm()? == Algorithm::MlDsa,
        "expected the enrolled ML-DSA candidate key"
    );
    Ok(key)
}

fn readiness(
    frozen: &ValidatorCommitteePreparationV1,
    index: usize,
    peer: &NetworkPeer,
) -> Result<InstructionBox> {
    let validator_index = u32::try_from(index)?;
    let message = frozen
        .pq_readiness_message(validator_index)
        .map_err(|why| eyre!(why))?;
    let readiness = PqSeatReadinessV1 {
        validator_index,
        signature: Signature::try_new(consensus_key(peer)?.private_key(), &message)?
            .payload()
            .to_vec(),
    };
    readiness.verify(frozen).map_err(|why| eyre!(why))?;
    let command = ValidatorCommitteeOperationV1::AdmitPqSeat(AdmitPqSeatV1 {
        target_epoch: frozen.target_epoch,
        transition_id: frozen.transition_id().map_err(|why| eyre!(why))?,
        readiness,
    });
    Ok(SetParameter::new(Parameter::Custom(command.into_custom_parameter())).into())
}
