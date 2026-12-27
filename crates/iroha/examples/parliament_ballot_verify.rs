//! Verify a closed Parliament ballot against every certified block from the configured genesis.
//!
//! Run `parliament_ballot_verify [--json] [--save-finality DIR] CLIENT.toml CLOSED_BOARD.nrt
//! SEAL_HEIGHT SEAL_POSITION [OTHER_AUTHENTICATED_BOARD.nrt ...]`. To replay without a
//! client, replace `[--save-finality DIR] CLIENT.toml` with `--offline CHAIN_LABEL NETWORK_ID DIR`.
//! Pin the original network and chain independently of the archive in both modes. The closed
//! board and seal coordinates are claims checked against certified execution. Other scopes'
//! supplied contexts and the underlying voter eligibility are independently authenticated inputs.
//! `--json` emits a public receipt only after full verification. A handled submission
//! absent from certified execution cannot contribute to the duplicate rejection count.
//! For the disposable four-validator rehearsal only, insert `--governed CHANGE_SET_HEX
//! DAEMON_SHA256 SCHEDULED_HEIGHT EFFECTIVE_HEIGHT OPEN_BOARD.nrt` after the offline proof
//! directory. This checks the signed grants, schedule, support, citizen and seat registrations,
//! findings and the signed proposal against the same certified history.
//! The archived open board must match the canonical pre-cast record including the clock.

use std::{ffi::OsString, num::NonZeroU64, path::Path};

use eyre::{Result, WrapErr, bail, ensure, eyre};
use iroha::{
    client::{Client, SUMERAGI_FINALITY_RESPONSE_MAX_BYTES},
    config::Config,
    data_model::{
        NetworkId,
        block::{consensus::SumeragiRootScope, decode_framed_signed_block},
        governance::{
            GovernanceAnchorV1,
            anonymous_ballot::{
                AnonymousBallotCorpusEntryV1, BALLOT_BOARD_RECORD_MAX_BYTES_V1,
                ParliamentBallotBoardRecordV1,
            },
        },
        sumeragi_finality::{SumeragiFinalityProof, SumeragiFinalityVerifier},
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_model_base::chain::ChainId;
use iroha_parliament_ballot::{
    board::BallotBoardV1,
    finalized_interval::verify_finalized_ballot_interval_v1,
    replay::{FullVerificationV1, ReplaySourceErrorV1},
};

#[path = "parliament_ballot_verify/governed.rs"]
mod governed;

fn read_board(path: &Path) -> Result<ParliamentBallotBoardRecordV1> {
    let bytes = iroha_fs::read_regular(path, BALLOT_BOARD_RECORD_MAX_BYTES_V1)?;
    Ok(norito::decode_canonical(&bytes)?)
}

// Only fields already in the public corpus. Do not link an entry to a wallet,
// assignment, registrant or transport origin.
fn public_cast(entry: &AnonymousBallotCorpusEntryV1) -> norito::json::Value {
    norito::json!({
        "height": (entry.height),
        "input_index": (entry.input_index),
        "vote_code": (entry.vote.proof_code()),
        "nullifier": (entry.nullifier),
        "envelope_digest": (entry.envelope_digest),
    })
}

fn closed_board(record: ParliamentBallotBoardRecordV1) -> Result<BallotBoardV1> {
    let board = BallotBoardV1::restore(record)?;
    ensure!(board.closure().is_some(), "board has no closure record");
    Ok(board)
}

fn pinned_genesis(
    network: &NetworkId,
    chain_label: &str,
    proof: &SumeragiFinalityProof,
) -> Result<SumeragiFinalityVerifier> {
    let block = decode_framed_signed_block(&proof.block_wire)?;
    ensure!(
        NetworkId::from_genesis_hash(block.hash()) == *network,
        "genesis differs from the configured network identity"
    );
    let mut verifier = SumeragiFinalityVerifier::new(&block, chain_label, proof.committee.clone())?;
    verifier.verify(proof)?;
    Ok(verifier)
}

const USAGE: &str = "usage: parliament_ballot_verify [--json] ([--save-finality DIR] CLIENT.toml | --offline CHAIN_LABEL NETWORK_ID DIR [--governed CHANGE_SET_HEX DAEMON_SHA256 SCHEDULED_HEIGHT EFFECTIVE_HEIGHT OPEN_BOARD.nrt]) CLOSED_BOARD.nrt SEAL_HEIGHT SEAL_POSITION [OTHER_AUTHENTICATED_BOARD.nrt ...]";

fn proof_name(height: u64) -> String {
    format!("height-{height:05}.nrt")
}

// Archive only the public canonical proof. Files are untrusted until the entire replay succeeds.
fn save_proof(dir: &PrivateDirectory, proof: &SumeragiFinalityProof) -> Result<()> {
    let bytes = norito::encode_canonical(proof)?;
    ensure!(
        bytes.len() <= SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
        "finality proof exceeds its wire bound"
    );
    dir.write_atomic(proof_name(proof.height()), &bytes, PublishMode::CreateNew)?;
    dir.sync()?;
    Ok(())
}

fn read_proof(dir: &Path, height: u64) -> Result<SumeragiFinalityProof, ReplaySourceErrorV1> {
    let unavailable = |error: eyre::Report| ReplaySourceErrorV1::Unavailable {
        reason: format!("reading certified height {height}: {error:#}"),
    };
    let bytes = iroha_fs::read_regular(
        dir.join(proof_name(height)),
        SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
    )
    .map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ReplaySourceErrorV1::Missing { height },
        _ => unavailable(error.into()),
    })?;
    let proof: SumeragiFinalityProof = norito::decode_canonical_for_admission(
        &bytes,
        norito::canonical_decode_limits(bytes.len()),
    )
    .map_err(|error| {
        // The altered-proof control must distinguish payload damage from local
        // resource refusals, file custody, and other failures at this height.
        if matches!(error.error(), norito::Error::ChecksumMismatch) {
            ReplaySourceErrorV1::Unavailable {
                reason: format!("certified height {height}: canonical proof checksum mismatch"),
            }
        } else {
            unavailable(error.into())
        }
    })?;
    if proof.height() != height {
        return Err(unavailable(eyre!("proof has height {}", proof.height())));
    }
    proof
        .decode_checked(SumeragiRootScope::Global.into())
        .map_err(|error| unavailable(error.into()))?;
    Ok(proof)
}

fn verify(
    network: &NetworkId,
    chain_label: &str,
    json: bool,
    candidate: Option<governed::Pins>,
    args: &[OsString],
    mut fetch: impl FnMut(u64) -> Result<SumeragiFinalityProof, ReplaySourceErrorV1>,
) -> Result<()> {
    let [board_path, height, position, other_boards @ ..] = args else {
        bail!(USAGE);
    };
    let record = read_board(Path::new(board_path))?;
    let seal = GovernanceAnchorV1 {
        height: height
            .to_str()
            .ok_or_else(|| eyre!("invalid seal height"))?
            .parse()?,
        position: position
            .to_str()
            .ok_or_else(|| eyre!("invalid seal position"))?
            .parse()?,
        timestamp_ms: record.sealed_timestamp_ms,
    };
    let board = closed_board(record)?;
    let mut other_scopes = Vec::new();
    for path in other_boards {
        let other = BallotBoardV1::restore(read_board(Path::new(path))?)?;
        other_scopes.push(other.context().clone());
    }
    let genesis = fetch(1)?;
    let verifier = pinned_genesis(network, chain_label, &genesis)?;
    let history = candidate
        .map(|pins| governed::check(pins, &genesis, &board, seal.height, chain_label, &mut fetch))
        .transpose()?;
    let mut observed = governed::History::default();
    let result = verify_finalized_ballot_interval_v1(
        verifier,
        &board,
        seal,
        other_scopes,
        None,
        |height| {
            let proof = fetch(height)?;
            if history.is_some() {
                observed.record(&proof);
            }
            Ok(proof)
        },
    )?;
    match result {
        FullVerificationV1::IndependentFullVerification(report) => {
            if let Some(history) = history {
                ensure!(
                    history == observed.digest(),
                    "executed history changed during activation replay"
                );
            }
            if json {
                let receipt = norito::json!({
                    "chain": chain_label,
                    "network_id": (network.to_string()),
                    "seal": (seal),
                    "closure": (report.closure_record),
                    "result_root": (hex::encode(report.result_root.as_bytes())),
                    "blocks": (report.blocks),
                    "ballots_verified": (report.ballots_verified),
                    "other_scope_ballots": (report.other_scope_ballots),
                    "accepted": (report.accepted),
                    "casts": (board.entries().iter().map(public_cast).collect::<Vec<_>>()),
                    "rejected_duplicate": (report.rejected_duplicate),
                    "rejected_outside_window": (report.rejected_outside_window),
                });
                println!("{}", norito::json::to_json(&receipt)?);
                return Ok(());
            }
            println!(
                "Independent full verification covered {} blocks and {} ballots. Accepted {} of {} seats (Aye {}, Nay {}, Abstain {}). Rejected {} duplicates and {} outside the window. Outcome {:?}. Result root {}.",
                report.blocks,
                report.ballots_verified,
                report.accepted,
                report.closure_record.seats,
                report.closure_record.aye,
                report.closure_record.nay,
                report.closure_record.abstain,
                report.rejected_duplicate,
                report.rejected_outside_window,
                report.closure_record.outcome,
                hex::encode(report.result_root.as_bytes())
            );
            Ok(())
        }
        other => bail!("{other:?}"),
    }
}

fn run(args: &[OsString]) -> Result<()> {
    let (json, args) = match args {
        [flag, args @ ..] if flag == "--json" => (true, args),
        args => (false, args),
    };
    let Some((first, rest)) = args.split_first() else {
        bail!(USAGE);
    };
    if first == "--offline" {
        let [chain, network, dir, claim @ ..] = rest else {
            bail!(USAGE);
        };
        let chain: ChainId = chain
            .to_str()
            .ok_or_else(|| eyre!("invalid chain label"))?
            .parse()?;
        let network: NetworkId = network
            .to_str()
            .ok_or_else(|| eyre!("invalid network id"))?
            .parse()?;
        let (pins, claim) = governed::parse(claim)?;
        return verify(&network, chain.as_str(), json, pins, claim, |height| {
            read_proof(Path::new(dir), height)
        });
    }
    let (archive, config_path, claim) = if first == "--save-finality" {
        let [dir, config, claim @ ..] = rest else {
            bail!(USAGE);
        };
        (Some(dir), config, claim)
    } else {
        (None, first, rest)
    };
    ensure!(claim.len() >= 3, USAGE);
    let config = Config::load_file(config_path)?;
    let chain_label = config.chain.to_string();
    let mut builder = Client::builder(config).api_token(None);
    builder.headers.clear();
    let client = builder.build()?;
    let archive = archive.map(PrivateDirectory::open_or_create).transpose()?;
    verify(
        client.network_id(),
        &chain_label,
        json,
        None,
        claim,
        |height| {
            let height = NonZeroU64::new(height).ok_or(ReplaySourceErrorV1::Missing { height })?;
            client
                .get_sumeragi_finality_proof(height, SumeragiRootScope::Global)
                .and_then(|proof| {
                    if let Some(dir) = &archive {
                        save_proof(dir, &proof)?;
                    }
                    Ok(proof)
                })
                .wrap_err_with(|| format!("retrieving certified height {height}"))
                .map_err(|e| ReplaySourceErrorV1::Unavailable {
                    reason: format!("{e:#}"),
                })
        },
    )
}

fn main() -> Result<()> {
    run(&std::env::args_os().skip(1).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use iroha::data_model::testing::native_finality::NativeFinalityFixture;

    #[test]
    fn public_cast_contains_only_the_position_and_public_ballot_fields() -> Result<()> {
        use iroha::data_model::governance::anonymous_ballot::{
            CanonicalAnonymousBallotEnvelopeV1, digests,
        };
        let carrier = CanonicalAnonymousBallotEnvelopeV1::from_canonical_bytes(
            include_bytes!("../../../fixtures/governance/anonymous_ballot_http_v1/ballot.nrt")
                .to_vec(),
        )?;
        let entry = AnonymousBallotCorpusEntryV1::from_envelope(
            &carrier.envelope()?,
            digests::envelope_digest_v1(carrier.as_bytes())?,
            24,
            7,
        )?;
        assert_eq!(
            public_cast(&entry),
            norito::json!({
                "height": 24,
                "input_index": 7,
                "vote_code": (entry.vote.proof_code()),
                "nullifier": (entry.nullifier.to_hex()),
                "envelope_digest": (entry.envelope_digest.to_hex()),
            })
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn board_inputs_refuse_links_and_excess_bytes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let board = root.join("board.nrt");
        std::fs::write(
            &board,
            include_bytes!("../../../fixtures/governance/anonymous_ballot_http_v1/board.nrt"),
        )?;
        read_board(&board)?;
        let alias = root.join("alias.nrt");
        std::os::unix::fs::symlink(&board, &alias)?;
        assert!(read_board(&alias).is_err());
        std::fs::hard_link(&board, root.join("linked.nrt"))?;
        assert!(read_board(&board).is_err());
        let oversized = root.join("oversized.nrt");
        File::create(&oversized)?.set_len(u64::try_from(BALLOT_BOARD_RECORD_MAX_BYTES_V1)? + 1)?;
        assert!(read_board(&oversized).is_err());
        Ok(())
    }

    #[test]
    fn archive_replays_the_exact_genesis_and_successor_without_a_client() -> Result<()> {
        let native = NativeFinalityFixture::new();
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?.join("proofs");
        let archive = PrivateDirectory::open_or_create(&root)?;
        save_proof(&archive, native.genesis_proof())?;
        save_proof(&archive, native.latest())?;
        assert!(save_proof(&archive, native.latest()).is_err());
        assert_eq!(archive.entries(2)?.len(), 2);
        assert_eq!(proof_name(1), "height-00001.nrt");
        assert_eq!(proof_name(100_000), "height-100000.nrt");
        let mut verifier = pinned_genesis(
            &native.network_id(),
            native.chain_id(),
            &read_proof(&root, 1)?,
        )?;
        verifier.verify(&read_proof(&root, 2)?)?;
        assert_eq!(verifier.authenticated_height(), Some(2));
        assert!(matches!(
            read_proof(&root, 3),
            Err(ReplaySourceErrorV1::Missing { height: 3 })
        ));
        Ok(())
    }

    #[test]
    fn only_a_damaged_payload_reports_the_canonical_proof_checksum_failure() -> Result<()> {
        let native = NativeFinalityFixture::new();
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let path = root.join(proof_name(2));
        let mismatch = || {
            matches!(
                read_proof(&root, 2),
                Err(ReplaySourceErrorV1::Unavailable { reason })
                    if reason == "certified height 2: canonical proof checksum mismatch"
            )
        };
        assert!(!mismatch());
        std::fs::write(&path, norito::encode_canonical(native.genesis_proof())?)?;
        assert!(!mismatch());
        let mut bytes = norito::encode_canonical(native.latest())?;
        std::fs::write(&path, &bytes)?;
        read_proof(&root, 2)?;
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes)?;
        assert!(mismatch());
        File::create(&path)?.set_len(u64::try_from(SUMERAGI_FINALITY_RESPONSE_MAX_BYTES)? + 1)?;
        assert!(!mismatch());
        Ok(())
    }

    #[test]
    fn wrong_height_truncated_extended_and_oversized_files_are_unavailable() -> Result<()> {
        let native = NativeFinalityFixture::new();
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let path = root.join(proof_name(2));
        let refused = || {
            assert!(matches!(
                read_proof(&root, 2),
                Err(ReplaySourceErrorV1::Unavailable { .. })
            ));
        };
        std::fs::write(&path, norito::encode_canonical(native.genesis_proof())?)?;
        refused();
        let mut bytes = norito::encode_canonical(native.latest())?;
        std::fs::write(&path, &bytes[..bytes.len() - 1])?;
        refused();
        bytes.push(0);
        std::fs::write(&path, &bytes)?;
        refused();
        File::create(&path)?.set_len(u64::try_from(SUMERAGI_FINALITY_RESPONSE_MAX_BYTES)? + 1)?;
        refused();
        Ok(())
    }

    #[test]
    fn offline_requires_explicit_canonical_pins_and_a_closed_board() {
        let native = NativeFinalityFixture::new();
        let board = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/governance/anonymous_ballot_http_v1/board.nrt")
            .canonicalize()
            .unwrap();
        let mut args = [
            "--offline".into(),
            native.chain_id().into(),
            native.network_id().to_string().into(),
            "absent".into(),
            board.into_os_string(),
            "2".into(),
            "0".into(),
        ];
        for count in 0..args.len() {
            assert_eq!(run(&args[..count]).unwrap_err().to_string(), USAGE);
        }
        let mut json = vec![OsString::from("--json")];
        json.extend_from_slice(&args);
        assert!(
            run(&json)
                .unwrap_err()
                .to_string()
                .contains("no closure record")
        );
        assert!(
            run(&args)
                .unwrap_err()
                .to_string()
                .contains("no closure record")
        );
        args[2] = "invalid".into();
        assert_eq!(
            run(&args).unwrap_err().to_string(),
            "invalid".parse::<NetworkId>().unwrap_err().to_string()
        );
        args[1] = "".into();
        assert_eq!(
            run(&args).unwrap_err().to_string(),
            "".parse::<ChainId>().unwrap_err().to_string()
        );
    }

    #[test]
    fn open_board_cannot_be_verified_as_closed() {
        let board = read_board(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/governance/anonymous_ballot_http_v1/board.nrt")
                .canonicalize()
                .unwrap(),
        )
        .unwrap();
        assert!(
            closed_board(board)
                .unwrap_err()
                .to_string()
                .contains("no closure record")
        );
    }

    #[test]
    fn genesis_must_match_the_independently_pinned_network_and_chain() {
        let native = NativeFinalityFixture::new();
        let foreign = NativeFinalityFixture::start_at("other", 8_201);
        let proof = native.genesis_proof();
        assert!(pinned_genesis(&foreign.network_id(), native.chain_id(), proof).is_err());
        // The signed genesis can be reused under a different human-readable label. The first
        // successor's original quorum certificate binds the selected consensus instance.
        let wrong_label = pinned_genesis(&native.network_id(), foreign.chain_id(), proof);
        if let Ok(mut verifier) = wrong_label {
            assert!(verifier.verify(native.latest()).is_err());
        }
        let mut verifier = pinned_genesis(&native.network_id(), native.chain_id(), proof).unwrap();
        assert_eq!(verifier.authenticated_height(), Some(1));
        verifier.verify(native.latest()).unwrap();
        assert_eq!(verifier.authenticated_height(), Some(2));
    }
}
