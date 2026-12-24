use super::*;
use crate::{
    incentive_log::IncentiveLogConfig,
    privacy::PrivacyConfig,
    runtime::{
        shutdown::Circuits,
        tests::{TEST_RELAY_ID, compliance_log_in, compliance_records, secure_test_tempdir},
    },
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    soranet::incentives::{BandwidthConfidenceV1, RelayBandwidthProofPayloadV1},
};
use norito::codec::Encode;
use std::{any::Any, collections::BTreeSet, fs};

/// Longer than any test should take, so only a hang reaches it.
const HANG: Duration = Duration::from_secs(120);
/// The current epoch of these tests.
const EPOCH: u32 = 7;
const VERIFIER: u8 = 0x34;

pub(in crate::runtime) fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new([seed]),
    ))
}

fn key_pair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("verifier key")
}

/// What a verifier states about the relay.
pub(in crate::runtime) struct Claim {
    pub(in crate::runtime) network: NetworkId,
    pub(in crate::runtime) relay_id: RelayId,
    pub(in crate::runtime) verifier: u8,
    pub(in crate::runtime) epoch: u32,
    pub(in crate::runtime) measurement: u8,
    pub(in crate::runtime) bytes: u128,
}
impl Default for Claim {
    fn default() -> Self {
        Self {
            network: network(1),
            relay_id: TEST_RELAY_ID,
            verifier: VERIFIER,
            epoch: EPOCH,
            measurement: 1,
            bytes: 1_024,
        }
    }
}
impl Claim {
    fn sign(self) -> RelayBandwidthProofV1 {
        let verifier = key_pair(self.verifier);
        let payload = RelayBandwidthProofPayloadV1 {
            network_id: self.network,
            relay_id: self.relay_id,
            measurement_id: [self.measurement; 32],
            epoch: self.epoch,
            verified_bytes: self.bytes,
            verifier_id: AccountId::new(verifier.public_key().clone()),
            issued_at_unix: 1,
            confidence: BandwidthConfidenceV1 {
                sample_count: 16,
                jitter_p95_ms: 4,
                confidence_per_mille: 900,
            },
            metadata: Metadata::default(),
        };
        RelayBandwidthProofV1::try_sign(payload, verifier.private_key()).expect("sign the claim")
    }

    pub(in crate::runtime) fn encode(self) -> Vec<u8> {
        self.sign().encode()
    }
}

/// Put a proof on a measurement stream.
pub(in crate::runtime) fn framed(payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len()).expect("frame length");
    [&length.to_be_bytes(), payload].concat()
}

/// The incentive log of a relay of network 1 that trusts [`VERIFIER`].
pub(in crate::runtime) fn incentive_log_in(directory: &Path) -> Arc<IncentiveLogger> {
    let verifier = AccountId::new(key_pair(VERIFIER).public_key().clone());
    let log = IncentiveLogConfig {
        enable: true,
        network_id: Some(network(1)),
        spool_dir: Some(directory.to_path_buf()),
        trusted_verifier_ids: BTreeSet::from([verifier]),
        ..IncentiveLogConfig::default()
    }
    .as_logger(&hex::encode(TEST_RELAY_ID))
    .expect("valid incentive settings")
    .expect("enabled incentive log");
    Arc::new(log)
}

/// Everything that the proofs of a circuit can change.
struct Relay {
    performance: Mutex<RelayPerformanceAccumulator>,
    incentives: Arc<IncentiveLogger>,
    snapshots: PathBuf,
    privacy: PrivacyAggregator,
    privacy_events: PrivacyEventBuffer,
    compliance: Arc<ComplianceLogger>,
    records: PathBuf,
    /// Dropping these removes the files.
    _directories: Box<dyn Any>,
}
impl Relay {
    fn new() -> Self {
        let (snapshots, logs) = (secure_test_tempdir(), secure_test_tempdir());
        let (compliance, records) = compliance_log_in(logs.path());
        let privacy = PrivacyConfig {
            min_handshakes: 12,
            flush_delay_buckets: 1,
            force_flush_buckets: 1,
            ..PrivacyConfig::default()
        };
        Self {
            performance: Mutex::new(RelayPerformanceAccumulator::with_limits(
                TEST_RELAY_ID,
                2,
                2,
            )),
            incentives: incentive_log_in(snapshots.path()),
            snapshots: snapshots.path().to_path_buf(),
            privacy: PrivacyAggregator::new(privacy),
            privacy_events: PrivacyEventBuffer::new(64),
            compliance,
            records,
            _directories: Box::new((snapshots, logs)),
        }
    }

    fn intake(&self) -> Intake<'_> {
        Intake {
            performance: &self.performance,
            relay_id: TEST_RELAY_ID,
            incentives: Some(&self.incentives),
            privacy: &self.privacy,
            privacy_events: &self.privacy_events,
            mode: RelayMode::Entry,
            compliance: Some(&self.compliance),
            remote: SocketAddr::from(([127, 0, 0, 1], 4_433)),
        }
    }

    /// The counters and the content of every snapshot file.
    async fn counted(&self) -> (Vec<EpochSummary>, Vec<(PathBuf, Vec<u8>)>) {
        let mut files: Vec<_> = fs::read_dir(&self.snapshots)
            .expect("snapshot directory")
            .map(|entry| {
                let path = entry.expect("snapshot file").path();
                let content = fs::read(&path).expect("read snapshot");
                (path, content)
            })
            .collect();
        files.sort();
        (self.performance.lock().await.summaries(), files)
    }

    /// Whether each recorded proof was accepted, and else why not.
    async fn recorded(&self) -> Vec<Option<String>> {
        assert_eq!(self.compliance.flush(HANG).await, 0);
        compliance_records(&self.records, "bandwidth_proof")
            .iter()
            .map(|record| {
                let reason = record["reason"].as_str().map(str::to_owned);
                assert_eq!(record["accepted"].as_bool(), Some(reason.is_none()));
                reason
            })
            .collect()
    }
}

#[tokio::test]
async fn a_proof_counts_once_and_leaves_its_records() {
    let relay = Relay::new();
    let proof = Claim::default().sign();
    let frame = proof.encode();
    relay.intake().take(&frame, EPOCH).await.expect("counts");
    let counted = relay.counted().await;
    let [summary] = counted.0.as_slice() else {
        panic!("one epoch, got {:?}", counted.0);
    };
    assert_eq!(summary.epoch, EPOCH);
    assert_eq!(summary.verified_bandwidth_bytes, proof.verified_bytes);
    assert_eq!(summary.measurement_ids, [proof.measurement_id]);
    assert_eq!(counted.1.len(), 1, "one snapshot of the epoch");

    let repeated = relay.intake().take(&frame, EPOCH).await;
    repeated.expect("a repeated proof is no error");
    assert_eq!(relay.counted().await, counted);
    assert_eq!(
        relay.recorded().await,
        [None, Some("duplicate_measurement".to_owned())]
    );
    let later = SystemTime::now() + Duration::from_secs(600);
    let metrics = relay.privacy.render_prometheus(RelayMode::Entry, later);
    assert!(
        !metrics.contains("soranet_privacy_verified_bytes_total"),
        "one proof must not disclose its bandwidth: {metrics}"
    );
}

#[tokio::test]
async fn a_frame_that_is_no_authentic_proof_changes_nothing() {
    use IncentiveStreamError as Error;
    let relay = Relay::new();
    let first = Claim::default().encode();
    relay.intake().take(&first, EPOCH).await.expect("counts");
    let counted = relay.counted().await;

    let next = || Claim {
        measurement: 2,
        ..Claim::default()
    };
    let foreign = Claim {
        network: network(2),
        ..next()
    };
    let foreign = foreign.sign();
    foreign
        .verify_signature()
        .expect("only the network is wrong");
    let refused = relay.intake().take(&foreign.encode(), EPOCH).await;
    assert!(matches!(refused, Err(Error::ForeignNetwork)), "{refused:?}");
    // Naming this network instead breaks the signature.
    let mut renamed = foreign;
    renamed.network_id = network(1);
    let refused = relay.intake().take(&renamed.encode(), EPOCH).await;
    assert!(
        matches!(refused, Err(Error::InvalidSignature(_))),
        "{refused:?}"
    );

    let mut tampered = next().sign();
    tampered.verified_bytes += 1;
    let refused = relay.intake().take(&tampered.encode(), EPOCH).await;
    assert!(
        matches!(refused, Err(Error::InvalidSignature(_))),
        "{refused:?}"
    );

    let stranger = Claim {
        verifier: 0x35,
        ..next()
    };
    let refused = relay.intake().take(&stranger.encode(), EPOCH).await;
    assert!(
        matches!(refused, Err(Error::UntrustedVerifier)),
        "{refused:?}"
    );

    let mut longer = next().encode();
    longer.push(0);
    let refused = relay.intake().take(&longer, EPOCH).await;
    assert!(
        matches!(
            refused,
            Err(Error::Decode(norito::codec::Error::LengthMismatch))
        ),
        "{refused:?}"
    );

    let mut disabled = relay.intake();
    disabled.incentives = None;
    let refused = disabled.take(&next().encode(), EPOCH).await;
    assert!(
        matches!(refused, Err(Error::IncentivesDisabled)),
        "{refused:?}"
    );

    assert_eq!(relay.counted().await, counted);
    assert_eq!(relay.recorded().await, [None], "only the first proof");
    // The control: the same claim counts when nothing is wrong with it.
    let next = next().encode();
    relay.intake().take(&next, EPOCH).await.expect("counts");
    assert_eq!(relay.counted().await.0[0].measurement_ids.len(), 2);
}

#[tokio::test]
async fn a_proof_without_a_durable_record_does_not_count() {
    let relay = Relay::new();
    let frame = Claim::default().encode();
    let broken = ComplianceLogger::on_a_broken_disk();
    let mut intake = relay.intake();
    intake.compliance = Some(&broken);
    let refused = intake.take(&frame, EPOCH).await;
    assert!(
        matches!(refused, Err(IncentiveStreamError::Unrecorded(_))),
        "{refused:?}"
    );
    assert_eq!(relay.counted().await, (Vec::new(), Vec::new()));

    // The proof is not used up.
    relay.intake().take(&frame, EPOCH).await.expect("counts");
    assert_eq!(relay.counted().await.0.len(), 1);
}

#[tokio::test]
async fn an_authentic_proof_that_does_not_count_is_recorded_with_its_reason() {
    let relay = Relay::new();
    for measurement in [1, 2] {
        let claim = Claim {
            measurement,
            ..Claim::default()
        };
        let taken = relay.intake().take(&claim.encode(), EPOCH).await;
        taken.expect("both fit into the epoch");
    }
    let counted = relay.counted().await;
    let next = || Claim {
        measurement: 3,
        ..Claim::default()
    };
    let old = Claim {
        epoch: EPOCH - 2,
        ..next()
    };
    let early = Claim {
        epoch: EPOCH + 2,
        ..next()
    };
    let other_relay = Claim {
        relay_id: [1; 32],
        ..next()
    };
    for claim in [next(), old, early, other_relay] {
        let taken = relay.intake().take(&claim.encode(), EPOCH).await;
        taken.expect("a proof that does not count is no error");
    }
    assert_eq!(relay.counted().await, counted);
    let reasons = [
        None,
        None,
        Some("incentive_capacity"),
        Some("epoch_outside_window"),
        Some("epoch_outside_window"),
        Some("foreign_relay"),
    ];
    assert_eq!(
        relay.recorded().await,
        reasons.map(|reason| reason.map(str::to_owned))
    );
}

/// The circuit of a relay that has begun to stop.
async fn stopping() -> ShutdownSignal {
    let circuits = Circuits::new();
    let signal = circuits.signal();
    circuits.drain(Duration::ZERO).await;
    signal
}

/// A proof for the epoch that the clock shows.
fn current_proof(measurement: u8) -> Vec<u8> {
    let claim = Claim {
        epoch: epoch_at(SystemTime::now()),
        measurement,
        ..Claim::default()
    };
    framed(&claim.encode())
}

#[tokio::test]
async fn a_stopping_relay_completes_the_frame_that_has_begun() {
    let relay = Relay::new();
    let circuits = Circuits::new();
    let signal = circuits.signal();
    // One byte of buffer: a write returns once the relay has read all but the last byte.
    let (mut client, stream) = tokio::io::duplex(1);
    let (first, second) = (current_proof(1), current_proof(2));
    let intake = relay.intake();
    let taking = intake.take_stream(stream, signal.draining());
    let sending = async {
        let (begun, rest) = first.split_at(first.len() / 2);
        client.write_all(begun).await.expect("first half");
        circuits.drain(Duration::ZERO).await;
        client.write_all(rest).await.expect("second half");
        // The relay takes no other frame, so this one may fail to arrive.
        let _ = client.write_all(&second).await;
        client
    };
    let (taken, _client) = timeout(HANG, async { tokio::join!(taking, sending) })
        .await
        .expect("the stream ends although the client keeps it open");
    taken.expect("the frame is complete");
    let (summaries, snapshots) = relay.counted().await;
    assert_eq!(summaries[0].measurement_ids[0], [1; 32]);
    assert!(!snapshots.is_empty());
    assert_eq!(relay.recorded().await[0], None);
}

#[tokio::test]
async fn a_stopping_relay_does_not_wait_for_an_idle_stream() {
    let relay = Relay::new();
    let signal = stopping().await;
    let (_client, stream) = tokio::io::duplex(64);
    let intake = relay.intake();
    let taken = intake.take_stream(stream, signal.draining());
    let taken = timeout(HANG, taken).await.expect("ends by itself");
    taken.expect("nothing was cut off");
    assert_eq!(relay.counted().await, (Vec::new(), Vec::new()));
}

#[tokio::test]
async fn a_stream_carries_several_frames_and_ends_between_two() {
    let relay = Relay::new();
    let frames = [current_proof(1), current_proof(2)].concat();
    let taken = relay
        .intake()
        .take_stream(frames.as_slice(), std::future::pending())
        .await;
    taken.expect("two whole frames");
    let measured: usize = relay
        .counted()
        .await
        .0
        .iter()
        .map(|summary| summary.measurement_ids.len())
        .sum();
    assert_eq!(measured, 2);
}

#[tokio::test]
async fn malformed_frames_are_refused() {
    use IncentiveStreamError as Error;
    let relay = Relay::new();
    let too_long = u32::try_from(MAX_BANDWIDTH_PROOF_FRAME_LEN + 1).expect("frame length");
    let intake = relay.intake();
    let read = async |bytes: &[u8]| intake.take_stream(bytes, std::future::pending()).await;
    let refused = read(&[0; 4]).await;
    assert!(matches!(refused, Err(Error::EmptyFrame)), "{refused:?}");
    let refused = read(&too_long.to_be_bytes()).await;
    assert!(
        matches!(refused, Err(Error::FrameTooLarge { length }) if length == too_long as usize),
        "{refused:?}"
    );
    let refused = read(&[0, 0]).await;
    assert!(
        matches!(refused, Err(Error::UnexpectedEof { .. })),
        "{refused:?}"
    );
    let refused = read(&[0, 0, 0, 9, 1, 2]).await;
    assert!(
        matches!(
            refused,
            Err(Error::UnexpectedEof {
                expected: 9,
                received: 2
            })
        ),
        "{refused:?}"
    );
    assert_eq!(relay.counted().await, (Vec::new(), Vec::new()));
}

#[test]
fn epochs_are_whole_hours() {
    let hour = Duration::from_secs(3_600);
    assert_eq!(epoch_at(UNIX_EPOCH), 0);
    assert_eq!(
        epoch_at(UNIX_EPOCH + 7 * hour + Duration::from_secs(3_599)),
        7
    );
    assert_eq!(epoch_at(UNIX_EPOCH + 8 * hour), 8);
    assert_eq!(epoch_at(UNIX_EPOCH - hour), 0);
}
