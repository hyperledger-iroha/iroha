//! Solana evidence builders over the synthetic cluster (`specs/sccp_solana.md` §5.6).
//!
//! The light client is bootstrapped in epoch 1130 of the compiled testnet schedule. Every built
//! proof is verified by the production verifier through [`LightClientReplayV1`].

use std::{cell::Cell, collections::BTreeMap};

use iroha_data_model::sccp::light_client::SccpLightClientParamsV1;
use iroha_sccp::{
    light_client::{
        self as lc,
        profile::{SOLANA_TESTNET, SccpChainProfilesV1},
        proof::SccpNormalizedEventV1,
    },
    solana_source::SolanaWitnessV1,
    test_support::solana::{
        SyntheticSolanaClusterV1 as Cluster, SyntheticVotes, batch, footer, nonce_transaction,
        parent_marker, shreds,
    },
};

use super::*;
use crate::builders::{FRESHNESS_MARGIN_MS, LightClientReplayV1};

const ROUTE: SccpNetworkV1 = SccpNetworkV1::SolanaTestnet;
const EPOCH: u64 = 1_130;
const HOUR: u64 = 3_600_000;
const T0: u64 = 1_798_700_000_000;
const ALL: SyntheticVotes<'static> = SyntheticVotes::Fast(&[0, 1, 2, 3]);
const BUDGET: AdvanceBudgetV1 = AdvanceBudgetV1 {
    max_items: 32,
    max_bytes: 524_288,
    partial: true,
};

/// Slot `offset` of the first epoch.
fn at(offset: u64) -> u64 {
    SOLANA_TESTNET.first_slot(EPOCH).expect("regular epoch") + offset
}

fn cluster() -> Cluster {
    Cluster::new(&[40, 30, 20, 10])
}

/// The last blockhash before the block of `slot`.
fn blockhash(slot: u64) -> [u8; 32] {
    let mut out = [0xbb; 32];
    out[..8].copy_from_slice(&slot.to_be_bytes());
    out
}

/// The slot whose [`blockhash`] this is.
fn slot_of(blockhash: &[u8; 32]) -> u64 {
    u64::from_be_bytes(*blockhash.first_chunk().expect("eight bytes"))
}

fn record(witness: &SolanaWitnessV1) -> [u8; 32] {
    event_address(&witness.program, &witness.bridge, &witness.event).expect("event address")
}

fn locator(witness: &SolanaWitnessV1) -> [u8; 32] {
    witness.locator().expect("locator address")
}

/// A Solana cluster as its nodes serve it.
struct Fake {
    cluster: Cluster,
    blocks: BTreeMap<u64, SolanaShredBlockV1>,
    accounts: BTreeMap<[u8; 32], SolanaAccount>,
    finalized: u64,
    notes: Vec<Vec<SolanaVoterKeysV1>>,
    /// Proofs of possession in the transactions of vote accounts.
    proofs: BTreeMap<([u8; 32], [u8; 48]), Vec<u8>>,
    /// How often such a proof was looked for.
    searches: Cell<usize>,
    /// The slot of a block that nobody serves.
    missing: Option<u64>,
}

impl Fake {
    fn new(cluster: Cluster) -> Self {
        let mut fake = Self {
            cluster,
            blocks: BTreeMap::new(),
            accounts: BTreeMap::new(),
            finalized: at(0),
            notes: Vec::new(),
            proofs: BTreeMap::new(),
            searches: Cell::new(0),
            missing: None,
        };
        fake.add(at(0), &[], None);
        fake
    }

    /// Add the block of `slot` on top of the newest one. Its footer certifies the block of slot
    /// `certified`.
    fn add(&mut self, slot: u64, batches: &[Vec<u8>], certified: Option<u64>) {
        let certificate = certified.map(|slot| {
            self.cluster
                .ranked_certificate(slot, self.blocks[&slot].block_id(), ALL)
        });
        self.add_with(slot, batches, certificate.as_ref());
    }

    fn add_with(
        &mut self,
        slot: u64,
        batches: &[Vec<u8>],
        certificate: Option<&SolanaRankedCertificateV1>,
    ) {
        let parent = self
            .blocks
            .last_key_value()
            .map_or((slot - 1, [9; 32]), |(slot, block)| {
                (*slot, block.block_id())
            });
        let time = T0 + (slot - at(0)) * 400;
        let block = self
            .cluster
            .block_carrying(slot, parent, time, batches, certificate);
        self.blocks.insert(slot, block);
        self.finalized = slot;
    }

    /// Add blocks up to `slot`, each of which certifies the one before.
    fn grow(&mut self, slot: u64) {
        while self.finalized < slot {
            self.add(self.finalized + 1, &[], Some(self.finalized));
        }
    }

    /// Add a few blocks up to `slot`. A block names its parent by an offset of 16 bits.
    fn skip(&mut self, slot: u64) {
        while self.finalized < slot {
            let parent = self.finalized;
            self.add(slot.min(parent + 0xffff), &[], Some(parent));
        }
    }

    /// Record `event` and create its witness account in `slot`.
    fn witness(&mut self, slot: u64, bridge: [u8; 32], event: Vec<u8>) -> SolanaWitnessV1 {
        let mut witness = self.cluster.witness(bridge, event);
        witness.nonce_preimage = blockhash(slot);
        let data = [&[1; 8][..], &bridge, &witness.event].concat();
        let owner = witness.program;
        self.accounts
            .insert(record(&witness), SolanaAccount { owner, data });
        self.note(&witness, slot, 0, 0);
        witness
    }

    /// Write the locator of `witness`.
    fn note(&mut self, witness: &SolanaWitnessV1, nonce_slot: u64, spent: u64, origin: u64) {
        let data = [
            &b"SCCPloc1"[..],
            &record(witness),
            &witness.authority,
            &nonce_slot.to_be_bytes(),
            &spent.to_be_bytes(),
            &origin.to_be_bytes(),
        ]
        .concat();
        let owner = witness.program;
        self.accounts
            .insert(locator(witness), SolanaAccount { owner, data });
    }

    /// Spend the nonce of `witness` in a new block of `slot`, without a note.
    fn spend_silently(&mut self, slot: u64, witness: &mut SolanaWitnessV1) {
        let account = witness.account().expect("address");
        let transaction = nonce_transaction(false, &account, &witness.nonce());
        self.add(slot, &[batch(&[vec![transaction]])], Some(self.finalized));
        witness.nonce_preimage = blockhash(slot);
    }

    /// Spend the nonce of `witness` in a new block of `slot`.
    fn spend(&mut self, slot: u64, witness: &mut SolanaWitnessV1) {
        let origin = slot_of(&witness.nonce_preimage);
        self.spend_silently(slot, witness);
        self.note(witness, slot, slot, origin);
    }

    /// The owner of this cluster's witnesses records `next` for the epoch after the first one.
    fn recording(&mut self, next: &Cluster) {
        self.recording_of(EPOCH + 1, next);
    }

    /// The owner of this cluster's witnesses records `next` for `epoch`.
    fn recording_of(&mut self, epoch: u64, next: &Cluster) {
        let SolanaWitnessV1 {
            program, authority, ..
        } = self.cluster.witness([0; 32], Vec::new());
        let count = u32::try_from(next.voters.len()).expect("few voters");
        let data = [
            &b"SCCPset1"[..],
            &authority,
            &epoch.to_be_bytes(),
            &[0; 32],
            &count.to_be_bytes(),
            &[0; 8 + 32],
            &[1],
            &next.accounts(),
        ]
        .concat();
        // An author has one account for odd and one for even epochs.
        let holder = if (epoch ^ EPOCH) & 1 == 1 {
            HOLDER
        } else {
            [0x5f; 32]
        };
        let named = [&b"SCCPepo1"[..], &holder].concat();
        let address = epoch_address(&program, epoch).expect("epoch account");
        for (address, data) in [(holder, data), (address, named)] {
            let owner = program;
            self.accounts.insert(address, SolanaAccount { owner, data });
        }
    }

    /// A light client installed at the first block.
    fn light_client(&self) -> LightClientReplayV1 {
        let (bootstrap, params) = self.cluster.bootstrap(at(0), T0);
        self.replay(&bootstrap, &params, T0)
    }

    fn replay(
        &self,
        bootstrap: &SccpLcBootstrapV1,
        params: &SccpLightClientParamsV1,
        now: u64,
    ) -> LightClientReplayV1 {
        let profiles = SccpChainProfilesV1::latest();
        let initial = lc::verify_bootstrap_with_profiles(profiles, ROUTE, params, bootstrap, now)
            .expect("bootstrap");
        LightClientReplayV1::installed(profiles, ROUTE, &initial)
    }
}

impl SolanaSource for Fake {
    fn finalized_slot(&self) -> Result<u64, BuildError> {
        Ok(self.finalized)
    }

    fn block_slots(&self, first: u64, last: u64) -> Result<Vec<u64>, BuildError> {
        Ok(self
            .blocks
            .range(first..=last)
            .map(|(slot, _)| *slot)
            .collect())
    }

    fn block(&self, slot: u64) -> Result<SolanaShredBlockV1, BuildError> {
        self.blocks
            .get(&slot)
            .filter(|_| self.missing != Some(slot))
            .cloned()
            .ok_or_else(|| BuildError::NotServed(format!("block {slot}")))
    }

    fn previous_blockhash(&self, slot: u64) -> Result<[u8; 32], BuildError> {
        Ok(blockhash(slot))
    }

    fn accounts(
        &self,
        addresses: &[[u8; 32]],
        length: usize,
    ) -> Result<Vec<Option<SolanaAccount>>, BuildError> {
        Ok(addresses
            .iter()
            .map(|address| {
                let mut account = self.accounts.get(address)?.clone();
                account.data.truncate(length);
                Some(account)
            })
            .collect())
    }

    fn program_accounts(
        &self,
        program: &[u8; 32],
        length: usize,
        head: &[u8],
    ) -> Result<Vec<([u8; 32], Vec<u8>)>, BuildError> {
        Ok(self
            .accounts
            .iter()
            .filter(|(_, account)| {
                account.owner == *program
                    && account.data.len() == length
                    && account.data.starts_with(head)
            })
            .map(|(address, account)| (*address, account.data.clone()))
            .collect())
    }

    fn possession(&self, vote: &[u8; 32], key: &[u8; 48]) -> Result<Option<Vec<u8>>, BuildError> {
        self.searches.set(self.searches.get() + 1);
        Ok(self.proofs.get(&(*vote, *key)).cloned())
    }

    fn noted_keys(&self, epoch: u64) -> &[Vec<SolanaVoterKeysV1>] {
        if epoch == EPOCH + 1 { &self.notes } else { &[] }
    }
}

const BRIDGE: [u8; 32] = [0x6b; 32];
/// The set account of the relayer that recorded the next validators.
const HOLDER: [u8; 32] = [0x5e; 32];

/// The event of a mint with this message id.
fn finalized(message: u8) -> Vec<u8> {
    [
        &[5, message][..],
        &[0; 31],
        &7_u64.to_be_bytes(),
        &900_u64.to_be_bytes(),
    ]
    .concat()
}

fn evidence(
    fake: &Fake,
    witness: &SolanaWitnessV1,
    light_client: &LightClientReplayV1,
    now: u64,
) -> Result<SourceEvidenceV1, BuildError> {
    build_evidence(fake, &SOLANA_TESTNET, &locator(witness), light_client, now)
}

/// The slot in which the verified evidence saw its event.
fn proven_slot(light_client: &LightClientReplayV1, evidence: &SourceEvidenceV1, now: u64) -> u64 {
    assert!(evidence.backfills.is_empty());
    let verified = light_client
        .verify_evidence(evidence, now)
        .expect("verified evidence");
    assert!(matches!(
        verified.event,
        SccpNormalizedEventV1::Finalized { .. }
    ));
    verified.event.locator().source_height
}

fn advance(
    fake: &Fake,
    light_client: &LightClientReplayV1,
) -> Result<SccpLcAdvanceBytesV1, BuildError> {
    build_advance(fake, &SOLANA_TESTNET, light_client, BUDGET, None)
}

fn frame(advance: &SccpLcAdvanceBytesV1) -> SolanaLcAdvanceV1 {
    match SccpLcAdvanceV1::from_frame(advance.as_bytes()).expect("advance frame") {
        SccpLcAdvanceV1::SolanaTestnet(advance) => advance,
        other => panic!("not a Solana advance: {other:?}"),
    }
}

fn reason(result: Result<impl core::fmt::Debug, BuildError>) -> String {
    result.expect_err("a failure").to_string()
}

#[test]
fn an_event_is_proven_by_the_newest_spend_of_its_witness() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let mut witness = fake.witness(at(1), BRIDGE, finalized(1));
    fake.grow(at(3));
    fake.spend(at(4), &mut witness);
    fake.grow(at(8));
    let now = T0 + HOUR;
    let first = evidence(&fake, &witness, &light_client, now).expect("evidence");
    assert_eq!(proven_slot(&light_client, &first, now), at(4));

    fake.spend(at(9), &mut witness);
    fake.grow(at(12));
    assert_eq!(
        located_event(&fake, &locator(&witness)).expect("event"),
        RecordedEvent {
            program: witness.program,
            bridge: BRIDGE,
            event: finalized(1),
        }
    );
    let second = evidence(&fake, &witness, &light_client, now).expect("evidence");
    assert_eq!(proven_slot(&light_client, &second, now), at(9));

    // The owner spent the nonce without a note. The next note then names a wrong origin, and the
    // one after that is right again.
    fake.spend_silently(at(13), &mut witness);
    fake.grow(at(15));
    let noted = evidence(&fake, &witness, &light_client, now).expect("the last noted spend");
    assert_eq!(proven_slot(&light_client, &noted, now), at(9));
    fake.spend_silently(at(16), &mut witness);
    fake.note(&witness, at(16), at(16), at(9));
    fake.grow(at(18));
    let failure = reason(evidence(&fake, &witness, &light_client, now));
    assert!(failure.contains("needs a new finalized"), "{failure}");
    fake.spend(at(19), &mut witness);
    fake.grow(at(22));
    let cured = evidence(&fake, &witness, &light_client, now).expect("evidence");
    assert_eq!(proven_slot(&light_client, &cured, now), at(19));
}

#[test]
fn a_locator_counts_only_for_its_own_witness() {
    let mut fake = Fake::new(cluster());
    let mut witness = fake.witness(at(1), BRIDGE, finalized(1));
    fake.spend(at(2), &mut witness);
    let address = locator(&witness);
    let refused = |fake: &Fake, address: &[u8; 32]| {
        let failure = reason(located_event(fake, address));
        assert!(failure.contains("is no locator"), "{failure}");
    };
    // Another address, the event itself and the witness account.
    for other in [
        [7; 32],
        record(&witness),
        witness.account().expect("address"),
    ] {
        refused(&fake, &other);
    }
    // The program holds the content of one locator at the address of another.
    let copy = fake.accounts[&address].clone();
    fake.accounts.insert([8; 32], copy.clone());
    refused(&fake, &[8; 32]);
    // Another program cannot speak for this one, and an owner cannot be exchanged.
    let damages: [fn(&mut SolanaAccount); 5] = [
        |account| account.owner = [9; 32],
        |account| account.data[40] ^= 1,
        |account| account.data[8] ^= 1,
        |account| account.data[0] ^= 1,
        |account| account.data.truncate(95),
    ];
    for damage in damages {
        let mut account = copy.clone();
        damage(&mut account);
        fake.accounts.insert(address, account);
        refused(&fake, &address);
    }
    fake.accounts.insert(address, copy);
    located_event(&fake, &address).expect("event");
    // The event account must hold what its address commits to.
    fake.accounts
        .get_mut(&record(&witness))
        .expect("record")
        .data[41] ^= 1;
    refused(&fake, &address);
}

#[test]
fn a_certificate_of_a_descendant_proves_a_block() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let mut witness = fake.witness(at(1), BRIDGE, finalized(1));
    fake.spend(at(2), &mut witness);
    // The next blocks carry no certificate, one of a fork, and one with too few votes.
    fake.add(at(3), &[], None);
    let fork = fake.cluster.ranked_certificate(at(2), [0xf0; 32], ALL);
    fake.add_with(at(4), &[], Some(&fork));
    let id = fake.blocks[&at(3)].block_id();
    let few = fake
        .cluster
        .ranked_certificate(at(3), id, SyntheticVotes::Fast(&[0, 1]));
    fake.add_with(at(6), &[], Some(&few));
    fake.add(at(7), &[], Some(at(4)));
    let now = T0 + HOUR;
    let built = evidence(&fake, &witness, &light_client, now).expect("evidence");
    assert_eq!(proven_slot(&light_client, &built, now), at(2));
    let SccpSourceProofV1::SolanaTestnet(proof) =
        SccpSourceProofV1::from_frame(built.proof.as_bytes()).expect("proof frame")
    else {
        panic!("not a Solana proof");
    };
    assert_eq!(proof.block.certificate.slot, at(4));
    assert_eq!(proof.block.links.len(), 3);
}

#[test]
fn a_slow_certificate_is_resolved_with_both_rounds() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let mut witness = fake.witness(at(1), BRIDGE, finalized(1));
    fake.spend(at(2), &mut witness);
    let id = fake.blocks[&at(2)].block_id();
    let slow =
        fake.cluster
            .ranked_certificate(at(2), id, SyntheticVotes::Slow(&[1, 2, 3], &[0, 2]));
    fake.add_with(at(3), &[], Some(&slow));
    let now = T0 + HOUR;
    let built = evidence(&fake, &witness, &light_client, now).expect("evidence");
    assert_eq!(proven_slot(&light_client, &built, now), at(2));
}

#[test]
fn evidence_needs_a_spend_that_a_fresh_set_finalized() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let mut witness = fake.witness(at(1), BRIDGE, finalized(1));
    fake.grow(at(3));
    let now = T0 + HOUR;
    let failure = reason(evidence(&fake, &witness, &light_client, now));
    assert!(failure.contains("needs a new finalized"), "{failure}");

    fake.spend(at(4), &mut witness);
    let failure = reason(evidence(&fake, &witness, &light_client, now));
    assert!(failure.contains("no usable certificate"), "{failure}");
    fake.grow(at(8));
    evidence(&fake, &witness, &light_client, now).expect("evidence");
    let late = T0 + 72 * HOUR - FRESHNESS_MARGIN_MS;
    let failure = reason(evidence(&fake, &witness, &light_client, late));
    assert!(failure.contains("are stale"), "{failure}");
    evidence(&fake, &witness, &light_client, late - 1).expect("evidence");
}

#[test]
fn a_spend_in_an_unknown_epoch_waits_for_the_handover() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let mut witness = fake.witness(at(1), BRIDGE, finalized(1));
    let next = at(0) + 432_000;
    fake.skip(next);
    fake.spend(next + 1, &mut witness);
    fake.grow(next + 4);
    let failure = reason(evidence(&fake, &witness, &light_client, T0 + HOUR));
    assert!(
        failure.contains("does not hold the Solana validators of epoch 1131"),
        "{failure}"
    );
}

#[test]
fn an_advance_hands_over_as_soon_as_the_next_set_is_recorded() {
    let mut fake = Fake::new(cluster());
    let mut light_client = fake.light_client();
    let next = Cluster::new(&[25, 25, 25, 15, 10]);
    fake.grow(at(20));
    let now = T0 + HOUR;

    // Nothing is recorded yet.
    let plain = advance(&fake, &light_client).expect("advance");
    let SolanaLcAdvanceV1::Finalized(block) = frame(&plain) else {
        panic!("not a block");
    };
    assert!(block.links.len() == 1 && block.certificate.slot > at(10));
    light_client.advance(&plain, now).expect("verified");
    while let Ok(newer) = advance(&fake, &light_client) {
        light_client.advance(&newer, now).expect("verified");
    }
    let head = light_client.light_client().expect("light client").head;
    // No block carries a certificate of the newest one yet.
    assert_eq!(head.latest_finalized.source_height, at(19));
    assert!(matches!(
        advance(&fake, &light_client),
        Err(BuildError::NotServed(_))
    ));

    // The recorded set has a witness, whose nonce was not spent yet.
    fake.recording(&next);
    let mut witness = fake.witness(at(21), [0; 32], Cluster::set_event(&next, EPOCH + 1));
    fake.grow(at(30));
    assert!(matches!(
        frame(&advance(&fake, &light_client).expect("advance")),
        SolanaLcAdvanceV1::Finalized(_)
    ));
    fake.spend(at(31), &mut witness);
    fake.grow(at(34));
    let handover = advance(&fake, &light_client).expect("handover");
    let SolanaLcAdvanceV1::Handover(built) = frame(&handover) else {
        panic!("not a handover");
    };
    assert_eq!(built.accounts, next.accounts());
    light_client.advance(&handover, now).expect("verified");
    let head = light_client.light_client().expect("light client").head;
    assert_eq!(head.latest_set_id, EPOCH + 1);
    let set = epoch_set(&fake, &SOLANA_TESTNET, fake.cluster.program, 1).expect("next set");
    assert_eq!(set, next.set(EPOCH + 1));

    // The rest of the epoch is proven block by block.
    fake.grow(at(50));
    let later = advance(&fake, &light_client).expect("advance");
    assert!(matches!(frame(&later), SolanaLcAdvanceV1::Finalized(_)));
    light_client.advance(&later, now).expect("verified");
}

#[test]
fn a_missed_handover_needs_a_new_bootstrap() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let next = at(0) + 432_000;
    fake.skip(next);
    fake.grow(next + 10);
    let failure = reason(advance(&fake, &light_client));
    assert!(
        failure.contains("only a new bootstrap can continue"),
        "{failure}"
    );
}

#[test]
fn a_handover_is_still_built_after_its_epoch() {
    let mut fake = Fake::new(cluster());
    let mut light_client = fake.light_client();
    let next = Cluster::new(&[25, 25, 25, 15, 10]);
    fake.recording(&next);
    let mut witness = fake.witness(at(2), [0; 32], Cluster::set_event(&next, EPOCH + 1));
    fake.grow(at(3));
    fake.spend(at(4), &mut witness);
    fake.grow(at(8));
    fake.skip(at(0) + 432_000);
    fake.grow(at(0) + 432_010);
    let handover = advance(&fake, &light_client).expect("handover");
    light_client
        .advance(&handover, T0 + HOUR)
        .expect("verified");
    let head = light_client.light_client().expect("light client").head;
    assert_eq!(head.latest_set_id, EPOCH + 1);
}

/// Spend a witness of `event` that belongs to `owner` in the next block.
fn spend_of(fake: &mut Fake, owner: u8, event: &SolanaWitnessV1) {
    let mut witness = SolanaWitnessV1 {
        authority: [owner; 32],
        ..event.clone()
    };
    let slot = fake.finalized + 1;
    fake.spend(slot, &mut witness);
    fake.grow(slot + 4);
}

/// Anyone can spend witnesses after the end of an epoch, when they prove nothing any more.
#[test]
fn late_spends_do_not_hide_the_witness_of_somebody_else() {
    let mut fake = Fake::new(cluster());
    let mut light_client = fake.light_client();
    let next = Cluster::new(&[25, 25, 25, 15, 10]);
    fake.recording(&next);
    // The witness of the recorder is never spent.
    let event = fake.witness(at(2), [0; 32], Cluster::set_event(&next, EPOCH + 1));
    fake.grow(at(3));
    spend_of(&mut fake, 1, &event);
    fake.skip(at(0) + 432_000);
    for owner in 0..=MAX_WITNESS_TRIES {
        spend_of(&mut fake, 2 + u8::try_from(owner).expect("few"), &event);
    }
    let handover = advance(&fake, &light_client).expect("handover");
    light_client
        .advance(&handover, T0 + HOUR)
        .expect("verified");
    let head = light_client.light_client().expect("light client").head;
    assert_eq!(head.latest_set_id, EPOCH + 1);
}

/// A cluster in the epoch after the first one. The program recorded `recorded` as its validators,
/// but Solana had fixed `signers` as they were before.
fn after_late_recording(
    first: &Cluster,
    recorded: &Cluster,
    signers: Cluster,
) -> (Fake, LightClientReplayV1) {
    let mut fake = Fake::new(first.clone());
    let mut light_client = fake.light_client();
    fake.recording(recorded);
    let mut witness = fake.witness(at(2), [0; 32], Cluster::set_event(recorded, EPOCH + 1));
    fake.grow(at(3));
    fake.spend(at(4), &mut witness);
    fake.grow(at(8));
    let handover = advance(&fake, &light_client).expect("handover");
    light_client
        .advance(&handover, T0 + HOUR)
        .expect("verified handover");
    let next = at(0) + 432_000;
    fake.skip(next - 1);
    fake.cluster = signers;
    fake.add(next, &[], None);
    fake.grow(next + 20);
    (fake, light_client)
}

fn keys(voter: &SolanaVoterV1) -> SolanaVoterKeysV1 {
    SolanaVoterKeysV1 {
        vote: voter.vote,
        node: voter.node,
        key: voter.key,
        possession: None,
    }
}

#[test]
fn a_validator_that_changed_its_key_late_does_not_stop_the_light_client() {
    // Its first key is that of the epoch before.
    let first = cluster();
    let mut recorded = first.clone();
    recorded.voters[3].key = recorded.add_key(50);
    let (mut fake, mut light_client) = after_late_recording(&first, &recorded, first.clone());
    let failure = reason(advance(&fake, &light_client));
    assert!(failure.contains("the certificate of slot"), "{failure}");
    let right = keys(&first.voters[3]);
    let wrong = SolanaVoterKeysV1 {
        key: first.voters[2].key,
        ..right.clone()
    };
    fake.notes = vec![vec![wrong.clone()]];
    reason(advance(&fake, &light_client));
    fake.notes = vec![vec![wrong], Vec::new(), vec![right]];
    let built = advance(&fake, &light_client).expect("advance");
    light_client
        .advance(&built, T0 + 49 * HOUR)
        .expect("verified");

    // A key from between the two recordings needs its proof.
    let mut signers = first.clone();
    signers.voters[3].key = signers.add_key(51);
    let (mut fake, mut light_client) = after_late_recording(&first, &recorded, signers.clone());
    let mut note = keys(&signers.voters[3]);
    let (vote, key) = (note.vote, note.key);
    fake.notes = vec![vec![note.clone()]];
    let failure = reason(advance(&fake, &light_client));
    assert!(failure.contains("the certificate of slot"), "{failure}");
    let proof = signers.possession(&vote, &key);
    fake.proofs.insert((vote, key), proof.clone());
    let built = advance(&fake, &light_client).expect("advance");
    let mut other = light_client.clone();
    other.advance(&built, T0 + 49 * HOUR).expect("verified");

    // Anyone can hide it behind newer transactions, so the relayer notes it with the key.
    fake.proofs.clear();
    note.possession = Some(signers.possession(&[7; 32], &key));
    fake.notes = vec![vec![note.clone()]];
    reason(advance(&fake, &light_client));
    note.possession = Some(proof);
    fake.notes = vec![vec![note]];
    let built = advance(&fake, &light_client).expect("advance");
    light_client
        .advance(&built, T0 + 49 * HOUR)
        .expect("verified");
}

/// Proofs are looked for only if no certificate does without them, because that can use up all the
/// time there is.
#[test]
fn a_certificate_without_unknown_keys_needs_no_search_for_proofs() {
    let first = cluster();
    let mut recorded = first.clone();
    recorded.voters[2].key = recorded.add_key(50);
    recorded.voters[3].key = recorded.add_key(51);
    let mut signers = first.clone();
    signers.voters[3].key = signers.add_key(52);
    let (mut fake, mut light_client) = after_late_recording(&first, &recorded, signers.clone());
    // Validator 3 signs with a key that nobody can prove. A later certificate does without it. The
    // stake of 2 does not count there either, so the certificate has to be one that needs less.
    fake.notes = vec![vec![keys(&signers.voters[2]), keys(&signers.voters[3])]];
    let failure = reason(advance(&fake, &light_client));
    assert!(failure.contains("the certificate of slot"), "{failure}");
    assert_eq!(fake.searches.replace(0), 1, "once for each key");
    let tip = fake.finalized;
    fake.add(tip + 1, &[], None);
    let certificate = fake.cluster.ranked_certificate(
        tip + 1,
        fake.blocks[&(tip + 1)].block_id(),
        SyntheticVotes::Slow(&[0, 1, 2], &[0, 1, 2]),
    );
    fake.add_with(tip + 2, &[], Some(&certificate));
    let built = advance(&fake, &light_client).expect("advance");
    assert_eq!(fake.searches.get(), 0);
    light_client
        .advance(&built, T0 + 49 * HOUR)
        .expect("verified");
}

/// Every block signed by a key that nobody can prove would start the same search again.
#[test]
fn a_proof_is_looked_for_once_however_many_witnesses_are_tried() {
    let first = cluster();
    let mut recorded = first.clone();
    recorded.voters[3].key = recorded.add_key(50);
    let mut signers = first.clone();
    signers.voters[3].key = signers.add_key(51);
    let (mut fake, light_client) = after_late_recording(&first, &recorded, signers.clone());
    fake.notes = vec![vec![keys(&signers.voters[3])]];
    fake.recording_of(EPOCH + 2, &first);
    let set = Cluster::set_event(&first, EPOCH + 2);
    let event = fake.witness(fake.finalized, [0; 32], set);
    for owner in 1..=3 {
        spend_of(&mut fake, owner, &event);
    }
    let failure = reason(advance(&fake, &light_client));
    assert_eq!(failure.matches("the witness of ").count(), 3, "{failure}");
    assert_eq!(fake.searches.get(), 1);
}

/// The operator has to be able to use these files in a hurry (`specs/sccp_solana.md` §5.3).
#[test]
fn the_action_files_of_the_operator_say_what_they_are_named_after() {
    use iroha_data_model::sccp::governance::{
        SccpFreezeLightClientActionV1 as Freeze, SccpGovernanceActionV1 as Action,
        SccpRouteRevisionActionV1 as Revision, SccpSetTairaPausedActionV1 as Pause,
    };
    macro_rules! action {
        ($name:literal) => {{
            let text = include_str!(concat!(
                "../../../../../contracts/solana/sccp/operator/",
                $name,
                ".json"
            ));
            let actions: Vec<Action> = norito::json::from_str(text).expect("SCCP actions");
            let [action] = <[Action; 1]>::try_from(actions).expect("one action");
            action
        }};
    }
    let paused = |paused| {
        Action::SetTairaPaused(Pause {
            network: ROUTE,
            paused,
        })
    };
    assert_eq!(action!("pause"), paused(true));
    assert_eq!(action!("resume"), paused(false));
    assert_eq!(
        action!("end-outbound"),
        Action::DeactivateOutbound(Revision {
            network: ROUTE,
            revision: 1,
        })
    );
    assert_eq!(
        action!("freeze"),
        Action::FreezeLightClient(Freeze { network: ROUTE })
    );
}

/// A block that nobody serves ends the search upwards, but not the use of what was found below it.
#[test]
fn noted_keys_serve_although_a_later_block_is_missing() {
    let first = cluster();
    let mut recorded = first.clone();
    recorded.voters[3].key = recorded.add_key(50);
    let (mut fake, mut light_client) = after_late_recording(&first, &recorded, first.clone());
    fake.notes = vec![vec![keys(&first.voters[3])]];
    fake.missing = fake.blocks.keys().next_back().copied();
    let built = advance(&fake, &light_client).expect("advance");
    light_client
        .advance(&built, T0 + 49 * HOUR)
        .expect("verified");
}

#[test]
fn validators_that_lose_their_rank_late_do_not_shift_the_others() {
    let first = Cluster::new(&[40, 30, 6, 20, 4]);
    let mut recorded = first.clone();
    // Two of them share a node identity from then on, so the program's record ranks neither.
    recorded.voters[2].node = recorded.voters[4].node;
    let (mut fake, mut light_client) = after_late_recording(&first, &recorded, first.clone());
    reason(advance(&fake, &light_client));
    fake.notes = vec![vec![keys(&first.voters[2])]];
    let built = advance(&fake, &light_client).expect("advance");
    light_client
        .advance(&built, T0 + 49 * HOUR)
        .expect("verified");
}

#[test]
fn a_bootstrap_needs_the_saved_set_of_the_current_epoch() {
    let mut fake = Fake::new(cluster());
    fake.grow(at(20));
    let failure = reason(epoch_set(&fake, &SOLANA_TESTNET, fake.cluster.program, 1));
    assert!(failure.contains("nobody has recorded"), "{failure}");
    fake.recording(&cluster());
    let saved = epoch_set(&fake, &SOLANA_TESTNET, fake.cluster.program, 1).expect("next set");
    assert_eq!(saved.epoch, EPOCH + 1);
    let failure = reason(build_bootstrap(&fake, &SOLANA_TESTNET, &saved));
    assert!(failure.contains("lies in epoch 1130"), "{failure}");

    let current = SolanaEpochV1 {
        epoch: EPOCH,
        ..saved
    };
    let bootstrap = build_bootstrap(&fake, &SOLANA_TESTNET, &current).expect("bootstrap");
    let params = SccpLightClientParamsV1::defaults_for(ROUTE).expect("parameters");
    let light_client = fake.replay(&bootstrap, &params, T0 + HOUR);
    let head = light_client.light_client().expect("light client").head;
    assert_eq!(head.latest_set_id, EPOCH);
    assert_eq!(head.latest_finalized.source_height, at(16));
}

#[test]
fn a_handover_needs_the_recorded_records() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    let next = Cluster::new(&[25, 25, 25, 15, 10]);
    fake.recording(&next);
    let mut witness = fake.witness(at(2), [0; 32], Cluster::set_event(&next, EPOCH + 1));
    fake.grow(at(3));
    fake.spend(at(4), &mut witness);
    fake.grow(at(8));
    let handover = advance(&fake, &light_client).expect("handover");
    assert!(matches!(frame(&handover), SolanaLcAdvanceV1::Handover(_)));

    // Whoever recorded the set may never spend its witness. Then another one can be named.
    let program = fake.cluster.program;
    fake.accounts.remove(&locator(&witness));
    let plain = advance(&fake, &light_client).expect("advance");
    assert!(matches!(frame(&plain), SolanaLcAdvanceV1::Finalized(_)));
    let mut other = SolanaWitnessV1 {
        authority: [0xa8; 32],
        nonce_preimage: blockhash(at(9)),
        ..witness.clone()
    };
    fake.spend(at(9), &mut other);
    fake.grow(at(12));
    // It is found without its name too, among witnesses that prove nothing.
    for (number, spent) in (0_u8..).zip([0, 1, at(11)]) {
        let useless = SolanaWitnessV1 {
            authority: [0xb0 + number; 32],
            ..witness.clone()
        };
        fake.note(&useless, 0, spent, 0);
    }
    let handover = advance(&fake, &light_client).expect("handover");
    let SolanaLcAdvanceV1::Handover(built) = frame(&handover) else {
        panic!("not a handover");
    };
    assert_eq!(built.proof.authority, [0xa8; 32]);
    let named = |fake: &Fake, locator: &[u8; 32]| {
        build_advance(fake, &SOLANA_TESTNET, &light_client, BUDGET, Some(locator))
    };
    let handover = named(&fake, &locator(&other)).expect("handover");
    let SolanaLcAdvanceV1::Handover(built) = frame(&handover) else {
        panic!("not a handover");
    };
    assert_eq!(built.proof.authority, [0xa8; 32]);
    // The witness of another event hands nothing over.
    let mut mint = fake.witness(at(13), BRIDGE, finalized(1));
    fake.spend(at(14), &mut mint);
    fake.grow(at(17));
    let plain = named(&fake, &locator(&mint)).expect("advance");
    assert!(matches!(frame(&plain), SolanaLcAdvanceV1::Finalized(_)));
    fake.note(&witness, at(4), at(4), at(2));

    // The records of another set, one for another epoch, and none at all.
    let saved = |fake: &Fake| epoch_set(fake, &SOLANA_TESTNET, program, 1);
    assert_eq!(saved(&fake).expect("set"), next.set(EPOCH + 1));
    let good = fake.accounts[&HOLDER].clone();
    let damages: [fn(&mut Vec<u8>); 4] = [
        |data| *data.last_mut().expect("record") ^= 1,
        |data| data[47] ^= 1,
        |data| data[124] = 0,
        |data| data.truncate(200),
    ];
    for damage in damages {
        let mut other = good.clone();
        damage(&mut other.data);
        fake.accounts.insert(HOLDER, other);
        let plain = advance(&fake, &light_client).expect("advance");
        assert!(matches!(frame(&plain), SolanaLcAdvanceV1::Finalized(_)));
    }
    let mut other = good;
    other.owner = [7; 32];
    fake.accounts.insert(HOLDER, other);
    let failure = reason(saved(&fake));
    assert!(failure.contains("recorded for epoch 1131"), "{failure}");
}

#[test]
fn an_advance_passes_over_a_block_with_a_replaced_parent() {
    let mut fake = Fake::new(cluster());
    let mut light_client = fake.light_client();
    fake.grow(at(17));
    // The leader of slot 18, whose block an advance would take, began it on top of slot 17. Then the
    // cluster skipped that slot.
    let skipped = fake.blocks.remove(&at(17)).expect("block");
    let parent = (at(16), fake.blocks[&at(16)].block_id());
    let certificate = fake.cluster.ranked_certificate(at(16), parent.1, ALL);
    let components = [
        parent_marker(1, (at(17), skipped.block_id())),
        parent_marker(2, parent),
        footer(T0 + 18 * 400, Some(&certificate)),
        batch(&[vec![]]),
    ];
    let raw = shreds(at(18), at(17), fake.cluster.shred_version, &components);
    let block = SolanaShredBlockV1::new(raw).expect("block");
    assert!(block.replaced_parent());
    fake.blocks.insert(at(18), block);
    fake.finalized = at(18);
    fake.grow(at(22));
    let advance = advance(&fake, &light_client).expect("advance");
    let SolanaLcAdvanceV1::Finalized(block) = frame(&advance) else {
        panic!("not a block");
    };
    assert_eq!(block.certificate.slot, at(16));
    light_client.advance(&advance, T0 + HOUR).expect("verified");
}

#[test]
fn a_restarted_cluster_needs_a_new_bootstrap() {
    let mut fake = Fake::new(cluster());
    let light_client = fake.light_client();
    fake.grow(at(5));
    fake.cluster.shred_version += 1;
    fake.grow(at(30));
    let failure = advance(&fake, &light_client).expect_err("another cluster");
    assert!(
        failure
            .to_string()
            .contains("Parliament must bootstrap the light client again"),
        "{failure}"
    );
}

#[test]
fn only_public_addresses_are_asked_for_blocks() {
    for public in [
        "1.1.1.1",
        "100.63.0.1",
        "172.32.0.1",
        "198.17.0.1",
        "223.1.1.1",
    ] {
        assert!(is_public(public.parse().expect("address")), "{public}");
    }
    for private in [
        "0.1.2.3",
        "10.1.2.3",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "192.0.0.1",
        "192.168.1.1",
        "198.18.0.1",
        "203.0.113.1",
        "224.0.0.1",
        "255.255.255.255",
    ] {
        assert!(!is_public(private.parse().expect("address")), "{private}");
    }
}

#[test]
fn a_builder_asks_each_endpoint_and_only_for_solana_events() {
    let transport = crate::builders::test_support::two_endpoint_transport();
    let mut builder =
        SolanaBuilder::new(SOLANA_TESTNET, SolanaClient::new(transport)).expect("socket");
    assert_eq!(builder.network(), ROUTE);
    assert_eq!((builder.selections(), builder.selection()), (2, 0));
    builder.select(1);
    assert_eq!(builder.selection(), 1);
    builder.set_profile(SOLANA_TESTNET.with_supported_until_ms(5));
    assert_eq!(builder.profile.supported_until_ms, 5);

    let failure = builder.bootstrap().expect_err("no saved set");
    assert!(!failure.another_source_may_help(), "{failure}");
    let builder = builder.with_bootstrap_set(cluster().set(EPOCH));
    assert!(matches!(builder.bootstrap(), Err(BuildError::Rpc(_))));

    let event = SourceEventRefV1::Ton {
        minter: [1; 32],
        lt: 1,
        hash: [2; 32],
        message_index: 0,
    };
    let light_client = Fake::new(cluster()).light_client();
    assert!(matches!(
        builder.evidence(&event, &light_client, T0),
        Err(BuildError::Inconsistent(_))
    ));
}

#[test]
fn a_repair_failure_says_whether_another_endpoint_helps() {
    let helps = |error: RepairError| BuildError::from(error).another_source_may_help();
    assert!(helps(RepairError::NotHeld { slot: 1, asked: 2 }));
    assert!(helps(RepairError::Incomplete {
        slot: 1,
        missing: 2
    }));
    assert!(helps(RepairError::Invalid {
        slot: 1,
        error: SolanaSourceError::IncompleteBlock
    }));
    assert!(!helps(RepairError::OutOfTime));
    assert!(!helps(RepairError::Socket("no route".into())));
}
