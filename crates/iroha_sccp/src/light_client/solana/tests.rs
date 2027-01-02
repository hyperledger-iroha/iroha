//! Solana light client against blocks of a local 4.5.2 validator and a synthetic cluster.

use std::sync::OnceLock;

use norito::json::Value;

use super::*;
use crate::{
    light_client::{
        SccpLcAdvanceV1, SccpLcBootstrapDataV1, SccpLcEvidenceV1, SccpSourceProofV1,
        state::SccpLcMemoryStateV1,
    },
    solana_source::{
        SolanaShredBlockV1, SolanaSourceError, SolanaVoterV1, SolanaWitnessV1, rank_voters,
        voters_of,
    },
    test_support::{
        ethereum::plain_hex,
        solana::{
            SyntheticSolanaClusterV1 as Cluster, SyntheticVotes, batch, footer, parent_marker,
            shreds, synthetic_profile,
        },
        taira_account,
    },
    v1::payload::SccpTransferPayloadV1,
};

const ROUTE: SccpNetworkV1 = SccpNetworkV1::SolanaTestnet;
const BRIDGE: [u8; 32] = [0xb4; 32];
/// Time of the synthetic cluster's first blocks (ms).
const T0: u64 = 1_798_700_000_000;
const HOUR: u64 = 3_600_000;
const EPOCH: u64 = 432_000;

fn profile() -> SolanaChainProfileV1 {
    synthetic_profile(T0 + 90 * 24 * HOUR)
}

fn params() -> SccpLightClientParamsV1 {
    SccpLightClientParamsV1::defaults_for(ROUTE).expect("Solana parameters")
}

fn install(set: SolanaEpochV1, block: SolanaBlockProofV1, now: u64) -> SccpLcMemoryStateV1 {
    let initial = verify_bootstrap(
        &profile(),
        &params(),
        &SolanaLcBootstrapV1 { set, block },
        now,
    )
    .expect("bootstrap");
    let mut state = SccpLcMemoryStateV1::new();
    state.install(ROUTE, &initial);
    state
}

fn client(state: &SccpLcMemoryStateV1) -> SccpLightClientV1 {
    state.light_client(ROUTE).expect("installed client")
}

fn advance(
    state: &mut SccpLcMemoryStateV1,
    advance: &SolanaLcAdvanceV1,
    now: u64,
) -> Result<bool, SccpLcError> {
    let delta = apply_advance(&profile(), state, &client(state), advance, now)?;
    state.apply(ROUTE, &delta);
    Ok(!delta.is_empty())
}

fn event(
    state: &SccpLcMemoryStateV1,
    proof: &SolanaSourceProofV1,
    now: u64,
) -> Result<SccpNormalizedEventV1, SccpLcError> {
    verify_proof(&profile(), state, &client(state), ROUTE, proof, now).map(|proof| proof.event)
}

fn solana(error: SolanaLcError) -> SccpLcError {
    error.into()
}

// ---------------------------------------------------------------------------------------------
// Blocks of a local validator (`contracts/solana/sccp/tests/validator.mjs --alpenglow`)
// ---------------------------------------------------------------------------------------------

struct Captured {
    name: String,
    block: SolanaShredBlockV1,
    certificate: SolanaCertificateV1,
    witness: SolanaWitnessV1,
    set: SolanaEpochV1,
    accounts: Vec<u8>,
    json: Value,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).expect(key)
}

fn word(value: &Value, key: &str) -> [u8; 32] {
    plain_hex(text(value, key)).try_into().expect(key)
}

/// A shred is stored without the zeros before its last 152 bytes.
fn stored_shred(value: &Value) -> Vec<u8> {
    let (head, tail) = value
        .as_str()
        .and_then(|shred| shred.split_once('.'))
        .expect("shred");
    let mut raw = plain_hex(head);
    raw.resize(1_203 - 152, 0);
    raw.extend(plain_hex(tail));
    raw
}

fn captured() -> &'static [Captured] {
    static BLOCKS: OnceLock<Vec<Captured>> = OnceLock::new();
    BLOCKS.get_or_init(|| {
        let file: Value = norito::json::from_str(include_str!(
            "../../../../../fixtures/sccp/solana_blocks_v1.json"
        ))
        .expect("fixture");
        let program = word(&file, "program");
        let blocks = file
            .get("blocks")
            .and_then(Value::as_array)
            .expect("blocks");
        blocks
            .iter()
            .map(|json| {
                let list = |key: &str| json.get(key).and_then(Value::as_array).expect(key);
                let block =
                    SolanaShredBlockV1::new(list("shreds").iter().map(stored_shred).collect())
                        .expect("complete block");
                let record = plain_hex(text(json, "event"));
                let validators: Vec<_> = list("validators")
                    .iter()
                    .map(|validator| SolanaVoterV1 {
                        vote: word(validator, "vote"),
                        node: [1; 32],
                        key: plain_hex(text(validator, "bls_key"))
                            .try_into()
                            .expect("key"),
                        stake: text(validator, "stake").parse().expect("stake"),
                        possession: None,
                    })
                    .collect();
                let ranked = rank_voters(&validators);
                let set = SolanaEpochV1 {
                    epoch: 0,
                    set_program: program,
                    shred_version: block.shred_version(),
                    validators: ranked
                        .iter()
                        .flat_map(|voter| voter.key.into_iter().chain(voter.stake.to_be_bytes()))
                        .collect(),
                };
                // The certificate of this block, in the form in which a later footer carries it.
                let last = json
                    .get("certificate")
                    .and_then(|certificate| certificate.get("final"))
                    .expect("certificate");
                assert_eq!(text(last, "bitmap"), "00010001", "one signer of rank 0");
                let certificate = crate::solana_source::SolanaRankedCertificateV1 {
                    slot: block.slot(),
                    block_id: word(json, "block_id"),
                    last: crate::solana_source::SolanaRankedVotesV1 {
                        signature: plain_hex(text(last, "signature")),
                        ranks: vec![0],
                    },
                    notarize: None,
                }
                .resolve(&ranked, &set)
                .expect("known signers");
                Captured {
                    name: text(json, "name").to_owned(),
                    certificate,
                    witness: SolanaWitnessV1 {
                        program,
                        bridge: record[..32].try_into().expect("bridge"),
                        event: record[32..].to_vec(),
                        authority: word(json, "authority"),
                        nonce_preimage: word(json, "nonce_preimage"),
                    },
                    set,
                    accounts: json
                        .get("votes")
                        .and_then(Value::as_array)
                        .map(|votes| {
                            votes
                                .iter()
                                .flat_map(|vote| plain_hex(vote.as_str().expect("vote")))
                                .collect()
                        })
                        .unwrap_or_default(),
                    block,
                    json: json.clone(),
                }
            })
            .collect()
    })
}

impl Captured {
    fn block_proof(&self) -> SolanaBlockProofV1 {
        self.block
            .block_proof(self.certificate.clone(), Vec::new())
            .expect("footer")
    }

    fn proof(&self) -> SolanaSourceProofV1 {
        self.block
            .witness_proof(self.block_proof(), &self.witness)
            .expect("witness")
    }

    fn time_ms(&self) -> u64 {
        let footer = self.json.get("footer").expect("footer");
        text(footer, "time_nanos").parse::<u64>().expect("time") / 1_000_000
    }
}

fn captured_state() -> SccpLcMemoryStateV1 {
    let first = &captured()[0];
    install(first.set.clone(), first.block_proof(), first.time_ms())
}

#[test]
fn real_blocks_have_the_ids_that_validators_signed() {
    for captured in captured() {
        assert_eq!(captured.block.block_id(), captured.certificate.block_id);
        let parent = captured.json.get("parent").expect("parent");
        assert_eq!(captured.block.parent().1, word(parent, "block_id"));
        let carried = captured
            .block
            .carried_certificate()
            .expect("footer")
            .expect("certificate of an earlier block");
        assert!(carried.slot < captured.block.slot());
        assert_eq!(carried.last.ranks, [0]);
    }
}

#[test]
fn real_events_are_proven_from_a_local_validator() {
    let state = captured_state();
    let mut kinds = Vec::new();
    for captured in captured() {
        let proof = captured.proof();
        let frame = SccpSourceProofV1::SolanaTestnet(proof.clone())
            .to_frame()
            .expect("frame");
        assert!(
            frame.len() < 45_000,
            "{} needs {} bytes",
            captured.name,
            frame.len()
        );
        let now = captured.time_ms() + 5_000;
        if captured.name == "validator set" {
            assert_eq!(
                event(&state, &proof, now),
                Err(solana(SolanaLcError::MalformedEvent)),
                "a validator set is no event of a route"
            );
            continue;
        }
        let event = event(&state, &proof, now).expect("proof");
        assert_eq!(
            event.emitter(),
            &SccpSourceEmitterV1::Solana {
                program: captured.witness.program,
                bridge: captured.witness.bridge
            }
        );
        assert_eq!(event.locator().source_height, captured.block.slot());
        assert_eq!(event.locator().block_hash, captured.block.block_id());
        kinds.push(match event {
            SccpNormalizedEventV1::TransferToTaira { sender, .. } => {
                assert_eq!(sender.codec, CODEC_SOLANA_ACCOUNT32);
                "transfer"
            }
            SccpNormalizedEventV1::Finalized { amount, .. } => {
                assert!(amount.is_some());
                "mint"
            }
            SccpNormalizedEventV1::Rotation {
                until_ms,
                source_time_ms,
                ..
            } => {
                assert!(until_ms > source_time_ms);
                "rotation"
            }
            SccpNormalizedEventV1::Void { .. } => "void",
        });
    }
    assert_eq!(kinds, ["transfer", "mint", "rotation", "void"]);
}

#[test]
fn a_real_validator_set_hands_over_to_the_next_epoch() {
    let mut state = captured_state();
    let captured = captured()
        .iter()
        .find(|captured| captured.name == "validator set")
        .expect("set block");
    let handover = SolanaLcAdvanceV1::Handover(SolanaSetHandoverV1 {
        proof: captured.proof(),
        accounts: captured.accounts.clone(),
    });
    let now = captured.time_ms() + 1_000;
    assert!(advance(&mut state, &handover, now).expect("handover"));
    let head = client(&state).head;
    assert_eq!(head.latest_set_id, 1);
    assert_eq!(head.latest_finalized.source_height, captured.block.slot());
    assert_eq!(head.latest_finalized.source_time_ms, captured.time_ms());
    let set = state.consensus_set(ROUTE, 1).expect("next set");
    assert_eq!(set.valid_from_source_height, EPOCH);
    let SccpLcSetDataV1::SolanaTestnet(next) =
        SccpLcSetDataV1::from_frame(set.set_bytes).expect("set frame")
    else {
        panic!("Solana set");
    };
    assert_eq!(next.validators, captured.set.validators);
    assert_eq!(voters_of(&captured.accounts).len(), 1);
    let old = state.consensus_set(ROUTE, 0).expect("old set");
    assert_eq!(old.superseded_at_source_ms, Some(captured.time_ms()));
    assert!(!advance(&mut state, &handover, now).expect("the same handover again"));
}

// ---------------------------------------------------------------------------------------------
// Synthetic cluster
// ---------------------------------------------------------------------------------------------

fn cluster() -> Cluster {
    Cluster::new(&[40, 30, 20, 10])
}

fn installed(cluster: &Cluster) -> SccpLcMemoryStateV1 {
    let block = cluster.block(1_000, (999, [9; 32]), T0, &[]);
    install(cluster.set(0), cluster.block_proof(&block), T0)
}

fn finalized(event: u8) -> Vec<u8> {
    [
        &[5, event][..],
        &[0; 31],
        &7_u64.to_be_bytes(),
        &900_u64.to_be_bytes(),
    ]
    .concat()
}

#[test]
fn a_bootstrap_must_be_signed_by_its_own_set_and_recent() {
    let cluster = cluster();
    let block = cluster.block(1_000, (999, [9; 32]), T0, &[]);
    let bootstrap = |set: SolanaEpochV1, now: u64| {
        verify_bootstrap(
            &profile(),
            &params(),
            &SolanaLcBootstrapV1 {
                set,
                block: cluster.block_proof(&block),
            },
            now,
        )
    };
    let initial = bootstrap(cluster.set(0), T0 + HOUR).expect("bootstrap");
    assert_eq!(initial.sets.len(), 1);
    assert_eq!(initial.sets[0].valid_from_source_height, 0);
    assert_eq!(
        initial.light_client.head.latest_finalized.source_height,
        1_000
    );
    assert_eq!(
        initial.light_client.head.latest_finalized.source_time_ms,
        T0
    );
    assert_eq!(
        weak_subjectivity_deadline_ms(&initial.light_client),
        T0 + 72 * HOUR
    );

    assert!(bootstrap(cluster.set(0), T0 + 72 * HOUR - 1).is_ok());
    assert_eq!(
        bootstrap(cluster.set(0), T0 + 72 * HOUR),
        Err(SccpLcError::StaleSigningSet {
            set_id: 0,
            stale_from_ms: T0 + 72 * HOUR
        })
    );
    assert_eq!(
        bootstrap(cluster.set(0), T0 - MAX_SOURCE_FUTURE_MS - 1),
        Err(SccpLcError::SourceTimeInFuture {
            source_ms: T0,
            taira_now_ms: T0 - MAX_SOURCE_FUTURE_MS - 1
        })
    );
    let invalid = Err(solana(SolanaLcError::InvalidSet));
    assert_eq!(bootstrap(cluster.set(1), T0), invalid, "another epoch");
    let mut set = cluster.set(0);
    set.set_program = [0; 32];
    assert_eq!(bootstrap(set, T0), invalid, "no program");
    let mut set = cluster.set(0);
    set.validators.pop();
    assert_eq!(bootstrap(set, T0), invalid, "a broken record");
    let mut set = cluster.set(0);
    set.validators.clear();
    assert_eq!(bootstrap(set, T0), invalid, "no validators");
    let mut set = cluster.set(0);
    set.validators[48..56].fill(0);
    assert_eq!(bootstrap(set, T0), invalid, "a validator without stake");
    let mut set = cluster.set(0);
    set.validators[..48].copy_from_slice(&Cluster::new(&[1; 9]).voters[8].key);
    assert_eq!(
        bootstrap(set, T0),
        Err(solana(SolanaLcError::InvalidAggregateSignature)),
        "another validator"
    );
}

#[test]
fn a_certificate_needs_its_share_of_the_stake() {
    let cluster = cluster();
    let set = cluster.set(0);
    let id = [0x1d; 32];
    let check = |votes: SyntheticVotes<'_>| {
        verify_certificate(
            &set,
            None,
            &cluster.certificate(5, id, votes),
            &LcMemory::detached(),
        )
        .map_err(|error| detached_error(&error))
    };
    let short = |required_percent| {
        Err(solana(SolanaLcError::InsufficientStake {
            required_percent,
        }))
    };
    assert_eq!(check(SyntheticVotes::Fast(&[0, 1, 3])), Ok(()), "80%");
    assert_eq!(check(SyntheticVotes::Fast(&[0, 1])), short(80), "70%");
    assert_eq!(check(SyntheticVotes::Slow(&[0, 2], &[0, 2])), Ok(()), "60%");
    assert_eq!(check(SyntheticVotes::Slow(&[0, 2], &[1, 2])), short(60));
    assert_eq!(check(SyntheticVotes::Slow(&[1, 2], &[0, 2])), short(60));
    assert_eq!(check(SyntheticVotes::Slow(&[1, 2, 3], &[0, 2])), Ok(()));
}

#[test]
fn a_vote_counts_only_for_its_block_slot_cluster_and_round() {
    let cluster = cluster();
    let all = [0, 1, 2, 3];
    let id = [0x1d; 32];
    let good = cluster.certificate(5, id, SyntheticVotes::Fast(&all));
    let check = |set: &SolanaEpochV1, certificate: &SolanaCertificateV1| {
        verify_certificate(set, None, certificate, &LcMemory::detached())
            .map_err(|error| detached_error(&error))
    };
    let set = cluster.set(0);
    assert_eq!(check(&set, &good), Ok(()));
    let invalid = Err(solana(SolanaLcError::InvalidAggregateSignature));
    let mut other = good.clone();
    other.block_id[0] ^= 1;
    assert_eq!(check(&set, &other), invalid, "another block");
    let mut other = good.clone();
    other.slot += 1;
    assert_eq!(check(&set, &other), invalid, "another slot");
    let mut fork = set.clone();
    fork.shred_version += 1;
    assert_eq!(check(&fork, &good), invalid, "another cluster");
    let SolanaVotesV1::Fast(votes) = &good.votes else {
        panic!("fast votes");
    };
    let mut other = good.clone();
    other.votes = SolanaVotesV1::Slow(SolanaSlowVotesV1 {
        notarize: votes.clone(),
        finalize: votes.clone(),
    });
    assert_eq!(
        check(&set, &other),
        invalid,
        "a notarization finalizes nothing"
    );
    let change = |change: &dyn Fn(&mut SolanaAggregateV1)| {
        let mut votes = votes.clone();
        change(&mut votes);
        let mut other = good.clone();
        other.votes = SolanaVotesV1::Fast(votes);
        check(&set, &other)
    };
    let signers = Err(solana(SolanaLcError::InvalidSigners));
    assert_eq!(change(&|votes| votes.signers[0] |= 0x10), signers);
    assert_eq!(change(&|votes| votes.signers.push(0)), signers);
    assert_eq!(change(&|votes| votes.signers.clear()), signers);
    assert_eq!(change(&|votes| votes.signers[0] = 0x0b), invalid);
    assert_eq!(change(&|votes| votes.signature.truncate(95)), invalid);
}

#[test]
fn a_signer_with_a_new_key_counts_no_stake_and_must_hold_the_key() {
    let mut cluster = cluster();
    let id = [0x1d; 32];
    let vote = cluster.voters[2].vote;
    let fresh = cluster.add_key(99);
    let set = cluster.set(0);
    let check = |certificate: &SolanaCertificateV1| {
        verify_certificate(&set, None, certificate, &LcMemory::detached())
            .map_err(|error| detached_error(&error))
    };
    let extra = cluster.extra(vote, fresh);
    let signed = |votes: SyntheticVotes<'_>, extra: &[SolanaExtraSignerV1]| {
        cluster.certificate_with(5, id, votes, extra.to_vec())
    };
    let one = [extra.clone()];
    // Validator 2 signed with its new key. Validators with 80% signed with the recorded ones.
    let good = signed(SyntheticVotes::Fast(&[0, 1, 3, 4]), &one);
    assert_eq!(check(&good), Ok(()));
    // Each round names the signers it has.
    let slow = SyntheticVotes::Slow(&[0, 2, 4], &[0, 1]);
    assert_eq!(check(&signed(slow, &one)), Ok(()));
    let SolanaVotesV1::Fast(votes) = &good.votes else {
        panic!("fast votes");
    };
    let mut hidden = good.clone();
    hidden.votes = SolanaVotesV1::Fast(SolanaAggregateV1 {
        signers: vec![votes.signers[0] & 0x0f],
        ..votes.clone()
    });
    assert_eq!(
        check(&hidden),
        Err(solana(SolanaLcError::InvalidAggregateSignature))
    );
    assert_eq!(
        check(&signed(SyntheticVotes::Fast(&[0, 1, 4]), &one)),
        Err(solana(SolanaLcError::InsufficientStake {
            required_percent: 80
        })),
        "the new key adds no stake"
    );
    let signers = Err(solana(SolanaLcError::InvalidSigners));
    let mut missing = good.clone();
    missing.extra.clear();
    assert_eq!(check(&missing), signers, "a signer that is not named");
    let mut unproven = good.clone();
    unproven.extra[0].possession = cluster.possession(&cluster.voters[0].vote, &fresh);
    assert_eq!(check(&unproven), signers, "the proof of another account");
    let mut unproven = good;
    unproven.extra[0].key.pop();
    assert_eq!(check(&unproven), signers);
    let many = vec![extra; SOLANA_MAX_EXTRA_SIGNERS + 1];
    assert!(matches!(
        check(&signed(SyntheticVotes::Fast(&[0, 1, 3]), &many)),
        Err(SccpLcError::TooManyItems { .. })
    ));
}

/// A validator changed its key after Solana had fixed the signers of the next epoch, and nobody
/// finds the old transaction with the proof of its first key.
#[test]
fn a_signer_with_a_key_of_the_epoch_before_needs_no_proof() {
    let mut cluster = cluster();
    let stranger = cluster.add_key(98);
    let mut state = installed(&cluster);
    let mut next = cluster.clone();
    let vote = next.voters[2].vote;
    let first = next.voters[2].key;
    let second = next.add_key(99);
    next.voters[2].key = second;
    let time = T0 + HOUR;
    let handover = SolanaLcAdvanceV1::Handover(cluster.handover(&next, 1, 5_000, time));
    assert!(advance(&mut state, &handover, time).expect("handover"));

    let block = next.block(EPOCH + 5, (EPOCH + 4, [9; 32]), time + HOUR, &[]);
    let proof = |key: [u8; 48], voters: &[usize]| {
        let extra = SolanaExtraSignerV1 {
            vote,
            key: key.to_vec(),
            possession: Vec::new(),
        };
        let votes = SyntheticVotes::Fast(voters);
        let certificate = next.certificate_with(block.slot(), block.block_id(), votes, vec![extra]);
        block.block_proof(certificate, Vec::new()).expect("footer")
    };
    let check = |state: &SccpLcMemoryStateV1, proof: SolanaBlockProofV1| {
        let mut state = state.clone();
        advance(
            &mut state,
            &SolanaLcAdvanceV1::Finalized(proof),
            time + HOUR,
        )
    };
    // Number 4 is the extra signer.
    assert_eq!(check(&state, proof(first, &[0, 1, 3, 4])), Ok(true));
    assert_eq!(
        check(&state, proof(first, &[0, 1, 4])),
        Err(solana(SolanaLcError::InsufficientStake {
            required_percent: 80
        })),
        "such a key adds no stake either"
    );
    let signers = solana(SolanaLcError::InvalidSigners);
    for (key, why) in [
        (stranger, "a key of nobody"),
        (second, "a key of this epoch only"),
    ] {
        assert_eq!(
            check(&state, proof(key, &[0, 1, 3, 4])),
            Err(signers.clone()),
            "{why}"
        );
    }
    // A client that begins with this epoch knows no epoch before.
    let bootstrap = SolanaLcBootstrapV1 {
        set: next.set(1),
        block: proof(first, &[0, 1, 3, 4]),
    };
    assert_eq!(
        verify_bootstrap(&profile(), &params(), &bootstrap, time + HOUR),
        Err(signers)
    );
}

/// Only the set right before vouches for a key, and for nothing but its possession.
#[test]
fn an_older_set_vouches_for_no_key_and_the_one_before_for_no_stake() {
    let first = cluster();
    let mut state = installed(&first);
    let mut second = first.clone();
    second.voters[2].key = second.add_key(98);
    let mut third = second.clone();
    third.voters[2].key = third.add_key(99);
    for (from, to, epoch) in [(&first, &second, 1), (&second, &third, 2)] {
        let time = T0 + epoch * HOUR;
        let handover = from.handover(to, epoch, (epoch - 1) * EPOCH + 5_000, time);
        let handover = SolanaLcAdvanceV1::Handover(handover);
        assert_eq!(advance(&mut state, &handover, time), Ok(true));
    }

    let (slot, time) = (2 * EPOCH + 5, T0 + 3 * HOUR);
    let block = third.block(slot, (slot - 1, [9; 32]), time, &[]);
    let check = |key: [u8; 48], vote: usize, voters: &[usize]| {
        let extra = SolanaExtraSignerV1 {
            vote: third.voters[vote].vote,
            key: key.to_vec(),
            possession: Vec::new(),
        };
        let votes = SyntheticVotes::Fast(voters);
        let certificate = third.certificate_with(slot, block.block_id(), votes, vec![extra]);
        let proof = block.block_proof(certificate, Vec::new()).expect("footer");
        advance(
            &mut state.clone(),
            &SolanaLcAdvanceV1::Finalized(proof),
            time,
        )
    };
    let (enough, few) = ([0, 1, 3, 4], [0, 1, 4]);
    let [oldest, before] = [&first, &second].map(|cluster| cluster.voters[2].key);
    assert_eq!(check(before, 2, &enough), Ok(true));
    assert_eq!(
        check(oldest, 2, &enough),
        Err(solana(SolanaLcError::InvalidSigners)),
        "a key of two epochs ago"
    );
    // A stored set does not name accounts. Whose key it was makes no difference, because the
    // signer gets no stake: neither with the key of another validator nor under another account.
    let other = second.voters[3].key;
    assert_eq!(check(other, 2, &enough), Ok(true));
    assert_eq!(check(before, 0, &enough), Ok(true));
    for (key, vote) in [(other, 2), (other, 3), (before, 0)] {
        assert_eq!(
            check(key, vote, &few),
            Err(solana(SolanaLcError::InsufficientStake {
                required_percent: 80
            }))
        );
    }
}

/// The set before shows which keys the vote program accepted, which its age cannot change.
#[test]
fn the_set_before_vouches_for_a_key_although_it_is_too_old_to_sign() {
    let first = cluster();
    let mut state = installed(&first);
    let mut second = first.clone();
    second.voters[2].key = second.add_key(99);
    let time = T0 + HOUR;
    let handover = SolanaLcAdvanceV1::Handover(first.handover(&second, 1, 5_000, time));
    assert_eq!(advance(&mut state, &handover, time), Ok(true));
    let finalized = |cluster: &Cluster, slot: u64, time: u64, voters: &[usize], extra| {
        let block = cluster.block(slot, (slot - 1, [9; 32]), time, &[]);
        let votes = SyntheticVotes::Fast(voters);
        let certificate = cluster.certificate_with(slot, block.block_id(), votes, extra);
        SolanaLcAdvanceV1::Finalized(block.block_proof(certificate, Vec::new()).expect("footer"))
    };
    let head = time + params().ws_bound_ms - HOUR;
    let newer = finalized(&second, EPOCH + 5, head, &[0, 1, 3], Vec::new());
    assert_eq!(advance(&mut state, &newer, head), Ok(true));

    let later = head + 2 * HOUR;
    let alone = finalized(&first, 6_000, later, &[0, 1, 3], Vec::new());
    assert!(matches!(
        advance(&mut state.clone(), &alone, later),
        Err(SccpLcError::StaleSigningSet { set_id: 0, .. })
    ));
    let extra = SolanaExtraSignerV1 {
        vote: first.voters[2].vote,
        key: first.voters[2].key.to_vec(),
        possession: Vec::new(),
    };
    let vouched = finalized(&second, EPOCH + 6, later, &[0, 1, 3, 4], vec![extra]);
    assert_eq!(advance(&mut state, &vouched, later), Ok(true));
}

/// The set before can hold the mark of a closed account in place of a key, and a certificate can
/// name one key many times.
#[test]
fn a_mark_or_a_repeated_key_of_the_set_before_gains_nothing() {
    let cluster = cluster();
    let set = cluster.set(1);
    let mut closed = cluster.clone();
    closed.voters[2].key = UNREADABLE_KEY;
    let extra = |key: [u8; 48]| SolanaExtraSignerV1 {
        vote: cluster.voters[2].vote,
        key: key.to_vec(),
        possession: Vec::new(),
    };
    let check = |voters: &[usize], signers: &[usize], extra: Vec<SolanaExtraSignerV1>| {
        let votes = SyntheticVotes::Fast(voters);
        let mut certificate = cluster.certificate_with(EPOCH + 5, [0x1d; 32], votes, extra.clone());
        let SolanaVotesV1::Fast(votes) = &mut certificate.votes else {
            panic!("fast votes");
        };
        votes.signers = vec![0; (cluster.voters.len() + extra.len()).div_ceil(8)];
        for at in signers {
            votes.signers[at / 8] |= 1 << (at % 8);
        }
        check_certificate(&set, Some(&closed.set(0)), &certificate)
    };
    let refused = Err(solana(SolanaLcError::InvalidAggregateSignature));
    assert_eq!(
        check(&[0, 1, 3], &[0, 1, 3, 4], vec![extra(UNREADABLE_KEY)]),
        refused
    );
    let known = extra(cluster.voters[0].key);
    assert_eq!(
        check(&[0, 1], &[0, 1, 4, 5, 6], vec![known.clone(); 3]),
        Err(solana(SolanaLcError::InsufficientStake {
            required_percent: 80
        }))
    );
    assert_eq!(
        check(&[0, 1, 3], &[0, 1, 3, 4, 5], vec![known.clone(); 2]),
        refused
    );
    // As many as a certificate may name do not stop it.
    let many = vec![known; SOLANA_MAX_EXTRA_SIGNERS];
    assert_eq!(check(&[0, 1, 3], &[0, 1, 3], many), Ok(()));
}

/// A key made from the keys of others cancels them in an aggregate. One validator with 40% of the
/// stake then signs for those with 80%.
#[test]
fn a_key_made_from_the_keys_of_others_is_refused() {
    let mut cluster = cluster();
    let mut rogue = cluster.rogue(cluster.voters[2].vote, 97, &[1, 3]);
    let [before, set] = [0, 1].map(|epoch| cluster.set(epoch));
    let forged = |rogue: &SolanaExtraSignerV1| {
        let votes = SyntheticVotes::Fast(&[0, 1, 3, 4]);
        cluster.certificate_with(EPOCH + 5, [0x1d; 32], votes, vec![rogue.clone()])
    };
    let refused = Err(solana(SolanaLcError::InvalidSigners));
    let proven = forged(&rogue);
    rogue.possession.clear();
    let unproven = forged(&rogue);
    for certificate in [&proven, &unproven] {
        for previous in [None, Some(&before)] {
            assert_eq!(check_certificate(&set, previous, certificate), refused);
        }
    }
    // Nothing else is wrong with the forgery. It would pass if the set before held that key, which
    // takes a vote program that stores a key without its proof. Such a program would also let the
    // same key sign as a member of that set, so its epoch would be lost already.
    let mut corrupt = cluster.clone();
    corrupt.voters[2].key = rogue.key.as_slice().try_into().expect("a key");
    let corrupt = corrupt.set(0);
    assert_eq!(check_certificate(&set, Some(&corrupt), &unproven), Ok(()));
    let votes = SyntheticVotes::Fast(&[0, 1, 2, 3]);
    let mut member = cluster.clone();
    member.voters[2].key = rogue.key.as_slice().try_into().expect("a key");
    let member = member.certificate_with(5, [0x1d; 32], votes, Vec::new());
    assert_eq!(check_certificate(&corrupt, None, &member), Ok(()));
}

/// Anyone can register a validator with little stake, and change its key after the set was
/// recorded.
#[test]
fn many_signers_with_new_keys_do_not_stop_the_client() {
    let mut cluster = Cluster::new(&[&[1_000][..], &[1; 60]].concat());
    let set = cluster.set(0);
    let extra: Vec<_> = (1..=60)
        .map(|at| {
            let key = cluster.add_key(1_000 + at);
            let vote = cluster.voters[usize::try_from(at).expect("small")].vote;
            cluster.extra(vote, key)
        })
        .collect();
    let voters: Vec<_> = core::iter::once(0).chain(61..121).collect();
    let certificate = |votes| cluster.certificate_with(5, [0x1d; 32], votes, extra.clone());
    for certificate in [
        certificate(SyntheticVotes::Fast(&voters)),
        certificate(SyntheticVotes::Slow(&voters, &voters)),
    ] {
        assert_eq!(check_certificate(&set, None, &certificate), Ok(()));
        // 64 checks fit in a transaction.
        assert!(certificate_checks(&certificate) <= 12);
    }
}

/// If most validators moved to a format that the program cannot read, the rest must not finalize
/// a block alone.
#[test]
fn accounts_in_an_unknown_format_count_but_never_sign() {
    let mut cluster = Cluster::new(&[10, 5, 60, 25]);
    for voter in &mut cluster.voters[2..] {
        voter.key = UNREADABLE_KEY;
        voter.node = [0; 32];
    }
    let set = ranked(&cluster.accounts(), &LcMemory::detached())
        .expect("detached memory")
        .into_detached()
        .expect("detached buffer");
    assert_eq!(total_stake(&set), Some(100));
    let epoch = SolanaEpochV1 {
        validators: set,
        ..cluster.set(0)
    };
    let alone = cluster.certificate(5, [0x1d; 32], SyntheticVotes::Fast(&[0, 1]));
    assert_eq!(
        check_certificate(&epoch, None, &alone),
        Err(solana(SolanaLcError::InsufficientStake {
            required_percent: 80
        }))
    );
    let mut claimed = alone;
    let SolanaVotesV1::Fast(votes) = &mut claimed.votes else {
        panic!("fast votes");
    };
    votes.signers = vec![0x0f];
    assert_eq!(
        check_certificate(&epoch, None, &claimed),
        Err(solana(SolanaLcError::InvalidAggregateSignature))
    );
}

#[test]
fn an_event_is_proven_in_an_ancestor_of_a_certified_block() {
    let cluster = cluster();
    let state = installed(&cluster);
    let witness = cluster.witness(BRIDGE, finalized(3));
    let transaction = cluster.witness_transaction(true, &witness);
    let filler = vec![cluster.witness_transaction(false, &cluster.witness(BRIDGE, finalized(4)))];
    // The transaction is far behind the first FEC set of its batch.
    let entries: Vec<_> = core::iter::repeat_n(filler, 150)
        .chain([vec![], vec![transaction]])
        .collect();
    let event_block = cluster.block(2_000, (1_998, [9; 32]), T0 + 1_000, &[batch(&entries)]);
    let mut blocks = vec![event_block];
    for slot in 2_001..=2_000 + SOLANA_MAX_PARENT_LINKS as u64 + 1 {
        let parent = blocks.last().expect("parent");
        let parent = (parent.slot(), parent.block_id());
        blocks.push(cluster.block(slot, parent, T0 + 1_000 + slot, &[]));
    }
    let prove = |above: usize| {
        let links = blocks[1..=above].iter().rev().map(SolanaShredBlockV1::link);
        let top = &blocks[above];
        let certificate =
            cluster.certificate(top.slot(), top.block_id(), SyntheticVotes::Fast(&[0, 1, 2]));
        let block = blocks[0]
            .block_proof(certificate, links.collect())
            .expect("footer");
        blocks[0].witness_proof(block, &witness).expect("witness")
    };
    for above in [0, 1, SOLANA_MAX_PARENT_LINKS] {
        let proof = prove(above);
        assert_eq!(proof.batch.len(), 2);
        assert_eq!((proof.entry, proof.transaction), (151, 0));
        let (event, point) = verify_proof_native(
            &profile(),
            &state,
            &client(&state),
            ROUTE,
            &proof,
            T0 + HOUR,
            &LcMemory::detached(),
        )
        .expect("proof");
        assert_eq!(
            point,
            SccpLcPointV1 {
                source_height: 2_000,
                block_hash: blocks[0].block_id(),
                source_time_ms: T0 + 1_000
            }
        );
        let SccpNormalizedEventV1::Finalized {
            message_id,
            nonce,
            amount,
            locator,
            ..
        } = event
        else {
            panic!("finalized event");
        };
        assert_eq!((message_id[0], nonce, amount), (3, 7, Some(900)));
        assert_eq!(locator.index_in_block, 32);
    }
    assert!(matches!(
        event(&state, &prove(SOLANA_MAX_PARENT_LINKS + 1), T0 + HOUR),
        Err(SccpLcError::TooManyItems { .. })
    ));
    let mut proof = prove(3);
    proof.block.links.remove(1);
    assert_eq!(
        event(&state, &proof, T0 + HOUR),
        Err(solana(SolanaLcError::BrokenAncestry { index: 1 }))
    );
    proof.block.links.clear();
    assert!(matches!(
        event(&state, &proof, T0 + HOUR),
        Err(SccpLcError::TooFewItems { .. })
    ));
}

#[test]
fn entries_before_a_change_of_parent_prove_nothing() {
    let cluster = cluster();
    let state = installed(&cluster);
    let witness = cluster.witness(BRIDGE, finalized(3));
    let entries = batch(&[vec![cluster.witness_transaction(false, &witness)]]);
    let (first, second) = ((1_999, [8; 32]), (1_998, [9; 32]));
    let components = [
        parent_marker(1, first),
        entries,
        parent_marker(2, second),
        footer(T0, None),
        batch(&[vec![]]),
    ];
    let raw = shreds(2_000, 1_999, cluster.shred_version, &components);
    // Validators sign the id that names the second parent.
    let block = SolanaShredBlockV1::new(raw).expect("block");
    assert_eq!((block.parent(), block.replaced_parent()), (second, true));
    let proof = block
        .witness_proof(cluster.block_proof(&block), &witness)
        .expect("the discarded transaction is in the block");
    assert_eq!(
        event(&state, &proof, T0),
        Err(solana(SolanaLcError::InvalidMarker))
    );
    // Such a block moves no light client either. Its time could be older than its transactions.
    let mut state = state;
    let advanced = SolanaLcAdvanceV1::Finalized(proof.block);
    assert_eq!(
        advance(&mut state, &advanced, T0),
        Err(solana(SolanaLcError::InvalidMarker))
    );
}

#[test]
fn every_part_of_a_witness_proof_is_bound() {
    let cluster = cluster();
    let state = installed(&cluster);
    let witness = cluster.witness(BRIDGE, finalized(3));
    let good = cluster.event_proof(2_000, T0, &witness);
    assert!(event(&state, &good, T0).is_ok());
    let changed = |change: &dyn Fn(&mut SolanaSourceProofV1)| {
        let mut proof = good.clone();
        change(&mut proof);
        event(&state, &proof, T0).expect_err("a changed proof")
    };
    let changes: &[fn(&mut SolanaSourceProofV1)] = &[
        |proof| proof.event[1] ^= 1,
        |proof| proof.bridge[0] ^= 1,
        |proof| proof.program[0] ^= 1,
        |proof| proof.authority[0] ^= 1,
        |proof| proof.bump ^= 1,
        |proof| proof.nonce_preimage[0] ^= 1,
    ];
    for change in changes {
        assert_eq!(changed(&change), solana(SolanaLcError::WitnessMismatch));
    }
    let changes: &[fn(&mut SolanaSourceProofV1)] = &[
        |proof| proof.transaction = 1,
        |proof| proof.entry = 1,
        |proof| proof.batch.clear(),
    ];
    for change in changes {
        assert_eq!(changed(&change), solana(SolanaLcError::InvalidTransaction));
    }
    let changes: &[fn(&mut SolanaSourceProofV1)] = &[
        |proof| proof.batch[0].shreds[40] ^= 1,
        |proof| proof.batch[0].coding[0] ^= 1,
        |proof| proof.batch[0].path[0] ^= 1,
        |proof| proof.batch[0].shreds.truncate(31 * 1_019),
        |proof| proof.batch[0].shreds.push(0),
        |proof| proof.batch[0].shreds.clear(),
        // The set after the end of the component.
        |proof| proof.batch.push(proof.batch[0].clone()),
        |proof| proof.before = proof.block.header.clone(),
        |proof| proof.before.signed[21] ^= 0x40,
        |proof| proof.block.header.signed[30] ^= 1,
        |proof| proof.block.header.path[0] ^= 1,
        |proof| proof.block.header.proof.truncate(100),
        |proof| proof.block.footer.before = proof.before.clone(),
        |proof| proof.block.footer.first.signed[60] ^= 1,
    ];
    for change in changes {
        assert_eq!(changed(&change), solana(SolanaLcError::InvalidShred));
    }
    assert_eq!(
        changed(&|proof| proof.block.header = proof.before.clone()),
        solana(SolanaLcError::InvalidMarker)
    );
}

#[test]
fn a_transaction_with_a_recent_blockhash_is_no_witness() {
    let cluster = cluster();
    let witness = cluster.witness(BRIDGE, finalized(3));
    // The same transaction, but its blockhash is a plain one. It needs no nonce account.
    let mut transaction = cluster.witness_transaction(false, &witness);
    let at = transaction.len() - 11 - 32;
    transaction[at..at + 32].copy_from_slice(&witness.nonce_preimage);
    let block = cluster.block(2_000, (1_999, [9; 32]), T0, &[batch(&[vec![transaction]])]);
    assert_eq!(
        block.witness_proof(cluster.block_proof(&block), &witness),
        Err(SolanaSourceError::MissingWitness)
    );
}

#[test]
fn events_have_one_encoding_of_their_kind() {
    let emitter = SccpSourceEmitterV1::Solana {
        program: [1; 32],
        bridge: BRIDGE,
    };
    let locator = SccpSourceLocatorV1 {
        source_height: 1,
        block_hash: [2; 32],
        index_in_block: 32,
    };
    let read = |event: &[u8]| read_event(ROUTE, emitter, event, locator);
    let words = |values: &[u64]| -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    };
    let expired = [&[2][..], &words(&[9, 1]), &[7; 32]].concat();
    assert_eq!(
        read(&expired),
        Some(SccpNormalizedEventV1::Void {
            emitter,
            kind: SccpVoidKindV1::Expired,
            first_nonce: 9,
            count: 1,
            message_id_or_zero: [7; 32],
            locator
        })
    );
    for count in [1, 256] {
        assert!(read(&[&[3][..], &words(&[9, count]), &[0; 32]].concat()).is_some());
    }
    let rotation = [
        &[4][..],
        &words(&[80]),
        &[5; 32],
        &words(&[3]),
        &[6; 32],
        &words(&[81, 500, 400]),
    ]
    .concat();
    assert_eq!(
        read(&rotation),
        Some(SccpNormalizedEventV1::Rotation {
            emitter,
            generation: 3,
            committee_root: [6; 32],
            until_ms: 500,
            start_height: 81,
            checkpoint_id: [5; 32],
            source_time_ms: 400,
            locator
        })
    );
    for (event, why) in [
        (vec![], "nothing"),
        (vec![9], "an unknown kind"),
        (
            [&[2][..], &words(&[9, 2]), &[7; 32]].concat(),
            "two expired nonces",
        ),
        ([&[2][..], &words(&[9, 1]), &[0; 32]].concat(), "no message"),
        (
            [&[3][..], &words(&[9, 0]), &[0; 32]].concat(),
            "an empty range",
        ),
        (
            [&[3][..], &words(&[9, 257]), &[0; 32]].concat(),
            "a long range",
        ),
        ([&[3][..], &words(&[9, 1]), &[7; 32]].concat(), "a message"),
        (
            [
                &[4][..],
                &words(&[80]),
                &[5; 32],
                &words(&[3]),
                &[6; 32],
                &words(&[82, 500, 400]),
            ]
            .concat(),
            "a gap after the checkpoint",
        ),
        ([&expired[..], &[0]].concat(), "a trailing byte"),
        (rotation[..rotation.len() - 1].to_vec(), "a missing byte"),
    ] {
        assert_eq!(read(&event), None, "{why}");
    }
}

#[test]
fn a_transfer_event_carries_its_own_routes_payload() {
    let cluster = cluster();
    let state = installed(&cluster);
    let payload = |source: SccpNetworkV1, sender: Vec<u8>| {
        SccpTransferPayloadV1::inbound(source, 6, 1, 1_500, sender, taira_account(3))
            .and_then(|payload| payload.encode())
            .expect("payload")
    };
    let bytes = payload(ROUTE, vec![0x5e; 32]);
    let transfer = [&[1][..], &[0x3d; 32], &bytes].concat();
    let proof = cluster.event_proof(2_000, T0, &cluster.witness(BRIDGE, transfer.clone()));
    let SccpNormalizedEventV1::TransferToTaira {
        message_id,
        sender,
        nonce,
        payload_hash: hash,
        ..
    } = event(&state, &proof, T0).expect("transfer")
    else {
        panic!("transfer event");
    };
    assert_eq!((message_id, nonce), ([0x3d; 32], 6));
    assert_eq!(sender.bytes, [0x5e; 32]);
    assert_eq!(hash, payload_hash(&bytes));
    let bytes = payload(SccpNetworkV1::BscMainnet, vec![0x5e; 20]);
    for event_bytes in [
        [&[1][..], &[0x3d; 32], &bytes].concat(),
        transfer[..transfer.len() - 1].to_vec(),
        transfer[..20].to_vec(),
    ] {
        let proof = cluster.event_proof(2_000, T0, &cluster.witness(BRIDGE, event_bytes));
        assert_eq!(
            event(&state, &proof, T0),
            Err(solana(SolanaLcError::MalformedEvent))
        );
    }
}

#[test]
fn a_finalized_block_moves_the_head_forward_only() {
    let cluster = cluster();
    let mut state = installed(&cluster);
    let finalized = |slot: u64, parent: u8, time: u64| {
        let block = cluster.block(slot, (slot - 1, [parent; 32]), time, &[]);
        SolanaLcAdvanceV1::Finalized(cluster.block_proof(&block))
    };
    let next = finalized(3_000, 9, T0 + HOUR);
    assert!(advance(&mut state, &next, T0 + HOUR).expect("advance"));
    assert_eq!(client(&state).head.latest_finalized.source_height, 3_000);
    assert_eq!(client(&state).head.latest_set_id, 0);
    assert!(!advance(&mut state, &next, T0 + HOUR).expect("the same block"));
    assert!(!advance(&mut state, &finalized(2_000, 9, T0 + 1), T0 + HOUR).expect("an older block"));
    for (slot, parent, time) in [
        (3_000, 8, T0 + HOUR),
        (3_001, 9, T0 + HOUR - 1),
        (2_999, 9, T0 + HOUR + 1),
    ] {
        assert_eq!(
            advance(&mut state, &finalized(slot, parent, time), T0 + HOUR),
            Err(SccpLcError::ConflictsWithStoredData(
                SccpLcConflictV1::Checkpoint {
                    source_height: slot
                }
            ))
        );
    }
    assert_eq!(
        advance(
            &mut state,
            &finalized(EPOCH, 9, T0 + 2 * HOUR),
            T0 + 2 * HOUR
        ),
        Err(SccpLcError::UnknownSigningSet { set_id: 1 })
    );
    // The set was last seen in use at the head.
    let stale = T0 + HOUR + 72 * HOUR;
    let late = finalized(4_000, 9, stale - 1);
    assert_eq!(
        advance(&mut state, &late, stale),
        Err(SccpLcError::StaleSigningSet {
            set_id: 0,
            stale_from_ms: stale
        })
    );
    assert!(advance(&mut state, &late, stale - 1).expect("the last moment"));
}

#[test]
fn a_block_after_the_supported_time_is_refused() {
    let cluster = cluster();
    let state = installed(&cluster);
    let proof = cluster.event_proof(2_000, T0 + 1, &cluster.witness(BRIDGE, finalized(3)));
    let verify = |until| {
        verify_proof(
            &synthetic_profile(until),
            &state,
            &client(&state),
            ROUTE,
            &proof,
            T0 + 1,
        )
    };
    assert!(verify(T0 + 1).is_ok());
    assert_eq!(
        verify(T0),
        Err(solana(SolanaLcError::UnsupportedFork { time_ms: T0 + 1 }))
    );
}

#[test]
fn a_validator_set_follows_the_newest_one() {
    let cluster = cluster();
    let mut state = installed(&cluster);
    let mut next = Cluster::new(&[10, 20, 30, 40, 50]);
    next.program = cluster.program;
    let time = T0 + HOUR;
    let handover = cluster.handover(&next, 1, 5_000, time);
    let advance_with = |state: &mut SccpLcMemoryStateV1, handover: &SolanaSetHandoverV1| {
        advance(state, &SolanaLcAdvanceV1::Handover(handover.clone()), time)
    };
    // Accounts that differ from the recorded ones.
    let changes: &[fn(&mut Vec<u8>)] = &[
        |accounts| accounts[119] ^= 1,
        |accounts| accounts.truncate(4 * SOLANA_ACCOUNT_BYTES),
        |accounts| accounts.push(0),
        |accounts| accounts.clear(),
    ];
    for change in changes {
        let mut wrong = handover.clone();
        change(&mut wrong.accounts);
        assert_eq!(
            advance_with(&mut state, &wrong),
            Err(solana(SolanaLcError::InvalidSet))
        );
    }
    let skipped = cluster.handover(&next, 2, 5_000, time);
    assert_eq!(
        advance_with(&mut state, &skipped),
        Err(solana(SolanaLcError::NotNextSet { epoch: 2 }))
    );
    // Another program, or a bridge of this one, cannot name validators.
    let mut foreign = cluster.clone();
    foreign.program = [0x92; 32];
    let malformed = Err(solana(SolanaLcError::MalformedEvent));
    assert_eq!(
        advance_with(&mut state, &foreign.handover(&next, 1, 5_000, time)),
        malformed
    );
    let mut bridge = handover.clone();
    bridge.proof = cluster.event_proof(
        5_000,
        time,
        &cluster.witness(BRIDGE, Cluster::set_event(&next, 1)),
    );
    assert_eq!(advance_with(&mut state, &bridge), malformed);

    assert!(advance_with(&mut state, &handover).expect("handover"));
    assert_eq!(client(&state).head.latest_set_id, 1);
    assert_eq!(client(&state).head.latest_finalized.source_height, 5_000);
    assert!(!advance_with(&mut state, &handover).expect("the same handover"));
    let other = cluster.handover(&Cluster::new(&[10, 20, 30, 40, 51]), 1, 5_000, time);
    assert_eq!(
        advance_with(&mut state, &other),
        Err(SccpLcError::ConflictsWithStoredData(
            SccpLcConflictV1::ConsensusSet { set_id: 1 }
        ))
    );
    // The new validators certify blocks of their epoch, the old ones do not.
    let block = next.block(EPOCH + 5, (EPOCH + 4, [9; 32]), time + HOUR, &[]);
    let by_old = cluster.block(EPOCH + 5, (EPOCH + 4, [9; 32]), time + HOUR, &[]);
    assert!(
        advance(
            &mut state,
            &SolanaLcAdvanceV1::Finalized(cluster.block_proof(&by_old)),
            time + HOUR
        )
        .is_err()
    );
    assert!(
        advance(
            &mut state,
            &SolanaLcAdvanceV1::Finalized(next.block_proof(&block)),
            time + HOUR
        )
        .expect("block of the next epoch")
    );
    // Blocks of the old epoch stay provable until its set ages.
    let late = cluster.event_proof(6_000, time + 1, &cluster.witness(BRIDGE, finalized(3)));
    assert!(event(&state, &late, time + 72 * HOUR - 1).is_ok());
    assert_eq!(
        event(&state, &late, time + 72 * HOUR),
        Err(SccpLcError::StaleSigningSet {
            set_id: 0,
            stale_from_ms: time + 72 * HOUR
        })
    );
}

#[test]
fn accounts_that_solana_does_not_rank_do_not_count() {
    let mut cluster = Cluster::new(&[1, 2, 3, 4, 5, 6, 7]);
    let voters = &mut cluster.voters;
    voters[1].key = [0; 48];
    voters[1].node = [0; 32];
    voters[3].node = voters[2].node;
    voters[5].key = voters[4].key;
    let ranked = |cluster: &Cluster| {
        ranked(&cluster.accounts(), &LcMemory::detached())
            .expect("detached memory")
            .into_detached()
            .expect("detached buffer")
    };
    let record = |at: usize| {
        let voter = &cluster.voters[at];
        [&voter.key[..], &voter.stake.to_be_bytes()].concat()
    };
    assert_eq!(ranked(&cluster), [record(0), record(6)].concat());
    assert_eq!(total_stake(&ranked(&cluster)), Some(8));
    assert_eq!(
        rank_voters(&voters_of(&cluster.accounts()))
            .iter()
            .map(|voter| voter.stake)
            .collect::<Vec<_>>(),
        [7, 1],
        "the prover ranks the same voters"
    );
    // An account without a key shares its zeros with nobody.
    let mut keyless = Cluster::new(&[1, 2, 3]);
    for at in [0, 1] {
        keyless.voters[at].key = [0; 48];
        keyless.voters[at].node = [0; 32];
    }
    assert_eq!(total_stake(&ranked(&keyless)), Some(3));
}

#[test]
fn stakes_are_bounded() {
    let record = |stake: u64| [&[1; 48][..], &stake.to_be_bytes()].concat();
    assert_eq!(total_stake(&record(7)), Some(7));
    assert_eq!(total_stake(&[record(u64::MAX), record(1)].concat()), None);
    assert_eq!(total_stake(&[record(1), record(0)].concat()), None);
    assert_eq!(
        total_stake(&record(1).repeat(SOLANA_MAX_VALIDATORS)),
        Some(2_000)
    );
    assert_eq!(
        total_stake(&record(1).repeat(SOLANA_MAX_VALIDATORS + 1)),
        None
    );
}

#[test]
fn two_finalized_blocks_of_one_slot_freeze_the_client() {
    let cluster = cluster();
    let state = installed(&cluster);
    let evidence = |slot: u64, id: u8, votes: SyntheticVotes<'_>| {
        let record = SolanaLcEvidenceV1 {
            certificate: cluster.certificate(slot, [id; 32], votes),
        };
        let frame = SccpLcEvidenceV1::SolanaTestnet(record.clone())
            .to_frame()
            .expect("frame");
        (record, frame)
    };
    let report = |a: &(SolanaLcEvidenceV1, Vec<u8>), b: &(SolanaLcEvidenceV1, Vec<u8>)| {
        verify_equivocation(
            &profile(),
            &state,
            &client(&state),
            (&a.0, &a.1),
            (&b.0, &b.1),
            T0,
        )
    };
    let all = [0, 1, 2, 3];
    let first = evidence(50, 1, SyntheticVotes::Fast(&all));
    let second = evidence(50, 2, SyntheticVotes::Slow(&all, &[0, 2]));
    let reason = report(&first, &second).expect("equivocation");
    assert_eq!(report(&second, &first), Ok(reason), "in either order");
    let none = Err(SccpLcError::EvidenceNotConflicting);
    assert_eq!(report(&first, &first), none);
    let same_block = evidence(50, 1, SyntheticVotes::Slow(&all, &all));
    assert_eq!(report(&first, &same_block), none);
    assert_eq!(
        report(&first, &evidence(51, 2, SyntheticVotes::Fast(&all))),
        none
    );
    assert_eq!(
        report(&first, &evidence(50, 2, SyntheticVotes::Fast(&[0]))),
        Err(solana(SolanaLcError::InsufficientStake {
            required_percent: 80
        }))
    );
}

#[test]
fn work_grows_with_signers_and_shreds() {
    let cluster = cluster();
    let proof = cluster.event_proof(2_000, T0, &cluster.witness(BRIDGE, finalized(3)));
    let work = proof_work(&proof);
    assert_eq!((work.proofs, work.native_headers), (1, 1));
    assert_eq!(work.native_header_bytes, (32 + 4) * 1_019);
    assert_eq!(work.bls_vote_attestations, 1);
    let next = SolanaLcAdvanceV1::Handover(cluster.handover(&cluster, 1, 5_000, T0));
    assert_eq!(advance_work(&next).proofs, 0);
    assert_eq!(advance_work(&next).native_header_bytes, 36 * 1_019);
    let finalized = SolanaLcAdvanceV1::Finalized(proof.block.clone());
    assert_eq!(advance_work(&finalized).native_header_bytes, 3 * 1_019);
    let mut votes = cluster.votes(&[0], &[], b"");
    votes.signers = vec![0; 250];
    let certificate = SolanaCertificateV1 {
        slot: 1,
        block_id: [0; 32],
        votes: SolanaVotesV1::Slow(SolanaSlowVotesV1 {
            notarize: votes.clone(),
            finalize: votes,
        }),
        extra: vec![cluster.extra([1; 32], cluster.voters[0].key); 17],
    };
    assert_eq!(
        evidence_work(&SolanaLcEvidenceV1 { certificate }).bls_vote_attestations,
        2 * 16 + 3
    );
}

#[test]
fn an_aged_client_supersedes_its_newest_set_at_the_head() {
    let cluster = cluster();
    let state = installed(&cluster);
    let supersession = aged_supersession(&state, &client(&state)).expect("current set");
    assert_eq!(supersession.set_id, 0);
    assert_eq!(supersession.superseded_at_source_ms, T0);
    let mut missing = client(&state);
    missing.head.latest_set_id = 5;
    assert!(aged_supersession(&state, &missing).is_none());
}

#[test]
fn frames_round_trip_and_keep_their_keeper_shape() {
    let cluster = cluster();
    let slow = {
        let block = cluster.block(2_000, (1_999, [9; 32]), T0, &[]);
        let extra = [cluster.extra([1; 32], cluster.voters[0].key)];
        let votes = cluster.votes(&[0, 1, 4], &extra, b"votes");
        let certificate = SolanaCertificateV1 {
            slot: 2_000,
            block_id: block.block_id(),
            votes: SolanaVotesV1::Slow(SolanaSlowVotesV1 {
                notarize: votes.clone(),
                finalize: votes,
            }),
            extra: extra.to_vec(),
        };
        block
            .block_proof(certificate, vec![block.link(); 2])
            .expect("footer")
    };
    for advance in [
        SolanaLcAdvanceV1::Finalized(slow),
        SolanaLcAdvanceV1::Handover(cluster.handover(&cluster, 1, 5_000, T0)),
    ] {
        let frame = SccpLcAdvanceV1::SolanaTestnet(advance);
        let bytes = frame.to_frame().expect("frame");
        assert_eq!(SccpLcAdvanceV1::from_frame(&bytes), Ok(frame));
        assert_eq!(
            crate::light_client::proof::keeper_advance_network(&bytes),
            Some(ROUTE)
        );
    }
    let slot = 524_256 + 7;
    let (bootstrap, params) = cluster.bootstrap(slot, T0);
    assert_eq!(params.network, ROUTE);
    let SccpLcBootstrapDataV1::SolanaTestnet(value) =
        SccpLcBootstrapDataV1::from_frame(&bootstrap.bytes).expect("bootstrap frame")
    else {
        panic!("Solana bootstrap");
    };
    assert_eq!(value.set, cluster.set(14));
    assert_eq!(value.block.certificate.slot, slot);
    assert_eq!(bootstrap_work(&value).native_headers, 1);
}
