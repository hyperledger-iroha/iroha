//! Export a genesis-anchored Makoto observer bootstrap, tip, or certified receipts from Rust Kura.
//!
//! Supply the operator's original signed genesis, genesis hash pin, chain label, and a local
//! validator's canonical block directory. Wait for the first post-genesis commit. Use `--last-height N`
//! to require initial coverage through N. The exported interval comes from signed genesis.
//! `--tip N` follows each predecessor's certified schedule through N, including new epochs.
//! `--receipts N` returns the same tip fields for every height from two through N in order.
//! `--anchor N` exports an independently trusted checkpoint at N and the original committee
//! authorized by its certified next slot, after verifying the full prefix from genesis.
//! On Unix the canonical store directory selects the expected validator UID for its files.
//! Supply `--store-owner UID` to pin it explicitly. Output is one JSON document on stdout.

use std::{error::Error, ffi::OsString, fs, io::Read, path::PathBuf};

use iroha_core::kura::{CanonicalKuraEvidenceLimits, CanonicalKuraEvidenceReader};
use iroha_data_model::{
    NetworkId,
    block::decode_framed_signed_block,
    isi::set_instruction_registry,
    sumeragi::epoch::ValidatorEpochContextV1,
    sumeragi_finality::{
        FinalityValidator, MAX_SIGNED_GENESIS_BYTES_V1, ScheduledSlot, SumeragiFinalityProof,
        SumeragiFinalityVerifier, authenticated_genesis, core_epoch,
    },
};
use norito::json::Value;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "makoto_peer_checkpoint --genesis SIGNED_BLOCK --genesis-hash HASH --chain-id LABEL --store KURA_DIRECTORY [--store-owner UID] [--chain-discriminant U16] (--last-height N | --anchor N | --tip N | --receipts N)";

fn hex(data: &[u8]) -> String {
    hex::encode(data)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Output {
    Bootstrap(u64),
    Anchor(u64),
    Tip(u64),
    Receipts(u64),
}

impl Output {
    fn last_proof(self) -> u64 {
        match self {
            Self::Bootstrap(_) => 2,
            Self::Anchor(height) | Self::Tip(height) | Self::Receipts(height) => height,
        }
    }
}

struct Args {
    genesis: PathBuf,
    hash: String,
    chain: String,
    chain_discriminant: Option<u16>,
    store: PathBuf,
    #[cfg(unix)]
    owner: Option<u32>,
    output: Output,
}

impl Args {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mut genesis = None;
        let mut hash = None;
        let mut chain = None;
        let mut chain_discriminant = None;
        let mut store = None;
        #[cfg(unix)]
        let mut owner = None;
        let mut output = None;
        while let Some(flag) = args.next() {
            let value = args.next().ok_or(USAGE)?;
            match flag.to_str() {
                Some("--genesis") if genesis.is_none() => genesis = Some(PathBuf::from(value)),
                Some("--genesis-hash") if hash.is_none() => {
                    hash = Some(value.into_string().map_err(|_| USAGE)?)
                }
                Some("--chain-id") if chain.is_none() => {
                    chain = Some(value.into_string().map_err(|_| USAGE)?)
                }
                Some("--chain-discriminant") if chain_discriminant.is_none() => {
                    chain_discriminant = Some(value.to_str().ok_or(USAGE)?.parse()?);
                }
                Some("--store") if store.is_none() => store = Some(PathBuf::from(value)),
                #[cfg(unix)]
                Some("--store-owner") if owner.is_none() => {
                    owner = Some(value.to_str().ok_or(USAGE)?.parse()?);
                }
                Some("--last-height") if output.is_none() => {
                    output = Some(Output::Bootstrap(value.to_str().ok_or(USAGE)?.parse()?))
                }
                Some("--anchor") if output.is_none() => {
                    output = Some(Output::Anchor(value.to_str().ok_or(USAGE)?.parse()?))
                }
                Some("--tip") if output.is_none() => {
                    output = Some(Output::Tip(value.to_str().ok_or(USAGE)?.parse()?))
                }
                Some("--receipts") if output.is_none() => {
                    output = Some(Output::Receipts(value.to_str().ok_or(USAGE)?.parse()?))
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok(Self {
            genesis: genesis.ok_or(USAGE)?,
            hash: hash.ok_or(USAGE)?,
            chain: chain.ok_or(USAGE)?,
            chain_discriminant,
            store: store.ok_or(USAGE)?,
            #[cfg(unix)]
            owner,
            output: output.ok_or(USAGE)?,
        })
    }
}

fn require_genesis_interval(through: u64, signed_last: u64) -> Result<()> {
    if !(2..=signed_last).contains(&through) {
        return Err("the requested interval must lie in the signed genesis epoch".into());
    }
    Ok(())
}

fn committee(epoch: &ValidatorEpochContextV1) -> Vec<FinalityValidator> {
    epoch
        .committee
        .iter()
        .map(|member| FinalityValidator {
            public_key: member.validator.public_key().clone(),
            proof_of_possession: member.proof_of_possession.clone(),
        })
        .collect()
}

fn read_proof(
    source: &mut CanonicalKuraEvidenceReader,
    height: u64,
    committee: Vec<FinalityValidator>,
) -> Result<SumeragiFinalityProof> {
    let wire = source.read_carrier(height)?;
    Ok(SumeragiFinalityProof {
        block_header: decode_framed_signed_block(&wire)?.header(),
        block_wire: wire,
        committee,
    })
}

fn checkpoint(
    root: &[u8],
    pin: &str,
    chain: &str,
    output: Output,
    source: &mut CanonicalKuraEvidenceReader,
) -> Result<Value> {
    let genesis = decode_framed_signed_block(root)?;
    if genesis.encode_wire()?.as_slice() != root
        || !(pin == NetworkId::from_genesis_hash(genesis.hash()).to_string()
            || pin.eq_ignore_ascii_case(&hex(genesis.hash().as_ref())))
    {
        return Err(
            "signed genesis differs from the independent genesis pin or canonical wire".into(),
        );
    }
    let (epoch, scope) = authenticated_genesis(&genesis)?.into_parts();
    if scope != iroha_data_model::block::consensus::SumeragiRootScope::Global {
        return Err("the observer requires the global signed genesis".into());
    }
    let last = output.last_proof();
    if last < 2 {
        return Err("an independently certified tip requires height two or later".into());
    }
    if let Output::Bootstrap(through) = output {
        require_genesis_interval(through, epoch.authorization.last_height)?;
    }
    let validators = committee(&epoch);
    let mut verifier = SumeragiFinalityVerifier::new(&genesis, chain, validators.clone())?;
    let instance = hex(verifier.instance().as_bytes());
    // Height two authenticates the result carried by stored genesis via its parent-result binding.
    let mut previous = verifier.verify(&read_proof(source, 1, validators.clone())?)?;
    let anchor_hash = previous.core_hash();
    let anchor_result = previous.result();
    if previous.height() != 1 || anchor_hash.as_bytes() != genesis.hash().as_ref() {
        return Err("stored genesis differs from the operator's signed genesis".into());
    }
    let mut receipts = Vec::new();
    for height in 2..=last {
        let next = match &previous.commitment().schedule.next {
            ScheduledSlot::Ready(next) if next.height == height => next,
            _ => {
                return Err("parent has no certified committee for its immediate successor".into());
            }
        };
        let proof = read_proof(source, height, committee(&next.epoch))?;
        let certified = verifier.verify(&proof)?;
        certified.verify_global_scope(epoch.network_id, chain)?;
        if matches!(output, Output::Receipts(_)) || output == Output::Tip(height) {
            let current = &certified.commitment().schedule.current;
            let row = norito::json!({
                "height": (certified.height()),
                "core_hash": (hex(certified.core_hash().as_bytes())),
                "result": (hex(certified.result().as_bytes())),
                "world_root": (hex(certified.commitment().execution.world_state_root.payload())),
                "epoch": (current.authorization.epoch),
                "seats": (current.committee.len()),
                "payload_len": (certified.block().resultless_proposal_wire_len()?)
            });
            if output == Output::Tip(height) {
                return Ok(row);
            }
            receipts.push(row);
        }
        previous = certified;
        verifier.retain_recent_decisions(3);
    }
    if matches!(output, Output::Receipts(_)) {
        return Ok(Value::Array(receipts));
    }
    let (at, hash, result, selected) = if let Output::Anchor(height) = output {
        let successor = height
            .checked_add(1)
            .ok_or("checkpoint has no successor height")?;
        let ScheduledSlot::Ready(slot) = &previous.commitment().schedule.next else {
            return Err("certified anchor has no authorized next slot".into());
        };
        if slot.height != successor
            || slot.epoch.network_id != epoch.network_id
            || !(slot.epoch.authorization.first_height..=slot.epoch.authorization.last_height)
                .contains(&successor)
        {
            return Err("anchor successor belongs to a different deployment or interval".into());
        }
        (height, previous.core_hash(), previous.result(), &slot.epoch)
    } else {
        (1, anchor_hash, anchor_result, &epoch)
    };
    let id = core_epoch(selected)?.id;
    let layout = selected.da_layout;
    let validators = committee(selected);
    let roster: Vec<_> = validators.iter().map(|member| {
        norito::json!({"key": (hex(member.public_key.to_bytes().1)), "pop": (hex(&member.proof_of_possession))})
    }).collect();
    let mut doc = norito::json!({
        "height": at, "block_hash": (hex(hash.as_bytes())), "wire_profile": 2,
        "genesis_hash": (hex(genesis.hash().as_ref())), "chain_id_hex": (hex(chain.as_bytes())),
        "execution_result": (hex(result.as_bytes())), "instance": instance,
        "epochs": [{
            "epoch": (id.epoch), "context": (hex(id.context.as_bytes())), "first": (at + 1), "last": (selected.authorization.last_height),
            "layout": {"chunk_size": (layout.chunk_size_bytes), "data_shards": (layout.data_shards),
                "parity_shards": (layout.parity_shards), "max_payload": (layout.max_payload_size_bytes),
                "max_chunks": (layout.max_chunk_count)},
            "roster": roster
        }]
    });
    if matches!(output, Output::Anchor(_)) {
        let fields = doc.as_object_mut().ok_or("expected checkpoint fields")?;
        fields.insert(
            "iroha_block_hash".into(),
            hex(previous.header().hash().as_ref()).into(),
        );
    }
    Ok(doc)
}

fn export(args: Args) -> Result<String> {
    // The independent signed genesis is an operator-selected local input.
    let file = fs::File::open(&args.genesis)?;
    let mut root = Vec::new();
    file.take(MAX_SIGNED_GENESIS_BYTES_V1 as u64 + 1)
        .read_to_end(&mut root)?;
    if root.len() > MAX_SIGNED_GENESIS_BYTES_V1 {
        return Err("signed genesis exceeds its protocol bound".into());
    }
    let store = fs::canonicalize(&args.store)?;
    #[cfg(unix)]
    let owner_uid = match args.owner {
        Some(owner) => owner,
        None => std::os::unix::fs::MetadataExt::uid(&fs::metadata(&store)?),
    };
    let mut source = CanonicalKuraEvidenceReader::open(
        &store,
        CanonicalKuraEvidenceLimits {
            first_height: 1,
            last_height: args.output.last_proof(),
            max_committed_blocks: 1_000_000,
            max_store_data_bytes: 2 * 1024 * 1024 * 1024,
            max_carrier_bytes: 32 * 1024 * 1024,
            max_output_bytes: 256 * 1024 * 1024,
            max_decode_allocation_bytes: 512 * 1024 * 1024,
            #[cfg(unix)]
            owner_uid,
        },
    )?;
    let mut document = checkpoint(&root, &args.hash, &args.chain, args.output, &mut source)?;
    if let Some(discriminant) = args.chain_discriminant {
        if !matches!(args.output, Output::Bootstrap(_) | Output::Anchor(_)) {
            return Err("--chain-discriminant applies only to the trusted bootstrap".into());
        }
        document
            .as_object_mut()
            .ok_or("expected bootstrap object")?
            .insert(
                "chain_discriminant".to_owned(),
                Value::from(discriminant as u64),
            );
    }
    let complete = source.finish()?;
    complete.recheck_sources()?;
    Ok(norito::json::to_string_pretty(&document)?)
}

fn baseline_runtime_selection() -> Result<String> {
    let selection = &iroha_core::runtime::release_catalog()?.baseline;
    let value = iroha_data_model::sumeragi_finality::world_state_value_hash_v1(selection)?;
    Ok(hex(value.as_ref()))
}

fn main() -> Result<()> {
    if std::env::args_os()
        .skip(1)
        .eq([OsString::from("--baseline-world-schema")])
    {
        let schema = iroha_core::state::State::native_world_schema_hash_v1()?;
        println!("{}", hex(schema.as_ref()));
        return Ok(());
    }
    if std::env::args_os()
        .skip(1)
        .eq([OsString::from("--baseline-runtime-selection")])
    {
        println!("{}", baseline_runtime_selection()?);
        return Ok(());
    }
    set_instruction_registry(iroha_data_model::instruction_registry::default());
    let options = Args::parse(std::env::args_os().skip(1))?;
    println!("{}", export(options)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::{
        kura::BlockStore,
        state::{World, WorldReadOnly},
    };

    #[test]
    fn founding_runtime_selection_matches_the_original_world_cell() -> Result<()> {
        // Catalog additions can change the selection. Compare the checkpoint
        // exporter with the value a fresh World actually commits.
        let world = World::new();
        let cell = iroha_data_model::sumeragi_finality::world_state_value_hash_v1(
            world.view().runtime_selection(),
        )?;
        assert_eq!(baseline_runtime_selection()?, hex(cell.as_ref()));
        Ok(())
    }

    const GENESIS: &[u8] =
        include_bytes!("../../../fixtures/core/first_release_history/block-1.wire");
    const NEXT: &[u8] = include_bytes!("../../../fixtures/core/first_release_history/block-2.wire");
    const THIRD: &[u8] =
        include_bytes!("../../../fixtures/core/first_release_history/block-3.wire");

    #[test]
    fn reconstructs_every_captured_checkpoint_field_from_published_evidence() -> Result<()> {
        set_instruction_registry(iroha_data_model::instruction_registry::default());
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("kura");
        fs::create_dir(&path)?;
        let manifest: Value = norito::json::from_slice(include_bytes!(
            "../../../fixtures/core/first_release_history/manifest.json"
        ))?;
        let pin = manifest["blocks"][0]["block_hash"]
            .as_str()
            .ok_or("missing genesis pin")?;
        let chain = manifest["chain_id"].as_str().ok_or("missing chain ID")?;
        let root = temp.path().join("signed.nrt");
        let proposal = decode_framed_signed_block(GENESIS)?.canonical_resultless_proposal()?;
        fs::write(&root, proposal.encode_wire()?)?;
        let mut store = BlockStore::new(&path);
        store.create_files_if_they_do_not_exist()?;
        store.append_block_to_chain(&decode_framed_signed_block(GENESIS)?)?;
        let args = || Args {
            chain_discriminant: None,
            genesis: root.clone(),
            hash: pin.into(),
            chain: chain.into(),
            store: path.clone(),
            #[cfg(unix)]
            owner: None,
            output: Output::Bootstrap(3),
        };
        assert!(export(args()).is_err());
        store.append_block_to_chain(&decode_framed_signed_block(NEXT)?)?;
        let actual: Value = norito::json::from_str(&export(args())?)?;
        assert_eq!(actual, manifest["observer_checkpoint"]);
        #[cfg(unix)]
        assert!(
            export(Args {
                owner: Some(
                    std::os::unix::fs::MetadataExt::uid(&fs::metadata(&path)?).wrapping_add(1)
                ),
                ..args()
            })
            .is_err()
        );
        let at = |height| -> Result<Value> {
            Ok(norito::json::from_str(&export(Args {
                output: Output::Tip(height),
                ..args()
            })?)?)
        };
        assert!(at(3).is_err());
        let second = at(2)?;
        assert_eq!(second["height"].as_u64(), Some(2));
        store.append_block_to_chain(&decode_framed_signed_block(THIRD)?)?;
        assert_eq!(at(2)?, second);
        let third = at(3)?;
        let second_root = hex::decode(second["world_root"].as_str().unwrap())?;
        let third_root = hex::decode(third["world_root"].as_str().unwrap())?;
        assert_eq!((second_root.len(), third_root.len()), (32, 32));
        assert_ne!(second_root, third_root);
        assert_eq!(third["world_root"], manifest["world_state_root"]);
        let receipts_at = |height| -> Result<Value> {
            Ok(norito::json::from_str(&export(Args {
                output: Output::Receipts(height),
                ..args()
            })?)?)
        };
        assert_eq!(
            receipts_at(3)?,
            Value::Array(vec![second.clone(), third.clone()])
        );
        assert_eq!(receipts_at(2)?, Value::Array(vec![second]));
        assert!(receipts_at(1).is_err());
        assert!(receipts_at(4).is_err());
        let pinned = &manifest["execution_tip"];
        assert_eq!(third["height"], pinned["height"]);
        for field in ["core_hash", "result"] {
            assert_eq!(
                third[field].as_str().unwrap(),
                pinned[field].as_str().unwrap().to_lowercase()
            );
        }
        assert!(at(1).is_err());
        assert!(at(4).is_err());
        assert!(
            export(Args {
                hash: "00".repeat(32),
                ..args()
            })
            .is_err()
        );
        assert!(
            export(Args {
                chain: "wrong-chain".into(),
                ..args()
            })
            .is_err()
        );
        let forged = temp.path().join("substituted-execution");
        fs::create_dir(&forged)?;
        let mut other = BlockStore::new(&forged);
        other.create_files_if_they_do_not_exist()?;
        let mut changed = decode_framed_signed_block(GENESIS)?;
        let cert = changed.commit_certificate().unwrap();
        let (header, mut body) = iroha_data_model::sumeragi_finality::CertifiedResultV1::decode(
            cert.result_preimage(),
            iroha_data_model::sumeragi_finality::CertifiedResultScope::TairaGlobal,
        )?
        .into_parts();
        assert_ne!(
            body.execution.parent_state_root,
            body.execution.executed_block_wire_hash
        );
        body.execution.parent_state_root = body.execution.executed_block_wire_hash;
        let result = iroha_data_model::sumeragi_finality::CertifiedResultV1::from_parts_unvalidated(
            header, body,
        );
        changed.set_commit_certificate(Some(
            iroha_data_model::block::CommitCertificate::from_untrusted_parts(
                cert.consensus_header().to_vec(),
                cert.commit_qc().to_vec(),
                result.preimage()?,
                cert.availability().to_vec(),
            ),
        ));
        other.append_block_to_chain(&changed)?;
        other.append_block_to_chain(&decode_framed_signed_block(NEXT)?)?;
        for output in [Output::Bootstrap(2), Output::Receipts(2)] {
            let refusal = export(Args {
                store: forged.clone(),
                output,
                ..args()
            })
            .unwrap_err();
            assert!(refusal.to_string().contains("parent/result"), "{refusal}");
        }
        Ok(())
    }

    #[test]
    fn follows_two_certified_committee_size_changes_from_genesis() -> Result<()> {
        use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;

        set_instruction_registry(iroha_data_model::instruction_registry::default());
        let (fixture, proofs) = NativeFinalityFixture::short_npos_four_seven_four_chain();
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("kura");
        fs::create_dir(&path)?;
        let signed = temp.path().join("signed.nrt");
        fs::write(
            &signed,
            fixture
                .genesis()
                .canonical_resultless_proposal()?
                .encode_wire()?,
        )?;
        let mut store = BlockStore::new(&path);
        store.create_files_if_they_do_not_exist()?;
        for proof in &proofs {
            store.append_block_to_chain(&decode_framed_signed_block(&proof.block_wire)?)?;
        }
        let args = || Args {
            chain_discriminant: None,
            genesis: signed.clone(),
            hash: hex(fixture.genesis().hash().as_ref()),
            chain: fixture.chain_id().into(),
            store: path.clone(),
            #[cfg(unix)]
            owner: None,
            output: Output::Bootstrap(2),
        };
        let checkpoint: Value = norito::json::from_str(&export(args())?)?;
        assert_eq!(checkpoint["wire_profile"].as_u64(), Some(2));
        assert_eq!(checkpoint["genesis_hash"].as_str().unwrap(), args().hash);
        assert_eq!(
            checkpoint["chain_id_hex"].as_str().unwrap(),
            hex(fixture.chain_id().as_bytes())
        );
        assert_eq!(checkpoint["epochs"][0]["last"].as_u64(), Some(3));
        let named: Value = norito::json::from_str(&export(Args {
            chain_discriminant: Some(753),
            ..args()
        })?)?;
        assert_eq!(named["chain_discriminant"].as_u64(), Some(753));
        for (height, expected_epoch, seats) in [(2, 0, 4), (3, 1, 4), (6, 2, 7), (9, 3, 4)] {
            let anchor: Value = norito::json::from_str(&export(Args {
                output: Output::Anchor(height),
                ..args()
            })?)?;
            let signed_anchor =
                decode_framed_signed_block(&proofs[height as usize - 1].block_wire)?;
            assert_eq!(
                anchor["iroha_block_hash"].as_str().unwrap(),
                hex(signed_anchor.hash().as_ref())
            );
            assert_eq!(anchor["height"].as_u64(), Some(height));
            assert_eq!(anchor["wire_profile"].as_u64(), Some(2));
            assert_eq!(anchor["epochs"][0]["epoch"].as_u64(), Some(expected_epoch));
            assert_eq!(anchor["epochs"][0]["first"].as_u64(), Some(height + 1));
            assert_eq!(
                anchor["epochs"][0]["roster"].as_array().unwrap().len(),
                seats
            );
            assert_eq!(anchor["genesis_hash"].as_str().unwrap(), args().hash);
            assert_eq!(
                anchor["chain_id_hex"].as_str().unwrap(),
                hex(fixture.chain_id().as_bytes())
            );
        }
        let receipts: Value = norito::json::from_str(&export(Args {
            output: Output::Receipts(10),
            ..args()
        })?)?;
        let rows = receipts.as_array().expect("certified receipt array");
        assert_eq!(rows.len(), 9);
        for (offset, row) in rows.iter().enumerate() {
            let height = 2 + offset as u64;
            let (epoch, seats) = match height {
                2..=3 => (0, 4),
                4..=6 => (1, 4),
                7..=9 => (2, 7),
                10 => (3, 4),
                _ => unreachable!(),
            };
            let tip: Value = norito::json::from_str(&export(Args {
                output: Output::Tip(height),
                ..args()
            })?)?;
            assert_eq!(row, &tip);
            assert_eq!(row["height"].as_u64(), Some(height));
            assert_eq!(row["epoch"].as_u64(), Some(epoch));
            assert_eq!(row["seats"].as_u64(), Some(seats));
            let payload = decode_framed_signed_block(&proofs[height as usize - 1].block_wire)?
                .resultless_proposal_wire_len()?;
            assert_eq!(tip["payload_len"].as_u64(), Some(payload as u64));
        }
        Ok(())
    }

    #[test]
    fn authority_ends_at_the_signed_epoch_boundary() {
        assert!(require_genesis_interval(1, 10).is_err());
        assert!(require_genesis_interval(2, 10).is_ok());
        assert!(require_genesis_interval(10, 10).is_ok());
        assert!(require_genesis_interval(11, 10).is_err());
        assert!(require_genesis_interval(u64::MAX, u64::MAX).is_ok());
    }

    #[test]
    fn command_requires_all_independent_inputs() {
        assert!(Args::parse(["--store", "/x"].into_iter().map(OsString::from)).is_err());
        assert!(
            Args::parse(
                ["--store", "/x", "--store", "/x"]
                    .into_iter()
                    .map(OsString::from)
            )
            .is_err()
        );
        assert!(
            Args::parse(
                [
                    "--genesis",
                    "x",
                    "--genesis-hash",
                    "pin",
                    "--chain-id",
                    "c",
                    "--store",
                    "s",
                    "--last-height",
                    "3"
                ]
                .into_iter()
                .map(OsString::from)
            )
            .is_ok()
        );
    }

    #[test]
    fn receipts_mode_requires_one_exclusive_output() {
        let inputs = [
            "--genesis",
            "g",
            "--genesis-hash",
            "pin",
            "--chain-id",
            "c",
            "--store",
            "s",
        ];
        let parse =
            |options: &[&str]| Args::parse(inputs.iter().chain(options).map(OsString::from));
        assert_eq!(
            parse(&["--receipts", "193"]).unwrap().output,
            Output::Receipts(193)
        );
        assert!(parse(&["--tip", "7", "--receipts", "7"]).is_err());
        assert!(parse(&["--receipts", "7", "--last-height", "2"]).is_err());
        assert!(parse(&["--receipts", "7", "--receipts", "7"]).is_err());
        assert!(parse(&["--receipts", "bad"]).is_err());
    }
}
