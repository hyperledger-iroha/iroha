//! `iroha sccp export-cut`: save the certified World cut that the authenticated commands use.
//!
//! A root whose State commitment covers the complete World proves a single record only against
//! every element. Torii serves that complete cut over HTTPS to an account holding
//! `CanReadCertifiedOriginals` or `CanReadAllLedgerData`. This command verifies it from the
//! retained signed genesis before anything is written. The saved frame holds key and value
//! hashes, no ledger values.

use super::origin;
use crate::RunContext;
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::{
    crypto::Hash,
    data_model::sumeragi_finality::{
        SumeragiFinalityProof, SumeragiFinalityVerifier, VerifiedWorldStateSnapshotV1,
        WorldStateSnapshotV1,
    },
};
use iroha_torii_shared::resource_names_state::decode_unverified_native_resource_names_state_v1;
use rand::{rand_core::TryRng as _, rngs::SysRng};
use std::{
    io::Write as _,
    num::NonZeroU64,
    path::{Path, PathBuf},
};

/// Blocks a cut may lie above the observed height. It bounds the certificate walk an endpoint
/// can cause by advertising a newer tip.
const MAX_CUT_LEAD_BLOCKS: u64 = 64;

/// Arguments of `iroha sccp export-cut`.
#[derive(clap::Args, Debug)]
pub struct Args {
    /// Trust root of the exported cut.
    #[command(flatten)]
    genesis: origin::GenesisArgs,
    /// Independently selected installation schema anchor, as in `--world-schema-hash` elsewhere.
    #[arg(long)]
    world_schema_hash: Hash,
    /// Certified height read from other validators. The cut must be at this height or at most
    /// 64 blocks above it.
    #[arg(long, value_parser = clap::value_parser!(u64).range(2..))]
    observed_height: u64,
    /// New owner-only file for the canonical snapshot frame.
    #[arg(long)]
    output: PathBuf,
}

/// Refuse an old cut, and one far enough ahead to buy an unbounded walk.
fn check_height(observed: u64, height: u64) -> Result<()> {
    ensure!(
        height >= observed,
        "the endpoint serves height {height}, below the observed height {observed}"
    );
    ensure!(
        height - observed <= MAX_CUT_LEAD_BLOCKS,
        "the endpoint claims height {height}, over {MAX_CUT_LEAD_BLOCKS} blocks above the \
         observed height {observed}; read the height again"
    );
    Ok(())
}

/// Authenticate the served snapshot at the height of `claimed` and return its canonical frame.
fn certified_cut(
    verifier: &mut SumeragiFinalityVerifier,
    schema: Hash,
    observed: u64,
    claimed: &SumeragiFinalityProof,
    snapshot: &WorldStateSnapshotV1,
    fetch: impl FnMut(NonZeroU64) -> Result<SumeragiFinalityProof>,
) -> Result<(Vec<u8>, VerifiedWorldStateSnapshotV1)> {
    check_height(observed, claimed.height())?;
    let (tip, _) = origin::certified_tip(verifier, claimed.height(), None, fetch)?;
    ensure!(
        tip.header().hash() == claimed.block_header.hash(),
        "the served cut names a block other than the certified one"
    );
    let wire = norito::encode_canonical(snapshot)?;
    let (world, _) = origin::authenticated_world(&wire, schema, &tip)?;
    Ok((wire, world))
}

/// Publish the complete frame under a new name, or nothing.
fn save(path: &Path, wire: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(wire)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(path)
        .wrap_err("could not save the cut under a new name")?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

/// Run `iroha sccp export-cut`.
pub(super) fn run<C: RunContext>(context: &mut C, args: &Args) -> Result<()> {
    let mut verifier = origin::genesis_verifier(context.config().network_id, &args.genesis)?;
    let client = context.client_from_config()?;
    let scope = verifier.root_scope();
    let mut challenge = [0; 32];
    SysRng
        .try_fill_bytes(&mut challenge)
        .map_err(|error| eyre!("cannot generate the cut challenge: {error}"))?;
    let served = client
        .get_native_resource_names_state_wire(challenge, scope)
        .wrap_err("could not read a World cut; the account needs CanReadCertifiedOriginals")?;
    let served = decode_unverified_native_resource_names_state_v1(&served)?;
    let (wire, world) = certified_cut(
        &mut verifier,
        args.world_schema_hash,
        args.observed_height,
        &served.attestation.body.finality_proof,
        &served.world_snapshot,
        |height| client.get_sumeragi_finality_proof(height, scope),
    )?;
    save(&args.output, &wire)?;
    context.print_data(&norito::json!({
        "network_id": (verifier.initial_epoch().network_id),
        "consensus_instance": (verifier.instance().0),
        "at_height": (world.height()),
        "block_time_ms": (world.block_time_ms()),
        "world_root": (world.world_root()),
        "world_schema_hash": (args.world_schema_hash),
        "world_snapshot": (args.output.display().to_string()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::{
        sumeragi_finality::{WorldStateElementKindV1, WorldStateSnapshotEntryV1},
        testing::native_finality::NativeFinalityFixture,
    };

    fn snapshot() -> WorldStateSnapshotV1 {
        WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"independently selected synthetic registry schema"),
            entries: vec![WorldStateSnapshotEntryV1 {
                field_id: "world.sccp_committee_current".into(),
                kind: WorldStateElementKindV1::Cell,
                key_hash: None,
                value_hash: Hash::new(b"generation"),
            }],
        }
    }

    /// Heights 1 to 3 of one root; the third block certifies `snapshot`. The genesis time
    /// selects the network: a reset keeps the chain label and changes the genesis.
    fn chain(genesis_time_ms: u64) -> (NativeFinalityFixture, Vec<SumeragiFinalityProof>) {
        let mut native = NativeFinalityFixture::start_at("export-cut", genesis_time_ms);
        let mut proofs = vec![native.genesis_proof().clone()];
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify(block));
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify_with_world_root(block, snapshot().root().unwrap()));
        (native, proofs)
    }

    /// The verifier as the command builds it, before any certificate. The fixture's own
    /// verifier already stands at its tip.
    fn genesis_verifier(native: &NativeFinalityFixture) -> SumeragiFinalityVerifier {
        let committee = native.genesis_proof().committee.clone();
        SumeragiFinalityVerifier::new(native.genesis(), native.chain_id(), committee).unwrap()
    }

    fn cut(
        native: &NativeFinalityFixture,
        proofs: &[SumeragiFinalityProof],
        observed: u64,
        claimed: &SumeragiFinalityProof,
        snapshot: &WorldStateSnapshotV1,
    ) -> (Result<(Vec<u8>, VerifiedWorldStateSnapshotV1)>, usize) {
        let mut fetched = 0;
        let result = certified_cut(
            &mut genesis_verifier(native),
            super::tests::snapshot().schema_hash,
            observed,
            claimed,
            snapshot,
            |height| {
                fetched += 1;
                let index = usize::try_from(height.get() - 1)?;
                proofs
                    .get(index)
                    .cloned()
                    .ok_or_else(|| eyre!("no certificate"))
            },
        );
        (result, fetched)
    }

    #[test]
    fn a_certified_cut_is_saved_once_and_reopens_as_origin_input() {
        let (native, proofs) = chain(1);
        let (result, fetched) = cut(&native, &proofs, 3, &proofs[2], &snapshot());
        let (wire, world) = result.unwrap();
        assert_eq!((fetched, world.height()), (3, 3));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("world.nrt");
        save(&path, &wire).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let reopened = std::fs::read(&path).unwrap();
        let (tip, _) = origin::certified_tip(&mut genesis_verifier(&native), 3, None, |height| {
            Ok(proofs[usize::try_from(height.get() - 1)?].clone())
        })
        .unwrap();
        origin::authenticated_world(&reopened, snapshot().schema_hash, &tip).unwrap();
        // An existing cut is never replaced, and a failed save leaves no partial file.
        assert!(save(&path, b"other").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), wire);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_stale_or_distant_cut_is_refused_before_any_certificate_is_read() {
        assert!(check_height(2, 2 + MAX_CUT_LEAD_BLOCKS).is_ok());
        assert!(check_height(2, 3 + MAX_CUT_LEAD_BLOCKS).is_err());
        let (native, proofs) = chain(1);
        let (result, fetched) = cut(&native, &proofs, 4, &proofs[2], &snapshot());
        assert!(result.is_err());
        assert_eq!(fetched, 0);
    }

    #[test]
    fn a_cut_of_another_root_block_or_world_is_refused() {
        let (native, proofs) = chain(1);
        let (foreign, foreign_proofs) = chain(10);
        assert_eq!(native.chain_id(), foreign.chain_id());
        assert_ne!(native.network_id(), foreign.network_id());
        let refusal = |proofs: &[SumeragiFinalityProof], claimed, snapshot: &_| {
            let (result, fetched) = cut(&native, proofs, 3, claimed, snapshot);
            (result.map(|_| ()).unwrap_err().to_string(), fetched)
        };
        // The unchanged inputs are accepted, so each refusal below has its own cause.
        assert!(cut(&native, &proofs, 3, &proofs[2], &snapshot()).0.is_ok());
        // Certificates of a reset network do not extend the selected genesis.
        let served = &foreign_proofs[2];
        assert_eq!(refusal(&foreign_proofs, served, &snapshot()).1, 1);
        // Nor may a response pair the selected certificates with another block.
        let (error, fetched) = refusal(&proofs, served, &snapshot());
        assert_eq!(fetched, 3);
        assert!(error.contains("other than the certified one"), "{error}");
        // A certificate gap cannot be skipped.
        let (error, _) = refusal(&proofs[..2], &proofs[2], &snapshot());
        assert_eq!(error, "no certificate");
        let mut value = snapshot();
        value.entries[0].value_hash = Hash::new(b"other generation");
        let mut schema = snapshot();
        schema.schema_hash = Hash::new(b"other schema");
        let mut omitted = snapshot();
        omitted.entries.clear();
        for changed in [value, schema, omitted] {
            assert_eq!(refusal(&proofs, &proofs[2], &changed).1, 3);
        }
    }

    #[test]
    fn export_requires_an_independent_root_and_height() {
        #[derive(clap::Parser, Debug)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        let key = iroha_crypto::KeyPair::from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .to_string();
        let hash = Hash::new(b"genesis").to_string();
        let full = [
            ("--signed-genesis", "genesis.nrt"),
            ("--genesis-manifest", "genesis.json"),
            ("--genesis-public-key", &key),
            ("--genesis-hash", &hash),
            ("--world-schema-hash", &hash),
            ("--observed-height", "2"),
            ("--output", "world.nrt"),
        ];
        let parse = |skip: Option<usize>| {
            let words = full
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != skip)
                .flat_map(|(_, (name, value))| [*name, *value]);
            <Cli as clap::Parser>::try_parse_from(std::iter::once("export-cut").chain(words))
        };
        assert_eq!(parse(None).unwrap().args.observed_height, 2);
        for missing in 0..full.len() {
            assert!(parse(Some(missing)).is_err(), "{}", full[missing].0);
        }
    }
}
