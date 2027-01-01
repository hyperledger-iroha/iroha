//! The light client of Solana (`specs/sccp.md` §4.13.6): events and clocks that Taira's own
//! committee attested. It keeps no validator set, no checkpoint and no evidence of conflicts. The
//! one consensus set it stores names the Solana cluster and never changes.

use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::{
        inbound::SccpSourceLocatorV1,
        light_client::{SccpLcHeadV1, SccpLcPointV1, SccpLightClientV1},
        outbound::SccpVoidKindV1,
    },
};

use super::{
    SccpLcError, SccpVerifierWorkV1,
    prepared::{SccpLcAttemptErrorV1, SccpNativeEventV1, SccpSourceSenderV1},
    profile::SccpChainProfilesV1,
    proof::{SccpLcSetDataV1, SccpNormalizedEventV1, SccpSourceEmitterV1},
    state::{SccpLcStateView, writer::DeltaWriter},
};
use crate::{
    solana::{
        attestation::SolanaCommitteeV1,
        proof::{
            SolanaLcAdvanceV1, SolanaProofError, SolanaSourceProofV1, SolanaVerifierV1, clock_point,
        },
        record::{SolanaEventV1, SolanaRecordError},
        statement::{CLOCK_STEP_SECONDS, SolanaStatementContextV1},
    },
    v1::{
        committee::KEY_LEN,
        hashes::{keccak256, payload_hash},
        payload::SccpTransferPayloadRefV1,
    },
};

/// Genesis hash of Solana mainnet, `5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d` in base58.
pub const SOLANA_MAINNET_GENESIS_HASH: [u8; 32] = [
    0x45, 0x29, 0x69, 0x98, 0xa6, 0xf8, 0xe2, 0xa7, 0x84, 0xdb, 0x5d, 0x9f, 0x95, 0xe1, 0x8f, 0xc2,
    0x3f, 0x70, 0x44, 0x1a, 0x10, 0x39, 0x44, 0x68, 0x01, 0x08, 0x98, 0x79, 0xb0, 0x8c, 0x7e, 0xf0,
];
/// Id of the only consensus set that a Solana light client stores.
pub const SOLANA_SET_ID: u64 = 1;

/// Compiled Solana chain profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaChainProfileV1 {
    /// Genesis hash of the cluster.
    pub genesis_hash: [u8; 32],
    /// First supported source time (ms); earlier events fail closed.
    pub supported_from_ms: u64,
    /// Last supported source time (ms); later events fail closed.
    pub supported_until_ms: u64,
}

/// Solana mainnet profile version 1: 1 December 2026 to 30 June 2027, UTC.
pub const SOLANA_MAINNET: SolanaChainProfileV1 = SolanaChainProfileV1 {
    genesis_hash: SOLANA_MAINNET_GENESIS_HASH,
    supported_from_ms: 1_796_083_200_000,
    supported_until_ms: 1_814_313_600_000,
};

/// Solana mainnet profile versions compiled into this release, append-only: version `v` is
/// element `v − 1`.
pub const SOLANA_MAINNET_VERSIONS: &[SolanaChainProfileV1] = &[SOLANA_MAINNET];

impl SolanaChainProfileV1 {
    /// Canonical fixed-layout bytes committed by the policy hash.
    #[must_use]
    pub fn policy_bytes(&self) -> Vec<u8> {
        let mut out = b"SCCP/LC/PROFILE/SOLANA/V1".to_vec();
        out.extend_from_slice(&self.genesis_hash);
        for value in [
            self.supported_from_ms,
            self.supported_until_ms,
            CLOCK_STEP_SECONDS,
            super::profile::MAX_SOURCE_FUTURE_MS,
        ] {
            out.extend_from_slice(&value.to_be_bytes());
        }
        out
    }

    /// Keccak-256 of [`Self::policy_bytes`]: the hash an `ActivateLightClientProfile` names and
    /// world state records for this version (§4.13.2).
    #[must_use]
    pub fn profile_hash(&self) -> [u8; 32] {
        keccak256(&[&self.policy_bytes()])
    }

    fn check_time(&self, source_ms: u64) -> Result<(), SolanaProofError> {
        if (self.supported_from_ms..=self.supported_until_ms).contains(&source_ms) {
            Ok(())
        } else {
            Err(SolanaProofError::UnsupportedTime { source_ms })
        }
    }
}

/// The stored consensus set of a Solana light client: the cluster whose events count. Who signs
/// is Taira's current committee, so there are no keys here.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaClusterV1")]
pub struct SolanaClusterV1 {
    /// Genesis hash of the cluster.
    #[norito(with = "crate::json_utils::hex32")]
    pub genesis_hash: [u8; 32],
}

/// What the Parliament certifies to start a Solana light client.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::light_client::solana::SolanaLcBootstrapV1")]
pub struct SolanaLcBootstrapV1 {
    /// The cluster to follow.
    pub cluster: SolanaClusterV1,
    /// A finalized clock to start from, in seconds: a multiple of ten minutes.
    #[norito(with = "crate::json_utils::u64_string")]
    pub seconds: u64,
}

/// Who attests at the block that executes a proof.
#[derive(Clone, Copy, Debug)]
pub struct SccpLcAttestingV1<'a> {
    /// Taira's network id.
    pub network_id: [u8; 32],
    /// Taira's consensus instance.
    pub instance: [u8; 32],
    /// The current committee.
    pub committee: SolanaCommitteeV1<'a>,
}

/// An owned [`SccpLcAttestingV1`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SccpLcAttestorsV1 {
    /// Taira's network id.
    pub network_id: [u8; 32],
    /// Taira's consensus instance.
    pub instance: [u8; 32],
    /// Generation of the current committee.
    pub generation: u64,
    /// The committee's keys in canonical order.
    pub keys: Vec<[u8; KEY_LEN]>,
}

impl SccpLcAttestorsV1 {
    /// Borrow the committee for a check.
    #[must_use]
    pub fn as_attesting(&self) -> SccpLcAttestingV1<'_> {
        SccpLcAttestingV1 {
            network_id: self.network_id,
            instance: self.instance,
            committee: SolanaCommitteeV1 {
                generation: self.generation,
                keys: &self.keys,
            },
        }
    }
}

/// A profile with the committee whose signatures it accepts.
#[derive(Clone, Copy, Debug)]
pub(super) struct SolanaContext<'a> {
    pub(super) profile: &'a SolanaChainProfileV1,
    pub(super) attesting: SccpLcAttestingV1<'a>,
    pub(super) taira_now_ms: u64,
}

impl<'a> SolanaContext<'a> {
    /// The active profile and the committee of `view`.
    pub(super) fn new<V: SccpLcStateView + ?Sized>(
        profiles: &'a SccpChainProfilesV1,
        view: &'a V,
        taira_now_ms: u64,
    ) -> Result<Self, SccpLcError> {
        let unsupported = SccpLcError::UnsupportedNetwork(SccpNetworkV1::SolanaMainnet);
        Ok(Self {
            profile: profiles.solana()?,
            attesting: view.attesting().ok_or(unsupported)?,
            taira_now_ms,
        })
    }

    const fn verifier(&self) -> SolanaVerifierV1<'a> {
        SolanaVerifierV1 {
            context: SolanaStatementContextV1 {
                network_id: self.attesting.network_id,
                instance: self.attesting.instance,
                genesis_hash: self.profile.genesis_hash,
            },
            committee: self.attesting.committee,
            taira_now_ms: self.taira_now_ms,
        }
    }

    /// Check an advance of `head`. Returns the new head, or `None` when it is already there.
    pub(super) fn advance(
        &self,
        head: &SccpLcHeadV1,
        advance: &SolanaLcAdvanceV1,
    ) -> Result<Option<SccpLcHeadV1>, SccpLcError> {
        self.profile
            .check_time(advance.seconds.saturating_mul(1_000))?;
        Ok(apply_advance(&self.verifier(), head, advance)?)
    }

    /// Check a proof for `route`. Returns its event and the point that orders it.
    pub(super) fn proof(
        &self,
        route: SccpNetworkV1,
        proof: &SolanaSourceProofV1,
    ) -> Result<(SccpNativeEventV1, SccpLcPointV1), SccpLcError> {
        let (event, point) = verify_proof(&self.verifier(), route, proof)?;
        self.profile.check_time(point.source_time_ms)?;
        Ok((event, point))
    }
}

/// Check the start of a light client and write its one set.
pub(super) fn verify_bootstrap_into<D: DeltaWriter>(
    profile: &SolanaChainProfileV1,
    bootstrap: &SolanaLcBootstrapV1,
    taira_now_ms: u64,
    out: &mut D,
) -> Result<SccpLcHeadV1, SccpLcAttemptErrorV1>
where
    D::Error: Into<SccpLcAttemptErrorV1>,
{
    let head = first_head(profile, bootstrap, taira_now_ms).map_err(SccpLcError::from)?;
    out.encode_set(
        SOLANA_SET_ID,
        head.latest_finalized.source_height,
        None,
        &SccpLcSetDataV1::Solana(bootstrap.cluster),
    )
    .map_err(Into::into)?;
    Ok(head)
}

fn first_head(
    profile: &SolanaChainProfileV1,
    bootstrap: &SolanaLcBootstrapV1,
    taira_now_ms: u64,
) -> Result<SccpLcHeadV1, SolanaProofError> {
    if bootstrap.cluster.genesis_hash != profile.genesis_hash {
        return Err(SolanaProofError::OtherCluster);
    }
    if bootstrap.seconds == 0 || !bootstrap.seconds.is_multiple_of(CLOCK_STEP_SECONDS) {
        return Err(SolanaProofError::BadClock);
    }
    let start = clock_point(&profile.genesis_hash, bootstrap.seconds)?;
    profile.check_time(start.source_time_ms)?;
    if start.source_time_ms > taira_now_ms {
        return Err(SolanaProofError::InFuture {
            source_ms: start.source_time_ms,
            taira_now_ms,
        });
    }
    Ok(SccpLcHeadV1 {
        latest_set_id: SOLANA_SET_ID,
        latest_finalized: start,
        last_progress_taira_ms: taira_now_ms,
    })
}

/// Taira time from which new locks stop, because the clock was not attested for the client's
/// bound. An advance is accepted all the same, so this never needs a new start.
pub(super) const fn weak_subjectivity_deadline_ms(light_client: &SccpLightClientV1) -> u64 {
    light_client
        .head
        .latest_finalized
        .source_time_ms
        .saturating_add(light_client.params.ws_bound_ms)
}

/// Work of an advance: one signature check over the committee.
pub(super) fn advance_work() -> SccpVerifierWorkV1 {
    SccpVerifierWorkV1 {
        bls_vote_attestations: 1,
        ..SccpVerifierWorkV1::default()
    }
}

/// Work of a proof: one signature check over the committee, for one event.
pub(super) fn proof_work() -> SccpVerifierWorkV1 {
    SccpVerifierWorkV1 {
        proofs: 1,
        ..advance_work()
    }
}

/// Whether an advance names a later clock than the head. The signature is not checked.
pub(super) const fn claims_progress(advance: &SolanaLcAdvanceV1, head: &SccpLcHeadV1) -> bool {
    advance.seconds > head.latest_finalized.source_height
}

/// Check an advance and return the new head, or `None` when the head is already there.
fn apply_advance(
    verifier: &SolanaVerifierV1<'_>,
    head: &SccpLcHeadV1,
    advance: &SolanaLcAdvanceV1,
) -> Result<Option<SccpLcHeadV1>, SolanaProofError> {
    let next = verifier.advance(head.latest_finalized.source_height, advance)?;
    Ok(next.map(|latest_finalized| SccpLcHeadV1 {
        latest_set_id: head.latest_set_id,
        latest_finalized,
        last_progress_taira_ms: verifier.taira_now_ms,
    }))
}

/// Check a proof for `route` and return its event with the point that orders it.
fn verify_proof(
    verifier: &SolanaVerifierV1<'_>,
    route: SccpNetworkV1,
    proof: &SolanaSourceProofV1,
) -> Result<(SccpNativeEventV1, SccpLcPointV1), SolanaProofError> {
    let record = verifier.open(proof)?;
    let point = verifier.point(record.time_ms / 1_000)?;
    let emitter = SccpSourceEmitterV1::Solana {
        program: proof.program,
        route: record.route,
    };
    let locator = SccpSourceLocatorV1 {
        source_height: point.source_height,
        block_hash: point.block_hash,
        index_in_block: 0,
    };
    let event = match record.event {
        SolanaEventV1::Burn {
            message_id,
            payload,
        } => {
            let decoded = SccpTransferPayloadRefV1::decode(payload)
                .map_err(|_| SolanaRecordError::BadField)?;
            let sender = decoded
                .sender
                .bytes
                .try_into()
                .map(SccpSourceSenderV1::Solana)
                .map_err(|_| SolanaRecordError::BadField)?;
            if decoded.source() != Some(route) || decoded.sender.codec != sender.codec() {
                return Err(SolanaRecordError::BadField.into());
            }
            SccpNormalizedEventV1::TransferToTaira {
                emitter,
                message_id,
                sender,
                nonce: decoded.nonce,
                payload_hash: payload_hash(payload),
                locator,
            }
        }
        SolanaEventV1::Checkpoint {
            height,
            id,
            installed: Some(installed),
        } => SccpNormalizedEventV1::Rotation {
            emitter,
            generation: installed.generation,
            committee_root: installed.root,
            until_ms: installed.until_ms,
            start_height: height.checked_add(1).ok_or(SolanaRecordError::BadField)?,
            checkpoint_id: id,
            source_time_ms: record.time_ms,
            locator,
        },
        SolanaEventV1::Checkpoint {
            installed: None, ..
        } => return Err(SolanaProofError::NoEvent),
        SolanaEventV1::Void { nonce, message_id } => SccpNormalizedEventV1::Void {
            emitter,
            kind: if message_id.is_some() {
                SccpVoidKindV1::Expired
            } else {
                SccpVoidKindV1::Frozen
            },
            first_nonce: nonce,
            count: 1,
            message_id_or_zero: message_id.unwrap_or_default(),
            locator,
        },
        SolanaEventV1::Mint { nonce, message_id } => SccpNormalizedEventV1::Finalized {
            emitter,
            message_id,
            nonce,
            amount: None,
            locator,
        },
    };
    Ok((event, point))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        solana::{
            proof::tests::{NOW_SECONDS, PROGRAM, ROUTE, Taira},
            record::{BURN_MAGIC, CHECKPOINT_MAGIC, MINT_MAGIC, VOID_MAGIC},
        },
        v1::payload::SccpTransferPayloadV1,
    };

    const NETWORK: SccpNetworkV1 = SccpNetworkV1::SolanaMainnet;
    const EMITTER: SccpSourceEmitterV1 = SccpSourceEmitterV1::Solana {
        program: PROGRAM,
        route: ROUTE,
    };

    fn record(magic: &[u8; 8], fields: &[&[u8]]) -> Vec<u8> {
        let time = (NOW_SECONDS * 1_000).to_be_bytes();
        [&[magic.as_slice(), &ROUTE, &time], fields]
            .concat()
            .concat()
    }

    fn payload(source: SccpNetworkV1, sender: Vec<u8>) -> Vec<u8> {
        SccpTransferPayloadV1::inbound(source, 12, 1, 500, sender, b"recipient".to_vec())
            .and_then(|payload| payload.encode())
            .expect("a payload")
    }

    fn event(record: Vec<u8>) -> Result<SccpNativeEventV1, SolanaProofError> {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let (event, point) = verify_proof(&verifier, NETWORK, &taira.proof(record))?;
        assert_eq!(Ok(point), verifier.point(NOW_SECONDS));
        Ok(event)
    }

    fn locator() -> SccpSourceLocatorV1 {
        let point = Taira::new()
            .verifier()
            .point(NOW_SECONDS)
            .expect("a point in time");
        SccpSourceLocatorV1 {
            source_height: NOW_SECONDS,
            block_hash: point.block_hash,
            index_in_block: 0,
        }
    }

    #[test]
    fn a_burn_becomes_a_transfer_from_its_owner() {
        let payload = payload(NETWORK, vec![7; 32]);
        assert_eq!(
            event(record(BURN_MAGIC, &[&[6; 32], &payload])),
            Ok(SccpNormalizedEventV1::TransferToTaira {
                emitter: EMITTER,
                message_id: [6; 32],
                sender: SccpSourceSenderV1::Solana([7; 32]),
                nonce: 12,
                payload_hash: payload_hash(&payload),
                locator: locator(),
            })
        );
    }

    #[test]
    fn a_burn_with_a_foreign_payload_is_refused() {
        let refused = Err(SolanaProofError::Record(SolanaRecordError::BadField));
        let foreign = payload(SccpNetworkV1::BscMainnet, vec![7; 20]);
        for payload in [foreign, b"no payload".to_vec()] {
            assert_eq!(event(record(BURN_MAGIC, &[&[6; 32], &payload])), refused);
        }
    }

    #[test]
    fn a_checkpoint_counts_only_as_a_rotation() {
        let checkpoint = |height: u64, generation: u64, until_ms: u64, root: [u8; 32]| {
            event(record(
                CHECKPOINT_MAGIC,
                &[
                    &height.to_be_bytes(),
                    &[6; 32],
                    &generation.to_be_bytes(),
                    &until_ms.to_be_bytes(),
                    &root,
                ],
            ))
        };
        assert_eq!(
            checkpoint(40, 3, 9_000, [8; 32]),
            Ok(SccpNormalizedEventV1::Rotation {
                emitter: EMITTER,
                generation: 3,
                committee_root: [8; 32],
                until_ms: 9_000,
                start_height: 41,
                checkpoint_id: [6; 32],
                source_time_ms: NOW_SECONDS * 1_000,
                locator: locator(),
            })
        );
        assert_eq!(
            checkpoint(40, 0, 0, [0; 32]),
            Err(SolanaProofError::NoEvent)
        );
        assert_eq!(
            checkpoint(u64::MAX, 3, 9_000, [8; 32]),
            Err(SolanaProofError::Record(SolanaRecordError::BadField))
        );
    }

    #[test]
    fn voids_and_mints_name_one_nonce() {
        for (id, kind) in [
            ([0; 32], SccpVoidKindV1::Frozen),
            ([6; 32], SccpVoidKindV1::Expired),
        ] {
            assert_eq!(
                event(record(VOID_MAGIC, &[&5_u64.to_be_bytes(), &id])),
                Ok(SccpNormalizedEventV1::Void {
                    emitter: EMITTER,
                    kind,
                    first_nonce: 5,
                    count: 1,
                    message_id_or_zero: id,
                    locator: locator(),
                })
            );
        }
        assert_eq!(
            event(record(MINT_MAGIC, &[&5_u64.to_be_bytes(), &[6; 32]])),
            Ok(SccpNormalizedEventV1::Finalized {
                emitter: EMITTER,
                message_id: [6; 32],
                nonce: 5,
                amount: None,
                locator: locator(),
            })
        );
    }

    /// The profile of the test cluster around [`NOW_SECONDS`].
    fn profile() -> SolanaChainProfileV1 {
        SolanaChainProfileV1 {
            genesis_hash: Taira::new().verifier().context.genesis_hash,
            supported_from_ms: (NOW_SECONDS - 6_000) * 1_000,
            supported_until_ms: (NOW_SECONDS + 6_000) * 1_000,
        }
    }

    /// `check` under `profile`, with the test committee and Taira's time at `now` seconds.
    fn with_context<T>(
        profile: &SolanaChainProfileV1,
        now: u64,
        check: impl FnOnce(&Taira, SolanaContext<'_>) -> T,
    ) -> T {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let context = SolanaContext {
            profile,
            attesting: SccpLcAttestingV1 {
                network_id: verifier.context.network_id,
                instance: verifier.context.instance,
                committee: verifier.committee,
            },
            taira_now_ms: now * 1_000,
        };
        check(&taira, context)
    }

    fn bootstrap(seconds: u64) -> SolanaLcBootstrapV1 {
        SolanaLcBootstrapV1 {
            cluster: SolanaClusterV1 {
                genesis_hash: profile().genesis_hash,
            },
            seconds,
        }
    }

    #[test]
    fn the_compiled_profile_is_solana_mainnet() {
        assert_eq!(
            crate::solana::address::encode(&SOLANA_MAINNET.genesis_hash),
            "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
        );
        assert_eq!(SOLANA_MAINNET_VERSIONS, [SOLANA_MAINNET]);
        let bytes = SOLANA_MAINNET.policy_bytes();
        assert_eq!(bytes.len(), 25 + 32 + 4 * 8);
        assert_eq!(SOLANA_MAINNET.profile_hash(), keccak256(&[&bytes]));
        for changed in [
            SolanaChainProfileV1 {
                genesis_hash: [1; 32],
                ..SOLANA_MAINNET
            },
            SolanaChainProfileV1 {
                supported_from_ms: 1,
                ..SOLANA_MAINNET
            },
            SolanaChainProfileV1 {
                supported_until_ms: 1,
                ..SOLANA_MAINNET
            },
        ] {
            assert_ne!(changed.profile_hash(), SOLANA_MAINNET.profile_hash());
        }
    }

    #[test]
    fn a_client_starts_with_the_cluster_as_its_only_set() {
        let mut delta = crate::light_client::state::SccpLcDeltaV1::default();
        let start = bootstrap(NOW_SECONDS);
        let head = verify_bootstrap_into(&profile(), &start, NOW_SECONDS * 1_000, &mut delta)
            .expect("a good start");
        assert_eq!(head.latest_set_id, SOLANA_SET_ID);
        assert_eq!(
            Ok(head.latest_finalized),
            clock_point(&profile().genesis_hash, NOW_SECONDS)
        );
        let [set] = delta.new_sets.as_slice() else {
            panic!("one set, not {}", delta.new_sets.len());
        };
        assert_eq!(set.set_id, SOLANA_SET_ID);
        assert_eq!(
            SccpLcSetDataV1::from_frame(&set.set_bytes),
            Ok(SccpLcSetDataV1::Solana(start.cluster))
        );
    }

    #[test]
    fn a_bad_start_is_refused() {
        let start = |start: SolanaLcBootstrapV1| {
            first_head(&profile(), &start, NOW_SECONDS * 1_000).expect_err("a refusal")
        };
        let mut other = bootstrap(NOW_SECONDS);
        other.cluster.genesis_hash = [9; 32];
        assert_eq!(start(other), SolanaProofError::OtherCluster);
        for seconds in [0, NOW_SECONDS - 1] {
            assert_eq!(start(bootstrap(seconds)), SolanaProofError::BadClock);
        }
        let early = NOW_SECONDS - 6_600;
        assert_eq!(
            start(bootstrap(early)),
            SolanaProofError::UnsupportedTime {
                source_ms: early * 1_000
            }
        );
        assert_eq!(
            start(bootstrap(NOW_SECONDS + 600)),
            SolanaProofError::InFuture {
                source_ms: (NOW_SECONDS + 600) * 1_000,
                taira_now_ms: NOW_SECONDS * 1_000,
            }
        );
    }

    #[test]
    fn events_and_clocks_outside_the_supported_time_are_refused() {
        let ended = SolanaChainProfileV1 {
            supported_until_ms: NOW_SECONDS * 1_000 - 1,
            ..profile()
        };
        let refused = SccpLcError::Solana(SolanaProofError::UnsupportedTime {
            source_ms: NOW_SECONDS * 1_000,
        });
        let mint = record(MINT_MAGIC, &[&5_u64.to_be_bytes(), &[6; 32]]);
        with_context(&ended, NOW_SECONDS, |taira, context| {
            let head = first_head(context.profile, &bootstrap(NOW_SECONDS - 600), u64::MAX)
                .expect("a head");
            let clock = taira.clock(NOW_SECONDS);
            assert_eq!(context.advance(&head, &clock), Err(refused));
            let proof = taira.proof(mint.clone());
            assert_eq!(context.proof(NETWORK, &proof), Err(refused));
        });
        with_context(&profile(), NOW_SECONDS, |taira, context| {
            let head = first_head(context.profile, &bootstrap(NOW_SECONDS - 600), u64::MAX)
                .expect("a head");
            let clock = taira.clock(NOW_SECONDS);
            assert!(matches!(context.advance(&head, &clock), Ok(Some(_))));
            let proof = taira.proof(mint.clone());
            assert!(context.proof(NETWORK, &proof).is_ok());
        });
    }

    #[test]
    fn work_counts_one_signature_check() {
        assert_eq!(advance_work().bls_vote_attestations, 1);
        assert_eq!(advance_work().proofs, 0);
        assert_eq!(proof_work().bls_vote_attestations, 1);
        assert_eq!(proof_work().proofs, 1);
    }

    #[test]
    fn an_advance_moves_only_the_clock() {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let head = SccpLcHeadV1 {
            latest_set_id: 4,
            latest_finalized: verifier.point(NOW_SECONDS - 600).expect("a time"),
            last_progress_taira_ms: 1,
        };
        let advance = taira.clock(NOW_SECONDS);
        assert!(claims_progress(&advance, &head));
        let next = apply_advance(&verifier, &head, &advance)
            .expect("a good advance")
            .expect("a later clock");
        assert_eq!(next.latest_set_id, 4);
        assert_eq!(Ok(next.latest_finalized), verifier.point(NOW_SECONDS));
        assert_eq!(next.last_progress_taira_ms, verifier.taira_now_ms);
        assert!(!claims_progress(&advance, &next));
        assert_eq!(apply_advance(&verifier, &next, &advance), Ok(None));
    }
}
