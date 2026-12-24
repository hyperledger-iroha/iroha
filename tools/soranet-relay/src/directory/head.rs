//! The directory head that governance approves for one snapshot.
use super::{
    input::{PublishError, hex_array, invalid, read, read_json},
    issue::is_label,
};
use blake3::Hasher;
use iroha_crypto::soranet::{
    certificate::RelayCertificateBundleV2,
    directory::{
        GuardDirectorySnapshotV2, compute_snapshot_digest, read_guard_directory_snapshot_file,
    },
};
use iroha_data_model::{
    NetworkId,
    parameter::Parameter,
    soranet::incentives::{RelayBondLedgerEntryV1, RelayBondPolicyV1},
};
use norito::derive::{JsonDeserialize, JsonSerialize};
use sorafs_orchestrator::soranet::{
    DirectoryHead, DirectoryPolicy, RelayTopology, circuit::ReadPuzzle,
};
use std::{collections::BTreeSet, path::Path};

const HEAD_MAX_BYTES: usize = 256 * 1024;

/// Reviewed evidence for one publication.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct HeadConfig {
    /// Network whose World will approve the head.
    pub network_id: NetworkId,
    /// Work and lifetime of every private-read ticket.
    pub read_puzzle: ReadPuzzle,
    /// Bond rules for exits.
    pub bonds: RelayBondPolicyV1,
    /// One entry for each relay of the snapshot.
    pub relays: Vec<TopologyEntry>,
}

/// Reviewed control and hosting of one relay.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TopologyEntry {
    /// Certified relay identifier.
    pub relay_id_hex: String,
    /// Label of the controlling party. Relays under common control must share it.
    pub operator: String,
    /// Label of the hosting provider.
    pub hosting: String,
    /// Origin autonomous system.
    pub asn: u32,
    /// Bond ledger entry. A relay without one cannot be an exit.
    #[norito(default)]
    pub bond: Option<RelayBondLedgerEntryV1>,
}

/// The approved publication that a new one follows.
#[derive(Clone, Copy, Debug)]
pub struct Previous<'a> {
    /// Its canonical head.
    pub head: &'a Path,
    /// Its exact snapshot.
    pub snapshot: &'a Path,
}

/// A head that clients will accept once the network has certified it.
#[derive(Debug)]
pub struct HeadProposal {
    /// Canonical head for distribution with the snapshot.
    pub head: Vec<u8>,
    /// Publication number.
    pub epoch: u64,
    /// Value of the chain parameter.
    pub commitment: [u8; 32],
    /// `Parameter` JSON, the input of `iroha ledger parameter set`.
    pub parameter: String,
}

/// Prepare the head for a snapshot and apply every check that a client applies.
///
/// `committed` is the value of the chain parameter now, or `None` before the
/// first publication. The chain accepts any value, so this is where a second head
/// for the same predecessor is prevented. Clients that have followed the first one
/// could never follow the second.
///
/// # Errors
/// Refuses a predecessor other than the committed publication, a snapshot with
/// another digest, incomplete evidence, a publication that cannot follow the
/// previous one, and a directory without a usable path.
pub fn propose(
    config: &Path,
    snapshot: &Path,
    expected_digest: [u8; 32],
    committed: Option<[u8; 32]>,
    previous: Option<Previous<'_>>,
    at_unix: i64,
) -> Result<HeadProposal, PublishError> {
    let previous = match (committed, previous) {
        (None, None) => None,
        (Some(value), Some(previous)) => Some((value, previous)),
        (Some(value), None) => {
            return Err(invalid(format!(
                "the chain holds {}: name the head and snapshot of that publication as the previous ones",
                hex::encode(value)
            )));
        }
        (None, Some(_)) => {
            return Err(invalid(
                "the first publication has no predecessor: state the committed value or omit the previous head and snapshot",
            ));
        }
    };
    let config: HeadConfig = read_json(config)?;
    let bytes = read_snapshot(snapshot)?;
    if compute_snapshot_digest(&bytes) != expected_digest {
        return Err(invalid("the snapshot does not have the expected digest"));
    }
    let mut relays = config
        .relays
        .into_iter()
        .map(|entry| {
            Ok(RelayTopology {
                relay: hex_array(&entry.relay_id_hex, "relay_id_hex")?,
                operator: group("operator", &entry.operator)?,
                hosting: group("hosting", &entry.hosting)?,
                asn: entry.asn,
                bond: entry.bond,
            })
        })
        .collect::<Result<Vec<_>, PublishError>>()?;
    relays.sort_by_key(|entry| entry.relay);
    same_relays(&relays, &bytes)?;
    let mut head = DirectoryHead {
        network: *config.network_id.as_bytes(),
        epoch: 1,
        previous: [0; 32],
        snapshot: expected_digest,
        policy: DirectoryPolicy {
            read_puzzle: config.read_puzzle,
            bonds: config.bonds,
            relays,
        },
    };
    if let Some((value, previous)) = previous {
        let prior = DirectoryHead::decode(&read(previous.head, HEAD_MAX_BYTES)?)?;
        let commitment = prior.commitment()?;
        if commitment != value {
            return Err(invalid(format!(
                "the chain holds {}, but the previous head is {}: use the committed publication as the predecessor, also to correct it",
                hex::encode(value),
                hex::encode(commitment)
            )));
        }
        let prior_bytes = read_snapshot(previous.snapshot)?;
        if compute_snapshot_digest(&prior_bytes) != prior.snapshot {
            return Err(invalid("the previous head approves another snapshot"));
        }
        if prior.network != head.network {
            return Err(invalid("the previous head belongs to another network"));
        }
        if published_at(&bytes)? <= published_at(&prior_bytes)? {
            return Err(invalid(
                "published_at must be later than in the previous snapshot",
            ));
        }
        head.previous = commitment;
        head.epoch = prior
            .epoch
            .checked_add(1)
            .ok_or_else(|| invalid("no publication number is left"))?;
    }
    head.check(&bytes, at_unix)?;
    let encode = |error: String| invalid(format!("cannot encode the head: {error}"));
    Ok(HeadProposal {
        epoch: head.epoch,
        commitment: head.commitment()?,
        parameter: norito::json::to_json(&Parameter::Custom(head.parameter()?))
            .map_err(|error| encode(error.to_string()))?,
        head: norito::encode_canonical(&head).map_err(|error| encode(error.to_string()))?,
    })
}

// Two spellings of one party would make its relays look independent.
fn group(kind: &str, label: &str) -> Result<[u8; 32], PublishError> {
    if !is_label(label) {
        return Err(invalid(format!(
            "{kind} labels use lowercase letters, digits and hyphens"
        )));
    }
    let mut hash = Hasher::new();
    hash.update(b"soranet.directory.group.v1\0");
    hash.update(kind.as_bytes());
    hash.update(b"\0");
    hash.update(label.as_bytes());
    Ok(hash.finalize().into())
}

/// Name the relay that a client would refuse without a reason.
fn same_relays(sorted: &[RelayTopology], snapshot: &[u8]) -> Result<(), PublishError> {
    if let Some(pair) = sorted
        .windows(2)
        .find(|pair| pair[0].relay == pair[1].relay)
    {
        return Err(invalid(format!(
            "relay {} has two entries",
            hex::encode(pair[0].relay)
        )));
    }
    let certified = inspect(snapshot)?
        .relays
        .iter()
        .map(|entry| {
            RelayCertificateBundleV2::from_cbor(&entry.certificate)
                .map(|bundle| bundle.certificate.relay_id)
                .map_err(|error| invalid(format!("unusable snapshot: {error}")))
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let reviewed: BTreeSet<_> = sorted.iter().map(|entry| entry.relay).collect();
    if let Some(relay) = certified.difference(&reviewed).next() {
        return Err(invalid(format!(
            "relay {} of the snapshot has no entry",
            hex::encode(relay)
        )));
    }
    if let Some(relay) = reviewed.difference(&certified).next() {
        return Err(invalid(format!(
            "relay {} is not in the snapshot",
            hex::encode(relay)
        )));
    }
    Ok(())
}

fn read_snapshot(path: &Path) -> Result<Vec<u8>, PublishError> {
    read_guard_directory_snapshot_file(path).map_err(|source| PublishError::Read {
        path: path.to_path_buf(),
        source,
    })
}

fn inspect(bytes: &[u8]) -> Result<GuardDirectorySnapshotV2, PublishError> {
    GuardDirectorySnapshotV2::inspect_bytes(bytes)
        .map_err(|error| invalid(format!("unusable snapshot: {error}")))
}

fn published_at(bytes: &[u8]) -> Result<i64, PublishError> {
    inspect(bytes).map(|snapshot| snapshot.published_at_unix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::{
        fixtures::{Ceremony, Network, write_json},
        rotate_snapshot,
    };
    use sorafs_orchestrator::soranet::{DirectoryArchive, DirectoryError};
    use std::path::PathBuf;

    /// A ceremony of a network whose genesis is at second 900.
    struct Files {
        ceremony: Ceremony,
        network: Network,
        archive: DirectoryArchive,
        config: PathBuf,
    }
    impl Files {
        fn new() -> Self {
            let ceremony = Ceremony::new();
            let network = Network::start(900);
            let config = ceremony.root.join("head.json");
            write_json(&config, &ceremony.head_config(network.id()));
            Self {
                archive: network.archive(&ceremony.root.join("archive")),
                ceremony,
                network,
                config,
            }
        }

        /// Certify the proposed value at `at` and offer it to a client.
        fn commit(&mut self, publication: &Publication, at: u64) -> Result<u64, DirectoryError> {
            let (checkpoint, evidence) =
                self.network
                    .commit(&publication.proposed, &publication.snapshot, at);
            self.archive
                .record(&checkpoint, evidence, i64::try_from(at).unwrap() + 1)
        }

        fn save(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.ceremony.root.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }

        /// Rotate `source` and propose the result at `at`, as the operator would.
        fn successor(
            &mut self,
            source: &Publication,
            at: i64,
            committed: Option<[u8; 32]>,
            previous: Option<&Publication>,
        ) -> Result<Publication, PublishError> {
            let digest = compute_snapshot_digest(&source.snapshot);
            let rng = &mut self.ceremony.rng;
            let rotated = rotate_snapshot(&source.snapshot, digest, at, None, rng).unwrap();
            let snapshot = rotated.bundle.snapshot.to_bytes().unwrap();
            self.propose(snapshot, at, committed, previous)
        }

        fn propose(
            &self,
            snapshot: Vec<u8>,
            at: i64,
            committed: Option<[u8; 32]>,
            previous: Option<&Publication>,
        ) -> Result<Publication, PublishError> {
            let path = self.save(&format!("snapshot-{at}.norito"), &snapshot);
            let previous = previous.map(|publication| Previous {
                head: &publication.head_path,
                snapshot: &publication.snapshot_path,
            });
            let digest = compute_snapshot_digest(&snapshot);
            let proposed = propose(&self.config, &path, digest, committed, previous, at)?;
            let hex = hex::encode(proposed.commitment);
            Ok(Publication {
                head_path: self.save(&format!("head-{hex}.norito"), &proposed.head),
                snapshot_path: path,
                snapshot,
                proposed,
            })
        }
    }

    struct Publication {
        proposed: HeadProposal,
        snapshot: Vec<u8>,
        head_path: PathBuf,
        snapshot_path: PathBuf,
    }
    impl Publication {
        fn commitment(&self) -> Option<[u8; 32]> {
            Some(self.proposed.commitment)
        }
    }

    #[test]
    fn a_rotated_snapshot_succeeds_the_approved_publication() {
        let mut files = Files::new();
        let snapshot = files.ceremony.build(1_000);
        let first = files.propose(snapshot, 1_000, None, None).unwrap();
        assert_eq!(first.proposed.epoch, 1);
        let parameter: Parameter = norito::json::from_str(&first.proposed.parameter).unwrap();
        let Parameter::Custom(parameter) = parameter else {
            panic!("a directory head is a custom parameter");
        };
        assert_eq!(parameter.id().to_string(), "soranet_directory_v1");
        assert_eq!(
            parameter.payload().try_into_any::<String>().unwrap(),
            hex::encode(first.proposed.commitment)
        );

        let again = files.propose(
            first.snapshot.clone(),
            1_100,
            first.commitment(),
            Some(&first),
        );
        assert!(again.is_err(), "clients require a later publication time");
        let next = files
            .successor(&first, 1_100, first.commitment(), Some(&first))
            .unwrap();
        assert_eq!(next.proposed.epoch, 2);
        let decoded = DirectoryHead::decode(&next.proposed.head).unwrap();
        assert_eq!(decoded.previous, first.proposed.commitment);
        assert_eq!(decoded.commitment().unwrap(), next.proposed.commitment);

        // The pair of head and snapshot must be the approved one.
        let mixed = Publication {
            snapshot_path: next.snapshot_path.clone(),
            ..first
        };
        let refused = files.successor(&next, 1_200, mixed.commitment(), Some(&mixed));
        assert!(refused.is_err());
    }

    #[test]
    fn a_committed_mistake_is_corrected_only_by_its_successor() {
        let mut files = Files::new();
        let snapshot = files.ceremony.build(1_000);
        let first = files.propose(snapshot, 1_000, None, None).unwrap();
        let mistake = files
            .successor(&first, 1_100, first.commitment(), Some(&first))
            .unwrap();

        // The chain holds the mistake now, and a client has followed it.
        files.commit(&first, 1_050).unwrap();
        files.commit(&mistake, 1_150).unwrap();
        let profile = files.ceremony.root.join("profile");
        let store = files.archive.open_store(&profile, 1_200).unwrap();
        assert_eq!(store.chain().commitment(), mistake.proposed.commitment);

        let committed = mistake.commitment();
        let old = files.successor(&mistake, 1_200, committed, Some(&first));
        let error = old.err().expect("a second successor of the first head");
        assert!(error.to_string().contains("use the committed publication"));
        assert!(files.successor(&mistake, 1_200, committed, None).is_err());
        assert!(
            files
                .successor(&mistake, 1_200, None, Some(&mistake))
                .is_err()
        );

        let correction = files
            .successor(&mistake, 1_200, committed, Some(&mistake))
            .unwrap();
        assert_eq!(correction.proposed.epoch, 3);
        files.commit(&correction, 1_250).unwrap();
        let store = files.archive.refresh_store(store, 1_300).unwrap();
        assert_eq!(store.chain().commitment(), correction.proposed.commitment);
    }

    #[test]
    fn a_value_that_no_client_could_accept_is_withdrawn_first() {
        let mut files = Files::new();
        let snapshot = files.ceremony.build(1_000);
        let first = files.propose(snapshot, 1_000, None, None).unwrap();
        files.commit(&first, 1_050).unwrap();
        let profile = files.ceremony.root.join("profile");
        let store = files.archive.open_store(&profile, 1_060).unwrap();

        // Approved only when its snapshot had expired. Its successor leaves a gap.
        let late = files
            .successor(&first, 1_100, first.commitment(), Some(&first))
            .unwrap();
        assert!(files.commit(&late, 4_700).is_err());
        let snapshot = files.ceremony.build(4_710);
        let next = files
            .propose(snapshot, 4_710, late.commitment(), Some(&late))
            .unwrap();
        assert!(files.commit(&next, 4_720).is_err());

        // Once the chain holds the last accepted value again, clients can follow.
        let _ = files.commit(&first, 4_730);
        let snapshot = files.ceremony.build(4_740);
        let next = files
            .propose(snapshot, 4_740, first.commitment(), Some(&first))
            .unwrap();
        files.commit(&next, 4_750).unwrap();
        let store = files.archive.refresh_store(store, 4_760).unwrap();
        assert_eq!(store.chain().commitment(), next.proposed.commitment);
    }

    #[test]
    fn a_head_that_clients_would_refuse_is_not_proposed() {
        let files = Files::new();
        let snapshot = files.ceremony.build(1_000);
        let path = files.save("snapshot.norito", &snapshot);
        let digest = compute_snapshot_digest(&snapshot);
        let check = |digest, at| propose(&files.config, &path, digest, None, None, at).is_ok();
        assert!(check(digest, 1_000));
        assert!(!check([1; 32], 1_000));
        assert!(!check(digest, 999));
        assert!(!check(digest, 4_600));
        let refuse = |change: fn(&mut HeadConfig)| {
            let mut config = files.ceremony.head_config(files.network.id());
            change(&mut config);
            write_json(&files.config, &config);
            assert!(!check(digest, 1_000));
        };
        refuse(|config| config.relays.truncate(2));
        refuse(|config| config.relays[1].operator = config.relays[0].operator.clone());
        refuse(|config| config.relays[1].operator = "Operator-1".to_owned());
        refuse(|config| config.relays[1].asn = config.relays[0].asn);
        refuse(|config| config.relays[2].bond = None);
        refuse(|config| config.relays[2].bond.as_mut().unwrap().bonded_since_unix = 1_001);
        refuse(|config| config.read_puzzle.difficulty = 32);
    }

    #[test]
    fn a_wrong_membership_names_the_relay() {
        let files = Files::new();
        let snapshot = files.ceremony.build(1_000);
        let path = files.save("snapshot.norito", &snapshot);
        let digest = compute_snapshot_digest(&snapshot);
        let entries = files.ceremony.head_config(files.network.id()).relays;
        let reason = |relays: Vec<TopologyEntry>| {
            let mut config = files.ceremony.head_config(files.network.id());
            config.relays = relays;
            write_json(&files.config, &config);
            propose(&files.config, &path, digest, None, None, 1_000)
                .unwrap_err()
                .to_string()
        };
        let forgotten = &entries[0].relay_id_hex;
        assert_eq!(
            reason(entries[1..].to_vec()),
            format!("relay {forgotten} of the snapshot has no entry")
        );
        let twice = [entries.clone(), entries[..1].to_vec()].concat();
        assert_eq!(reason(twice), format!("relay {forgotten} has two entries"));
        let mut unknown = entries.clone();
        unknown.push(TopologyEntry {
            relay_id_hex: "ab".repeat(32),
            ..entries[0].clone()
        });
        assert_eq!(
            reason(unknown),
            format!("relay {} is not in the snapshot", "ab".repeat(32))
        );
    }

    #[test]
    fn group_labels_have_one_spelling_and_separate_kinds() {
        assert_eq!(
            group("operator", "a").unwrap(),
            group("operator", "a").unwrap()
        );
        assert_ne!(
            group("operator", "a").unwrap(),
            group("hosting", "a").unwrap()
        );
        for label in ["", "A", "a b", "-a", "\u{e4}"] {
            assert!(group("operator", label).is_err());
        }
    }
}
