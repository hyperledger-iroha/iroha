//! The proof of a burn or a void with the advances it needs, verified over one original
//! light-client observation, and the recipient's own bundle for a burn.

use super::{
    catch_up::{CatchUp, Purpose},
    *,
};
use iroha_data_model::{
    account::{Account, AccountAddress, AccountId},
    isi::{
        Register,
        sccp::{AdvanceSccpLightClientV1, SubmitSccpInboundMessageV1},
    },
    sccp::light_client::SccpLcAdvanceBytesV1,
};
use iroha_sccp::{
    light_client::{SccpLcError, proof::SccpNormalizedEventV1},
    v1::payload::SccpTransferPayloadV1,
};
use iroha_sccp_rpc::builders::{AdvanceBudgetV1, build_verified};

/// Build and verify one advance of the light client that `replay` holds.
///
/// A source that fails midway yields a shorter advance that is as valid, so all of them are
/// asked for a whole one first: a run is limited to a number of advances, not of steps. The
/// last of them may only be behind the others, so whatever it answers, a shorter one is next.
pub(super) fn verified_advance(
    builder: &dyn SourceChainBuilder,
    replay: &LightClientReplayV1,
    now: u64,
) -> Result<SccpLcAdvanceBytesV1> {
    let client = replay.light_client()?;
    let build = |budget| {
        build_verified(
            builder,
            || builder.advance(replay, budget),
            |advance| replay.clone().advance(advance, now).map(|_| ()),
        )
    };
    let budget = AdvanceBudgetV1::for_params(&client.params, usize::MAX);
    Ok(match build(budget.whole()) {
        Err(error) if error.is_source_failure() => build(budget)?,
        built => built?,
    })
}

/// The source event that a run proves.
#[derive(Clone, Copy)]
enum Wanted<'a> {
    /// A burn with this payload. A source that proves another one is passed over.
    Burn(&'a SourceEventRefV1, &'a [u8]),
    /// A void, which the caller compares with the record that it refunds.
    Void(&'a SourceEventRefV1),
}

impl<'a> Wanted<'a> {
    fn purpose(self) -> Purpose {
        match self {
            Self::Burn(..) => Purpose::Claim,
            Self::Void(_) => Purpose::Refund,
        }
    }

    fn reference(self) -> &'a SourceEventRefV1 {
        match self {
            Self::Burn(event, _) | Self::Void(event) => event,
        }
    }

    fn check(self, event: &SccpNormalizedEventV1) -> Result<(), SccpLcError> {
        match self {
            Self::Burn(_, payload) => require_event_payload(event, payload)
                .map_err(|_| SccpLcError::MalformedFrame("claim payload")),
            Self::Void(_) => Ok(()),
        }
    }
}

/// The proof of one source event, with the locally verified advances that it needs first.
pub(super) struct Evidence {
    /// The event as the proof shows it.
    pub event: SccpNormalizedEventV1,
    pub advances: Vec<AdvanceSccpLightClientV1>,
    pub source: SourceEvidenceV1,
    pub trust: Vec<SccpEvidenceItemV1>,
}

/// Select the nearest checkpoint across replay-learned and retained original state.
struct View<'a> {
    original: &'a dyn TairaLightClientView,
    replay: &'a LightClientReplayV1,
    checkpoints: std::cell::RefCell<Vec<SccpLcCheckpointV1>>,
}
impl TairaLightClientView for View<'_> {
    fn light_client(&self) -> std::result::Result<SccpLightClientV1, BuildError> {
        self.replay.light_client()
    }
    fn sets(&self) -> std::result::Result<Vec<SccpLcConsensusSetV1>, BuildError> {
        self.replay.sets()
    }
    fn checkpoint_covering(
        &self,
        height: u64,
    ) -> std::result::Result<Option<SccpLcCheckpointV1>, BuildError> {
        let retained = self.original.checkpoint_covering(height)?;
        if let Some(checkpoint) = retained {
            self.checkpoints.borrow_mut().push(checkpoint);
        }
        Ok(self
            .replay
            .checkpoint_covering(height)?
            .into_iter()
            .chain(retained)
            .min_by_key(|checkpoint| checkpoint.data.source_height))
    }
}

/// The proof of a burn with `payload`.
pub(super) fn prove_claim(
    profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    client: &BlockingClient,
    authority: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    builder: &dyn SourceChainBuilder,
    (event, payload): (&SourceEventRefV1, &[u8]),
    catch_up: CatchUp,
) -> Result<Evidence> {
    let wanted = Wanted::Burn(event, payload);
    prove_event(
        profiles, client, authority, network, builder, wanted, catch_up,
    )
}

/// The proof of a void. Its caller compares [`Evidence::event`] with the record that it refunds
/// before it sends anything.
pub(super) fn prove_void(
    profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    client: &BlockingClient,
    authority: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    builder: &dyn SourceChainBuilder,
    event: &SourceEventRefV1,
) -> Result<Evidence> {
    let (wanted, catch_up) = (Wanted::Void(event), CatchUp::alone(network));
    prove_event(
        profiles, client, authority, network, builder, wanted, catch_up,
    )
}

fn prove_event(
    profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
    client: &BlockingClient,
    authority: &origin::AuthenticatedOrigin,
    network: SccpNetworkV1,
    builder: &dyn SourceChainBuilder,
    wanted: Wanted<'_>,
    catch_up: CatchUp,
) -> Result<Evidence> {
    let original = ToriiLightClient::authenticated(client, authority, network, profiles)?;
    let now = authority.source_verification_time_ms(wall_clock_ms());
    let mut evidence = build(&original, original.replay(), builder, wanted, catch_up, now)?;
    super::require_ton_reference(wanted.reference(), &evidence.source)?;
    let trust = original.retained_trust(&evidence.advances, &evidence.source, now)?;
    evidence.trust.push(trust);
    Ok(evidence)
}

fn build(
    original: &dyn TairaLightClientView,
    mut replay: LightClientReplayV1,
    builder: &dyn SourceChainBuilder,
    wanted: Wanted<'_>,
    catch_up: CatchUp,
    now: u64,
) -> Result<Evidence> {
    let network = replay.network();
    eyre::ensure!(
        builder.network() == network,
        "source builder differs from the original light-client network"
    );
    let stored = replay.clone();
    let mut advances = Vec::new();
    loop {
        let view = View {
            original,
            replay: &replay,
            checkpoints: std::cell::RefCell::new(Vec::new()),
        };
        let verify = |state: &LightClientReplayV1, evidence: &SourceEvidenceV1| {
            let mut check = state.clone();
            check.record_checkpoints(&view.checkpoints.borrow());
            let verified = check.verify_evidence(evidence, now)?;
            wanted.check(&verified.event)?;
            Ok::<_, SccpLcError>(verified.event)
        };
        let proof = build_verified(
            builder,
            || builder.evidence(wanted.reference(), &view, now),
            |evidence| verify(&replay, evidence).map(|_| ()),
        );
        let missing = match proof {
            Ok(source) => {
                let event = verify(&replay, &source)?;
                match catch_up {
                    CatchUp::Bundled(limit) => eyre::ensure!(
                        advances.len() + source.backfills.len() <= usize::from(limit),
                        "claim prerequisites exceed --max-advances; use separate keeper advances \
                         first"
                    ),
                    // The sources failed at first for another reason than a missing epoch.
                    CatchUp::Separate
                        if !advances.is_empty() && verify(&stored, &source).is_ok() =>
                    {
                        advances.clear();
                    }
                    CatchUp::Separate | CatchUp::Never => {}
                }
                return Ok(Evidence {
                    event,
                    advances,
                    source,
                    trust: Vec::new(),
                });
            }
            // The stored head may be behind the event. The last source can have failed for
            // another reason than the ones before it, so its error does not decide this.
            Err(missing) if missing.is_source_failure() && advances.len() < catch_up.limit() => {
                missing
            }
            Err(missing) if missing.is_source_failure() && catch_up == CatchUp::Separate => {
                return Err(super::catch_up::not_enough(
                    wanted.purpose(),
                    network,
                    &missing,
                ));
            }
            Err(error) => return Err(error.into()),
        };
        let current = replay.light_client()?;
        let advance = verified_advance(builder, &replay, now).map_err(|error| {
            eyre!(
                "no proof of the {} yet ({missing}), and no advance that could help: {error}",
                wanted.purpose().event()
            )
        })?;
        let delta = replay.advance(&advance, now)?;
        if catch_up == CatchUp::Separate && delta.new_sets.is_empty() {
            // The epoch of the event is not what is missing.
            return Err(missing.into());
        }
        eyre::ensure!(
            replay.light_client()?.state_hash != current.state_hash,
            "source advance makes no progress; wait for source finality or separate keeper catch-up"
        );
        advances.push(AdvanceSccpLightClientV1 {
            network,
            // A bundle fails as a whole if the light client moved. An advance on its own that
            // comes second changes nothing instead.
            expected_state_hash: matches!(catch_up, CatchUp::Bundled(_))
                .then_some(current.state_hash),
            advance,
        });
    }
}

pub(super) fn require_recipient(authority: &AccountId, payload: &[u8], fee: u128) -> Result<()> {
    let payload = SccpTransferPayloadV1::decode(payload)?;
    eyre::ensure!(
        authority.class() == iroha_data_model::account::AccountClass::SingleKey,
        "a multisig recipient cannot self-claim"
    );
    eyre::ensure!(
        AccountAddress::matches_account_id_bytes(authority, &payload.recipient.bytes),
        "--self-claim requires the configured authority to be the burned payload recipient"
    );
    eyre::ensure!(
        payload.amount > fee,
        "claim amount does not exceed the self-claim fee"
    );
    Ok(())
}

pub(super) fn instructions(
    authority: &AccountId,
    register: bool,
    network: SccpNetworkV1,
    revision: u32,
    payload: Vec<u8>,
    evidence: Evidence,
) -> Result<Vec<InstructionBox>> {
    let mut instructions = Vec::new();
    if register {
        instructions.push(Register::account(Account::new(authority.clone())).into());
    }
    for advance in evidence.advances {
        eyre::ensure!(
            advance.network == network.source_chain() && advance.expected_state_hash.is_some(),
            "claim catch-up advance lacks its original network and state expectation"
        );
        instructions.push(advance.into());
    }
    instructions.extend(evidence.source.backfills.into_iter().map(|advance| {
        AdvanceSccpLightClientV1 {
            network: network.source_chain(),
            expected_state_hash: None,
            advance,
        }
        .into()
    }));
    instructions.push(
        SubmitSccpInboundMessageV1 {
            network,
            revision,
            payload,
            proof: evidence.source.proof,
        }
        .into(),
    );
    Ok(instructions)
}

/// Bind independently discovered bytes to the event authenticated by the native verifier.
pub(super) fn require_event_payload(event: &SccpNormalizedEventV1, payload: &[u8]) -> Result<()> {
    eyre::ensure!(
        matches!(event, SccpNormalizedEventV1::TransferToTaira { payload_hash, .. }
        if *payload_hash == iroha_sccp::v1::hashes::payload_hash(payload)),
        "verified source event differs from the discovered burn payload"
    );
    Ok(())
}

#[cfg(test)]
mod tests;
