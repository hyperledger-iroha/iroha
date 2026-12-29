//! Lane stores that continue an archive in the original Taira encoding.

use super::{
    tests::{LiveStore, alternative},
    *,
};
use crate::sumeragi::{
    crypto::KeyPairSigner,
    lanes::record::{original_frame, tests::fixture},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_sumeragi::{
    availability::{PayloadAuthoring, PayloadBytes},
    crypto::{Crypto, Signer},
    types::HeightConfig,
};

struct Archived {
    instance: Hash32,
    config: HeightConfig,
    cut: Option<LaneCutTip>,
}
impl AvailabilitySchedule for Archived {
    fn instance(&self) -> Hash32 {
        self.instance
    }
    fn height_config(
        &self,
        _: u64,
    ) -> Result<Option<iroha_sumeragi::availability::SourceConfig>, Attempt<io::Error>> {
        Ok(Some(self.config.clone().into()))
    }
    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.cut
    }
}

/// One lane whose first `blocks` were certified before the encoding changed.
pub(in crate::sumeragi::lanes) struct Lane {
    root: Arc<tempfile::TempDir>,
    pub(in crate::sumeragi::lanes) instance: Hash32,
    pub(in crate::sumeragi::lanes) config: HeightConfig,
    pub(in crate::sumeragi::lanes) budget: AllocationBudget,
    pub(in crate::sumeragi::lanes) crypto: SharedCrypto,
    template: (AvailableBody, Qc),
    blocks: Vec<(AvailableBody, Qc)>,
}
impl Lane {
    pub(in crate::sumeragi::lanes) fn new(blocks: u64) -> Self {
        let (body, qc, source, budget, crypto) = fixture(1025);
        let mut lane = Self {
            root: Arc::new(tempfile::tempdir().unwrap()),
            instance: source.instance(),
            config: source.config().clone(),
            budget,
            crypto: Arc::new(crypto),
            template: (body, qc),
            blocks: Vec::new(),
        };
        lane.extend(blocks);
        for height in 1..=blocks {
            lane.write(height, &lane.original(height));
        }
        lane
    }

    fn extend(&mut self, blocks: u64) {
        for height in 1..=blocks {
            let result = Hash32([u8::try_from(height).unwrap() + 100; 32]);
            self.blocks.push(self.author(height, self.parent(), result));
        }
    }

    fn parent(&self) -> (Hash32, Hash32) {
        self.blocks
            .last()
            .map_or((Hash32([1; 32]), Hash32([2; 32])), |(_, qc)| {
                (qc.block_hash, qc.result)
            })
    }

    /// Certify the next block over `payload` and store its frame in this encoding.
    pub(in crate::sumeragi::lanes) fn store_next(
        &mut self,
        payload: Vec<u8>,
        result: Hash32,
        format: LaneFrameFormat,
    ) {
        let height = self.blocks.len() as u64 + 1;
        let mut payload = PayloadBytes::from_untrusted(payload).unwrap();
        payload.admit(&self.budget).unwrap();
        let block = self.author_over(height, self.parent(), payload, result);
        self.blocks.push(block);
        let frame = match format {
            LaneFrameFormat::Original => self.original(height),
            LaneFrameFormat::Current => self.current(height),
        };
        self.write(height, &frame);
    }

    fn author(&self, height: u64, parent: (Hash32, Hash32), result: Hash32) -> (AvailableBody, Qc) {
        self.author_over(height, parent, self.template.0.payload().clone(), result)
    }

    /// A block with a genuine author, row table and certificate of this lane's committee.
    fn author_over(
        &self,
        height: u64,
        parent: (Hash32, Hash32),
        payload: PayloadBytes,
        result: Hash32,
    ) -> (AvailableBody, Qc) {
        let mut signers: Vec<_> = (1..=4)
            .map(|seed| {
                KeyPairSigner::new(&KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
                    .unwrap()
            })
            .collect();
        signers.sort_by(|a, b| a.public_key().cmp(b.public_key()));
        let mut header = self.template.0.header().clone();
        header.instance = self.instance;
        header.height = height;
        (header.parent_hash, header.parent_result) = parent;
        header.payload_hash =
            iroha_sumeragi::preimage::payload_hash(&*self.crypto, payload.as_slice());
        header.payload_len = u32::try_from(payload.as_slice().len()).unwrap();
        let body = PayloadAuthoring::new(header, payload)
            .complete(
                self.instance,
                &self.config,
                &self.budget,
                &*self.crypto,
                &signers[0],
            )
            .unwrap_or_else(|_| panic!("genuine lane author"))
            .body;
        let mut qc = self.template.1.clone();
        qc.instance = self.instance;
        qc.height = height;
        qc.block_hash = body.hash(&*self.crypto);
        qc.result = result;
        qc.agg_sig = self
            .crypto
            .aggregate(
                &signers[..3]
                    .iter()
                    .map(|signer| signer.sign(&qc.preimage()).unwrap())
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        (body, qc)
    }

    fn folder(&self) -> PathBuf {
        self.root.path().join(hex::encode(self.instance.0))
    }

    fn path(&self, height: u64) -> PathBuf {
        self.folder().join(frame_name(height))
    }

    fn write(&self, height: u64, bytes: &[u8]) {
        let folder = OwnerDirectory::open_or_create(self.folder()).unwrap();
        if self.path(height).exists() {
            fs::write(self.path(height), bytes).unwrap();
        } else {
            folder
                .write_private_atomic(frame_name(height), bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
        }
    }

    fn current_of(&self, (body, qc): &(AvailableBody, Qc)) -> Vec<u8> {
        PreparedLaneWrite::new(body.clone(), qc.clone())
            .prepare(&self.budget)
            .unwrap()
            .to_vec()
    }

    fn current(&self, height: u64) -> Vec<u8> {
        self.current_of(&self.blocks[usize::try_from(height).unwrap() - 1])
    }

    fn original(&self, height: u64) -> Vec<u8> {
        original_frame(&self.current(height))
    }

    pub(in crate::sumeragi::lanes) fn cut(&self, height: u64) -> LaneCutTip {
        let qc = &self.blocks[usize::try_from(height).unwrap() - 1].1;
        LaneCutTip {
            height,
            block_hash: qc.block_hash,
            result: qc.result,
        }
    }

    fn schedule(&self, cut: Option<LaneCutTip>) -> Arc<dyn AvailabilitySchedule> {
        Arc::new(Archived {
            instance: self.instance,
            config: self.config.clone(),
            cut,
        })
    }

    pub(in crate::sumeragi::lanes) fn begin(
        &self,
        cut: Option<LaneCutTip>,
    ) -> io::Result<LaneStoreOpen> {
        FileLaneBlockStore::begin_open(
            self.root.path(),
            &self.instance,
            Arc::clone(&self.crypto),
            self.budget.clone(),
            self.schedule(cut),
        )
    }

    fn open(&self, cut: Option<LaneCutTip>) -> Result<LiveStore, String> {
        self.begin(cut)
            .map_err(|error| error.to_string())?
            .complete()
            .map(LiveStore::new)
            .map_err(|(_, error)| error.to_string())
    }

    fn refusal(&self, cut: Option<LaneCutTip>) -> String {
        self.open(cut)
            .map(drop)
            .expect_err("this lane must not start")
    }

    fn folder_bytes(&self) -> Vec<(std::ffi::OsString, Vec<u8>)> {
        let mut files = fs::read_dir(self.folder())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), fs::read(entry.path()).unwrap())
            })
            .filter(|(name, _)| name != LOCK_NAME)
            .collect::<Vec<_>>();
        files.sort();
        files
    }
}

#[test]
fn archived_lane_keeps_its_bytes_and_continues_only_at_its_cut_tip() {
    let mut lane = Lane::new(3);
    let cut = Some(lane.cut(3));
    let archived = lane.folder_bytes();
    let store = lane.open(cut).unwrap();
    assert_eq!((store.height(), store.lane_cut_tip()), (3, cut));
    assert_eq!(BlockStore::lane_cut_tip(&**store), cut);
    for (body, qc) in &lane.blocks {
        let entry = store.entry(qc.height).unwrap().unwrap();
        assert_eq!(
            (&entry.manifest.header, &entry.commit_qc),
            (body.header(), qc)
        );
        let read = store.committed_body(qc.height).unwrap().unwrap();
        assert_eq!((&read.0, &read.1), (body, qc));
        assert!(matches!(
            BodyReader::begin_read(&**store, body.source().clone())
                .unwrap()
                .poll(&lane.budget),
            Ok(crate::sumeragi::body_read::BodyReadPoll::Ready(_))
        ));
    }
    // Applying the archived tip again, even with another valid quorum, writes nothing.
    let (tip, qc) = lane.blocks[2].clone();
    store
        .append(&tip, &alternative(&qc, &*lane.crypto))
        .unwrap();
    assert_eq!(lane.folder_bytes(), archived);

    let parent = (qc.block_hash, qc.result);
    for wrong in [
        (Hash32([7; 32]), parent.1),
        (parent.0, Hash32([7; 32])),
        (lane.blocks[1].1.block_hash, lane.blocks[1].1.result),
    ] {
        let (body, qc) = lane.author(4, wrong, Hash32([9; 32]));
        let error = store.append(&body, &qc).unwrap_err();
        assert!(error.to_string().contains("lane cut tip 3"), "{error}");
        assert_eq!(store.height(), 3);
    }
    let next = lane.author(4, parent, Hash32([9; 32]));
    store.append(&next.0, &next.1).unwrap();
    lane.blocks.push(next);
    assert_eq!(fs::read(lane.path(4)).unwrap(), lane.current(4));
    drop(store);

    let store = lane.open(cut).unwrap();
    let next = lane.author(
        5,
        (lane.blocks[3].1.block_hash, lane.blocks[3].1.result),
        Hash32([10; 32]),
    );
    store.append(&next.0, &next.1).unwrap();
    drop(store);
    assert_eq!(lane.open(cut).unwrap().height(), 5);
    assert_eq!(lane.folder_bytes()[..3], archived[..]);
}

#[test]
fn a_restart_checks_the_first_current_block_below_the_tip() {
    let mut lane = Lane::new(2);
    let cut = Some(lane.cut(2));
    // Both blocks are certified, but the first one extends another lane block 2.
    let foreign = lane.author(3, (Hash32([7; 32]), Hash32([8; 32])), Hash32([9; 32]));
    let next = lane.author(
        4,
        (foreign.1.block_hash, foreign.1.result),
        Hash32([10; 32]),
    );
    lane.blocks.extend([foreign, next]);
    lane.write(3, &lane.current(3));
    lane.write(4, &lane.current(4));
    let error = lane.refusal(cut);
    assert!(
        error.contains("lane block 3") && error.contains("lane cut tip 2"),
        "{error}"
    );
}

#[test]
fn height_alone_selects_the_frame_encoding() {
    let lane = Lane::new(3);
    let read = |height: u64, cut: Option<LaneCutTip>| {
        LaneFrameRead::open(
            &lane.path(height),
            height,
            Arc::clone(&lane.crypto),
            lane.budget.clone(),
            lane.schedule(cut),
        )
        .unwrap()
        .poll()
        .map_err(|error| error.io_kind())
        .map(|(_, qc)| qc)
    };
    assert_eq!(read(3, Some(lane.cut(3))).unwrap(), lane.blocks[2].1);
    // An original frame above the boundary, and one without any boundary.
    let above = Some(lane.cut(2));
    assert_eq!(read(3, above), Err(io::ErrorKind::InvalidData));
    lane.refusal(above);
    assert_eq!(read(1, None), Err(io::ErrorKind::InvalidData));
    lane.refusal(None);
    // A current frame at the boundary, and one below it, with genuine certificates.
    for height in [3, 1] {
        lane.write(height, &lane.current(height));
        let cut = Some(lane.cut(3));
        assert_eq!(read(height, cut), Err(io::ErrorKind::InvalidData));
        let error = lane.refusal(cut);
        assert!(error.contains(&format!("lane block {height}")), "{error}");
        lane.write(height, &lane.original(height));
    }
    lane.open(Some(lane.cut(3))).unwrap();
}

#[test]
fn a_short_or_missing_archive_refuses_and_never_becomes_a_new_lane() {
    let lane = Lane::new(3);
    let cut = Some(lane.cut(3));
    for (removed, reason) in [
        (3, "ends at block 2, below the lane cut tip 3"),
        (2, "contiguous"),
        (1, "contiguous"),
    ] {
        fs::remove_file(lane.path(removed)).unwrap();
        // The names of the frames suffice: a start that would have to read them is not handed out.
        assert!(
            lane.begin(cut).is_err(),
            "a store without its whole archive must refuse to open"
        );
        let error = lane.refusal(cut);
        assert!(error.contains(reason), "{error}");
        lane.write(removed, &lane.original(removed));
    }
    for height in 1..=3 {
        fs::remove_file(lane.path(height)).unwrap();
    }
    let error = lane.refusal(cut);
    assert!(error.contains("ends at block 0"), "{error}");
    fs::remove_dir_all(lane.folder()).unwrap();
    let error = lane.refusal(cut);
    assert!(error.contains("has no lane blocks"), "{error}");
    assert!(!lane.folder().exists());
}

#[test]
fn every_archived_block_must_be_the_parent_its_successor_names() {
    let lane = Lane::new(3);
    let cut = lane.cut(3);
    let refused = |height: u64, cut: LaneCutTip| {
        let error = lane.refusal(Some(cut));
        assert!(error.contains(&format!("lane block {height}")), "{error}");
    };
    // Another block 1, and another certified result of block 2. Both carry real certificates.
    let other = lane.author(1, (Hash32([7; 32]), Hash32([2; 32])), lane.cut(1).result);
    lane.write(1, &original_frame(&lane.current_of(&other)));
    refused(1, cut);
    lane.write(1, &lane.original(1));
    let other = lane.author(
        2,
        (lane.cut(1).block_hash, lane.cut(1).result),
        Hash32([7; 32]),
    );
    assert_eq!(other.1.block_hash, lane.cut(2).block_hash);
    lane.write(2, &original_frame(&lane.current_of(&other)));
    assert!(
        lane.open(Some(cut)).is_err(),
        "an archived block with another certified result must not start its lane"
    );
    refused(2, cut);
    // Damage in any part of a frame below the tip.
    let original = lane.original(2);
    for at in [0, 60, original.len() / 2, original.len() - 1] {
        let mut damaged = original.clone();
        damaged[at] ^= 1;
        lane.write(2, &damaged);
        refused(2, cut);
    }
    lane.write(2, &original[..original.len() - 1]);
    refused(2, cut);
    lane.write(2, &original);
    // The archive names another tip than this seat holds.
    for (block_hash, result) in [
        (Hash32([7; 32]), cut.result),
        (cut.block_hash, Hash32([7; 32])),
    ] {
        refused(
            3,
            LaneCutTip {
                height: 3,
                block_hash,
                result,
            },
        );
    }
    lane.open(Some(cut)).unwrap();
}

#[test]
fn the_cut_tip_needs_a_certificate_of_the_original_committee() {
    let lane = Lane::new(2);
    let cut = Some(lane.cut(2));
    let (body, qc) = lane.blocks[1].clone();
    let mut forged = qc.clone();
    forged.signers = alternative(&qc, &*lane.crypto).signers;
    lane.write(2, &original_frame(&lane.current_of(&(body, forged))));
    let error = lane.refusal(cut);
    assert!(
        error.contains("lane block 2") && error.contains("does not verify"),
        "{error}"
    );
}

#[test]
fn seats_keep_different_valid_certificates_of_the_same_archived_blocks() {
    let lane = Lane::new(3);
    let own = lane.folder_bytes();
    let certificates = lane
        .blocks
        .iter()
        .map(|(body, qc)| {
            let qc = alternative(qc, &*lane.crypto);
            lane.write(
                qc.height,
                &original_frame(&lane.current_of(&(body.clone(), qc.clone()))),
            );
            qc
        })
        .collect::<Vec<_>>();
    let other = lane.folder_bytes();
    assert!(own.iter().zip(&other).all(|(own, other)| own.1 != other.1));
    let store = lane.open(Some(lane.cut(3))).unwrap();
    for qc in certificates {
        assert_eq!(store.entry(qc.height).unwrap().unwrap().commit_qc, qc);
    }
    assert_eq!(lane.folder_bytes(), other);
}

#[test]
fn archived_blocks_are_never_merge_inputs_and_do_not_block_later_ones() {
    let lane = Lane::new(3);
    let store = lane.open(Some(lane.cut(3))).unwrap();
    for height in 1..=3 {
        let error = store.committed_batch(height).unwrap_err();
        assert_eq!(error.io_kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("not a merge input"), "{error}");
    }
    assert!(!store.has_pending_work_for_test());
    let tip = lane.cut(3);
    let (body, qc) = lane.author(4, (tip.block_hash, tip.result), Hash32([9; 32]));
    store.append(&body, &qc).unwrap();
    let merged = store.committed_batch(4).unwrap().unwrap();
    assert_eq!(merged.block_hash, qc.block_hash);
}

#[test]
fn two_incarnations_of_one_lane_keep_their_own_cut_tips() {
    let first = Lane::new(3);
    let mut second = Lane::new(0);
    // Both incarnations live beside each other under one seat's lane root.
    second.root = Arc::clone(&first.root);
    second.instance = Hash32([0x54; 32]);
    second.extend(2);
    for height in 1..=2 {
        second.write(height, &second.original(height));
    }
    assert_ne!(first.folder().file_name(), second.folder().file_name());
    let (retired, active) = (
        first.open(Some(first.cut(3))).unwrap(),
        second.open(Some(second.cut(2))).unwrap(),
    );
    assert_eq!((retired.height(), active.height()), (3, 2));
    drop((retired, active));
    // One incarnation's cut tip never describes the other one's blocks.
    first.refusal(Some(second.cut(2)));
    second.refusal(Some(LaneCutTip {
        height: 2,
        ..first.cut(2)
    }));
    second.refusal(Some(first.cut(3)));
}

#[test]
fn archived_start_resumes_after_a_local_refusal() {
    let lane = Lane::new(3);
    let limit = lane.budget.limit_bytes();
    let reserved = lane.budget.reserved_bytes();
    lane.budget.set_limit_bytes(reserved);
    let start = lane.begin(Some(lane.cut(3))).unwrap();
    let (start, error) = start.complete().err().unwrap();
    assert_eq!(error.io_kind(), io::ErrorKind::WouldBlock);
    lane.budget.set_limit_bytes(limit);
    let store = start
        .complete()
        .unwrap_or_else(|(_, error)| panic!("resumed archive start: {error}"));
    assert_eq!(store.height(), 3);
}
