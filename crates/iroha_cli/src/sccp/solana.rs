//! Solana destination actions of `iroha sccp` (`specs/sccp.md` §5.6, §7).
//!
//! Every bundle and rotation that Taira serves is verified against the committee which the route
//! holds, before an instruction is built from it. What the user is shown rests on the user's own
//! endpoint. Taira never relies on that endpoint: it accepts a burn or a void only with the
//! signatures of its committee.

use std::{collections::BTreeMap, time::Instant};

use eyre::{Result, ensure, eyre};
use iroha::data_model::sccp::deployment::SccpSolanaDeploymentV1;
use iroha_sccp::{
    api::{SccpControlProofBundleV1, SccpMessageProofBundleV1, SccpRotationV1},
    light_client::solana::SOLANA_MAINNET_GENESIS_HASH,
    solana::{
        address,
        member::SolanaAccountV1,
        record::{SolanaEventV1, SolanaRecordV1},
        route::SolanaRouteV1,
    },
    v1::{
        destination::DestinationFlavor, evm_abi::PauseViewV1, finality::checkpoint_id,
        payload::SccpTransferPayloadV1, proof::DestinationV1,
    },
};
use iroha_sccp_rpc::{
    EndpointSet, FailoverPolicy, HttpEndpointKind, HttpTransport,
    solana::{SolanaClient, addresses},
};
use iroha_sccp_wallet::{
    config::SccpClientConfig,
    journal::SccpEvidenceItemV1,
    pure::{
        bundle::{
            BundlePurposeV1, CertificateUseV1, DestinationContextV1, VerifiedCertificateV1,
            verify_message_bundle,
        },
        control::{DestinationControlStateV1, verify_control_bundle},
        rotation::verify_rotation_steps,
        solana::{
            SolanaBufferStateV1, SolanaBufferV1, SolanaBurnV1, SolanaDeploymentV1, SolanaError,
            transaction::{InstructionV1, SolanaKeyV1, SolanaMessageV1, compute_budget},
        },
    },
};

use super::{BlockingClient, flows, monitor, origin};

pub(super) mod commands;
pub(super) mod deploy;
mod history;
pub(super) mod source;
pub(super) use history::SolanaCursor;

/// Most compute units that one transaction may use.
const MOST_UNITS: u32 = 1_400_000;
/// What a unit costs above the base fee, in millionths of a lamport. A transaction with every
/// unit then pays 14,000 lamports more, about three signatures' worth.
const UNIT_PRICE: u64 = 10_000;

/// The Solana client of the wallet's settings, or of a comma-separated list of endpoints.
pub(super) fn connect_client(
    config: &SccpClientConfig,
    rpc_override: &str,
) -> Result<SolanaClient> {
    let endpoints = if rpc_override.trim().is_empty() {
        config.endpoint_set(HttpEndpointKind::Solana)
    } else {
        EndpointSet::parse(
            &rpc_override.split(',').map(str::trim).collect::<Vec<_>>(),
            &config.secret_headers,
        )
    }
    .map_err(|error| eyre!("Solana endpoints: {error}"))?;
    let transport = HttpTransport::new(endpoints, config.http_config(), FailoverPolicy::default())
        .map_err(|error| eyre!("Solana transport: {error}"))?;
    Ok(SolanaClient::new(transport))
}

/// Parse a Solana address.
pub(super) fn parse_address(text: &str) -> Result<[u8; 32]> {
    address::decode(text).ok_or_else(|| eyre!("`{text}` is no Solana address in Base58"))
}

/// What a transaction changes, as the finalized accounts show it later. It is retained with the
/// signed bytes, so a restarted command observes the same thing.
#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
#[norito(tag = "effect", content = "detail", rename_all = "snake_case")]
pub(super) enum SolanaEffect {
    /// The route exists.
    Opened {
        /// Its address.
        route: [u8; 32],
    },
    /// The checkpoint of a certificate is stored.
    Checkpoint {
        /// Certified height.
        height: u64,
        /// Hash of its finality header.
        id: [u8; 32],
    },
    /// The route applied this pause control or a later one.
    Control {
        /// Nonce of the control.
        nonce: u64,
    },
    /// The nonce of a transfer from Taira is used up.
    Settled {
        /// The nonce.
        nonce: u64,
        /// The transfer's message.
        message_id: [u8; 32],
        /// Whether it was voided instead of minted.
        void: bool,
    },
    /// Tokens were burned for Taira.
    Burned {
        /// Who owned them.
        owner: [u8; 32],
        /// The owner's number for this burn.
        nonce: u64,
        /// Units.
        amount: u64,
        /// Encoded Taira account.
        recipient: Vec<u8>,
    },
}

/// What the finalized accounts show of a [`SolanaEffect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// It happened, with the data of the account that proves it.
    Applied(Vec<u8>),
    /// Something else happened that rules it out, for this reason.
    Excluded(String),
    /// Nothing happened yet.
    Absent,
}

/// An instruction and what it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Call {
    pub(super) instruction: InstructionV1,
    pub(super) effect: SolanaEffect,
}

impl Call {
    /// Whether this only stores the certificate that the wanted instruction needs.
    pub(super) const fn stores_certificate(&self) -> bool {
        matches!(self.effect, SolanaEffect::Checkpoint { .. })
    }
}

/// A signed transaction and the last block height that can include it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Prepared {
    pub(super) raw: Vec<u8>,
    pub(super) last_valid_height: u64,
}

/// The finalized state of a route. The accounts are read one after the other, which is sound here:
/// a stored checkpoint never changes, and the program checks everything again.
struct Observation {
    route: SolanaRouteV1,
    checkpoints: BTreeMap<u64, [u8; 32]>,
    now_ms: u64,
}

impl Observation {
    fn context(&self, destination: DestinationV1) -> DestinationContextV1<'_> {
        DestinationContextV1 {
            taira_network_id: self.route.network_id,
            consensus_instance: self.route.consensus_instance,
            destination,
            // Like TON's minter, the program stores the committee's keys and takes new ones only
            // with the certificate that names them.
            flavor: DestinationFlavor::Ton,
            committee_state: self.route.committee,
            ton_keys: Some(&self.route.keys),
            checkpoints: &self.checkpoints,
            now_ms: self.now_ms,
        }
    }

    const fn control(&self) -> DestinationControlStateV1 {
        DestinationControlStateV1 {
            control_nonce: self.route.control_nonce,
            parliament_paused: self.route.parliament_paused,
            fast_pause_until_ms: self.route.fast_pause_until_ms,
        }
    }

    /// Whether the program refuses to mint now.
    const fn is_paused(&self) -> bool {
        self.route.parliament_paused || self.now_ms < self.route.fast_pause_until_ms
    }

    fn usage(&self, height: u64) -> CertificateUseV1 {
        if self.checkpoints.contains_key(&height) {
            CertificateUseV1::Checkpoint
        } else {
            CertificateUseV1::Inline
        }
    }

    fn require_identity(&self, original: &origin::AuthenticatedOrigin) -> Result<()> {
        ensure!(
            self.route.network_id == original.network
                && self.route.consensus_instance == original.instance,
            "Taira and the selected route have different network or consensus identities"
        );
        Ok(())
    }
}

/// One Solana route reached through JSON-RPC endpoints.
pub(super) struct SolanaDestination {
    client: SolanaClient,
    deployment: SolanaDeploymentV1,
    program: [u8; 32],
    destination: DestinationV1,
    timeout: std::time::Duration,
    interval: std::time::Duration,
}

impl SolanaDestination {
    /// Connect to a registered deployment. Its program can never change (§5.6), so the code hash
    /// that was reviewed for its registration still holds.
    pub(super) fn connect(
        config: &SccpClientConfig,
        rpc_url: &str,
        deployment: &SccpSolanaDeploymentV1,
        destination: DestinationV1,
    ) -> Result<Self> {
        ensure!(
            destination.destination_word == deployment.route,
            "the route account differs from the registered destination"
        );
        let client = connect_client(config, rpc_url)?;
        ensure!(
            client.genesis_hash()? == SOLANA_MAINNET_GENESIS_HASH,
            "the endpoint serves another Solana cluster than mainnet"
        );
        Ok(Self {
            client,
            deployment: SolanaDeploymentV1::new(deployment.program, deployment.route)?,
            program: deployment.program,
            destination,
            timeout: config.confirmation_timeout,
            interval: config.poll_interval,
        })
    }

    pub(super) const fn client(&self) -> &SolanaClient {
        &self.client
    }

    /// The account at `address` if the program owns it. Anyone can send lamports to an address in
    /// advance, which leaves an account of the system program.
    fn owned(&self, address: [u8; 32]) -> Result<Option<SolanaAccountV1>> {
        Ok(self
            .client
            .account(&address)?
            .filter(|account| account.owner == self.program))
    }

    fn checkpoint(&self, height: u64) -> Result<Option<([u8; 32], Vec<u8>)>> {
        let route = self.deployment.route();
        let address = addresses::checkpoint_record(&self.program, &route, height)
            .ok_or(SolanaError::NoAddress)?;
        let Some(account) = self.owned(address)? else {
            return Ok(None);
        };
        match SolanaRecordV1::parse(&account.data)? {
            SolanaRecordV1 {
                route: written_by,
                event: SolanaEventV1::Checkpoint { height: at, id, .. },
                ..
            } if written_by == route && at == height => Ok(Some((id, account.data))),
            _ => Err(eyre!(
                "the checkpoint account of height {height} is no checkpoint"
            )),
        }
    }

    fn observe(&self, heights: impl IntoIterator<Item = u64>) -> Result<Observation> {
        let route = self
            .client
            .route(&self.program, &self.deployment.route())?
            .ok_or_else(|| eyre!("the route account does not exist"))?;
        ensure!(
            route.revision == self.destination.route_revision
                && route.mint == self.deployment.mint(),
            "the route account serves another revision or token"
        );
        let mut checkpoints = BTreeMap::new();
        for height in heights {
            if let Some((id, _)) = self.checkpoint(height)? {
                checkpoints.insert(height, id);
            }
        }
        // Read last, so that it is no earlier than what was observed.
        let now_ms = self
            .client
            .clock_seconds()?
            .checked_mul(1_000)
            .ok_or_else(|| eyre!("Solana's clock overflows"))?;
        Ok(Observation {
            route,
            checkpoints,
            now_ms,
        })
    }

    /// The route's committee, pause and newest checkpoints. `pin` is the generation that the route
    /// started with; naming it adds the checkpoint that installed the current committee.
    pub(super) fn monitor_observe(&self, pin: Option<u64>) -> Result<monitor::Observation> {
        let committee = self.observe([])?.route.committee;
        let high = (committee.high >= committee.start).then_some(committee.high);
        let installation = pin
            .filter(|pin| committee.generation > *pin)
            .and_then(|_| committee.start.checked_sub(1))
            .filter(|height| *height > 0);
        let observed = self.observe(high.into_iter().chain(installation))?;
        ensure!(
            observed.route.committee == committee,
            "the committee changed while it was read; run the command again"
        );
        Ok(monitor::Observation {
            network: observed.route.network_id,
            instance: observed.route.consensus_instance,
            committee,
            now_ms: observed.now_ms,
            pause: PauseViewV1 {
                parliament_paused: observed.route.parliament_paused,
                fast_pause_until_ms: observed.route.fast_pause_until_ms,
                control_nonce: observed.route.control_nonce,
                effective: observed.is_paused(),
            },
            checkpoints: observed.checkpoints,
        })
    }

    /// The pause that the route applied, and its clock.
    pub(super) fn control_observation(
        &self,
        original: &origin::AuthenticatedOrigin,
    ) -> Result<(DestinationControlStateV1, u64)> {
        let observed = self.observe([])?;
        observed.require_identity(original)?;
        Ok((observed.control(), observed.now_ms))
    }

    /// Refuse a new transfer from Taira unless this route can take it (§7.1).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_preflight(
        &self,
        client: &BlockingClient,
        original: &origin::AuthenticatedOrigin,
        revision: &iroha::data_model::sccp::registry::SccpRouteRevisionV1,
        parameters: &iroha::data_model::sccp::params::SccpParametersV1,
        current: u64,
        margin_ms: u64,
    ) -> Result<Vec<SccpEvidenceItemV1>> {
        let observed = self.observe([])?;
        super::record::preflight(
            client,
            original,
            revision,
            &observed.context(self.destination),
            &observed.control(),
            parameters,
            current,
            margin_ms,
        )
    }

    /// The instruction that stores a verified certificate, which every proof needs first.
    fn store(
        &self,
        payer: [u8; 32],
        observed: &Observation,
        certificate: &VerifiedCertificateV1,
    ) -> Result<Call> {
        let header = certificate.header();
        Ok(Call {
            instruction: self.deployment.submit(
                payer,
                &observed.route.consensus_instance,
                certificate,
            )?,
            effect: SolanaEffect::Checkpoint {
                height: header.height(),
                id: checkpoint_id(header.as_bytes()),
            },
        })
    }

    /// The next instruction that settles `bundle`: first the one that stores its certificate, then
    /// the mint or the void.
    pub(super) fn message_call(
        &self,
        payer: [u8; 32],
        bundle: &SccpMessageProofBundleV1,
        purpose: BundlePurposeV1,
        original: &origin::AuthenticatedOrigin,
        required_control: u64,
    ) -> Result<Call> {
        let height = bundle.certificate.height;
        let observed = self.observe([height])?;
        observed.require_identity(original)?;
        let minting = purpose == BundlePurposeV1::Finalize;
        if minting {
            super::administration::require_latest_control(
                observed.route.control_nonce,
                required_control,
            )?;
            ensure!(!observed.is_paused(), "the destination is paused");
        }
        let usage = observed.usage(height);
        let context = observed.context(self.destination);
        let verified = verify_message_bundle(bundle, &context, purpose, usage)
            .map_err(|error| eyre!("proof bundle: {error}"))?;
        if usage == CertificateUseV1::Inline {
            return self.store(payer, &observed, verified.certificate());
        }
        Ok(Call {
            instruction: if minting {
                self.deployment.finalize(payer, &verified)?
            } else {
                self.deployment.void_expired(payer, &verified)?
            },
            effect: SolanaEffect::Settled {
                nonce: verified.nonce(),
                message_id: bundle.message_id,
                void: !minting,
            },
        })
    }

    /// The next instruction that applies a pause control: first the one that stores its
    /// certificate.
    pub(super) fn control_call(
        &self,
        payer: [u8; 32],
        bundle: &SccpControlProofBundleV1,
        original: &origin::AuthenticatedOrigin,
    ) -> Result<Call> {
        let height = bundle.certificate.height;
        let observed = self.observe([height])?;
        observed.require_identity(original)?;
        let usage = observed.usage(height);
        let context = observed.context(self.destination);
        let verified = verify_control_bundle(bundle, &context, &observed.control(), usage)
            .map_err(|error| eyre!("control proof: {error}"))?;
        if usage == CertificateUseV1::Inline {
            return self.store(payer, &observed, verified.certificate());
        }
        Ok(Call {
            instruction: self.deployment.apply_control(&verified)?,
            effect: SolanaEffect::Control {
                nonce: verified.control_nonce(),
            },
        })
    }

    /// The instructions that lead the route to committee `target`, in order.
    pub(super) fn rotation_calls(
        &self,
        payer: [u8; 32],
        steps: &[SccpRotationV1],
        target: u64,
        original: &origin::AuthenticatedOrigin,
    ) -> Result<Vec<Call>> {
        let observed = self.observe(steps.iter().map(|step| step.certificate.height))?;
        observed.require_identity(original)?;
        let context = observed.context(self.destination);
        let plan = verify_rotation_steps(steps, &context, target)
            .map_err(|error| eyre!("committee checkpoint chain: {error}"))?;
        plan.steps()
            .iter()
            .zip(steps)
            .map(|(rotation, step)| {
                Ok(Call {
                    instruction: self.deployment.submit_rotation(
                        payer,
                        &observed.route.consensus_instance,
                        rotation,
                    )?,
                    effect: SolanaEffect::Checkpoint {
                        height: step.certificate.height,
                        id: checkpoint_id(rotation.certificate().header.as_slice().try_into()?),
                    },
                })
            })
            .collect()
    }

    /// The instruction that burns the owner's tokens for a Taira account.
    pub(super) fn burn_call(
        &self,
        owner: [u8; 32],
        nonce: u64,
        amount: u128,
        recipient: &[u8],
        original: &origin::AuthenticatedOrigin,
    ) -> Result<Call> {
        let observed = self.observe([])?;
        observed.require_identity(original)?;
        let amount =
            u64::try_from(amount).map_err(|_| eyre!("the amount exceeds every balance"))?;
        let held = self.balance(&owner)?;
        ensure!(
            held >= amount,
            "the account holds {held} units, fewer than the {amount} to burn"
        );
        let burn = SolanaBurnV1 {
            owner,
            nonce,
            amount,
            taira_account: recipient,
        };
        Ok(Call {
            instruction: self.deployment.transfer_to_taira(
                owner,
                &burn,
                observed.route.supply_cap,
            )?,
            effect: SolanaEffect::Burned {
                owner,
                nonce,
                amount,
                recipient: recipient.to_vec(),
            },
        })
    }

    /// The instruction that voids a nonce of a route that stopped for good.
    pub(super) fn void_frozen_call(
        &self,
        payer: [u8; 32],
        nonce: u64,
        message_id: [u8; 32],
        original: &origin::AuthenticatedOrigin,
    ) -> Result<Call> {
        let observed = self.observe([])?;
        observed.require_identity(original)?;
        ensure!(
            !observed.route.committee.is_live(observed.now_ms),
            "destination is not frozen"
        );
        Ok(Call {
            instruction: self.deployment.void_frozen(payer, nonce)?,
            effect: SolanaEffect::Settled {
                nonce,
                message_id,
                void: true,
            },
        })
    }

    /// Finalized units in the wallet's ordinary token account.
    fn balance(&self, wallet: &[u8; 32]) -> Result<u64> {
        let mint = self.deployment.mint();
        let address = addresses::token_account(wallet, &mint).ok_or(SolanaError::NoAddress)?;
        let Some(account) = self.client.account(&address)? else {
            return Ok(0);
        };
        token_units(&account, &mint, wallet)
            .ok_or_else(|| eyre!("the wallet's token account belongs to another token or owner"))
    }

    /// The account that records `effect`, if one does.
    pub(super) fn record_address(&self, effect: &SolanaEffect) -> Result<Option<[u8; 32]>> {
        let (program, route) = (&self.program, &self.deployment.route());
        let address = match effect {
            SolanaEffect::Checkpoint { height, .. } => {
                addresses::checkpoint_record(program, route, *height)
            }
            SolanaEffect::Settled { nonce, .. } => {
                addresses::inbound_record(program, route, *nonce)
            }
            SolanaEffect::Burned { owner, nonce, .. } => {
                addresses::burn_record(program, route, owner, *nonce)
            }
            SolanaEffect::Opened { .. } | SolanaEffect::Control { .. } => return Ok(None),
        };
        address
            .map(Some)
            .ok_or_else(|| SolanaError::NoAddress.into())
    }

    /// What the finalized accounts show of `effect`.
    pub(super) fn seen(&self, effect: &SolanaEffect) -> Result<Seen> {
        let route = self.deployment.route();
        if let Some(address) = self.record_address(effect)? {
            return Ok(match self.owned(address)? {
                Some(account) => judge(effect, &route, account.data)?,
                None => Seen::Absent,
            });
        }
        let Some(account) = self.owned(route)? else {
            return Ok(Seen::Absent);
        };
        let state = SolanaRouteV1::parse(&route, &account.data)
            .ok_or_else(|| eyre!("the route account is malformed"))?;
        Ok(match effect {
            SolanaEffect::Control { nonce } if state.control_nonce < *nonce => Seen::Absent,
            _ => Seen::Applied(account.data),
        })
    }

    /// Refuse to work on a nonce that is used up already: the attempt could only cost fees.
    pub(super) fn require_open(&self, nonce: u64, message_id: [u8; 32], void: bool) -> Result<()> {
        let effect = SolanaEffect::Settled {
            nonce,
            message_id,
            void,
        };
        let address = self.record_address(&effect)?.unwrap_or_default();
        match self.seen(&effect)? {
            Seen::Absent => Ok(()),
            Seen::Applied(_) => Err(eyre!(
                "nonce {nonce} was {} already, by somebody else or another flow; its record is {}",
                if void { "voided" } else { "minted" },
                address::encode(&address)
            )),
            Seen::Excluded(reason) => Err(eyre!(
                "{reason}; the record is {}",
                address::encode(&address)
            )),
        }
    }

    /// The transaction of `calls` with a tight budget, tried without its signatures and then
    /// signed over a fresh blockhash. Nothing signed leaves before the caller retained it.
    fn sign(&self, key: &SolanaKeyV1, calls: &[InstructionV1]) -> Result<Prepared> {
        let payer = key.public_key();
        let units = self.trial(payer, calls)?;
        let blockhash = self.client.latest_blockhash()?;
        Ok(Prepared {
            raw: message(payer, &blockhash.hash, units, calls)?.sign(&[key])?,
            last_valid_height: blockhash.last_valid_height,
        })
    }

    /// The budget that `calls` need, from a trial run.
    fn trial(&self, payer: [u8; 32], calls: &[InstructionV1]) -> Result<u32> {
        let blockhash = self.client.latest_blockhash()?;
        let trial = message(payer, &blockhash.hash, MOST_UNITS, calls)?.unsigned();
        let trial = self.client.simulate_transaction(&trial)?;
        if let Some(failure) = trial.failure {
            return Err(eyre!(
                "Solana refuses this transaction in a trial run: {failure}"
            ));
        }
        Ok(budget(trial.units))
    }

    /// Prepare `call` as one transaction. A call that is too long goes into the payer's buffer
    /// `number` first, and the transaction runs and empties it.
    pub(super) fn prepare(
        &self,
        key: &SolanaKeyV1,
        call: &InstructionV1,
        number: u8,
    ) -> Result<Prepared> {
        let payer = key.public_key();
        match message(payer, &[0; 32], MOST_UNITS, std::slice::from_ref(call)) {
            Ok(_) => self.sign(key, std::slice::from_ref(call)),
            Err(SolanaError::TooLarge) => {
                let buffer = SolanaBufferV1::new(payer, number, call.clone())?;
                self.fill(key, &buffer)?;
                self.sign(key, &[buffer.run(), buffer.close()])
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The unsigned message of `call` for an external signer, which has about a minute.
    pub(super) fn unsigned(&self, payer: [u8; 32], call: &InstructionV1) -> Result<Vec<u8>> {
        let calls = std::slice::from_ref(call);
        message(payer, &[0; 32], MOST_UNITS, calls).map_err(|error| match error {
            SolanaError::TooLarge => eyre!(
                "this step takes several transactions, which only the command with a key file sends"
            ),
            error => error.into(),
        })?;
        let units = self.trial(payer, calls)?;
        let blockhash = self.client.latest_blockhash()?;
        Ok(message(payer, &blockhash.hash, units, calls)?
            .as_bytes()
            .to_vec())
    }

    /// Fill a buffer. Only its authority can write or empty it, and closing it returns its
    /// deposit, so these transactions move nothing and need no journal: an interrupted run finds
    /// what they left.
    fn fill(&self, key: &SolanaKeyV1, buffer: &SolanaBufferV1) -> Result<()> {
        let state =
            || -> Result<_> { Ok(buffer.state(self.client.account(&buffer.address())?.as_ref())) };
        match state()? {
            SolanaBufferStateV1::Filled => return Ok(()),
            SolanaBufferStateV1::Occupied => self.complete(key, &[buffer.close()])?,
            SolanaBufferStateV1::Writable => {}
        }
        self.complete(key, &buffer.parts())?;
        ensure!(
            state()? == SolanaBufferStateV1::Filled,
            "the buffer holds something else than was written; run the command again"
        );
        Ok(())
    }

    /// Send each instruction in a transaction of its own and wait until all are finalized.
    fn complete(&self, key: &SolanaKeyV1, calls: &[InstructionV1]) -> Result<()> {
        let mut open = calls
            .iter()
            .map(|call| {
                let prepared = self.sign(key, std::slice::from_ref(call))?;
                let id = self.client.send_transaction(&prepared.raw)?;
                Ok((id, prepared.last_valid_height))
            })
            .collect::<Result<Vec<_>>>()?;
        let started = Instant::now();
        loop {
            // Read before the outcomes: only then does a missing one mean that none will come.
            let height = self.client.finalized_height()?;
            let mut waiting = Vec::new();
            for (id, last) in open {
                match self.client.transaction_outcome(&id)? {
                    Some(outcome) if outcome.finalized => {
                        ensure!(outcome.succeeded, "Solana refused buffer transaction {id}");
                    }
                    None if height > last => {
                        return Err(eyre!(
                            "buffer transaction {id} expired; run the command again"
                        ));
                    }
                    _ => waiting.push((id, last)),
                }
            }
            if waiting.is_empty() {
                return Ok(());
            }
            ensure!(
                started.elapsed() < self.timeout,
                "the buffer's transactions are not finalized yet; run the command again"
            );
            open = waiting;
            std::thread::sleep(self.interval);
        }
    }
}

/// The message of `calls` within a budget of `units`.
fn message(
    payer: [u8; 32],
    blockhash: &[u8; 32],
    units: u32,
    calls: &[InstructionV1],
) -> Result<SolanaMessageV1, SolanaError> {
    let calls: Vec<_> = compute_budget(units, UNIT_PRICE)
        .into_iter()
        .chain(calls.iter().cloned())
        .collect();
    SolanaMessageV1::new(payer, blockhash, &calls)
}

/// A tenth more than a trial run used: other accounts can cost the real run a little more.
fn budget(used: u64) -> u32 {
    let wanted = used.saturating_add(used / 10).saturating_add(1_000);
    u32::try_from(wanted).map_or(MOST_UNITS, |units| units.min(MOST_UNITS))
}

/// The units in an account of the token program that holds `mint` for `wallet`.
fn token_units(account: &SolanaAccountV1, mint: &[u8; 32], wallet: &[u8; 32]) -> Option<u64> {
    let (held, rest) = account.data.split_first_chunk::<32>()?;
    let (owner, rest) = rest.split_first_chunk::<32>()?;
    (account.owner == addresses::TOKEN_PROGRAM && held == mint && owner == wallet)
        .then_some(u64::from_le_bytes(*rest.first_chunk()?))
}

/// Whether the record at `effect`'s address is what the effect names.
fn judge(effect: &SolanaEffect, route: &[u8; 32], data: Vec<u8>) -> Result<Seen> {
    let record = SolanaRecordV1::parse(&data)?;
    ensure!(
        record.route == *route,
        "the record belongs to another route"
    );
    let excluded = match (effect, record.event) {
        (
            SolanaEffect::Checkpoint { height, id },
            SolanaEventV1::Checkpoint {
                height: at,
                id: stored,
                ..
            },
        ) if *height == at => (*id != stored).then(|| {
            format!(
                "the route stored another checkpoint at height {height}; submit both certificates \
                 with `iroha sccp evidence`"
            )
        }),
        (
            SolanaEffect::Settled {
                nonce,
                message_id,
                void,
            },
            SolanaEventV1::Mint {
                nonce: at,
                message_id: minted,
            },
        ) if *nonce == at => (*void || *message_id != minted)
            .then(|| format!("nonce {nonce} was minted, so it cannot be voided or minted again")),
        (
            SolanaEffect::Settled {
                nonce,
                message_id,
                void,
            },
            SolanaEventV1::Void {
                nonce: at,
                message_id: voided,
            },
        ) if *nonce == at => (!*void || voided.is_some_and(|id| id != *message_id))
            .then(|| format!("nonce {nonce} was voided; prove the void to Taira for the refund")),
        (
            SolanaEffect::Burned {
                amount, recipient, ..
            },
            SolanaEventV1::Burn { payload, .. },
        ) => {
            let payload = SccpTransferPayloadV1::decode(payload)
                .map_err(|error| eyre!("the burned payload does not decode: {error}"))?;
            (payload.amount != u128::from(*amount) || payload.recipient.bytes != *recipient).then(
                || "this number was used for a burn with another amount or recipient".to_owned(),
            )
        }
        _ => return Err(eyre!("the record's address holds another event")),
    };
    Ok(excluded.map_or(Seen::Applied(data), Seen::Excluded))
}

#[cfg(test)]
mod tests;
