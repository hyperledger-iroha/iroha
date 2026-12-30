//! Stores in the original format, built and signed here with test keys only.

use super::*;
use iroha_crypto::{Algorithm, Hash, KeyPair, bls::consensus, bls_normal_pop_prove};
use iroha_data_model::{
    parameter::system::SumeragiParameters,
    sumeragi_lanes::{SumeragiFixedLane, SumeragiLaneCustodySigners, SumeragiLaneMember},
};
use iroha_model_base::{peer::PeerId, topology::DataSpaceId};
use iroha_sumeragi::availability::recommended_data_availability_layout;
use std::path::PathBuf;

const CHAIN: &str = "test-chain";
const CUT: u64 = 40;

#[test]
fn a_store_name_has_two_lowercase_hex_digits_per_byte() {
    let mut instance = [0xab; 32];
    instance[0] = 1;
    assert_eq!(hex_name(&instance), format!("01{}", "ab".repeat(31)));
}

fn mark(parts: &[&[u8]]) -> Digest {
    Hash::new(parts.concat()).into()
}

/// Hash of a global test block.
fn global(height: u64) -> Option<Digest> {
    (1..=CUT)
        .contains(&height)
        .then(|| mark(&[b"global", &height.to_be_bytes()]))
}

fn network() -> Digest {
    global(1).unwrap()
}

/// A field of the original encoding: its length in groups of seven bits, then its bytes.
fn field(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut size = bytes.len();
    while size >= 0x80 {
        out.push((size & 0x7f) as u8 | 0x80);
        size >>= 7;
    }
    out.push(size as u8);
    out.extend(bytes);
    out
}

fn fields(parts: &[&[u8]]) -> Vec<u8> {
    parts.iter().flat_map(|part| field(part)).collect()
}

fn string(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u64).to_le_bytes(), bytes].concat()
}

/// Four validators in key order.
fn keys() -> Vec<KeyPair> {
    let mut keys: Vec<_> = (1..=4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect();
    keys.sort_by_key(|key| key.public_key().to_bytes().1.to_vec());
    keys
}

fn policy(lanes: &[u32]) -> SumeragiLanePolicy {
    let committee: Vec<_> = keys()
        .iter()
        .map(|key| SumeragiLaneMember {
            peer: PeerId::new(key.public_key().clone()),
            pop: bls_normal_pop_prove(key.private_key()).unwrap(),
        })
        .collect();
    SumeragiLanePolicy {
        da_layout: recommended_data_availability_layout(),
        anchor_freshness: 16,
        max_merge_blocks: 8,
        stall_window: 64,
        lane_params: SumeragiParameters::default(),
        fixed: lanes
            .iter()
            .map(|lane| SumeragiFixedLane {
                lane: LaneId::new(*lane),
                dataspace: DataSpaceId::new(u64::from(*lane) + 100),
                committee: committee.clone(),
            })
            .collect(),
        routes: Vec::new(),
        autoscale: None,
    }
}

/// The identity of the `counter`th incarnation that the chain created.
fn incarnation(lane: u32, height: u64, counter: u64) -> Digest {
    mark(&[
        b"iroha/sumeragi/lane/incarnation/v1",
        &network(),
        &lane.to_be_bytes(),
        &(u64::from(lane) + 100).to_be_bytes(),
        &height.to_be_bytes(),
        &counter.to_be_bytes(),
    ])
}

/// What one test frame carries and who signs it.
struct Plan<'a> {
    anchor: (u64, Digest),
    transactions: &'a [&'a [u8]],
    signers: &'a [usize],
}

/// One frame of the original format with the hash and result that its committee signed.
fn frame(identity: &Identity, parent: Tip, plan: &Plan<'_>) -> (Vec<u8>, Tip) {
    let keys = keys();
    let height = parent.height + 1;
    let mut entries = (plan.transactions.len() as u64).to_le_bytes().to_vec();
    let mut hashes = Vec::new();
    for body in plan.transactions {
        let signed = fields(&[b"signature", body, b""]);
        entries.extend(field(&[&[0; 4][..], &field(&signed)].concat()));
        hashes.push(mark(&[&[0; 4], &field(body)]));
    }
    let payload = fields(&[&plan.anchor.0.to_le_bytes(), &plan.anchor.1, &entries]);
    let content = [&1u32.to_be_bytes()[..], &[7; 32]].concat();
    let table = [&content[..], &[9; 192]].concat();
    let payload_hash = mark(&[b"sumeragi/payload", &payload]);
    let table_hash = mark(&[b"sumeragi/availability/content", &content]);
    let size = u32::try_from(payload.len()).unwrap();
    let hash = mark(&[
        b"sumeragi/block",
        &identity.instance,
        &0u64.to_be_bytes(),
        &identity.context,
        &height.to_be_bytes(),
        &2u64.to_be_bytes(),
        &parent.hash,
        &parent.result,
        &payload_hash,
        &table_hash,
        &size.to_be_bytes(),
        &3u32.to_be_bytes(),
        &1u32.to_be_bytes(),
        &48u16.to_be_bytes(),
        keys[0].public_key().to_bytes().1,
        &0u32.to_be_bytes(),
    ]);
    let epoch = fields(&[&0u64.to_le_bytes(), &field(&identity.context)]);
    let skipped = string(keys[0].public_key().to_bytes().1);
    let skipped = [&1u64.to_le_bytes()[..], &field(&field(&skipped))].concat();
    let header = fields(&[
        &field(&identity.instance),
        &epoch,
        &height.to_le_bytes(),
        &2u64.to_le_bytes(),
        &field(&parent.hash),
        &field(&parent.result),
        &field(&payload_hash),
        &field(&table_hash),
        &size.to_le_bytes(),
        &3u32.to_le_bytes(),
        &skipped,
        &string(b""),
    ]);
    let result = frames::certified(identity, plan.anchor, &hashes, payload.len());
    let vote = [
        &b"sumeragi/sig\x03"[..],
        &identity.instance,
        &0u64.to_be_bytes(),
        &identity.context,
        &height.to_be_bytes(),
        &4u64.to_be_bytes(),
        &hash,
        &result,
    ]
    .concat();
    let shares: Vec<_> = plan
        .signers
        .iter()
        .map(|index| consensus::sign_preimage(keys[*index].private_key(), &vote).unwrap())
        .collect();
    let bitmap = plan
        .signers
        .iter()
        .fold(0u8, |bits, index| bits | 1 << index);
    let certificate = fields(&[
        &1u32.to_le_bytes(),
        &field(&identity.instance),
        &epoch,
        &height.to_le_bytes(),
        &4u64.to_le_bytes(),
        &field(&hash),
        &field(&result),
        &field(&string(&[bitmap])),
        &field(&consensus::aggregate(shares).unwrap()),
    ]);
    let body = fields(&[&header, &string(&table), &string(&payload), &certificate]);
    let tip = Tip {
        height,
        hash,
        result,
    };
    (framed(&body), tip)
}

fn framed(body: &[u8]) -> Vec<u8> {
    [
        &b"NRT0\0\0"[..],
        &norito::core::schema_hash_for_name("iroha_core::sumeragi::lanes::LaneRecord"),
        &[0],
        &(body.len() as u64).to_le_bytes(),
        &norito::crc64_fallback(body).to_le_bytes(),
        &[2],
        body,
    ]
    .concat()
}

/// A cut with every kind of incarnation: lane 5 was retired once and created again.
struct Network {
    genesis: SumeragiLanePolicy,
    current: SumeragiLanePolicy,
    state: SumeragiLaneState,
    merges: Vec<(u64, SumeragiLaneMerge)>,
    stores: tempfile::TempDir,
    executed: BTreeSet<Digest>,
}

fn body_hash(body: &[u8]) -> Digest {
    mark(&[&[0; 4], &field(body)])
}

impl Network {
    fn identity(&self, lane: u32, incarnation: Digest, height: u64) -> (Created, Identity) {
        let created =
            frames::listed(&self.genesis, LaneId::new(lane), incarnation, height).unwrap();
        let identity = Identity::new(&network(), CHAIN, &created).unwrap();
        (created, identity)
    }

    /// Create an incarnation, write one frame per entry of `blocks` and merge each frame.
    fn lane(
        &mut self,
        (lane, height): (u32, u64),
        blocks: &[(u64, &[&[u8]])],
        retired_at: Option<u64>,
    ) -> PathBuf {
        let incarnation = incarnation(lane, height, self.state.incarnations);
        self.state.incarnations += 1;
        let (created, identity) = self.identity(lane, incarnation, height);
        let store = self.stores.path().join(hex_name(&identity.instance));
        fs::create_dir(&store).unwrap();
        fs::write(store.join(LOCK), b"").unwrap();
        let mut tip = Tip {
            height: 0,
            hash: identity.genesis,
            result: identity.context,
        };
        let mut merged_at = height + 2;
        for (anchor, transactions) in blocks {
            let plan = Plan {
                anchor: (*anchor, global(*anchor).unwrap()),
                transactions,
                signers: &[0, 1, 3],
            };
            let (bytes, next) = frame(&identity, tip, &plan);
            tip = next;
            merged_at = anchor + 1;
            fs::write(store.join(format!("{:020}.frame", tip.height)), bytes).unwrap();
            self.merges.push((
                merged_at,
                SumeragiLaneMerge {
                    lane: LaneId::new(lane),
                    incarnation,
                    from: tip.height,
                    to: tip.height,
                    tip_hash: tip.hash,
                    tip_result: tip.result,
                },
            ));
        }
        let merged = SumeragiLaneFrontier {
            height: tip.height,
            block_hash: tip.hash,
            result: tip.result,
        };
        if retired_at.is_none() {
            self.state.lanes.push(SumeragiLaneRecord {
                da_layout: created.4,
                lane: created.0,
                dataspace: created.1,
                incarnation,
                params: created.3,
                committee: created.5,
                created_at: created.6,
                active_from: created.7,
                closing: None,
                anchor_freshness: 16,
                merged,
                merged_at,
                rescued: 0,
            });
        }
        self.state.custody.push(SumeragiLaneCustody {
            lane: LaneId::new(lane),
            incarnation,
            instance: identity.instance,
            created_at: height,
            merged,
            signer_count: 4,
            signers: SumeragiLaneCustodySigners::default(),
            evidence_horizon: 10,
            slashing_delay: 5,
            retired_at,
        });
        store
    }

    fn new() -> (Self, [PathBuf; 4]) {
        let mut all = Self {
            genesis: policy(&[1, 5, 6]),
            current: policy(&[1, 5]),
            state: SumeragiLaneState::default(),
            merges: Vec::new(),
            stores: tempfile::tempdir().unwrap(),
            executed: [&b"one"[..], b"two", b"six"].map(body_hash).into(),
        };
        let empty = all.lane((1, 1), &[], None);
        let old = all.lane((5, 1), &[(3, &[b"one", b"lost"]), (4, &[b"two"])], Some(25));
        let gone = all.lane((6, 1), &[(6, &[b"six"])], Some(20));
        let new = all.lane((5, 26), &[(30, &[b"lost", b"never"])], None);
        (all, [empty, old, gone, new])
    }

    fn derive(&self) -> Checked<Vec<(Row, Vec<Frame>)>> {
        derive(
            &Source {
                network: network(),
                chain: CHAIN,
                state: &self.state,
                policies: [&self.genesis, &self.current],
                merges: &self.merges,
                global: &global,
                executed: &|hash| self.executed.contains(hash),
            },
            self.stores.path(),
        )
    }

    fn refusal(&self) -> String {
        self.derive().unwrap_err()
    }
}

fn sorted_digest(bodies: &[&[u8]]) -> Digest {
    let hashes: BTreeSet<_> = bodies.iter().map(|body| body_hash(body)).collect();
    Sha256::digest(hashes.into_iter().collect::<Vec<_>>().concat()).into()
}

#[test]
fn every_incarnation_gets_one_row_even_with_two_of_one_lane() {
    let (network, _) = Network::new();
    let table = network.derive().unwrap();
    assert!(table.is_sorted_by_key(|(row, _)| (row.lane, row.incarnation)));
    let mut rows: Vec<_> = table.iter().map(|(row, _)| row).collect();
    rows.sort_by_key(|row| (row.lane, row.created_at));
    assert_eq!(
        rows.iter()
            .map(|row| (
                row.lane,
                row.created_at,
                row.life,
                row.frames,
                row.last_merge
            ))
            .collect::<Vec<_>>(),
        [
            (1, 1, Life::Active, 0, None),
            (5, 1, Life::Retired(Some(25)), 2, Some(5)),
            (5, 26, Life::Active, 1, Some(31)),
            (6, 1, Life::Retired(Some(20)), 1, Some(7)),
        ]
    );
    assert!(rows.iter().all(|row| Some(row.tip) == row.cursor));
    assert_eq!(rows[1].never_executed, (1, sorted_digest(&[b"lost"])));
    assert_eq!(
        rows[2].never_executed,
        (2, sorted_digest(&[b"never", b"lost"]))
    );
    assert_eq!(rows[3].never_executed, (0, sorted_digest(&[])));
    let old = table.iter().find(|(row, _)| row.frames == 2).unwrap();
    let frame = &old.1[1];
    assert_eq!((frame.height, frame.view, frame.signers), (2, 4, 3));
}

#[test]
fn a_retired_lane_keeps_its_row_after_the_state_forgets_it() {
    let (mut network, _) = Network::new();
    network
        .state
        .custody
        .retain(|row| row.lane != LaneId::new(6));
    let table = network.derive().unwrap();
    let row = &table[3].0;
    assert_eq!((row.tip.height, row.cursor), (1, None));
    assert_eq!(
        (row.lane, row.created_at, row.life),
        (6, 1, Life::Retired(None))
    );
    // Without blocks nothing names a forgotten incarnation. The count shows that it existed.
    network.state.incarnations += 1;
    assert!(network.refusal().contains("the State counts 5"));
}

#[test]
fn each_changed_fact_refuses_the_cut() {
    type Change = fn(&mut Network, &[PathBuf; 4]);
    let cases: &[(&str, Change)] = &[
        ("is closing since global height 33", |n, _| {
            n.state.lanes[1].closing = Some(33);
        }),
        ("lane 5 is not open", |n, _| {
            n.state.lanes.pop();
        }),
        ("cursor differs from the archived merges", |n, _| {
            n.state.lanes[1].merged.result = [1; 32];
        }),
        ("another last merge", |n, _| n.state.lanes[1].merged_at = 32),
        ("names another instance", |n, _| {
            n.state.custody[3].instance = [1; 32];
        }),
        ("does not call it retired", |n, _| {
            n.state.custody[2].retired_at = None;
        }),
        ("gives its identity", |n, _| {
            n.state.lanes[1].created_at = 27
        }),
        ("does not match the frames", |n, _| n.merges[1].1.from = 3),
        ("does not match the frames", |n, _| n.merges[0].0 = 3),
        ("its store ends at block 2", |n, _| {
            n.merges.remove(1);
            n.state.custody[1].merged = SumeragiLaneFrontier {
                height: 1,
                block_hash: n.merges[0].1.tip_hash,
                result: n.merges[0].1.tip_result,
            };
        }),
        ("does not match the frames", |_, stores| {
            fs::remove_file(stores[1].join("00000000000000000002.frame")).unwrap();
        }),
        ("is not frame 1", |_, stores| {
            fs::remove_file(stores[1].join("00000000000000000001.frame")).unwrap();
        }),
        ("is not frame 3", |_, stores| {
            fs::write(stores[1].join("notes.txt"), b"x").unwrap();
        }),
        ("no known lane owns this store", |n, _| {
            fs::create_dir(n.stores.path().join("00")).unwrap();
        }),
    ];
    for (expected, change) in cases {
        let (mut network, stores) = Network::new();
        change(&mut network, &stores);
        let refusal = network.refusal();
        assert!(refusal.contains(expected), "{expected}: {refusal}");
    }
}

#[test]
fn a_frame_needs_a_quorum_for_exactly_its_own_content() {
    let (network, [_, old, ..]) = Network::new();
    let id = network.state.custody[1].incarnation;
    let (_, identity) = network.identity(5, id, 1);
    let genesis = Tip {
        height: 0,
        hash: identity.genesis,
        result: identity.context,
    };
    let anchor = (3, global(3).unwrap());
    let check = |bytes: &[u8]| frames::verify(&identity, None, bytes, &global);
    let build = |anchor, signers: &[usize]| {
        let plan = Plan {
            anchor,
            transactions: &[b"one"],
            signers,
        };
        frame(&identity, genesis, &plan).0
    };
    assert!(check(&build(anchor, &[0, 1, 2, 3])).is_ok());
    for (expected, bytes) in [
        ("2 of 4 signers are no quorum", build(anchor, &[1, 2])),
        ("anchor 41", build((41, [1; 32]), &[0, 1, 2])),
        ("anchor 3", build((3, global(4).unwrap()), &[0, 1, 2])),
    ] {
        let refusal = check(&bytes).unwrap_err();
        assert!(refusal.contains(expected), "{expected}: {refusal}");
    }
    let first = fs::read(old.join("00000000000000000001.frame")).unwrap();
    let second = fs::read(old.join("00000000000000000002.frame")).unwrap();
    assert!(check(&second).is_err());
    let verified = check(&first).unwrap();
    assert!(frames::verify(&identity, Some(&verified), &second, &global).is_ok());
    assert!(frames::verify(&identity, Some(&verified), &first, &global).is_err());
    // A new checksum does not help. Every byte of the content is certified, except the author
    // signatures of the availability table.
    let content = &first[40..];
    let mut accepted = 0;
    for index in 0..content.len() {
        let mut changed = content.to_vec();
        changed[index] ^= 1;
        accepted += usize::from(check(&framed(&changed)).is_ok());
    }
    assert_eq!(accepted, 192);
    assert!(check(&first[..first.len() - 1]).is_err());
}
